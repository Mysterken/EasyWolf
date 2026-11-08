//! Ogg Vorbis files whose comment header holds text that is not UTF-8.
//!
//! Some games ship music whose vendor string or tags are Shift-JIS bytes. Game.exe plays them;
//! the Vorbis decoders of `rodio` refuse a comment that is not UTF-8 (`Unrecognized format`).
//! [`repaired`] gives such a file back with every byte of a bad comment that is not ASCII
//! replaced by `?` and the CRC of the Ogg page recomputed, which the decoder then accepts. The
//! replacement keeps every length, so the page, its lacing and the rest of the stream stay as
//! they were.
//!
//! Only the page after the identification header is read, which is where the comment header
//! starts; a file whose comment header runs on into another page is left alone.

/// How an Ogg page starts.
const CAPTURE: &[u8; 4] = b"OggS";
/// The bytes of a page before its segment table: the capture pattern, version, header type,
/// granule position, serial number, sequence number, CRC and segment count.
const PAGE_HEADER_LEN: usize = 27;
/// Where the CRC sits in a page header.
const CRC_AT: usize = 22;
/// The start of the Vorbis comment header packet: packet type 3, then `vorbis`.
const COMMENT_MAGIC: &[u8; 7] = b"\x03vorbis";
/// The replacement for a byte that is not ASCII.
const REPLACEMENT: u8 = b'?';

/// `bytes` with the non-UTF-8 comments of its Vorbis comment header made ASCII, or `bytes`
/// itself when it is not an Ogg file or has nothing to repair.
pub fn repaired(mut bytes: Vec<u8>) -> Vec<u8> {
    if bytes.starts_with(CAPTURE) {
        repair_in_place(&mut bytes);
    }
    bytes
}

/// Makes the non-UTF-8 comments of the comment header in `bytes` ASCII and fixes the CRC of
/// its page. False when nothing was changed.
pub fn repair_in_place(bytes: &mut [u8]) -> bool {
    let Some(page) = second_page(bytes) else {
        return false;
    };
    let Some(comments) = comment_packet(bytes, &page) else {
        return false;
    };
    let mut changed = false;
    for range in comment_strings(bytes, comments) {
        let text = &mut bytes[range];
        if std::str::from_utf8(text).is_err() {
            for byte in text.iter_mut().filter(|byte| !byte.is_ascii()) {
                *byte = REPLACEMENT;
            }
            changed = true;
        }
    }
    if changed {
        let crc = ogg_crc(&bytes[page.start..page.end]);
        bytes[page.start + CRC_AT..page.start + CRC_AT + 4].copy_from_slice(&crc.to_le_bytes());
    }
    changed
}

/// A page of the file: where it starts, where its data starts, where it ends.
struct Page {
    start: usize,
    data: usize,
    end: usize,
    /// The data of its first packet, which a single segment table entry below 255 ends.
    first_packet_len: Option<usize>,
    continued: bool,
}

/// The page after the first one (the identification header's).
fn second_page(bytes: &[u8]) -> Option<Page> {
    let first = page_at(bytes, 0)?;
    page_at(bytes, first.end)
}

fn page_at(bytes: &[u8], start: usize) -> Option<Page> {
    let header = bytes.get(start..start.checked_add(PAGE_HEADER_LEN)?)?;
    if &header[..4] != CAPTURE {
        return None;
    }
    let segments = usize::from(header[PAGE_HEADER_LEN - 1]);
    let table = bytes.get(start + PAGE_HEADER_LEN..start + PAGE_HEADER_LEN + segments)?;
    let data = start + PAGE_HEADER_LEN + segments;
    let len: usize = table.iter().map(|&n| usize::from(n)).sum();
    let end = data.checked_add(len)?;
    if end > bytes.len() {
        return None;
    }
    // The first packet is the run of full segments (255) and the one short segment that ends it.
    let mut first = 0usize;
    let mut first_packet_len = None;
    for &lacing in table {
        first += usize::from(lacing);
        if lacing < 255 {
            first_packet_len = Some(first);
            break;
        }
    }
    Some(Page {
        start,
        data,
        end,
        first_packet_len,
        continued: header[5] & 1 != 0,
    })
}

/// The byte range of the comment header packet when it opens `page` and ends on it.
fn comment_packet(bytes: &[u8], page: &Page) -> Option<std::ops::Range<usize>> {
    if page.continued {
        return None;
    }
    let end = page.data.checked_add(page.first_packet_len?)?;
    let packet = page.data..end;
    (bytes.get(packet.start..packet.start + COMMENT_MAGIC.len())? == COMMENT_MAGIC)
        .then_some(packet)
}

/// The byte ranges of the vendor string and the user comments in the comment header `packet`.
/// Stops at the first length that does not fit, so a malformed header yields what came before.
fn comment_strings(bytes: &[u8], packet: std::ops::Range<usize>) -> Vec<std::ops::Range<usize>> {
    let mut found = Vec::new();
    let mut at = packet.start + COMMENT_MAGIC.len();
    let take = |at: &mut usize| -> Option<std::ops::Range<usize>> {
        let len_end = at.checked_add(4)?;
        let len = u32::from_le_bytes(bytes.get(*at..len_end)?.try_into().ok()?);
        let end = len_end.checked_add(usize::try_from(len).ok()?)?;
        (end <= packet.end).then(|| {
            *at = end;
            len_end..end
        })
    };
    let Some(vendor) = take(&mut at) else {
        return found;
    };
    found.push(vendor);
    let Some(count_end) = at.checked_add(4) else {
        return found;
    };
    let Some(count) = bytes
        .get(at..count_end)
        .and_then(|raw| <[u8; 4]>::try_from(raw).ok())
        .map(u32::from_le_bytes)
    else {
        return found;
    };
    at = count_end;
    for _ in 0..count {
        match take(&mut at) {
            Some(range) => found.push(range),
            None => break,
        }
    }
    found
}

/// The Ogg page checksum of `page`: CRC-32 with the polynomial `0x04C11DB7`, fed most
/// significant bit first, from 0, without a final xor, over the page with its CRC field taken
/// as zero.
fn ogg_crc(page: &[u8]) -> u32 {
    const TABLE: [u32; 256] = {
        let mut table = [0u32; 256];
        let mut n = 0u32;
        while n < 256 {
            let mut crc = n << 24;
            let mut bit = 0;
            while bit < 8 {
                crc = if crc & 0x8000_0000 != 0 {
                    (crc << 1) ^ 0x04C1_1DB7
                } else {
                    crc << 1
                };
                bit += 1;
            }
            table[n as usize] = crc;
            n += 1;
        }
        table
    };
    let crc_field = CRC_AT..CRC_AT + 4;
    page.iter().enumerate().fold(0u32, |crc, (i, &byte)| {
        let byte = if crc_field.contains(&i) { 0 } else { byte };
        (crc << 8) ^ TABLE[usize::from((crc >> 24) as u8 ^ byte)]
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    /// The CRC of a page, bit by bit, as the Ogg specification describes it.
    fn reference_crc(page: &[u8]) -> u32 {
        let mut crc = 0u32;
        for (i, &byte) in page.iter().enumerate() {
            let byte = if (CRC_AT..CRC_AT + 4).contains(&i) {
                0
            } else {
                byte
            };
            crc ^= u32::from(byte) << 24;
            for _ in 0..8 {
                crc = if crc & 0x8000_0000 != 0 {
                    (crc << 1) ^ 0x04C1_1DB7
                } else {
                    crc << 1
                };
            }
        }
        crc
    }

    /// An Ogg page of one packet `payload` (under 255 bytes) with a valid CRC.
    fn page(sequence: u32, payload: &[u8]) -> Vec<u8> {
        assert!(payload.len() < 255);
        let mut out = b"OggS".to_vec();
        out.push(0); // version
        out.push(0); // header type
        out.extend(0u64.to_le_bytes()); // granule position
        out.extend(1u32.to_le_bytes()); // serial number
        out.extend(sequence.to_le_bytes());
        out.extend(0u32.to_le_bytes()); // CRC, filled below
        out.push(1); // one segment
        out.push(u8::try_from(payload.len()).unwrap());
        out.extend(payload);
        let crc = reference_crc(&out);
        out[CRC_AT..CRC_AT + 4].copy_from_slice(&crc.to_le_bytes());
        out
    }

    fn comment_header(vendor: &[u8], comments: &[&[u8]]) -> Vec<u8> {
        let mut out = COMMENT_MAGIC.to_vec();
        out.extend(u32::try_from(vendor.len()).unwrap().to_le_bytes());
        out.extend(vendor);
        out.extend(u32::try_from(comments.len()).unwrap().to_le_bytes());
        for comment in comments {
            out.extend(u32::try_from(comment.len()).unwrap().to_le_bytes());
            out.extend(*comment);
        }
        out.push(1); // framing bit
        out
    }

    fn file(vendor: &[u8], comments: &[&[u8]]) -> Vec<u8> {
        let mut ident = b"\x01vorbis".to_vec();
        ident.extend([0; 23]);
        let mut out = page(0, &ident);
        out.extend(page(1, &comment_header(vendor, comments)));
        out.extend(page(2, b"\x05vorbis setup stands in"));
        out
    }

    fn crc_of_page(bytes: &[u8], start: usize) -> (u32, u32) {
        let page = page_at(bytes, start).unwrap();
        let stored = u32::from_le_bytes(
            bytes[start + CRC_AT..start + CRC_AT + 4]
                .try_into()
                .unwrap(),
        );
        (stored, reference_crc(&bytes[start..page.end]))
    }

    #[test]
    fn the_crc_matches_the_bitwise_definition() {
        let bytes = file(b"Xiph", &[b"TITLE=x"]);
        let page = page_at(&bytes, 0).unwrap();
        assert_eq!(
            ogg_crc(&bytes[..page.end]),
            reference_crc(&bytes[..page.end])
        );
    }

    #[test]
    fn a_shift_jis_vendor_string_is_made_ascii_and_the_page_keeps_a_valid_crc() {
        // "Xiph" then the Shift-JIS bytes of a Japanese encoder's name.
        let vendor = b"Xiph \x83\x74\x83\x42 libVorbis";
        let good: &[u8] = b"LOOPSTART=100";
        let original = file(vendor, &[good]);
        let second = page_at(&original, page_at(&original, 0).unwrap().end).unwrap();
        assert_ne!(crc_of_page(&original, second.start).0, 0);

        let fixed = repaired(original.clone());
        assert_ne!(fixed, original);
        assert_eq!(fixed.len(), original.len());
        let packet = comment_packet(&fixed, &page_at(&fixed, second.start).unwrap()).unwrap();
        let strings = comment_strings(&fixed, packet);
        assert_eq!(&fixed[strings[0].clone()], b"Xiph ?t?B libVorbis");
        assert_eq!(&fixed[strings[1].clone()], good);
        let (stored, computed) = crc_of_page(&fixed, second.start);
        assert_eq!(stored, computed);
        // The other pages were not touched.
        assert_eq!(fixed[..second.start], original[..second.start]);
        assert_eq!(fixed[second.end..], original[second.end..]);
        // A second pass has nothing left to repair.
        assert_eq!(repaired(fixed.clone()), fixed);
    }

    #[test]
    fn only_the_comments_that_are_not_utf8_change() {
        // A UTF-8 title stays; the tag after it is Shift-JIS.
        let utf8 = "TITLE=\u{97f3}".as_bytes();
        let sjis: &[u8] = b"ARTIST=\x8e\xa0";
        let fixed = repaired(file(b"Xiph", &[utf8, sjis]));
        let page = page_at(&fixed, page_at(&fixed, 0).unwrap().end).unwrap();
        let strings = comment_strings(&fixed, comment_packet(&fixed, &page).unwrap());
        assert_eq!(&fixed[strings[1].clone()], utf8);
        assert_eq!(&fixed[strings[2].clone()], b"ARTIST=??");
    }

    #[test]
    fn a_clean_file_and_other_data_come_back_as_they_were() {
        let clean = file(b"Xiph.Org libVorbis I", &[b"TITLE=x"]);
        assert_eq!(repaired(clean.clone()), clean);
        assert_eq!(repaired(b"RIFF....WAVE".to_vec()), b"RIFF....WAVE");
        assert_eq!(repaired(Vec::new()), Vec::<u8>::new());
        // Cut short, or with a length that runs past the packet: left alone.
        let mut cut = file(b"Xiph \x83", &[]);
        cut.truncate(60);
        assert_eq!(repaired(cut.clone()), cut);
        let mut lying = file(b"Xiph \x83", &[]);
        let second = page_at(&lying, page_at(&lying, 0).unwrap().end).unwrap();
        lying[second.data + COMMENT_MAGIC.len()..second.data + COMMENT_MAGIC.len() + 4]
            .copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(repaired(lying.clone()), lying);
    }
}
