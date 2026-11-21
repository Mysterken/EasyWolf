// crates/wolf-host/src/video/mod.rs
#![forbid(unsafe_code)]
//! A pure-Rust decoder of Ogg Theora (`.ogv`) video, built on the `ogg`
//! demuxer, and the player that paces it by the engine's 60 Hz frames.
//!
//! Nothing here touches the operating system: a video is opened from its
//! bytes, so the decoder runs unchanged on desktop, Android, iOS and the web.

mod bits;
mod frame;
mod headers;
mod huffman;
mod layout;
mod player;
mod recon;
#[cfg(test)]
pub(crate) mod tests;

use std::fmt;
use std::io::Cursor;

pub use headers::Info;
pub use player::VideoPlayer;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use player::{clock_seq, seq_to_frame, timing_ms};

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
    /// An inter frame came before any key frame.
    NoReference,
}

impl fmt::Display for VideoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated => write!(f, "Theora packet is truncated"),
            Self::Malformed(what) => write!(f, "malformed Theora data ({what})"),
            Self::Unsupported(what) => write!(f, "unsupported Theora feature ({what})"),
            Self::NotTheora => write!(f, "not an Ogg Theora stream"),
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
pub struct Video {
    decoder: Decoder,
    packets: Vec<Vec<u8>>,
    /// Frames decoded so far from the start.
    decoded: usize,
    duration_ms: u64,
}

/// The first bytes of the identification header packet.
const INFO_MAGIC: [u8; 7] = [0x80, b't', b'h', b'e', b'o', b'r', b'a'];

impl Video {
    /// Opens the first Theora stream of an Ogg file held in memory.
    pub fn open(bytes: &[u8]) -> Result<Self, VideoError> {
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
    pub fn info(&self) -> &Info {
        self.decoder.info()
    }

    /// How many frames the video has.
    pub fn frame_count(&self) -> usize {
        self.packets.len()
    }

    /// The length of the video in milliseconds.
    pub fn duration_ms(&self) -> u64 {
        self.duration_ms
    }

    /// Brings the decoder to frame `index` (clamped to the last frame),
    /// decoding forward from the last decoded frame or from the start when
    /// `index` lies behind it. A frame that cannot be decoded is skipped, so
    /// the picture stays as the frame before it left it.
    pub fn seek(&mut self, index: usize) {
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
    pub fn position(&self) -> Option<usize> {
        self.decoded.checked_sub(1)
    }

    /// The decoded picture as top-down RGBA bytes, `None` until a key frame
    /// decoded.
    pub fn rgba(&mut self) -> Option<&[u8]> {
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
