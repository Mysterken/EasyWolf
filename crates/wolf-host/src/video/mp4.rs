//! H.264 video in an ISO base media (`.mp4`) container: a first-party demuxer for the sample
//! tables of the first AVC video track, and the decoding of its frames with the pure-Rust
//! `rusty_h264-decoder`.
//!
//! The file is kept whole and only the sample index is built when it opens. Frames are decoded on
//! demand. Playing forward decodes every sample once: a stream with B-frames stores its frames out
//! of display order, so pictures decoded ahead of their turn wait in a small reorder cache. A jump
//! backwards, or past a later sync sample, restarts at the nearest sync sample at or before the
//! frame and decodes forward from there.

use std::collections::BTreeMap;
use std::sync::Arc;
use wolf_render::YuvFrame;
use wolf_render::yuv::{chroma_size, convert_row, packed_len};

use rusty_h264_decoder::Decoder;

use super::VideoError;
use super::headers::Info;

/// Largest width or height accepted, so the size arithmetic cannot overflow.
const MAX_DIMENSION: u32 = 1 << 15;

/// Most pictures held for later display. H.264 reorders by at most 16 frames, so only a damaged
/// stream reaches this.
const REORDER_CAPACITY: usize = 32;

/// Annex-B start code that precedes every NAL unit handed to the decoder.
const START_CODE: [u8; 4] = [0, 0, 0, 1];

/// One coded frame in the file.
#[derive(Debug, Clone, Copy)]
struct Sample {
    offset: u64,
    size: u32,
    /// Whether decoding can start here (a key frame).
    sync: bool,
}

/// One decoded 4:2:0 picture, kept as planes until it is shown.
struct Picture {
    width: usize,
    height: usize,
    y: Vec<u8>,
    u: Vec<u8>,
    v: Vec<u8>,
}

/// An H.264 MP4 held in memory.
pub(super) struct Mp4Video {
    info: Info,
    bytes: Vec<u8>,
    /// The samples in decoding order.
    samples: Vec<Sample>,
    /// The decoding-order index of each frame in display order.
    display_to_decode: Vec<usize>,
    /// The display index of each sample in decoding order.
    decode_to_display: Vec<usize>,
    /// Decoded pictures not yet past their display time, keyed by decoding-order index.
    reorder: BTreeMap<usize, Arc<Picture>>,
    /// Bytes of the length that precedes each NAL unit of a sample (1 to 4).
    length_size: usize,
    /// The SPS and PPS NAL units in Annex-B form, sent ahead of each key frame.
    parameter_sets: Vec<u8>,
    duration_ms: u64,
    decoder: Decoder,
    /// The sample last fed to the decoder.
    fed: Option<usize>,
    /// The display frame the picture was last asked to show.
    position: Option<usize>,
    /// The picture shown: the last one a seek found.
    shown: Option<Arc<Picture>>,
    /// [`Self::shown`] as RGBA, converted only when asked for.
    rgba: Vec<u8>,
    /// Whether `rgba` is of an earlier picture than [`Self::shown`].
    rgba_stale: bool,
    #[cfg(test)]
    pub(super) work: DecodeWork,
}

/// How much decoding the seeks of a video have cost.
#[cfg(test)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct DecodeWork {
    pub(super) restarts: usize,
    pub(super) samples: usize,
}

// ---- ISO base media boxes -----------------------------------------------------------------

/// A box: its type and where its payload lies in the file.
#[derive(Debug, Clone, Copy)]
struct BoxRef {
    kind: [u8; 4],
    start: usize,
    end: usize,
}

fn be16(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(
        bytes.get(at..at.checked_add(2)?)?.try_into().ok()?,
    ))
}

fn be32(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(
        bytes.get(at..at.checked_add(4)?)?.try_into().ok()?,
    ))
}

fn be64(bytes: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_be_bytes(
        bytes.get(at..at.checked_add(8)?)?.try_into().ok()?,
    ))
}

/// The boxes laid end to end in `bytes[start..end]`. A box that claims more than remains is cut
/// to the end; reading stops at a box too small to be one.
fn boxes(bytes: &[u8], start: usize, end: usize) -> Vec<BoxRef> {
    let end = end.min(bytes.len());
    let mut found = Vec::new();
    let mut at = start;
    while at
        .checked_add(8)
        .is_some_and(|header_end| header_end <= end)
    {
        let (Some(size), Some(kind)) = (be32(bytes, at), bytes.get(at + 4..at + 8)) else {
            break;
        };
        let Ok(kind) = <[u8; 4]>::try_from(kind) else {
            break;
        };
        let (header, total) = match size {
            0 => (8, end - at),
            1 => match be64(bytes, at + 8).and_then(|n| usize::try_from(n).ok()) {
                Some(total) => (16, total),
                None => break,
            },
            n => (8, n as usize),
        };
        if total < header {
            break;
        }
        let box_end = at.saturating_add(total).min(end);
        if at + header > box_end {
            break;
        }
        found.push(BoxRef {
            kind,
            start: at + header,
            end: box_end,
        });
        at = box_end;
    }
    found
}

fn children(bytes: &[u8], parent: BoxRef) -> Vec<BoxRef> {
    boxes(bytes, parent.start, parent.end)
}

fn child(bytes: &[u8], parent: BoxRef, kind: &[u8; 4]) -> Option<BoxRef> {
    children(bytes, parent)
        .into_iter()
        .find(|b| &b.kind == kind)
}

/// The payload of `b`.
fn payload(bytes: &[u8], b: BoxRef) -> &[u8] {
    &bytes[b.start..b.end]
}

// ---- sample tables ------------------------------------------------------------------------

/// `stsz` or `stz2`: the size of every sample.
fn sample_sizes(bytes: &[u8], stbl: BoxRef) -> Result<Vec<u32>, VideoError> {
    const BAD: VideoError = VideoError::Malformed("MP4 sample sizes");
    if let Some(stsz) = child(bytes, stbl, b"stsz") {
        let data = payload(bytes, stsz);
        let uniform = be32(data, 4).ok_or(BAD)?;
        let count = be32(data, 8).ok_or(BAD)? as usize;
        if uniform != 0 {
            // One size for all; the count is bounded by the file so a bad one cannot allocate.
            if count > bytes.len() {
                return Err(BAD);
            }
            return Ok(vec![uniform; count]);
        }
        let table = data.get(12..).ok_or(BAD)?;
        if table.len() / 4 < count {
            return Err(BAD);
        }
        return Ok(table
            .as_chunks::<4>()
            .0
            .iter()
            .take(count)
            .map(|&c| u32::from_be_bytes(c))
            .collect());
    }
    let stz2 = child(bytes, stbl, b"stz2").ok_or(BAD)?;
    let data = payload(bytes, stz2);
    let field = *data.get(7).ok_or(BAD)?;
    let count = be32(data, 8).ok_or(BAD)? as usize;
    let table = data.get(12..).ok_or(BAD)?;
    let sizes: Vec<u32> = match field {
        4 => table
            .iter()
            .flat_map(|&b| [u32::from(b >> 4), u32::from(b & 15)])
            .take(count)
            .collect(),
        8 => table.iter().take(count).map(|&b| u32::from(b)).collect(),
        16 => table
            .as_chunks::<2>()
            .0
            .iter()
            .take(count)
            .map(|&c| u32::from(u16::from_be_bytes(c)))
            .collect(),
        _ => return Err(BAD),
    };
    if sizes.len() < count {
        return Err(BAD);
    }
    Ok(sizes)
}

/// `stco` or `co64`: the file offset of every chunk.
fn chunk_offsets(bytes: &[u8], stbl: BoxRef) -> Result<Vec<u64>, VideoError> {
    const BAD: VideoError = VideoError::Malformed("MP4 chunk offsets");
    let (b, wide) = match child(bytes, stbl, b"stco") {
        Some(b) => (b, false),
        None => (child(bytes, stbl, b"co64").ok_or(BAD)?, true),
    };
    let data = payload(bytes, b);
    let count = be32(data, 4).ok_or(BAD)? as usize;
    let width = if wide { 8 } else { 4 };
    let table = data.get(8..).ok_or(BAD)?;
    if table.len() / width < count {
        return Err(BAD);
    }
    Ok((0..count)
        .filter_map(|i| {
            if wide {
                be64(table, i * 8)
            } else {
                be32(table, i * 4).map(u64::from)
            }
        })
        .collect())
}

/// `stsc`: runs of `(first chunk number, samples per chunk)`.
fn sample_to_chunk(bytes: &[u8], stbl: BoxRef) -> Result<Vec<(u32, u32)>, VideoError> {
    const BAD: VideoError = VideoError::Malformed("MP4 sample-to-chunk table");
    let data = payload(bytes, child(bytes, stbl, b"stsc").ok_or(BAD)?);
    let count = be32(data, 4).ok_or(BAD)? as usize;
    if data.len().saturating_sub(8) / 12 < count {
        return Err(BAD);
    }
    (0..count)
        .map(|i| Some((be32(data, 8 + i * 12)?, be32(data, 12 + i * 12)?)))
        .collect::<Option<_>>()
        .ok_or(BAD)
}

/// The `(count, value)` runs of `stts` or `ctts` (offsets read as signed).
fn runs(bytes: &[u8], stbl: BoxRef, kind: &[u8; 4]) -> Option<Result<Vec<(u32, i32)>, VideoError>> {
    const BAD: VideoError = VideoError::Malformed("MP4 time table");
    let b = child(bytes, stbl, kind)?;
    let data = payload(bytes, b);
    let table = || {
        let count = be32(data, 4)? as usize;
        if data.len().saturating_sub(8) / 8 < count {
            return None;
        }
        (0..count)
            .map(|i| Some((be32(data, 8 + i * 8)?, be32(data, 12 + i * 8)? as i32)))
            .collect::<Option<Vec<_>>>()
    };
    Some(table().ok_or(BAD))
}

/// Expands `(count, value)` runs to `len` values; a table that ends early leaves the rest at
/// `fill`.
fn expand(runs: &[(u32, i32)], len: usize, fill: i32) -> Vec<i32> {
    let mut out = Vec::with_capacity(len);
    for &(count, value) in runs {
        let room = len - out.len();
        out.extend(std::iter::repeat_n(value, (count as usize).min(room)));
    }
    out.resize(len, fill);
    out
}

/// The decoding-order index of each frame in display order, given the composition time of every
/// sample: frames sort by time and keep their decoding order when times are equal.
pub(super) fn display_order(composition_times: &[i64]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..composition_times.len()).collect();
    order.sort_by_key(|&i| (composition_times[i], i));
    order
}

// ---- the video track ----------------------------------------------------------------------

/// What an `avcC` record holds.
struct AvcConfig {
    length_size: usize,
    parameter_sets: Vec<u8>,
}

/// Reads an `avcC` record: the NAL length size and the SPS and PPS NAL units.
fn parse_avcc(data: &[u8]) -> Option<AvcConfig> {
    let length_size = usize::from(data.get(4)? & 3) + 1;
    let mut parameter_sets = Vec::new();
    let mut at = 5;
    let take = |at: &mut usize, parameter_sets: &mut Vec<u8>| -> Option<()> {
        let len = usize::from(be16(data, *at)?);
        let nal = data.get(*at + 2..*at + 2 + len)?;
        parameter_sets.extend_from_slice(&START_CODE);
        parameter_sets.extend_from_slice(nal);
        *at += 2 + len;
        Some(())
    };
    let sps_count = usize::from(data.get(at)? & 0x1F);
    at += 1;
    for _ in 0..sps_count {
        take(&mut at, &mut parameter_sets)?;
    }
    let pps_count = usize::from(*data.get(at)?);
    at += 1;
    for _ in 0..pps_count {
        take(&mut at, &mut parameter_sets)?;
    }
    (!parameter_sets.is_empty()).then_some(AvcConfig {
        length_size,
        parameter_sets,
    })
}

/// The first AVC sample entry of an `stsd`: the picture size and the decoder configuration.
fn avc_entry(bytes: &[u8], stbl: BoxRef) -> Option<(u32, u32, AvcConfig)> {
    let stsd = child(bytes, stbl, b"stsd")?;
    let entry = boxes(bytes, stsd.start + 8, stsd.end)
        .into_iter()
        .find(|e| matches!(&e.kind, b"avc1" | b"avc3"))?;
    let data = payload(bytes, entry);
    let width = u32::from(be16(data, 24)?);
    let height = u32::from(be16(data, 26)?);
    // A visual sample entry is 78 bytes of fields, then its child boxes.
    let avcc = boxes(bytes, entry.start + 78, entry.end)
        .into_iter()
        .find(|b| &b.kind == b"avcC")?;
    Some((width, height, parse_avcc(payload(bytes, avcc))?))
}

/// The media timescale of an `mdhd`.
fn timescale(bytes: &[u8], mdhd: BoxRef) -> Option<u32> {
    let data = payload(bytes, mdhd);
    let version = *data.first()?;
    be32(data, if version == 1 { 20 } else { 12 })
}

/// Everything one AVC video track yields.
struct Track {
    width: u32,
    height: u32,
    config: AvcConfig,
    samples: Vec<Sample>,
    /// The composition time of every sample.
    composition: Vec<i64>,
    /// Sum of the sample durations, in timescale units.
    total_time: u64,
    timescale: u32,
}

/// Reads one `trak`: `Ok(None)` when it is not an AVC video track.
fn read_track(bytes: &[u8], trak: BoxRef) -> Result<Option<Track>, VideoError> {
    let Some(mdia) = child(bytes, trak, b"mdia") else {
        return Ok(None);
    };
    let is_video = child(bytes, mdia, b"hdlr")
        .and_then(|hdlr| payload(bytes, hdlr).get(8..12))
        .is_some_and(|handler| handler == b"vide");
    if !is_video {
        return Ok(None);
    }
    let Some(stbl) = child(bytes, mdia, b"minf").and_then(|minf| child(bytes, minf, b"stbl"))
    else {
        return Ok(None);
    };
    let Some((width, height, config)) = avc_entry(bytes, stbl) else {
        return Ok(None);
    };
    let timescale = child(bytes, mdia, b"mdhd")
        .and_then(|mdhd| timescale(bytes, mdhd))
        .filter(|&t| t > 0)
        .ok_or(VideoError::Malformed("MP4 timescale"))?;

    let sizes = sample_sizes(bytes, stbl)?;
    let offsets = chunk_offsets(bytes, stbl)?;
    let to_chunk = sample_to_chunk(bytes, stbl)?;
    let mut samples = Vec::with_capacity(sizes.len());
    'chunks: for (index, &chunk_offset) in offsets.iter().enumerate() {
        let number = u32::try_from(index + 1).unwrap_or(u32::MAX);
        let per_chunk = to_chunk
            .iter()
            .rev()
            .find(|&&(first, _)| first <= number)
            .map_or(0, |&(_, per_chunk)| per_chunk);
        let mut offset = chunk_offset;
        for _ in 0..per_chunk {
            let Some(&size) = sizes.get(samples.len()) else {
                break 'chunks;
            };
            samples.push(Sample {
                offset,
                size,
                sync: true,
            });
            offset = offset.saturating_add(u64::from(size));
        }
    }
    if samples.is_empty() {
        return Err(VideoError::Malformed("MP4 has no samples"));
    }

    // Sync samples are listed by 1-based number; without the table every sample is one.
    if let Some(stss) = child(bytes, stbl, b"stss") {
        let data = payload(bytes, stss);
        let count = be32(data, 4).unwrap_or(0) as usize;
        for sample in &mut samples {
            sample.sync = false;
        }
        for i in 0..count.min(data.len().saturating_sub(8) / 4) {
            let number = be32(data, 8 + i * 4).unwrap_or(0) as usize;
            if let Some(sample) = number.checked_sub(1).and_then(|n| samples.get_mut(n)) {
                sample.sync = true;
            }
        }
    }

    let deltas = match runs(bytes, stbl, b"stts") {
        Some(runs) => expand(&runs?, samples.len(), 0),
        None => return Err(VideoError::Malformed("MP4 has no time table")),
    };
    let offsets = match runs(bytes, stbl, b"ctts") {
        Some(runs) => expand(&runs?, samples.len(), 0),
        None => vec![0; samples.len()],
    };
    let mut time = 0i64;
    let mut composition = Vec::with_capacity(samples.len());
    for (&delta, &offset) in deltas.iter().zip(&offsets) {
        composition.push(time + i64::from(offset));
        time += i64::from(delta.max(0));
    }
    Ok(Some(Track {
        width,
        height,
        config,
        samples,
        composition,
        total_time: u64::try_from(time).unwrap_or(0),
        timescale,
    }))
}

/// Divides both terms by their greatest common divisor.
fn reduced(num: u64, den: u64) -> (u64, u64) {
    let (mut a, mut b) = (num, den);
    while b != 0 {
        (a, b) = (b, a % b);
    }
    match (num.checked_div(a), den.checked_div(a)) {
        (Some(num), Some(den)) => (num, den),
        _ => (num, den),
    }
}

impl Mp4Video {
    /// Reads the sample tables of the first H.264 video track of an MP4 file.
    pub(super) fn open(bytes: &[u8]) -> Result<Self, VideoError> {
        let moov = boxes(bytes, 0, bytes.len())
            .into_iter()
            .find(|b| &b.kind == b"moov")
            .ok_or(VideoError::Malformed("MP4 has no movie box"))?;
        let mut track = None;
        for trak in children(bytes, moov)
            .into_iter()
            .filter(|b| &b.kind == b"trak")
        {
            if let Some(found) = read_track(bytes, trak)? {
                track = Some(found);
                break;
            }
        }
        let mut track = track.ok_or(VideoError::Unsupported("no H.264 video track"))?;
        if track.width == 0
            || track.height == 0
            || track.width > MAX_DIMENSION
            || track.height > MAX_DIMENSION
        {
            return Err(VideoError::Malformed("MP4 picture size"));
        }
        // A file cut short keeps the frames whose bytes it still has.
        let len = bytes.len() as u64;
        let whole = track
            .samples
            .iter()
            .take_while(|s| s.offset.saturating_add(u64::from(s.size)) <= len)
            .count();
        if whole == 0 {
            return Err(VideoError::Truncated);
        }
        track.samples.truncate(whole);
        track.composition.truncate(whole);

        let frames = track.samples.len() as u64;
        if track.total_time == 0 {
            return Err(VideoError::Malformed("MP4 has no duration"));
        }
        let timescale = u64::from(track.timescale);
        let (num, den) = reduced(frames * timescale, track.total_time);
        let (fps_num, fps_den) = match (u32::try_from(num), u32::try_from(den)) {
            (Ok(num), Ok(den)) => (num, den),
            // Odd rates fall back to the mean frame length.
            _ => (
                track.timescale,
                u32::try_from((track.total_time / frames).max(1)).unwrap_or(1),
            ),
        };
        let duration_ms = track
            .total_time
            .saturating_mul(1000)
            .checked_div(timescale)
            .unwrap_or(0);
        let display_to_decode = display_order(&track.composition);
        let mut decode_to_display = vec![0; display_to_decode.len()];
        for (display, &decode) in display_to_decode.iter().enumerate() {
            decode_to_display[decode] = display;
        }
        Ok(Self {
            info: Info::plain(track.width, track.height, fps_num, fps_den),
            bytes: bytes.to_vec(),
            display_to_decode,
            decode_to_display,
            reorder: BTreeMap::new(),
            samples: track.samples,
            length_size: track.config.length_size,
            parameter_sets: track.config.parameter_sets,
            duration_ms,
            decoder: Decoder::new(),
            fed: None,
            position: None,
            shown: None,
            rgba: Vec::new(),
            rgba_stale: false,
            #[cfg(test)]
            work: DecodeWork::default(),
        })
    }

    pub(super) fn info(&self) -> &Info {
        &self.info
    }

    pub(super) fn frame_count(&self) -> usize {
        self.samples.len()
    }

    pub(super) fn duration_ms(&self) -> u64 {
        self.duration_ms
    }

    pub(super) fn position(&self) -> Option<usize> {
        self.position
    }

    /// Sample `index` as an Annex-B access unit: each NAL unit behind a start code, and the
    /// parameter sets first when `with_parameter_sets`.
    fn access_unit(&self, index: usize, with_parameter_sets: bool) -> Option<Vec<u8>> {
        let sample = self.samples.get(index)?;
        let start = usize::try_from(sample.offset).ok()?;
        let data = self
            .bytes
            .get(start..start.checked_add(sample.size as usize)?)?;
        let mut unit = Vec::with_capacity(data.len() + 16);
        if with_parameter_sets {
            unit.extend_from_slice(&self.parameter_sets);
        }
        let mut at = 0;
        while at + self.length_size <= data.len() {
            let len = data[at..at + self.length_size]
                .iter()
                .fold(0usize, |acc, &b| (acc << 8) | usize::from(b));
            at += self.length_size;
            let Some(nal) = data.get(at..at.saturating_add(len)) else {
                break;
            };
            unit.extend_from_slice(&START_CODE);
            unit.extend_from_slice(nal);
            at += len;
        }
        Some(unit)
    }

    /// Shows display frame `index` (clamped to the last). A picture already decoded ahead of
    /// its turn costs no decoding; otherwise the decoder runs forward to the frame's sample. A
    /// frame that fails to decode leaves the previous picture.
    pub(super) fn seek(&mut self, index: usize) {
        let frame = index.min(self.samples.len() - 1);
        if self.position.replace(frame) == Some(frame) {
            return;
        }
        let target = self.display_to_decode[frame];
        let decode_to_display = &self.decode_to_display;
        self.reorder.retain(|&i, _| decode_to_display[i] >= frame);
        if !self.reorder.contains_key(&target) {
            self.decode_to(target, frame);
        }
        if let Some(picture) = self.reorder.get(&target)
            && holds_planes(
                (picture.width, picture.height),
                [&picture.y, &picture.u, &picture.v],
            )
        {
            self.shown = Some(Arc::clone(picture));
            self.rgba_stale = true;
        }
    }

    /// Decodes up to sample `target`, keeping every picture shown at display frame `frame` or
    /// later. The decoder carries on from the last sample it was fed when no sync sample lies in
    /// between; otherwise it restarts at the sync sample.
    fn decode_to(&mut self, target: usize, frame: usize) {
        let key = (0..=target)
            .rev()
            .find(|&i| self.samples[i].sync)
            .unwrap_or(0);
        let resume = self
            .fed
            .filter(|&fed| fed < target && key <= fed + 1)
            .map(|fed| fed + 1);
        if resume.is_none() {
            self.decoder = Decoder::new();
            self.reorder.clear();
            #[cfg(test)]
            {
                self.work.restarts += 1;
            }
        }
        for i in resume.unwrap_or(key)..=target {
            let first_after_restart = i == key && resume.is_none();
            let Some(unit) = self.access_unit(i, self.samples[i].sync || first_after_restart)
            else {
                continue;
            };
            #[cfg(test)]
            {
                self.work.samples += 1;
            }
            if let Ok(Some(decoded)) = self.decoder.decode(&unit)
                && self.decode_to_display[i] >= frame
            {
                let picture = Picture {
                    width: decoded.width,
                    height: decoded.height,
                    y: decoded.y,
                    u: decoded.u,
                    v: decoded.v,
                };
                self.keep(i, picture);
            }
        }
        self.fed = Some(target);
    }

    /// Adds a picture to the reorder cache, dropping the one due last when it is full.
    fn keep(&mut self, index: usize, picture: Picture) {
        self.reorder.insert(index, Arc::new(picture));
        if self.reorder.len() <= REORDER_CAPACITY {
            return;
        }
        let latest = self
            .reorder
            .keys()
            .copied()
            .max_by_key(|&i| self.decode_to_display[i]);
        if let Some(latest) = latest {
            self.reorder.remove(&latest);
        }
    }

    /// The picture of the last shown frame as top-down RGBA, `None` before any decoded.
    pub(super) fn rgba(&mut self) -> Option<&[u8]> {
        let picture = self.shown.as_ref()?;
        if self.rgba_stale {
            to_rgba(
                (picture.width, picture.height),
                [&picture.y, &picture.u, &picture.v],
                (self.info.width as usize, self.info.height as usize),
                &mut self.rgba,
            );
            self.rgba_stale = false;
        }
        Some(&self.rgba)
    }

    /// The picture of the last shown frame as the tightly packed 4:2:0 planes of the video's
    /// size in `buffer`, cropped as [`Self::rgba`] crops. `buffer` is given back before any
    /// picture decoded, and for one smaller than the video, which only RGBA pads.
    pub(super) fn planar(&self, mut buffer: Vec<u8>) -> Result<YuvFrame, Vec<u8>> {
        let (width, height) = (self.info.width, self.info.height);
        let Some(picture) = self
            .shown
            .as_ref()
            .filter(|picture| picture.width >= width as usize && picture.height >= height as usize)
        else {
            return Err(buffer);
        };
        buffer.clear();
        buffer.reserve(packed_len(width, height));
        let chroma = chroma_size(width, height);
        let source_chroma_width = picture.width.div_ceil(2);
        for (plane, stride, (columns, rows)) in [
            (&picture.y, picture.width, (width, height)),
            (&picture.u, source_chroma_width, chroma),
            (&picture.v, source_chroma_width, chroma),
        ] {
            for row in plane.chunks(stride).take(rows as usize) {
                buffer.extend_from_slice(&row[..columns as usize]);
            }
        }
        YuvFrame::from_packed(width, height, buffer).map_err(|_| Vec::new())
    }
}

/// Whether the planes hold a whole 4:2:0 picture of `size`.
fn holds_planes((width, height): (usize, usize), [luma, cb, cr]: [&[u8]; 3]) -> bool {
    let chroma = width.div_ceil(2) * height.div_ceil(2);
    luma.len() >= width * height && cb.len() >= chroma && cr.len() >= chroma
}

/// Converts a 4:2:0 picture of `source` size to opaque RGBA of `target` size, filling `out`. The
/// picture is cropped or padded with black where the two sizes differ. The matrix is the
/// video-range BT.601 one of [`convert_row`]. Whether the planes held a whole picture; `out`
/// is left alone when they did not.
pub(super) fn to_rgba(
    source: (usize, usize),
    [luma, cb, cr]: [&[u8]; 3],
    target: (usize, usize),
    out: &mut Vec<u8>,
) -> bool {
    const BLACK: [u8; 4] = [0, 0, 0, 255];
    let (src_w, src_h) = source;
    let chroma_w = src_w.div_ceil(2);
    if !holds_planes(source, [luma, cb, cr]) {
        return false;
    }
    // Every byte is written below, so what `out` held before does not matter.
    out.resize(target.0 * target.1 * 4, 0);
    if out.is_empty() {
        return true;
    }
    let shown = (src_w.min(target.0), src_h.min(target.1));
    for (y, row) in out.chunks_exact_mut(target.0 * 4).enumerate() {
        let (picture, padding) = row.split_at_mut(if y < shown.1 { shown.0 * 4 } else { 0 });
        padding.as_chunks_mut::<4>().0.fill(BLACK);
        if !picture.is_empty() {
            let chroma_at = (y / 2) * chroma_w;
            convert_row(
                &luma[y * src_w..],
                &cb[chroma_at..],
                &cr[chroma_at..],
                picture,
            );
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn planes_are_cropped_as_the_rgba_is_and_never_padded() {
        let file = crate::video::tests::containers::sample_mp4();
        let mut video = Mp4Video::open(&file).unwrap();
        video.seek(2);
        let decoded = (video.info.width, video.info.height);
        for size in [(31, 29), (30, 32), (1, 1)] {
            (video.info.width, video.info.height) = size;
            video.rgba_stale = true;
            let frame = video.planar(Vec::new()).unwrap();
            assert_eq!(frame.size(), size);
            let mut colors = Vec::new();
            frame.write_rgba(&mut colors);
            assert_eq!(
                video.rgba(),
                Some(bytemuck::cast_slice(&colors)),
                "{size:?}"
            );
        }
        // Black padding has no chroma of its own to carry it: only the RGBA has it.
        (video.info.width, video.info.height) = (decoded.0 + 1, decoded.1);
        assert!(video.planar(Vec::new()).is_err());
    }
}
