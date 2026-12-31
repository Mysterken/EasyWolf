//! What a moving settings modal draws: the drawer's slide and a scroll of its page. These tests
//! hold the clock ([`hold_clock`]): time passes by a frame's step each time a moving modal is
//! composed, and not otherwise. The timings at a phone's size are printed on demand:
//! `cargo test --release -p wolf-host-ui motion_bench -- --ignored --nocapture --test-threads=1`.

#![allow(clippy::cast_possible_truncation)]

use std::time::Instant;

use slint::platform::software_renderer::{PremultipliedRgbaColor, RepaintBufferType, TargetPixel};
use wolf_host::overlay_layer::{LayerSlide, LayerUpload};

use super::*;
use crate::settings_overlay::SettingsTab;
use crate::slint_overlay::ModalSpot;
use crate::slint_platform::{advance_clock, hold_clock};
use wolf_render::Color;

/// The window sizes measured: a phone held sideways, and one unfolded.
const SIZES: [(u32, u32); 2] = [(2400, 1080), (2344, 2156)];

fn bytes_since(layer: &OverlayLayer, uploaded: u64) -> u64 {
    let (width, height) = layer.size();
    match layer.upload_since(Some(uploaded)) {
        LayerUpload::Current => 0,
        LayerUpload::Changed(rects) => rects
            .iter()
            .map(|r| u64::from(r.width) * u64::from(r.height) * 4)
            .sum(),
        LayerUpload::Whole => u64::from(width) * u64::from(height) * 4,
    }
}

/// The pixels of the modal drawn whole from what its component holds now.
fn drawn_whole(session: &SettingsSession) -> Vec<Color> {
    let slint = session.slint.as_ref().unwrap();
    let (width, height) = slint.size();
    let window = slint.window_handle().upgrade().unwrap();
    let mut buffer = vec![PremultipliedRgbaColor::default(); (width * height) as usize];
    window.request_redraw();
    window.draw_if_needed(|renderer| {
        renderer.set_repaint_buffer_type(RepaintBufferType::NewBuffer);
        renderer.render(&mut buffer, width as usize);
        renderer.set_repaint_buffer_type(RepaintBufferType::ReusedBuffer);
    });
    // Changing the type made Slint forget what it had drawn: one more draw, of everything, so
    // that the session's next one is of what changes again.
    window.request_redraw();
    window.draw_if_needed(|renderer| {
        renderer.render(&mut buffer, width as usize);
    });
    buffer
        .iter()
        .map(|p| Color::rgba(p.red, p.green, p.blue, p.alpha))
        .collect()
}

#[track_caller]
fn assert_drawn_as_whole(session: &SettingsSession, when: &str) {
    let whole = drawn_whole(session);
    let held = session.layer().pixels();
    let wrong = held.iter().zip(&whole).filter(|(a, b)| a != b).count();
    assert_eq!((held.len(), wrong), (whole.len(), 0), "{when}");
}

const PHONE: (u32, u32) = (1200, 540);

fn frame(session: &mut SettingsSession) {
    session.compose_with_host(PHONE.0, PHONE.1, &HudStats::default(), None);
}

/// Composes frames until the drawer has stopped, and returns the bytes each one uploaded.
fn slide_to_rest(session: &mut SettingsSession) -> Vec<u64> {
    let mut uploads = Vec::new();
    for _ in 0..200 {
        let before = session.layer().revision();
        frame(session);
        uploads.push(bytes_since(session.layer(), before));
        if !session.is_animating() {
            break;
        }
    }
    assert!(!session.is_animating(), "the modal never came to rest");
    uploads
}

/// A drawer about to slide in, on a clock the test holds.
fn drawer_on(tab: SettingsTab) -> SettingsSession {
    hold_clock();
    let mut session = SettingsSession::new(PlayerSettings::default());
    session.set_presentation(SettingsPresentation::SideDrawer);
    session.open_tab(tab);
    session
}

#[test]
fn a_slide_draws_the_panel_once_and_moves_it() {
    let mut session = drawer_on(SettingsTab::Controls);
    frame(&mut session);
    let slide = session.layer().slide().expect("the drawer starts outside");
    assert!(slide.dim < 60, "{slide:?}");
    let window = u64::from(PHONE.0) * u64::from(PHONE.1) * 4;
    let opening = slide_to_rest(&mut session);
    assert!(
        opening.iter().all(|bytes| *bytes < window / 8),
        "{opening:?}"
    );
    assert_eq!(session.layer().slide(), None);
    assert_drawn_as_whole(&session, "open");

    session.close();
    frame(&mut session);
    advance_clock(Duration::from_millis(60));
    let before = session.layer().revision();
    frame(&mut session);
    let slide = session
        .layer()
        .slide()
        .expect("the drawer is on its way out");
    assert!(slide.offset > 0 && slide.dim < 136, "{slide:?}");
    assert_eq!(bytes_since(session.layer(), before), 0, "moved, not drawn");
}

#[test]
fn a_scrolled_page_is_drawn_where_it_moved_and_nowhere_else() {
    for tab in [SettingsTab::Controls, SettingsTab::Display] {
        let mut session = drawer_on(tab);
        frame(&mut session);
        slide_to_rest(&mut session);
        let window = u64::from(PHONE.0) * u64::from(PHONE.1) * 4;
        #[allow(clippy::cast_possible_wrap)]
        let (x, y) = ((PHONE.0 - 150) as i32, (PHONE.1 / 2) as i32);
        for step in 0..8 {
            // The whole redraw that follows a still moment would count as this step's on a slow
            // machine.
            slide_to_rest(&mut session);
            session.scroll(x, y, 0.0, -23.0, PHONE.0, PHONE.1);
            let before = session.layer().revision();
            frame(&mut session);
            let bytes = bytes_since(session.layer(), before);
            assert!(bytes > 0 && bytes < window / 2, "{tab:?} {step}: {bytes}");
            assert_drawn_as_whole(&session, &format!("{tab:?}, scroll {step}"));
        }
        // A tab switched to, and a new size, are drawn as whole too.
        session.open_tab(SettingsTab::Audio);
        frame(&mut session);
        slide_to_rest(&mut session);
        assert_drawn_as_whole(&session, "another tab");
        session.compose_with_host(PHONE.1, PHONE.0, &HudStats::default(), None);
        assert_drawn_as_whole(&session, "turned");
    }
}

/// What a player does on the modal is drawn partially, and must leave what a whole draw would.
#[test]
fn a_frame_drawn_in_parts_is_the_frame_drawn_whole() {
    use wolf_host::settings::SettingsNav;
    for presentation in [
        SettingsPresentation::SideDrawer,
        SettingsPresentation::CenteredModal,
    ] {
        hold_clock();
        let mut session = SettingsSession::new(PlayerSettings::default());
        session.set_presentation(presentation);
        session.open_tab(SettingsTab::Controls);
        frame(&mut session);
        slide_to_rest(&mut session);
        let settle = |session: &mut SettingsSession, when: &str| {
            frame(session);
            slide_to_rest(session);
            assert_drawn_as_whole(session, &format!("{presentation:?}, {when}"));
        };
        settle(&mut session, "open");
        for nav in [
            SettingsNav::Down,
            SettingsNav::Down,
            SettingsNav::Right,
            SettingsNav::Down,
            SettingsNav::Confirm,
            SettingsNav::Up,
            SettingsNav::NextTab,
            SettingsNav::Down,
            SettingsNav::Left,
            SettingsNav::ResetDefaults,
            SettingsNav::PrevTab,
        ] {
            session.nav(nav);
            settle(&mut session, &format!("{nav:?}"));
        }
        let (w, h) = PHONE;
        let spot = session.modal_spot(w, h, ModalSpot::LeftHanded).unwrap();
        session.press(spot.0, spot.1, w, h);
        settle(&mut session, "pressed");
        session.release(spot.0, spot.1, w, h);
        settle(&mut session, "released");
        let (from, to) = (
            session.modal_spot(w, h, ModalSpot::OpacityLeft).unwrap(),
            session.modal_spot(w, h, ModalSpot::OpacityRight).unwrap(),
        );
        session.press(from.0, from.1, w, h);
        for x in [(from.0 + to.0) / 2, to.0] {
            session.drag(x, to.1, w, h);
            settle(&mut session, "slider dragged");
        }
        session.release(to.0, to.1, w, h);
        settle(&mut session, "slider let go");
        session.close();
        slide_to_rest(&mut session);
        session.open_tab(SettingsTab::Audio);
        frame(&mut session);
        slide_to_rest(&mut session);
        settle(&mut session, "opened again");
    }
}

/// A frame composed in the last instant of the slide, where the eased position rounds to just
/// short of the end, leaves the drawer in place: not a hair away from it for good, its card still
/// lifted off the backdrop.
#[test]
fn a_frame_just_short_of_the_end_of_the_slide_still_ends_in_place() {
    // 179.3 ms into a slide of 180 ms. The frame before and the frame after each add their own
    // step to what is advanced here.
    let last = Duration::from_micros(179_300) - 2 * ANIMATION_STEP;
    let mut session = drawer_on(SettingsTab::Controls);
    frame(&mut session);
    advance_clock(last);
    frame(&mut session);
    slide_to_rest(&mut session);
    assert_eq!(session.layer().slide(), None);
    assert_drawn_as_whole(&session, "open");
}

/// A card lifted off the backdrop and laid over it again, in place and at full strength, is the
/// picture at rest.
#[test]
fn a_lifted_card_over_its_backdrop_looks_as_at_rest() {
    let mut session = drawer_on(SettingsTab::Controls);
    frame(&mut session);
    slide_to_rest(&mut session);
    let backdrop = session.layer().pixels()[0].a;
    let slint = session.slint.as_ref().unwrap();
    let card = slint.card_bounds().unwrap();
    let mut lifted = OverlayLayer::new();
    let full = HudBounds {
        x: 0,
        y: 0,
        width: PHONE.0,
        height: PHONE.1,
    };
    lifted.update_slice(PHONE.0, PHONE.1, &[full], |pixels| {
        pixels.copy_from_slice(session.layer().pixels());
        slint.lift_card(pixels);
    });
    lifted.set_slide(Some(LayerSlide {
        left: u32::try_from(card.x).unwrap(),
        offset: 0,
        dim: backdrop,
    }));
    let count = (PHONE.0 * PHONE.1) as usize;
    let game: Vec<Color> = (0..count)
        .map(|i| Color::rgb((i % 251) as u8, (i % 241) as u8, (i % 239) as u8))
        .collect();
    let shown = |layer: &OverlayLayer| {
        let mut screen = game.clone();
        wolf_host::composite_onto(layer, &mut screen, PHONE.0, PHONE.1, |c| c, |c| c);
        screen
    };
    let (rest, moved) = (shown(session.layer()), shown(&lifted));
    let apart = rest
        .iter()
        .zip(&moved)
        .flat_map(|(a, b)| [a.r.abs_diff(b.r), a.g.abs_diff(b.g), a.b.abs_diff(b.b)])
        .max()
        .unwrap();
    assert!(apart <= 2, "{apart}");
}

/// Composes a frame and prints what it cost.
fn step(session: &mut SettingsSession, (w, h): (u32, u32), label: &str) {
    let before = session.layer().revision();
    let began = Instant::now();
    let layer = session.compose_with_host(w, h, &HudStats::default(), None);
    let compose = began.elapsed();
    let bytes = bytes_since(layer, before);
    let mut screen = vec![0u32; (w * h) as usize];
    let began = Instant::now();
    wolf_host::composite_onto(
        layer,
        &mut screen,
        w,
        h,
        |p| Color::rgb((p >> 16) as u8, (p >> 8) as u8, p as u8),
        |c| u32::from(c.r) << 16 | u32::from(c.g) << 8 | u32::from(c.b),
    );
    let composite = began.elapsed();
    println!(
        "{w}x{h} {label:<14} compose {:>7.2} ms  upload {:>9} B  cpu-composite {:>6.2} ms",
        compose.as_secs_f64() * 1e3,
        bytes,
        composite.as_secs_f64() * 1e3,
    );
}

#[test]
#[ignore = "a benchmark"]
fn motion_bench() {
    hold_clock();
    for size in SIZES {
        let (w, h) = size;
        for tab in [SettingsTab::Controls, SettingsTab::Display] {
            println!("--- {tab:?}");
            let mut session = SettingsSession::new(PlayerSettings::default());
            session.set_presentation(SettingsPresentation::SideDrawer);
            session.open_tab(tab);
            step(&mut session, size, "open first");
            for i in 0..14 {
                step(&mut session, size, &format!("open step {i}"));
            }
            #[allow(clippy::cast_possible_wrap)]
            let (x, y) = ((w - 300) as i32, (h / 2) as i32);
            session.scroll(x, y, 0.0, -37.0, w, h);
            step(&mut session, size, "scroll first");
            for i in 0..6 {
                session.scroll(x, y, 0.0, -37.0, w, h);
                step(&mut session, size, &format!("scroll {i}"));
            }
            session.close();
            for i in 0..12 {
                step(&mut session, size, &format!("close {i}"));
            }
        }
    }
}

thread_local! {
    /// Pixels blended and filled by the last drawing, by the colour drawn.
    static TALLY: std::cell::RefCell<std::collections::HashMap<(bool, [u8; 4]), u64>> =
        std::cell::RefCell::default();
}

/// A pixel that only counts what is drawn on it.
#[derive(Clone, Copy, Default)]
struct Counted;

impl TargetPixel for Counted {
    fn blend(&mut self, c: PremultipliedRgbaColor) {
        TALLY.with_borrow_mut(|t| {
            *t.entry((false, [c.red, c.green, c.blue, c.alpha]))
                .or_default() += 1
        });
    }

    fn blend_slice(slice: &mut [Self], c: PremultipliedRgbaColor) {
        let fill = c.alpha == u8::MAX;
        TALLY.with_borrow_mut(|t| {
            *t.entry((fill, [c.red, c.green, c.blue, c.alpha]))
                .or_default() += slice.len() as u64;
        });
    }

    fn from_rgb(_: u8, _: u8, _: u8) -> Self {
        Self
    }
}

/// A scroll of the dialog (the library on a phone held upright) redraws the middle of its card.
/// The dimming around the card must not be blended under it: that was most of a scroll step, and
/// held the scroll at half the screen's rate.
#[test]
fn a_dialogs_dimming_is_not_blended_under_its_card() {
    hold_clock();
    let (w, h) = (1080, 2400);
    let mut session = SettingsSession::new(PlayerSettings::default());
    session.set_presentation(SettingsPresentation::CenteredModal);
    session.open_tab(SettingsTab::Controls);
    for _ in 0..16 {
        session.compose_with_host(w, h, &HudStats::default(), None);
    }
    #[allow(clippy::cast_possible_wrap)]
    let (x, y) = ((w / 2) as i32, (h / 2) as i32);
    session.scroll(x, y, 0.0, -37.0, w, h);
    session.compose_with_host(w, h, &HudStats::default(), None);
    session.scroll(x, y, 0.0, -37.0, w, h);
    TALLY.with_borrow_mut(std::collections::HashMap::clear);
    let window = session
        .slint
        .as_ref()
        .unwrap()
        .window_handle()
        .upgrade()
        .unwrap();
    let mut buffer = vec![Counted; (w * h) as usize];
    assert!(window.draw_if_needed(|renderer| {
        renderer.render(&mut buffer, w as usize);
    }));
    let (drawn, dimmed) = TALLY.with_borrow(|t| {
        (
            t.values().sum::<u64>(),
            t.get(&(false, [0, 0, 0, 136])).copied().unwrap_or(0),
        )
    });
    assert!(drawn > 100_000, "the page scrolled: {drawn}");
    assert!(dimmed < 10_000, "{dimmed} pixels of dimming blended");
}

/// Prints what one scroll step draws, of the whole window and of what changed alone.
#[test]
#[ignore = "a benchmark"]
fn motion_bench_pixels() {
    hold_clock();
    let (w, h) = SIZES[0];
    for whole in [true, false] {
        let mut session = SettingsSession::new(PlayerSettings::default());
        session.set_presentation(SettingsPresentation::SideDrawer);
        session.open_tab(SettingsTab::Controls);
        for _ in 0..16 {
            session.compose_with_host(w, h, &HudStats::default(), None);
        }
        #[allow(clippy::cast_possible_wrap)]
        let (x, y) = ((w - 300) as i32, (h / 2) as i32);
        session.scroll(x, y, 0.0, -37.0, w, h);
        session.compose_with_host(w, h, &HudStats::default(), None);
        session.scroll(x, y, 0.0, -37.0, w, h);
        TALLY.with_borrow_mut(std::collections::HashMap::clear);
        let window = session
            .slint
            .as_ref()
            .unwrap()
            .window_handle()
            .upgrade()
            .unwrap();
        let mut buffer = vec![Counted; (w * h) as usize];
        window.draw_if_needed(|renderer| {
            if whole {
                renderer.set_repaint_buffer_type(RepaintBufferType::NewBuffer);
            }
            renderer.render(&mut buffer, w as usize);
        });
        let mut rows: Vec<_> = TALLY.with_borrow(|t| t.iter().map(|(k, v)| (*k, *v)).collect());
        rows.sort_by_key(|(_, pixels)| std::cmp::Reverse(*pixels));
        let sum = |fill: bool| {
            rows.iter()
                .filter(|((f, _), _)| *f == fill)
                .map(|(_, n)| n)
                .sum::<u64>()
        };
        println!(
            "whole window: {whole}; blended {} filled {}",
            sum(false),
            sum(true)
        );
        for ((fill, rgba), pixels) in rows.iter().take(10) {
            println!(
                "  {} {rgba:?} {pixels}",
                if *fill { "fill " } else { "blend" }
            );
        }
    }
}
