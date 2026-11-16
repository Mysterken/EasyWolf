// crates/wolf-host/src/video/tests.rs
//! The decoder against streams built in memory: a 16x16, 4:2:0 video whose
//! headers carry one flat quantizer and a Huffman tree that codes every token
//! as its own five bits, so each test spells out the tokens it means.

use ogg::writing::{PacketWriteEndInfo, PacketWriter};

use super::bits::BitReader;
use super::frame::{long_run_length, short_run_length};
use super::{Decoder, Video, VideoError, VideoPlayer};

/// Writes bits most significant first.
#[derive(Default)]
struct BitWriter {
    bytes: Vec<u8>,
    used: usize,
}

impl BitWriter {
    fn put(&mut self, value: u64, count: u32) -> &mut Self {
        for shift in (0..count).rev() {
            if self.used.is_multiple_of(8) {
                self.bytes.push(0);
            }
            let bit = u8::try_from((value >> shift) & 1).unwrap();
            let last = self.bytes.len() - 1;
            self.bytes[last] |= bit << (7 - self.used % 8);
            self.used += 1;
        }
        self
    }

    fn finish(self) -> Vec<u8> {
        self.bytes
    }
}

fn magic(writer: &mut BitWriter, kind: u8) {
    writer.put(u64::from(kind), 8);
    for byte in b"theora" {
        writer.put(u64::from(*byte), 8);
    }
}

/// The identification header of a 16x16 picture at 30 frames per second.
fn info_packet(pixel_format: u64) -> Vec<u8> {
    let mut w = BitWriter::default();
    magic(&mut w, 0x80);
    w.put(3, 8).put(2, 8).put(1, 8);
    w.put(1, 16).put(1, 16); // one macroblock
    w.put(16, 24).put(16, 24).put(0, 8).put(0, 8);
    w.put(30, 32).put(1, 32);
    w.put(1, 24).put(1, 24).put(0, 8);
    w.put(0, 24)
        .put(0, 6)
        .put(6, 5)
        .put(pixel_format, 2)
        .put(0, 3);
    w.finish()
}

fn comment_packet() -> Vec<u8> {
    let mut w = BitWriter::default();
    magic(&mut w, 0x81);
    w.put(0, 32).put(0, 32);
    w.finish()
}

/// A complete tree of depth five: token `n` is the code of its five bits.
fn put_full_tree(w: &mut BitWriter, depth: u32, prefix: u64) {
    if depth == 5 {
        w.put(1, 1).put(prefix, 5);
    } else {
        w.put(0, 1);
        put_full_tree(w, depth + 1, prefix << 1);
        put_full_tree(w, depth + 1, (prefix << 1) | 1);
    }
}

/// A setup header with no loop filtering, one base matrix (all 16) and
/// scales of 100, so every coefficient is multiplied by 64.
fn setup_packet() -> Vec<u8> {
    setup_packet_with(|_| 16)
}

/// [`setup_packet`] with base matrix entry `index` (natural order) of `base(index)`.
fn setup_packet_with(base: impl Fn(u64) -> u64) -> Vec<u8> {
    let mut w = BitWriter::default();
    magic(&mut w, 0x82);
    w.put(0, 3); // loop limits of 0 bits: all zero
    w.put(6, 4);
    for _ in 0..64 {
        w.put(100, 7);
    }
    w.put(6, 4);
    for _ in 0..64 {
        w.put(100, 7);
    }
    w.put(0, 9); // one base matrix
    for index in 0..64 {
        w.put(base(index), 8);
    }
    // The first list is explicit: one range of 63 quantizers (62 + 1 in six
    // bits); a matrix index takes no bits with a single base matrix. The
    // others copy their predecessor.
    w.put(62, 6);
    for slot in 1..6 {
        w.put(0, 1);
        if slot >= 3 {
            w.put(0, 1);
        }
    }
    for _ in 0..80 {
        put_full_tree(&mut w, 0, 0);
    }
    w.finish()
}

fn decoder() -> Decoder {
    Decoder::new(&info_packet(0), &setup_packet()).unwrap()
}

/// A key frame whose luma blocks have DC residuals +6, +1, +1, +1 (coded
/// order) and whose chroma blocks are empty.
fn intra_packet() -> Vec<u8> {
    let mut w = BitWriter::default();
    w.put(0, 1).put(0, 1).put(10, 6).put(0, 1).put(0, 3);
    w.put(0, 4).put(0, 4);
    w.put(16, 5).put(0, 1);
    for _ in 0..3 {
        w.put(9, 5);
    }
    w.put(0, 5).put(0, 5);
    w.put(0, 4).put(0, 4);
    w.put(3, 5).put(0, 2);
    w.finish()
}

/// An inter frame that codes the four luma blocks with `INTER_MV` and the
/// vector (+2, -2) half pixels, which is (+1, -1) whole pixels.
fn inter_packet() -> Vec<u8> {
    let mut w = BitWriter::default();
    w.put(0, 1).put(1, 1).put(10, 6).put(0, 1);
    w.put(0, 1).put(0b10, 2).put(1, 1); // no partial superblocks
    w.put(1, 1).put(0, 1).put(0b10, 2).put(0, 1); // luma superblock fully coded
    w.put(7, 3).put(2, 3);
    w.put(0, 1).put(0b0110, 4).put(0b0111, 4);
    w.put(0, 4).put(0, 4);
    w.put(3, 5).put(0, 2);
    w.put(0, 4).put(0, 4);
    w.finish()
}

/// An inter frame with no coded block at all.
fn skip_packet() -> Vec<u8> {
    let mut w = BitWriter::default();
    w.put(0, 1).put(1, 1).put(10, 6).put(0, 1);
    w.put(0, 1).put(0b10, 2).put(1, 1);
    w.put(0, 1).put(0b10, 2).put(1, 1);
    w.put(7, 3).put(0, 1);
    w.put(0, 16);
    w.finish()
}

/// The gray RGBA level the converter gives luma `y` with neutral chroma.
fn gray(y: i32) -> u8 {
    u8::try_from((((y - 16) * 298 + 128) >> 8).clamp(0, 255)).unwrap()
}

/// The pixel of `rgba` at lower-left frame coordinates `(x, y)`.
fn pixel(rgba: &[u8], x: usize, y: usize) -> [u8; 4] {
    let at = ((15 - y) * 16 + x) * 4;
    [rgba[at], rgba[at + 1], rgba[at + 2], rgba[at + 3]]
}

fn ogg_file(frames: &[Vec<u8>], granules: &[u64]) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut writer = PacketWriter::new(&mut out);
        let serial = 7;
        writer
            .write_packet(
                info_packet(0).into(),
                serial,
                PacketWriteEndInfo::EndPage,
                0,
            )
            .unwrap();
        writer
            .write_packet(
                comment_packet().into(),
                serial,
                PacketWriteEndInfo::NormalPacket,
                0,
            )
            .unwrap();
        writer
            .write_packet(
                setup_packet().into(),
                serial,
                PacketWriteEndInfo::EndPage,
                0,
            )
            .unwrap();
        for (index, frame) in frames.iter().enumerate() {
            let end = if index + 1 == frames.len() {
                PacketWriteEndInfo::EndStream
            } else {
                PacketWriteEndInfo::EndPage
            };
            writer
                .write_packet(frame.clone().into(), serial, end, granules[index])
                .unwrap();
        }
    }
    out
}

/// Three frames: key, inter with motion, and a dropped (empty) one.
pub(crate) fn sample_file() -> Vec<u8> {
    ogg_file(
        &[intra_packet(), inter_packet(), Vec::new()],
        &[1 << 6, (1 << 6) | 1, (1 << 6) | 2],
    )
}

#[test]
fn headers_describe_the_stream() {
    let decoder = decoder();
    let info = decoder.info();
    assert_eq!((info.width, info.height), (16, 16));
    assert_eq!((info.fps_num, info.fps_den), (30, 1));
}

#[test]
fn a_key_frame_predicts_dc_from_its_neighbours() {
    let mut decoder = decoder();
    decoder.decode_packet(&intra_packet()).unwrap();
    let rgba = decoder.rgba().unwrap().to_vec();
    assert_eq!(rgba.len(), 16 * 16 * 4);
    // Block DC values are 6, 7, 7, 8 (lower left, lower right, upper left,
    // upper right), each two pixel levels per unit above 128.
    assert_eq!(pixel(&rgba, 0, 0), [gray(140), gray(140), gray(140), 255]);
    assert_eq!(pixel(&rgba, 15, 0)[0], gray(142));
    assert_eq!(pixel(&rgba, 0, 15)[0], gray(142));
    assert_eq!(pixel(&rgba, 15, 15)[0], gray(144));
    // The chroma blocks are empty: neutral.
    assert_eq!(pixel(&rgba, 3, 3)[0], pixel(&rgba, 3, 3)[2]);
}

#[test]
fn an_inter_frame_moves_the_previous_one() {
    let mut decoder = decoder();
    decoder.decode_packet(&intra_packet()).unwrap();
    decoder.decode_packet(&inter_packet()).unwrap();
    let rgba = decoder.rgba().unwrap().to_vec();
    // New (x, y) is the old (x + 1, y - 1), the edge repeating.
    assert_eq!(pixel(&rgba, 7, 0)[0], gray(142));
    assert_eq!(pixel(&rgba, 0, 8)[0], gray(140));
    assert_eq!(pixel(&rgba, 7, 9)[0], gray(144));
    assert_eq!(pixel(&rgba, 0, 0)[0], gray(140));
}

#[test]
fn a_dropped_frame_repeats_the_previous_one() {
    let mut decoder = decoder();
    decoder.decode_packet(&intra_packet()).unwrap();
    decoder.decode_packet(&inter_packet()).unwrap();
    let before = decoder.rgba().unwrap().to_vec();
    decoder.decode_packet(&[]).unwrap();
    assert_eq!(decoder.rgba().unwrap(), &before[..]);
    decoder.decode_packet(&skip_packet()).unwrap();
    assert_eq!(decoder.rgba().unwrap(), &before[..]);
}

#[test]
fn an_inter_frame_needs_a_key_frame_first() {
    let mut decoder = decoder();
    assert_eq!(
        decoder.decode_packet(&inter_packet()),
        Err(VideoError::NoReference)
    );
    assert!(decoder.rgba().is_none());
}

#[test]
fn damaged_packets_never_panic() {
    let mut decoder = decoder();
    decoder.decode_packet(&intra_packet()).unwrap();
    let mut state = 0x2545_F491_4F6C_DD1Du64;
    for length in 0..400usize {
        let packet: Vec<u8> = (0..length % 97)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                u8::try_from(state & 0xFF).unwrap()
            })
            .collect();
        let _ = decoder.decode_packet(&packet);
        let _ = decoder.rgba();
    }
    let mut truncated = intra_packet();
    truncated.truncate(5);
    assert!(decoder.decode_packet(&truncated).is_err());
}

#[test]
fn run_lengths_follow_the_code_tables() {
    let mut w = BitWriter::default();
    // Long runs: 1, 3, 5, 9, 17, 33, 34 and 4129.
    w.put(0, 1);
    w.put(0b10, 2).put(1, 1);
    w.put(0b110, 3).put(1, 1);
    w.put(0b1110, 4).put(3, 2);
    w.put(0b11110, 5).put(7, 3);
    w.put(0b111110, 6).put(15, 4);
    w.put(0b111111, 6).put(0, 12);
    w.put(0b111111, 6).put(4095, 12);
    let bytes = w.finish();
    let mut reader = BitReader::new(&bytes);
    let lengths: Vec<usize> = (0..8)
        .map(|_| long_run_length(&mut reader).unwrap())
        .collect();
    assert_eq!(lengths, [1, 3, 5, 9, 17, 33, 34, 4129]);

    let mut w = BitWriter::default();
    // Short runs: 1, 4, 6, 10, 14 and 30.
    w.put(0, 1).put(0, 1);
    w.put(0b10, 2).put(1, 1);
    w.put(0b110, 3).put(1, 1);
    w.put(0b1110, 4).put(3, 2);
    w.put(0b11110, 5).put(3, 2);
    w.put(0b11111, 5).put(15, 4);
    let bytes = w.finish();
    let mut reader = BitReader::new(&bytes);
    let lengths: Vec<usize> = (0..6)
        .map(|_| short_run_length(&mut reader).unwrap())
        .collect();
    assert_eq!(lengths, [1, 4, 6, 10, 14, 30]);
}

#[test]
fn a_file_opens_with_its_duration_from_the_last_granule() {
    let video = Video::open(&sample_file()).unwrap();
    assert_eq!(video.frame_count(), 3);
    assert_eq!(video.duration_ms(), 100);
    assert_eq!((video.info().width, video.info().height), (16, 16));
}

#[test]
fn a_granule_shorter_than_the_packets_ends_the_video_early() {
    let file = ogg_file(
        &[intra_packet(), inter_packet(), Vec::new()],
        &[1 << 6, (1 << 6) | 1, (1 << 6) | 1],
    );
    assert_eq!(Video::open(&file).unwrap().frame_count(), 2);
}

#[test]
fn bytes_that_are_not_theora_are_refused() {
    assert!(Video::open(b"not an ogg file at all").is_err());
    assert!(Video::open(&[]).is_err());
    let truncated = sample_file()[..40].to_vec();
    assert!(Video::open(&truncated).is_err());
}

#[test]
fn a_player_advances_one_frame_every_two_ticks_and_holds_the_last() {
    let mut player = VideoPlayer::new(Video::open(&sample_file()).unwrap(), false);
    let first = player.rgba().unwrap().to_vec();
    assert_eq!(player.size(), (16, 16));
    assert_eq!(player.timing(), (0, 100));
    // 30 fps on a 60 Hz clock: the picture changes every second tick.
    assert!(!player.advance());
    assert!(player.advance());
    assert_ne!(player.rgba().unwrap(), &first[..]);
    let moved = player.rgba().unwrap().to_vec();
    assert!(!player.advance());
    assert!(player.advance());
    assert_eq!(
        player.rgba().unwrap(),
        &moved[..],
        "the dropped frame repeats"
    );
    for _ in 0..600 {
        assert!(!player.advance());
    }
    assert_eq!(player.timing(), (100, 100));
    assert_eq!(player.rgba().unwrap(), &moved[..]);
}

#[test]
fn a_looping_player_returns_to_its_first_frame() {
    let mut player = VideoPlayer::new(Video::open(&sample_file()).unwrap(), true);
    let first = player.rgba().unwrap().to_vec();
    let mut changed = 0;
    for _ in 0..6 {
        changed += usize::from(player.advance());
    }
    // Ticks 1..=6 show frames 0, 1, 1, 2, 2, 0 (a frame lasts two ticks).
    assert_eq!(changed, 3);
    assert_eq!(player.rgba().unwrap(), &first[..]);
    assert_eq!(player.timing(), (0, 100));
}

#[test]
fn ac_quantizers_are_indexed_in_natural_order() {
    use super::frame::FrameHeader;
    use super::recon::idct_2d;
    // Base entry i is 8 + i, so the matrix value at natural position 8
    // (4 * 16 = 64) differs from the one at zigzag index 2 (4 * 10 = 40).
    let mut decoder = Decoder::new(&info_packet(0), &setup_packet_with(|index| 8 + index)).unwrap();
    // Zigzag index 2 lies at natural position 8 (row 1, column 0).
    decoder.coeffs = vec![[0; 64]; decoder.layout.blocks.len()];
    decoder.coeffs[0][2] = 5;
    decoder.ncoeffs = vec![3; decoder.layout.blocks.len()];
    decoder.qiis = vec![0; decoder.layout.blocks.len()];
    let header = FrameHeader {
        inter: false,
        qis: [10, 0, 0],
        nqis: 1,
    };
    let mut expected = [0i64; 64];
    expected[8] = 5 * 64;
    assert_eq!(
        decoder.block_residual(0, 0, false, &header),
        idct_2d(&expected)
    );
    expected[8] = 5 * 40;
    assert_ne!(
        decoder.block_residual(0, 0, false, &header),
        idct_2d(&expected)
    );
}
