use super::*;
use pretty_assertions::assert_eq;

const GREY: Color = Color::rgb(100, 100, 100);

fn buffer(width: u32, height: u32, fill: Color) -> Vec<Color> {
    vec![fill; width as usize * height as usize]
}

fn stats() -> HudStats {
    HudStats {
        fps: 59.9,
        frame_time_ms: 16.6,
        tick_time_us: 120,
        draw_time_us: 350,
        heap_bytes: Some(50_541_363),
        audio_latency_ms: None,
        low_1_pct_fps: None,
        target_fps: 60.0,
    }
}

const MODES: [HudMode; 3] = [HudMode::Minimal, HudMode::Standard, HudMode::Detailed];
const CORNERS: [HudCorner; 4] = [
    HudCorner::TopLeft,
    HudCorner::TopRight,
    HudCorner::BottomLeft,
    HudCorner::BottomRight,
];

#[test]
fn ui_scale_follows_the_short_side() {
    assert_eq!(ui_scale(640, 480), 1);
    assert_eq!(ui_scale(1280, 720), 1);
    assert_eq!(ui_scale(1920, 1080), 2);
    assert_eq!(ui_scale(3840, 2160), 4);
    // The short side decides, in either orientation.
    assert_eq!(ui_scale(1080, 1920), 2);
    assert_eq!(ui_scale(2344, 2156), 4);
    assert_eq!(ui_scale(0, 0), 1);
}

#[test]
fn defaults_match_the_settings_file_defaults() {
    assert_eq!(HudMode::default(), HudMode::Off);
    assert_eq!(HudCorner::default(), HudCorner::TopRight);
}

#[test]
fn blend_pixel_composites_and_clips() {
    let mut pixels = buffer(4, 4, Color::BLACK);
    let mut canvas = OverlayCanvas::from_slice(4, 4, &mut pixels);
    canvas.blend_pixel(1, 2, Color::rgba(255, 255, 255, 128));
    canvas.blend_pixel(-1, 0, Color::WHITE);
    canvas.blend_pixel(0, -1, Color::WHITE);
    canvas.blend_pixel(4, 0, Color::WHITE);
    canvas.blend_pixel(0, 4, Color::WHITE);
    canvas.blend_pixel(i32::MIN, i32::MAX, Color::WHITE);
    assert_eq!(pixels[2 * 4 + 1], Color::rgb(128, 128, 128));
    assert_eq!(pixels.iter().filter(|&&p| p != Color::BLACK).count(), 1);
}

#[test]
fn alpha_blending_over_a_known_background() {
    let mut pixels = buffer(2, 1, GREY);
    let mut canvas = OverlayCanvas::from_slice(2, 1, &mut pixels);
    let source = Color::rgba(200, 0, 50, 128);
    canvas.blend_pixel(0, 0, source);
    // (c_src * 128 + c_bg * 127 + 127) / 255, per channel, opaque result.
    assert_eq!(pixels[0], Color::rgb(150, 50, 75));
    assert_eq!(pixels[0], source.blend_over(GREY));
    assert_eq!(pixels[1], GREY);
}

#[test]
fn short_pixel_slice_clips_instead_of_panicking() {
    let mut pixels = buffer(4, 2, Color::BLACK);
    let mut canvas = OverlayCanvas::from_slice(4, 4, &mut pixels);
    canvas.fill_rect(0, 0, 4, 4, Color::WHITE);
    assert!(pixels.iter().all(|&p| p == Color::WHITE));
}

#[test]
fn from_framebuffer_draws_into_the_framebuffer() {
    let mut fb = FrameBuffer::new(3, 2);
    OverlayCanvas::from_framebuffer(&mut fb).fill_rect(1, 0, 1, 2, Color::RED);
    assert_eq!(fb.get_pixel(1, 0), Some(Color::RED));
    assert_eq!(fb.get_pixel(1, 1), Some(Color::RED));
    assert_eq!(fb.get_pixel(0, 0), Some(Color::BLACK));
    assert_eq!(fb.get_pixel(2, 1), Some(Color::BLACK));
}

#[test]
fn fill_rect_blends_inside_and_clips_at_the_edges() {
    let mut pixels = buffer(6, 6, Color::BLACK);
    let mut canvas = OverlayCanvas::from_slice(6, 6, &mut pixels);
    // Hangs off the top-left corner: only (0..2, 0..2) is on the canvas.
    canvas.fill_rect(-3, -3, 5, 5, Color::rgba(255, 255, 255, 128));
    let grey = Color::rgb(128, 128, 128);
    for y in 0..6usize {
        for x in 0..6usize {
            let expected = if x < 2 && y < 2 { grey } else { Color::BLACK };
            assert_eq!(pixels[y * 6 + x], expected, "({x}, {y})");
        }
    }
    // Wholly outside, or empty: no change.
    let before = pixels.clone();
    let mut canvas = OverlayCanvas::from_slice(6, 6, &mut pixels);
    canvas.fill_rect(6, 0, 3, 3, Color::WHITE);
    canvas.fill_rect(0, 6, 3, 3, Color::WHITE);
    canvas.fill_rect(2, 2, 0, 3, Color::WHITE);
    canvas.fill_rect(i32::MAX, i32::MAX, u32::MAX, u32::MAX, Color::WHITE);
    canvas.fill_rect(i32::MIN, i32::MIN, 10, 10, Color::WHITE);
    assert_eq!(pixels, before);
}

#[test]
fn rounded_rect_cuts_the_corners_and_keeps_the_body() {
    let mut pixels = buffer(20, 12, Color::BLACK);
    let mut canvas = OverlayCanvas::from_slice(20, 12, &mut pixels);
    canvas.fill_rounded_rect(2, 2, 16, 8, 4, Color::WHITE);
    let at = |x: usize, y: usize| pixels[y * 20 + x];
    // Corner pixels stay background; the body and straight edges are solid.
    for (x, y) in [(2, 2), (17, 2), (2, 9), (17, 9)] {
        assert_eq!(at(x, y), Color::BLACK, "corner ({x}, {y})");
    }
    for (x, y) in [(10, 6), (6, 2), (6, 9), (2, 6), (17, 6), (5, 5)] {
        assert_eq!(at(x, y), Color::WHITE, "body ({x}, {y})");
    }
    // The pixel diagonal to a corner is partly covered: neither background nor solid.
    let edge = at(3, 3);
    assert!(edge != Color::BLACK && edge != Color::WHITE, "{edge:?}");
    // Outside the rectangle is untouched.
    assert_eq!(at(1, 6), Color::BLACK);
    assert_eq!(at(18, 6), Color::BLACK);
}

#[test]
fn rounded_rect_is_symmetric() {
    let mut pixels = buffer(16, 16, Color::BLACK);
    OverlayCanvas::from_slice(16, 16, &mut pixels).fill_rounded_rect(0, 0, 16, 16, 6, Color::WHITE);
    for y in 0..16usize {
        for x in 0..16usize {
            assert_eq!(
                pixels[y * 16 + x],
                pixels[y * 16 + (15 - x)],
                "x ({x}, {y})"
            );
            assert_eq!(
                pixels[y * 16 + x],
                pixels[(15 - y) * 16 + x],
                "y ({x}, {y})"
            );
        }
    }
}

#[test]
fn rounded_rect_radius_is_limited_to_half_the_short_side() {
    let mut pill = buffer(10, 4, Color::BLACK);
    OverlayCanvas::from_slice(10, 4, &mut pill).fill_rounded_rect(0, 0, 10, 4, 100, Color::WHITE);
    let mut capped = buffer(10, 4, Color::BLACK);
    OverlayCanvas::from_slice(10, 4, &mut capped).fill_rounded_rect(0, 0, 10, 4, 2, Color::WHITE);
    assert_eq!(pill, capped);
}

#[test]
fn stroked_rounded_rect_draws_only_the_ring() {
    let mut pixels = buffer(20, 12, Color::BLACK);
    OverlayCanvas::from_slice(20, 12, &mut pixels).stroke_rounded_rect(
        2,
        2,
        16,
        8,
        3,
        Color::WHITE,
    );
    let at = |x: usize, y: usize| pixels[y * 20 + x];
    // The straight edges are solid, the inside and the outside untouched.
    for (x, y) in [(8, 2), (8, 9), (2, 6), (17, 6)] {
        assert_eq!(at(x, y), Color::WHITE, "edge ({x}, {y})");
    }
    for (x, y) in [(10, 6), (8, 3), (3, 6), (1, 6), (8, 1), (18, 6), (2, 2)] {
        assert_eq!(at(x, y), Color::BLACK, "off the ring ({x}, {y})");
    }
    // The corner arc is anti-aliased.
    let arc = at(3, 3);
    assert!(arc != Color::BLACK, "{arc:?}");
}

#[test]
fn stroked_rounded_rect_is_symmetric_and_tolerates_degenerate_sizes() {
    let mut pixels = buffer(16, 16, Color::BLACK);
    OverlayCanvas::from_slice(16, 16, &mut pixels).stroke_rounded_rect(
        0,
        0,
        16,
        16,
        6,
        Color::WHITE,
    );
    for y in 0..16usize {
        for x in 0..16usize {
            assert_eq!(pixels[y * 16 + x], pixels[y * 16 + (15 - x)], "({x}, {y})");
            assert_eq!(pixels[y * 16 + x], pixels[(15 - y) * 16 + x], "({x}, {y})");
        }
    }
    let mut small = buffer(8, 8, Color::BLACK);
    let mut canvas = OverlayCanvas::from_slice(8, 8, &mut small);
    canvas.stroke_rounded_rect(1, 1, 2, 2, 4, Color::WHITE);
    canvas.stroke_rounded_rect(0, 0, 0, 0, 3, Color::WHITE);
    canvas.stroke_rounded_rect(-20, -20, 10, 10, 3, Color::WHITE);
    canvas.stroke_rounded_rect(-4, -4, 100, 100, 6, Color::WHITE);
    canvas.stroke_rounded_rect(i32::MAX, i32::MAX, u32::MAX, u32::MAX, 3, Color::WHITE);
}

#[test]
fn the_modal_symbols_have_glyphs_of_their_own() {
    for c in ['\u{2715}', '\u{2699}'] {
        assert_ne!(font::glyph(c), font::glyph('?'), "{c:?}");
    }
}

#[test]
fn rounded_rect_with_zero_radius_or_clipped_is_safe() {
    let mut square = buffer(8, 8, Color::BLACK);
    OverlayCanvas::from_slice(8, 8, &mut square).fill_rounded_rect(1, 1, 4, 4, 0, Color::WHITE);
    let mut plain = buffer(8, 8, Color::BLACK);
    OverlayCanvas::from_slice(8, 8, &mut plain).fill_rect(1, 1, 4, 4, Color::WHITE);
    assert_eq!(square, plain);

    let mut pixels = buffer(8, 8, Color::BLACK);
    let mut canvas = OverlayCanvas::from_slice(8, 8, &mut pixels);
    canvas.fill_rounded_rect(-20, -20, 10, 10, 3, Color::WHITE);
    canvas.fill_rounded_rect(20, 20, 10, 10, 3, Color::WHITE);
    canvas.fill_rounded_rect(-4, -4, 100, 100, 6, Color::WHITE);
    canvas.fill_rounded_rect(0, 0, 0, 0, 3, Color::WHITE);
    // The big one covers the middle of the canvas.
    assert_eq!(pixels[4 * 8 + 4], Color::WHITE);
}

#[test]
fn draw_text_paints_exactly_the_glyph_pixels() {
    for (c, scale) in [('A', 1u32), ('A', 3), ('g', 2), ('あ', 2)] {
        let (w, h) = (8 * scale, 8 * scale);
        let mut pixels = buffer(w, h, Color::BLACK);
        OverlayCanvas::from_slice(w, h, &mut pixels).draw_text(
            &c.to_string(),
            0,
            0,
            scale,
            Color::WHITE,
        );
        let mut set = 0;
        for y in 0..h {
            for x in 0..w {
                let bit = font::glyph(c)[(y / scale) as usize] & (1 << (x / scale)) != 0;
                let drawn = pixels[(y * w + x) as usize] == Color::WHITE;
                assert_eq!(drawn, bit, "{c:?} at scale {scale}, ({x}, {y})");
                set += u32::from(drawn);
            }
        }
        assert!(set > 0, "{c:?} drew nothing");
    }
    // A Japanese character has its own glyph, not the replacement.
    assert_ne!(font::glyph('あ'), font::glyph('?'));
}

#[test]
fn draw_text_advances_eight_pixels_per_character() {
    assert_eq!(text_width("", 3), 0);
    assert_eq!(text_width("abc", 1), 24);
    assert_eq!(text_width("あa", 2), 32);
    assert_eq!(text_width("a", 0), 8);

    let mut pixels = buffer(32, 8, Color::BLACK);
    let mut canvas = OverlayCanvas::from_slice(32, 8, &mut pixels);
    canvas.draw_text("II", 0, 0, 1, Color::WHITE);
    let mut second = buffer(32, 8, Color::BLACK);
    let mut canvas = OverlayCanvas::from_slice(32, 8, &mut second);
    canvas.draw_text("I", 0, 0, 1, Color::WHITE);
    canvas.draw_text("I", 8, 0, 1, Color::WHITE);
    assert_eq!(pixels, second);
}

#[test]
fn draw_text_clips_at_every_edge() {
    let mut pixels = buffer(8, 8, Color::BLACK);
    let mut canvas = OverlayCanvas::from_slice(8, 8, &mut pixels);
    canvas.draw_text("MMMM", -12, -3, 2, Color::WHITE);
    canvas.draw_text("MMMM", 4, 5, 3, Color::WHITE);
    canvas.draw_text("M", i32::MAX, i32::MAX, 1, Color::WHITE);
    canvas.draw_text("M", i32::MIN, i32::MIN, 1, Color::WHITE);
}

#[test]
fn fps_color_thresholds() {
    // Unset (0) means a 60 fps game: green from 57.6, yellow from 30.
    assert_eq!(fps_color(60.0, 0.0), FPS_GOOD);
    assert_eq!(fps_color(58.0, 60.0), FPS_GOOD);
    assert_eq!(fps_color(57.5, 60.0), FPS_OK);
    assert_eq!(fps_color(30.0, 60.0), FPS_OK);
    assert_eq!(fps_color(29.9, 60.0), FPS_BAD);
    assert_eq!(fps_color(0.0, 60.0), FPS_BAD);
    assert_eq!(fps_color(f32::NAN, 60.0), FPS_BAD);
    // A 30 fps game at 30 is healthy; the same rate in a 60 fps game is not.
    assert_eq!(fps_color(30.0, 30.0), FPS_GOOD);
    assert_eq!(fps_color(28.8, 30.0), FPS_GOOD);
    assert_eq!(fps_color(28.7, 30.0), FPS_OK);
    assert_eq!(fps_color(15.0, 30.0), FPS_OK);
    assert_eq!(fps_color(14.9, 30.0), FPS_BAD);
    assert_eq!(fps_color(30.0, 60.0), FPS_OK);
    assert_eq!(fps_color(60.0, f32::NAN), FPS_GOOD);
    assert_eq!(fps_color(60.0, -5.0), FPS_GOOD);
    assert_eq!(effective_target_fps(0.0), 60.0);
    assert_eq!(effective_target_fps(30.0), 30.0);
    assert_eq!(FPS_GOOD, Color::rgb(0x4A, 0xDE, 0x80));
    assert_eq!(FPS_OK, Color::rgb(0xFA, 0xCC, 0x15));
    assert_eq!(FPS_BAD, Color::rgb(0xF8, 0x71, 0x71));
}

#[test]
fn hud_text_per_mode() {
    let s = stats();
    assert_eq!(hud_lines(HudMode::Off, &s), Vec::<String>::new());
    assert_eq!(hud_lines(HudMode::Minimal, &s), ["[59.9 FPS]"]);
    assert_eq!(hud_lines(HudMode::Standard, &s), ["[59.9 FPS | 16.6ms]"]);
    assert_eq!(
        hud_lines(HudMode::Detailed, &s),
        [
            "FPS: 59.9 (16.6ms)",
            "Tick:   0.1ms | Draw:   0.4ms",
            "RAM: 48.2 MiB"
        ]
    );
    let no_heap = HudStats {
        heap_bytes: None,
        ..s
    };
    assert_eq!(hud_lines(HudMode::Detailed, &no_heap).len(), 2);
}

#[test]
fn audio_telemetry_renders_in_the_detailed_hud() {
    let with_audio = HudStats {
        audio_latency_ms: Some(12.34),
        ..stats()
    };
    assert_eq!(
        hud_lines(HudMode::Detailed, &with_audio),
        [
            "FPS: 59.9 (16.6ms)",
            "Tick:   0.1ms | Draw:   0.4ms",
            "Audio: 12.3ms",
            "RAM: 48.2 MiB"
        ]
    );
    // The shorter modes do not carry it; neither does a stream that reports nothing.
    for mode in [HudMode::Minimal, HudMode::Standard] {
        assert_eq!(hud_lines(mode, &with_audio), hud_lines(mode, &stats()));
    }
    assert_eq!(hud_lines(HudMode::Detailed, &stats()).len(), 3);
    let broken = HudStats {
        audio_latency_ms: Some(f32::NAN),
        ..stats()
    };
    assert_eq!(hud_lines(HudMode::Detailed, &broken)[2], "Audio: 0.0ms");
}

#[test]
fn the_one_percent_low_shows_in_the_detailed_hud_only_when_measured() {
    let measured = HudStats {
        low_1_pct_fps: Some(58.82),
        ..stats()
    };
    assert_eq!(
        hud_lines(HudMode::Detailed, &measured),
        [
            "FPS: 59.9 (16.6ms)",
            "Tick:   0.1ms | Draw:   0.4ms",
            "1% low: 58.8",
            "RAM: 48.2 MiB"
        ]
    );
    assert_eq!(
        hud_lines(HudMode::Detailed, &stats()).len(),
        3,
        "None: no line"
    );
    for mode in [HudMode::Minimal, HudMode::Standard] {
        assert_eq!(hud_lines(mode, &measured), hud_lines(mode, &stats()));
    }
}

#[test]
fn the_one_percent_low_is_the_rate_of_the_p99_present_interval() {
    assert_eq!(HudStats::low_1_pct_from_p99_us(0), None, "no samples yet");
    assert_eq!(
        HudStats::low_1_pct_from_p99_us(16_667).map(|v| v.round()),
        Some(60.0)
    );
    assert_eq!(
        HudStats::low_1_pct_from_p99_us(33_333).map(|v| v.round()),
        Some(30.0)
    );
    assert!(HudStats::low_1_pct_from_p99_us(u64::MAX).is_some());
}

#[test]
fn hud_text_survives_non_finite_stats() {
    let s = HudStats {
        fps: f32::NAN,
        frame_time_ms: f32::INFINITY,
        ..HudStats::default()
    };
    assert_eq!(hud_lines(HudMode::Standard, &s), ["[0.0 FPS | 0.0ms]"]);
    assert_eq!(mebibytes(0), "0.0 MiB");
    assert_eq!(micros_as_ms(0), "0.0ms");
    assert_eq!(micros_as_ms(49), "0.0ms");
    assert_eq!(micros_as_ms(50), "0.1ms");
    assert_eq!(micros_as_ms(16_667), "16.7ms");
    assert_eq!(
        micros_as_ms(u64::MAX),
        format!("{}.{}ms", u64::MAX / 1000, (u64::MAX / 100) % 10)
    );
    assert_eq!(mebibytes(1 << 20), "1.0 MiB");
    assert_eq!(mebibytes(usize::MAX).chars().last(), Some('B'));
}

#[test]
fn off_makes_no_pixel_writes() {
    for (w, h) in [(640, 480), (1920, 1080)] {
        for corner in CORNERS {
            let mut pixels = buffer(w, h, GREY);
            let mut canvas = OverlayCanvas::from_slice(w, h, &mut pixels);
            render_hud(&mut canvas, HudMode::Off, corner, &stats());
            assert!(pixels.iter().all(|&p| p == GREY));
            assert_eq!(hud_bounds(w, h, HudMode::Off, corner, &stats()), None);
        }
    }
}

#[test]
fn badges_sit_at_the_documented_offsets() {
    let s = stats();
    for (w, h) in [(640, 480), (1280, 720), (1920, 1080), (3840, 2160)] {
        let scale = ui_scale(w, h);
        let pad = i32::try_from(12 * scale).unwrap();
        for mode in MODES {
            let at = |corner| hud_bounds(w, h, mode, corner, &s).unwrap();
            let (bw, bh) = (at(HudCorner::TopLeft).width, at(HudCorner::TopLeft).height);
            let (bw_i, bh_i) = (i32::try_from(bw).unwrap(), i32::try_from(bh).unwrap());
            let (cw, ch) = (i32::try_from(w).unwrap(), i32::try_from(h).unwrap());
            let right = cw - bw_i - pad;
            let bottom = ch - bh_i - pad;
            assert_eq!(
                (at(HudCorner::TopLeft).x, at(HudCorner::TopLeft).y),
                (pad, pad)
            );
            assert_eq!(
                (at(HudCorner::TopRight).x, at(HudCorner::TopRight).y),
                (right, pad)
            );
            assert_eq!(
                (at(HudCorner::BottomLeft).x, at(HudCorner::BottomLeft).y),
                (pad, bottom)
            );
            assert_eq!(
                (at(HudCorner::BottomRight).x, at(HudCorner::BottomRight).y),
                (right, bottom)
            );
        }
    }
}

#[test]
fn badges_fit_the_canvas_at_every_corner_and_size() {
    let s = stats();
    for (w, h) in [
        (640, 480),
        (480, 640),
        (1280, 720),
        (1920, 1080),
        (2344, 2156),
        (3840, 2160),
    ] {
        for mode in MODES {
            for corner in CORNERS {
                let b = hud_bounds(w, h, mode, corner, &s).unwrap();
                assert!(b.x >= 0 && b.y >= 0, "{mode:?} {corner:?} {w}x{h}: {b:?}");
                let right = i64::from(b.x) + i64::from(b.width);
                let bottom = i64::from(b.y) + i64::from(b.height);
                assert!(right <= i64::from(w), "{mode:?} {corner:?} {w}x{h}: {b:?}");
                assert!(bottom <= i64::from(h), "{mode:?} {corner:?} {w}x{h}: {b:?}");
            }
        }
    }
}

#[test]
fn badges_on_a_tiny_canvas_never_go_negative() {
    let s = stats();
    for corner in CORNERS {
        let b = hud_bounds(40, 30, HudMode::Detailed, corner, &s).unwrap();
        assert!(b.x >= 0 && b.y >= 0, "{corner:?}: {b:?}");
    }
    // And drawing into a zero-sized canvas is harmless.
    let mut none: Vec<Color> = Vec::new();
    let mut canvas = OverlayCanvas::from_slice(0, 0, &mut none);
    render_hud(&mut canvas, HudMode::Detailed, HudCorner::BottomRight, &s);
}

#[test]
fn detailed_card_is_taller_and_wider_than_the_pill() {
    let s = stats();
    let pill = hud_bounds(1920, 1080, HudMode::Minimal, HudCorner::TopLeft, &s).unwrap();
    let standard = hud_bounds(1920, 1080, HudMode::Standard, HudCorner::TopLeft, &s).unwrap();
    let card = hud_bounds(1920, 1080, HudMode::Detailed, HudCorner::TopLeft, &s).unwrap();
    assert!(standard.width > pill.width);
    assert_eq!(standard.height, pill.height);
    assert!(card.height > 2 * pill.height - 8 * 2);
    let no_heap = HudStats {
        heap_bytes: None,
        ..s
    };
    let two = hud_bounds(1920, 1080, HudMode::Detailed, HudCorner::TopLeft, &no_heap).unwrap();
    assert!(two.height < card.height);
}

#[test]
fn render_only_touches_pixels_inside_the_bounds() {
    let s = stats();
    let (w, h) = (1280u32, 720u32);
    for mode in MODES {
        for corner in CORNERS {
            let mut pixels = buffer(w, h, GREY);
            let mut canvas = OverlayCanvas::from_slice(w, h, &mut pixels);
            render_hud(&mut canvas, mode, corner, &s);
            let b = hud_bounds(w, h, mode, corner, &s).unwrap();
            let mut changed = 0;
            for y in 0..h {
                for x in 0..w {
                    if pixels[(y * w + x) as usize] == GREY {
                        continue;
                    }
                    changed += 1;
                    let inside = i64::from(x) >= i64::from(b.x)
                        && i64::from(x) < i64::from(b.x) + i64::from(b.width)
                        && i64::from(y) >= i64::from(b.y)
                        && i64::from(y) < i64::from(b.y) + i64::from(b.height);
                    assert!(inside, "{mode:?} {corner:?} wrote ({x}, {y}) outside {b:?}");
                }
            }
            assert!(changed > 0, "{mode:?} {corner:?} drew nothing");
        }
    }
}

#[test]
fn the_badge_keeps_its_width_and_place_as_the_numbers_change() {
    let narrow = HudStats {
        fps: 5.0,
        frame_time_ms: 9.5,
        tick_time_us: 5,
        draw_time_us: 7,
        heap_bytes: Some(1 << 20),
        audio_latency_ms: Some(4.5),
        low_1_pct_fps: Some(4.0),
        target_fps: 60.0,
    };
    let wide = HudStats {
        fps: 144.4,
        frame_time_ms: 99.9,
        tick_time_us: 99_999,
        draw_time_us: 12_345,
        heap_bytes: Some(1 << 30),
        audio_latency_ms: Some(123.4),
        low_1_pct_fps: Some(144.4),
        target_fps: 144.0,
    };
    for (w, h) in [(640, 480), (1920, 1080), (2400, 1080)] {
        for mode in MODES {
            for corner in CORNERS {
                let a = hud_bounds(w, h, mode, corner, &narrow).unwrap();
                let b = hud_bounds(w, h, mode, corner, &wide).unwrap();
                assert_eq!(a, b, "{mode:?} {corner:?} at {w}x{h}");
                assert_eq!(
                    a,
                    hud_bounds(w, h, mode, corner, &HudStats::default())
                        .map(|zero| HudBounds {
                            height: a.height,
                            y: a.y,
                            ..zero
                        })
                        .unwrap(),
                    "an idle HUD is as wide: {mode:?} {corner:?}"
                );
            }
        }
    }
}

#[test]
fn the_badge_pads_its_lines_apart_and_draws_a_hairline() {
    let (w, h) = (640u32, 480u32);
    let scale = ui_scale(w, h);
    let s = stats();
    let b = hud_bounds(w, h, HudMode::Detailed, HudCorner::TopLeft, &s).unwrap();
    // Three lines of the 8-pixel glyph, two gaps of 5, and 6 above and below.
    assert_eq!(b.height, (3 * GLYPH_SIZE + 2 * 5 + 2 * 6) * scale);
    assert_eq!(
        b.width,
        text_width("Tick: 99999us | Draw: 99999us", scale) + 2 * 8 * scale
    );
    let mut pixels = buffer(w, h, Color::BLACK);
    let mut canvas = OverlayCanvas::from_slice(w, h, &mut pixels);
    render_hud(&mut canvas, HudMode::Detailed, HudCorner::TopLeft, &s);
    let at = |x: i32, y: i32| pixels[(y as u32 * w + x as u32) as usize];
    // Mid-height on the left edge: the hairline is lighter than the backing inside it.
    let y = b.y + i32::try_from(b.height / 2).unwrap();
    let backing = BADGE_BACKGROUND.blend_over(Color::BLACK);
    assert_eq!(at(b.x + 1, y), backing);
    assert_ne!(at(b.x, y), backing, "the edge is the hairline");
    assert!(at(b.x, y).r > backing.r);
}

#[test]
fn pill_background_is_the_translucent_backing() {
    let s = stats();
    let (w, h) = (640u32, 480u32);
    let mut pixels = buffer(w, h, Color::BLACK);
    let mut canvas = OverlayCanvas::from_slice(w, h, &mut pixels);
    render_hud(&mut canvas, HudMode::Minimal, HudCorner::TopLeft, &s);
    let b = hud_bounds(w, h, HudMode::Minimal, HudCorner::TopLeft, &s).unwrap();
    // Mid-height at the pill's left padding column: backing, no text, no rounding.
    let (x, y) = (b.x as u32 + 1, b.y as u32 + b.height / 2);
    assert_eq!(
        pixels[(y * w + x) as usize],
        BADGE_BACKGROUND.blend_over(Color::BLACK)
    );
}

#[test]
fn hud_text_takes_the_fps_color() {
    let (w, h) = (640u32, 480u32);
    for (fps, expected) in [(59.9, FPS_GOOD), (50.0, FPS_OK), (20.0, FPS_BAD)] {
        let s = HudStats {
            fps,
            ..HudStats::default()
        };
        for mode in [HudMode::Minimal, HudMode::Standard, HudMode::Detailed] {
            let mut pixels = buffer(w, h, Color::BLACK);
            let mut canvas = OverlayCanvas::from_slice(w, h, &mut pixels);
            render_hud(&mut canvas, mode, HudCorner::TopRight, &s);
            assert!(pixels.contains(&expected), "{mode:?} at {fps} fps");
            for other in [FPS_GOOD, FPS_OK, FPS_BAD] {
                if other != expected {
                    assert!(
                        !pixels.contains(&other),
                        "{mode:?} at {fps} fps has {other:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn hud_scales_with_the_window() {
    let s = stats();
    let small = hud_bounds(640, 480, HudMode::Standard, HudCorner::TopLeft, &s).unwrap();
    let large = hud_bounds(1920, 1080, HudMode::Standard, HudCorner::TopLeft, &s).unwrap();
    assert_eq!(large.width, small.width * 2);
    assert_eq!(large.height, small.height * 2);
    assert_eq!(large.x, small.x * 2);
}

fn test_face() -> FontFace {
    FontFace::from_vec(crate::test_font::synthetic_font("Test Sans"), 0).unwrap()
}

fn painted(pixels: &[Color], w: u32) -> Vec<(u32, u32)> {
    let w = w as usize;
    pixels
        .iter()
        .enumerate()
        .filter(|(_, p)| **p != Color::TRANSPARENT)
        .map(|(i, _)| (u32::try_from(i % w).unwrap(), u32::try_from(i / w).unwrap()))
        .collect()
}

#[test]
fn a_face_sets_the_advance_of_each_character() {
    let face = test_face();
    let mut none: Vec<Color> = Vec::new();
    let canvas = OverlayCanvas::from_slice(0, 0, &mut none).with_font(Some(&face));
    // Advances of 1000 units to the em at 12 pixels per scale: i 3.6, m 9.6.
    assert_eq!(canvas.text_width("", 1), 0);
    assert_eq!(canvas.text_width("il", 1), 8);
    assert_eq!(canvas.text_width("m", 1), 10);
    assert_eq!(canvas.text_width("mi", 1), 14);
    assert_eq!(canvas.text_width("m", 2), 20);
    // A character the face lacks takes the built-in font's 8-pixel cell.
    assert_eq!(canvas.text_width("Z", 1), 8);
    assert_eq!(canvas.text_width("Z", 3), 24);
}

#[test]
fn without_a_face_the_canvas_measures_like_the_free_function() {
    let mut none: Vec<Color> = Vec::new();
    let canvas = OverlayCanvas::from_slice(0, 0, &mut none);
    assert_eq!(canvas.text_width("abc", 2), text_width("abc", 2));
    let canvas = canvas.with_font(None);
    assert_eq!(canvas.text_width("あa", 2), 32);
}

#[test]
fn a_face_draws_smooth_glyphs_inside_its_advance() {
    let face = test_face();
    let (w, h) = (40, 24);
    let mut pixels = buffer(w, h, Color::TRANSPARENT);
    OverlayCanvas::from_slice(w, h, &mut pixels)
        .with_font(Some(&face))
        .draw_text("m", 4, 4, 1, Color::WHITE);
    let ink = painted(&pixels, w);
    assert!(!ink.is_empty());
    let (min_x, max_x) = (
        ink.iter().map(|p| p.0).min().unwrap(),
        ink.iter().map(|p| p.0).max().unwrap(),
    );
    // The box leaves 100 units (1.2 px) at each side of the 9.6 px advance.
    assert!(min_x >= 4 && max_x < 4 + 10, "{min_x}..={max_x}");
    // The box's edges fall between pixels: some pixels are partly covered.
    assert!(
        pixels.iter().any(|p| p.a != 0 && p.a != 255),
        "edges are anti-aliased"
    );
    // The face's ascent 9.6 and descent 2.4 px are centered in the 8 px cell at y = 4:
    // the baseline is at 4 + 4 + 3.6, rounded to 12; the box is 8.4 px tall above it.
    let (min_y, max_y) = (
        ink.iter().map(|p| p.1).min().unwrap(),
        ink.iter().map(|p| p.1).max().unwrap(),
    );
    assert_eq!((min_y, max_y), (3, 11));
}

#[test]
fn the_second_character_starts_after_the_advance_of_the_first() {
    let face = test_face();
    let (w, h) = (48, 24);
    let mut pixels = buffer(w, h, Color::TRANSPARENT);
    OverlayCanvas::from_slice(w, h, &mut pixels)
        .with_font(Some(&face))
        .draw_text("mm", 0, 0, 1, Color::WHITE);
    let columns: std::collections::BTreeSet<u32> =
        painted(&pixels, w).into_iter().map(|p| p.0).collect();
    // Two boxes with the 2.4 px of margin between their ink: a gap column in the middle.
    assert!((0..20).any(|x| !columns.contains(&x) && x > 1 && x < 18));
    assert!(columns.iter().any(|&x| x >= 12));
}

#[test]
fn a_character_the_face_lacks_is_drawn_by_the_builtin_font() {
    let face = test_face();
    let (w, h) = (24, 12);
    let mut with_face = buffer(w, h, Color::TRANSPARENT);
    OverlayCanvas::from_slice(w, h, &mut with_face)
        .with_font(Some(&face))
        .draw_text("Z", 2, 1, 1, Color::WHITE);
    let mut builtin = buffer(w, h, Color::TRANSPARENT);
    OverlayCanvas::from_slice(w, h, &mut builtin).draw_text("Z", 2, 1, 1, Color::WHITE);
    assert!(!painted(&builtin, w).is_empty());
    assert_eq!(with_face, builtin);
}

#[test]
fn a_face_clips_at_every_edge() {
    let face = test_face();
    let (w, h) = (16, 16);
    let mut pixels = buffer(w, h, Color::TRANSPARENT);
    let mut canvas = OverlayCanvas::from_slice(w, h, &mut pixels).with_font(Some(&face));
    canvas.draw_text("mWg", -12, -3, 2, Color::WHITE);
    canvas.draw_text("mWg", 4, 5, 3, Color::WHITE);
    canvas.draw_text("m", i32::MAX, i32::MAX, 1, Color::WHITE);
    canvas.draw_text("m", i32::MIN, i32::MIN, 1, Color::WHITE);
    canvas.draw_text("Zm", i32::MAX - 3, 0, 1, Color::WHITE);
}

const ICONS: [VectorIcon; 11] = [
    VectorIcon::Close,
    VectorIcon::Gear,
    VectorIcon::LauncherHome,
    VectorIcon::Reset,
    VectorIcon::ChevronLeft,
    VectorIcon::ChevronRight,
    VectorIcon::Volume,
    VectorIcon::Bookmark,
    VectorIcon::Messages,
    VectorIcon::FastForward,
    VectorIcon::Skip,
];

fn alpha_at(pixels: &[Color], width: u32, x: u32, y: u32) -> u8 {
    pixels[y as usize * width as usize + x as usize].a
}

fn opaque_pixels(pixels: &[Color]) -> usize {
    pixels.iter().filter(|pixel| pixel.a > 0).count()
}

#[test]
fn a_shadow_is_full_inside_fades_outward_and_stops_at_the_blur() {
    let (w, h) = (80, 80);
    let mut pixels = buffer(w, h, Color::TRANSPARENT);
    let mut canvas = OverlayCanvas::from_slice(w, h, &mut pixels);
    canvas.draw_shadow_rounded_rect(20, 20, 40, 30, 6, 4, 10, Color::rgba(0, 0, 0, 200));
    // The shape moved down by 4: its middle is at full strength.
    assert_eq!(alpha_at(&pixels, w, 40, 39), 200);
    // Below the shape the shadow fades with distance, and is gone at the blur radius.
    let below: Vec<u8> = (55..70).map(|y| alpha_at(&pixels, w, 40, y)).collect();
    assert!(below.windows(2).all(|pair| pair[0] >= pair[1]), "{below:?}");
    assert!(below[0] > 0 && below[0] < 200, "{below:?}");
    assert_eq!(alpha_at(&pixels, w, 40, 64), 0);
    assert_eq!(
        alpha_at(&pixels, w, 40, 54),
        200,
        "the shape's own edge row"
    );
    // The offset puts more shadow under the shape than above it.
    assert!(alpha_at(&pixels, w, 40, 52) > alpha_at(&pixels, w, 40, 18));
}

#[test]
fn a_shadow_follows_the_rounded_corner() {
    let (w, h) = (80, 80);
    let mut pixels = buffer(w, h, Color::TRANSPARENT);
    let mut canvas = OverlayCanvas::from_slice(w, h, &mut pixels);
    canvas.draw_shadow_rounded_rect(20, 20, 40, 40, 12, 0, 8, Color::rgba(0, 0, 0, 255));
    // The corner pixel of the square is outside the rounded shape; its edge midpoint is not.
    assert!(alpha_at(&pixels, w, 20, 20) < alpha_at(&pixels, w, 20, 40));
}

#[test]
fn a_shadow_with_nothing_to_draw_draws_nothing() {
    let (w, h) = (40, 40);
    let mut pixels = buffer(w, h, Color::TRANSPARENT);
    let mut canvas = OverlayCanvas::from_slice(w, h, &mut pixels);
    canvas.draw_shadow_rounded_rect(5, 5, 20, 20, 4, 2, 0, Color::rgba(0, 0, 0, 255));
    canvas.draw_shadow_rounded_rect(5, 5, 20, 20, 4, 2, 6, Color::rgba(0, 0, 0, 0));
    canvas.draw_shadow_rounded_rect(5, 5, 0, 20, 4, 2, 6, Color::rgba(0, 0, 0, 255));
    canvas.draw_shadow_rounded_rect(5, 5, 20, 0, 4, 2, 6, Color::rgba(0, 0, 0, 255));
    canvas.draw_shadow_rounded_rect(500, 500, 20, 20, 4, 2, 6, Color::rgba(0, 0, 0, 255));
    assert_eq!(opaque_pixels(&pixels), 0);
}

#[test]
fn a_shadow_clips_to_the_canvas_at_any_position() {
    let (w, h) = (30, 30);
    let mut pixels = buffer(w, h, Color::TRANSPARENT);
    let mut canvas = OverlayCanvas::from_slice(w, h, &mut pixels);
    let color = Color::rgba(0, 0, 0, 255);
    canvas.draw_shadow_rounded_rect(-50, -50, 70, 70, 100, 9, 12, color);
    canvas.draw_shadow_rounded_rect(
        i32::MAX - 5,
        i32::MIN + 5,
        u32::MAX,
        u32::MAX,
        3,
        i32::MAX,
        4,
        color,
    );
    canvas.draw_shadow_rounded_rect(i32::MIN, i32::MAX, 5, 5, 3, i32::MIN, u32::MAX, color);
    assert!(opaque_pixels(&pixels) > 0);
}

#[test]
fn a_gradient_runs_from_the_top_color_to_the_bottom_color() {
    let (w, h) = (20, 22);
    let mut pixels = buffer(w, h, Color::TRANSPARENT);
    let mut canvas = OverlayCanvas::from_slice(w, h, &mut pixels);
    let (top, bottom) = (Color::rgb(200, 100, 0), Color::rgb(0, 100, 200));
    canvas.fill_rounded_gradient_v(0, 0, w, h, 0, top, bottom);
    assert_eq!(pixels[10], top);
    assert_eq!(pixels[(h as usize - 1) * w as usize + 10], bottom);
    let middle = pixels[(h as usize / 2) * w as usize + 10];
    assert!((90..=110).contains(&middle.r) && (90..=110).contains(&middle.b));
    // Monotonic down a column.
    let reds: Vec<u8> = (0..h)
        .map(|y| pixels[y as usize * w as usize + 10].r)
        .collect();
    assert!(reds.windows(2).all(|pair| pair[0] >= pair[1]), "{reds:?}");
}

#[test]
fn a_gradient_interpolates_alpha_and_rounds_its_corners() {
    let (w, h) = (30, 30);
    let mut pixels = buffer(w, h, Color::TRANSPARENT);
    let mut canvas = OverlayCanvas::from_slice(w, h, &mut pixels);
    canvas.fill_rounded_gradient_v(
        0,
        0,
        w,
        h,
        10,
        Color::rgba(255, 255, 255, 40),
        Color::rgba(255, 255, 255, 200),
    );
    assert_eq!(alpha_at(&pixels, w, 15, 0), 40);
    assert_eq!(alpha_at(&pixels, w, 15, h - 1), 200);
    assert_eq!(alpha_at(&pixels, w, 0, 0), 0, "the corner is cut away");
    assert!(alpha_at(&pixels, w, 0, 15) > 0);
}

#[test]
fn a_gradient_with_a_single_row_or_nothing_to_fill_is_safe() {
    let (w, h) = (10, 10);
    let mut pixels = buffer(w, h, Color::TRANSPARENT);
    let (a, b) = (Color::rgb(255, 0, 0), Color::rgb(0, 0, 255));
    {
        let mut canvas = OverlayCanvas::from_slice(w, h, &mut pixels);
        canvas.fill_rounded_gradient_v(0, 0, 0, 5, 3, a, b);
        canvas.fill_rounded_gradient_v(0, 0, 5, 0, 3, a, b);
        canvas.fill_rounded_gradient_v(100, 100, 5, 5, 3, a, b);
    }
    assert_eq!(opaque_pixels(&pixels), 0);
    {
        let mut canvas = OverlayCanvas::from_slice(w, h, &mut pixels);
        canvas.fill_rounded_gradient_v(0, 0, 5, 1, 9, a, b);
    }
    assert_eq!(pixels[2], a);
    let mut canvas = OverlayCanvas::from_slice(w, h, &mut pixels);
    canvas.fill_rounded_gradient_v(-4, -4, 9, 9, 4, a, b);
    canvas.fill_rounded_gradient_v(i32::MAX, i32::MAX, u32::MAX, u32::MAX, 3, a, b);
    canvas.fill_rounded_gradient_v(i32::MIN, i32::MIN, 5, 5, 3, a, b);
}

#[test]
fn every_icon_draws_inside_its_square_and_is_anti_aliased() {
    let size = 24;
    let (w, h) = (60, 60);
    for icon in ICONS {
        let mut pixels = buffer(w, h, Color::TRANSPARENT);
        let mut canvas = OverlayCanvas::from_slice(w, h, &mut pixels);
        canvas.draw_vector_icon(icon, 30, 30, size, Color::WHITE);
        let mut partial = 0;
        for y in 0..h {
            for x in 0..w {
                let a = alpha_at(&pixels, w, x, y);
                if a == 0 {
                    continue;
                }
                let (dx, dy) = (x.abs_diff(30), y.abs_diff(30));
                assert!(
                    dx <= size / 2 + 1 && dy <= size / 2 + 1,
                    "{icon:?} at ({x}, {y})"
                );
                if a < 255 {
                    partial += 1;
                }
            }
        }
        assert!(opaque_pixels(&pixels) > 20, "{icon:?} drew almost nothing");
        assert!(partial > 4, "{icon:?} has hard edges");
    }
}

#[test]
fn the_icons_are_distinct_and_scale_with_their_size() {
    let (w, h) = (80, 80);
    let render = |icon: VectorIcon, size: u32| {
        let mut pixels = buffer(w, h, Color::TRANSPARENT);
        OverlayCanvas::from_slice(w, h, &mut pixels).draw_vector_icon(
            icon,
            40,
            40,
            size,
            Color::WHITE,
        );
        pixels
    };
    for (i, a) in ICONS.iter().enumerate() {
        for b in &ICONS[i + 1..] {
            assert_ne!(render(*a, 32), render(*b, 32), "{a:?} == {b:?}");
        }
        assert!(
            opaque_pixels(&render(*a, 48)) > opaque_pixels(&render(*a, 16)),
            "{a:?}"
        );
    }
}

#[test]
fn the_chevrons_mirror_each_other_and_the_gear_has_a_hole() {
    let (w, h) = (40, 40);
    let render = |icon: VectorIcon| {
        let mut pixels = buffer(w, h, Color::TRANSPARENT);
        OverlayCanvas::from_slice(w, h, &mut pixels).draw_vector_icon(
            icon,
            20,
            20,
            24,
            Color::WHITE,
        );
        pixels
    };
    let (left, right) = (
        render(VectorIcon::ChevronLeft),
        render(VectorIcon::ChevronRight),
    );
    for y in 0..h {
        for x in 0..w {
            let mirror = |px: u32| 39 - px;
            assert_eq!(alpha_at(&left, w, x, y), alpha_at(&right, w, mirror(x), y));
        }
    }
    let gear = render(VectorIcon::Gear);
    assert_eq!(alpha_at(&gear, w, 20, 20), 0, "the center is cut out");
    assert_eq!(alpha_at(&gear, w, 20, 14), 255, "the body is solid");
    let close = render(VectorIcon::Close);
    assert!(alpha_at(&close, w, 20, 20) > 0);
    assert_eq!(
        alpha_at(&close, w, 20, 11),
        0,
        "a cross has no vertical arm"
    );
}

#[test]
fn an_icon_takes_the_color_and_scales_its_alpha() {
    let (w, h) = (30, 30);
    let mut pixels = buffer(w, h, Color::TRANSPARENT);
    let mut canvas = OverlayCanvas::from_slice(w, h, &mut pixels);
    canvas.draw_vector_icon(VectorIcon::Close, 15, 15, 20, Color::rgba(10, 200, 30, 100));
    let drawn: Vec<&Color> = pixels.iter().filter(|pixel| pixel.a > 0).collect();
    assert!(!drawn.is_empty());
    assert!(drawn.iter().all(|pixel| pixel.a <= 100));
    assert!(
        drawn
            .iter()
            .all(|pixel| (pixel.r, pixel.g, pixel.b) == (10, 200, 30))
    );
}

#[test]
fn icons_clip_at_every_edge_and_tolerate_degenerate_input() {
    let (w, h) = (24, 24);
    for icon in ICONS {
        let mut pixels = buffer(w, h, Color::TRANSPARENT);
        let mut canvas = OverlayCanvas::from_slice(w, h, &mut pixels);
        for (cx, cy) in [(0, 0), (23, 23), (-8, 12), (12, -8), (40, 40)] {
            canvas.draw_vector_icon(icon, cx, cy, 20, Color::WHITE);
        }
        canvas.draw_vector_icon(icon, 12, 12, 0, Color::WHITE);
        canvas.draw_vector_icon(icon, 12, 12, 1, Color::WHITE);
        canvas.draw_vector_icon(icon, 12, 12, 20, Color::TRANSPARENT);
        canvas.draw_vector_icon(icon, i32::MAX, i32::MIN, 10, Color::WHITE);
        canvas.draw_vector_icon(icon, i32::MIN, i32::MAX, 10, Color::WHITE);
    }
}

#[test]
fn the_detailed_hud_reports_ram() {
    let lines = hud_lines(HudMode::Detailed, &stats());
    assert_eq!(lines.last().map(String::as_str), Some("RAM: 48.2 MiB"));
}

#[test]
fn a_face_glyph_is_drawn_at_any_pixel_size_on_its_baseline() {
    let face = test_face();
    let (w, h) = (40u32, 40u32);
    let mut pixels = vec![Color::TRANSPARENT; (w * h) as usize];
    let mut canvas = OverlayCanvas::from_slice(w, h, &mut pixels);
    // `W` is a box from 100 units in to 100 short of its 900 advance, 0 to 700 above the baseline.
    let advance = canvas.draw_face_glyph(&face, 'W', (2.0, 30.0), 20.0, Color::WHITE);
    assert!((advance - 18.0).abs() < 1e-4, "{advance}");
    let ink = painted(&pixels, w);
    let (left, right) = (
        ink.iter().map(|p| p.0).min().unwrap(),
        ink.iter().map(|p| p.0).max().unwrap(),
    );
    let (top, bottom) = (
        ink.iter().map(|p| p.1).min().unwrap(),
        ink.iter().map(|p| p.1).max().unwrap(),
    );
    assert_eq!((left, right), (4, 17), "2 + 2 to 2 + 16");
    assert_eq!((top, bottom), (16, 29), "14 pixels up from the baseline");
}
