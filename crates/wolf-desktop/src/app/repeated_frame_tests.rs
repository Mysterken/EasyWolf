//! The window's pixels with repeated frames left out, against those of presenting at every
//! redraw: the settings opening over a game, a window resize, a fade and a still scene.

use winit::dpi::PhysicalSize;
use wolf_core::picture::{PictureAction, PictureChange, PictureCommand, PictureSource};
use wolf_host::HudMode;

use super::present_gate::PresentState;
use super::redraw::present_state;
use super::tests::{Rig, rig};
use super::*;
use crate::wgpu_presenter::ScaleLook;

/// A window of a software presenter that only presents what the gate lets through.
struct Window {
    rig: Rig,
    size: PhysicalSize<u32>,
    screen: Vec<u32>,
    presented: u32,
    redraws: u32,
}

impl Window {
    fn new() -> Self {
        let mut rig = rig("repeated-frames");
        // Nothing drawn here may depend on when it is drawn.
        rig.app.host.frame_interpolation = false;
        Self {
            rig,
            size: PhysicalSize::new(800, 600),
            screen: Vec::new(),
            presented: 0,
            redraws: 0,
        }
    }

    /// Plays `redraws` redraws as the tick timer asks for them, comparing the window after each.
    fn play(&mut self, redraws: u32, scene: &str) {
        for redraw in 0..redraws {
            self.redraw(&format!("{scene}, redraw {redraw}"));
        }
    }

    fn redraw(&mut self, at: &str) {
        let app = &mut self.rig.app;
        app.present_gate.tick_redraw_requested();
        app.present_gate.begin_redraw();
        if !app.session.freezes_game() {
            app.host.step();
        }
        app.draw_frame();
        let (width, height) = (self.size.width, self.size.height);
        let stats = app.host.overlay_stats(false);
        app.session
            .compose_with_host(width, height, &stats, Some(&app.host));
        let state: PresentState = present_state(
            &app.host,
            &app.session,
            (width, height),
            ScaleLook::default(),
            app.session.settings().vsync_mode,
        );
        let mut shown = vec![0; (width * height) as usize];
        compose_window(
            &mut shown,
            self.size,
            app.host.shown_frame(),
            app.session.layer(),
        );
        if !app.present_gate.skips(&state, false) {
            self.screen.clone_from(&shown);
            app.present_gate.record(
                state,
                PresentTiming {
                    shown: true,
                    ..PresentTiming::default()
                },
            );
            self.presented += 1;
        }
        self.redraws += 1;
        assert!(self.screen == shown, "the window is stale: {at}");
    }

    fn text(&mut self, id: i32, text: &str, x: i32, y: i32, delay: u32, opacity: Option<i32>) {
        let change = PictureChange {
            x: Some(x),
            y: Some(y),
            opacity,
            ..PictureChange::default()
        };
        let action = if text.is_empty() {
            PictureAction::Move(change)
        } else {
            PictureAction::Show {
                source: PictureSource::Text(wolf_core::text_codes::expand(text, |_, _| None)),
                change,
            }
        };
        self.rig
            .app
            .host
            .events
            .world
            .pictures
            .apply(PictureCommand {
                ids: (id, id),
                delay,
                action,
            });
    }
}

#[test]
fn the_window_is_never_stale_with_repeated_frames_left_out() {
    let mut window = Window::new();
    window.text(1, "A still line", 20, 20, 0, None);
    window.play(60, "a still scene");
    assert!(window.presented < 10, "{} presented", window.presented);

    window.text(2, ".", 630, 470, 0, None);
    window.play(30, "one small thing changes");

    window.rig.app.session.toggle();
    window.play(30, "the settings open over the game");
    window.size = PhysicalSize::new(1000, 700);
    window.play(20, "the window is resized under the settings");
    window.rig.app.session.toggle();
    window.play(60, "the settings close");
    window.size = PhysicalSize::new(640, 480);
    window.play(20, "the window is resized");

    window.text(1, "", 20, 20, 30, Some(0));
    window.play(60, "a fade");

    let mut settings = window.rig.app.session.settings().clone();
    settings.hud_mode = HudMode::Detailed;
    window.rig.app.session.adopt(settings);
    window.play(20, "the developer figures");

    assert!(
        window.presented < window.redraws / 2,
        "{} of {}",
        window.presented,
        window.redraws
    );
}
