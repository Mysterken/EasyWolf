use super::blit::pattern_cell;
use super::paint::{blend_non_normal, div_255};
use super::*;
use crate::test_support::bitmap_fonts as bitmap;
use pretty_assertions::assert_eq;
use wolf_core::compat::CompatProfile;
use wolf_core::compat::PictureBox;
use wolf_core::picture::{Anchor, PictureAction, PictureChange, PictureCommand, PictureSource};
use wolf_core::picture_effect::PictureEffect;
use wolf_core::text_codes::expand;

#[test]
fn id_ranges_are_the_slots_of_their_ids() {
    let boundaries = [
        i32::MIN,
        -400_001,
        -400_000,
        -399_999,
        -300_000,
        -299_999,
        -200_000,
        -199_999,
        -100_001,
        -100_000,
        -99_999,
        -1,
        0,
        99_999,
        100_000,
        i32::MAX,
    ];
    let slots = [
        PictureSlot::UnderneathAll,
        PictureSlot::AbovePanorama,
        PictureSlot::AboveBaseTiles,
        PictureSlot::AboveCharacters,
        PictureSlot::AboveStars,
        PictureSlot::AfterScene,
        PictureSlot::AfterWindows,
        PictureSlot::BehindGround,
        PictureSlot::OverGround,
    ];
    for order in [PictureOrder::AfterScene, PictureOrder::Legacy] {
        for id in boundaries {
            let slot = order.slot_of(id);
            assert!(
                order
                    .id_range(slot)
                    .is_some_and(|range| range.contains(&id)),
                "{id} in {order:?}"
            );
            // And in no other slot of the order.
            for other in slots.into_iter().filter(|&other| other != slot) {
                assert!(
                    !order
                        .id_range(other)
                        .is_some_and(|range| range.contains(&id)),
                    "{id} is not in {other:?} of {order:?}"
                );
            }
        }
    }
    assert_eq!(PictureOrder::Legacy.id_range(PictureSlot::AboveStars), None);
    assert_eq!(
        PictureOrder::AfterScene.id_range(PictureSlot::OverGround),
        None
    );
}

/// `draw_scaled` as it was before the scanline path: every pixel through
/// [`Paint::put`].
fn draw_scaled_per_pixel(
    dest: &mut FrameBuffer,
    texture: &Texture,
    src: Rect,
    (x, y): (i32, i32),
    (w, h): (u32, u32),
    paint: Paint,
) {
    for row in 0..h {
        let dy = y + i32::try_from(row).unwrap();
        let sy = src.y
            + u32::try_from(blit::centre_index(row.into(), src.height, h, paint.centre)).unwrap();
        for col in 0..w {
            let sx = src.x
                + u32::try_from(blit::centre_index(col.into(), src.width, w, paint.centre))
                    .unwrap();
            paint.put(
                dest,
                x + i32::try_from(col).unwrap(),
                dy,
                texture.get_pixel(sx, sy),
            );
        }
    }
}

#[test]
fn scaled_pictures_match_the_per_pixel_reference() {
    let pixels = (0..7 * 5)
        .map(|i: u8| Color {
            r: i.wrapping_mul(37),
            g: i.wrapping_mul(91),
            b: i.wrapping_mul(13),
            a: [255, 255, 128, 0, 200][usize::from(i) % 5],
        })
        .collect();
    let texture = Texture::from_rgba(7, 5, pixels).unwrap();
    let backdrop = (0..24 * 20)
        .map(|i: u32| Color::rgba((i * 7).to_le_bytes()[0], (i * 3).to_le_bytes()[0], 90, 255))
        .collect();
    let backdrop = FrameBuffer {
        width: 24,
        height: 20,
        pixels: backdrop,
    };
    let plain = Paint {
        opacity: 255,
        color: [FULL_PERCENT; 3],
        tint: [0; 3],
        blend: BlendMode::Normal,
        pma: Pma::Off,
        centre: false,
    };
    let paints = [
        plain,
        Paint {
            opacity: 0,
            ..plain
        },
        Paint {
            opacity: 130,
            ..plain
        },
        Paint {
            blend: BlendMode::Add,
            ..plain
        },
        Paint {
            blend: BlendMode::Add,
            opacity: 130,
            ..plain
        },
        Paint {
            blend: BlendMode::Subtract,
            ..plain
        },
        Paint {
            blend: BlendMode::Subtract,
            opacity: 130,
            ..plain
        },
        Paint {
            blend: BlendMode::Multiply,
            opacity: 200,
            ..plain
        },
        Paint {
            color: [50, 100, 150],
            tint: [10, 0, 30],
            ..plain
        },
        Paint {
            color: [50, 100, 150],
            tint: [10, 0, 30],
            blend: BlendMode::Add,
            ..plain
        },
    ];
    let sources = [
        Rect::new(0, 0, 7, 5),
        Rect::new(1, 1, 4, 3),
        Rect::new(3, 2, 9, 9),
    ];
    // 1:1, 2x, 3x, a non-integer scale and a shrink; placed inside, clipped on
    // every side and off the frame.
    let sizes = [(7, 5), (4, 3), (14, 10), (21, 15), (11, 8), (3, 2)];
    let places = [
        (0, 0),
        (5, 4),
        (-6, -3),
        (15, 12),
        (-40, 0),
        (30, 25),
        (-3, 14),
    ];
    for paint in paints {
        for src in sources {
            for size in sizes {
                for at in places {
                    let (w, h) = size;
                    let mut expected = backdrop.clone();
                    draw_scaled_per_pixel(&mut expected, &texture, src, at, size, paint);
                    let mut actual = backdrop.clone();
                    draw_scaled(&mut actual, &texture, src, at.0, at.1, size, paint);
                    assert!(expected == actual, "{paint:?} {src:?} {w}x{h} at {at:?}");
                }
            }
        }
    }
}

#[test]
fn opaque_chunked_add_and_subtract_match_per_pixel_reference() {
    // Width 11 covers two 4-pixel chunks plus 3 remainder pixels across clear, opaque, and mixed runs.
    let width = 11u32;
    let height = 3u32;
    let mut pixels = Vec::with_capacity((width * height) as usize);
    for y in 0..height {
        for x in 0..width {
            let a = match (y, x / 4) {
                (0, 0) => 0,
                (0, 1) => 255,
                (1, _) => 255,
                _ => [0, 255, 128, 255][usize::try_from(x % 4).unwrap()],
            };
            pixels.push(Color::rgba(
                u8::try_from(x * 23).unwrap(),
                u8::try_from(y * 71 + x * 9).unwrap(),
                200u8.saturating_sub(u8::try_from(x * 17).unwrap()),
                a,
            ));
        }
    }
    let texture = Texture::from_rgba(width, height, pixels).unwrap();
    let backdrop = FrameBuffer {
        width: 15,
        height: 5,
        pixels: (0..15 * 5)
            .map(|i: u32| {
                Color::rgba(
                    u8::try_from((i * 19) % 256).unwrap(),
                    u8::try_from((i * 43) % 256).unwrap(),
                    u8::try_from((i * 89) % 256).unwrap(),
                    200,
                )
            })
            .collect(),
    };
    for blend in [BlendMode::Add, BlendMode::Subtract, BlendMode::Multiply] {
        for opacity in [255, 140] {
            let paint = Paint {
                opacity,
                color: [FULL_PERCENT; 3],
                tint: [0; 3],
                blend,
                pma: Pma::Off,
                centre: false,
            };
            for at in [(2, 1), (-3, 0), (8, 2)] {
                let src = Rect::new(0, 0, width, height);
                let mut expected = backdrop.clone();
                draw_scaled_per_pixel(&mut expected, &texture, src, at, (width, height), paint);
                let mut actual = backdrop.clone();
                draw_scaled(
                    &mut actual,
                    &texture,
                    src,
                    at.0,
                    at.1,
                    (width, height),
                    paint,
                );
                assert_eq!(expected, actual, "{blend:?} op={opacity} at={at:?}");
            }
        }
    }
}

fn show(pictures: &mut Pictures, id: i32, source: PictureSource, change: PictureChange) {
    pictures.apply(PictureCommand {
        ids: (id, id),
        delay: 0,
        action: PictureAction::Show { source, change },
    });
}

fn at(x: i32, y: i32) -> PictureChange {
    PictureChange {
        x: Some(x),
        y: Some(y),
        ..PictureChange::default()
    }
}

fn solid(width: u32, height: u32, color: Color) -> Texture {
    let pixels = vec![color; (width * height) as usize];
    Texture::from_rgba(width, height, pixels).unwrap()
}

fn textures(entries: &[(&str, Texture)]) -> HashMap<String, Texture> {
    entries
        .iter()
        .map(|(name, texture)| ((*name).to_owned(), texture.clone()))
        .collect()
}

fn file(name: &str) -> PictureSource {
    PictureSource::File(name.to_owned())
}

fn effect(pictures: &mut Pictures, id: i32, effect: PictureEffect) {
    pictures.apply(PictureCommand {
        ids: (id, id),
        delay: 0,
        action: PictureAction::Effect(effect),
    });
}

fn channels(r: i32, g: i32, b: i32) -> [i32; 3] {
    [r, g, b].map(PictureEffect::channel)
}

#[test]
fn the_legacy_order_puts_pictures_in_four_slots_by_id() {
    use PictureSlot::{AfterScene, AfterWindows, BehindGround, OverGround};
    let legacy = PictureOrder::Legacy;
    for (id, slot) in [
        (i32::MIN, BehindGround),
        (-100_000, BehindGround),
        (-99_999, OverGround),
        (-1_825, OverGround),
        (-1, OverGround),
        (0, AfterScene),
        (99_999, AfterScene),
        (100_000, AfterWindows),
        (i32::MAX, AfterWindows),
    ] {
        assert_eq!(legacy.slot_of(id), slot, "picture {id}");
    }
}

#[test]
fn the_default_order_has_seven_layers_by_hundred_thousands() {
    use PictureSlot::{
        AboveBaseTiles, AboveCharacters, AbovePanorama, AboveStars, AfterScene, AfterWindows,
        UnderneathAll,
    };
    for (id, slot) in [
        (i32::MIN, UnderneathAll),
        (-400_000, UnderneathAll),
        (-399_999, AbovePanorama),
        (-300_000, AbovePanorama),
        (-299_999, AboveBaseTiles),
        (-200_000, AboveBaseTiles),
        (-199_999, AboveCharacters),
        (-100_000, AboveCharacters),
        (-99_999, AboveStars),
        (-1, AboveStars),
        (0, AfterScene),
        (99_999, AfterScene),
        (100_000, AfterWindows),
        (i32::MAX, AfterWindows),
    ] {
        assert_eq!(PictureOrder::default().slot_of(id), slot, "picture {id}");
    }
    // The stack lists the slots bottom to top, one per layer.
    let ids = [
        -500_000, -350_000, -250_000, -150_000, -50_000, 50_000, 150_000,
    ];
    assert_eq!(
        PictureSlot::VER2_STACK,
        ids.map(|id| PictureOrder::default().slot_of(id))
    );
}

#[test]
fn the_screen_tone_tints_negative_pictures_and_spares_positive_ones() {
    let images = textures(&[("gray.png", solid(2, 2, Color::rgb(100, 100, 100)))]);
    let mut pictures = Pictures::new();
    show(&mut pictures, -1, file("gray.png"), at(0, 0));
    show(&mut pictures, -250_000, file("gray.png"), at(2, 2));
    show(&mut pictures, 1, file("gray.png"), at(4, 0));
    let layer = PictureLayer {
        fonts: &bitmap(),
        pictures: &pictures,
        textures: &images,
        images: &HashMap::new(),
        scroll: (0, 0),
        origin: (0, 0),
        scale: 1,
        order: PictureOrder::default(),
        bilinear: false,
        bilinear_cache: None,
        filtered: None,
        text_cache: None,
        mask: None,
        attached: None,
        pattern_last_cell: true,
        picture_box: PictureBox::default(),
        pma_textures: false,
        centre_sampling: false,
    };
    let mut fb = FrameBuffer::new(8, 4);
    // The host's frame: the scene with the map-object pictures in it,
    // the tone, then the screen-space pictures.
    for slot in [
        PictureSlot::UnderneathAll,
        PictureSlot::AbovePanorama,
        PictureSlot::AboveBaseTiles,
        PictureSlot::AboveCharacters,
        PictureSlot::AboveStars,
    ] {
        layer.draw(&mut fb, slot);
    }
    crate::apply_screen_tone(&mut fb, [-100, -100, -100]);
    layer.draw(&mut fb, PictureSlot::AfterScene);
    layer.draw(&mut fb, PictureSlot::AfterWindows);
    assert_eq!(fb.get_pixel(0, 0), Some(Color::rgb(60, 60, 60)), "tinted");
    assert_eq!(fb.get_pixel(2, 2), Some(Color::rgb(60, 60, 60)), "tinted");
    assert_eq!(
        fb.get_pixel(4, 0),
        Some(Color::rgb(100, 100, 100)),
        "untouched"
    );
}

#[test]
fn effects_shift_and_tint_pictures() {
    let images = textures(&[("gray.png", solid(2, 2, Color::rgb(100, 100, 100)))]);
    let mut pictures = Pictures::new();
    show(&mut pictures, 1, file("gray.png"), at(0, 0));
    effect(
        &mut pictures,
        1,
        PictureEffect::Shift {
            x: 4,
            y: 3,
            duration: 0,
        },
    );
    effect(
        &mut pictures,
        1,
        PictureEffect::AdjustColor {
            color: channels(100, 0, -100),
            duration: 0,
        },
    );
    let mut fb = FrameBuffer::new(8, 8);
    render_pictures(
        &mut fb,
        &bitmap(),
        &pictures,
        &images,
        &HashMap::new(),
        (0, 0),
    );
    assert_eq!(fb.get_pixel(0, 0), Some(Color::BLACK), "moved away");
    // The tint scales the brightness (draw brightness): +254 red
    // is 509/255 of the texture's 100 (the part above 255 is the second
    // additive pass), -254 blue is 1/255 of it.
    assert_eq!(fb.get_pixel(4, 3), Some(Color::rgb(199, 100, 0)));
    assert_eq!(fb.get_pixel(5, 4), Some(Color::rgb(199, 100, 0)));
}

/// A 100 x 50 white picture at the origin of a black 300 x 200 frame,
/// pulsing by `(x, y)` percent points, drawn after `ticks` frames, with the
/// extent of the white part.
fn pulsed_extent(zoom: i32, (x, y): (i32, i32), ticks: usize) -> (u32, u32) {
    let images = textures(&[("box.png", solid(100, 50, Color::WHITE))]);
    let mut pictures = Pictures::new();
    let change = PictureChange {
        zoom_width: Some(zoom),
        zoom_height: Some(zoom),
        ..at(0, 0)
    };
    show(&mut pictures, 1, file("box.png"), change);
    effect(
        &mut pictures,
        1,
        PictureEffect::AutoScale {
            x,
            y,
            half_period: 10,
            rest: 2,
        },
    );
    for _ in 0..ticks {
        pictures.tick();
    }
    let mut fb = FrameBuffer::new(300, 200);
    render_pictures(
        &mut fb,
        &bitmap(),
        &pictures,
        &images,
        &HashMap::new(),
        (0, 0),
    );
    let white = |x, y| fb.get_pixel(x, y) == Some(Color::WHITE);
    let width = (0..300).take_while(|&x| white(x, 0)).count();
    let height = (0..200).take_while(|&y| white(0, y)).count();
    (
        u32::try_from(width).unwrap(),
        u32::try_from(height).unwrap(),
    )
}

#[test]
fn auto_scale_draws_a_picture_larger_at_the_peak_of_its_pulse() {
    assert_eq!(pulsed_extent(100, (12, 12), 0), (100, 50), "at rest");
    // 112 % of 100 x 50.
    assert_eq!(pulsed_extent(100, (12, 12), 10), (112, 56));
    assert_eq!(pulsed_extent(100, (12, 12), 20), (100, 50), "and back");
}

#[test]
fn auto_scale_adds_to_the_zoom_and_scales_each_axis_alone() {
    assert_eq!(pulsed_extent(200, (12, 40), 10), (212, 120));
    // A halfway frame lands on a whole percent point: 106 %.
    assert_eq!(pulsed_extent(100, (12, 12), 5), (106, 53));
}

#[test]
fn auto_scale_keeps_the_fraction_of_a_percent_until_the_edges_are_cut() {
    // Frame 1: 101.2 %, so 101.2 px wide; frame 3: 103.6 %, so 103.6 px.
    assert_eq!(pulsed_extent(100, (12, 12), 21 + 2).0, 101);
    assert_eq!(pulsed_extent(100, (12, 12), 3).0, 103);
}

/// A 100 x 50 white picture at the origin of a black 300 x 200 frame, after
/// `effects` and `ticks` frames: the extent of its white part.
fn relative_extent(effects: &[PictureEffect], ticks: usize) -> (u32, u32) {
    let images = textures(&[("box.png", solid(100, 50, Color::WHITE))]);
    let mut pictures = Pictures::new();
    show(&mut pictures, 1, file("box.png"), at(0, 0));
    for &applied in effects {
        effect(&mut pictures, 1, applied);
    }
    for _ in 0..ticks {
        pictures.tick();
    }
    let mut fb = FrameBuffer::new(300, 200);
    render_pictures(
        &mut fb,
        &bitmap(),
        &pictures,
        &images,
        &HashMap::new(),
        (0, 0),
    );
    let white = |x, y| fb.get_pixel(x, y) == Some(Color::WHITE);
    let width = (0..300).take_while(|&x| white(x, 0)).count();
    let height = (0..200).take_while(|&y| white(0, y)).count();
    (
        u32::try_from(width).unwrap(),
        u32::try_from(height).unwrap(),
    )
}

#[test]
fn a_relative_opacity_of_minus_255_hides_the_picture_at_once() {
    let hide = PictureEffect::RelOpacity {
        opacity: -255,
        duration: 0,
    };
    assert_eq!(relative_extent(&[], 0), (100, 50));
    assert_eq!(relative_extent(&[hide], 0), (0, 0));
    // Reset Effects shows it again (Fukutsu's overlays).
    assert_eq!(
        relative_extent(&[hide, PictureEffect::ResetEffects], 0),
        (100, 50)
    );
}

#[test]
fn a_relative_opacity_fades_the_picture_over_its_duration() {
    let images = textures(&[("box.png", solid(1, 1, Color::WHITE))]);
    let mut pictures = Pictures::new();
    show(&mut pictures, 1, file("box.png"), at(0, 0));
    let fade = PictureEffect::RelOpacity {
        opacity: -255,
        duration: 2,
    };
    effect(&mut pictures, 1, fade);
    let mut seen = Vec::new();
    for _ in 0..3 {
        let mut fb = FrameBuffer::new(2, 2);
        render_pictures(
            &mut fb,
            &bitmap(),
            &pictures,
            &images,
            &HashMap::new(),
            (0, 0),
        );
        seen.push(fb.get_pixel(0, 0).unwrap().r);
        pictures.tick();
    }
    // Opaque, about half, gone.
    assert_eq!(seen[0], 255);
    assert!((120..=135).contains(&seen[1]), "{seen:?}");
    assert_eq!(seen[2], 0);
}

#[test]
fn a_relative_zoom_scales_each_axis_without_moving_the_picture() {
    let zoom = |x, y, duration| PictureEffect::RelZoom { x, y, duration };
    assert_eq!(relative_extent(&[zoom(200, 100, 0)], 0), (200, 50));
    assert_eq!(relative_extent(&[zoom(100, 300, 0)], 0), (100, 150));
    assert_eq!(relative_extent(&[zoom(50, 50, 0)], 0), (50, 25));
    // Eased: half way at 150 %.
    assert_eq!(relative_extent(&[zoom(200, 200, 4)], 2), (150, 75));
}

#[test]
fn a_relative_zoom_multiplies_the_zoom_of_a_zoom_effect() {
    let both = [
        PictureEffect::Zoom {
            x: 0,
            y: 0,
            percent: 200,
            duration: 0,
        },
        PictureEffect::RelZoom {
            x: 150,
            y: 100,
            duration: 0,
        },
    ];
    assert_eq!(relative_extent(&both, 0), (300, 100));
}

#[test]
fn a_relative_position_moves_the_picture() {
    let images = textures(&[("dot.png", solid(1, 1, Color::WHITE))]);
    let mut pictures = Pictures::new();
    show(&mut pictures, 1, file("dot.png"), at(0, 0));
    effect(
        &mut pictures,
        1,
        PictureEffect::RelPos {
            x: 3,
            y: 2,
            duration: 0,
        },
    );
    let mut fb = FrameBuffer::new(6, 6);
    render_pictures(
        &mut fb,
        &bitmap(),
        &pictures,
        &images,
        &HashMap::new(),
        (0, 0),
    );
    assert_eq!(fb.get_pixel(0, 0), Some(Color::BLACK));
    assert_eq!(fb.get_pixel(3, 2), Some(Color::WHITE));
}

#[test]
fn a_relative_angle_turns_the_picture() {
    let mut pictures = Pictures::new();
    let images = textures(&[("n.png", numbered())]);
    let change = PictureChange {
        anchor: Some(Anchor::TopLeft),
        ..at(10, 10)
    };
    show(&mut pictures, 1, file("n.png"), change);
    effect(
        &mut pictures,
        1,
        PictureEffect::RelAngle {
            angle: 900,
            duration: 0,
        },
    );
    let mut fb = FrameBuffer::new(24, 24);
    render_pictures(
        &mut fb,
        &bitmap(),
        &pictures,
        &images,
        &HashMap::new(),
        (0, 0),
    );
    // The same quarter turn as an own angle of 900.
    assert_eq!(drawn_box(&fb), (11, 9, 13, 13));
    assert_eq!(fb.get_pixel(12, 9), Some(texel(0, 0)));
}

#[test]
fn reset_effects_keeps_the_look_and_the_z_order() {
    let mut pictures = Pictures::new();
    let change = PictureChange {
        zoom_width: Some(150),
        opacity: Some(200),
        ..at(7, 9)
    };
    show(&mut pictures, 1, file("box.png"), change);
    effect(&mut pictures, 1, PictureEffect::ZOrder(42));
    effect(
        &mut pictures,
        1,
        PictureEffect::RelOpacity {
            opacity: -255,
            duration: 0,
        },
    );
    effect(
        &mut pictures,
        1,
        PictureEffect::Shift {
            x: 4,
            y: 4,
            duration: 0,
        },
    );
    effect(&mut pictures, 1, PictureEffect::ResetEffects);
    let picture = pictures.get(1).unwrap();
    assert!(picture.effects.is_idle());
    assert_eq!(picture.z_order, 42);
    assert_eq!(
        (picture.look.x, picture.look.y, picture.look.zoom_width),
        (7, 9, 150)
    );
    assert_eq!(picture.look.opacity, 200);
}

/// A 100 x 50 white picture at `(100, 80)` of a black 600 x 400 frame
/// (surface `scale` times larger), its own zoom `own` percent, zoomed at
/// once by `percent` about `centre`: the box the white part fills as
/// `(left, top, width, height)`.
fn zoomed_box(own: i32, centre: (i32, i32), percent: i32, scale: u32) -> (u32, u32, u32, u32) {
    let images = textures(&[("box.png", solid(100, 50, Color::WHITE))]);
    let mut pictures = Pictures::new();
    let change = PictureChange {
        zoom_width: Some(own),
        zoom_height: Some(own),
        ..at(100, 80)
    };
    show(&mut pictures, 1, file("box.png"), change);
    effect(
        &mut pictures,
        1,
        PictureEffect::Zoom {
            x: centre.0,
            y: centre.1,
            percent,
            duration: 0,
        },
    );
    let mut fb = FrameBuffer::new(600 * scale, 400 * scale);
    render_pictures_scaled(
        &mut fb,
        &bitmap(),
        &pictures,
        &images,
        &HashMap::new(),
        (0, 0),
        scale,
    );
    let white: Vec<(u32, u32)> = (0..fb.height)
        .flat_map(|y| (0..fb.width).map(move |x| (x, y)))
        .filter(|&(x, y)| fb.get_pixel(x, y) == Some(Color::WHITE))
        .collect();
    let left = white.iter().map(|p| p.0).min().unwrap();
    let top = white.iter().map(|p| p.1).min().unwrap();
    let right = white.iter().map(|p| p.0).max().unwrap();
    let bottom = white.iter().map(|p| p.1).max().unwrap();
    (left, top, right - left + 1, bottom - top + 1)
}

#[test]
fn a_zoom_about_the_pictures_own_corner_only_grows_it() {
    assert_eq!(zoomed_box(100, (100, 80), 100, 1), (100, 80, 100, 50));
    assert_eq!(zoomed_box(100, (100, 80), 200, 1), (100, 80, 200, 100));
}

#[test]
fn a_zoom_about_another_point_moves_the_picture_away_from_it() {
    // (P - centre) * (percent - 100) / 100 is added to the position:
    // (100, 80) -> (200, 160) about the origin at 200 %.
    assert_eq!(zoomed_box(100, (0, 0), 200, 1), (200, 160, 200, 100));
    // About (150, 120), halfway across the box, at 300 %: the corner
    // goes from -50 / -40 to -100 / -80 around that point.
    assert_eq!(zoomed_box(100, (150, 120), 300, 1), (0, 0, 300, 150));
}

#[test]
fn a_zoom_below_natural_size_pulls_the_picture_toward_the_point() {
    assert_eq!(zoomed_box(100, (0, 0), 50, 1), (50, 40, 50, 25));
}

#[test]
fn a_zoom_multiplies_the_pictures_own_zoom() {
    // 200 % of its own, then 150 % about its corner: 300 %.
    assert_eq!(zoomed_box(200, (100, 80), 150, 1), (100, 80, 300, 150));
}

#[test]
fn a_zoom_centre_is_in_game_pixels_before_the_surface_scale() {
    assert_eq!(zoomed_box(100, (0, 0), 200, 2), (400, 320, 400, 200));
}

/// A 3 x 2 picture of six distinct reds (`10 * (1 + index)`, row by row) with the zoom
/// `(width, height)` percent and `anchor`, drawn at `position` on a `size` frame, as its red
/// channel rows.
fn anchored_reds(
    anchor: Anchor,
    zoom: (i32, i32),
    position: (i32, i32),
    size: (u32, u32),
) -> Vec<Vec<u8>> {
    let pixels = (0..6u8).map(|i| Color::rgb(10 * (1 + i), 0, 0)).collect();
    let images = textures(&[("reds.png", Texture::from_rgba(3, 2, pixels).unwrap())]);
    let mut pictures = Pictures::new();
    let change = PictureChange {
        zoom_width: Some(zoom.0),
        zoom_height: Some(zoom.1),
        anchor: Some(anchor),
        ..at(position.0, position.1)
    };
    show(&mut pictures, 1, file("reds.png"), change);
    let mut fb = FrameBuffer::new(size.0, size.1);
    render_pictures(
        &mut fb,
        &bitmap(),
        &pictures,
        &images,
        &HashMap::new(),
        (0, 0),
    );
    (0..size.1)
        .map(|y| (0..size.0).map(|x| fb.get_pixel(x, y).unwrap().r).collect())
        .collect()
}

/// [`anchored_reds`] with the top-left anchor, placed so a mirrored box (which then stands
/// left of / above its position) lands on the frame's origin.
fn zoomed_reds(zoom: (i32, i32), size: (u32, u32)) -> Vec<Vec<u8>> {
    let position = (
        if zoom.0 < 0 { to_i32(size.0) } else { 0 },
        if zoom.1 < 0 { to_i32(size.1) } else { 0 },
    );
    anchored_reds(Anchor::TopLeft, zoom, position, size)
}

#[test]
fn test_picture_scaled_horizontal_flip() {
    assert_eq!(
        zoomed_reds((100, 100), (3, 2)),
        [[10, 20, 30], [40, 50, 60]]
    );
    // -100 %: the same box, its columns back to front.
    assert_eq!(
        zoomed_reds((-100, 100), (3, 2)),
        [[30, 20, 10], [60, 50, 40]]
    );
    // A magnitude other than 100 sizes the box and mirrors it the same way.
    assert_eq!(
        zoomed_reds((-200, 100), (6, 2)),
        [[30, 30, 20, 20, 10, 10], [60, 60, 50, 50, 40, 40]]
    );
}

#[test]
fn test_picture_scaled_vertical_flip() {
    assert_eq!(
        zoomed_reds((100, -100), (3, 2)),
        [[40, 50, 60], [10, 20, 30]]
    );
    assert_eq!(
        zoomed_reds((100, -200), (3, 4)),
        [[40, 50, 60], [40, 50, 60], [10, 20, 30], [10, 20, 30]]
    );
    // Both at once: a half turn of the picture.
    assert_eq!(
        zoomed_reds((-100, -100), (3, 2)),
        [[60, 50, 40], [30, 20, 10]]
    );
}

#[test]
fn a_mirrored_picture_stands_on_the_other_side_of_its_anchor() {
    let upright = [[10, 20, 30], [40, 50, 60]];
    let back_to_front = [[30, 20, 10], [60, 50, 40]];
    // Anchored by its bottom-right corner at (3, 2) it fills the box ending there; mirrored
    // about that point it fills the box that starts there.
    assert_eq!(
        anchored_reds(Anchor::BottomRight, (100, 100), (3, 2), (3, 2)),
        upright
    );
    assert_eq!(
        anchored_reds(Anchor::BottomRight, (-100, 100), (0, 2), (3, 2)),
        back_to_front
    );
    // ...and nothing is left on the side it came from.
    assert_eq!(
        anchored_reds(Anchor::BottomRight, (-100, 100), (3, 2), (6, 2))[0][..3],
        [0, 0, 0]
    );
    // The same on every anchor: the unmirrored box is `x - share * w`, the mirrored one
    // `x + share * w` reflected, so +100 is untouched and -100 reflects about the point.
    for (anchor, share) in [
        (Anchor::TopLeft, 0),
        (Anchor::BottomLeft, 0),
        (Anchor::TopRight, 3),
        (Anchor::BottomRight, 3),
    ] {
        let x = 6;
        let plain = anchored_reds(anchor, (100, 100), (x, 4), (12, 8));
        let mirrored = anchored_reds(anchor, (-100, 100), (x, 4), (12, 8));
        let columns = |rows: &[Vec<u8>]| {
            (0..12)
                .filter(|&c| rows.iter().any(|row| row[c] != 0))
                .collect::<Vec<_>>()
        };
        let left = usize::try_from(x - share).unwrap();
        assert_eq!(columns(&plain), (left..left + 3).collect::<Vec<_>>());
        let reflected = usize::try_from(x - 3 + share).unwrap();
        assert_eq!(
            columns(&mirrored),
            (reflected..reflected + 3).collect::<Vec<_>>()
        );
    }
}

#[test]
fn a_centred_mirrored_picture_stays_where_it_was() {
    // A box of even width is symmetric about its centre.
    let pixels = (0..8u8).map(|i| Color::rgb(10 * (1 + i), 0, 0)).collect();
    let images = textures(&[("reds.png", Texture::from_rgba(4, 2, pixels).unwrap())]);
    let drawn = |zoom: i32| {
        let mut pictures = Pictures::new();
        let change = PictureChange {
            zoom_width: Some(zoom),
            anchor: Some(Anchor::Center),
            ..at(4, 1)
        };
        show(&mut pictures, 1, file("reds.png"), change);
        let mut fb = FrameBuffer::new(8, 2);
        render_pictures(
            &mut fb,
            &bitmap(),
            &pictures,
            &images,
            &HashMap::new(),
            (0, 0),
        );
        fb.pixels.iter().map(|c| c.r).collect::<Vec<_>>()
    };
    let upright = drawn(100);
    let mirrored = drawn(-100);
    assert_eq!(upright[2..6], [10, 20, 30, 40]);
    assert_eq!(mirrored[2..6], [40, 30, 20, 10]);
}

#[test]
fn a_picture_smaller_than_a_pixel_draws_nothing() {
    for zoom in [0, 10, -10] {
        assert_eq!(
            anchored_reds(Anchor::TopLeft, (zoom, 100), (3, 0), (6, 2)),
            [[0; 6]; 2],
            "{zoom}"
        );
    }
}

#[test]
fn a_mirrored_picture_matches_the_per_pixel_path() {
    // The scanline path and the general one (a tinted paint) mirror alike.
    let pixels = (0..6u8).map(|i| Color::rgb(10 * (1 + i), 0, 0)).collect();
    let texture = Texture::from_rgba(3, 2, pixels).unwrap();
    let src = Rect::new(0, 0, 3, 2);
    let plain = Paint {
        opacity: 255,
        color: [FULL_PERCENT; 3],
        tint: [0; 3],
        blend: BlendMode::Normal,
        pma: Pma::Off,
        centre: false,
    };
    let tinted = Paint {
        tint: [1, 0, 0],
        ..plain
    };
    for flip in [(true, false), (false, true), (true, true)] {
        for size in [(3, 2), (6, 4), (2, 3)] {
            let drawn = |paint: Paint| {
                let mut fb = FrameBuffer::new(8, 8);
                draw_scaled_flipped(&mut fb, &texture, src, (1, 1), size, paint, flip);
                fb.pixels.iter().map(|c| c.r).collect::<Vec<_>>()
            };
            let general = drawn(tinted);
            let fast = drawn(plain);
            // A one-step tint shifts the red by at most that step.
            for (a, b) in fast.iter().zip(&general) {
                assert!(a.abs_diff(*b) <= 1, "{flip:?} {size:?}");
            }
        }
    }
}

#[test]
fn a_mirrored_rotation_turns_the_image_back_to_front() {
    let pixels = (0..8u8).map(|i| Color::rgb(10 * (1 + i), 0, 0)).collect();
    let texture = Texture::from_rgba(4, 2, pixels).unwrap();
    let src = Rect::new(0, 0, 4, 2);
    let paint = Paint {
        opacity: 255,
        color: [FULL_PERCENT; 3],
        tint: [0; 3],
        blend: BlendMode::Normal,
        pma: Pma::Off,
        centre: false,
    };
    let drawn = |flip: (bool, bool)| {
        let mut fb = FrameBuffer::new(4, 2);
        let turn = Rotation {
            pivot: (2, 1),
            scale: (1.0, 1.0),
            flip,
            angle: 0,
        };
        draw_rotated(&mut fb, &texture, src, turn, paint);
        fb.pixels.iter().map(|c| c.r).collect::<Vec<_>>()
    };
    assert_eq!(drawn((false, false)), [10, 20, 30, 40, 50, 60, 70, 80]);
    assert_eq!(drawn((true, false)), [40, 30, 20, 10, 80, 70, 60, 50]);
    assert_eq!(drawn((false, true)), [50, 60, 70, 80, 10, 20, 30, 40]);
}

#[test]
fn a_picture_color_is_the_base_brightness_a_blink_raises() {
    // CE 94's cursor: color 0 %, additive. At rest it adds nothing; a
    // positive tint (Blink A) lifts it from black up to the texture
    let images = textures(&[("gray.png", solid(1, 1, Color::rgb(100, 100, 100)))]);
    let base = Color::rgb(50, 120, 200);
    let drawn = |color: Option<[i32; 3]>, tint: Option<[i32; 3]>| {
        let mut pictures = Pictures::new();
        let change = PictureChange {
            blend: BlendMode::from_code(1),
            color,
            ..at(0, 0)
        };
        show(&mut pictures, 1, file("gray.png"), change);
        if let Some(color) = tint {
            effect(
                &mut pictures,
                1,
                PictureEffect::AdjustColor { color, duration: 0 },
            );
        }
        let mut fb = FrameBuffer::new(1, 1);
        fb.clear(base);
        render_pictures(
            &mut fb,
            &bitmap(),
            &pictures,
            &images,
            &HashMap::new(),
            (0, 0),
        );
        fb.get_pixel(0, 0).unwrap()
    };
    let black = Some([0; 3]);
    assert_eq!(drawn(black, None), base, "unselected: invisible");
    let lit = drawn(black, Some(channels(50, 50, 50)));
    assert!(lit.r > base.r && lit.r < base.r + 100, "{lit:?}");
    let full = drawn(black, Some(channels(100, 100, 100)));
    assert_eq!(full, Color::rgb(149, 219, 255));
    // Half color is half the texture.
    assert_eq!(drawn(Some([50; 3]), None), Color::rgb(99, 169, 249));
}

#[test]
fn a_blink_over_full_color_brightens_toward_white() {
    // Game.exe draws the brightness above 255 in a second additive pass:
    // color 100 % with a positive tint
    // (CE 179's Blink A `[100, 100, 100]`) lifts a texture toward white.
    let paint = |color: i32, tint: i32| Paint {
        opacity: u8::MAX,
        color: [color; 3],
        tint: [tint; 3],
        blend: BlendMode::Normal,
        pma: Pma::Off,
        centre: false,
    };
    let texture = Color::rgb(100, 60, 0);
    assert_eq!(paint(100, 0).tinted(texture), texture, "at rest");
    let lit = paint(100, 255).tinted(texture);
    assert_eq!(lit, Color::rgb(200, 120, 0), "twice the texture");
    assert_eq!(
        paint(100, 255).tinted(Color::rgb(200, 255, 0)),
        Color::rgb(255, 255, 0),
        "saturating at white"
    );
    // Color 0 % has no base to exceed: a full tint is the texture as is.
    assert_eq!(paint(0, 255).tinted(texture), texture);
}

/// A 2x2 picture of `texel` with `color` percentages and `blend`, drawn over opaque black.
fn over_black(texel: Color, color: [i32; 3], blend: BlendMode, opacity: i32) -> Color {
    let images = textures(&[("lit.png", solid(2, 2, texel))]);
    let mut pictures = Pictures::new();
    let change = PictureChange {
        color: Some(color),
        blend: Some(blend),
        opacity: Some(opacity),
        ..at(0, 0)
    };
    show(&mut pictures, 1, file("lit.png"), change);
    let mut fb = FrameBuffer::new(4, 4);
    fb.clear(Color::BLACK);
    render_pictures(
        &mut fb,
        &bitmap(),
        &pictures,
        &images,
        &HashMap::new(),
        (0, 0),
    );
    fb.get_pixel(0, 0).unwrap()
}

#[test]
fn over_bright_multiply_keeps_the_excess_as_an_additive_pass() {
    // Color 108 / 100 / 103 % is brightness 275 / 255 / 262: the first pass multiplies by the
    // texel at 255 (black stays black), the second adds the texel scaled by 20 / 0 / 7 over 255.
    let texel = Color::rgb(200, 150, 100);
    let lit = over_black(texel, [108, 100, 103], BlendMode::Multiply, 255);
    assert_eq!(lit, Color::rgb(15, 0, 2));
    // Without excess the multiply of black stays black.
    let plain = over_black(texel, [100, 100, 100], BlendMode::Multiply, 255);
    assert_eq!(plain, Color::BLACK);
}

#[test]
fn over_bright_subtract_keeps_the_excess_as_an_additive_pass() {
    // The first pass subtracts the texel from black (nothing left), the second adds the excess.
    let texel = Color::rgb(200, 150, 100);
    let lit = over_black(texel, [108, 100, 103], BlendMode::Subtract, 255);
    assert_eq!(lit, Color::rgb(15, 0, 2));
}

#[test]
fn over_bright_normal_blends_both_passes_at_the_opacity() {
    let texel = Color::rgb(200, 150, 100);
    // Opaque: the two passes sum to the single-pass `min(value * bright / 255, 255)`.
    let opaque = over_black(texel, [108, 100, 103], BlendMode::Normal, 255);
    assert_eq!(opaque, Color::rgb(215, 150, 102));
    // Half opacity: each pass is weighted by it, so the excess is not added at full strength.
    let half = over_black(texel, [108, 100, 103], BlendMode::Normal, 128);
    assert!(
        half.r > 100 && half.r < 108 + 8 && half.g > 70 && half.g < 80,
        "{half:?}"
    );
}

/// The quads `layer` emits for the GPU for the one picture of `pictures`.
fn picture_quads(pictures: &Pictures, images: &HashMap<String, Texture>) -> Vec<crate::gpu::Quad> {
    let layer = PictureLayer {
        fonts: &bitmap(),
        pictures,
        textures: images,
        images: &HashMap::new(),
        scroll: (0, 0),
        origin: (0, 0),
        scale: 1,
        order: PictureOrder::default(),
        bilinear: false,
        bilinear_cache: None,
        filtered: None,
        text_cache: None,
        mask: None,
        attached: None,
        pattern_last_cell: true,
        picture_box: PictureBox::default(),
        pma_textures: false,
        centre_sampling: false,
    };
    let mut list = crate::gpu::DrawList::new(Color::BLACK);
    let mut keys = |_: &str, texture: &Texture| crate::gpu::TextureKey::of_texture(texture);
    for slot in PictureSlot::VER2_STACK {
        layer.gpu_quads(&mut list, slot, (4, 4), &mut keys);
    }
    list.commands()
        .iter()
        .filter_map(|command| match command {
            crate::gpu::Command::Quad(quad) => Some(*quad),
            _ => None,
        })
        .collect()
}

#[test]
fn an_over_bright_picture_is_two_gpu_quads_like_the_cpu_passes() {
    let images = textures(&[("lit.png", solid(2, 2, Color::rgb(200, 150, 100)))]);
    for blend in [BlendMode::Multiply, BlendMode::Subtract] {
        let mut pictures = Pictures::new();
        let change = PictureChange {
            color: Some([108, 100, 103]),
            blend: Some(blend),
            ..at(0, 0)
        };
        show(&mut pictures, 1, file("lit.png"), change);
        let quads = picture_quads(&pictures, &images);
        assert_eq!(quads.len(), 2, "{blend:?}");
        assert_eq!(quads[0].paint.blend, blend);
        assert_eq!(quads[0].paint.bright, [255; 3], "capped first pass");
        assert_eq!(quads[1].paint.blend, BlendMode::Add);
        assert_eq!(quads[1].paint.bright, [20, 0, 7], "excess second pass");
        assert_eq!(quads[0].paint.opacity, quads[1].paint.opacity);
    }
    // At most 255 brightness stays one quad.
    let mut pictures = Pictures::new();
    let change = PictureChange {
        color: Some([100, 50, 0]),
        blend: Some(BlendMode::Multiply),
        ..at(0, 0)
    };
    show(&mut pictures, 1, file("lit.png"), change);
    assert_eq!(picture_quads(&pictures, &images).len(), 1);
}

#[test]
fn a_tint_below_full_color_dims() {
    let images = textures(&[("gray.png", solid(2, 2, Color::rgb(100, 100, 100)))]);
    let draw = |tint: [i32; 3]| {
        let mut pictures = Pictures::new();
        show(&mut pictures, 1, file("gray.png"), at(0, 0));
        effect(
            &mut pictures,
            1,
            PictureEffect::AdjustColor {
                color: tint.map(PictureEffect::channel),
                duration: 0,
            },
        );
        let mut fb = FrameBuffer::new(8, 8);
        render_pictures(
            &mut fb,
            &bitmap(),
            &pictures,
            &images,
            &HashMap::new(),
            (0, 0),
        );
        fb.get_pixel(0, 0).unwrap()
    };
    let half = draw([-50, -50, -50]);
    assert!(half.r < 100 && half.r > 0, "{half:?}");
    assert_eq!(draw([-100, -100, -100]), Color::rgb(0, 0, 0));
}

#[test]
fn z_order_draws_over_higher_ids() {
    // SampleMapA event 20: pictures 10, 11 and 12 overlap; 290 type 28
    // lifts 10 (Z-order 1) over 11 and 12 (Z-order 0),.
    let images = textures(&[
        ("red.png", solid(4, 4, Color::rgb(255, 0, 0))),
        ("green.png", solid(4, 4, Color::rgb(0, 255, 0))),
        ("blue.png", solid(4, 4, Color::rgb(0, 0, 255))),
    ]);
    let mut pictures = Pictures::new();
    show(&mut pictures, 10, file("red.png"), at(0, 0));
    show(&mut pictures, 11, file("green.png"), at(1, 0));
    show(&mut pictures, 12, file("blue.png"), at(2, 0));
    let drawn = |pictures: &Pictures| {
        let mut fb = FrameBuffer::new(8, 4);
        render_pictures(
            &mut fb,
            &bitmap(),
            pictures,
            &images,
            &HashMap::new(),
            (0, 0),
        );
        [1, 2, 4, 5].map(|x| fb.get_pixel(x, 0).unwrap())
    };
    let (red, green, blue) = (
        Color::rgb(255, 0, 0),
        Color::rgb(0, 255, 0),
        Color::rgb(0, 0, 255),
    );
    // Equal Z-orders: the higher ID on top.
    assert_eq!(drawn(&pictures), [green, blue, blue, blue]);
    effect(&mut pictures, 10, PictureEffect::ZOrder(1));
    assert_eq!(drawn(&pictures), [red, red, blue, blue]);
    // A negative Z-order goes under every picture at 0.
    effect(&mut pictures, 10, PictureEffect::ZOrder(0));
    effect(&mut pictures, 12, PictureEffect::ZOrder(-1));
    assert_eq!(drawn(&pictures), [green, green, green, blue]);
}

#[test]
fn blend_modes_add_subtract_and_multiply() {
    let images = textures(&[("gray.png", solid(1, 1, Color::rgb(100, 100, 100)))]);
    let base = Color::rgb(50, 120, 200);
    let drawn = |code: i32, tint: Option<[i32; 3]>| {
        let mut pictures = Pictures::new();
        let change = PictureChange {
            blend: BlendMode::from_code(code),
            ..at(0, 0)
        };
        show(&mut pictures, 1, file("gray.png"), change);
        if let Some(color) = tint {
            effect(
                &mut pictures,
                1,
                PictureEffect::AdjustColor { color, duration: 0 },
            );
        }
        let mut fb = FrameBuffer::new(1, 1);
        fb.clear(base);
        render_pictures(
            &mut fb,
            &bitmap(),
            &pictures,
            &images,
            &HashMap::new(),
            (0, 0),
        );
        fb.get_pixel(0, 0).unwrap()
    };
    assert_eq!(drawn(1, None), Color::rgb(150, 220, 255), "add");
    assert_eq!(drawn(2, None), Color::rgb(0, 20, 100), "subtract");
    assert_eq!(drawn(3, None), Color::rgb(19, 47, 78), "multiply");
    // The Base System hides add-blended cursors by tinting them black.
    assert_eq!(drawn(1, Some(channels(-100, -100, -100))), base);
}

#[test]
fn higher_ids_draw_on_top() {
    let images = textures(&[
        ("red.png", solid(4, 4, Color::RED)),
        ("blue.png", solid(4, 4, Color::BLUE)),
    ]);
    let mut pictures = Pictures::new();
    show(&mut pictures, 9, file("blue.png"), at(2, 2));
    show(&mut pictures, 3, file("red.png"), at(0, 0));
    let mut fb = FrameBuffer::new(8, 8);
    render_pictures(
        &mut fb,
        &bitmap(),
        &pictures,
        &images,
        &HashMap::new(),
        (0, 0),
    );
    assert_eq!(fb.get_pixel(0, 0), Some(Color::RED));
    assert_eq!(fb.get_pixel(3, 3), Some(Color::BLUE), "9 over 3");
    assert_eq!(fb.get_pixel(6, 6), Some(Color::BLACK));
}

#[test]
fn anchor_zoom_and_opacity_place_file_pictures() {
    let images = textures(&[("face.png", solid(4, 2, Color::WHITE))]);
    let mut pictures = Pictures::new();
    let change = PictureChange {
        anchor: Some(Anchor::Center),
        zoom_width: Some(200),
        zoom_height: Some(200),
        opacity: Some(128),
        ..at(10, 10)
    };
    show(&mut pictures, 1, file("face.png"), change);
    let mut fb = FrameBuffer::new(20, 20);
    render_pictures(
        &mut fb,
        &bitmap(),
        &pictures,
        &images,
        &HashMap::new(),
        (0, 0),
    );
    // 8 x 4 centered on (10, 10): x 6..14, y 8..12, half white.
    let half = fb.get_pixel(6, 8).unwrap();
    assert_eq!((half.r, half.a), (128, 255));
    assert_eq!(fb.get_pixel(13, 11), Some(half));
    for (x, y) in [(5, 8), (14, 8), (6, 7), (6, 12)] {
        assert_eq!(fb.get_pixel(x, y), Some(Color::BLACK), "({x}, {y})");
    }
}

/// A 4 x 2 image whose pixel `(x, y)` is `rgb(10 + 60x, 10 + 100y, 7)`.
fn numbered() -> Texture {
    let pixels = (0..2)
        .flat_map(|y| (0..4).map(move |x| texel(x, y)))
        .collect();
    Texture::from_rgba(4, 2, pixels).unwrap()
}

fn texel(x: u8, y: u8) -> Color {
    Color::rgb(10 + 60 * x, 10 + 100 * y, 7)
}

/// `numbered()` drawn with `anchor` at `(x, y)` and `angle` on a black
/// 24 x 24 frame.
fn turned(anchor: Anchor, (x, y): (i32, i32), angle: i32) -> FrameBuffer {
    let images = textures(&[("n.png", numbered())]);
    let mut pictures = Pictures::new();
    let change = PictureChange {
        anchor: Some(anchor),
        angle: Some(angle),
        ..at(x, y)
    };
    show(&mut pictures, 1, file("n.png"), change);
    let mut fb = FrameBuffer::new(24, 24);
    render_pictures(
        &mut fb,
        &bitmap(),
        &pictures,
        &images,
        &HashMap::new(),
        (0, 0),
    );
    fb
}

/// The smallest box `(left, top, right, bottom)`, exclusive, around the
/// non-black pixels.
fn drawn_box(fb: &FrameBuffer) -> (u32, u32, u32, u32) {
    let mut found = (u32::MAX, u32::MAX, 0, 0);
    for y in 0..fb.height {
        for x in 0..fb.width {
            if fb.get_pixel(x, y) != Some(Color::BLACK) {
                found = (
                    found.0.min(x),
                    found.1.min(y),
                    found.2.max(x + 1),
                    found.3.max(y + 1),
                );
            }
        }
    }
    found
}

#[test]
fn a_quarter_turn_swaps_width_and_height_clockwise() {
    // Top-left anchor: the 4 x 2 box at (10, 10) turns about its center
    // (12, 11) into a 2 x 4 box.
    let fb = turned(Anchor::TopLeft, (10, 10), 900);
    assert_eq!(drawn_box(&fb), (11, 9, 13, 13));
    // Clockwise: the top-left pixel goes to the top-right corner, the
    // bottom-right one to the bottom-left.
    assert_eq!(fb.get_pixel(12, 9), Some(texel(0, 0)));
    assert_eq!(fb.get_pixel(11, 9), Some(texel(0, 1)));
    assert_eq!(fb.get_pixel(12, 12), Some(texel(3, 0)));
    assert_eq!(fb.get_pixel(11, 12), Some(texel(3, 1)));
    // A quarter turn the other way mirrors that.
    let back = turned(Anchor::TopLeft, (10, 10), -900);
    assert_eq!(drawn_box(&back), (11, 9, 13, 13));
    assert_eq!(back.get_pixel(11, 12), Some(texel(0, 0)));
    assert_eq!(back.get_pixel(12, 9), Some(texel(3, 1)));
}

#[test]
fn a_half_turn_inverts_the_image_in_place() {
    let fb = turned(Anchor::TopLeft, (10, 10), 1800);
    assert_eq!(drawn_box(&fb), (10, 10, 14, 12));
    for y in 0..2 {
        for x in 0..4 {
            assert_eq!(
                fb.get_pixel(13 - u32::from(x), 11 - u32::from(y)),
                Some(texel(x, y)),
                "({x}, {y})"
            );
        }
    }
}

#[test]
fn whole_turns_draw_like_no_angle() {
    let plain = turned(Anchor::TopLeft, (10, 10), 0);
    assert_eq!(plain.get_pixel(10, 10), Some(texel(0, 0)));
    for angle in [3600, -3600, 7200] {
        assert_eq!(turned(Anchor::TopLeft, (10, 10), angle), plain, "{angle}");
    }
}

#[test]
fn rotation_pivots_on_the_anchored_box_center() {
    // Centered: the pivot is the anchor point itself.
    let fb = turned(Anchor::Center, (10, 10), 900);
    assert_eq!(drawn_box(&fb), (9, 8, 11, 12));
    assert_eq!(fb.get_pixel(10, 8), Some(texel(0, 0)));
    // Bottom-center: the box above (10, 10), center (10, 9).
    let fb = turned(Anchor::BottomCenter, (10, 10), 900);
    assert_eq!(drawn_box(&fb), (9, 7, 11, 11));
    assert_eq!(fb.get_pixel(10, 7), Some(texel(0, 0)));
    // Half a turn keeps every anchor's box where it was.
    for (anchor, at) in [
        (Anchor::TopLeft, (6, 8)),
        (Anchor::Center, (8, 9)),
        (Anchor::BottomCenter, (8, 10)),
        (Anchor::BottomRight, (10, 10)),
    ] {
        let fb = turned(anchor, at, 1800);
        assert_eq!(drawn_box(&fb), (6, 8, 10, 10), "{anchor:?}");
    }
}

#[test]
fn rotation_pivot_follows_game_exe_rounding() {
    // An odd 5 x 3 box: centered-top / bottom anchors truncate their
    // half sizes on their own.
    let pivot = |anchor, at| rotation_pivot(anchor, at, (5, 3), (100, 100));
    assert_eq!(pivot(Anchor::TopLeft, (10, 10)), (12, 11));
    assert_eq!(pivot(Anchor::BottomRight, (10, 10)), (7, 8));
    assert_eq!(pivot(Anchor::TopCenter, (10, 10)), (10, 11));
    assert_eq!(pivot(Anchor::BottomCenter, (10, 10)), (10, 8));
    // Truncation is toward zero, as in Game.exe.
    assert_eq!(pivot(Anchor::TopLeft, (-4, -4)), (-1, -2));
    // Zoom scales the box first.
    let zoomed = rotation_pivot(Anchor::TopLeft, (0, 0), (4, 2), (200, 300));
    assert_eq!(zoomed, (4, 3));
}

#[test]
fn rotated_pictures_clip_at_the_frame_and_keep_their_paint() {
    let images = textures(&[("n.png", numbered())]);
    let mut pictures = Pictures::new();
    let change = PictureChange {
        angle: Some(450),
        opacity: Some(128),
        zoom_width: Some(300),
        zoom_height: Some(300),
        blend: BlendMode::from_code(1),
        ..at(-6, -3)
    };
    show(&mut pictures, 1, file("n.png"), change);
    let mut fb = FrameBuffer::new(8, 8);
    fb.clear(Color::rgb(0, 0, 100));
    render_pictures(
        &mut fb,
        &bitmap(),
        &pictures,
        &images,
        &HashMap::new(),
        (0, 0),
    );
    // Around the pivot (0, 0), half of the 12 x 6 image lands on the
    // frame, added at half strength.
    let at_pivot = fb.get_pixel(0, 0).unwrap();
    assert_ne!(at_pivot, Color::rgb(0, 0, 100));
    assert!(at_pivot.b > 100 && at_pivot.b < 110, "{at_pivot:?}");
    assert_eq!(fb.get_pixel(7, 7), Some(Color::rgb(0, 0, 100)));
}

#[test]
fn patterns_pick_a_cell() {
    // Two cells across: left red, right green.
    let mut pixels = vec![Color::RED; 8];
    for (i, pixel) in pixels.iter_mut().enumerate() {
        if i % 4 >= 2 {
            *pixel = Color::GREEN;
        }
    }
    let sheet = Texture::from_rgba(4, 2, pixels).unwrap();
    let images = textures(&[("sheet.png", sheet)]);
    let mut pictures = Pictures::new();
    let change = PictureChange {
        divisions: Some((2, 1)),
        pattern: Some(2),
        ..at(0, 0)
    };
    show(&mut pictures, 1, file("sheet.png"), change);
    let mut fb = FrameBuffer::new(4, 2);
    render_pictures(
        &mut fb,
        &bitmap(),
        &pictures,
        &images,
        &HashMap::new(),
        (0, 0),
    );
    assert_eq!(fb.get_pixel(0, 0), Some(Color::GREEN));
    assert_eq!(fb.get_pixel(2, 0), Some(Color::BLACK), "one cell wide");
}

#[test]
fn an_auto_pattern_switch_picks_the_cell_over_the_pictures_own_pattern() {
    use wolf_core::picture::{PictureAction, PictureCommand};
    use wolf_core::picture_effect::{PatternMode, PictureEffect};
    let mut pixels = vec![Color::RED; 8];
    for (i, pixel) in pixels.iter_mut().enumerate() {
        if i % 4 >= 2 {
            *pixel = Color::GREEN;
        }
    }
    let images = textures(&[("sheet.png", Texture::from_rgba(4, 2, pixels).unwrap())]);
    let mut pictures = Pictures::new();
    let change = PictureChange {
        divisions: Some((2, 1)),
        pattern: Some(1),
        ..at(0, 0)
    };
    show(&mut pictures, 1, file("sheet.png"), change);
    // From cell 2 (green) to 1 (red) every frame, once.
    pictures.apply(PictureCommand {
        ids: (1, 1),
        delay: 0,
        action: PictureAction::Effect(PictureEffect::AutoPattern {
            first: 2,
            last: 1,
            interval: 1,
            mode: PatternMode::Once,
        }),
    });
    let draw = |pictures: &Pictures| {
        let mut fb = FrameBuffer::new(4, 2);
        render_pictures(
            &mut fb,
            &bitmap(),
            pictures,
            &images,
            &HashMap::new(),
            (0, 0),
        );
        fb.get_pixel(0, 0)
    };
    assert_eq!(draw(&pictures), Some(Color::GREEN));
    pictures.tick();
    assert_eq!(draw(&pictures), Some(Color::RED));
}

#[test]
fn windows_stretch_their_middle_and_keep_corners() {
    // 3 x 3 image: white corners, grey edges, blue middle.
    let grey = Color::rgb(128, 128, 128);
    let pixels = (0..9)
        .map(|i| match i {
            4 => Color::BLUE,
            0 | 2 | 6 | 8 => Color::WHITE,
            _ => grey,
        })
        .collect();
    let base = Texture::from_rgba(3, 3, pixels).unwrap();
    let images = textures(&[("SystemFile/WindowBase.png", base)]);
    let mut pictures = Pictures::new();
    let window = PictureSource::Window {
        file: "SystemFile/WindowBase.png".to_owned(),
        width: 10,
        height: 6,
    };
    show(&mut pictures, 1, window, at(1, 1));
    let mut fb = FrameBuffer::new(12, 8);
    render_pictures(
        &mut fb,
        &bitmap(),
        &pictures,
        &images,
        &HashMap::new(),
        (0, 0),
    );
    assert_eq!(fb.get_pixel(1, 1), Some(Color::WHITE));
    assert_eq!(fb.get_pixel(10, 6), Some(Color::WHITE));
    assert_eq!(fb.get_pixel(5, 1), Some(grey));
    assert_eq!(fb.get_pixel(1, 4), Some(grey));
    assert_eq!(fb.get_pixel(5, 3), Some(Color::BLUE));
    assert_eq!(fb.get_pixel(11, 7), Some(Color::BLACK));
}

/// `skin` as the window picture `"w.png"` of `size` at the origin, drawn
/// on a `frame`-sized surface.
fn window_pixels(skin: Texture, size: (i32, i32), frame: (u32, u32)) -> FrameBuffer {
    let images = textures(&[("w.png", skin)]);
    let window = PictureSource::Window {
        file: "w.png".to_owned(),
        width: size.0,
        height: size.1,
    };
    let mut pictures = Pictures::new();
    show(&mut pictures, 1, window, at(0, 0));
    render_scaled(&pictures, &images, &HashMap::new(), frame, 1)
}

#[test]
fn a_window_shorter_than_two_cells_overlaps_its_corners() {
    // 6 x 6 skin, cells of 2 pixels: a red top-left piece, a blue
    // bottom-left one, a green top-right one, a yellow bottom-right
    // one, and white elsewhere. A window 3 high is shorter than two
    // cells: the bottom pieces are drawn at full size over the top ones
    // from row 1 on, not the image squeezed into 3 rows.
    let mut pixels = vec![Color::WHITE; 36];
    let mut fill = |column: usize, row: usize, color: Color| {
        for y in 0..2 {
            for x in 0..2 {
                pixels[(row * 2 + y) * 6 + column * 2 + x] = color;
            }
        }
    };
    fill(0, 0, Color::RED);
    fill(0, 2, Color::BLUE);
    fill(2, 0, Color::GREEN);
    fill(2, 2, Color::rgb(255, 255, 0));
    let fb = window_pixels(Texture::from_rgba(6, 6, pixels).unwrap(), (8, 3), (10, 5));
    assert_eq!(fb.get_pixel(0, 0), Some(Color::RED));
    assert_eq!(fb.get_pixel(1, 0), Some(Color::RED));
    assert_eq!(fb.get_pixel(0, 1), Some(Color::BLUE), "bottom over top");
    assert_eq!(fb.get_pixel(1, 2), Some(Color::BLUE));
    assert_eq!(fb.get_pixel(7, 0), Some(Color::GREEN));
    assert_eq!(fb.get_pixel(7, 1), Some(Color::rgb(255, 255, 0)));
    assert_eq!(fb.get_pixel(0, 3), Some(Color::BLACK), "no row 3");
}

#[test]
fn window_edges_stretch_their_piece_along_the_side() {
    // 12 x 12 skin, cells of 4: the top edge's piece (columns 4..8 of
    // row 0) holds four distinct levels, a gradient the frame spreads
    // over the whole side (the Sample Games' `WindowBase.png`).
    let mut pixels = vec![Color::WHITE; 144];
    for x in 0..4u8 {
        pixels[4 + usize::from(x)] = Color::rgb(10 * (x + 1), 0, 0);
    }
    let skin = Texture::from_rgba(12, 12, pixels).unwrap();
    // 20 wide: the edge spans x = 4..16, three destination pixels per
    // source column.
    let fb = window_pixels(skin, (20, 10), (22, 12));
    let top: Vec<_> = (4..16)
        .map(|x| fb.get_pixel(x, 0).map(|c| c.r / 10))
        .collect();
    assert_eq!(top, [1, 1, 1, 2, 2, 2, 3, 3, 3, 4, 4, 4].map(Some));
}

#[test]
fn shapes_are_read_from_window_names() {
    let filled = Some(Shape::Square { filled: true });
    assert_eq!(shape("<SQUARE>"), filled);
    assert_eq!(shape("<SQUARE>Box"), filled);
    assert_eq!(
        shape("<SQUARE>FRAME"),
        Some(Shape::Square { filled: false })
    );
    // Sample Game CE 90: digits are worth 29, with 9 capped at 255.
    assert_eq!(
        shape("<GRADX-744-400>"),
        Some(Shape::GradientX([203, 116, 116], [116, 0, 0]))
    );
    assert_eq!(
        shape("<GRADX-999-274>"),
        Some(Shape::GradientX([255, 255, 255], [58, 203, 116]))
    );
    assert_eq!(
        shape("<GRADY-779-111>"),
        Some(Shape::GradientY([203, 203, 255], [29, 29, 29]))
    );
    // The six digits are one `atoi` number: a letter ends it, so
    // "9a9274" reads 9, the last digit.
    assert_eq!(
        shape("<GRADY-9a9-274>"),
        Some(Shape::GradientY([0, 0, 0], [0, 0, 255]))
    );
    // Only 15-byte names are gradients; the separators are not read.
    assert_eq!(shape("<GRADX-99-274>"), None);
    assert_eq!(
        shape("<GRADX-744x400>"),
        Some(Shape::GradientX([203, 116, 116], [116, 0, 0]))
    );
    assert_eq!(shape("Picture/Box.png"), None);
    assert_eq!(shape("<square>"), None);
}

#[test]
fn lines_circles_and_triangles_are_read_from_window_names() {
    let line = |width| Some(Shape::Line { width });
    assert_eq!(shape("<LINE>"), line(1));
    assert_eq!(shape("<LINE>FRAME"), line(1), "lines have no outline");
    // `atoi` of the rest after `<LINE-`, 1 below 1.
    assert_eq!(shape("<LINE-3>"), line(3));
    assert_eq!(shape("<LINE-12>"), line(12));
    assert_eq!(shape("<LINE-0>"), line(1));
    assert_eq!(shape("<LINE--4>"), line(1));
    assert_eq!(shape("<LINE-x>"), line(1));
    assert_eq!(shape("<CIRCLE>"), Some(Shape::Circle { filled: true }));
    assert_eq!(
        shape("<CIRCLE>FRAME"),
        Some(Shape::Circle { filled: false })
    );
    let triangle = |direction, filled| Some(Shape::Triangle { direction, filled });
    assert_eq!(
        shape("<TRI-DOWN>"),
        triangle(Some(TriangleDirection::Down), true)
    );
    assert_eq!(
        shape("<TRI-LEFT>"),
        triangle(Some(TriangleDirection::Left), true)
    );
    assert_eq!(
        shape("<TRI-RIGHT>"),
        triangle(Some(TriangleDirection::Right), true)
    );
    assert_eq!(
        shape("<TRI-UP>"),
        triangle(Some(TriangleDirection::Up), true)
    );
    assert_eq!(
        shape("<TRI-UP>FRAME"),
        triangle(Some(TriangleDirection::Up), false)
    );
    // The direction must follow `<TRI-` at once; others are a load
    // error in Game.exe and draw nothing.
    assert_eq!(shape("<TRI-SIDE>"), triangle(None, true));
    assert_eq!(shape("<TRI- UP>"), triangle(None, true));
}

/// Draws the window shape `name` of `size` at `origin` on a black
/// `w` x `h` frame, as rows of `#` (drawn) and `.` (black).
fn shape_rows(name: &str, size: (i32, i32), origin: (i32, i32), w: u32, h: u32) -> Vec<String> {
    let mut pictures = Pictures::new();
    let window = PictureSource::Window {
        file: name.to_owned(),
        width: size.0,
        height: size.1,
    };
    show(&mut pictures, 1, window, at(origin.0, origin.1));
    let mut fb = FrameBuffer::new(w, h);
    render_pictures(
        &mut fb,
        &bitmap(),
        &pictures,
        &HashMap::new(),
        &HashMap::new(),
        (0, 0),
    );
    (0..h)
        .map(|y| {
            (0..w)
                .map(|x| match fb.get_pixel(x, y) {
                    Some(Color::BLACK) => '.',
                    _ => '#',
                })
                .collect()
        })
        .collect()
}

#[test]
fn lines_run_from_corner_to_corner_without_the_last_pixel() {
    // CE 95's underlines are 0 pixels high: the top row, `w` long.
    assert_eq!(
        shape_rows("<LINE>", (6, 0), (1, 2), 8, 4),
        ["........", "........", ".######.", "........"]
    );
    assert_eq!(
        shape_rows("<LINE>", (3, 3), (0, 0), 4, 4),
        ["#...", ".#..", "..#.", "...."]
    );
    // Odd widths across a straight line: a box centered on it.
    assert_eq!(
        shape_rows("<LINE-3>", (4, 0), (0, 2), 5, 5),
        [".....", "####.", "####.", "####.", "....."]
    );
    assert_eq!(
        shape_rows("<LINE-3>", (0, 3), (2, 0), 5, 4),
        [".###.", ".###.", ".###.", "....."]
    );
    // Even widths: the line's corners moved width / 2 either way.
    assert_eq!(
        shape_rows("<LINE-2>", (4, 0), (0, 2), 5, 4),
        [".....", "####.", "####.", "....."]
    );
    // Width 0 is read as 1.
    assert_eq!(
        shape_rows("<LINE-0>", (3, 0), (0, 1), 4, 3),
        ["....", "###.", "...."]
    );
}

#[test]
fn circles_fill_or_outline_the_ellipse_in_the_window() {
    // Center (2, 2), radii 2: every offset with dx² + dy² <= 4.
    assert_eq!(
        shape_rows("<CIRCLE>", (4, 4), (0, 0), 6, 6),
        ["..#...", ".###..", "#####.", ".###..", "..#...", "......"]
    );
    assert_eq!(
        shape_rows("<CIRCLE>FRAME", (4, 4), (0, 0), 6, 6),
        ["..#...", ".#.#..", "#...#.", ".#.#..", "..#...", "......"]
    );
    // Center (4, 1), radii 3 and 1.
    assert_eq!(
        shape_rows("<CIRCLE>", (6, 2), (1, 0), 9, 3),
        ["....#....", ".#######.", "....#...."]
    );
    // A radius below 1 draws nothing.
    assert_eq!(
        shape_rows("<CIRCLE>", (1, 4), (0, 0), 3, 5),
        ["...", "...", "...", "...", "..."]
    );
}

#[test]
fn triangles_point_their_way_across_the_window() {
    let filled = |name| shape_rows(name, (4, 4), (0, 0), 5, 5);
    assert_eq!(
        filled("<TRI-DOWN>"),
        ["####.", ".##..", ".##..", ".....", "....."]
    );
    assert_eq!(
        filled("<TRI-UP>"),
        [".....", ".##..", ".##..", "####.", "....."]
    );
    assert_eq!(
        filled("<TRI-LEFT>"),
        ["...#.", ".###.", ".###.", "...#.", "....."]
    );
    assert_eq!(
        filled("<TRI-RIGHT>"),
        ["#....", "###..", "###..", "#....", "....."]
    );
    assert_eq!(
        filled("<TRI-SIDE>"),
        [".....", ".....", ".....", ".....", "....."]
    );
    // Outlines join the corners (left, bottom), (right, bottom) and
    // (center, top), which lie on the window's far edges.
    let frame = filled("<TRI-UP>FRAME");
    let at = |x: usize, y: usize| frame[y].as_bytes()[x] == b'#';
    assert!(at(2, 0), "apex");
    assert_eq!(frame[4], "#####", "base");
    assert!(at(1, 2) && at(3, 2), "sides");
    assert!(!at(2, 2) && !at(2, 3), "hollow");
}

#[test]
fn line_circle_and_triangle_shapes_are_tinted() {
    let mut pictures = Pictures::new();
    let half_red = |x, y| PictureChange {
        color: Some([50, 100, 100]),
        ..at(x, y)
    };
    let window = |file: &str, width, height| PictureSource::Window {
        file: file.to_owned(),
        width,
        height,
    };
    show(&mut pictures, 1, window("<LINE>", 2, 0), half_red(0, 0));
    show(&mut pictures, 2, window("<CIRCLE>", 2, 2), half_red(0, 2));
    show(&mut pictures, 3, window("<TRI-DOWN>", 2, 2), half_red(4, 0));
    let mut fb = FrameBuffer::new(8, 8);
    render_pictures(
        &mut fb,
        &bitmap(),
        &pictures,
        &HashMap::new(),
        &HashMap::new(),
        (0, 0),
    );
    let pink = Some(Color::rgb(127, 255, 255));
    for (x, y) in [(0, 0), (1, 3), (4, 0)] {
        assert_eq!(fb.get_pixel(x, y), pink, "({x}, {y})");
    }
}

#[test]
fn frames_and_gradients_are_drawn_tinted() {
    let window = |file: &str, width, height| PictureSource::Window {
        file: file.to_owned(),
        width,
        height,
    };
    let mut pictures = Pictures::new();
    // A 4 x 3 frame at 50 % red: the outline only.
    let half_red = PictureChange {
        color: Some([50, 100, 100]),
        ..at(0, 0)
    };
    show(&mut pictures, 1, window("<SQUARE>FRAME", 4, 3), half_red);
    // White to black over 4 columns: 255 - i * 255 / 4.
    show(&mut pictures, 2, window("<GRADX-999-000>", 4, 2), at(0, 4));
    show(&mut pictures, 3, window("<GRADY-000-999>", 1, 3), at(6, 0));
    let mut fb = FrameBuffer::new(8, 8);
    render_pictures(
        &mut fb,
        &bitmap(),
        &pictures,
        &HashMap::new(),
        &HashMap::new(),
        (0, 0),
    );
    let pink = Some(Color::rgb(127, 255, 255));
    for (x, y) in [(0, 0), (3, 0), (0, 2), (3, 2), (0, 1), (3, 1), (1, 2)] {
        assert_eq!(fb.get_pixel(x, y), pink, "edge ({x}, {y})");
    }
    assert_eq!(fb.get_pixel(1, 1), Some(Color::BLACK), "hollow");
    let row: Vec<u8> = (0..4).map(|x| fb.get_pixel(x, 5).unwrap().r).collect();
    assert_eq!(row, [255, 192, 128, 64]);
    let column: Vec<u8> = (0..3).map(|y| fb.get_pixel(6, y).unwrap().g).collect();
    assert_eq!(column, [0, 85, 170]);
}

/// `numbered()` stretched to `corners` on a black 12 x 12 frame.
fn quad(corners: Corners) -> FrameBuffer {
    let images = textures(&[("n.png", numbered())]);
    let mut pictures = Pictures::new();
    let change = PictureChange {
        free_transform: Some(corners),
        ..PictureChange::default()
    };
    show(&mut pictures, 1, file("n.png"), change);
    let mut fb = FrameBuffer::new(12, 12);
    render_pictures(
        &mut fb,
        &bitmap(),
        &pictures,
        &images,
        &HashMap::new(),
        (0, 0),
    );
    fb
}

#[test]
fn free_transform_stretches_the_cell_to_its_corners() {
    // Twice the 4 x 2 image's size: each texel covers 2 x 2 pixels.
    let fb = quad([(2, 2), (10, 2), (2, 6), (10, 6)]);
    for (x, y) in [(2, 2), (3, 3), (9, 5), (6, 4)] {
        let expected = texel(
            u8::try_from((x - 2) / 2).unwrap(),
            u8::try_from((y - 2) / 2).unwrap(),
        );
        assert_eq!(fb.get_pixel(x, y), Some(expected), "({x}, {y})");
    }
    assert_eq!(drawn_box(&fb), (2, 2, 10, 6));
    // A parallelogram leaning right: frame (u + v, v), affine.
    let fb = quad([(0, 0), (4, 0), (2, 2), (6, 2)]);
    assert_eq!(fb.get_pixel(1, 0), Some(texel(1, 0)));
    assert_eq!(fb.get_pixel(3, 1), Some(texel(2, 1)));
    assert_eq!(fb.get_pixel(5, 1), Some(texel(3, 1)));
    assert_eq!(fb.get_pixel(0, 1), Some(Color::BLACK), "left of the lean");
    assert_eq!(fb.get_pixel(5, 0), Some(Color::BLACK));
}

/// `numbered()` stretched to `corners` and zoomed by effect 4 to
/// `percent` about `centre`, on a black 12 x 12 frame.
fn zoomed_quad(corners: Corners, centre: (i32, i32), percent: i32) -> FrameBuffer {
    let images = textures(&[("n.png", numbered())]);
    let mut pictures = Pictures::new();
    let change = PictureChange {
        free_transform: Some(corners),
        ..PictureChange::default()
    };
    show(&mut pictures, 1, file("n.png"), change);
    effect(
        &mut pictures,
        1,
        PictureEffect::Zoom {
            x: centre.0,
            y: centre.1,
            percent,
            duration: 0,
        },
    );
    let mut fb = FrameBuffer::new(12, 12);
    render_pictures(
        &mut fb,
        &bitmap(),
        &pictures,
        &images,
        &HashMap::new(),
        (0, 0),
    );
    fb
}

#[test]
fn a_zoom_effect_scales_the_corners_of_a_free_transform() {
    // The 4 x 2 cell stretched to 8 x 4 at (2, 2), then halved about the
    // origin: each corner is pulled toward it, to (1, 1)..(5, 3), which
    // is the cell at its natural size.
    let fb = zoomed_quad([(2, 2), (10, 2), (2, 6), (10, 6)], (0, 0), 50);
    assert_eq!(drawn_box(&fb), (1, 1, 5, 3));
    assert_eq!(fb.get_pixel(1, 1), Some(texel(0, 0)));
    assert_eq!(fb.get_pixel(4, 2), Some(texel(3, 1)));
    // The 2 x 1 quad at (2, 2) doubled about the origin: (4, 4)..(8, 6).
    let small = [(2, 2), (4, 2), (2, 3), (4, 3)];
    let fb = zoomed_quad(small, (0, 0), 200);
    assert_eq!(drawn_box(&fb), (4, 4, 8, 6));
    assert_eq!(fb.get_pixel(4, 4), Some(texel(0, 0)));
    assert_eq!(fb.get_pixel(7, 5), Some(texel(3, 1)));
    // About (1, 1) at 300 %: (p - 1) * 3 + 1, so (4, 4)..(10, 7).
    let fb = zoomed_quad(small, (1, 1), 300);
    assert_eq!(drawn_box(&fb), (4, 4, 10, 7));
}

#[test]
fn free_transform_quads_draw_their_diagonal_once_and_clip() {
    let images = textures(&[("red.png", solid(2, 2, Color::RED))]);
    let mut pictures = Pictures::new();
    // Linked to the scroll: (3, 3)..(7, 7) on the map, (-1, -1)..(3, 3)
    // on the frame; half opacity shows a second pass on the diagonal.
    let change = PictureChange {
        free_transform: Some([(3, 3), (7, 3), (3, 7), (7, 7)]),
        opacity: Some(128),
        link_to_scroll: true,
        ..PictureChange::default()
    };
    show(&mut pictures, 1, file("red.png"), change);
    let mut fb = FrameBuffer::new(8, 8);
    fb.clear(Color::rgb(0, 0, 200));
    render_pictures(
        &mut fb,
        &bitmap(),
        &pictures,
        &images,
        &HashMap::new(),
        (4, 4),
    );
    let first = fb.get_pixel(0, 0).unwrap();
    assert_ne!(first, Color::rgb(0, 0, 200));
    for (x, y) in [(1, 1), (2, 2), (0, 2), (2, 0)] {
        assert_eq!(fb.get_pixel(x, y), Some(first), "({x}, {y})");
    }
    assert_eq!(fb.get_pixel(3, 3), Some(Color::rgb(0, 0, 200)));
}

/// "II" in a text picture centered at (20, 20) with `angle` and
/// `opacity` on a black 40 x 40 frame.
fn turned_text(angle: i32, opacity: i32) -> FrameBuffer {
    let mut pictures = Pictures::new();
    let change = PictureChange {
        anchor: Some(Anchor::Center),
        angle: Some(angle),
        opacity: Some(opacity),
        ..at(20, 20)
    };
    let text = expand("II", |_, _| None);
    show(&mut pictures, 1, PictureSource::Text(text), change);
    let mut fb = FrameBuffer::new(40, 40);
    render_pictures(
        &mut fb,
        &bitmap(),
        &pictures,
        &HashMap::new(),
        &HashMap::new(),
        (0, 0),
    );
    fb
}

#[test]
fn text_pictures_turn_about_their_box_center() {
    let plain = turned_text(0, 255);
    let (left, top, right, bottom) = drawn_box(&plain);
    // A quarter turn clockwise: the lit area's width and height swap.
    let quarter = turned_text(900, 255);
    let (l, t, r, b) = drawn_box(&quarter);
    assert_eq!((r - l, b - t), (bottom - top, right - left));
    // The 16 x 8 box turns about (20, 20): it stays within 16 rows.
    assert!(t >= 12 && b <= 28, "{:?}", (l, t, r, b));
    // Whole turns keep the axis-aligned drawing.
    for angle in [3600, -3600, 7200] {
        assert_eq!(turned_text(angle, 255), plain, "{angle}");
    }
    // Opacity still applies to the turned text.
    let faded = turned_text(900, 128);
    let lit = faded.pixels.iter().find(|&&c| c != Color::BLACK).unwrap();
    assert!(lit.r > 100 && lit.r < 160, "{lit:?}");
}

/// "II" in a text picture centered at (20, 20) with the zoom
/// `(width, height)` percent and `angle` on a black 40 x 40 frame.
fn zoomed_text(zoom: (i32, i32), angle: i32) -> FrameBuffer {
    let mut pictures = Pictures::new();
    let change = PictureChange {
        anchor: Some(Anchor::Center),
        angle: Some(angle),
        zoom_width: Some(zoom.0),
        zoom_height: Some(zoom.1),
        ..at(20, 20)
    };
    let text = expand("II", |_, _| None);
    show(&mut pictures, 1, PictureSource::Text(text), change);
    let mut fb = FrameBuffer::new(40, 40);
    render_pictures(
        &mut fb,
        &bitmap(),
        &pictures,
        &HashMap::new(),
        &HashMap::new(),
        (0, 0),
    );
    fb
}

#[test]
fn text_pictures_zoom_horizontally_and_vertically() {
    // CE 64 shrinks "Machine Gun [49]" to fit with zoom mode 3, and
    // moves its right tab to meet the zoomed edge.
    let size = |fb: &FrameBuffer| {
        let (l, t, r, b) = drawn_box(fb);
        (r - l, b - t)
    };
    let plain = zoomed_text((100, 100), 0);
    assert_eq!(plain, turned_text(0, 255));
    let (w, h) = size(&plain);
    // The 16 x 8 box about (20, 20) stays centered when it is zoomed.
    let narrow = zoomed_text((50, 100), 0);
    let (nw, nh) = size(&narrow);
    assert_eq!(nh, h);
    assert!(nw < w && nw >= w / 2 - 1, "{nw} of {w}");
    let (l, _, r, _) = drawn_box(&narrow);
    assert!(l >= 16 && r <= 24, "{l}..{r}");
    let tall = zoomed_text((100, 200), 0);
    let (tw, th) = size(&tall);
    assert_eq!(tw, w);
    assert!(th >= 2 * h - 2 && th <= 2 * h + 2, "{th} of {h}");
    // A zoom of 0 draws nothing.
    assert_eq!(zoomed_text((0, 100), 0), {
        let mut fb = FrameBuffer::new(40, 40);
        fb.clear(Color::BLACK);
        fb
    });
}

#[test]
fn a_text_picture_zoom_is_a_percentage_of_the_scaled_box() {
    let mut pictures = Pictures::new();
    let change = PictureChange {
        zoom_width: Some(50),
        ..at(0, 0)
    };
    show(
        &mut pictures,
        1,
        PictureSource::Text(expand("II", |_, _| None)),
        change,
    );
    let mut fb = FrameBuffer::new(40, 24);
    render_pictures_scaled(
        &mut fb,
        &bitmap(),
        &pictures,
        &HashMap::new(),
        &HashMap::new(),
        (0, 0),
        2,
    );
    // The 32 x 16 box at 2 x is halved to 16 wide, not 8.
    let (_, _, right, bottom) = drawn_box(&fb);
    assert!(right > 8 && right <= 16, "{right}");
    assert!(bottom > 8 && bottom <= 16, "{bottom}");
}

/// "I" with a 4-pixel red border in a text picture whose 8 x 8 layout box has its
/// top-left at (20, 20) on a black 60 x 60 frame, zoomed `zoom` percent and
/// turned by `angle` about its top-left (anchor `TopLeft`).
fn bordered_text(zoom: i32, angle: i32) -> FrameBuffer {
    let mut pictures = Pictures::new();
    let change = PictureChange {
        angle: Some(angle),
        zoom_width: Some(zoom),
        zoom_height: Some(zoom),
        ..at(20, 20)
    };
    // Row 1 of the palette is the border's color: a black border would not
    // show on the black frame.
    let mut fonts = bitmap();
    fonts.set_palette(vec![Color::WHITE, Color::RED]);
    let text = expand("\\wE[4]\\cE[1]I", |_, _| None);
    show(&mut pictures, 1, PictureSource::Text(text), change);
    let mut fb = FrameBuffer::new(60, 60);
    render_pictures(
        &mut fb,
        &fonts,
        &pictures,
        &HashMap::new(),
        &HashMap::new(),
        (0, 0),
    );
    fb
}

/// The width and height of the pixels `fb` lights.
fn drawn_size(fb: &FrameBuffer) -> (i64, i64) {
    let (left, top, right, bottom) = drawn_box(fb);
    (
        i64::from(right) - i64::from(left),
        i64::from(bottom) - i64::from(top),
    )
}

#[test]
fn a_text_picture_color_outside_the_table_draws_black() {
    let draw = |palette: Vec<Color>| {
        let mut fonts = bitmap();
        fonts.set_palette(palette);
        let mut pictures = Pictures::new();
        let text = expand("\\c[15]X", |_, _| None);
        show(&mut pictures, 1, PictureSource::Text(text), at(10, 10));
        // A grey frame, so that black glyphs show.
        let mut fb = FrameBuffer::new(60, 60);
        fb.pixels.fill(Color::rgb(128, 128, 128));
        render_pictures(
            &mut fb,
            &fonts,
            &pictures,
            &HashMap::new(),
            &HashMap::new(),
            (0, 0),
        );
        fb
    };
    let count = |fb: &FrameBuffer, color: Color| fb.pixels.iter().filter(|&&p| p == color).count();
    let outside = draw(vec![Color::WHITE; 15]);
    assert!(count(&outside, Color::BLACK) > 0);
    assert_eq!(count(&outside, Color::WHITE), 0);
    let no_table = draw(Vec::new());
    assert!(count(&no_table, Color::WHITE) > 0);
    assert_eq!(count(&no_table, Color::BLACK), 0);
}

#[test]
fn zoomed_text_keeps_the_border_outside_its_layout_box() {
    let (w, h) = drawn_size(&bordered_text(100, 0));
    // The face sits the border's 4 pixels into the 8 x 8 box at (20, 20): the
    // unzoomed border starts at the box's top and leaves it below.
    assert!(drawn_box(&bordered_text(100, 0)).3 >= 34);
    // Doubled, the box is 16 x 16 at the same top-left and the border 8
    // pixels wide: it still leaves the box below its bottom edge, twice as
    // far, and the lit area is twice the size, none of it cut at the box.
    let doubled = bordered_text(200, 0);
    let (_, _, _, bottom) = drawn_box(&doubled);
    assert!(bottom >= 48, "clipped at the box's bottom: {bottom}");
    let (zw, zh) = drawn_size(&doubled);
    assert!(
        (zw - 2 * w).abs() <= 2 && (zh - 2 * h).abs() <= 2,
        "{zw}x{zh} of {w}x{h}"
    );
}

#[test]
fn turned_text_keeps_the_border_outside_its_layout_box() {
    // A turn moves the lit area, never changes its size: half a turn
    // leaves the plain text's, the border and shadow cut off at the layout
    // box would leave only the box's 8 x 8.
    let plain = drawn_size(&bordered_text(100, 0));
    let half = drawn_size(&bordered_text(100, 1800));
    assert!(
        (half.0 - plain.0).abs() <= 1 && (half.1 - plain.1).abs() <= 1,
        "{half:?} of {plain:?}"
    );
    // Zoomed and turned: twice the plain text's size.
    let doubled = drawn_size(&bordered_text(200, 1800));
    assert!(
        (doubled.0 - 2 * plain.0).abs() <= 2 && (doubled.1 - 2 * plain.1).abs() <= 2,
        "{doubled:?} of {plain:?}"
    );
}

#[test]
fn turned_text_pictures_keep_their_zoom() {
    let (l, t, r, b) = drawn_box(&zoomed_text((100, 100), 900));
    let (zl, zt, zr, zb) = drawn_box(&zoomed_text((200, 100), 900));
    // Zoomed wider, the quarter turn is that much taller.
    assert_eq!(zr - zl, r - l);
    let (height, zoomed) = (b - t, zb - zt);
    assert!(zoomed >= 2 * height - 2 && zoomed <= 2 * height + 2);
}

#[test]
fn squares_and_text_need_no_image() {
    let mut pictures = Pictures::new();
    let square = PictureSource::Window {
        file: SQUARE.to_owned(),
        width: 4,
        height: 4,
    };
    show(&mut pictures, 1, square, at(0, 0));
    let text = expand("<R>I\nII", |_, _| None);
    let change = PictureChange {
        anchor: Some(Anchor::TopRight),
        ..at(40, 0)
    };
    show(&mut pictures, 2, PictureSource::Text(text), change);
    let mut fb = FrameBuffer::new(40, 24);
    render_pictures(
        &mut fb,
        &bitmap(),
        &pictures,
        &HashMap::new(),
        &HashMap::new(),
        (0, 0),
    );
    assert_eq!(fb.get_pixel(3, 3), Some(Color::WHITE));
    // "II" is 16 px wide, right edge at 40: x 24..40. The right-aligned
    // "I" sits in its second cell (x 32..40); "I" lights columns 2..6.
    let lit = |x: u32, y: u32| fb.get_pixel(x, y) == Some(PICTURE_TEXT);
    assert!((0..8).any(|y| (32..40).any(|x| lit(x, y))));
    assert!(
        !(0..8).any(|y| (24..32).any(|x| lit(x, y))),
        "first line right-aligned"
    );
    assert!((10..18).any(|y| (24..32).any(|x| lit(x, y))));
}

#[test]
fn text_pictures_draw_their_icons() {
    // "I", icon 2 (4 x 4 red) at half size, "I": the icon at x 8..10 on
    // the bottom of the 8-pixel line, the second "I" right after it.
    let icons = HashMap::from([(InlineImage::Icon(2), solid(4, 4, Color::RED))]);
    let mut pictures = Pictures::new();
    let text = expand("I\\isize[50]\\i[2]I\\i[3]", |_, _| None);
    show(&mut pictures, 1, PictureSource::Text(text), at(0, 0));
    let mut fb = FrameBuffer::new(24, 8);
    render_pictures(
        &mut fb,
        &bitmap(),
        &pictures,
        &HashMap::new(),
        &icons,
        (0, 0),
    );
    assert_eq!(fb.get_pixel(8, 6), Some(Color::RED));
    assert_eq!(fb.get_pixel(9, 7), Some(Color::RED));
    assert_eq!(fb.get_pixel(10, 6), Some(Color::BLACK));
    assert_eq!(fb.get_pixel(8, 5), Some(Color::BLACK));
    // 'I' lights columns 1..=4 of its cell.
    assert_eq!(fb.get_pixel(11, 0), Some(PICTURE_TEXT));
    // Command 124's size counts the icon; icon 3 has no image.
    let text = expand("I\\i[2]\\i[3]", |_, _| None);
    assert_eq!(
        text_size(&bitmap(), &text, |image| image_size(&icons, image)),
        (12, 8)
    );
    assert_eq!(text_size(&bitmap(), &text, |_| None), (8, 8));
}

#[test]
fn text_pictures_take_their_colors_from_the_games_palette() {
    // A game may define row 16 of "Text Colors" (black); the defaults have
    // no such row and would draw white.
    let mut pictures = Pictures::new();
    let text = expand("\\c[16]I", |_, _| None);
    show(&mut pictures, 1, PictureSource::Text(text), at(0, 0));
    let draw = |fonts: &FontEngine| {
        let mut fb = FrameBuffer::new(8, 8);
        render_pictures(
            &mut fb,
            fonts,
            &pictures,
            &HashMap::new(),
            &HashMap::new(),
            (0, 0),
        );
        fb.get_pixel(3, 0)
    };
    assert_eq!(draw(&bitmap()), Some(PICTURE_TEXT), "no palette: white");
    let mut fonts = bitmap();
    let mut colors = vec![PICTURE_TEXT; 16];
    colors.push(Color::RED);
    fonts.set_palette(colors);
    assert_eq!(fonts.palette_color(16), Some(Color::RED));
    assert_eq!(fonts.palette_color(17), None);
    assert_eq!(draw(&fonts), Some(Color::RED), "row 16 of the palette");
}

/// The colors a text picture of `raw`, tinted `color` and blended `blend`, leaves on a
/// parchment frame.
fn colors_on_parchment(raw: &str, color: [i32; 3], blend: BlendMode) -> Vec<Color> {
    let mut pictures = Pictures::new();
    let change = PictureChange {
        color: Some(color),
        blend: Some(blend),
        ..at(4, 12)
    };
    let text = expand(raw, |_, _| None);
    show(&mut pictures, 1, PictureSource::Text(text), change);
    let mut fb = FrameBuffer::new(32, 32);
    fb.clear(PARCHMENT);
    render_pictures(
        &mut fb,
        &bitmap(),
        &pictures,
        &HashMap::new(),
        &HashMap::new(),
        (0, 0),
    );
    let mut colors = fb.pixels;
    colors.sort_by_key(|c| (c.r, c.g, c.b));
    colors.dedup();
    colors
}

const PARCHMENT: Color = Color {
    r: 216,
    g: 195,
    b: 156,
    a: 255,
};

#[test]
fn a_multiplying_text_picture_multiplies_its_glyphs_rubies_and_shadow() {
    // White at [20, 80, 96] percent is the cyan (51, 204, 244).
    let cyan_on_parchment = Color {
        r: 43,
        g: 156,
        b: 149,
        a: 255,
    };
    let multiply = |raw, color| colors_on_parchment(raw, color, BlendMode::Multiply);
    for raw in ["I", "\\r[I,I]"] {
        assert_eq!(
            multiply(raw, [20, 80, 96]),
            [cyan_on_parchment, PARCHMENT],
            "{raw}"
        );
        // White leaves the parchment as it was.
        assert_eq!(multiply(raw, [100; 3]), [PARCHMENT], "{raw}");
    }
    assert_eq!(
        multiply("\\sh+I", [100; 3]),
        [Color::BLACK, PARCHMENT],
        "a black shadow stays black"
    );
}

#[test]
fn text_pictures_without_a_color_code_take_row_0_of_the_palette() {
    // A game's menu items may carry no `\c`; native draws them in its first "Text Colors"
    // row (dark purple), as its messages. No table: white.
    let mut pictures = Pictures::new();
    let text = expand("I", |_, _| None);
    show(&mut pictures, 1, PictureSource::Text(text), at(0, 0));
    let draw = |fonts: &FontEngine| {
        let mut fb = FrameBuffer::new(8, 8);
        render_pictures(
            &mut fb,
            fonts,
            &pictures,
            &HashMap::new(),
            &HashMap::new(),
            (0, 0),
        );
        fb.get_pixel(3, 0)
    };
    assert_eq!(draw(&bitmap()), Some(PICTURE_TEXT), "no palette: white");
    let purple = Color {
        r: 40,
        g: 0,
        b: 40,
        a: 255,
    };
    let mut fonts = bitmap();
    fonts.set_palette(vec![purple, Color::RED]);
    assert_eq!(draw(&fonts), Some(purple), "row 0 of the palette");
}

/// Draws `pictures` onto a `size` buffer at presentation `scale`.
fn render_scaled(
    pictures: &Pictures,
    textures: &HashMap<String, Texture>,
    icons: &InlineImages,
    size: (u32, u32),
    scale: u32,
) -> FrameBuffer {
    let mut fb = FrameBuffer::new(size.0, size.1);
    render_pictures_scaled(&mut fb, &bitmap(), pictures, textures, icons, (0, 0), scale);
    fb
}

#[test]
fn scaled_file_pictures_are_placed_and_zoomed_by_the_scale() {
    // A 2 x 2 red image at (3, 3) fills 6..10 on a 2x surface.
    let images = textures(&[("a.png", solid(2, 2, Color::RED))]);
    let mut pictures = Pictures::new();
    show(&mut pictures, 1, file("a.png"), at(3, 3));
    let fb = render_scaled(&pictures, &images, &HashMap::new(), (16, 16), 2);
    let red = |x: u32, y: u32| fb.get_pixel(x, y) == Some(Color::RED);
    assert!(red(6, 6) && red(9, 9));
    assert!(!red(5, 6) && !red(10, 6) && !red(6, 10));
}

#[test]
fn scaled_window_pictures_keep_their_frame_in_scaled_cells() {
    // A 3 x 3 skin of one pixel per cell, as a 6 x 6 window at (1, 1):
    // on a 2x surface the corner cells are 2 pixels, the middle 8.
    let mut skin = vec![Color::WHITE; 9];
    skin[0] = Color::RED;
    skin[4] = Color::GREEN;
    let images = textures(&[("w.png", Texture::from_rgba(3, 3, skin).unwrap())]);
    let window = PictureSource::Window {
        file: "w.png".to_owned(),
        width: 6,
        height: 6,
    };
    let mut pictures = Pictures::new();
    show(&mut pictures, 1, window, at(1, 1));
    let fb = render_scaled(&pictures, &images, &HashMap::new(), (16, 16), 2);
    assert_eq!(fb.get_pixel(2, 2), Some(Color::RED));
    assert_eq!(fb.get_pixel(3, 3), Some(Color::RED));
    assert_eq!(fb.get_pixel(4, 4), Some(Color::GREEN));
    assert_eq!(fb.get_pixel(1, 1), Some(Color::BLACK));
}

#[test]
fn scaled_shapes_and_lines_grow_with_the_scale() {
    let shape = |name: &str, width, height| PictureSource::Window {
        file: name.to_owned(),
        width,
        height,
    };
    let mut pictures = Pictures::new();
    show(&mut pictures, 1, shape(SQUARE, 4, 4), at(1, 1));
    show(&mut pictures, 2, shape("<SQUARE>FRAME", 6, 6), at(8, 8));
    let fb = render_scaled(&pictures, &HashMap::new(), &HashMap::new(), (32, 32), 2);
    let white = |x: u32, y: u32| fb.get_pixel(x, y) == Some(Color::WHITE);
    assert!(white(2, 2) && white(9, 9));
    assert!(!white(1, 2) && !white(10, 2) && !white(2, 10));
    // The outline is one pixel thick whatever the scale, around the 12 x 12 box.
    assert!(white(16, 16) && white(16, 27) && white(27, 16) && white(27, 27));
    assert!(!white(17, 17), "hollow");
    assert!(!white(16, 28) && !white(15, 16), "inside the box");
}

#[test]
fn a_square_outline_is_one_pixel_thick_at_every_scale() {
    // The portrait box of the Sample's menu, at the draw multipliers a game can have: the
    // outline is the ring of the box's own border pixels, rows `top` and `top + h - 1`.
    for scale in 1..=3u32 {
        let window = PictureSource::Window {
            file: "<SQUARE>FRAME".to_owned(),
            width: 8,
            height: 6,
        };
        let mut pictures = Pictures::new();
        show(&mut pictures, 1, window, at(5, 3));
        let fb = render_scaled(&pictures, &HashMap::new(), &HashMap::new(), (40, 40), scale);
        let (w, h) = (8 * scale, 6 * scale);
        let (x, y) = (5 * scale, 3 * scale);
        let lit = (0..fb.height)
            .flat_map(|py| (0..fb.width).map(move |px| (px, py)))
            .filter(|&(px, py)| fb.get_pixel(px, py) == Some(Color::WHITE))
            .count();
        let ring = usize::try_from(2 * (w + h) - 4).unwrap();
        assert_eq!(lit, ring, "scale {scale}");
        let white = |px: u32, py: u32| fb.get_pixel(px, py) == Some(Color::WHITE);
        assert!(white(x, y) && white(x + w - 1, y + h - 1), "scale {scale}");
        assert!(white(x + w / 2, y) && white(x + w / 2, y + h - 1));
        assert!(white(x, y + h / 2) && white(x + w - 1, y + h / 2));
    }
}

#[test]
fn scaled_text_pictures_are_enlarged_from_the_logical_layer() {
    // "I" at (2, 1): its cell is 8 x 8 at scale 1 and 16 x 16 at (4, 2)
    // at scale 2.
    let mut pictures = Pictures::new();
    let text = expand("I", |_, _| None);
    show(&mut pictures, 1, PictureSource::Text(text), at(2, 1));
    let ink = |fb: &FrameBuffer| {
        let lit: Vec<(u32, u32)> = (0..fb.height)
            .flat_map(|y| (0..fb.width).map(move |x| (x, y)))
            .filter(|&(x, y)| fb.get_pixel(x, y) == Some(PICTURE_TEXT))
            .collect();
        let bound = |pick: fn(&(u32, u32)) -> u32| {
            (
                lit.iter().map(pick).min().unwrap(),
                lit.iter().map(pick).max().unwrap(),
            )
        };
        (bound(|p| p.0), bound(|p| p.1))
    };
    let one = render_scaled(&pictures, &HashMap::new(), &HashMap::new(), (32, 32), 1);
    let two = render_scaled(&pictures, &HashMap::new(), &HashMap::new(), (32, 32), 2);
    let (x1, y1) = ink(&one);
    let (x2, y2) = ink(&two);
    assert!(x1.0 >= 2 && x1.1 < 10 && y1.0 >= 1 && y1.1 < 9);
    assert!(x2.0 >= 4 && x2.1 < 20 && y2.0 >= 2 && y2.1 < 18);
    assert!(x2.1 - x2.0 > x1.1 - x1.0, "wider glyph, not just moved");
    assert!(y2.1 - y2.0 > y1.1 - y1.0, "taller glyph, not just moved");
}

#[test]
fn scaled_picture_text_is_one_bit_with_a_presentation_pixel_shadow() {
    // Picture text is rasterised on the logical layer and the layer
    // enlarged nearest, so every face pixel is a 2 x 2 block at scale 2;
    // the shadow is that face moved one presentation pixel down and
    // right, not a block (the save menu's text natively shows 2 x 2
    // blocks with a 1-pixel shadow).
    let mut fonts = bitmap();
    fonts.set_font_mode(FontMode::Retro);
    fonts.set_shadow_variable(1);
    let mut pictures = Pictures::new();
    let text = expand("I", |_, _| None);
    show(&mut pictures, 1, PictureSource::Text(text), at(2, 1));
    let mut fb = FrameBuffer::new(32, 32);
    fb.clear(Color::RED);
    render_pictures_scaled(
        &mut fb,
        &fonts,
        &pictures,
        &HashMap::new(),
        &HashMap::new(),
        (0, 0),
        2,
    );
    let at = |x: u32, y: u32| fb.get_pixel(x, y).unwrap();
    let mut faces = 0;
    let mut shadows = 0;
    for y in 0..32 {
        for x in 0..32 {
            let color = at(x, y);
            assert!(
                [PICTURE_TEXT, Color::BLACK, Color::RED].contains(&color),
                "no partial coverage at ({x}, {y}): {color:?}"
            );
            if color == PICTURE_TEXT {
                assert_eq!(color, at(x - x % 2, y - y % 2), "2 x 2 block at ({x}, {y})");
            }
            faces += u32::from(color == PICTURE_TEXT);
            shadows += u32::from(color == Color::BLACK);
        }
    }
    assert!(faces > 0 && shadows > 0, "{faces} face, {shadows} shadow");
    // 'I' lights columns 1..=4 of the logical cell's top row: its face
    // spans x 6..14 and y 2..4 at scale 2, and the shadow one pixel to
    // the right and below it, under the face.
    assert_eq!(at(6, 2), PICTURE_TEXT);
    assert_eq!(at(13, 3), PICTURE_TEXT, "the face over its shadow");
    assert_eq!(at(14, 3), Color::BLACK);
    assert_eq!(at(14, 2), Color::RED, "the shadow starts one pixel down");
    assert_eq!(at(7, 4), Color::BLACK);
    assert_eq!(at(6, 4), Color::RED, "and one pixel right");
    assert_eq!(at(15, 3), Color::RED, "not two pixels right");
}

#[test]
fn picture_text_is_drawn_on_the_logical_layer_only_in_retro_mode() {
    // `Game.dat` settings byte 14: smooth games (Sample, v3) lay text pictures out at
    // the presentation size and smooth them; the retro game rasterises them one bit per
    // pixel at the logical size and doubles them; the 1-bit mode keeps the layout and
    // loses the smoothing.
    let render = |mode: FontMode, raw: &str| {
        let mut fonts = FontEngine::new().with_base_size(8);
        fonts
            .load_font_bytes(0, &crate::test_support::synthetic_font("Test Sans"))
            .unwrap();
        fonts.set_font_mode(mode);
        let mut pictures = Pictures::new();
        show(
            &mut pictures,
            1,
            PictureSource::Text(expand(raw, |_, _| None)),
            at(2, 1),
        );
        let mut fb = FrameBuffer::new(48, 48);
        fb.clear(Color::RED);
        render_pictures_scaled(
            &mut fb,
            &fonts,
            &pictures,
            &HashMap::new(),
            &HashMap::new(),
            (0, 0),
            2,
        );
        fb
    };
    let pixels = |fb: &FrameBuffer| -> Vec<Color> {
        (0..fb.height)
            .flat_map(|y| (0..fb.width).map(move |x| (x, y)))
            .filter_map(|(x, y)| fb.get_pixel(x, y))
            .collect()
    };
    let partial = |fb: &FrameBuffer| {
        pixels(fb)
            .iter()
            .filter(|c| ![Color::RED, PICTURE_TEXT, Color::BLACK].contains(c))
            .count()
    };
    let blocks = |fb: &FrameBuffer| {
        (0..fb.height / 2).all(|by| {
            (0..fb.width / 2).all(|bx| {
                let first = fb.get_pixel(bx * 2, by * 2);
                first == fb.get_pixel(bx * 2 + 1, by * 2)
                    && first == fb.get_pixel(bx * 2, by * 2 + 1)
                    && first == fb.get_pixel(bx * 2 + 1, by * 2 + 1)
            })
        })
    };
    let smooth = render(FontMode::Smooth, "m");
    assert!(partial(&smooth) > 0, "smoothed edges");
    assert!(!blocks(&smooth));
    // `\A-` makes a string 1-bit in a smooth game.
    assert_eq!(partial(&render(FontMode::Smooth, "\\A-m")), 0);
    for mode in [FontMode::OneBit, FontMode::Retro] {
        assert_eq!(partial(&render(mode, "m")), 0, "{mode:?} has no smoothing");
    }
    // The logical layer's glyphs are 2 x 2 blocks; the 1-bit mode's steps are one pixel.
    let retro = render(FontMode::Retro, "m");
    let one_bit = render(FontMode::OneBit, "m");
    assert!(blocks(&retro));
    assert!(!blocks(&one_bit));
}

#[test]
fn scaled_text_pictures_anchor_by_their_scaled_size() {
    // Right-anchored at 8: the 8-pixel cell ends at 8 on a 1x surface,
    // the 16-pixel one at 16 on a 2x surface.
    let mut pictures = Pictures::new();
    let text = expand("I", |_, _| None);
    let change = PictureChange {
        anchor: Some(Anchor::TopRight),
        ..at(8, 0)
    };
    show(&mut pictures, 1, PictureSource::Text(text), change);
    let fb = render_scaled(&pictures, &HashMap::new(), &HashMap::new(), (32, 16), 2);
    let lit = |x0: u32, x1: u32| {
        (x0..x1).any(|x| (0..16).any(|y| fb.get_pixel(x, y) == Some(PICTURE_TEXT)))
    };
    assert!(lit(0, 16));
    assert!(!lit(16, 32));
}

#[test]
fn centered_picture_text_anchors_on_the_enlarged_box() {
    // A line 9 pixels tall is 18 on a 2x surface: centered at logical
    // y 10 its top is 20 - 9 = 11, half a logical pixel above
    // where halving the odd height first (2 * (10 - 4) = 12) puts it.
    let mut fonts = FontEngine::new().with_base_size(9);
    fonts
        .load_font_bytes(0, &crate::test_support::synthetic_font("Test Sans"))
        .unwrap();
    let top = |anchor, y| {
        let mut pictures = Pictures::new();
        let text = expand("i", |_, _| None);
        let change = PictureChange {
            anchor: Some(anchor),
            ..at(4, y)
        };
        show(&mut pictures, 1, PictureSource::Text(text), change);
        let mut fb = FrameBuffer::new(32, 48);
        fb.clear(Color::RED);
        render_pictures_scaled(
            &mut fb,
            &fonts,
            &pictures,
            &HashMap::new(),
            &HashMap::new(),
            (0, 0),
            2,
        );
        (0..48)
            .find(|&row| (0..32).any(|x| fb.get_pixel(x, row) != Some(Color::RED)))
            .unwrap()
    };
    assert_eq!(top(Anchor::Center, 10), top(Anchor::TopLeft, 0) + 11);
}

#[test]
fn centered_surface_text_truncates_after_taking_half_an_odd_height() {
    // A line 9 pixels tall centred at y 10 starts at 10 - 4.5 = 5.5,
    // truncated to 5; halving the height first would put it at 10 - 4 = 6.
    let mut fonts = FontEngine::new().with_base_size(9);
    fonts
        .load_font_bytes(0, &crate::test_support::synthetic_font("Test Sans"))
        .unwrap();
    let top = |anchor, y, zoom: i32| {
        let mut pictures = Pictures::new();
        let text = expand("i", |_, _| None);
        let change = PictureChange {
            anchor: Some(anchor),
            zoom_width: Some(zoom),
            zoom_height: Some(zoom),
            ..at(8, y)
        };
        show(&mut pictures, 1, PictureSource::Text(text), change);
        let mut fb = FrameBuffer::new(32, 64);
        fb.clear(Color::RED);
        render_pictures(
            &mut fb,
            &fonts,
            &pictures,
            &HashMap::new(),
            &HashMap::new(),
            (0, 0),
        );
        (0..64)
            .find(|&row| (0..32).any(|x| fb.get_pixel(x, row) != Some(Color::RED)))
            .unwrap()
    };
    assert_eq!(
        top(Anchor::Center, 10, 100),
        top(Anchor::TopLeft, 0, 100) + 5
    );
    // Stretched to 300 %, 27 pixels tall: 30 - 13.5 = 16.5, truncated to 16.
    assert_eq!(
        top(Anchor::Center, 30, 300),
        top(Anchor::TopLeft, 0, 300) + 16
    );
}

#[test]
fn centered_text_on_a_scaled_surface_halves_its_size_first() {
    // 9 pixels tall is 18 on a 2x surface and 27 stretched to 150 %: centred at
    // game y 20 (surface 40) it starts at 40 - 13.
    let mut fonts = FontEngine::new().with_base_size(9);
    fonts
        .load_font_bytes(0, &crate::test_support::synthetic_font("Test Sans"))
        .unwrap();
    let top = |anchor, y| {
        let mut pictures = Pictures::new();
        let change = PictureChange {
            anchor: Some(anchor),
            zoom_width: Some(150),
            zoom_height: Some(150),
            ..at(8, y)
        };
        let text = expand("i", |_, _| None);
        show(&mut pictures, 1, PictureSource::Text(text), change);
        let mut fb = FrameBuffer::new(64, 96);
        fb.clear(Color::RED);
        render_pictures_scaled(
            &mut fb,
            &fonts,
            &pictures,
            &HashMap::new(),
            &HashMap::new(),
            (0, 0),
            2,
        );
        (0..96)
            .find(|&row| (0..64).any(|x| fb.get_pixel(x, row) != Some(Color::RED)))
            .unwrap()
    };
    assert_eq!(top(Anchor::Center, 20), top(Anchor::TopLeft, 0) + 27);
}

#[test]
fn a_text_box_is_anchored_before_it_is_truncated() {
    let cases = [
        (Anchor::Center, (457, 100), (227, 44), (343, 78)),
        (Anchor::Center, (330, 480), (461, 19), (99, 470)),
        // Toward zero, not down.
        (Anchor::Center, (0, 0), (59, 19), (-29, -9)),
        (Anchor::TopCenter, (100, 50), (59, 19), (70, 50)),
        (Anchor::BottomCenter, (100, 50), (59, 19), (70, 31)),
        (Anchor::TopLeft, (100, 50), (59, 19), (100, 50)),
        (Anchor::TopRight, (100, 50), (59, 19), (41, 50)),
        (Anchor::BottomLeft, (100, 50), (59, 19), (100, 31)),
        (Anchor::BottomRight, (100, 50), (59, 19), (41, 31)),
    ];
    for (anchor, position, size, top_left) in cases {
        assert_eq!(
            anchored_top_left(anchor, position, size, 1),
            top_left,
            "{anchor:?} at {position:?}, {size:?}"
        );
    }
}

#[test]
fn scroll_linked_pictures_follow_the_camera() {
    let images = textures(&[("a.png", solid(2, 2, Color::RED))]);
    let mut pictures = Pictures::new();
    let change = PictureChange {
        link_to_scroll: true,
        ..at(10, 10)
    };
    show(&mut pictures, 1, file("a.png"), change);
    let mut fb = FrameBuffer::new(8, 8);
    render_pictures(
        &mut fb,
        &bitmap(),
        &pictures,
        &images,
        &HashMap::new(),
        (8, 8),
    );
    assert_eq!(fb.get_pixel(2, 2), Some(Color::RED));
    assert_eq!(fb.get_pixel(1, 1), Some(Color::BLACK));
}

#[test]
fn a_box_misses_the_frame_only_when_it_shares_no_pixel() {
    let fb = FrameBuffer::new(10, 8);
    let misses = |at, size| misses_frame((fb.width, fb.height), at, size);
    // Inside, and touching the frame by one pixel on each side.
    assert!(!misses((0, 0), (10, 8)));
    assert!(!misses((9, 7), (5, 5)));
    assert!(!misses((-4, -4), (5, 5)));
    assert!(!misses((-100, 3), (101, 1)));
    // Beside it: the box's edge is exclusive, the frame's too.
    assert!(misses((10, 0), (3, 3)));
    assert!(misses((0, 8), (3, 3)));
    assert!(misses((-5, 0), (5, 3)));
    assert!(misses((0, -5), (3, 5)));
    // Nothing to draw.
    assert!(misses((2, 2), (0, 4)));
    assert!(misses((2, 2), (4, 0)));
    // Far away, and past what an `i32` edge can hold.
    assert!(misses((i32::MAX, i32::MAX), (u32::MAX, u32::MAX)));
    assert!(misses((i32::MIN, 0), (u32::MAX / 2, 3)));
    assert!(!misses((i32::MIN, 0), (u32::MAX, 3)));
}

#[test]
fn pictures_clipped_by_the_frame_draw_what_a_larger_canvas_shows() {
    // A frame drawn on directly against the middle of a larger canvas
    // the same pictures were placed on: skipping what lies outside must
    // not lose a pixel of what reaches in.
    let skin = Texture::from_rgba(
        3,
        3,
        (0..9u8)
            .map(|i| Color::rgb(30 * i + 10, 255 - 20 * i, 90))
            .collect(),
    )
    .unwrap();
    let images = textures(&[("face.png", numbered()), ("skin.png", skin)]);
    let (frame, pad) = ((12u32, 9u32), 30i32);
    let anchors = [Anchor::TopLeft, Anchor::Center, Anchor::BottomRight];
    for scale in [1u32, 2] {
        for (zoom, opacity) in [(100, 255), (350, 128)] {
            for anchor in anchors {
                for window in [false, true] {
                    for x in (-14..28).step_by(3) {
                        for y in (-12..24).step_by(5) {
                            let change = |x: i32, y: i32| PictureChange {
                                anchor: Some(anchor),
                                zoom_width: Some(zoom),
                                zoom_height: Some(zoom),
                                opacity: Some(opacity),
                                ..at(x, y)
                            };
                            let source = if window {
                                PictureSource::Window {
                                    file: "skin.png".to_owned(),
                                    width: 7,
                                    height: 5,
                                }
                            } else {
                                file("face.png")
                            };
                            let render = |size: (u32, u32), shift: i32| {
                                let mut pictures = Pictures::new();
                                show(
                                    &mut pictures,
                                    1,
                                    source.clone(),
                                    change(x + shift, y + shift),
                                );
                                render_scaled(&pictures, &images, &HashMap::new(), size, scale)
                            };
                            let small = render((frame.0 * scale, frame.1 * scale), 0);
                            let big = render(
                                (
                                    (frame.0 + 2 * pad as u32) * scale,
                                    (frame.1 + 2 * pad as u32) * scale,
                                ),
                                pad,
                            );
                            let offset = pad as u32 * scale;
                            for py in 0..small.height {
                                for px in 0..small.width {
                                    assert_eq!(
                                        small.get_pixel(px, py),
                                        big.get_pixel(px + offset, py + offset),
                                        "scale {scale} zoom {zoom} {anchor:?} window {window} \
                                         at ({x}, {y}) pixel ({px}, {py})"
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// A varied backdrop (translucent and opaque pixels) so blends can't hide behind uniform input.
fn varied_backdrop(width: u32, height: u32) -> FrameBuffer {
    let pixels = (0..width * height)
        .map(|i| {
            let v = u8::try_from(i * 37 % 256).unwrap_or(0);
            Color::rgba(
                v,
                255 - v,
                v / 2 + 20,
                [255, 255, 200, 90][(i % 4) as usize],
            )
        })
        .collect();
    FrameBuffer {
        width,
        height,
        pixels,
    }
}

/// Every blend mode with plain, dimmed, tinted, translucent and invisible paints.
fn every_paint() -> Vec<Paint> {
    let mut paints = Vec::new();
    for blend in [
        BlendMode::Normal,
        BlendMode::Add,
        BlendMode::Subtract,
        BlendMode::Multiply,
    ] {
        for opacity in [0, 1, 130, 255] {
            for (color, tint) in [
                ([FULL_PERCENT; 3], [0; 3]),
                ([100, 40, 0], [0; 3]),
                ([100; 3], [30, -20, 120]),
                ([250, 100, 10], [200, 0, -255]),
            ] {
                paints.push(Paint {
                    opacity,
                    color,
                    tint,
                    blend,
                    pma: Pma::Off,
                    // Every other paint samples the texel under the pixel centre.
                    centre: paints.len() % 2 == 1,
                });
            }
        }
    }
    paints
}

#[test]
fn fill_rect_matches_putting_every_pixel() {
    let backdrop = varied_backdrop(9, 7);
    let colors = [
        Color::rgb(255, 255, 255),
        Color::rgba(200, 30, 90, 128),
        Color::rgba(200, 30, 90, 1),
        Color::rgba(200, 30, 90, 0),
    ];
    // Inside, negative origin, overhanging every edge, covering the frame, oversized, and wholly
    // off the frame on each side.
    let rects = [
        (2, 1, (4, 3)),
        (-3, -2, (5, 4)),
        (6, 5, (10, 10)),
        (-50, -50, (200, 200)),
        (0, 0, (9, 7)),
        (-1, 3, (11, 1)),
        (4, 0, (0, 5)),
        (4, 0, (5, 0)),
        (-20, 0, (5, 5)),
        (0, -20, (5, 5)),
        (9, 0, (4, 4)),
        (0, 7, (4, 4)),
        (i32::MAX, i32::MAX, (u32::MAX, u32::MAX)),
        (i32::MIN, i32::MIN, (10, 10)),
        (i32::MIN, 0, (u32::MAX, 3)),
    ];
    for paint in every_paint() {
        for color in colors {
            for (x, y, size) in rects {
                let mut fast = backdrop.clone();
                fill_rect(&mut fast, x, y, size, color, paint);
                let mut slow = backdrop.clone();
                // Extreme boxes cannot be walked pixel by pixel; they only reach the frame if
                // they start near it, which none of them does.
                if size.0 <= 300 && size.1 <= 300 {
                    for row in 0..size.1 {
                        for col in 0..size.0 {
                            paint.put(
                                &mut slow,
                                x.saturating_add(to_i32(col)),
                                y.saturating_add(to_i32(row)),
                                color,
                            );
                        }
                    }
                }
                assert_eq!(fast, slow, "{paint:?} {color:?} at ({x}, {y}) {size:?}");
            }
        }
    }
}

#[test]
fn off_frame_and_oversized_squares_and_gradients_draw_correctly() {
    let backdrop = varied_backdrop(8, 6);
    let paint = Paint {
        opacity: 200,
        color: [FULL_PERCENT; 3],
        tint: [0; 3],
        blend: BlendMode::Normal,
        pma: Pma::Off,
        centre: false,
    };
    let draw = |shape, at, size| {
        let mut fb = backdrop.clone();
        draw_shape(&mut fb, shape, at, size, (paint, 1));
        fb
    };
    let gradient = Shape::GradientX([203, 116, 116], [116, 0, 0]);
    let down = Shape::GradientY([203, 116, 116], [116, 0, 0]);
    let square = Shape::Square { filled: true };
    // Wholly off the frame: nothing changes, however big the box.
    for shape in [square, gradient, down] {
        for at in [(100, 0), (0, 100), (-300, 0), (0, -300), (8, 0), (0, 6)] {
            assert_eq!(draw(shape, at, (200, 200)), backdrop, "{shape:?} {at:?}");
        }
    }
    // An oversized box over the frame equals the same box clipped to it.
    assert_eq!(
        draw(square, (-1000, -1000), (9999, 9999)),
        draw(square, (0, 0), (8, 6))
    );
    // A gradient only shows the strips on the frame: the colors are those of the full box.
    let wide = draw(gradient, (-4, 0), (16, 6));
    let mut by_strip = backdrop.clone();
    for i in 0..16_u32 {
        let strip = gradient_step([203, 116, 116], [116, 0, 0], i, 16);
        fill_rect(
            &mut by_strip,
            -4 + to_i32(i),
            0,
            (1, 6),
            Color::rgb(strip[0], strip[1], strip[2]),
            paint,
        );
    }
    assert_eq!(wide, by_strip);
    let tall = draw(down, (0, -3), (8, 12));
    let mut by_row = backdrop.clone();
    for i in 0..12_u32 {
        let strip = gradient_step([203, 116, 116], [116, 0, 0], i, 12);
        fill_rect(
            &mut by_row,
            0,
            -3 + to_i32(i),
            (8, 1),
            Color::rgb(strip[0], strip[1], strip[2]),
            paint,
        );
    }
    assert_eq!(tall, by_row);
}

#[test]
fn one_texel_textures_fill_like_per_pixel_blends() {
    let backdrop = varied_backdrop(9, 7);
    let texels = [
        Color::rgb(0, 0, 0),
        Color::rgba(10, 20, 30, 128),
        Color::rgba(250, 200, 100, 255),
        Color::rgba(250, 200, 100, 0),
    ];
    let boxes = [
        (0, 0, (9, 7)),
        (-5, -5, (30, 30)),
        (3, 2, (4, 3)),
        (7, 5, (10, 10)),
        (0, 0, (1, 1)),
        (-100, -100, (50, 50)),
    ];
    for paint in every_paint() {
        for texel in texels {
            // The texel sits at (1, 1) of a larger texture, to cover a non-zero source origin.
            let mut pixels = vec![Color::rgba(1, 2, 3, 255); 9];
            pixels[4] = texel;
            let texture = Texture::from_rgba(3, 3, pixels).expect("valid texture");
            let src = Rect::new(1, 1, 1, 1);
            for (x, y, size) in boxes {
                for flip in [(false, false), (true, true)] {
                    let mut fast = backdrop.clone();
                    draw_scaled_flipped(&mut fast, &texture, src, (x, y), size, paint, flip);
                    let mut slow = backdrop.clone();
                    if paint.opacity != 0 {
                        for row in 0..size.1 {
                            for col in 0..size.0 {
                                paint.put(&mut slow, x + to_i32(col), y + to_i32(row), texel);
                            }
                        }
                    }
                    assert_eq!(
                        fast, slow,
                        "{paint:?} {texel:?} at ({x}, {y}) {size:?} {flip:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn unscaled_rows_match_per_pixel_blends() {
    // Lengths around the 4-pixel chunk size, with fully transparent, opaque and partial chunks.
    let source: Vec<Color> = (0..23_u8)
        .map(|i| {
            let alpha = match i / 4 {
                0 => 0,
                1 => 255,
                2 => [255, 255, 255, 0][usize::from(i % 4)],
                _ => i.wrapping_mul(53),
            };
            Color::rgba(i.wrapping_mul(11), 255 - i * 9, i.wrapping_mul(29), alpha)
        })
        .collect();
    let backdrop = varied_backdrop(23, 1);
    for paint in every_paint() {
        let prepared = PreparedPaint::from_paint(paint);
        for len in 0..=source.len() {
            let mut fast = backdrop.pixels.clone();
            prepared.blend_unscaled_row(&source[..len], &mut fast[..len]);
            let mut slow = backdrop.pixels.clone();
            for (sp, dp) in source[..len].iter().zip(&mut slow[..len]) {
                prepared.blend_pixel(*sp, dp);
            }
            assert_eq!(fast, slow, "{paint:?} length {len}");
        }
    }
}

/// A source row of `len` pixels whose runs of 16 are fully transparent, fully opaque, mixed and
/// translucent in turn, with colors that differ pixel to pixel.
fn run_source(len: u8) -> Vec<Color> {
    (0..len)
        .map(|i| {
            let alpha = match (i / 16) % 4 {
                0 => 0,
                1 => 255,
                2 => [255, 0, 255, 77][usize::from(i % 4)],
                _ => i.wrapping_mul(53) | 1,
            };
            Color::rgba(i.wrapping_mul(11), 255 - i, i.wrapping_mul(29), alpha)
        })
        .collect()
}

/// Backdrop rows of `len` pixels: opaque, opaque but for one translucent pixel in the middle (it
/// breaks the run holding it), and translucent throughout.
fn run_backdrops(len: u8) -> Vec<Vec<Color>> {
    let opaque: Vec<Color> = (0..len)
        .map(|i| Color::rgba(i.wrapping_mul(7), i.wrapping_mul(3) ^ 90, 255 - i, 255))
        .collect();
    let mut holed = opaque.clone();
    holed[usize::from(len) / 2].a = 140;
    let translucent = opaque.iter().map(|c| Color { a: 100, ..*c }).collect();
    vec![opaque, holed, translucent]
}

#[test]
fn opaque_runs_of_unscaled_rows_match_per_pixel_blends() {
    let source = run_source(70);
    for backdrop in run_backdrops(70) {
        for paint in every_paint() {
            let prepared = PreparedPaint::from_paint(paint);
            for len in 0..=source.len() {
                let mut fast = backdrop.clone();
                prepared.blend_unscaled_row(&source[..len], &mut fast[..len]);
                let mut slow = backdrop.clone();
                for (sp, dp) in source[..len].iter().zip(&mut slow[..len]) {
                    prepared.blend_pixel(*sp, dp);
                }
                assert_eq!(fast, slow, "{paint:?} length {len}");
            }
        }
    }
}

#[test]
fn opaque_runs_of_stretched_rows_match_per_pixel_blends() {
    let source = run_source(70);
    for backdrop in run_backdrops(70) {
        for paint in every_paint() {
            let prepared = PreparedPaint::from_paint(paint);
            for len in [0, 1, 15, 16, 17, 33, 64, 70] {
                // Columns that repeat and skip, as a stretch's do.
                let column = |i: usize| (i * 3 + 1) % 70;
                let mut fast = backdrop.clone();
                prepared.blend_indexed_row(&source, (0..len).map(column), &mut fast[..len]);
                let mut slow = backdrop.clone();
                for (i, dp) in slow[..len].iter_mut().enumerate() {
                    prepared.blend_pixel(source[column(i)], dp);
                }
                assert_eq!(fast, slow, "{paint:?} indexed, length {len}");

                // A 2x horizontal stretch from the second source column on, the first
                // destination column being odd.
                let mut fast = backdrop.clone();
                prepared.blend_doubled_row(&source, 1, 1, &mut fast[..len]);
                let mut slow = backdrop.clone();
                for (i, dp) in slow[..len].iter_mut().enumerate() {
                    prepared.blend_pixel(source[1 + i.div_ceil(2)], dp);
                }
                assert_eq!(fast, slow, "{paint:?} doubled, length {len}");
            }
        }
    }
}

/// `draw_rotated` as it was before the scanline clipping: every pixel of the
/// bounding box maps back with two divisions.
fn draw_rotated_reference(
    dest: &mut FrameBuffer,
    texture: &Texture,
    src: Rect,
    rotation: blit::Rotation,
    paint: blit::Paint,
) {
    let blit::Rotation {
        pivot,
        scale: (scale_x, scale_y),
        flip: (flip_x, flip_y),
        angle,
    } = rotation;
    let prepared = blit::PreparedPaint::from_paint(paint);
    let (sin, cos) = (f64::from(angle) * blit::RADIANS_PER_TENTH).sin_cos();
    let (w, h) = (f64::from(src.width), f64::from(src.height));
    let origin = (f64::from(src.width / 2), f64::from(src.height / 2));
    let (px, py) = (f64::from(pivot.0), f64::from(pivot.1));
    let signed_x = if flip_x { -scale_x } else { scale_x };
    let signed_y = if flip_y { -scale_y } else { scale_y };
    for row in 0..i32::try_from(dest.height).unwrap() {
        for col in 0..i32::try_from(dest.width).unwrap() {
            let (rx, ry) = (f64::from(col) + 0.5 - px, f64::from(row) + 0.5 - py);
            let u = (rx * cos + ry * sin) / signed_x + origin.0;
            let v = (ry * cos - rx * sin) / signed_y + origin.1;
            if !(0.0..w).contains(&u) || !(0.0..h).contains(&v) {
                continue;
            }
            let (sx, sy) = (
                u32::try_from(blit::trunc_to_i32(u)).unwrap(),
                u32::try_from(blit::trunc_to_i32(v)).unwrap(),
            );
            let texel = texture.get_pixel(
                src.x + sx.min(src.width - 1),
                src.y + sy.min(src.height - 1),
            );
            if let Some(mut dp) =
                dest.get_pixel(u32::try_from(col).unwrap(), u32::try_from(row).unwrap())
            {
                prepared.blend_pixel(texel, &mut dp);
                dest.set_pixel(col, row, dp);
            }
        }
    }
}

#[test]
fn the_scanline_clipped_rotation_matches_the_per_pixel_reference() {
    let sheet = numbered();
    let (sheet_w, sheet_h) = (sheet.width, sheet.height);
    let paint = blit::Paint {
        opacity: 255,
        color: [100; 3],
        tint: [0; 3],
        blend: BlendMode::Normal,
        pma: Pma::Off,
        centre: false,
    };
    let mut compared = 0;
    for src in [
        Rect::new(0, 0, sheet_w, sheet_h),
        Rect::new(1, 0, sheet_w.saturating_sub(2).max(1), sheet_h),
    ] {
        for angle in [0, 1, 450, 900, 1234, 1800, 2700, 3599, 3600, -450] {
            for scale in [(1.0, 1.0), (0.37, 2.5), (3.0, 3.0), (0.5, 0.25)] {
                for flip in [(false, false), (true, false), (false, true)] {
                    for pivot in [(0, 0), (11, 7), (-5, 20), (40, 40)] {
                        let rotation = blit::Rotation {
                            pivot,
                            scale,
                            flip,
                            angle,
                        };
                        let mut fast = FrameBuffer::new(32, 24);
                        fast.clear(Color::rgb(0, 0, 100));
                        let mut slow = fast.clone();
                        blit::draw_rotated(&mut fast, &sheet, src, rotation, paint);
                        draw_rotated_reference(&mut slow, &sheet, src, rotation, paint);
                        assert_eq!(fast, slow, "{src:?} {rotation:?}");
                        compared += 1;
                    }
                }
            }
        }
    }
    assert_eq!(compared, 960);
}

#[test]
fn a_rotation_of_a_cell_clear_of_the_content_draws_nothing() {
    // Opaque only in the left 2 x 2 corner of a 8 x 4 sheet.
    let mut pixels = vec![Color::TRANSPARENT; 32];
    for (x, y) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
        pixels[y * 8 + x] = Color::RED;
    }
    let sheet = Texture::from_rgba(8, 4, pixels).unwrap();
    let rotation = blit::Rotation {
        pivot: (8, 8),
        scale: (1.0, 1.0),
        flip: (false, false),
        angle: 300,
    };
    let paint = blit::Paint {
        opacity: 255,
        color: [100; 3],
        tint: [0; 3],
        blend: BlendMode::Normal,
        pma: Pma::Off,
        centre: false,
    };
    let mut frame = FrameBuffer::new(16, 16);
    frame.clear(Color::rgb(0, 0, 255));
    let before = frame.clone();
    // The right cell has no content.
    blit::draw_rotated(&mut frame, &sheet, Rect::new(4, 0, 4, 4), rotation, paint);
    assert_eq!(frame, before);
    // The left cell does.
    blit::draw_rotated(&mut frame, &sheet, Rect::new(0, 0, 4, 4), rotation, paint);
    assert_ne!(frame, before);
}

#[test]
fn source_columns_walk_matches_the_division_for_every_box() {
    for w in 1..=40_u32 {
        for src_w in 1..=40_u32 {
            for (flip, centre) in [(false, false), (true, false), (false, true), (true, true)] {
                for first in [0_usize, 1, 5, 17] {
                    if first >= w as usize {
                        continue;
                    }
                    let len = (w as usize - first).min(64);
                    let walked: Vec<usize> =
                        blit::SourceColumns::new(first, (w, src_w, 7), (flip, centre))
                            .take(len)
                            .collect();
                    let expected: Vec<usize> = (first..first + len)
                        .map(|col| {
                            let col = if flip { w as usize - 1 - col } else { col };
                            7 + usize::try_from(blit::centre_index(col as u64, src_w, w, centre))
                                .unwrap()
                        })
                        .collect();
                    assert_eq!(
                        walked, expected,
                        "w {w} src {src_w} flip {flip} centre {centre} from {first}"
                    );
                }
            }
        }
    }
}

/// A texture whose rows have transparent ends and empty rows, with some feathered pixels.
fn ragged_texture(w: u32, h: u32) -> Texture {
    let pixels = (0..h)
        .flat_map(|y| (0..w).map(move |x| (x, y)))
        .map(|(x, y)| {
            let (lo, hi) = match y % 5 {
                0 => (0, 0),
                1 => (w / 3, w - w / 4),
                2 => (0, w),
                3 => (w - 1, w),
                _ => (2, 3),
            };
            if x < lo || x >= hi {
                Color::TRANSPARENT
            } else if (x + 2 * y) % 4 == 0 {
                Color::rgba(180, 40, 90, 110)
            } else {
                Color::rgb(
                    u8::try_from(x * 7 % 256).unwrap(),
                    90,
                    u8::try_from(y * 11 % 256).unwrap(),
                )
            }
        })
        .collect();
    Texture::from_rgba(w, h, pixels).unwrap()
}

#[test]
fn scaled_draws_of_a_ragged_texture_equal_the_per_pixel_mapping() {
    let texture = ragged_texture(11, 10);
    let backdrop = varied_backdrop(40, 30);
    let srcs = [Rect::new(0, 0, 11, 10), Rect::new(2, 1, 7, 6)];
    for paint in every_paint() {
        let prepared = PreparedPaint::from_paint(paint);
        for src in srcs {
            for size in [(11, 10), (22, 20), (17, 13), (5, 4)] {
                for flip in [(false, false), (true, false), (false, true), (true, true)] {
                    for at in [(3, 2), (-4, -3), (30, 24)] {
                        let size = if src.width == 11 {
                            size
                        } else {
                            (size.0 / 2 + 3, size.1 / 2 + 2)
                        };
                        let mut fast = backdrop.clone();
                        draw_scaled_flipped(&mut fast, &texture, src, at, size, paint, flip);
                        let mut slow = backdrop.clone();
                        if paint.opacity != 0 {
                            for dy in 0..30_i32 {
                                for dx in 0..40_i32 {
                                    let (col, row) = (i64::from(dx - at.0), i64::from(dy - at.1));
                                    if col < 0
                                        || row < 0
                                        || col >= i64::from(size.0)
                                        || row >= i64::from(size.1)
                                    {
                                        continue;
                                    }
                                    let col = if flip.0 {
                                        i64::from(size.0) - 1 - col
                                    } else {
                                        col
                                    };
                                    let row = if flip.1 {
                                        i64::from(size.1) - 1 - row
                                    } else {
                                        row
                                    };
                                    let sx = src.x
                                        + u32::try_from(blit::centre_index(
                                            col.unsigned_abs(),
                                            src.width,
                                            size.0,
                                            prepared.centre,
                                        ))
                                        .unwrap();
                                    let sy = src.y
                                        + u32::try_from(blit::centre_index(
                                            row.unsigned_abs(),
                                            src.height,
                                            size.1,
                                            prepared.centre,
                                        ))
                                        .unwrap();
                                    let dp =
                                        &mut slow.pixels[usize::try_from(dy * 40 + dx).unwrap()];
                                    prepared.blend_pixel(texture.get_pixel(sx, sy), dp);
                                }
                            }
                        }
                        assert_eq!(fast, slow, "{paint:?} {src:?} {size:?} {flip:?} {at:?}");
                    }
                }
            }
        }
    }
}

/// A 2 x 1 black and white picture at 200 % on a 4 x 2 frame, drawn through a layer with the
/// given filter, as its red channel row.
fn stretched_row(bilinear: bool) -> Vec<u8> {
    stretched_layer(bilinear, false).0
}

/// [`stretched_row`] with the picture shown while the next-picture-nearest setting was
/// `nearest`, plus the filters of the quads the same layer emits for the GPU.
fn stretched_layer(bilinear: bool, nearest: bool) -> (Vec<u8>, Vec<crate::gpu::Filter>) {
    let pixels = vec![Color::rgb(0, 0, 0), Color::rgb(255, 255, 255)];
    let images = textures(&[("bw.png", Texture::from_rgba(2, 1, pixels).unwrap())]);
    let mut pictures = Pictures::new();
    pictures.set_next_picture_nearest(nearest);
    let change = PictureChange {
        zoom_width: Some(200),
        zoom_height: Some(200),
        ..at(0, 0)
    };
    show(&mut pictures, 1, file("bw.png"), change);
    let layer = PictureLayer {
        fonts: &bitmap(),
        pictures: &pictures,
        textures: &images,
        images: &HashMap::new(),
        scroll: (0, 0),
        origin: (0, 0),
        scale: 1,
        order: PictureOrder::default(),
        bilinear,
        bilinear_cache: None,
        filtered: None,
        text_cache: None,
        mask: None,
        attached: None,
        pattern_last_cell: true,
        picture_box: PictureBox::default(),
        pma_textures: false,
        centre_sampling: false,
    };
    let mut fb = FrameBuffer::new(4, 2);
    let mut list = crate::gpu::DrawList::new(Color::BLACK);
    let mut keys = |_: &str, texture: &Texture| crate::gpu::TextureKey::of_texture(texture);
    for slot in PictureSlot::VER2_STACK {
        layer.draw(&mut fb, slot);
        layer.gpu_quads(&mut list, slot, (4, 2), &mut keys);
    }
    let row = (0..4).map(|x| fb.get_pixel(x, 0).unwrap().r).collect();
    let filters = list
        .commands()
        .iter()
        .filter_map(|command| match command {
            crate::gpu::Command::Quad(quad) => Some(quad.filter),
            _ => None,
        })
        .collect();
    (row, filters)
}

#[test]
fn a_bilinear_layer_smooths_stretched_pictures_and_nearest_stays_exact() {
    assert_eq!(stretched_row(false), [0, 0, 255, 255]);
    assert_eq!(stretched_row(true), [0, 64, 191, 255]);
}

#[test]
fn a_nearest_scaling_picture_stays_nearest_on_a_bilinear_layer() {
    use crate::gpu::Filter;
    let (row, filters) = stretched_layer(true, true);
    assert_eq!(row, [0, 0, 255, 255]);
    assert_eq!(filters, [Filter::Nearest]);
    assert_eq!((row, filters), stretched_layer(false, false));
    // Without the flag the same layer smooths, on the CPU and in the quad.
    let (row, filters) = stretched_layer(true, false);
    assert_eq!(row, [0, 64, 191, 255]);
    assert_eq!(filters, [Filter::Bilinear]);
}

/// A `width` x `height` texture of varied colors and alphas: a transparent left margin, a
/// translucent column, an opaque block, a hole and a ragged bottom, so every row span differs.
fn patterned(width: u32, height: u32) -> Texture {
    let mut pixels = Vec::new();
    for y in 0..height {
        for x in 0..width {
            let (u, v) = (u64::from(x), u64::from(y));
            let hash = |salt: u64| u8::try_from((u * 37 + v * 91 + salt * 53 + u * v * 7) % 256);
            let alpha = match (x, y) {
                (0, _) => 0,
                (_, 0) => 0,
                (1, _) => 90,
                (x, y) if x > width / 2 && y > height / 2 && x + 1 < width => 255,
                (x, y) if (x + y) % 5 == 0 => 0,
                (x, y) if (x * 3 + y) % 7 == 0 => 160,
                _ => 255,
            };
            pixels.push(Color::rgba(
                hash(1).unwrap(),
                hash(2).unwrap(),
                hash(3).unwrap(),
                if y + 2 > height && x % 3 == 0 {
                    0
                } else {
                    alpha
                },
            ));
        }
    }
    Texture::from_rgba(width, height, pixels).unwrap()
}

fn backdrop(width: u32, height: u32) -> FrameBuffer {
    let mut fb = FrameBuffer::new(width, height);
    for (i, pixel) in fb.pixels.iter_mut().enumerate() {
        let i = u32::try_from(i).unwrap();
        *pixel = Color::rgb(
            u8::try_from(i * 7 % 256).unwrap(),
            u8::try_from(i * 13 % 256).unwrap(),
            u8::try_from(i * 29 % 256).unwrap(),
        );
    }
    fb
}

fn plain_paint() -> Paint {
    Paint {
        opacity: u8::MAX,
        color: [FULL_PERCENT; 3],
        tint: [0; 3],
        blend: BlendMode::Normal,
        pma: Pma::Off,
        centre: false,
    }
}

/// Draws `src` of `texture` with `draw_scaled_bilinear` and, as the reference, through
/// `Texture::resampled_bilinear` drawn 1:1, and requires identical frames.
fn assert_bilinear_parity(
    texture: &Texture,
    src: Rect,
    at: (i32, i32),
    size: (u32, u32),
    paint: Paint,
    flip: (bool, bool),
    frame: (u32, u32),
) {
    let mut fast = backdrop(frame.0, frame.1);
    draw_scaled_bilinear(&mut fast, texture, src, at, size, paint, flip);
    let mut reference = backdrop(frame.0, frame.1);
    let resampled = texture.resampled_bilinear(src, size, flip);
    let whole = Rect::new(0, 0, size.0, size.1);
    draw_scaled_flipped(
        &mut reference,
        &resampled,
        whole,
        at,
        size,
        paint,
        (false, false),
    );
    assert!(
        fast.pixels == reference.pixels,
        "bilinear draw differs: src {src:?} at {at:?} size {size:?} flip {flip:?} paint {paint:?}"
    );
}

const FLIPS: [(bool, bool); 4] = [(false, false), (true, false), (false, true), (true, true)];

#[test]
fn a_direct_bilinear_draw_equals_resampling_then_drawing_for_every_flip_and_clip() {
    let texture = patterned(13, 11);
    let whole = Rect::new(0, 0, 13, 11);
    for flip in FLIPS {
        for size in [(26, 22), (7, 5), (40, 9), (13, 30), (31, 31), (1, 1)] {
            // Inside the frame, hanging off each edge, and wholly outside.
            for at in [(0, 0), (-9, -7), (14, 10), (-100, 3), (5, 200), (-3, 12)] {
                assert_bilinear_parity(&texture, whole, at, size, plain_paint(), flip, (32, 24));
            }
        }
    }
}

#[test]
fn a_direct_bilinear_draw_equals_the_reference_for_sub_cells_and_overreaching_sources() {
    let texture = patterned(16, 12);
    let cells = [
        Rect::new(4, 3, 8, 6),
        Rect::new(0, 0, 4, 4),
        Rect::new(12, 8, 4, 4),
        Rect::new(1, 1, 1, 1),
        Rect::new(0, 0, 3, 12),
        // Reaching past the texture: the pixels there read transparent.
        Rect::new(10, 6, 12, 10),
        Rect::new(20, 0, 4, 4),
    ];
    for flip in FLIPS {
        for cell in cells {
            for size in [(17, 9), (3, 3), (24, 30)] {
                for at in [(2, 2), (-5, -4), (20, 15)] {
                    assert_bilinear_parity(&texture, cell, at, size, plain_paint(), flip, (32, 24));
                }
            }
        }
    }
}

#[test]
fn a_direct_bilinear_draw_equals_the_reference_for_every_paint() {
    let texture = patterned(12, 10);
    let whole = Rect::new(0, 0, 12, 10);
    let paints = [
        plain_paint(),
        Paint {
            opacity: 120,
            ..plain_paint()
        },
        Paint {
            blend: BlendMode::Add,
            ..plain_paint()
        },
        Paint {
            blend: BlendMode::Subtract,
            ..plain_paint()
        },
        Paint {
            blend: BlendMode::Multiply,
            ..plain_paint()
        },
        Paint {
            opacity: 77,
            blend: BlendMode::Add,
            ..plain_paint()
        },
        Paint {
            opacity: 200,
            blend: BlendMode::Multiply,
            ..plain_paint()
        },
        Paint {
            color: [50, 120, 100],
            tint: [10, -20, 0],
            ..plain_paint()
        },
        Paint {
            opacity: 99,
            color: [200, 100, 30],
            tint: [0, 30, 60],
            blend: BlendMode::Subtract,
            pma: Pma::Off,
            centre: false,
        },
    ];
    for paint in paints {
        for flip in FLIPS {
            assert_bilinear_parity(&texture, whole, (-3, 2), (25, 18), paint, flip, (24, 24));
        }
    }
}

#[test]
fn a_direct_bilinear_draw_equals_the_reference_for_transparent_textures() {
    let clear = solid(6, 6, Color::TRANSPARENT);
    let mut hole = patterned(9, 9);
    // One lone visible pixel: nearly every destination pixel is skipped.
    hole.pixels.fill(Color::TRANSPARENT);
    hole.pixels[4 * 9 + 6] = Color::rgba(200, 40, 90, 180);
    hole.refresh_content_bounds();
    for flip in FLIPS {
        assert_bilinear_parity(
            &clear,
            Rect::new(0, 0, 6, 6),
            (1, 1),
            (11, 11),
            plain_paint(),
            flip,
            (16, 16),
        );
        assert_bilinear_parity(
            &hole,
            Rect::new(0, 0, 9, 9),
            (-2, -2),
            (20, 14),
            plain_paint(),
            flip,
            (16, 16),
        );
    }
}

#[test]
fn a_bilinear_layer_leaves_the_frame_the_resampled_reference_would() {
    // Through the layer: a stretched, tinted, half-opaque picture, against the reference.
    let texture = patterned(10, 8);
    let images = textures(&[("p.png", texture.clone())]);
    let mut pictures = Pictures::new();
    let change = PictureChange {
        zoom_width: Some(-250),
        zoom_height: Some(170),
        opacity: Some(150),
        ..at(12, 6)
    };
    show(&mut pictures, 1, file("p.png"), change);
    let layer = PictureLayer {
        fonts: &bitmap(),
        pictures: &pictures,
        textures: &images,
        images: &HashMap::new(),
        scroll: (0, 0),
        origin: (0, 0),
        scale: 1,
        order: PictureOrder::default(),
        bilinear: true,
        bilinear_cache: None,
        filtered: None,
        text_cache: None,
        mask: None,
        attached: None,
        pattern_last_cell: true,
        picture_box: PictureBox::default(),
        pma_textures: false,
        centre_sampling: false,
    };
    let mut drawn = backdrop(40, 24);
    for slot in PictureSlot::VER2_STACK {
        layer.draw(&mut drawn, slot);
    }
    // Something was drawn, and it is not the untouched backdrop.
    assert!(drawn.pixels != backdrop(40, 24).pixels);
}

#[test]
fn the_division_free_opacity_scale_equals_the_rounded_division() {
    for alpha in 0..=u8::MAX {
        for opacity in 0..=u8::MAX {
            let expected = (u32::from(alpha) * u32::from(opacity) + 127) / 255;
            let got = crate::texture::with_opacity(Color::rgba(1, 2, 3, alpha), opacity);
            assert_eq!(
                u32::from(got.a),
                expected,
                "alpha {alpha} opacity {opacity}"
            );
            assert_eq!((got.r, got.g, got.b), (1, 2, 3));
        }
    }
}

#[test]
fn the_32_bit_bilinear_mix_equals_the_64_bit_definition() {
    /// The mix as first written: every sum in `u64`, always divided.
    fn reference(taps: [Color; 4], (wx, wy): (u32, u32)) -> Color {
        if taps.iter().all(|&tap| tap == taps[0]) {
            return taps[0];
        }
        let weights = [
            (256 - wx) * (256 - wy),
            wx * (256 - wy),
            (256 - wx) * wy,
            wx * wy,
        ];
        let mut alpha_sum = 0u64;
        let mut channels = [0u64; 3];
        for (tap, weight) in taps.iter().zip(weights) {
            let weighted = u64::from(weight) * u64::from(tap.a);
            alpha_sum += weighted;
            channels[0] += weighted * u64::from(tap.r);
            channels[1] += weighted * u64::from(tap.g);
            channels[2] += weighted * u64::from(tap.b);
        }
        if alpha_sum == 0 {
            return Color::TRANSPARENT;
        }
        let channel = |sum: u64| u8::try_from((sum + alpha_sum / 2) / alpha_sum).unwrap_or(u8::MAX);
        Color {
            r: channel(channels[0]),
            g: channel(channels[1]),
            b: channel(channels[2]),
            a: u8::try_from((alpha_sum + 32768) / 65536).unwrap_or(u8::MAX),
        }
    }
    // A deterministic spread of colors, alphas (including equal and zero ones) and weights.
    let mut state = 0x2545_F491_4F6C_DD1Du64;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let alphas = [0u8, 1, 2, 127, 128, 254, 255];
    for round in 0..200_000u32 {
        let mut tap = || {
            let bits = next();
            let alpha = if bits & 0x0F00 == 0 {
                alphas[(bits >> 20) as usize % alphas.len()]
            } else {
                u8::try_from((bits >> 32) & 0xFF).unwrap_or(0)
            };
            let byte = |shift: u32| u8::try_from((bits >> shift) & 0xFF).unwrap_or(0);
            Color::rgba(byte(0), byte(8), byte(16), alpha)
        };
        let mut taps = [tap(), tap(), tap(), tap()];
        if round % 4 == 0 {
            // Equal alphas take the division-free path.
            let alpha = taps[0].a;
            for t in &mut taps {
                t.a = alpha;
            }
        }
        let weights = (
            u32::try_from(next() % 257).unwrap(),
            u32::try_from(next() % 257).unwrap(),
        );
        assert_eq!(
            crate::texture::mix_bilinear(taps, weights),
            reference(taps, weights),
            "taps {taps:?} weights {weights:?}"
        );
    }
    // The extremes: all weight on one tap of maximal alpha, and the corners of the weight square.
    let white = Color::rgba(255, 255, 255, 255);
    let faint = Color::rgba(255, 0, 255, 1);
    for weights in [(0, 0), (256, 0), (0, 256), (256, 256), (128, 128)] {
        let taps = [white, faint, white, faint];
        assert_eq!(
            crate::texture::mix_bilinear(taps, weights),
            reference(taps, weights)
        );
    }
}

#[test]
fn the_division_free_div_255_equals_the_division_for_every_byte_product() {
    for src in 0..=255u32 {
        for alpha in 0..=255u32 {
            let x = src * alpha;
            assert_eq!(div_255(x), x / 255, "src {src} alpha {alpha}");
            assert_eq!((x + 1 + (x >> 8)) >> 8, x / 255, "src {src} alpha {alpha}");
        }
    }
}

#[test]
fn the_non_normal_blends_keep_their_division_based_definition() {
    // The blend as first written, with `/ 255` divisions.
    fn reference(color: Color, dst: Color, blend: BlendMode) -> Color {
        let alpha = u32::from(color.a);
        let weighted = |src: u8| u32::from(src) * alpha / 255;
        let mix = |under: u8, src: u8| {
            let under = u32::from(under);
            let value = match (color.a, blend) {
                (255, BlendMode::Add) => under + u32::from(src),
                (255, BlendMode::Subtract) => under.saturating_sub(u32::from(src)),
                (255, BlendMode::Multiply) => under * u32::from(src) / 255,
                (_, BlendMode::Add) => under + weighted(src),
                (_, BlendMode::Subtract) => under.saturating_sub(weighted(src)),
                (_, BlendMode::Multiply) => under * (255 - alpha + weighted(src)) / 255,
                (_, BlendMode::Normal) => under,
            };
            u8::try_from(value.min(255)).unwrap()
        };
        Color {
            r: mix(dst.r, color.r),
            g: mix(dst.g, color.g),
            b: mix(dst.b, color.b),
            a: dst.a,
        }
    }
    for blend in [BlendMode::Add, BlendMode::Subtract, BlendMode::Multiply] {
        for alpha in (1..=255u8).step_by(3).chain([254, 255]) {
            for src in (0..=255u8).step_by(5).chain([255]) {
                for dst in (0..=255u8).step_by(7).chain([255]) {
                    let color = Color::rgba(src, 255 - src, src / 2, alpha);
                    let under = Color::rgba(dst, dst / 3, 255 - dst, 255);
                    let mut got = under;
                    blend_non_normal(color, &mut got, blend);
                    assert_eq!(got, reference(color, under, blend), "{blend:?} {color:?}");
                }
            }
        }
    }
}

#[test]
fn a_cached_stretch_draws_the_frame_the_direct_bilinear_draw_does() {
    let images = textures(&[("p.png", patterned(10, 8))]);
    let mut pictures = Pictures::new();
    let change = PictureChange {
        zoom_width: Some(-250),
        zoom_height: Some(170),
        opacity: Some(150),
        ..at(12, 6)
    };
    show(&mut pictures, 1, file("p.png"), change);
    let cache = RefCell::new(BilinearCache::default());
    let (fonts, inline_images) = (bitmap(), HashMap::new());
    let layer = |bilinear_cache| PictureLayer {
        fonts: &fonts,
        pictures: &pictures,
        textures: &images,
        images: &inline_images,
        scroll: (0, 0),
        origin: (0, 0),
        scale: 1,
        order: PictureOrder::default(),
        bilinear: true,
        bilinear_cache,
        filtered: None,
        text_cache: None,
        mask: None,
        attached: None,
        pattern_last_cell: true,
        picture_box: PictureBox::default(),
        pma_textures: false,
        centre_sampling: false,
    };
    let frame = |layer: PictureLayer| {
        let mut drawn = backdrop(40, 24);
        for slot in PictureSlot::VER2_STACK {
            layer.draw(&mut drawn, slot);
        }
        drawn
    };
    let direct = frame(layer(None));
    assert!(direct.pixels != backdrop(40, 24).pixels);
    // The early frames only count the stretch and draw it directly; the frame that makes
    // `BUILD_AFTER_REQUESTS` builds it and draws it from the cache, and the later ones hit.
    for round in 0..BUILD_AFTER_REQUESTS + 2 {
        assert_eq!(frame(layer(Some(&cache))), direct, "frame {round}");
        let cached = usize::from(round + 1 >= BUILD_AFTER_REQUESTS);
        assert_eq!(cache.borrow().len(), cached, "frame {round}");
    }
}

/// "II" as a text picture typed at 30 characters a second, `ticks` frames after it was shown,
/// drawn at `scale` on a black 60 x 40 frame.
fn typed_text(ticks: u32, scale: u32) -> FrameBuffer {
    use wolf_core::message::Typewriter;
    let mut pictures = Pictures::new();
    pictures.set_text_typewriter(Typewriter {
        speed: 30,
        ..Typewriter::default()
    });
    show(
        &mut pictures,
        1,
        PictureSource::Text(expand("II", |_, _| None)),
        at(0, 0),
    );
    for _ in 0..ticks {
        pictures.tick();
    }
    let mut fb = FrameBuffer::new(60, 40);
    fb.clear(Color::BLACK);
    render_pictures_scaled(
        &mut fb,
        &bitmap(),
        &pictures,
        &HashMap::new(),
        &HashMap::new(),
        (0, 0),
        scale,
    );
    fb
}

fn lit_columns(fb: &FrameBuffer) -> (u32, u32) {
    let (left, _, right, _) = drawn_box(fb);
    (left, right)
}

#[test]
fn a_text_picture_draws_only_the_characters_its_typewriter_has_shown() {
    let nothing = typed_text(0, 1);
    let first = typed_text(1, 1);
    let both = typed_text(2, 1);
    // Nothing is lit before the first character, one glyph after one frame, two after two.
    assert_eq!(nothing, {
        let mut fb = FrameBuffer::new(60, 40);
        fb.clear(Color::BLACK);
        fb
    });
    assert_ne!(first, both);
    let (_, first_right) = lit_columns(&first);
    let (_, both_right) = lit_columns(&both);
    assert!(first_right < both_right, "{first_right} < {both_right}");
    // The finished text is the picture shown at once.
    assert_eq!(typed_text(9, 1), both);
    // The logical layer cuts the same way.
    let (_, first_right) = lit_columns(&typed_text(1, 2));
    let (_, both_right) = lit_columns(&typed_text(2, 2));
    assert!(first_right < both_right, "{first_right} < {both_right}");
}

#[test]
fn a_scaled_text_size_counts_a_border_in_screen_pixels() {
    // `\wE[n]` widens 8 glyphs by 8n logical pixels at 2x and by 16n at 1x
    //; at 1x the size is `text_size`'s.
    let fonts = vector_fonts(FontMode::Smooth);
    let width =
        |raw: &str, scale| text_size_scaled(&fonts, &expand(raw, |_, _| None), |_| None, scale).0;
    let plain_1x = text_size(&fonts, &expand("WWWWWWWW", |_, _| None), |_| None);
    assert_eq!(
        text_size_scaled(&fonts, &expand("WWWWWWWW", |_, _| None), |_| None, 1),
        plain_1x
    );
    for (scale, per_glyph) in [(1, 2), (2, 1)] {
        let plain = width("WWWWWWWW", scale);
        for n in [1, 3, 5] {
            assert_eq!(
                width(&format!("\\wE[{n}]WWWWWWWW"), scale),
                plain + 8 * per_glyph * n,
                "\\wE[{n}] at {scale}x"
            );
        }
    }
}

#[test]
fn a_scaled_text_size_truncates_an_odd_2x_box() {
    // Game.exe divides the 2x box by the scale and drops the remainder
    //: a 65 px wide box reads 32, not 33.
    let fonts = vector_fonts(FontMode::Smooth);
    let mut odd_widths = 0;
    for size in 8..24 {
        let text = expand(&format!("\\f[{size}]W"), |_, _| None);
        let laid_out = layout_with_images_scaled(&fonts, &text, |_| None, 2);
        let (width, height) = (laid_out.width, laid_out.height);
        odd_widths += width % 2;
        assert_eq!(
            text_size_scaled(&fonts, &text, |_| None, 2),
            (width / 2, height / 2),
            "\\f[{size}]: a {width} x {height} box at 2x"
        );
    }
    assert!(odd_widths > 0, "no odd width to truncate");
}

/// A font engine with the synthetic vector font, base size 12, in `mode`.
fn vector_fonts(mode: FontMode) -> FontEngine {
    let mut fonts = FontEngine::new().with_base_size(12);
    fonts
        .load_font_bytes(0, &crate::test_support::synthetic_font("Test Sans"))
        .unwrap();
    fonts.set_font_mode(mode);
    fonts.set_shadow_variable(1);
    fonts
}

/// Picture 1 showing `raw` with `change`, drawn on a backdrop at `scale` through `cache`.
fn text_frame(
    (fonts, icons): (&FontEngine, &InlineImages),
    pictures: &Pictures,
    scale: u32,
    cache: Option<&RefCell<TextPictureCache>>,
) -> FrameBuffer {
    let textures = HashMap::new();
    let layer = PictureLayer {
        fonts,
        pictures,
        textures: &textures,
        images: icons,
        scroll: (0, 0),
        origin: (0, 0),
        scale,
        order: PictureOrder::default(),
        bilinear: false,
        bilinear_cache: None,
        filtered: None,
        text_cache: cache,
        mask: None,
        attached: None,
        pattern_last_cell: true,
        picture_box: PictureBox::default(),
        pma_textures: false,
        centre_sampling: false,
    };
    let mut drawn = backdrop(96 * scale, 48 * scale);
    for slot in PictureSlot::VER2_STACK {
        layer.draw(&mut drawn, slot);
    }
    if let Some(cache) = cache {
        cache.borrow_mut().end_frame();
    }
    drawn
}

#[test]
fn cached_text_pictures_draw_the_pixels_of_uncached_ones() {
    // Plain, zoomed, turned and typed text pictures, on the surface and on the retro
    // logical layer: the frame that builds an entry and the frames drawn from it match a
    // frame laid out and drawn anew.
    let looks = [
        PictureChange::default(),
        PictureChange {
            zoom_width: Some(150),
            zoom_height: Some(80),
            ..PictureChange::default()
        },
        PictureChange {
            angle: Some(450),
            ..PictureChange::default()
        },
    ];
    let raw = "\\E\\wE[2]\\cE[1]Ab\\i[2]\nc\\r[x,y]";
    let icons = HashMap::from([(InlineImage::Icon(2), solid(4, 4, Color::RED))]);
    for (mode, scale) in [
        (FontMode::Smooth, 1),
        (FontMode::Smooth, 2),
        (FontMode::Retro, 2),
    ] {
        let fonts = vector_fonts(mode);
        for look in &looks {
            let mut pictures = Pictures::new();
            let change = PictureChange {
                x: Some(20),
                y: Some(10),
                anchor: Some(Anchor::Center),
                ..look.clone()
            };
            show(
                &mut pictures,
                1,
                PictureSource::Text(expand(raw, |_, _| None)),
                change,
            );
            let direct = text_frame((&fonts, &icons), &pictures, scale, None);
            assert_ne!(
                direct,
                backdrop(96 * scale, 48 * scale),
                "{mode:?} {look:?}"
            );
            let cache = RefCell::new(TextPictureCache::new());
            for round in 0..3 {
                let cached = text_frame((&fonts, &icons), &pictures, scale, Some(&cache));
                assert!(
                    cached == direct,
                    "{mode:?} x{scale} {look:?}, frame {round}"
                );
                assert_eq!(cache.borrow().len(), 1);
            }
        }
    }
}

#[test]
fn a_kept_text_picture_follows_its_text_fonts_icons_and_erasure() {
    let mut fonts = vector_fonts(FontMode::Smooth);
    let mut icons = HashMap::new();
    let mut pictures = Pictures::new();
    let rotated = |raw: &str| {
        (
            PictureSource::Text(expand(raw, |_, _| None)),
            PictureChange {
                angle: Some(300),
                ..at(30, 20)
            },
        )
    };
    let (source, change) = rotated("Ab\\i[2]");
    show(&mut pictures, 1, source, change);
    let cache = RefCell::new(TextPictureCache::new());
    let check = |fonts: &FontEngine, icons: &InlineImages, pictures: &Pictures, what: &str| {
        let direct = text_frame((fonts, icons), pictures, 1, None);
        let cached = text_frame((fonts, icons), pictures, 1, Some(&cache));
        assert!(cached == direct, "{what}");
    };
    check(&fonts, &icons, &pictures, "first frame");
    // The icon loads: the layout makes room for it.
    icons.insert(InlineImage::Icon(2), solid(6, 6, Color::BLUE));
    check(&fonts, &icons, &pictures, "icon loaded");
    // Another text under the same ID.
    let (source, change) = rotated("Zz");
    show(&mut pictures, 1, source, change);
    check(&fonts, &icons, &pictures, "new text");
    // The fonts' shadow and thickness change.
    fonts.set_shadow_variable(3);
    check(&fonts, &icons, &pictures, "shadow");
    fonts.set_thickness_variable(9);
    check(&fonts, &icons, &pictures, "thickness");
    // Erased: the entry goes with the frame that no longer draws it.
    pictures.apply(PictureCommand {
        ids: (1, 1),
        delay: 0,
        action: PictureAction::Erase { duration: 0 },
    });
    check(&fonts, &icons, &pictures, "erased");
    assert!(cache.borrow().is_empty());
}

#[test]
fn mixed_z_orders_draw_by_z_order_then_id_without_a_list() {
    // The scratch order list sorts (z_order, id) pairs; a later call reuses it.
    let red = solid(4, 4, Color::RED);
    let blue = solid(4, 4, Color::BLUE);
    let images = textures(&[("r.png", red), ("b.png", blue)]);
    let mut pictures = Pictures::new();
    show(&mut pictures, 1, file("r.png"), at(0, 0));
    show(&mut pictures, 2, file("b.png"), at(0, 0));
    effect(&mut pictures, 2, PictureEffect::ZOrder(-1));
    for _ in 0..2 {
        let mut fb = FrameBuffer::new(4, 4);
        render_pictures(
            &mut fb,
            &bitmap(),
            &pictures,
            &images,
            &HashMap::new(),
            (0, 0),
        );
        assert_eq!(
            fb.get_pixel(0, 0),
            Some(Color::RED),
            "picture 2 is under picture 1"
        );
    }
}

mod gpu_bakes {
    use super::*;
    use crate::gpu::{Command, DrawList, Quad, Shape as GpuShape, TextureKey};
    use pretty_assertions::assert_eq;

    const FRAME: (u32, u32) = (120, 90);

    /// What a layer borrows besides its pictures.
    struct Scene {
        fonts: FontEngine,
        textures: HashMap<String, Texture>,
        images: InlineImages,
    }

    impl Scene {
        fn new() -> Self {
            Self {
                fonts: bitmap(),
                textures: HashMap::new(),
                images: InlineImages::new(),
            }
        }

        fn layer<'a>(
            &'a self,
            pictures: &'a Pictures,
            scroll: (i32, i32),
            origin: (i32, i32),
        ) -> PictureLayer<'a> {
            PictureLayer {
                fonts: &self.fonts,
                pictures,
                textures: &self.textures,
                images: &self.images,
                scroll,
                origin,
                scale: 1,
                order: PictureOrder::default(),
                bilinear: false,
                bilinear_cache: None,
                filtered: None,
                text_cache: None,
                mask: None,
                attached: None,
                pattern_last_cell: true,
                picture_box: PictureBox::default(),
                pma_textures: false,
                centre_sampling: false,
            }
        }
    }

    fn text_at(x: i32, y: i32, link_to_scroll: bool, zoom: Option<i32>) -> Pictures {
        let mut pictures = Pictures::new();
        let change = PictureChange {
            link_to_scroll,
            ..at(x, y)
        };
        let source = PictureSource::Text(expand("Wolf", |_, _| None));
        show(&mut pictures, 1, source, change);
        if let Some(percent) = zoom {
            // A command 290 zoom about a screen point, applied at once.
            let zoom = PictureEffect::Zoom {
                x: 60,
                y: 45,
                percent,
                duration: 0,
            };
            effect(&mut pictures, 1, zoom);
        }
        pictures
    }

    /// The quads the bakes of `pictures` give for a layer placed by `scroll` and `origin`, after
    /// `prepare`: the axis boxes' top-left corners.
    fn baked_places(
        bakes: &mut PictureBakes,
        pictures: &Pictures,
        scroll: (i32, i32),
        origin: (i32, i32),
    ) -> Vec<(i32, i32)> {
        let scene = Scene::new();
        let layer = scene.layer(pictures, scroll, origin);
        let slot = PictureOrder::default().slot_of(1);
        bakes.prepare(&layer, slot, FRAME, 0);
        let mut list = DrawList::new(Color::BLACK);
        let mut keys = |_: &str, texture: &Texture| TextureKey::of_texture(texture);
        layer.gpu_quads_baked(&mut list, slot, FRAME, &mut keys, bakes);
        list.commands()
            .iter()
            .filter_map(|command| match command {
                Command::Quad(Quad {
                    shape: GpuShape::Axis { at, .. },
                    ..
                }) => Some(*at),
                _ => None,
            })
            .collect()
    }

    /// What a bake drawn afresh puts where.
    fn fresh_places(
        pictures: &Pictures,
        scroll: (i32, i32),
        origin: (i32, i32),
    ) -> Vec<(i32, i32)> {
        baked_places(&mut PictureBakes::new(), pictures, scroll, origin)
    }

    /// A 6x4 `<GRADY-111-999>` window of `color` percentages, `blend` and `opacity` at `(2, 2)`.
    fn gradient(color: [i32; 3], blend: BlendMode, opacity: i32) -> Pictures {
        let mut pictures = Pictures::new();
        let window = PictureSource::Window {
            file: "<GRADY-111-999>".to_owned(),
            width: 6,
            height: 4,
        };
        let change = PictureChange {
            color: Some(color),
            blend: Some(blend),
            opacity: Some(opacity),
            ..at(2, 2)
        };
        show(&mut pictures, 1, window, change);
        pictures
    }

    /// The baked GPU quads of `pictures` composited over black as the GPU blends them, and each
    /// quad's blend.
    fn composite_bakes(pictures: &Pictures) -> (FrameBuffer, Vec<BlendMode>) {
        composite_bakes_over(pictures, Color::BLACK)
    }

    /// [`composite_bakes`] over `ground`.
    fn composite_bakes_over(pictures: &Pictures, ground: Color) -> (FrameBuffer, Vec<BlendMode>) {
        let scene = Scene::new();
        let layer = scene.layer(pictures, (0, 0), (0, 0));
        let slot = PictureOrder::default().slot_of(1);
        let mut bakes = PictureBakes::new();
        bakes.prepare(&layer, slot, FRAME, 0);
        composite_of(&layer, &bakes, ground)
    }

    /// The quads of `bakes` composited over `ground`, cut at the frame's edges.
    fn composite_of(
        layer: &PictureLayer<'_>,
        bakes: &PictureBakes,
        ground: Color,
    ) -> (FrameBuffer, Vec<BlendMode>) {
        let slot = PictureOrder::default().slot_of(1);
        let mut list = DrawList::new(Color::BLACK);
        let mut keys = |_: &str, texture: &Texture| TextureKey::of_texture(texture);
        layer.gpu_quads_baked(&mut list, slot, FRAME, &mut keys, bakes);
        let mut frame = FrameBuffer::new(FRAME.0, FRAME.1);
        frame.clear(ground);
        let mut blends = Vec::new();
        for command in list.commands() {
            let Command::Quad(quad) = command else {
                continue;
            };
            let GpuShape::Axis { at, .. } = quad.shape else {
                panic!("a bake is an axis-aligned blit");
            };
            assert_eq!((quad.paint.bright, quad.paint.opacity), ([255; 3], 255));
            let source = list.texture_entry(quad.texture).unwrap().source;
            let crate::gpu::Source::Rgba { size, pixels } = source else {
                panic!("a bake is a color texture");
            };
            for (y, row) in (0..).zip(pixels.chunks(size.0 as usize)) {
                for (x, &texel) in (0..).zip(row) {
                    let (Some(x), Some(y)) = (
                        usize::try_from(at.0 + x)
                            .ok()
                            .filter(|&x| x < FRAME.0 as usize),
                        usize::try_from(at.1 + y)
                            .ok()
                            .filter(|&y| y < FRAME.1 as usize),
                    ) else {
                        continue;
                    };
                    let dst = &mut frame.pixels[y * FRAME.0 as usize + x];
                    if quad.paint.blend == BlendMode::Normal {
                        *dst = texel.blend_over(*dst);
                    } else if texel.a != 0 {
                        blend_non_normal(texel, dst, quad.paint.blend);
                    }
                }
            }
            blends.push(quad.paint.blend);
        }
        (frame, blends)
    }

    /// What the CPU draws of `pictures` over black.
    fn cpu_over_black(pictures: &Pictures) -> FrameBuffer {
        cpu_over(pictures, Color::BLACK)
    }

    /// What the CPU draws of `pictures` over `ground`.
    fn cpu_over(pictures: &Pictures, ground: Color) -> FrameBuffer {
        let scene = Scene::new();
        let mut frame = FrameBuffer::new(FRAME.0, FRAME.1);
        frame.clear(ground);
        render_pictures(
            &mut frame,
            &scene.fonts,
            pictures,
            &scene.textures,
            &scene.images,
            (0, 0),
        );
        frame
    }

    #[test]
    fn an_over_bright_multiplying_gradient_bake_adds_the_excess() {
        let pictures = gradient([108, 100, 103], BlendMode::Multiply, 255);
        let (baked, blends) = composite_bakes(&pictures);
        assert_eq!(blends, [BlendMode::Multiply, BlendMode::Add]);
        let cpu = cpu_over_black(&pictures);
        assert_eq!(baked.pixels, cpu.pixels);
        // The multiply of black stays black, so what shows is the excess alone: brightness
        // 275 / 255 / 262 adds the gradient at 20 / 0 / 7.
        let lit = baked.get_pixel(2, 5).unwrap();
        assert!(lit.r > lit.b && lit.b > 0 && lit.g == 0, "{lit:?}");
        // At most 255 brightness has no second layer.
        let plain = gradient([100, 100, 100], BlendMode::Multiply, 255);
        assert_eq!(composite_bakes(&plain).1, [BlendMode::Multiply]);
    }

    #[test]
    fn an_over_bright_translucent_normal_bake_matches_the_cpu() {
        let pictures = gradient([200, 200, 200], BlendMode::Normal, 128);
        let (baked, blends) = composite_bakes(&pictures);
        assert_eq!(blends, [BlendMode::Normal, BlendMode::Add]);
        assert_eq!(baked.pixels, cpu_over_black(&pictures).pixels);
    }

    #[test]
    fn a_blended_text_bake_matches_the_cpu() {
        for (color, blend, opacity) in [
            ([20, 80, 96], BlendMode::Multiply, 255),
            ([20, 80, 96], BlendMode::Add, 255),
            ([20, 80, 96], BlendMode::Subtract, 160),
            ([150, 100, 60], BlendMode::Multiply, 255),
            ([150, 100, 60], BlendMode::Normal, 128),
        ] {
            let mut pictures = Pictures::new();
            let text = expand("\\sh+\\r[I,I]II", |_, _| None);
            let change = PictureChange {
                color: Some(color),
                blend: Some(blend),
                opacity: Some(opacity),
                ..at(20, 20)
            };
            show(&mut pictures, 1, PictureSource::Text(text), change);
            let (baked, _) = composite_bakes_over(&pictures, PARCHMENT);
            let cpu = cpu_over(&pictures, PARCHMENT);
            assert_eq!(baked.pixels, cpu.pixels, "{color:?} {blend:?} {opacity}");
            assert!(cpu.pixels.iter().any(|&p| p != PARCHMENT), "{blend:?}");
        }
    }

    #[test]
    fn an_unlinked_bake_follows_the_origin_but_not_the_scroll() {
        let pictures = text_at(20, 20, false, None);
        let mut bakes = PictureBakes::new();
        let first = baked_places(&mut bakes, &pictures, (0, 0), (0, 0));
        assert_eq!((first.len(), bakes.draws()), (1, 1));
        let scrolled = baked_places(&mut bakes, &pictures, (7, 3), (0, 0));
        assert_eq!((scrolled, bakes.draws()), (first.clone(), 1));
        let moved = baked_places(&mut bakes, &pictures, (7, 3), (5, 2));
        assert_eq!(bakes.draws(), 1, "the origin only translates the bake");
        assert_eq!(moved, [(first[0].0 + 5, first[0].1 + 2)]);
        assert_eq!(moved, fresh_places(&pictures, (7, 3), (5, 2)));
    }

    #[test]
    fn a_scroll_linked_bake_is_shifted_by_the_scroll() {
        let pictures = text_at(30, 25, true, None);
        let mut bakes = PictureBakes::new();
        baked_places(&mut bakes, &pictures, (10, 10), (0, 0));
        let shifted = baked_places(&mut bakes, &pictures, (4, 13), (2, -1));
        assert_eq!(bakes.draws(), 1, "a translation is not drawn again");
        assert_eq!(shifted, fresh_places(&pictures, (4, 13), (2, -1)));
        // And back: the shifts compose from the bake's own state, not from the last frame.
        let back = baked_places(&mut bakes, &pictures, (10, 10), (0, 0));
        assert_eq!(bakes.draws(), 1);
        assert_eq!(back, fresh_places(&pictures, (10, 10), (0, 0)));
    }

    #[test]
    fn a_zoomed_scroll_linked_bake_is_shifted_as_the_cpu_places_it() {
        let pictures = text_at(55, 40, true, Some(200));
        let mut bakes = PictureBakes::new();
        baked_places(&mut bakes, &pictures, (0, 0), (0, 0));
        baked_places(&mut bakes, &pictures, (0, 0), (3, 3));
        // The zoom spreads the position from a centre, but the size does not depend on the
        // scroll: the pixels only move.
        let scrolled = baked_places(&mut bakes, &pictures, (6, 0), (3, 3));
        assert_eq!(bakes.draws(), 1);
        assert_eq!(scrolled, fresh_places(&pictures, (6, 0), (3, 3)));
    }

    #[test]
    fn a_bake_clipped_at_the_frame_is_drawn_again_when_it_moves() {
        // Cut by the left edge: the pixels a move to the right would reveal were not drawn.
        let clipped = text_at(-6, 20, false, None);
        let mut bakes = PictureBakes::new();
        baked_places(&mut bakes, &clipped, (0, 0), (0, 0));
        // Unmoved, the clipped bake still serves.
        baked_places(&mut bakes, &clipped, (0, 0), (0, 0));
        assert_eq!(bakes.draws(), 1);
        let moved = baked_places(&mut bakes, &clipped, (0, 0), (4, 0));
        assert_eq!(bakes.draws(), 2);
        assert_eq!(moved, fresh_places(&clipped, (0, 0), (4, 0)));
        // The same picture wholly inside the frame is only shifted.
        let inside = text_at(20, 20, false, None);
        let mut bakes = PictureBakes::new();
        baked_places(&mut bakes, &inside, (0, 0), (0, 0));
        baked_places(&mut bakes, &inside, (0, 0), (4, 0));
        assert_eq!(bakes.draws(), 1);
    }

    /// Slides `source` one pixel at a time across every edge of the frame, out and back in,
    /// with one set of bakes, and checks each step against the CPU.
    fn assert_slides_as_the_cpu_draws(
        scene: &Scene,
        source: &PictureSource,
        shape: &PictureChange,
    ) {
        let (width, height) = (FRAME.0.cast_signed(), FRAME.1.cast_signed());
        // From wholly inside to wholly outside each edge; the other axis stands inside.
        let paths: [Vec<(i32, i32)>; 4] = [
            (-90..=20).rev().map(|x| (x, 20)).collect(),
            (20..=width).map(|x| (x, 20)).collect(),
            (-70..=20).rev().map(|y| (20, y)).collect(),
            (20..=height).map(|y| (20, y)).collect(),
        ];
        let slot = PictureOrder::default().slot_of(1);
        for mut path in paths {
            // Each way, and each slide starting from a bake drawn where it starts.
            for _ in 0..2 {
                for start in (0..path.len()).step_by(7) {
                    let mut bakes = PictureBakes::new();
                    for &(x, y) in &path[start..] {
                        let mut pictures = Pictures::new();
                        let change = PictureChange {
                            x: Some(x),
                            y: Some(y),
                            ..shape.clone()
                        };
                        show(&mut pictures, 1, source.clone(), change);
                        let layer = scene.layer(&pictures, (0, 0), (0, 0));
                        bakes.prepare(&layer, slot, FRAME, 0);
                        let (baked, _) = composite_of(&layer, &bakes, Color::BLACK);
                        let mut cpu = FrameBuffer::new(FRAME.0, FRAME.1);
                        cpu.clear(Color::BLACK);
                        render_pictures(
                            &mut cpu,
                            &scene.fonts,
                            &pictures,
                            &scene.textures,
                            &scene.images,
                            (0, 0),
                        );
                        assert!(
                            baked.pixels == cpu.pixels,
                            "at ({x}, {y}), sliding from {:?}",
                            path[start]
                        );
                    }
                }
                path.reverse();
            }
        }
    }

    #[test]
    fn a_text_with_blanks_keeps_every_letter_as_it_slides_past_an_edge() {
        // A blank between two letters: the letter beyond an edge can be gone while what is
        // left stands clear of that edge.
        for text in ["I    I", "I\n\n\nI"] {
            let source = PictureSource::Text(expand(text, |_, _| None));
            let stretched = PictureChange {
                zoom_width: Some(170),
                zoom_height: Some(130),
                ..at(0, 0)
            };
            let turned = PictureChange {
                angle: Some(300),
                ..at(0, 0)
            };
            for shape in [at(0, 0), stretched, turned] {
                assert_slides_as_the_cpu_draws(&Scene::new(), &source, &shape);
            }
        }
    }

    #[test]
    fn a_window_with_a_see_through_skin_keeps_every_side_as_it_slides_past_an_edge() {
        // Only the corner pieces show: nothing joins the sides across the box.
        let mut scene = Scene::new();
        let corner = |i: u32| !(3..6).contains(&i);
        let pixels = (0..81)
            .map(|i| {
                if corner(i % 9) && corner(i / 9) {
                    Color::WHITE
                } else {
                    Color::TRANSPARENT
                }
            })
            .collect();
        let skin = Texture::from_rgba(9, 9, pixels).unwrap();
        scene.textures.insert("skin.png".to_owned(), skin);
        let source = PictureSource::Window {
            file: "skin.png".to_owned(),
            width: 40,
            height: 30,
        };
        assert_slides_as_the_cpu_draws(&scene, &source, &at(0, 0));
    }

    #[test]
    fn a_changed_picture_frame_or_epoch_is_drawn_again() {
        let scene = Scene::new();
        let pictures = text_at(20, 20, false, None);
        let layer = scene.layer(&pictures, (0, 0), (0, 0));
        let slot = PictureOrder::default().slot_of(1);
        let mut bakes = PictureBakes::new();
        bakes.prepare(&layer, slot, FRAME, 0);
        bakes.prepare(&layer, slot, FRAME, 0);
        assert_eq!(bakes.draws(), 1);
        bakes.prepare(&layer, slot, FRAME, 1);
        assert_eq!(bakes.draws(), 2, "a new epoch");
        bakes.prepare(&layer, slot, (FRAME.0 + 1, FRAME.1), 1);
        assert_eq!(bakes.draws(), 3, "a new frame size");
    }

    #[test]
    fn a_bake_serves_an_unchanged_picture_and_is_rebaked_when_it_changes() {
        let scene = Scene::new();
        let slot = PictureOrder::default().slot_of(1);
        let mut bakes = PictureBakes::new();
        let mut prepare = |pictures: &Pictures, draws: u64| {
            for _ in 0..2 {
                bakes.prepare(&scene.layer(pictures, (0, 0), (0, 0)), slot, FRAME, 0);
                assert_eq!(bakes.draws(), draws);
            }
        };
        prepare(&text_at(20, 20, false, None), 1);
        // A move only translates the pixels.
        prepare(&text_at(21, 20, false, None), 1);
        // The new state is the one kept: preparing it again is a hit.
        prepare(&text_at(21, 20, false, Some(200)), 2);
        prepare(&text_at(20, 20, false, None), 3);
    }

    /// The one quad `square_quad` gives for picture 1 of `pictures`, if any.
    fn square_quad_of(pictures: &Pictures, frame: (u32, u32)) -> Option<Quad> {
        let scene = Scene::new();
        let layer = scene.layer(pictures, (0, 0), (0, 0));
        let mut list = DrawList::new(Color::BLACK);
        assert!(layer.square_quad(&mut list, pictures.get(1).unwrap(), frame));
        list.commands().iter().find_map(|command| match command {
            Command::Quad(quad) => Some(*quad),
            Command::Effect(_) => None,
        })
    }

    fn square(width: i32, height: i32, change: PictureChange) -> Pictures {
        let mut pictures = Pictures::new();
        let source = PictureSource::Window {
            file: SQUARE.to_owned(),
            width,
            height,
        };
        show(&mut pictures, 1, source, change);
        pictures
    }

    /// Picture 1 of `pictures` drawn by the CPU alone on a transparent frame, cropped.
    fn cpu_square(pictures: &Pictures, frame: (u32, u32)) -> Option<crate::picture::CroppedLayer> {
        let scene = Scene::new();
        let layer = scene.layer(pictures, (0, 0), (0, 0));
        let mut fb = FrameBuffer::new(frame.0, frame.1);
        fb.clear(Color::TRANSPARENT);
        layer.draw(&mut fb, PictureOrder::default().slot_of(1));
        crate::picture::CroppedLayer::crop(&fb, None)
    }

    #[test]
    fn a_filled_square_quad_covers_the_pixels_the_cpu_fills() {
        let faded = PictureChange {
            opacity: Some(200),
            ..at(12, 9)
        };
        let anchored = PictureChange {
            anchor: Some(Anchor::BottomRight),
            ..at(60, 40)
        };
        let tinted = PictureChange {
            color: Some([50, 100, 100]),
            ..at(3, 4)
        };
        for change in [at(12, 9), faded, anchored, tinted] {
            let pictures = square(10, 6, change.clone());
            let quad = square_quad_of(&pictures, FRAME).expect("a quad");
            let cpu = cpu_square(&pictures, FRAME).expect("pixels");
            let GpuShape::Axis { at, size, flip } = quad.shape else {
                panic!("an axis quad");
            };
            assert_eq!(flip, (false, false));
            assert_eq!(at, cpu.at, "{change:?}");
            assert_eq!(size, (cpu.texture.width, cpu.texture.height), "{change:?}");
            assert_eq!(size, (10, 6));
            // The CPU's alpha is the picture's opacity, as the quad's paint.
            let opacity = change.opacity.unwrap_or(255);
            assert!(cpu.texture.pixels.iter().all(|p| i32::from(p.a) == opacity));
            assert_eq!(i32::from(quad.paint.opacity), opacity);
        }
    }

    #[test]
    fn a_filled_square_quad_is_the_whole_box_where_the_cpu_clips_it() {
        let pictures = square(30, 20, at(-10, -5));
        let quad = square_quad_of(&pictures, (16, 12)).expect("a quad");
        let cpu = cpu_square(&pictures, (16, 12)).expect("pixels");
        let GpuShape::Axis { at, size, .. } = quad.shape else {
            panic!("an axis quad");
        };
        assert_eq!((at, size), ((-10, -5), (30, 20)));
        // What the CPU kept is the box cut to the frame.
        assert_eq!(
            (cpu.at, cpu.texture.width, cpu.texture.height),
            ((0, 0), 16, 12)
        );
    }

    #[test]
    fn a_square_off_the_frame_or_transparent_has_no_quad_and_others_are_refused() {
        let off = square(10, 6, at(500, 9));
        assert!(square_quad_of(&off, FRAME).is_none());
        assert!(cpu_square(&off, FRAME).is_none());
        let clear = PictureChange {
            opacity: Some(0),
            ..at(12, 9)
        };
        let invisible = square(10, 6, clear);
        assert!(square_quad_of(&invisible, FRAME).is_none());
        assert!(cpu_square(&invisible, FRAME).is_none());
        // A frame, a gradient and text are not filled squares: `square_quad` leaves them.
        let scene = Scene::new();
        for source in [
            PictureSource::Window {
                file: "<SQUARE>FRAME".to_owned(),
                width: 10,
                height: 6,
            },
            PictureSource::Window {
                file: "<GRADX-999-000>".to_owned(),
                width: 10,
                height: 6,
            },
            PictureSource::Text(expand("Wolf", |_, _| None)),
        ] {
            let mut pictures = Pictures::new();
            show(&mut pictures, 1, source, at(12, 9));
            let layer = scene.layer(&pictures, (0, 0), (0, 0));
            let mut list = DrawList::new(Color::BLACK);
            assert!(!layer.square_quad(&mut list, pictures.get(1).unwrap(), FRAME));
            assert!(list.commands().is_empty());
        }
    }
}

/// A texture of noise whose first rows are transparent, so the row spans are exercised too.
fn noise_texture(width: u32, height: u32, seed: u32) -> Texture {
    let mut pixels = crate::parallel::noise_frame(width, height, seed).pixels;
    for pixel in pixels.iter_mut().take(width as usize * 3) {
        pixel.a = 0;
    }
    Texture::from_rgba(width, height, pixels).unwrap()
}

/// The paints the parallel passes are compared under: a tinted normal blit and an additive one.
fn parity_paints() -> [Paint; 2] {
    let base = Paint {
        opacity: 200,
        color: [100, 80, 120],
        tint: [10, 0, 5],
        blend: BlendMode::Normal,
        pma: Pma::Off,
        centre: false,
    };
    [
        base,
        Paint {
            blend: BlendMode::Add,
            ..base
        },
    ]
}

/// Draws with `draw` into a noise frame under both splits and returns the two frames.
fn both_splits(
    seed: u32,
    draw: impl Fn(&mut FrameBuffer, Option<crate::parallel::Split>),
) -> [FrameBuffer; 2] {
    use crate::parallel::{LARGE, Split, noise_frame};
    [Split::Sequential, Split::Parallel].map(|split| {
        let mut frame = noise_frame(LARGE.0, LARGE.1, seed);
        draw(&mut frame, Some(split));
        frame
    })
}

#[test]
fn a_parallel_bilinear_stretch_matches_the_sequential_one() {
    let texture = noise_texture(64, 48, 3);
    let src = Rect::new(0, 0, 64, 48);
    for paint in parity_paints() {
        let prepared = blit::PreparedPaint::from_paint(paint);
        for origin in [(0, 0), (-37, -21), (50, 30), (-300, 10)] {
            for flips in [(false, false), (true, false), (false, true), (true, true)] {
                for size in [(500, 300), (130, 100), (40, 30)] {
                    let [sequential, parallel] = both_splits(7, |frame, force| {
                        blit::draw_scaled_bilinear_clipped(
                            frame,
                            &texture,
                            src,
                            origin,
                            size,
                            prepared,
                            (flips.0, flips.1, force),
                        );
                    });
                    assert!(
                        sequential == parallel,
                        "{paint:?} {origin:?} {flips:?} {size:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn a_parallel_stretched_blit_matches_the_sequential_one() {
    let texture = noise_texture(64, 48, 5);
    let src = Rect::new(2, 1, 60, 44);
    for paint in parity_paints() {
        let prepared = blit::PreparedPaint::from_paint(paint);
        for origin in [(0, 0), (-37, -21), (50, 30)] {
            for flips in [(false, false), (true, false), (false, true), (true, true)] {
                // Stretched, doubled and shrunk boxes.
                for size in [(500, 300), (120, 88), (30, 20)] {
                    let [sequential, parallel] = both_splits(11, |frame, force| {
                        blit::draw_scaled_clipped(
                            frame,
                            &texture,
                            src,
                            origin,
                            size,
                            prepared,
                            (flips.0, flips.1, force),
                        );
                    });
                    assert!(
                        sequential == parallel,
                        "{paint:?} {origin:?} {flips:?} {size:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn a_parallel_unscaled_and_single_texel_blit_matches_the_sequential_one() {
    let texture = noise_texture(300, 260, 9);
    let cases = [
        (Rect::new(0, 0, 300, 260), (300, 260)),
        (Rect::new(10, 5, 200, 150), (200, 150)),
        (Rect::new(4, 4, 1, 1), (350, 280)),
    ];
    for paint in parity_paints() {
        let prepared = blit::PreparedPaint::from_paint(paint);
        for (src, size) in cases {
            for origin in [(0, 0), (-37, -21), (60, 30)] {
                let [sequential, parallel] = both_splits(13, |frame, force| {
                    blit::draw_scaled_clipped(
                        frame,
                        &texture,
                        src,
                        origin,
                        size,
                        prepared,
                        (false, false, force),
                    );
                });
                assert!(sequential == parallel, "{paint:?} {src:?} {origin:?}");
            }
        }
    }
}

#[test]
fn a_parallel_draw_changes_the_frame() {
    // Guards the comparisons above against two untouched frames.
    let texture = noise_texture(64, 48, 3);
    let prepared = blit::PreparedPaint::from_paint(parity_paints()[1]);
    let [_, drawn] = both_splits(7, |frame, force| {
        blit::draw_scaled_clipped(
            frame,
            &texture,
            Rect::new(0, 0, 64, 48),
            (0, 0),
            (500, 300),
            prepared,
            (false, false, force),
        );
    });
    let (width, height) = crate::parallel::LARGE;
    assert!(drawn != crate::parallel::noise_frame(width, height, 7));
}

#[test]
fn a_row_pass_visits_only_the_rows_it_names_inside_the_frame() {
    use crate::parallel::Split;
    for split in [Split::Sequential, Split::Parallel] {
        for (rows, drawn) in [(2..5, 2..5), (-4..3, 0..3), (6..99, 6..8), (9..12, 0..0)] {
            let mut frame = FrameBuffer::new(3, 8);
            blit::for_each_dest_row(&mut frame, rows.clone(), split, |dy, row| {
                assert_eq!(row.len(), 3);
                // Added, so a row visited twice or under another's index shows.
                for pixel in row {
                    pixel.r += u8::try_from(dy).unwrap() + 1;
                }
            });
            let expected: Vec<u8> = (0..8_u8)
                .flat_map(|dy| {
                    let level = if drawn.contains(&dy) { dy + 1 } else { 0 };
                    [level; 3]
                })
                .collect();
            let reds: Vec<u8> = frame.pixels.iter().map(|pixel| pixel.r).collect();
            assert_eq!(reds, expected, "{split:?} {rows:?}");
        }
    }
}

#[test]
fn stretched_add_and_subtract_rows_match_the_per_pixel_reference() {
    // Transparent, opaque and translucent source pixels in turn.
    let mut texture = noise_texture(40, 1, 17);
    for (index, pixel) in texture.pixels.iter_mut().enumerate() {
        pixel.a = match index % 3 {
            0 => 0,
            1 => 255,
            _ => pixel.a,
        };
    }
    let under = noise_texture(80, 1, 23).pixels;
    let columns: Vec<usize> = (0..80).map(|column| column * 40 / 80).collect();
    for blend in [BlendMode::Add, BlendMode::Subtract] {
        for (opacity, color) in [(255, [100; 3]), (255, [50, 100, 150]), (90, [100; 3])] {
            let paint = Paint {
                opacity,
                color,
                tint: [0; 3],
                blend,
                pma: Pma::Off,
                centre: false,
            };
            let mut expected = FrameBuffer::new(80, 1);
            expected.pixels.clone_from(&under);
            for (x, &sx) in (0..).zip(&columns) {
                paint.put(&mut expected, x, 0, texture.pixels[sx]);
            }
            let prepared = blit::PreparedPaint::from_paint(paint);
            let mut indexed = under.clone();
            prepared.blend_indexed_row(&texture.pixels, columns.iter().copied(), &mut indexed);
            assert_eq!(indexed, expected.pixels, "{paint:?}");
            let mut doubled = under.clone();
            prepared.blend_doubled_row(&texture.pixels, 0, 0, &mut doubled);
            assert_eq!(doubled, expected.pixels, "doubled {paint:?}");
        }
    }
}

#[test]
fn a_bilinear_draw_at_the_cells_own_size_is_the_nearest_copy() {
    // 1:1 resamples nothing: odd-sized cells (a sprite centred on a half pixel) stay crisp, and
    // the bilinear path costs no more than the plain copy, for every flip, paint and clip.
    let texture = patterned(13, 11);
    let tinted = Paint {
        opacity: 180,
        color: [60, 100, 140],
        tint: [10, 0, 0],
        blend: BlendMode::Add,
        pma: Pma::Off,
        centre: false,
    };
    for src in [
        Rect::new(0, 0, 13, 11),
        Rect::new(3, 2, 7, 5),
        Rect::new(1, 1, 1, 1),
        // Reaching past the texture: transparent there.
        Rect::new(9, 7, 7, 7),
    ] {
        let size = (src.width, src.height);
        for flip in FLIPS {
            for paint in [plain_paint(), tinted] {
                for at in [(0, 0), (-4, -3), (20, 14), (5, 200)] {
                    let mut bilinear = backdrop(32, 24);
                    draw_scaled_bilinear(&mut bilinear, &texture, src, at, size, paint, flip);
                    let mut nearest = backdrop(32, 24);
                    draw_scaled_flipped(&mut nearest, &texture, src, at, size, paint, flip);
                    assert!(
                        bilinear.pixels == nearest.pixels,
                        "src {src:?} at {at:?} flip {flip:?} paint {paint:?}"
                    );
                }
            }
        }
    }
}

/// `draw_quad` as it was drawn before it went in strips: every pixel of the corners' box tested
/// against both triangles in turn.
fn quad_reference(
    dest: &mut FrameBuffer,
    texture: &Texture,
    src: Rect,
    corners: Corners,
    paint: Paint,
) {
    let prepared = PreparedPaint::from_paint(paint);
    let [tl, tr, bl, br] = corners.map(|(x, y)| (f64::from(x), f64::from(y)));
    let (w, h) = (f64::from(src.width), f64::from(src.height));
    let triangles = [
        [(tl, (0.0, 0.0)), (tr, (w, 0.0)), (br, (w, h))],
        [(tl, (0.0, 0.0)), (br, (w, h)), (bl, (0.0, h))],
    ];
    for row in 0..i32::try_from(dest.height).unwrap() {
        for col in 0..i32::try_from(dest.width).unwrap() {
            let p = (f64::from(col) + 0.5, f64::from(row) + 0.5);
            let Some((u, v)) = triangles.iter().find_map(|&t| texture_point(t, p)) else {
                continue;
            };
            let pick = |value: f64, size: u32| {
                u32::try_from(trunc_to_i32(value))
                    .unwrap_or(0)
                    .min(size - 1)
            };
            let texel = texture.get_pixel(src.x + pick(u, src.width), src.y + pick(v, src.height));
            let index =
                usize::try_from(row).unwrap() * dest.width as usize + usize::try_from(col).unwrap();
            prepared.blend_pixel(texel, &mut dest.pixels[index]);
        }
    }
}

#[test]
fn a_free_transform_quad_draws_the_pixels_of_the_per_pixel_walk_in_strips_and_small_frames() {
    let texture = patterned(16, 12);
    let whole = Rect::new(0, 0, 16, 12);
    // The last frame is large enough (over 64,000 px) to be drawn in parallel strips.
    for frame in [(32, 24), (400, 240)] {
        let (fw, fh) = (
            i32::try_from(frame.0).unwrap(),
            i32::try_from(frame.1).unwrap(),
        );
        for corners in [
            // Axis-aligned, filling the frame.
            [(0, 0), (fw, 0), (0, fh), (fw, fh)],
            // Skewed, rotated, hanging off the edges, mirrored and degenerate.
            [(3, 2), (fw - 4, 5), (6, fh - 3), (fw - 2, fh - 6)],
            [
                (fw / 2, -5),
                (fw + 9, fh / 2),
                (-9, fh / 2),
                (fw / 2, fh + 7),
            ],
            [(fw, fh), (0, fh), (fw, 0), (0, 0)],
            [(-6, -6), (fw / 3, 1), (2, fh / 3), (fw / 4, fh / 4)],
            [(5, 5), (5, 5), (5, 5), (5, 5)],
            [(2, 3), (fw - 3, 3), (2, 3), (fw - 3, 3)],
        ] {
            for paint in [
                plain_paint(),
                Paint {
                    opacity: 128,
                    ..plain_paint()
                },
            ] {
                let mut fast = backdrop(frame.0, frame.1);
                draw_quad(&mut fast, &texture, whole, corners, paint);
                let mut reference = backdrop(frame.0, frame.1);
                quad_reference(&mut reference, &texture, whole, corners, paint);
                assert!(
                    fast.pixels == reference.pixels,
                    "frame {frame:?} corners {corners:?} paint {paint:?}"
                );
            }
        }
    }
}

/// Pictures 1 (masked) and 2 (not) over a black frame, with the mask hiding the right half.
fn masked_pair() -> (
    Pictures,
    HashMap<String, Texture>,
    crate::screen_mask::ScreenMask,
) {
    let red = Color::rgb(255, 0, 0);
    let images = textures(&[
        ("red.png", solid(4, 1, red)),
        ("dot.png", solid(1, 1, Color::WHITE)),
    ]);
    let mut pictures = Pictures::new();
    show(&mut pictures, 1, file("red.png"), at(0, 0));
    show(&mut pictures, 2, file("dot.png"), at(3, 0));
    pictures.tick();
    pictures.set_mask_range(1, 1, true);
    let mask = crate::screen_mask::ScreenMask::from_bytes((4, 1), vec![0, 0, 0xFF, 0xFF]);
    (pictures, images, mask)
}

#[test]
fn a_masked_picture_is_clipped_where_the_mask_hides_and_others_are_not() {
    let (pictures, images, mask) = masked_pair();
    let fonts = bitmap();
    let empty = HashMap::new();
    let layer = |mask| PictureLayer {
        fonts: &fonts,
        pictures: &pictures,
        textures: &images,
        images: &empty,
        scroll: (0, 0),
        origin: (0, 0),
        scale: 1,
        order: PictureOrder::default(),
        bilinear: false,
        bilinear_cache: None,
        filtered: None,
        text_cache: None,
        mask,
        attached: None,
        pattern_last_cell: true,
        picture_box: PictureBox::default(),
        pma_textures: false,
        centre_sampling: false,
    };
    let red = Color::rgb(255, 0, 0);
    let draw = |mask| {
        let mut fb = FrameBuffer::new(4, 1);
        fb.clear(Color::BLACK);
        layer(mask).draw(&mut fb, PictureSlot::AfterScene);
        fb.pixels
    };
    // Without the mask (inactive), the whole picture; with it, its right half put back to
    // black, and the unmasked picture 2 drawn over pixel 3 all the same.
    assert_eq!(draw(None), [red, red, red, Color::WHITE]);
    assert_eq!(draw(Some(&mask)), [red, red, Color::BLACK, Color::WHITE]);
    // The GPU list: a capture before the masked picture, the put-back after it, then picture 2.
    let mut list = crate::gpu::DrawList::new(Color::BLACK);
    let mut keys = |_: &str, texture: &Texture| crate::gpu::TextureKey::of_texture(texture);
    layer(Some(&mask)).gpu_quads(&mut list, PictureSlot::AfterScene, (4, 1), &mut keys);
    let steps: Vec<&str> = list
        .commands()
        .iter()
        .map(|command| match command {
            crate::gpu::Command::Quad(_) => "quad",
            crate::gpu::Command::Effect(crate::gpu::Effect::Capture(slot)) => {
                assert_eq!(*slot, crate::screen_mask::MASK_CAPTURE);
                "capture"
            }
            crate::gpu::Command::Effect(crate::gpu::Effect::RuleTransition { alpha, .. }) => {
                assert_eq!(*alpha, crate::screen_mask::MASK_RULE_ALPHA);
                "restore"
            }
            crate::gpu::Command::Effect(_) => "other",
        })
        .collect();
    assert_eq!(steps, ["capture", "quad", "restore", "quad"]);
}

#[test]
fn a_pattern_out_of_range_picks_its_cell_by_era() {
    let sheet = solid(2, 4, Color::WHITE);
    let cell_of = |pattern, last_cell| pattern_cell(&sheet, (1, 4), pattern, last_cell);
    let nth = |n: u32| Some(Rect::new(0, n - 1, 2, 1));
    for last_cell in [false, true] {
        for n in 1..=4 {
            assert_eq!(cell_of(i32::try_from(n).unwrap(), last_cell), nth(n));
        }
        assert_eq!(cell_of(0, last_cell), None);
    }
    assert_eq!(cell_of(-1, false), None);
    assert_eq!(cell_of(-1, true), nth(4));
    assert_eq!(cell_of(i32::MIN, true), nth(4));
    assert_eq!(cell_of(9, true), nth(4));
    // Below 3.00 a pattern past the last cell is not confirmed: the first cell, as before.
    assert_eq!(cell_of(9, false), nth(1));
}

/// Paired legacy and latest eras ([`CompatProfile`]): a 1 x 3 sheet shown faintly with pattern
/// -1.
#[test]
fn a_negative_pattern_draws_the_last_cell_only_from_version_300() {
    let pixels = [Color::RED, Color::GREEN, Color::BLUE]
        .into_iter()
        .flat_map(|color| [color; 4])
        .collect();
    let images = textures(&[("sheet.png", Texture::from_rgba(2, 6, pixels).unwrap())]);
    let mut pictures = Pictures::new();
    let change = PictureChange {
        divisions: Some((1, 3)),
        pattern: Some(-1),
        opacity: Some(128),
        ..at(0, 0)
    };
    show(&mut pictures, 1, file("sheet.png"), change);
    let draw = |compat: CompatProfile| {
        let mut fb = FrameBuffer::new(4, 4);
        fb.clear(Color::BLACK);
        let layer = PictureLayer {
            fonts: &bitmap(),
            pictures: &pictures,
            textures: &images,
            images: &HashMap::new(),
            scroll: (0, 0),
            origin: (0, 0),
            scale: 1,
            order: PictureOrder::AfterScene,
            bilinear: false,
            bilinear_cache: None,
            filtered: None,
            text_cache: None,
            mask: None,
            attached: None,
            pattern_last_cell: compat.picture_pattern_last_cell,
            picture_box: compat.picture_box,
            pma_textures: compat.pma_picture_textures,
            centre_sampling: false,
        };
        for slot in PictureSlot::VER2_STACK {
            layer.draw(&mut fb, slot);
        }
        fb
    };
    let mut blank = FrameBuffer::new(4, 4);
    blank.clear(Color::BLACK);
    assert!(draw(CompatProfile::v200()) == blank, "legacy draws nothing");
    let latest = draw(CompatProfile::latest());
    assert_eq!(latest.get_pixel(0, 0), Some(Color::rgb(0, 0, 128)));
    assert_eq!(latest.get_pixel(1, 1), Some(Color::rgb(0, 0, 128)));
    assert_eq!(latest.get_pixel(2, 0), Some(Color::BLACK));
}

/// The `(columns, rows)` a solid picture of `size` covers on a 32 x 32 frame.
fn covered_box(
    size: (u32, u32),
    anchor: Anchor,
    position: (i32, i32),
    zoom: i32,
    picture_box: PictureBox,
) -> (std::ops::Range<u32>, std::ops::Range<u32>) {
    let images = textures(&[(
        "white.png",
        solid(size.0, size.1, Color::rgb(255, 255, 255)),
    )]);
    let mut pictures = Pictures::new();
    let change = PictureChange {
        zoom_width: Some(zoom),
        zoom_height: Some(zoom),
        anchor: Some(anchor),
        ..at(position.0, position.1)
    };
    show(&mut pictures, 1, file("white.png"), change);
    let mut fb = FrameBuffer::new(32, 32);
    let layer = PictureLayer {
        fonts: &bitmap(),
        pictures: &pictures,
        textures: &images,
        images: &HashMap::new(),
        scroll: (0, 0),
        origin: (0, 0),
        scale: 1,
        order: PictureOrder::default(),
        bilinear: false,
        pattern_last_cell: true,
        bilinear_cache: None,
        filtered: None,
        text_cache: None,
        mask: None,
        attached: None,
        picture_box,
        pma_textures: false,
        centre_sampling: false,
    };
    for slot in PictureSlot::VER2_STACK {
        layer.draw(&mut fb, slot);
    }
    let lit: Vec<(u32, u32)> = (0..32)
        .flat_map(|y| (0..32).map(move |x| (x, y)))
        .filter(|&(x, y)| fb.get_pixel(x, y).is_some_and(|c| c.r == 255))
        .collect();
    let range = |of: fn(&(u32, u32)) -> u32| {
        let low = lit.iter().map(of).min().unwrap_or(0);
        let high = lit.iter().map(of).max().map_or(0, |max| max + 1);
        low..high
    };
    (range(|p| p.0), range(|p| p.1))
}

#[test]
fn a_centred_odd_sized_picture_rounds_its_edges_not_its_half_size() {
    let covered = covered_box(
        (5, 3),
        Anchor::Center,
        (10, 10),
        100,
        PictureBox::FloatTruncate,
    );
    assert_eq!(covered, (7..12, 8..11));
}

#[test]
fn a_fractionally_zoomed_bottom_right_picture_rounds_its_edges() {
    let covered = covered_box(
        (10, 10),
        Anchor::BottomRight,
        (20, 20),
        75,
        PictureBox::FloatTruncate,
    );
    assert_eq!(covered, (12..20, 12..20));
}

#[test]
fn even_sized_pictures_stay_where_they_are() {
    let covered = covered_box(
        (10, 6),
        Anchor::Center,
        (10, 10),
        100,
        PictureBox::FloatTruncate,
    );
    assert_eq!(covered, (5..15, 7..13));
}

#[test]
fn box_edges_round_down_or_toward_zero() {
    let centred = |picture_box| box_edges((0, 3, 100), 0.5, 1, picture_box);
    assert_eq!(centred(PictureBox::FloatFloor), Some((-2, 1)));
    assert_eq!(centred(PictureBox::FloatTruncate), Some((-1, 1)));
    // A mirrored box gives the same edges in order, and one under a pixel draws nothing.
    let truncated = |position| box_edges(position, 0.5, 1, PictureBox::FloatTruncate);
    assert_eq!(truncated((10, 3, -100)), Some((8, 11)));
    assert_eq!(truncated((10, 3, 30)), None);
}

#[test]
fn box_edges_scale_before_or_after_truncating() {
    let edges =
        |percent, scale, picture_box| box_edges((198, 541, percent), 0.5, scale, picture_box);
    assert_eq!(edges(50, 2, PictureBox::FrameTruncate), Some((124, 664)));
    assert_eq!(edges(50, 2, PictureBox::FloatTruncate), Some((125, 666)));
    assert_eq!(edges(50, 2, PictureBox::FloatFloor), Some((125, 666)));
    assert_eq!(edges(50, 1, PictureBox::FrameTruncate), Some((62, 332)));
    assert_eq!(edges(-50, 2, PictureBox::FrameTruncate), Some((124, 666)));
}

#[test]
fn integer_offsets_halve_the_truncated_size() {
    let offsets = PictureBox::IntegerOffsets;
    let centred = covered_box((5, 3), Anchor::Center, (10, 10), 100, offsets);
    assert_eq!(centred, (8..13, 9..12));
    let zoomed = covered_box((10, 10), Anchor::BottomRight, (20, 20), 75, offsets);
    assert_eq!(zoomed, (13..20, 13..20));
}

#[test]
fn window_boxes_stand_on_their_picture_box_edges() {
    let placed_box = |position: (i32, i32), origin, picture_box| {
        let mut pictures = Pictures::new();
        let change = PictureChange {
            anchor: Some(Anchor::Center),
            ..at(position.0, position.1)
        };
        show(&mut pictures, 1, file("skin.png"), change);
        let picture = pictures.get(1).expect("shown");
        let look = picture.effect_look();
        let placed = Placed::new(picture, &look, 255, ((0, 0), origin, 1));
        window_box(&placed, (900, 135), picture_box)
    };
    let cases = [
        (PictureBox::FloatFloor, 100, 32),
        (PictureBox::FloatTruncate, 100, 32),
        (PictureBox::IntegerOffsets, 100, 33),
        (PictureBox::FloatFloor, 600, 532),
        (PictureBox::IntegerOffsets, 600, 533),
    ];
    for (picture_box, y, top) in cases {
        let drawn = placed_box((480, y), (0, 0), picture_box);
        assert_eq!(drawn, ((30, top), (900, 135)), "{picture_box:?} at {y}");
        // The frame's origin moves the box without changing how its edges round.
        let moved = placed_box((480, y), (7, 5), picture_box);
        assert_eq!(moved, ((37, top + 5), (900, 135)), "{picture_box:?} at {y}");
    }
}

#[test]
fn a_window_box_with_no_height_or_width_keeps_its_other_side() {
    let placed_box = |size, origin, picture_box| {
        let mut pictures = Pictures::new();
        let change = PictureChange {
            anchor: Some(Anchor::TopLeft),
            ..at(320, 93)
        };
        show(&mut pictures, 1, file("<LINE>"), change);
        let picture = pictures.get(1).expect("shown");
        let look = picture.effect_look();
        let placed = Placed::new(picture, &look, 255, ((0, 0), origin, 1));
        window_box(&placed, size, picture_box)
    };
    for picture_box in [PictureBox::FloatFloor, PictureBox::FloatTruncate] {
        for (size, drawn) in [((512, 0), (512, 0)), ((0, 200), (0, 200))] {
            let unmoved = placed_box(size, (0, 0), picture_box);
            assert_eq!(unmoved, ((320, 93), drawn), "{picture_box:?}");
            let moved = placed_box(size, (7, 5), picture_box);
            assert_eq!(moved, ((327, 98), drawn), "{picture_box:?}");
        }
    }
}

/// A translucent source pixel and the frame pixel under it for the premultiplied-texture tests.
const PMA_SOURCE: Color = Color {
    r: 200,
    g: 100,
    b: 50,
    a: 128,
};
const PMA_UNDER: Color = Color::rgb(180, 90, 240);

/// `paint` drawn over [`PMA_UNDER`] with [`PMA_SOURCE`].
fn pma_drawn(paint: Paint) -> Color {
    let mut fb = FrameBuffer::new(1, 1);
    fb.clear(PMA_UNDER);
    paint.put(&mut fb, 0, 0, PMA_SOURCE);
    fb.get_pixel(0, 0).unwrap()
}

/// The premultiplied texel: color weighted by its alpha, alpha unchanged.
fn pma_texel() -> Color {
    let weigh =
        |value: u8| u8::try_from(div_255(u32::from(value) * u32::from(PMA_SOURCE.a))).unwrap();
    Color {
        r: weigh(PMA_SOURCE.r),
        g: weigh(PMA_SOURCE.g),
        b: weigh(PMA_SOURCE.b),
        a: PMA_SOURCE.a,
    }
}

#[test]
fn a_premultiplied_multiply_applies_the_texture_alpha_twice() {
    for opacity in [255, 128] {
        // Percentages 100/150/80: brightness 255/382/204, the excess 127 in green.
        let paint = Paint {
            opacity,
            color: [100, 150, 80],
            tint: [0; 3],
            blend: BlendMode::Multiply,
            pma: Pma::On,
            centre: false,
        };
        let a_eff = u32::from(crate::texture::with_opacity(pma_texel(), opacity).a);
        let pma = pma_texel();
        let scaled = |value: u8, bright: u32| u32::from(value) * bright / 255;
        let tinted = [scaled(pma.r, 255), scaled(pma.g, 255), scaled(pma.b, 204)];
        let under = [PMA_UNDER.r, PMA_UNDER.g, PMA_UNDER.b].map(u32::from);
        let first: Vec<u32> = under
            .iter()
            .zip(tinted)
            .map(|(&dst, src)| div_255(dst * (255 - a_eff + div_255(src * a_eff))))
            .collect();
        let excess_green = scaled(pma.g, 127);
        let expected = [
            first[0],
            (first[1] + div_255(excess_green * a_eff)).min(255),
            first[2],
        ];
        let drawn = pma_drawn(paint);
        assert_eq!(
            [drawn.r, drawn.g, drawn.b].map(u32::from),
            expected,
            "opacity {opacity}"
        );
        // Without the premultiplication the texture alpha is applied once.
        let single = pma_drawn(Paint {
            pma: Pma::Off,
            centre: false,
            ..paint
        });
        assert!(
            [single.r, single.g, single.b].map(u32::from) != expected,
            "opacity {opacity}"
        );
    }
}

#[test]
fn a_premultiplied_texture_applies_the_alpha_once_in_the_first_pass_of_other_blends() {
    for blend in [BlendMode::Normal, BlendMode::Add, BlendMode::Subtract] {
        let plain = Paint {
            opacity: 200,
            color: [100, 100, 100],
            tint: [0; 3],
            blend,
            pma: Pma::Off,
            centre: false,
        };
        assert_eq!(
            pma_drawn(Paint {
                pma: Pma::On,
                centre: false,
                ..plain
            }),
            pma_drawn(plain),
            "{blend:?}: no double alpha without excess"
        );
        // Green at 150 %: the first pass is the plain one, then 127 of premultiplied green is
        // added, whatever the blend.
        let bright = Paint {
            color: [100, 150, 100],
            ..plain
        };
        let first = pma_drawn(Paint {
            pma: Pma::On,
            centre: false,
            color: [100, 100, 100],
            ..plain
        });
        let mut want = first;
        let lifted = Color {
            g: u8::try_from(u32::from(pma_texel().g) * 127 / 255).unwrap(),
            ..Color::rgb(0, 0, 0)
        };
        blend_non_normal(
            crate::texture::with_opacity(
                Color {
                    a: PMA_SOURCE.a,
                    ..lifted
                },
                200,
            ),
            &mut want,
            BlendMode::Add,
        );
        assert_eq!(
            pma_drawn(Paint {
                pma: Pma::On,
                centre: false,
                ..bright
            }),
            want,
            "{blend:?}: the excess is added with the alpha twice"
        );
    }
}

#[test]
fn premultiplication_leaves_text_and_old_builds_alone() {
    let mut pictures = Pictures::default();
    let multiplied = PictureChange {
        blend: Some(BlendMode::Multiply),
        color: Some([100, 150, 80]),
        ..at(0, 0)
    };
    show(&mut pictures, 1, file("sheet.png"), multiplied.clone());
    let hi = PictureSource::Text(expand("Hi", |_, _| None));
    show(
        &mut pictures,
        2,
        hi,
        PictureChange {
            x: Some(8),
            ..multiplied
        },
    );
    let images = textures(&[("sheet.png", solid(4, 4, PMA_SOURCE))]);
    let draw = |pma_textures| {
        let mut fb = FrameBuffer::new(32, 16);
        fb.clear(PMA_UNDER);
        let layer = PictureLayer {
            fonts: &bitmap(),
            pictures: &pictures,
            textures: &images,
            images: &HashMap::new(),
            scroll: (0, 0),
            origin: (0, 0),
            scale: 1,
            order: PictureOrder::AfterScene,
            bilinear: false,
            bilinear_cache: None,
            filtered: None,
            text_cache: None,
            mask: None,
            attached: None,
            pattern_last_cell: true,
            picture_box: PictureBox::default(),
            pma_textures,
            centre_sampling: false,
        };
        layer.draw(&mut fb, PictureSlot::AfterScene);
        fb
    };
    let (off, on) = (draw(false), draw(true));
    // The file picture's pixels change, the text picture's (right of x = 8) do not.
    assert!(off.get_pixel(1, 1) != on.get_pixel(1, 1));
    for x in 8..32 {
        for y in 0..16 {
            assert_eq!(off.get_pixel(x, y), on.get_pixel(x, y), "({x}, {y})");
        }
    }
}

/// The first red channels of `row` 0 of a `w x 1` draw of the 1-row strip `values` (red channel
/// per source pixel), through the public scaled blit.
fn strip_draw(values: &[u8], w: u32, flip: bool) -> Vec<u8> {
    strip_draw_sampled(values, w, flip, true)
}

fn strip_draw_sampled(values: &[u8], w: u32, flip: bool, centre: bool) -> Vec<u8> {
    let pixels = values.iter().map(|&r| Color::rgba(r, 0, 0, 255)).collect();
    let src_w = u32::try_from(values.len()).unwrap();
    let texture = Texture::from_rgba(src_w, 1, pixels).unwrap();
    let mut frame = FrameBuffer::new(w, 1);
    blit::draw_scaled_flipped(
        &mut frame,
        &texture,
        Rect::new(0, 0, src_w, 1),
        (0, 0),
        (w, 1),
        Paint {
            opacity: 255,
            color: [FULL_PERCENT; 3],
            tint: [0; 3],
            blend: BlendMode::Normal,
            pma: Pma::Off,
            centre,
        },
        (flip, false),
    );
    frame.pixels.iter().map(|c| c.r).collect()
}

#[test]
fn nearest_zoom_reads_the_texel_under_the_pixel_centre() {
    let (a, b, c, d) = (10, 20, 30, 40);
    // Zoom 50: the odd texels, not the even ones.
    assert_eq!(strip_draw(&[a, b, c, d], 2, false), [b, d]);
    // Mirrored zoom 50.
    assert_eq!(strip_draw(&[a, b, c, d], 2, true), [d, b]);
    // Zoom 150.
    assert_eq!(strip_draw(&[a, b], 3, false), [a, b, b]);
    // Zoom 200 and 1:1 are unchanged.
    assert_eq!(strip_draw(&[a, b], 4, false), [a, a, b, b]);
    assert_eq!(strip_draw(&[a, b, c], 3, false), [a, b, c]);
}

#[test]
fn nearest_zoom_never_overruns_the_last_texel() {
    for (src_w, w) in [(100_u32, 99_u32), (100, 101), (99, 33), (33, 99)] {
        let values: Vec<u8> = (0..src_w).map(|i| u8::try_from(i).unwrap()).collect();
        let row = strip_draw(&values, w, false);
        let last = u64::from(src_w - 1);
        assert_eq!(
            u64::from(row[w as usize - 1]),
            (u64::from(2 * w - 1) * u64::from(src_w)) / u64::from(2 * w)
        );
        assert!(u64::from(*row.iter().max().unwrap()) <= last);
    }
}

#[test]
fn a_corner_sampled_zoom_reads_the_texel_at_the_pixel_corner() {
    let (a, b, c, d) = (10, 20, 30, 40);
    assert_eq!(strip_draw_sampled(&[a, b, c, d], 2, false, false), [a, c]);
    assert_eq!(strip_draw_sampled(&[a, b, c, d], 2, true, false), [c, a]);
    assert_eq!(strip_draw_sampled(&[a, b], 3, false, false), [a, a, b]);
}
