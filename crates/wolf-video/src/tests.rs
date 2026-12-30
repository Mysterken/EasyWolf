//! The decoder against streams built in memory: a 16x16, 4:2:0 video whose
//! headers carry one flat quantizer and a Huffman tree that codes every token
//! as its own five bits, so each test spells out the tokens it means.

use super::bits::BitReader;
use super::frame::{long_run_length, short_run_length};
use super::{Decoder, Video, VideoError, VideoPlayer};
use crate::fixtures::*;

fn decoder() -> Decoder {
    Decoder::new(&info_packet(0), &setup_packet()).unwrap()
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
    let mut video = Video::open(&sample_avi()).unwrap();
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
mod containers {
    use super::super::mp4::{DecodeWork, Mp4Video, to_rgba};
    use super::{Video, VideoError, VideoPlayer, converted};
    use crate::fixtures::*;

    // ---- RIFF / AVI builder -------------------------------------------------------------------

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

    // ---- synthetic H.264 ----------------------------------------------------------------------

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
