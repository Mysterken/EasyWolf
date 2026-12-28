//! Pure-Rust decoders of the video formats a game can ship, and the player that paces them by the
//! engine's 60 Hz frames: Ogg Theora (`.ogv`, built on the `ogg` demuxer), H.264 in an MP4
//! container (`.mp4`, with an optional AAC audio track) and uncompressed AVI (`.avi`).
//!
//! Nothing here touches the operating system: a video is opened from its
//! bytes, so the decoders run unchanged on desktop, Android, iOS and the web.

#![forbid(unsafe_code)]
#![cfg_attr(not(any(test, feature = "test-support")), deny(missing_docs))]
// Complexity gates (thresholds in the root clippy.toml). A flat table that
// cannot be split takes `#[allow(clippy::lint, reason = "...")]` on the function itself.
#![cfg_attr(
    not(test),
    deny(
        clippy::cognitive_complexity,
        clippy::too_many_lines,
        clippy::excessive_nesting,
        clippy::large_types_passed_by_value,
        clippy::large_stack_arrays
    )
)]
// Test code is outside the complexity gates.
#![cfg_attr(
    test,
    allow(
        clippy::excessive_nesting,
        reason = "test code is outside the complexity gates"
    )
)]

mod aac;
mod avi;
mod bits;
mod frame;
mod headers;
mod huffman;
mod layout;
mod mp4;
mod player;
mod recon;
#[cfg(test)]
mod tests;

#[cfg(any(test, feature = "test-support"))]
pub mod fixtures;

use std::fmt;
use std::io::Cursor;

use wolf_render::YuvFrame;

pub use aac::DecodedVideoAudio;
pub use headers::Info;
pub use player::VideoPlayer;
#[cfg(not(target_arch = "wasm32"))]
pub use player::{PlaybackClock, seq_to_frame};

use bits::BitReader;
use headers::Setup;
use layout::Layout;

/// Why a video could not be opened or a frame could not be decoded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VideoError {
    /// The packet ended before the data it announced.
    Truncated,
    /// The data breaks a rule of the format.
    Malformed(&'static str),
    /// The data is valid but uses a feature the decoder lacks.
    Unsupported(&'static str),
    /// The stream is not an Ogg Theora stream.
    NotTheora,
    /// The bytes start with none of the signatures of a supported container.
    UnknownFormat,
    /// An inter frame came before any key frame.
    NoReference,
}

impl fmt::Display for VideoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated => write!(f, "video data is truncated"),
            Self::Malformed(what) => write!(f, "malformed video data ({what})"),
            Self::Unsupported(what) => write!(f, "unsupported video feature ({what})"),
            Self::NotTheora => write!(f, "not an Ogg Theora stream"),
            Self::UnknownFormat => write!(f, "not an Ogg, MP4 or AVI video"),
            Self::NoReference => write!(f, "inter frame without a key frame"),
        }
    }
}

impl std::error::Error for VideoError {}

/// The state of a Theora frame decoder: the reference frames and the scratch
/// tables of the frame being decoded, all kept between frames.
pub struct Decoder {
    info: Info,
    setup: Setup,
    layout: Layout,
    /// The previous frame (the reference of most inter blocks), by plane.
    prev: [Vec<u8>; 3],
    /// The golden frame, by plane.
    gold: [Vec<u8>; 3],
    /// The frame being reconstructed, by plane.
    rec: [Vec<u8>; 3],
    /// Whether a key frame has been decoded.
    has_reference: bool,
    bcoded: Vec<bool>,
    modes: Vec<u8>,
    mvs: Vec<(i32, i32)>,
    qiis: Vec<u8>,
    coeffs: Vec<[i16; 64]>,
    tis: Vec<u8>,
    ncoeffs: Vec<u8>,
    /// The visible picture of the last decoded frame, top-down RGBA.
    rgba: Vec<u8>,
    /// Lists a frame's decoding fills and empties, kept for their allocations.
    scratch: Scratch,
    /// Whether `rgba` is out of date.
    rgba_stale: bool,
}

/// Lists a frame's decoding fills and empties: kept on the [`Decoder`] so the frames after the
/// first allocate none of them. Their contents never outlive the step that fills them.
#[derive(Debug, Default)]
struct Scratch {
    /// Run-length coded flags: the superblocks' partial and whole flags and the blocks' own.
    runs: [Vec<bool>; 3],
    /// Block indices: the coded blocks, or those of a quantizer index.
    blocks: Vec<usize>,
    /// The reference frame of each block.
    refs: Vec<u8>,
}

impl Decoder {
    /// A decoder for the stream described by the identification and setup
    /// header packets.
    pub fn new(info_packet: &[u8], setup_packet: &[u8]) -> Result<Self, VideoError> {
        let info = headers::parse_info(info_packet)?;
        let setup = headers::parse_setup(setup_packet)?;
        Ok(Self::with_headers(info, setup))
    }

    fn with_headers(info: Info, setup: Setup) -> Self {
        let layout = Layout::new(&info);
        let planes = |layout: &Layout| {
            [
                vec![0u8; layout.planes[0].width * layout.planes[0].height],
                vec![0u8; layout.planes[1].width * layout.planes[1].height],
                vec![0u8; layout.planes[2].width * layout.planes[2].height],
            ]
        };
        Self {
            prev: planes(&layout),
            gold: planes(&layout),
            rec: planes(&layout),
            info,
            setup,
            layout,
            has_reference: false,
            bcoded: Vec::new(),
            modes: Vec::new(),
            mvs: Vec::new(),
            qiis: Vec::new(),
            coeffs: Vec::new(),
            tis: Vec::new(),
            ncoeffs: Vec::new(),
            rgba: Vec::new(),
            rgba_stale: true,
            scratch: Scratch::default(),
        }
    }

    /// The stream's geometry and timing.
    pub fn info(&self) -> &Info {
        &self.info
    }

    /// Forgets the reference frames: the next packet must be a key frame.
    pub fn reset(&mut self) {
        self.has_reference = false;
        self.rgba_stale = true;
    }

    /// Decodes one frame packet (an empty one repeats the previous frame).
    ///
    /// On an error the reference frames are as they were before the call.
    pub fn decode_packet(&mut self, packet: &[u8]) -> Result<(), VideoError> {
        let empty = packet.is_empty();
        let mut reader = BitReader::new(packet);
        let header = self.read_header(&mut reader, empty)?;
        if header.inter && !self.has_reference {
            return Err(VideoError::NoReference);
        }
        self.read_coded_flags(&mut reader, header.inter, empty)?;
        if empty {
            self.modes.clear();
            self.modes.resize(self.layout.macroblocks.len(), 0);
        } else {
            self.read_modes(&mut reader, header.inter)?;
            self.read_vectors(&mut reader, header.inter)?;
            self.read_quantizer_indices(&mut reader, header.nqis)?;
            self.read_coefficients(&mut reader)?;
            self.undo_dc_prediction();
        }
        self.reconstruct(&header);
        self.loop_filter(&header);
        if !header.inter {
            for plane in 0..3 {
                self.gold[plane].copy_from_slice(&self.rec[plane]);
            }
        }
        std::mem::swap(&mut self.prev, &mut self.rec);
        self.has_reference = true;
        self.rgba_stale = true;
        Ok(())
    }

    /// The visible picture of the last decoded frame as top-down RGBA bytes
    /// (`width * height * 4`), or `None` before any frame was decoded.
    pub fn rgba(&mut self) -> Option<&[u8]> {
        if !self.has_reference {
            return None;
        }
        if self.rgba_stale {
            self.convert_to_rgba();
            self.rgba_stale = false;
        }
        Some(&self.rgba)
    }
}

/// The three header packets and the frame packets of one Theora stream.
struct TheoraVideo {
    decoder: Decoder,
    packets: Vec<Vec<u8>>,
    /// Frames decoded so far from the start.
    decoded: usize,
    duration_ms: u64,
}

/// The first bytes of the identification header packet.
const INFO_MAGIC: [u8; 7] = [0x80, b't', b'h', b'e', b'o', b'r', b'a'];

impl TheoraVideo {
    /// Opens the first Theora stream of an Ogg file held in memory.
    fn open(bytes: &[u8]) -> Result<Self, VideoError> {
        let mut reader = ogg::PacketReader::new(Cursor::new(bytes));
        let mut serial = None;
        let mut headers: Vec<Vec<u8>> = Vec::new();
        let mut packets: Vec<Vec<u8>> = Vec::new();
        let mut last_granule = None;
        loop {
            let packet = match reader.read_packet() {
                Ok(Some(packet)) => packet,
                Ok(None) => break,
                // A damaged tail still leaves the frames before it.
                Err(_) if !packets.is_empty() => break,
                Err(_) => return Err(VideoError::NotTheora),
            };
            if serial.is_none() && packet.data.starts_with(&INFO_MAGIC) {
                serial = Some(packet.stream_serial());
            }
            if serial != Some(packet.stream_serial()) {
                continue;
            }
            if packet.last_in_page() {
                let granule = packet.absgp_page();
                // All ones means no packet ended on that page.
                if granule < (1 << 62) {
                    last_granule = Some(granule);
                }
            }
            if headers.len() < 3 {
                headers.push(packet.data);
            } else {
                packets.push(packet.data);
            }
        }
        let [info_packet, _comment, setup_packet] =
            <[Vec<u8>; 3]>::try_from(headers).map_err(|_| VideoError::NotTheora)?;
        let decoder = Decoder::new(&info_packet, &setup_packet)?;
        if packets.is_empty() {
            return Err(VideoError::Malformed("no frames"));
        }
        let info = decoder.info();
        let revision = info_packet.get(9).copied().unwrap_or(1);
        let declared =
            last_granule.and_then(|granule| granule_frames(granule, info.keyframe_shift, revision));
        let frames = declared.map_or(packets.len(), |declared| declared.min(packets.len()).max(1));
        packets.truncate(frames);
        let duration_ms =
            u64::try_from(frames).unwrap_or(u64::MAX) * 1000 * u64::from(info.fps_den)
                / u64::from(info.fps_num);
        Ok(Self {
            decoder,
            packets,
            decoded: 0,
            duration_ms,
        })
    }

    /// The stream's geometry and timing.
    fn info(&self) -> &Info {
        self.decoder.info()
    }

    /// How many frames the video has.
    fn frame_count(&self) -> usize {
        self.packets.len()
    }

    /// The length of the video in milliseconds.
    fn duration_ms(&self) -> u64 {
        self.duration_ms
    }

    /// Brings the decoder to frame `index` (clamped to the last frame),
    /// decoding forward from the last decoded frame or from the start when
    /// `index` lies behind it. A frame that cannot be decoded is skipped, so
    /// the picture stays as the frame before it left it.
    fn seek(&mut self, index: usize) {
        let target = index.min(self.packets.len() - 1);
        if self.decoded > target + 1 {
            self.decoder.reset();
            self.decoded = 0;
        }
        while self.decoded <= target {
            // A frame the decoder rejects leaves the previous one in place.
            let _ = self.decoder.decode_packet(&self.packets[self.decoded]);
            self.decoded += 1;
        }
    }

    /// The index of the frame the decoder is at, if it decoded any.
    fn position(&self) -> Option<usize> {
        self.decoded.checked_sub(1)
    }

    /// The decoded picture as top-down RGBA bytes, `None` until a key frame
    /// decoded.
    fn rgba(&mut self) -> Option<&[u8]> {
        self.decoder.rgba()
    }
}

/// The number of frames a last-page granule position stands for.
fn granule_frames(granule: u64, keyframe_shift: u32, revision: u8) -> Option<usize> {
    let key = granule.checked_shr(keyframe_shift)?;
    let inter = granule & ((1u64 << keyframe_shift) - 1);
    let count = key + inter + u64::from(revision == 0);
    usize::try_from(count).ok().filter(|&count| count > 0)
}

/// The decoder behind a [`Video`].
enum Backend {
    Theora(Box<TheoraVideo>),
    Mp4(Box<mp4::Mp4Video>),
    Avi(Box<avi::AviVideo>),
}

/// A video held in memory, in any supported container: Ogg Theora (`.ogv`), H.264 in MP4 (`.mp4`)
/// or uncompressed AVI (`.avi`), recognised by the signature at the start of the file.
pub struct Video {
    backend: Backend,
    /// The decoded audio track, when the container has one this decoder reads.
    audio: Option<DecodedVideoAudio>,
}

impl Video {
    /// Opens the video in `bytes`: the signature picks the container (`OggS`; `ftyp` at offset 4;
    /// `RIFF` and `AVI ` at offsets 0 and 8).
    pub fn open(bytes: &[u8]) -> Result<Self, VideoError> {
        let (backend, audio) = if bytes.starts_with(b"OggS") {
            (Backend::Theora(Box::new(TheoraVideo::open(bytes)?)), None)
        } else if bytes.get(4..8) == Some(b"ftyp") {
            let video = mp4::Mp4Video::open(bytes)?;
            (Backend::Mp4(Box::new(video)), aac::decode(bytes))
        } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"AVI ") {
            (Backend::Avi(Box::new(avi::AviVideo::open(bytes)?)), None)
        } else {
            return Err(VideoError::UnknownFormat);
        };
        Ok(Self { backend, audio })
    }

    /// The stream's geometry and timing.
    pub fn info(&self) -> &Info {
        match &self.backend {
            Backend::Theora(video) => video.info(),
            Backend::Mp4(video) => video.info(),
            Backend::Avi(video) => video.info(),
        }
    }

    /// How many frames the video has.
    pub fn frame_count(&self) -> usize {
        match &self.backend {
            Backend::Theora(video) => video.frame_count(),
            Backend::Mp4(video) => video.frame_count(),
            Backend::Avi(video) => video.frame_count(),
        }
    }

    /// The length of the video in milliseconds.
    pub fn duration_ms(&self) -> u64 {
        match &self.backend {
            Backend::Theora(video) => video.duration_ms(),
            Backend::Mp4(video) => video.duration_ms(),
            Backend::Avi(video) => video.duration_ms(),
        }
    }

    /// Brings the picture to frame `index` (clamped to the last frame). A frame that cannot be
    /// decoded is skipped, so the picture stays as the frame before it left it.
    pub fn seek(&mut self, index: usize) {
        match &mut self.backend {
            Backend::Theora(video) => video.seek(index),
            Backend::Mp4(video) => video.seek(index),
            Backend::Avi(video) => video.seek(index),
        }
    }

    /// The index of the frame the picture is at, if any frame was brought up.
    pub fn position(&self) -> Option<usize> {
        match &self.backend {
            Backend::Theora(video) => video.position(),
            Backend::Mp4(video) => video.position(),
            Backend::Avi(video) => video.position(),
        }
    }

    /// The decoded picture as top-down RGBA bytes (`width * height * 4`), `None` until a frame
    /// decoded.
    pub fn rgba(&mut self) -> Option<&[u8]> {
        match &mut self.backend {
            Backend::Theora(video) => video.rgba(),
            Backend::Mp4(video) => video.rgba(),
            Backend::Avi(video) => video.rgba(),
        }
    }

    /// The decoded picture as planar 4:2:0, held in `buffer`: the pixels of [`Self::rgba`]
    /// before the conversion to RGB, for a renderer that converts them itself.
    ///
    /// # Errors
    ///
    /// Gives `buffer` back when there is no such picture: before a frame decoded, for an
    /// `.avi`, and for the `.ogv` and `.mp4` files whose planes do not line up with the picture
    /// as 4:2:0. [`Self::rgba`] shows all of those.
    pub fn planar(&mut self, buffer: Vec<u8>) -> Result<YuvFrame, Vec<u8>> {
        match &mut self.backend {
            Backend::Theora(video) => video.decoder.planar_420(buffer),
            Backend::Mp4(video) => video.planar(buffer),
            Backend::Avi(_) => Err(buffer),
        }
    }

    /// Whether every pixel of [`Self::rgba`] is fully opaque. Only a 32-bit `.avi` carries
    /// alpha of its own.
    pub fn is_opaque(&self) -> bool {
        match &self.backend {
            Backend::Theora(_) | Backend::Mp4(_) => true,
            Backend::Avi(video) => video.is_opaque(),
        }
    }

    /// The audio track decoded to interleaved `f32` samples; `None` when the video has none (or
    /// its codec is not decoded), in which case it plays silently.
    pub fn audio_pcm(&self) -> Option<&DecodedVideoAudio> {
        self.audio.as_ref()
    }
}
