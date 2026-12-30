//! Uncompressed AVI (`.avi`): a RIFF reader for the stream headers and the `movi` frame chunks,
//! and the conversion of one 24-bit or 32-bit `BI_RGB` frame at a time to top-down RGBA.
//!
//! The file is kept whole; only an index of where each frame's bytes lie is built when it opens,
//! so just the frame being shown is ever converted.

use super::VideoError;
use super::headers::Info;

/// Largest width or height accepted, so the size arithmetic cannot overflow.
const MAX_DIMENSION: u32 = 1 << 15;

/// An uncompressed AVI held in memory.
pub(super) struct AviVideo {
    info: Info,
    bytes: Vec<u8>,
    /// Offset and size of the data of each video frame chunk, in file order.
    chunks: Vec<(usize, usize)>,
    /// Bytes per pixel in the file: 3 (BGR) or 4 (BGRA).
    bytes_per_pixel: usize,
    /// Whether the rows run top to bottom (a negative height) rather than bottom to top.
    top_down: bool,
    duration_ms: u64,
    /// The frame the picture was last asked to show.
    position: Option<usize>,
    /// The chunk whose pixels `rgba` holds.
    converted: Option<usize>,
    rgba: Vec<u8>,
    /// Whether every pixel of `rgba` is fully opaque.
    opaque: bool,
}

/// The fields of a `BITMAPINFOHEADER` the decoder uses.
struct Format {
    width: u32,
    height: u32,
    top_down: bool,
    bit_count: u16,
}

/// What one pass over the file collects.
#[derive(Default)]
struct Scan {
    /// Microseconds per frame from the main header.
    micros_per_frame: u32,
    /// Streams seen so far (the number of `strl` lists).
    streams: usize,
    /// The first video stream: its number, rate and scale, and format.
    video: Option<(usize, u32, u32, Option<Format>)>,
    /// Every `NNdb` / `NNdc` chunk: the stream number and the data's offset and size.
    frames: Vec<(usize, usize, usize)>,
}

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(
        bytes.get(at..at.checked_add(2)?)?.try_into().ok()?,
    ))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        bytes.get(at..at.checked_add(4)?)?.try_into().ok()?,
    ))
}

/// One RIFF chunk: its tag, the offset and size of its data and the offset of the next chunk.
struct Chunk {
    tag: [u8; 4],
    start: usize,
    size: usize,
    next: usize,
}

/// The chunk at `at` of `bytes[..end]`; `None` where fewer than a header's bytes remain. A size
/// that runs past `end` is kept as declared, so the caller can tell a cut chunk from a whole one.
fn chunk_at(bytes: &[u8], at: usize, end: usize) -> Option<Chunk> {
    let header_end = at.checked_add(8).filter(|&e| e <= end.min(bytes.len()))?;
    let tag: [u8; 4] = bytes.get(at..at + 4)?.try_into().ok()?;
    let size = usize::try_from(u32_at(bytes, at + 4)?).ok()?;
    let next = header_end.checked_add(size)?.checked_add(size & 1)?;
    Some(Chunk {
        tag,
        start: header_end,
        size,
        next,
    })
}

impl Scan {
    /// Walks the chunks in `bytes[at..end]`, descending into `LIST`s.
    fn walk(&mut self, bytes: &[u8], mut at: usize, end: usize) {
        while let Some(chunk) = chunk_at(bytes, at, end) {
            let limit = end.min(bytes.len());
            // A list cut short still holds the chunks before the cut; any other chunk cut
            // short is lost with everything after it.
            let data_end = chunk.start.saturating_add(chunk.size).min(limit);
            if &chunk.tag != b"LIST" && chunk.start.saturating_add(chunk.size) > limit {
                return;
            }
            match &chunk.tag {
                b"LIST" => self.list(bytes, &chunk, data_end),
                b"avih" => self.micros_per_frame = u32_at(bytes, chunk.start).unwrap_or(0),
                b"strh" => self.stream_header(bytes, &chunk),
                b"strf" => self.stream_format(bytes, &chunk),
                tag => self.frame_chunk(tag, &chunk),
            }
            at = chunk.next;
        }
    }

    /// A `LIST`: the header, stream and movie lists (and the record groups of a movie) are
    /// walked; any other list is skipped.
    fn list(&mut self, bytes: &[u8], chunk: &Chunk, data_end: usize) {
        let Some(kind) = bytes.get(chunk.start..chunk.start + 4) else {
            return;
        };
        if !matches!(kind, b"hdrl" | b"strl" | b"movi" | b"rec ") {
            return;
        }
        if kind == b"strl" {
            self.streams += 1;
        }
        self.walk(bytes, chunk.start + 4, data_end);
    }

    /// `strh`: a video stream's type, scale and rate (the first video stream wins).
    fn stream_header(&mut self, bytes: &[u8], chunk: &Chunk) {
        let is_video = bytes.get(chunk.start..chunk.start + 4) == Some(b"vids");
        if is_video && self.video.is_none() && self.streams > 0 {
            let scale = u32_at(bytes, chunk.start + 20).unwrap_or(0);
            let rate = u32_at(bytes, chunk.start + 24).unwrap_or(0);
            self.video = Some((self.streams - 1, rate, scale, None));
        }
    }

    /// `strf` of the video stream: its `BITMAPINFOHEADER`.
    fn stream_format(&mut self, bytes: &[u8], chunk: &Chunk) {
        let Some((index, _, _, format @ None)) = &mut self.video else {
            return;
        };
        if *index + 1 != self.streams {
            return;
        }
        let at = chunk.start;
        let (Some(width), Some(height), Some(bit_count), Some(compression)) = (
            u32_at(bytes, at + 4),
            u32_at(bytes, at + 8),
            u16_at(bytes, at + 14),
            u32_at(bytes, at + 16),
        ) else {
            return;
        };
        // BI_RGB is stored as 0; any other value is a codec this decoder lacks. A marker keeps
        // the compressed case apart from a missing header.
        let signed_height = height.cast_signed();
        *format = Some(Format {
            width,
            height: signed_height.unsigned_abs(),
            top_down: signed_height < 0,
            bit_count: if compression == 0 { bit_count } else { 0 },
        });
    }

    /// A chunk inside `movi`: the video frames are tagged `NNdb` or `NNdc`.
    fn frame_chunk(&mut self, tag: &[u8; 4], chunk: &Chunk) {
        let digits = [tag[0], tag[1]];
        if !digits.iter().all(u8::is_ascii_digit)
            || tag[2] != b'd'
            || !matches!(tag[3], b'b' | b'c')
        {
            return;
        }
        let stream = usize::from(digits[0] - b'0') * 10 + usize::from(digits[1] - b'0');
        self.frames.push((stream, chunk.start, chunk.size));
    }
}

/// Divides both terms by their greatest common divisor.
fn reduced(num: u32, den: u32) -> (u32, u32) {
    let (mut a, mut b) = (num, den);
    while b != 0 {
        (a, b) = (b, a % b);
    }
    match (num.checked_div(a), den.checked_div(a)) {
        (Some(num), Some(den)) => (num, den),
        _ => (num, den),
    }
}

impl AviVideo {
    /// Reads the stream headers and indexes the frames of an uncompressed AVI.
    pub(super) fn open(bytes: &[u8]) -> Result<Self, VideoError> {
        if bytes.len() < 12 || &bytes[..4] != b"RIFF" || &bytes[8..12] != b"AVI " {
            return Err(VideoError::UnknownFormat);
        }
        let mut scan = Scan::default();
        scan.walk(bytes, 12, bytes.len());
        let (index, rate, scale, format) =
            scan.video.ok_or(VideoError::Malformed("no video stream"))?;
        let format = format.ok_or(VideoError::Malformed("no video format"))?;
        if !matches!(format.bit_count, 24 | 32) {
            return Err(VideoError::Unsupported("AVI pixel format"));
        }
        if format.width == 0
            || format.height == 0
            || format.width > MAX_DIMENSION
            || format.height > MAX_DIMENSION
        {
            return Err(VideoError::Malformed("AVI picture size"));
        }
        let chunks: Vec<(usize, usize)> = scan
            .frames
            .iter()
            .filter(|&&(stream, _, _)| stream == index)
            .map(|&(_, start, size)| (start, size))
            .collect();
        if chunks.is_empty() {
            return Err(VideoError::Malformed("no frames"));
        }
        let (fps_num, fps_den) = if rate > 0 && scale > 0 {
            reduced(rate, scale)
        } else if scan.micros_per_frame > 0 {
            reduced(1_000_000, scan.micros_per_frame)
        } else {
            return Err(VideoError::Malformed("no frame rate"));
        };
        let duration_ms =
            u64::try_from(chunks.len()).unwrap_or(u64::MAX) * 1000 * u64::from(fps_den)
                / u64::from(fps_num);
        Ok(Self {
            info: Info::plain(format.width, format.height, fps_num, fps_den),
            bytes: bytes.to_vec(),
            chunks,
            bytes_per_pixel: usize::from(format.bit_count / 8),
            top_down: format.top_down,
            duration_ms,
            position: None,
            converted: None,
            rgba: Vec::new(),
            opaque: false,
        })
    }

    pub(super) fn info(&self) -> &Info {
        &self.info
    }

    pub(super) fn frame_count(&self) -> usize {
        self.chunks.len()
    }

    pub(super) fn duration_ms(&self) -> u64 {
        self.duration_ms
    }

    pub(super) fn position(&self) -> Option<usize> {
        self.position
    }

    /// Bytes of one row in the file: the pixels padded to a multiple of four.
    fn stride(&self) -> usize {
        (self.info.width as usize * self.bytes_per_pixel).next_multiple_of(4)
    }

    /// Shows frame `index` (clamped to the last). An empty or cut frame chunk is a dropped frame:
    /// the picture is the nearest frame before it that has its bytes.
    pub(super) fn seek(&mut self, index: usize) {
        let target = index.min(self.chunks.len() - 1);
        self.position = Some(target);
        let needed = self.stride() * self.info.height as usize;
        let Some(source) = (0..=target).rev().find(|&i| self.chunks[i].1 >= needed) else {
            return;
        };
        if self.converted == Some(source) {
            return;
        }
        let (start, _) = self.chunks[source];
        let Some(data) = self.bytes.get(start..start + needed) else {
            return;
        };
        self.opaque = convert(
            data,
            (self.info.width as usize, self.info.height as usize),
            self.bytes_per_pixel,
            self.top_down,
            &mut self.rgba,
        );
        self.converted = Some(source);
    }

    /// The picture of the last shown frame as top-down RGBA, `None` before any.
    pub(super) fn rgba(&mut self) -> Option<&[u8]> {
        self.converted.map(|_| &self.rgba[..])
    }

    /// Whether every pixel of [`Self::rgba`] is fully opaque.
    pub(super) fn is_opaque(&self) -> bool {
        self.opaque
    }
}

/// Converts one frame of padded BGR or BGRA rows to top-down RGBA in `out`; whether every pixel
/// came out fully opaque. A 32-bit frame whose alpha
/// bytes are all zero is the usual "unused byte" layout of `BI_RGB` and reads as opaque; one with
/// any alpha keeps it.
fn convert(
    data: &[u8],
    (width, height): (usize, usize),
    bytes_per_pixel: usize,
    top_down: bool,
    out: &mut Vec<u8>,
) -> bool {
    let stride = (width * bytes_per_pixel).next_multiple_of(4);
    out.clear();
    out.reserve(width * height * 4);
    let (mut any_alpha, mut all_opaque) = (false, true);
    for dy in 0..height {
        let row = if top_down { dy } else { height - 1 - dy };
        let line = &data[row * stride..row * stride + width * bytes_per_pixel];
        for pixel in line.chunks_exact(bytes_per_pixel) {
            let alpha = pixel.get(3).copied().unwrap_or(255);
            any_alpha |= alpha != 0;
            all_opaque &= alpha == 255;
            out.extend_from_slice(&[pixel[2], pixel[1], pixel[0], alpha]);
        }
    }
    if bytes_per_pixel == 4 && !any_alpha {
        for pixel in out.as_chunks_mut::<4>().0 {
            pixel[3] = 255;
        }
        all_opaque = true;
    }
    all_opaque
}
