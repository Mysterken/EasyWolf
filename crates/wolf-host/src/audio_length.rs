//! The playing time of an audio file, for `<<GET_SOUNDTIME>>`. Read from the file's own headers,
//! without decoding it: RIFF/WAVE PCM (`fmt ` byte rate and `data` size) and Ogg Vorbis (the
//! sample rate in the identification header and the granule position of the last page). Other
//! formats are not measured.

/// The playing time of the audio file `bytes` in milliseconds; `None` for a format that is not
/// measured or a file that is cut short.
pub fn duration_ms(bytes: &[u8]) -> Option<u64> {
    if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WAVE") {
        wav_ms(bytes)
    } else if bytes.starts_with(b"OggS") {
        ogg_vorbis_ms(bytes)
    } else {
        None
    }
}

/// The channels and sample rate of the audio file `bytes`, from the same headers as
/// [`duration_ms`].
pub fn format(bytes: &[u8]) -> Option<(u16, u32)> {
    let at = if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WAVE") {
        let mut at = 12;
        loop {
            let size = usize::try_from(le_u32(bytes, at + 4)?).ok()?;
            if bytes.get(at..at + 4)? == b"fmt " {
                // The format tag, then the channels and the rate.
                break at + 8 + 2;
            }
            at = at.checked_add(8 + size + (size & 1))?;
        }
    } else if bytes.starts_with(b"OggS") {
        let ident = 27 + usize::from(*bytes.get(26)?);
        if bytes.get(ident..ident + 7) != Some(b"\x01vorbis") {
            return None;
        }
        // The packet type and name, the version, then the channels and the rate.
        ident + 11
    } else {
        return None;
    };
    let (channels, rate) = if bytes.starts_with(b"OggS") {
        (u16::from(*bytes.get(at)?), le_u32(bytes, at + 1)?)
    } else {
        let channels = u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?);
        (channels, le_u32(bytes, at + 2)?)
    };
    (channels > 0 && rate > 0).then_some((channels, rate))
}

fn le_u32(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

fn wav_ms(bytes: &[u8]) -> Option<u64> {
    let mut byte_rate = None;
    let mut at = 12;
    while let (Some(id), Some(size)) = (bytes.get(at..at + 4), le_u32(bytes, at + 4)) {
        let body = at + 8;
        let size = usize::try_from(size).ok()?;
        match id {
            b"fmt " => byte_rate = le_u32(bytes, body + 8),
            b"data" => {
                // A streamed file may claim more than it holds.
                let held = bytes.len().saturating_sub(body);
                let size = u64::try_from(size.min(held)).ok()?;
                let rate = u64::from(byte_rate.filter(|rate| *rate > 0)?);
                return Some(size * 1000 / rate);
            }
            _ => {}
        }
        // Chunks are padded to an even size.
        at = body.checked_add(size)?.checked_add(size & 1)?;
    }
    None
}

fn ogg_vorbis_ms(bytes: &[u8]) -> Option<u64> {
    // The first page holds the identification header: packet type 1, "vorbis", version, channels,
    // then the sample rate.
    let first_segments = usize::from(*bytes.get(26)?);
    let ident = 27 + first_segments;
    if bytes.get(ident..ident + 7) != Some(b"\x01vorbis") {
        return None;
    }
    let rate = u64::from(le_u32(bytes, ident + 12)?);
    if rate == 0 {
        return None;
    }
    // The last page's granule position is the sample count.
    let last = bytes.windows(4).rposition(|w| w == b"OggS")?;
    let granule = u64::from_le_bytes(bytes.get(last + 6..last + 14)?.try_into().ok()?);
    // All ones: no packet finishes on the page.
    (granule != u64::MAX).then(|| granule * 1000 / rate)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn wav(byte_rate: u32, data: usize) -> Vec<u8> {
        let mut out = b"RIFF\0\0\0\0WAVEfmt ".to_vec();
        out.extend(16u32.to_le_bytes());
        out.extend([1, 0, 1, 0]);
        out.extend(8000u32.to_le_bytes());
        out.extend(byte_rate.to_le_bytes());
        out.extend([2, 0, 16, 0]);
        out.extend(b"data");
        out.extend(u32::try_from(data).unwrap().to_le_bytes());
        out.extend(vec![0; data]);
        out
    }

    fn ogg(rate: u32, granule: u64) -> Vec<u8> {
        let mut out = b"OggS\0\x02".to_vec();
        out.extend([0; 8]);
        out.extend([0; 12]);
        out.extend([1, 30]);
        out.extend(b"\x01vorbis");
        out.extend(0u32.to_le_bytes());
        out.push(1);
        out.extend(rate.to_le_bytes());
        out.extend([0; 12]);
        out.extend(b"OggS\0\x04");
        out.extend(granule.to_le_bytes());
        out.extend([0; 12]);
        out
    }

    #[test]
    fn wav_length_comes_from_the_byte_rate() {
        assert_eq!(duration_ms(&wav(16_000, 24_000)), Some(1500));
        // A data chunk longer than the file counts what is there.
        let mut cut = wav(16_000, 16_000);
        cut.truncate(cut.len() - 8_000);
        assert_eq!(duration_ms(&cut), Some(500));
        assert_eq!(duration_ms(&wav(0, 100)), None);
    }

    #[test]
    fn ogg_vorbis_length_comes_from_the_last_granule() {
        assert_eq!(duration_ms(&ogg(44_100, 88_200)), Some(2000));
        assert_eq!(duration_ms(&ogg(44_100, u64::MAX)), None);
        assert_eq!(duration_ms(&ogg(0, 1)), None);
    }

    #[test]
    fn other_formats_are_not_measured() {
        assert_eq!(duration_ms(b"MThd"), None);
        assert_eq!(duration_ms(b""), None);
    }
}
