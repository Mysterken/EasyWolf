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
            .write_packet(info_packet(0), serial, PacketWriteEndInfo::EndPage, 0)
            .unwrap();
        writer
            .write_packet(
                comment_packet(),
                serial,
                PacketWriteEndInfo::NormalPacket,
                0,
            )
            .unwrap();
        writer
            .write_packet(setup_packet(), serial, PacketWriteEndInfo::EndPage, 0)
            .unwrap();
        for (index, frame) in frames.iter().enumerate() {
            let end = if index + 1 == frames.len() {
                PacketWriteEndInfo::EndStream
            } else {
                PacketWriteEndInfo::EndPage
            };
            writer
                .write_packet(frame.clone(), serial, end, granules[index])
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

/// The RGBA bytes the planes of `video`'s current frame convert to.
fn converted(video: &mut Video) -> Vec<u8> {
    let frame = video.planar(Vec::new()).expect("a 4:2:0 frame");
    let mut colors = Vec::new();
    frame.write_rgba(&mut colors);
    bytemuck::cast_slice(&colors).to_vec()
}

#[test]
fn theora_planes_convert_to_the_decoders_own_rgba_frame_by_frame() {
    let mut video = Video::open(&sample_file()).unwrap();
    assert!(video.planar(Vec::new()).is_err(), "nothing decoded yet");
    for index in 0..video.frame_count() {
        video.seek(index);
        let planes = converted(&mut video);
        assert_eq!(video.rgba(), Some(&planes[..]), "frame {index}");
    }
}

#[test]
fn theora_planes_are_given_only_for_crops_that_line_up_with_the_chroma() {
    let mut video = super::TheoraVideo::open(&sample_file()).unwrap();
    video.seek(1);
    let decoder = &mut video.decoder;
    // Every crop of the 16 x 16 frame near its corners, odd sizes included.
    for (pic_x, pic_y, width, height) in (0..3).flat_map(|x| {
        (0..3).flat_map(move |y| [(13, 13), (13, 12), (12, 11), (1, 1)].map(|(w, h)| (x, y, w, h)))
    }) {
        let info = &mut decoder.info;
        (info.pic_x, info.pic_y, info.width, info.height) = (pic_x, pic_y, width, height);
        decoder.rgba_stale = true;
        let crop = format!("{width}x{height} at ({pic_x}, {pic_y})");
        let aligned = pic_x % 2 == 0 && (pic_y + height) % 2 == 0;
        match decoder.planar_420(Vec::new()) {
            Ok(frame) => {
                assert!(aligned, "{crop}");
                let mut colors = Vec::new();
                frame.write_rgba(&mut colors);
                assert_eq!(
                    decoder.rgba(),
                    Some(bytemuck::cast_slice(&colors)),
                    "{crop}"
                );
            }
            Err(_) => assert!(!aligned, "{crop}"),
        }
    }
}

#[test]
fn a_frame_that_is_not_planar_gives_the_buffer_back() {
    let mut video = Video::open(&containers::sample_avi()).unwrap();
    video.seek(0);
    let buffer = Vec::with_capacity(64);
    let kept = buffer.as_ptr();
    let given_back = video.planar(buffer).unwrap_err();
    assert_eq!(given_back.as_ptr(), kept);
    assert!(video.rgba().is_some());
}

/// Tests of the container backends (`.avi`, `.mp4`), the AAC track and the player's speed and seek
/// controls. Every file here is built in memory, so none of them needs game data.
#[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)] // tiny synthetic sizes
pub(crate) mod containers {
    use super::super::mp4::{DecodeWork, Mp4Video, to_rgba};
    use super::{Video, VideoError, VideoPlayer, converted};

    // ---- RIFF / AVI builder -------------------------------------------------------------------

    fn le16(value: u16) -> [u8; 2] {
        value.to_le_bytes()
    }

    fn le32(value: u32) -> [u8; 4] {
        value.to_le_bytes()
    }

    /// A RIFF chunk: tag, little-endian size, payload and the pad byte of an odd size.
    fn chunk(tag: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut out = tag.to_vec();
        out.extend(le32(payload.len() as u32));
        out.extend(payload);
        if payload.len() % 2 == 1 {
            out.push(0);
        }
        out
    }

    /// A RIFF list chunk: `LIST`, its size, the list type and the children.
    fn list(kind: &[u8; 4], children: &[Vec<u8>]) -> Vec<u8> {
        let mut payload = kind.to_vec();
        for child in children {
            payload.extend(child);
        }
        chunk(b"LIST", &payload)
    }

    /// One uncompressed frame of `width` x `height` pixels at `bit_count` bits, stored bottom-up
    /// with rows padded to four bytes. The top-down pixel at `(x, y)` of frame `f` is
    /// `rgb = (10 * x + f, 20 * y, 100 + f)` with `alpha`.
    fn dib_frame(width: usize, height: usize, bit_count: usize, f: usize, alpha: u8) -> Vec<u8> {
        let bytes_per_pixel = bit_count / 8;
        let stride = (width * bytes_per_pixel).div_ceil(4) * 4;
        let mut out = Vec::new();
        for row in 0..height {
            let y = height - 1 - row;
            let mut line = Vec::new();
            for x in 0..width {
                line.extend([(100 + f) as u8, (20 * y) as u8, (10 * x + f) as u8]);
                if bytes_per_pixel == 4 {
                    line.push(alpha);
                }
            }
            line.resize(stride, 0);
            out.extend(line);
        }
        out
    }

    /// The top-down RGBA picture [`dib_frame`] stands for.
    fn dib_expected(width: usize, height: usize, f: usize, alpha: u8) -> Vec<u8> {
        let mut out = Vec::new();
        for y in 0..height {
            for x in 0..width {
                out.extend([(10 * x + f) as u8, (20 * y) as u8, (100 + f) as u8, alpha]);
            }
        }
        out
    }

    struct Avi {
        width: usize,
        height: usize,
        bit_count: usize,
        compression: u32,
        /// The frame payloads, each in a `00db` chunk.
        frames: Vec<Vec<u8>>,
        fps: u32,
        /// Whether the frames sit in a `LIST rec ` group inside `movi`.
        grouped: bool,
        /// A stream that is not video, placed before the video stream.
        with_audio_stream: bool,
    }

    impl Avi {
        fn new(width: usize, height: usize, bit_count: usize, frames: usize, alpha: u8) -> Self {
            Self {
                width,
                height,
                bit_count,
                compression: 0,
                frames: (0..frames)
                    .map(|f| dib_frame(width, height, bit_count, f, alpha))
                    .collect(),
                fps: 10,
                grouped: false,
                with_audio_stream: false,
            }
        }

        fn build(&self) -> Vec<u8> {
            let mut avih = Vec::new();
            avih.extend(le32(1_000_000 / self.fps)); // microseconds per frame
            avih.extend([0; 12]); // max bytes/s, padding, flags
            avih.extend(le32(self.frames.len() as u32));
            avih.extend([0; 4]); // initial frames
            avih.extend(le32(self.with_audio_stream as u32 + 1)); // streams
            avih.extend([0; 4]); // suggested buffer size
            avih.extend(le32(self.width as u32));
            avih.extend(le32(self.height as u32));
            avih.extend([0; 16]);

            let mut strh = b"vids".to_vec();
            strh.extend(b"DIB ");
            strh.extend([0; 8]); // flags, priority, language
            strh.extend(le32(0)); // initial frames
            strh.extend(le32(1)); // scale
            strh.extend(le32(self.fps)); // rate
            strh.extend(le32(0)); // start
            strh.extend(le32(self.frames.len() as u32));
            strh.extend([0; 20]);

            let mut strf = Vec::new();
            strf.extend(le32(40));
            strf.extend((self.width as i32).to_le_bytes());
            strf.extend((self.height as i32).to_le_bytes());
            strf.extend(le16(1));
            strf.extend(le16(self.bit_count as u16));
            strf.extend(le32(self.compression));
            strf.extend([0; 20]);

            let mut streams = Vec::new();
            let video_index = usize::from(self.with_audio_stream);
            if self.with_audio_stream {
                let mut audio_strh = b"auds".to_vec();
                audio_strh.resize(56, 0);
                streams.push(list(
                    b"strl",
                    &[chunk(b"strh", &audio_strh), chunk(b"strf", &[1, 0, 1, 0])],
                ));
            }
            streams.push(list(
                b"strl",
                &[chunk(b"strh", &strh), chunk(b"strf", &strf)],
            ));
            let mut hdrl_children = vec![chunk(b"avih", &avih)];
            hdrl_children.extend(streams);

            let id = format!("{video_index:02}db");
            let id: [u8; 4] = id.as_bytes().try_into().unwrap();
            let mut movi_children = Vec::new();
            if self.with_audio_stream {
                movi_children.push(chunk(b"00wb", &[7; 6]));
            }
            let video_chunks: Vec<Vec<u8>> = self.frames.iter().map(|f| chunk(&id, f)).collect();
            if self.grouped {
                movi_children.push(list(b"rec ", &video_chunks));
            } else {
                movi_children.extend(video_chunks);
            }

            let mut body = b"AVI ".to_vec();
            body.extend(list(b"hdrl", &hdrl_children));
            body.extend(list(b"movi", &movi_children));
            let mut file = b"RIFF".to_vec();
            file.extend(le32(body.len() as u32));
            file.extend(body);
            file
        }
    }

    /// A ten-frame, ten-fps (one second) uncompressed 3 x 2 AVI with no sound.
    pub(crate) fn sample_avi() -> Vec<u8> {
        Avi::new(3, 2, 24, 10, 255).build()
    }

    #[test]
    fn a_24_bit_avi_decodes_every_frame_top_down() {
        let mut video = Video::open(&Avi::new(3, 2, 24, 4, 255).build()).unwrap();
        assert_eq!(video.frame_count(), 4);
        assert_eq!((video.info().width, video.info().height), (3, 2));
        assert_eq!((video.info().fps_num, video.info().fps_den), (10, 1));
        assert_eq!(video.duration_ms(), 400);
        for f in 0..4 {
            video.seek(f);
            assert_eq!(video.rgba().unwrap(), &dib_expected(3, 2, f, 255)[..]);
        }
    }

    #[test]
    fn a_32_bit_avi_keeps_the_stored_alpha() {
        let mut video = Video::open(&Avi::new(3, 2, 32, 2, 200).build()).unwrap();
        video.seek(1);
        assert_eq!(video.rgba().unwrap(), &dib_expected(3, 2, 1, 200)[..]);
        assert!(!video.is_opaque());
    }

    #[test]
    fn a_32_bit_avi_without_any_alpha_is_opaque() {
        let mut video = Video::open(&Avi::new(3, 2, 32, 2, 0).build()).unwrap();
        video.seek(1);
        assert_eq!(video.rgba().unwrap(), &dib_expected(3, 2, 1, 255)[..]);
        assert!(video.is_opaque());
    }

    #[test]
    fn an_avi_seeks_backwards_and_clamps_past_the_end() {
        let mut video = Video::open(&Avi::new(3, 2, 24, 4, 255).build()).unwrap();
        video.seek(3);
        video.seek(1);
        assert_eq!(video.rgba().unwrap(), &dib_expected(3, 2, 1, 255)[..]);
        video.seek(99);
        assert_eq!(video.rgba().unwrap(), &dib_expected(3, 2, 3, 255)[..]);
    }

    #[test]
    fn an_avi_finds_frames_in_record_lists_and_skips_other_streams() {
        let mut avi = Avi::new(3, 2, 24, 3, 255);
        avi.grouped = true;
        avi.with_audio_stream = true;
        let mut video = Video::open(&avi.build()).unwrap();
        assert_eq!(video.frame_count(), 3);
        video.seek(2);
        assert_eq!(video.rgba().unwrap(), &dib_expected(3, 2, 2, 255)[..]);
    }

    #[test]
    fn a_compressed_or_truncated_avi_is_refused() {
        let mut avi = Avi::new(3, 2, 24, 2, 255);
        avi.compression = u32::from_le_bytes(*b"MJPG");
        assert!(Video::open(&avi.build()).is_err());
        let file = Avi::new(3, 2, 24, 2, 255).build();
        assert!(Video::open(&file[..30]).is_err());
        let mut indexed = Avi::new(3, 2, 8, 2, 255);
        indexed.compression = 0;
        assert!(
            Video::open(&indexed.build()).is_err(),
            "8-bit palettes are not decoded"
        );
    }

    #[test]
    fn an_avi_cut_inside_a_frame_keeps_the_frames_before_it() {
        let file = Avi::new(3, 2, 24, 4, 255).build();
        let mut video = Video::open(&file[..file.len() - 10]).unwrap();
        assert_eq!(video.frame_count(), 3);
        video.seek(2);
        assert_eq!(video.rgba().unwrap(), &dib_expected(3, 2, 2, 255)[..]);
    }

    #[test]
    fn unknown_magic_is_not_a_video() {
        assert_eq!(
            Video::open(b"RIFF\x04\0\0\0WAVE").err(),
            Some(VideoError::UnknownFormat)
        );
        assert_eq!(Video::open(&[0; 64]).err(), Some(VideoError::UnknownFormat));
    }

    // ---- ISO-BMFF / MP4 builder ---------------------------------------------------------------

    fn mp4_box(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut out = le32_be(payload.len() as u32 + 8).to_vec();
        out.extend(kind);
        out.extend(payload);
        out
    }

    fn le32_be(value: u32) -> [u8; 4] {
        value.to_be_bytes()
    }

    /// A box that starts with a version byte and 24 flag bits.
    fn full_box(kind: &[u8; 4], version_flags: u32, payload: &[u8]) -> Vec<u8> {
        let mut body = version_flags.to_be_bytes().to_vec();
        body.extend(payload);
        mp4_box(kind, &body)
    }

    fn be(values: &[u32]) -> Vec<u8> {
        values.iter().flat_map(|v| v.to_be_bytes()).collect()
    }

    /// One track of a synthetic file.
    struct Track {
        handler: &'static [u8; 4],
        timescale: u32,
        /// The sample entry box that goes into `stsd`.
        entry: Vec<u8>,
        samples: Vec<Vec<u8>>,
        /// Decode-time delta of each sample.
        deltas: Vec<u32>,
        /// 1-based sync sample numbers; `None` leaves out `stss` (every sample is a sync sample).
        sync: Option<Vec<u32>>,
        /// Composition offsets; `None` leaves out `ctts`.
        offsets: Option<Vec<i32>>,
        samples_per_chunk: usize,
        wide_offsets: bool,
        /// `stz2` with 16-bit entries instead of `stsz`.
        compact_sizes: bool,
    }

    impl Track {
        fn stbl(&self, first_offset: u64) -> Vec<u8> {
            let stsd = full_box(b"stsd", 0, &[be(&[1]), self.entry.clone()].concat());
            // Runs of equal deltas.
            let mut runs: Vec<(u32, u32)> = Vec::new();
            for &delta in &self.deltas {
                match runs.last_mut() {
                    Some((count, d)) if *d == delta => *count += 1,
                    _ => runs.push((1, delta)),
                }
            }
            let stts = full_box(
                b"stts",
                0,
                &[
                    be(&[runs.len() as u32]),
                    runs.iter().flat_map(|&(c, d)| be(&[c, d])).collect(),
                ]
                .concat(),
            );
            let mut stbl = vec![stsd, stts];
            if let Some(sync) = &self.sync {
                stbl.push(full_box(
                    b"stss",
                    0,
                    &[be(&[sync.len() as u32]), be(sync)].concat(),
                ));
            }
            if let Some(offsets) = &self.offsets {
                let mut payload = be(&[offsets.len() as u32]);
                for &offset in offsets {
                    payload.extend(be(&[1, offset as u32]));
                }
                stbl.push(full_box(b"ctts", 1 << 24, &payload));
            }
            let spc = self.samples_per_chunk;
            let full = self.samples.len() / spc;
            let rest = self.samples.len() % spc;
            let mut stsc = vec![(1u32, spc as u32, 1u32)];
            if rest > 0 {
                stsc.push((full as u32 + 1, rest as u32, 1));
            }
            stbl.push(full_box(
                b"stsc",
                0,
                &[
                    be(&[stsc.len() as u32]),
                    stsc.iter().flat_map(|&(a, b, c)| be(&[a, b, c])).collect(),
                ]
                .concat(),
            ));
            if self.compact_sizes {
                let mut payload = vec![0, 0, 0, 16];
                payload.extend(be(&[self.samples.len() as u32]));
                for sample in &self.samples {
                    payload.extend((sample.len() as u16).to_be_bytes());
                }
                stbl.push(full_box(b"stz2", 0, &payload));
            } else {
                let mut payload = be(&[0, self.samples.len() as u32]);
                for sample in &self.samples {
                    payload.extend(be(&[sample.len() as u32]));
                }
                stbl.push(full_box(b"stsz", 0, &payload));
            }
            // Chunk offsets: the samples of a chunk follow each other in `mdat`.
            let mut offsets = Vec::new();
            let mut at = first_offset;
            for (i, sample) in self.samples.iter().enumerate() {
                if i % spc == 0 {
                    offsets.push(at);
                }
                at += sample.len() as u64;
            }
            if self.wide_offsets {
                let mut payload = be(&[offsets.len() as u32]);
                for offset in offsets {
                    payload.extend(offset.to_be_bytes());
                }
                stbl.push(full_box(b"co64", 0, &payload));
            } else {
                let mut payload = be(&[offsets.len() as u32]);
                for offset in offsets {
                    payload.extend(be(&[offset as u32]));
                }
                stbl.push(full_box(b"stco", 0, &payload));
            }
            mp4_box(b"stbl", &stbl.concat())
        }

        fn trak(&self, id: u32, first_offset: u64) -> Vec<u8> {
            let duration: u32 = self.deltas.iter().sum();
            let tkhd = full_box(
                b"tkhd",
                3,
                &[
                    be(&[0, 0, id, 0, duration, 0, 0, 0, 0x0001_0000]),
                    vec![0; 2 + 2 + 36],
                    be(&[0, 0]),
                ]
                .concat(),
            );
            let mdhd = full_box(
                b"mdhd",
                0,
                &[
                    be(&[0, 0, self.timescale, duration]),
                    vec![0x55, 0xC4, 0, 0],
                ]
                .concat(),
            );
            let hdlr = full_box(
                b"hdlr",
                0,
                &[be(&[0]), self.handler.to_vec(), vec![0; 12], vec![0]].concat(),
            );
            let media_header = if self.handler == b"vide" {
                full_box(b"vmhd", 1, &[0; 8])
            } else {
                full_box(b"smhd", 0, &[0; 4])
            };
            let dinf = mp4_box(
                b"dinf",
                &full_box(b"dref", 0, &[be(&[1]), full_box(b"url ", 1, &[])].concat()),
            );
            let minf = mp4_box(
                b"minf",
                &[media_header, dinf, self.stbl(first_offset)].concat(),
            );
            let mdia = mp4_box(b"mdia", &[mdhd, hdlr, minf].concat());
            mp4_box(b"trak", &[tkhd, mdia].concat())
        }
    }

    /// A file with an `ftyp`, an `mdat` that holds the samples of every track in order and a
    /// `moov` after it.
    fn mp4_file(tracks: &[Track]) -> Vec<u8> {
        let ftyp = mp4_box(
            b"ftyp",
            &[b"isom".to_vec(), be(&[0x200]), b"isom".to_vec()].concat(),
        );
        let mdat_payload: Vec<u8> = tracks
            .iter()
            .flat_map(|t| t.samples.iter().flatten().copied())
            .collect();
        let mdat = mp4_box(b"mdat", &mdat_payload);
        let mut at = ftyp.len() as u64 + 8;
        let mut traks = Vec::new();
        for (i, track) in tracks.iter().enumerate() {
            traks.push(track.trak(i as u32 + 1, at));
            at += track.samples.iter().map(|s| s.len() as u64).sum::<u64>();
        }
        let mvhd = full_box(
            b"mvhd",
            0,
            &[
                be(&[0, 0, 1000, 0, 0x0001_0000, 0x0100_0000]),
                vec![0; 6],
                vec![0; 36],
                vec![0; 24],
                be(&[tracks.len() as u32 + 1]),
            ]
            .concat(),
        );
        let moov = mp4_box(b"moov", &[vec![mvhd], traks].concat().concat());
        [ftyp, mdat, moov].concat()
    }

    // ---- synthetic H.264 ----------------------------------------------------------------------

    const FRAME_SIZE: usize = 32;

    /// Encodes one solid grey frame per entry of `lumas` and returns the access units (Annex-B).
    fn encode_flat_frames(lumas: &[u8]) -> Vec<Vec<u8>> {
        use rusty_h264_common::types::YuvFrame;
        use rusty_h264_encoder::{Encoder, EncoderConfig};
        let mut config = EncoderConfig::new(FRAME_SIZE, FRAME_SIZE);
        config.gop_size = 4;
        config.bframes = 0;
        config.mbtree = false;
        config.scenecut = 0;
        let mut encoder = Encoder::new(config).unwrap();
        let mut stream = Vec::new();
        for &luma in lumas {
            let frame = YuvFrame {
                width: FRAME_SIZE,
                height: FRAME_SIZE,
                y: vec![luma; FRAME_SIZE * FRAME_SIZE],
                u: vec![128; FRAME_SIZE * FRAME_SIZE / 4],
                v: vec![128; FRAME_SIZE * FRAME_SIZE / 4],
            };
            stream.extend(encoder.encode(&frame));
        }
        stream.extend(encoder.flush());
        rusty_h264_decoder::split_access_units(&stream)
            .into_iter()
            .map(<[u8]>::to_vec)
            .collect()
    }

    /// The NAL units of an Annex-B access unit, without their start codes.
    fn nal_units(annex_b: &[u8]) -> Vec<&[u8]> {
        let mut starts = Vec::new();
        let mut i = 0;
        while i + 3 <= annex_b.len() {
            if annex_b[i..i + 3] == [0, 0, 1] {
                starts.push(i + 3);
                i += 3;
            } else {
                i += 1;
            }
        }
        let mut nals = Vec::new();
        for (k, &start) in starts.iter().enumerate() {
            let mut end = starts.get(k + 1).map_or(annex_b.len(), |next| next - 3);
            while end > start && annex_b[end - 1] == 0 {
                end -= 1;
            }
            nals.push(&annex_b[start..end]);
        }
        nals
    }

    /// The `avcC` payload, the AVCC samples and the 1-based sync sample numbers of `units`.
    fn avcc_samples(units: &[Vec<u8>]) -> (Vec<u8>, Vec<Vec<u8>>, Vec<u32>) {
        let (mut sps, mut pps) = (Vec::new(), Vec::new());
        let mut samples = Vec::new();
        let mut sync = Vec::new();
        for (index, unit) in units.iter().enumerate() {
            let mut sample = Vec::new();
            for nal in nal_units(unit) {
                match nal[0] & 0x1F {
                    7 => sps = nal.to_vec(),
                    8 => pps = nal.to_vec(),
                    kind => {
                        if kind == 5 && !sync.contains(&(index as u32 + 1)) {
                            sync.push(index as u32 + 1);
                        }
                        sample.extend((nal.len() as u32).to_be_bytes());
                        sample.extend(nal);
                    }
                }
            }
            samples.push(sample);
        }
        let mut avcc = vec![1, sps[1], sps[2], sps[3], 0xFF, 0xE1];
        avcc.extend((sps.len() as u16).to_be_bytes());
        avcc.extend(&sps);
        avcc.push(1);
        avcc.extend((pps.len() as u16).to_be_bytes());
        avcc.extend(&pps);
        (avcc, samples, sync)
    }

    fn avc1_entry(avcc: &[u8]) -> Vec<u8> {
        let mut entry = vec![0; 6];
        entry.extend([0, 1]); // data reference index
        entry.extend([0; 16]);
        entry.extend((FRAME_SIZE as u16).to_be_bytes());
        entry.extend((FRAME_SIZE as u16).to_be_bytes());
        entry.extend(be(&[0x0048_0000, 0x0048_0000, 0]));
        entry.extend([0, 1]); // frame count
        entry.extend([0; 32]);
        entry.extend([0, 0x18, 0xFF, 0xFF]);
        entry.extend(mp4_box(b"avcC", avcc));
        mp4_box(b"avc1", &entry)
    }

    const LUMAS: [u8; 8] = [30, 60, 90, 120, 150, 180, 210, 240];

    fn video_track(units: &[Vec<u8>]) -> Track {
        let (avcc, samples, sync) = avcc_samples(units);
        Track {
            handler: b"vide",
            timescale: 30_000,
            entry: avc1_entry(&avcc),
            deltas: vec![1000; samples.len()],
            samples,
            sync: Some(sync),
            offsets: None,
            samples_per_chunk: 1,
            wide_offsets: false,
            compact_sizes: false,
        }
    }

    /// The red channel of the first pixel of the picture now shown.
    fn red(video: &mut Video) -> u8 {
        video.rgba().unwrap()[0]
    }

    /// The video-range grey level `luma` as a full-range channel value.
    fn grey(luma: u8) -> i32 {
        ((i32::from(luma) - 16) * 298 + 128) >> 8
    }

    #[test]
    fn an_mp4_opens_with_its_geometry_timing_and_frame_count() {
        let units = encode_flat_frames(&LUMAS);
        assert_eq!(units.len(), LUMAS.len());
        let video = Video::open(&mp4_file(&[video_track(&units)])).unwrap();
        assert_eq!(video.frame_count(), LUMAS.len());
        assert_eq!((video.info().width, video.info().height), (32, 32));
        assert_eq!((video.info().fps_num, video.info().fps_den), (30, 1));
        assert_eq!(video.duration_ms(), 266);
        assert!(
            video.audio_pcm().is_none(),
            "a video-only file has no audio"
        );
    }

    /// The video-range BT.601 conversion written one pixel at a time: what [`to_rgba`] must give.
    fn converted_pixel_by_pixel(
        (src_w, src_h): (usize, usize),
        [luma, cb, cr]: [&[u8]; 3],
        (width, height): (usize, usize),
    ) -> Vec<u8> {
        let channel = |v: i32| u8::try_from((v >> 8).clamp(0, 255)).unwrap();
        let mut out = Vec::new();
        for y in 0..height {
            for x in 0..width {
                if x >= src_w || y >= src_h {
                    out.extend([0, 0, 0, 255]);
                    continue;
                }
                let chroma_at = (y / 2) * src_w.div_ceil(2) + x / 2;
                let c = (i32::from(luma[y * src_w + x]) - 16) * 298 + 128;
                let d = i32::from(cb[chroma_at]) - 128;
                let e = i32::from(cr[chroma_at]) - 128;
                out.extend([
                    channel(c + 409 * e),
                    channel(c - 100 * d - 208 * e),
                    channel(c + 516 * d),
                    255,
                ]);
            }
        }
        out
    }

    #[test]
    fn yuv_conversion_is_exact_at_every_size_in_a_reused_buffer() {
        let mut seed = 0x2545_F491_u32;
        let mut plane = |len: usize| -> Vec<u8> {
            (0..len)
                .map(|_| {
                    seed ^= seed << 13;
                    seed ^= seed >> 17;
                    seed ^= seed << 5;
                    seed.to_le_bytes()[1]
                })
                .collect()
        };
        let edges = [1_usize, 2, 3, 4, 7, 8];
        let mut out = vec![0xAB; 7];
        for (src_w, src_h) in edges.iter().flat_map(|&w| edges.map(|h| (w, h))) {
            let chroma = src_w.div_ceil(2) * src_h.div_ceil(2);
            let (y, u, v) = (plane(src_w * src_h), plane(chroma), plane(chroma));
            // As large as the picture, cropped, padded and empty.
            let targets = [
                (src_w, src_h),
                (src_w.saturating_sub(1), src_h),
                (src_w / 2 + 1, src_h / 2 + 1),
                (src_w + 3, src_h + 2),
                (0, src_h),
            ];
            for target in targets {
                assert!(to_rgba((src_w, src_h), [&y, &u, &v], target, &mut out));
                let wanted = converted_pixel_by_pixel((src_w, src_h), [&y, &u, &v], target);
                assert_eq!(out, wanted, "{src_w}x{src_h} into {target:?}");
            }
        }
        let before = out.clone();
        assert!(!to_rgba(
            (4, 4),
            [&[0; 15], &[0; 4], &[0; 4]],
            (4, 4),
            &mut out
        ));
        assert_eq!(out, before, "short planes leave the last picture");
    }

    #[test]
    fn an_mp4_decodes_each_frame_in_order() {
        let units = encode_flat_frames(&LUMAS);
        let mut video = Video::open(&mp4_file(&[video_track(&units)])).unwrap();
        assert!(
            video.rgba().is_none(),
            "nothing is decoded before the first seek"
        );
        for (frame, &luma) in LUMAS.iter().enumerate() {
            video.seek(frame);
            let picture = video.rgba().unwrap();
            assert_eq!(picture.len(), 32 * 32 * 4);
            let expected = grey(luma);
            for pixel in picture.as_chunks::<4>().0.iter().step_by(37) {
                for &channel in &pixel[..3] {
                    assert!(
                        (i32::from(channel) - expected).abs() <= 8,
                        "frame {frame}: {channel} is far from {expected}"
                    );
                }
                assert_eq!(pixel[3], 255);
            }
        }
    }

    #[test]
    fn an_mp4_random_seek_matches_sequential_decoding() {
        let units = encode_flat_frames(&LUMAS);
        let mut video = Video::open(&mp4_file(&[video_track(&units)])).unwrap();
        let mut sequential = Vec::new();
        for frame in 0..LUMAS.len() {
            video.seek(frame);
            sequential.push(video.rgba().unwrap().to_vec());
        }
        // Backwards, across the keyframe at frame 4, forwards over it and onto the same frame.
        for frame in [1, 6, 5, 4, 2, 7, 7, 0] {
            video.seek(frame);
            assert_eq!(
                video.rgba().unwrap(),
                &sequential[frame][..],
                "frame {frame}"
            );
        }
        video.seek(99);
        assert_eq!(
            video.rgba().unwrap(),
            &sequential[7][..],
            "clamped to the last frame"
        );
    }

    #[test]
    fn an_mp4_jumps_to_the_nearest_keyframe_before_the_target() {
        let units = encode_flat_frames(&LUMAS);
        let track = video_track(&units);
        let sync = track.sync.clone().unwrap();
        assert!(
            sync.len() >= 2,
            "the synthetic stream has several keyframes: {sync:?}"
        );
        let mut video = Video::open(&mp4_file(&[track])).unwrap();
        // The first decode after a cold open of a late frame starts at its keyframe.
        video.seek(LUMAS.len() - 1);
        let expected = grey(LUMAS[LUMAS.len() - 1]);
        assert!((i32::from(red(&mut video)) - expected).abs() <= 8);
    }

    #[test]
    fn an_mp4_reads_its_sample_tables_in_every_layout() {
        let units = encode_flat_frames(&LUMAS);
        let plain = {
            let mut video = Video::open(&mp4_file(&[video_track(&units)])).unwrap();
            (0..LUMAS.len())
                .map(|f| {
                    video.seek(f);
                    video.rgba().unwrap().to_vec()
                })
                .collect::<Vec<_>>()
        };
        for (samples_per_chunk, wide, compact) in
            [(3, false, false), (2, true, true), (8, true, false)]
        {
            let mut track = video_track(&units);
            track.samples_per_chunk = samples_per_chunk;
            track.wide_offsets = wide;
            track.compact_sizes = compact;
            let mut video = Video::open(&mp4_file(&[track])).unwrap();
            assert_eq!(video.frame_count(), LUMAS.len());
            for (frame, expected) in plain.iter().enumerate() {
                video.seek(frame);
                assert_eq!(
                    video.rgba().unwrap(),
                    &expected[..],
                    "frame {frame} with {samples_per_chunk} per chunk, wide {wide}, compact {compact}"
                );
            }
        }
    }

    #[test]
    fn an_mp4_without_a_sync_table_treats_every_sample_as_a_keyframe_candidate() {
        let units = encode_flat_frames(&LUMAS);
        let mut track = video_track(&units);
        track.sync = None;
        let mut video = Video::open(&mp4_file(&[track])).unwrap();
        video.seek(0);
        let first = video.rgba().unwrap().to_vec();
        video.seek(1);
        video.seek(0);
        assert_eq!(video.rgba().unwrap(), &first[..]);
    }

    #[test]
    fn an_mp4_with_composition_offsets_keeps_its_order_when_they_are_even() {
        let units = encode_flat_frames(&LUMAS);
        let mut track = video_track(&units);
        track.offsets = Some(vec![2000; LUMAS.len()]);
        let mut video = Video::open(&mp4_file(&[track])).unwrap();
        for (frame, &luma) in LUMAS.iter().enumerate() {
            video.seek(frame);
            assert!((i32::from(red(&mut video)) - grey(luma)).abs() <= 8);
        }
    }

    /// Two closed groups of seven frames, each with two B-frames between its anchors.
    const B_LUMAS: [u8; 14] = [
        30, 45, 60, 75, 90, 105, 120, 135, 150, 165, 180, 195, 210, 225,
    ];

    /// The display index of each access unit of [`b_frame_mp4`], in decoding order.
    const B_DECODE_ORDER: [usize; 14] = [0, 3, 1, 2, 6, 4, 5, 7, 10, 8, 9, 13, 11, 12];

    /// An MP4 of [`B_LUMAS`] whose decoding order differs from its display order.
    fn b_frame_mp4() -> Vec<u8> {
        use rusty_h264_common::types::{Profile, YuvFrame};
        use rusty_h264_encoder::{Encoder, EncoderConfig};
        let mut config = EncoderConfig::new(FRAME_SIZE, FRAME_SIZE);
        config.profile = Profile::Main;
        config.gop_size = 7;
        config.bframes = 2;
        config.bframes_adaptive = false;
        config.mbtree = false;
        config.scenecut = 0;
        let frames: Vec<YuvFrame> = B_LUMAS
            .iter()
            .map(|&luma| YuvFrame {
                width: FRAME_SIZE,
                height: FRAME_SIZE,
                y: vec![luma; FRAME_SIZE * FRAME_SIZE],
                u: vec![128; FRAME_SIZE * FRAME_SIZE / 4],
                v: vec![128; FRAME_SIZE * FRAME_SIZE / 4],
            })
            .collect();
        let stream = Encoder::new(config)
            .unwrap()
            .encode_all(&frames)
            .unwrap()
            .concat();
        let units: Vec<Vec<u8>> = rusty_h264_decoder::split_access_units(&stream)
            .into_iter()
            .map(<[u8]>::to_vec)
            .collect();
        assert_eq!(units.len(), B_LUMAS.len());
        let mut track = video_track(&units);
        // Composition time = display index, one frame late so no offset is negative.
        track.offsets = Some(
            B_DECODE_ORDER
                .iter()
                .enumerate()
                .map(|(decode, &display)| (display as i32 - decode as i32 + 1) * 1000)
                .collect(),
        );
        mp4_file(&[track])
    }

    /// Which of [`B_LUMAS`] the picture now shown is closest to.
    fn b_frame_shown(video: &mut Mp4Video) -> usize {
        let red = i32::from(video.rgba().unwrap()[0]);
        (0..B_LUMAS.len())
            .min_by_key(|&i| (grey(B_LUMAS[i]) - red).abs())
            .unwrap()
    }

    #[test]
    fn an_mp4_with_b_frames_plays_forward_decoding_each_sample_once() {
        let mut video = Mp4Video::open(&b_frame_mp4()).unwrap();
        for frame in 0..B_LUMAS.len() {
            video.seek(frame);
            assert_eq!(b_frame_shown(&mut video), frame);
            // Asking again for the frame on screen costs nothing.
            let work = video.work;
            video.seek(frame);
            assert_eq!(video.work, work, "frame {frame}");
        }
        assert_eq!(
            video.work,
            DecodeWork {
                restarts: 1,
                samples: B_LUMAS.len()
            },
            "one decoder start, and every sample decoded once"
        );
    }

    #[test]
    fn an_mp4_with_b_frames_seeks_to_exact_pictures_in_any_order() {
        let file = b_frame_mp4();
        let mut video = Mp4Video::open(&file).unwrap();
        let sequential: Vec<Vec<u8>> = (0..B_LUMAS.len())
            .map(|frame| {
                video.seek(frame);
                video.rgba().unwrap().to_vec()
            })
            .collect();
        // Backwards within and across groups, skips forward, and the anchor after its B-frames.
        for frame in [1, 3, 2, 3, 12, 8, 10, 0, 5, 13, 4, 6, 9, 9, 7] {
            video.seek(frame);
            assert_eq!(
                video.rgba().unwrap(),
                &sequential[frame][..],
                "frame {frame}"
            );
            assert_eq!(b_frame_shown(&mut video), frame);
        }
        // Skipping frames forward within a group never restarts the decoder.
        let mut skipping = Mp4Video::open(&file).unwrap();
        for frame in [0, 2, 4, 6] {
            skipping.seek(frame);
            assert_eq!(skipping.rgba().unwrap(), &sequential[frame][..]);
        }
        assert_eq!(skipping.work.restarts, 1);
        assert_eq!(skipping.work.samples, 6, "the last B-frame is never needed");
    }

    #[test]
    fn display_order_sorts_the_samples_by_composition_time() {
        use super::super::mp4::display_order;
        // I P B B in decode order shown as I B B P.
        assert_eq!(display_order(&[0, 3000, 1000, 2000]), [0, 2, 3, 1]);
        assert_eq!(display_order(&[]), Vec::<usize>::new());
        // Equal times keep the decode order.
        assert_eq!(display_order(&[5, 5, 5]), [0, 1, 2]);
    }

    #[test]
    fn an_mp4_without_a_video_track_or_with_damage_is_refused() {
        let units = encode_flat_frames(&LUMAS);
        let mut audio_only = video_track(&units);
        audio_only.handler = b"soun";
        assert!(Video::open(&mp4_file(&[audio_only])).is_err());
        let file = mp4_file(&[video_track(&units)]);
        assert!(Video::open(&file[..20]).is_err());
        assert!(
            Video::open(&file[..file.len() - 40]).is_err(),
            "the moov box is cut"
        );
        let mut no_avcc = file.clone();
        let at = no_avcc.windows(4).position(|w| w == b"avcC").unwrap();
        no_avcc[at] = b'x';
        assert!(Video::open(&no_avcc).is_err());
    }

    // ---- AAC ----------------------------------------------------------------------------------

    /// One AAC-LC frame of mono silence, 32 bits: a single channel element (id 0, tag 0) with
    /// gain 0, a long window with no scale-factor bands, no pulse, TNS or gain control, then the
    /// end element (id 7).
    const SILENT_AAC_FRAME: [u8; 4] = [0x00, 0x00, 0x00, 0x07];

    fn mp4a_entry() -> Vec<u8> {
        let mut entry = vec![0; 6];
        entry.extend([0, 1]);
        entry.extend([0; 8]);
        entry.extend([0, 1, 0, 16, 0, 0, 0, 0]); // channels, sample size, predefined, reserved
        entry.extend(be(&[44_100 << 16]));
        let mut esds = vec![0x03, 0x19, 0, 0, 0];
        esds.extend([0x04, 0x11, 0x40, 0x15, 0, 0, 0]);
        esds.extend(be(&[0, 0]));
        esds.extend([0x05, 0x02, 0x12, 0x08]);
        esds.extend([0x06, 0x01, 0x02]);
        entry.extend(full_box(b"esds", 0, &esds));
        mp4_box(b"mp4a", &entry)
    }

    fn audio_track(frames: usize) -> Track {
        Track {
            handler: b"soun",
            timescale: 44_100,
            entry: mp4a_entry(),
            samples: vec![SILENT_AAC_FRAME.to_vec(); frames],
            deltas: vec![1024; frames],
            sync: None,
            offsets: None,
            samples_per_chunk: 2,
            wide_offsets: false,
            compact_sizes: false,
        }
    }

    /// A 32 x 32 MP4 of eight frames at 30 fps (266 ms) with a mono 44.1 kHz AAC track of five
    /// silent frames (5120 samples).
    pub(crate) fn sample_mp4() -> Vec<u8> {
        let units = encode_flat_frames(&LUMAS);
        mp4_file(&[video_track(&units), audio_track(5)])
    }

    #[test]
    fn mp4_planes_convert_to_the_decoders_own_rgba_in_any_order() {
        for file in [sample_mp4(), b_frame_mp4()] {
            let mut video = Video::open(&file).unwrap();
            assert!(video.planar(Vec::new()).is_err(), "nothing decoded yet");
            let last = video.frame_count() - 1;
            for index in [0, 1, 2, last, 1] {
                video.seek(index);
                // The planes first: taking them converts nothing the RGBA could reuse.
                let planes = converted(&mut video);
                assert_eq!(video.rgba(), Some(&planes[..]), "frame {index}");
            }
        }
    }

    #[test]
    fn an_aac_track_decodes_to_interleaved_float_pcm() {
        let units = encode_flat_frames(&LUMAS);
        let file = mp4_file(&[video_track(&units), audio_track(5)]);
        let video = Video::open(&file).unwrap();
        let audio = video.audio_pcm().expect("the file carries an AAC track");
        assert_eq!((audio.sample_rate, audio.channels), (44_100, 1));
        assert_eq!(audio.samples.len(), 5 * 1024);
        assert!(
            audio.samples.iter().all(|s| s.abs() < 1e-3),
            "the frames are silent"
        );
        // The decoder alone finds it too.
        assert!(super::super::aac::decode(&file).is_some());
    }

    #[test]
    fn a_file_without_aac_or_with_a_broken_track_still_plays() {
        let units = encode_flat_frames(&LUMAS);
        assert!(super::super::aac::decode(&mp4_file(&[video_track(&units)])).is_none());
        assert!(super::super::aac::decode(b"definitely not an mp4").is_none());
        let mut broken = audio_track(3);
        broken.samples = vec![vec![0xFF; 3]; 3];
        let file = mp4_file(&[video_track(&units), broken]);
        let video = Video::open(&file).expect("a bad audio track does not stop the video");
        assert_eq!(video.frame_count(), LUMAS.len());
    }

    // ---- player -------------------------------------------------------------------------------

    /// A ten-frame, ten-fps AVI (one second) whose frame `f` has a red value of `f`.
    fn player_video() -> Video {
        Video::open(&Avi::new(3, 2, 24, 10, 255).build()).unwrap()
    }

    fn frame_of(player: &mut VideoPlayer) -> u8 {
        player.rgba().unwrap()[0]
    }

    #[test]
    fn a_player_at_normal_speed_moves_a_frame_every_six_ticks() {
        let mut player = VideoPlayer::new(player_video(), false);
        for _ in 0..5 {
            assert!(!player.advance());
        }
        assert!(player.advance());
        assert_eq!(frame_of(&mut player), 1);
        assert_eq!(player.timing(), (100, 1000));
    }

    #[test]
    fn a_faster_player_moves_through_the_video_by_its_speed() {
        // Ticks needed for the second frame (100 ms of video) at each speed.
        for (speed_pct, ticks) in [(150, 4), (200, 3), (300, 2)] {
            let mut player = VideoPlayer::new(player_video(), false);
            player.set_speed_pct(speed_pct);
            for tick in 1..=ticks {
                let changed = player.advance();
                assert_eq!(changed, tick == ticks, "speed {speed_pct}%, tick {tick}");
            }
            assert_eq!(frame_of(&mut player), 1, "speed {speed_pct}%");
            assert_eq!(player.timing().0, 100, "speed {speed_pct}%");
        }
    }

    #[test]
    fn a_player_at_zero_percent_pauses_and_a_positive_speed_resumes() {
        let mut player = VideoPlayer::new(player_video(), false);
        for _ in 0..6 {
            player.advance();
        }
        assert_eq!(player.timing().0, 100);
        player.set_speed_pct(0);
        for _ in 0..100 {
            assert!(!player.advance());
        }
        assert_eq!((frame_of(&mut player), player.timing().0), (1, 100));
        player.set_speed_pct(-40);
        assert!(!player.advance());
        assert_eq!(player.timing().0, 100);
        player.set_speed_pct(200);
        for _ in 0..3 {
            player.advance();
        }
        assert_eq!((frame_of(&mut player), player.timing().0), (2, 200));
    }

    #[test]
    fn a_player_can_be_paused_and_resumed_at_its_own_speed() {
        let mut player = VideoPlayer::new(player_video(), false);
        player.set_speed_pct(300);
        player.set_playing(false);
        assert!(!player.advance());
        assert_eq!(player.timing().0, 0);
        player.set_playing(true);
        player.advance();
        player.advance();
        assert_eq!(player.timing().0, 100, "the 300% rate survived the pause");
    }

    #[test]
    fn a_player_seeks_to_a_millisecond_position() {
        let mut player = VideoPlayer::new(player_video(), false);
        player.seek_ms(450);
        assert_eq!((frame_of(&mut player), player.timing()), (4, (450, 1000)));
        player.seek_ms(-5);
        assert_eq!((frame_of(&mut player), player.timing().0), (0, 0));
        player.seek_ms(5000);
        assert_eq!((frame_of(&mut player), player.timing().0), (9, 1000));
        player.seek_ms(300);
        assert!(
            !player.advance() || player.timing().0 > 300,
            "the clock goes on from there"
        );
        assert_eq!(player.timing().0, 316);
    }

    #[test]
    fn a_seek_while_paused_shows_the_frame_and_keeps_it() {
        let mut player = VideoPlayer::new(player_video(), false);
        player.set_playing(false);
        player.seek_ms(700);
        assert!(!player.advance());
        assert_eq!((frame_of(&mut player), player.timing().0), (7, 700));
    }

    #[test]
    fn a_looping_player_wraps_its_seek_and_its_clock() {
        let mut player = VideoPlayer::new(player_video(), true);
        player.seek_ms(1250);
        assert_eq!((frame_of(&mut player), player.timing().0), (2, 250));
        player.set_speed_pct(300);
        // 300% moves 50 ms a tick: 15 ticks make 750 ms, so 250 + 750 = 1000 ms wraps to the start.
        for _ in 0..15 {
            player.advance();
        }
        assert_eq!((frame_of(&mut player), player.timing().0), (0, 0));
    }

    #[test]
    fn a_player_exposes_the_audio_of_its_video() {
        let units = encode_flat_frames(&LUMAS);
        let file = mp4_file(&[video_track(&units), audio_track(2)]);
        let player = VideoPlayer::new(Video::open(&file).unwrap(), false);
        assert_eq!(player.audio_pcm().map(|a| a.samples.len()), Some(2 * 1024));
        assert!(
            VideoPlayer::new(player_video(), false)
                .audio_pcm()
                .is_none()
        );
    }
}
