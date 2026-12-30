use super::*;
use pretty_assertions::assert_eq;
use std::cell::Cell;
use std::rc::Rc;
use wolf_core::{InputSnapshot, TextInputRequest};
use wolf_host::update_check::is_project_link;
use wolf_host::{AssetLoader, CameraSmoothing, PortraitPosition, ScaleMode, TextEntry};
use wolf_host_ui::LauncherSpot;

const W: u32 = 2400;
const H: u32 = 1080;

fn app() -> MobileApp {
    let mut app = MobileApp::new(EngineHost::new(AssetLoader::load_from(None)), 60);
    app.on_resize(PhysicalSize::new(W, H));
    app
}

#[test]
fn trim_levels_map_to_the_pressure_they_ask_for() {
    use MemoryPressureLevel::{Critical, Hidden, Moderate};
    // TRIM_MEMORY_RUNNING_MODERATE, RUNNING_LOW, RUNNING_CRITICAL, UI_HIDDEN, BACKGROUND,
    // MODERATE, COMPLETE.
    for (level, want) in [
        (5, Some(Moderate)),
        (10, Some(Critical)),
        (15, Some(Critical)),
        (20, Some(Hidden)),
        (40, Some(Hidden)),
        (60, Some(Hidden)),
        (80, Some(Hidden)),
        (i32::MAX, Some(Hidden)),
        (0, None),
        (4, None),
        (-1, None),
        (i32::MIN, None),
        (16, None),
        (19, None),
    ] {
        assert_eq!(memory_pressure_for_trim_level(level), want, "{level}");
    }
}

#[test]
fn a_trim_memory_event_drops_the_pictures_the_game_is_not_showing() {
    let mut app = app();
    let cache = |app: &mut MobileApp| {
        let texture = wolf_render::Texture::from_rgba(1, 1, vec![wolf_render::Color::WHITE]);
        app.host
            .picture_textures_mut()
            .insert("Picture/A.png".to_owned(), texture.unwrap());
    };
    cache(&mut app);
    // A level that asks for nothing leaves the cache alone.
    app.on_trim_memory(0);
    app.on_trim_memory(16);
    assert_eq!(app.host.picture_textures().len(), 1);
    app.on_trim_memory(15);
    assert!(app.host.picture_textures().is_empty(), "critical");
    cache(&mut app);
    app.on_trim_memory(20);
    assert!(app.host.picture_textures().is_empty(), "hidden");
    cache(&mut app);
    // Moderate drops what was never shown, too.
    app.on_trim_memory(5);
    assert!(app.host.picture_textures().is_empty(), "moderate");
}

#[test]
fn the_system_bars_are_hidden_again_on_focus_gain_and_a_new_screen_size() {
    let mut app = app();
    let hidden = Rc::new(Cell::new(0));
    let count = hidden.clone();
    app.set_system_ui(move || count.set(count.get() + 1));
    app.on_focus(true);
    assert_eq!(hidden.get(), 1);
    app.on_focus(false);
    assert_eq!(hidden.get(), 1, "nothing to hide while unfocused");
    app.on_resize(PhysicalSize::new(H, W));
    assert_eq!(hidden.get(), 2, "rotated or folded");
}

#[test]
fn a_tap_on_the_top_row_of_the_whole_screen_reaches_the_game() {
    // With the bars hidden the window is the display: its first pixel row is the game's.
    let mut app = rendered();
    let top = app.map_point(900.0, 0.0).expect("on the screen");
    assert!(top.inside);
    assert_eq!(top.position.1, 0);
    let bottom = app
        .map_point(900.0, f64::from(H) - 1.0)
        .expect("on the screen");
    assert!(bottom.inside);
    assert_eq!(bottom.position.1, app.host().framebuffer.height as i32 - 1);
    app.on_touch(1, TouchPhase::Started, 900.0, 0.0);
    hold(&mut app);
    assert!(app.host().input.mouse.left);
    assert_eq!(app.host().input.mouse.y, 0);
}

#[test]
fn a_window_that_grew_without_a_resize_event_is_found() {
    let none = PhysicalSize::new(0, 0);
    let screen = PhysicalSize::new(W, H);
    assert_eq!(unreported_size(none, screen), Some(screen));
    assert_eq!(unreported_size(none, none), None, "still no geometry");
    assert_eq!(unreported_size(screen, screen), None, "already bound");
    assert_eq!(
        unreported_size(PhysicalSize::new(W, 0), screen),
        Some(screen)
    );
}

mod identities;
mod shortcuts;

/// Runs the one tick that is next due.
fn tick(app: &mut MobileApp) -> TickReport {
    let due = app.timestep.next_tick();
    app.tick(due)
}

/// The ticks after which a finger resting on the game holds the left button: at 60 Hz, the
/// first to be past [`wolf_host::TOUCH_HOLD_DELAY`].
const HOLD_TICKS: u32 = 8;

/// Runs the ticks that turn a finger resting on the game into a held left button.
fn hold(app: &mut MobileApp) -> TickReport {
    run_ticks(app, HOLD_TICKS - 1);
    tick(app)
}

fn open_input_box(app: &mut MobileApp, cancellable: bool) {
    app.host.text_entry = Some(TextEntry::new(&TextInputRequest {
        max_chars: 8,
        initial: None,
        cancellable,
    }));
}

fn back() -> Key {
    Key::Named(NamedKey::BrowserBack)
}

#[test]
fn a_tap_beside_the_buttons_of_the_input_box_asks_for_the_keyboard_again() {
    let mut app = app();
    open_input_box(&mut app, true);
    app.keyboard_change();
    tap_at(&mut app, (1200.0, 100.0));
    assert_eq!(app.keyboard_change(), Some(true));
    assert!(app.host().text_entry.is_some());
}

#[test]
fn touches_reach_the_engine_on_the_next_tick() {
    let mut app = app();
    let confirm = app.tracker().layout().confirm;
    app.on_touch(1, TouchPhase::Started, confirm.x, confirm.y);
    let report = tick(&mut app);
    assert!(report.ticks > 0);
    assert!(app.host().input.action);
    app.on_touch(1, TouchPhase::Ended, confirm.x, confirm.y);
    tick(&mut app);
    assert_eq!(app.host().input, InputSnapshot::default());
}

/// An app that has drawn a frame, so the viewport the surface presents
/// the game in is known.
fn rendered() -> MobileApp {
    let mut app = app();
    app.host.render();
    app
}

/// Where the game is drawn on the app's screen, as the player's settings place it.
fn game_view(app: &MobileApp) -> Viewport {
    let frame = app.host().presentation();
    let settings = app.session.settings();
    Viewport::for_mode(
        settings.scale_mode,
        settings.portrait_position,
        frame.width,
        frame.height,
        app.screen.0,
        app.screen.1,
    )
    .below(app.game_top(), app.screen.0, app.screen.1)
}

/// The screen position of logical game pixel `(x, y)`'s centre, under the
/// viewport the surface is presented in.
fn screen_of(app: &MobileApp, (x, y): (f64, f64)) -> (f64, f64) {
    let view = game_view(app);
    let logical = (
        f64::from(app.host().framebuffer.width),
        f64::from(app.host().framebuffer.height),
    );
    (
        f64::from(view.x) + (x + 0.5) * f64::from(view.width) / logical.0,
        f64::from(view.y) + (y + 0.5) * f64::from(view.height) / logical.1,
    )
}

/// A point on the game that no control of the gamepad covers.
const GAME: (f64, f64) = (100.0, 20.0);

#[test]
fn a_tap_on_the_game_is_a_two_tick_click_at_the_pixel_under_the_finger() {
    let mut app = rendered();
    let (x, y) = screen_of(&app, GAME);
    app.on_touch(1, TouchPhase::Started, x, y);
    let down = mouse_over(&mut app, 3);
    assert!(down.iter().all(|mouse| !mouse.left && mouse.inside));
    app.on_touch(1, TouchPhase::Ended, x, y);
    let lifted = mouse_over(&mut app, 3);
    let left: Vec<bool> = lifted.iter().map(|mouse| mouse.left).collect();
    assert_eq!(left, [true, true, false]);
    for mouse in &lifted[..2] {
        assert_eq!((f64::from(mouse.x), f64::from(mouse.y)), GAME);
        assert!(mouse.inside);
    }
}

#[test]
fn a_held_finger_is_the_left_button_at_the_pixel_under_it() {
    let mut app = rendered();
    let (x, y) = screen_of(&app, GAME);
    app.on_touch(1, TouchPhase::Started, x, y);
    hold(&mut app);
    let mouse = app.host().input.mouse;
    assert_eq!(
        (mouse.left, mouse.right, mouse.middle),
        (true, false, false)
    );
    assert_eq!((f64::from(mouse.x), f64::from(mouse.y)), GAME);
    // Sliding follows the finger; lifting lets go.
    let (x, y) = screen_of(&app, (120.0, 30.0));
    app.on_touch(1, TouchPhase::Moved, x, y);
    tick(&mut app);
    assert_eq!(
        (app.host().input.mouse.x, app.host().input.mouse.y),
        (120, 30)
    );
    app.on_touch(1, TouchPhase::Ended, x, y);
    tick(&mut app);
    assert!(!app.host().input.mouse.left);
}

/// Runs `ticks` ticks, returning the mouse each one saw.
fn mouse_over(app: &mut MobileApp, ticks: usize) -> Vec<wolf_core::MouseState> {
    (0..ticks)
        .map(|_| {
            tick(app);
            app.host().input.mouse
        })
        .collect()
}

#[test]
fn a_finger_resting_on_the_game_for_half_a_second_is_one_right_click() {
    let mut app = rendered();
    let (x, y) = screen_of(&app, GAME);
    app.on_touch(1, TouchPhase::Started, x, y);
    let first = mouse_over(&mut app, 29);
    let (hover, held) = first.split_at(HOLD_TICKS as usize - 1);
    assert!(hover.iter().all(|mouse| !mouse.left && !mouse.right));
    assert!(held.iter().all(|mouse| mouse.left && !mouse.right));
    let rest = mouse_over(&mut app, 10);
    assert!(
        rest.iter().all(|mouse| mouse.right && !mouse.left),
        "{rest:?}"
    );
    assert_eq!((f64::from(rest[0].x), f64::from(rest[0].y)), GAME);
    // Moving afterwards fires nothing more; lifting lets go.
    let (x, y) = screen_of(&app, (150.0, 90.0));
    app.on_touch(1, TouchPhase::Moved, x, y);
    let moved = mouse_over(&mut app, 3);
    assert!(moved.iter().all(|mouse| mouse.right && !mouse.left));
    assert_eq!((moved[0].x, moved[0].y), (150, 90));
    app.on_touch(1, TouchPhase::Ended, x, y);
    let lifted = mouse_over(&mut app, 2);
    assert!(lifted.iter().all(|mouse| !mouse.right && !mouse.left));
}

/// A message typed out on the running game, as an event would show it.
fn open_message(app: &mut MobileApp) {
    use wolf_parsers::{EventCommand, WolfString};
    let message = EventCommand {
        command_type: 101,
        int_args: Vec::new(),
        branch_depth: 0,
        str_args: vec![WolfString::new("Welcome, traveller!")],
        route: None,
    };
    let scope = wolf_core::EventScope {
        map_id: 1,
        event_id: wolf_core::NO_MAP_EVENT,
    };
    app.host.events.interpreter.start(scope, &[message]);
    for _ in 0..100 {
        tick(app);
    }
    assert!(app.host().events.shown_message().is_some());
}

/// Taps `at` (logical game pixels) with `fingers` fingers together.
fn tap(app: &mut MobileApp, at: (f64, f64), fingers: u64) {
    let (x, y) = screen_of(app, at);
    for id in 1..=fingers {
        app.on_touch(id, TouchPhase::Started, x + 4.0 * id as f64, y);
    }
    tick(app);
    for id in 1..=fingers {
        app.on_touch(id, TouchPhase::Ended, x + 4.0 * id as f64, y);
    }
    tick(app);
}

fn middle_of_the_message(app: &MobileApp) -> (f64, f64) {
    let (left, top, width, height) = app.host().message_window_box().unwrap();
    (
        f64::from(left) + f64::from(width) / 2.0,
        f64::from(top) + f64::from(height) / 2.0,
    )
}

#[test]
fn a_tap_anywhere_confirms_a_message_for_a_game_that_ignores_the_mouse() {
    // Anywhere on the game, not only on the window.
    let mut app = rendered();
    open_message(&mut app);
    tap(&mut app, (100.0, 20.0), 1);
    assert_eq!(app.host().events.shown_message(), None);
    let mut app = rendered();
    open_message(&mut app);
    let inside = middle_of_the_message(&app);
    tap(&mut app, inside, 1);
    assert_eq!(app.host().events.shown_message(), None);
}

#[test]
fn a_two_finger_tap_is_a_cancel_press() {
    let mut app = rendered();
    open_message(&mut app);
    tap(&mut app, (100.0, 20.0), 2);
    assert_eq!(app.host().events.shown_message(), None);
}

#[test]
fn a_two_finger_tap_is_a_two_tick_right_click_unless_the_setting_is_off() {
    for on in [true, false] {
        let mut app = rendered();
        app.session.replace_settings(PlayerSettings {
            two_finger_cancel: on,
            ..PlayerSettings::default()
        });
        tick(&mut app);
        let (x, y) = screen_of(&app, GAME);
        app.on_touch(1, TouchPhase::Started, x, y);
        app.on_touch(2, TouchPhase::Started, x + 40.0, y);
        tick(&mut app);
        app.on_touch(1, TouchPhase::Ended, x, y);
        app.on_touch(2, TouchPhase::Ended, x + 40.0, y);
        let lifted = mouse_over(&mut app, 3);
        let right: Vec<bool> = lifted.iter().map(|mouse| mouse.right).collect();
        assert_eq!(right, [on, on, false], "setting {on}");
        assert!(lifted.iter().all(|mouse| !mouse.left), "setting {on}");
    }
}

#[test]
fn a_tap_shorter_than_a_tick_is_still_one_click() {
    let mut app = rendered();
    let (x, y) = screen_of(&app, GAME);
    app.on_touch(1, TouchPhase::Started, x, y);
    app.on_touch(1, TouchPhase::Ended, x, y);
    let left: Vec<bool> = mouse_over(&mut app, 3)
        .iter()
        .map(|mouse| mouse.left)
        .collect();
    assert_eq!(left, [true, true, false], "two ticks, no more");
}

#[test]
fn a_tap_in_the_margin_beside_the_game_is_no_click() {
    // 2400 x 1080 holds a 4:3 game with bars at the sides.
    let mut app = rendered();
    app.on_touch(1, TouchPhase::Started, 100.0, 540.0);
    tick(&mut app);
    assert!(!app.host().input.mouse.left);
    // Sliding onto the game does not start one.
    let (x, y) = screen_of(&app, GAME);
    app.on_touch(1, TouchPhase::Moved, x, y);
    tick(&mut app);
    assert!(!app.host().input.mouse.left);
}

#[test]
fn a_finger_on_a_control_of_the_gamepad_is_not_the_mouse() {
    // A 1280 x 720 screen: the game fills 960 x 720 and the D-pad is
    // drawn over its left edge.
    let mut app = rendered();
    app.on_resize(PhysicalSize::new(1280, 720));
    let dpad = app.tracker().layout().dpad;
    let (x, y) = (dpad.x + dpad.radius * 0.5, dpad.y);
    assert!(
        app.map_point(x, y).is_some_and(|at| at.inside),
        "over the game"
    );
    app.on_touch(1, TouchPhase::Started, x, y);
    hold(&mut app);
    assert!(app.host().input.right);
    assert!(!app.host().input.mouse.left);
    // Sliding onto the rest of the game does not make it one.
    let (gx, gy) = screen_of(&app, GAME);
    app.on_touch(1, TouchPhase::Moved, gx, gy);
    hold(&mut app);
    assert!(!app.host().input.mouse.left);
    // A finger on the game still is, while the thumb steers.
    app.on_touch(2, TouchPhase::Started, gx, gy);
    hold(&mut app);
    assert!(app.host().input.mouse.left);
    assert!(app.host().input.up);
}

#[test]
fn a_three_finger_tap_steps_the_hud_through_its_tabs() {
    use wolf_render::HudTab;
    let mut app = rendered();
    let fingers = [(50.0, 50.0), (120.0, 60.0), (200.0, 100.0)].map(|at| screen_of(&app, at));
    let tabs: Vec<HudTab> = (0..6)
        .map(|_| {
            for (id, at) in (1..).zip(fingers) {
                app.on_touch(id, TouchPhase::Started, at.0, at.1);
            }
            tick(&mut app);
            for (id, at) in (1..).zip(fingers) {
                app.on_touch(id, TouchPhase::Ended, at.0, at.1);
            }
            app.host().hud.tab()
        })
        .collect();
    assert_eq!(
        tabs,
        [
            HudTab::Engine,
            HudTab::Pictures,
            HudTab::Variables,
            HudTab::Audio,
            HudTab::Events,
            HudTab::None
        ]
    );
}

#[test]
fn a_tap_on_the_open_panel_presses_it_and_never_reaches_the_game() {
    let mut app = rendered();
    let (w, h) = app.screen;
    app.host.hud.toggle(wolf_render::HudTab::Engine);
    // The panel is drawn before a finger can press it; its presses are served by the ticks.
    app.session
        .compose_with_host(w, h, &wolf_render::HudStats::default(), Some(&app.host));
    let center = (f64::from(w) / 2.0, f64::from(h) / 2.0);
    app.on_touch(1, TouchPhase::Started, center.0, center.1);
    hold(&mut app);
    assert!(!app.host().input.mouse.left, "the finger is the panel's");
    app.on_touch(1, TouchPhase::Ended, center.0, center.1);
    tick(&mut app);
    assert!(app.host().hud.is_open(), "a tap on the card keeps it open");

    // A tap on the backdrop outside the card closes it, on the lift.
    app.on_touch(2, TouchPhase::Started, 1.0, 1.0);
    tick(&mut app);
    assert!(app.host().hud.is_open(), "not before the finger lifts");
    app.on_touch(2, TouchPhase::Ended, 1.0, 1.0);
    tick(&mut app);
    assert!(!app.host().hud.is_open());
    assert!(app.panel_fingers.is_empty());
}

#[test]
fn dragging_on_the_open_panel_scrolls_it_without_pressing_anything() {
    let mut app = rendered();
    let (w, h) = app.screen;
    app.host.hud.toggle(wolf_render::HudTab::Engine);
    let (x, y) = (f64::from(w) / 2.0, f64::from(h) / 2.0);
    app.on_touch(1, TouchPhase::Started, x, y);
    app.on_touch(1, TouchPhase::Moved, x, y - 30.0);
    assert_eq!(app.host().hud.scroll(), 1, "a line toward the end");
    app.on_touch(1, TouchPhase::Moved, x, y - 70.0);
    assert_eq!(
        app.host().hud.scroll(),
        2,
        "and another from the new anchor"
    );
    // The lift of a drag outside the card would close the panel were it a tap.
    app.on_touch(1, TouchPhase::Ended, x, y - 70.0);
    assert!(app.host().hud.is_open());
}

#[test]
fn a_finger_that_began_before_the_panel_opened_still_lifts_for_the_game() {
    let mut app = rendered();
    let at = screen_of(&app, (50.0, 50.0));
    app.on_touch(1, TouchPhase::Started, at.0, at.1);
    hold(&mut app);
    assert!(app.host().input.mouse.left);
    // Seen for a tap's two ticks, so the lift owes no click.
    tick(&mut app);
    app.host.hud.toggle(wolf_render::HudTab::Engine);
    app.on_touch(1, TouchPhase::Ended, at.0, at.1);
    app.host.hud.close();
    tick(&mut app);
    assert!(!app.host().input.mouse.left, "the game's finger let go");
}

#[test]
fn the_panel_idles_the_game_input_while_open() {
    let mut app = rendered();
    let (w, h) = app.screen;
    app.host.hud.toggle(wolf_render::HudTab::Engine);
    app.on_touch(
        1,
        TouchPhase::Started,
        f64::from(w) / 2.0,
        f64::from(h) / 2.0,
    );
    assert_eq!(app.input(), wolf_core::InputSnapshot::default());
}

#[test]
fn back_closes_the_open_panel_before_it_opens_the_settings() {
    let mut app = rendered();
    let back = Key::Named(NamedKey::BrowserBack);
    app.host.hud.toggle(wolf_render::HudTab::Pictures);
    app.on_key(&back, None, ElementState::Pressed, false);
    assert!(!app.host().hud.is_open(), "the first Back closes the panel");
    assert!(!app.session.is_open(), "and does not open the settings");
    app.on_key(&back, None, ElementState::Released, false);

    app.on_key(&back, None, ElementState::Pressed, false);
    assert!(app.session.is_open(), "the next Back opens the settings");
}

fn key_down(app: &mut MobileApp, key: &Key) {
    app.on_key(key, None, ElementState::Pressed, false);
}

fn key_up(app: &mut MobileApp, key: &Key) {
    app.on_key(key, None, ElementState::Released, false);
}

#[test]
fn a_hardware_keyboard_or_controller_plays_the_game() {
    let mut app = rendered();
    for (key, check) in [
        (
            Key::Named(NamedKey::ArrowUp),
            (|i: &wolf_core::InputSnapshot| i.up) as fn(&wolf_core::InputSnapshot) -> bool,
        ),
        (Key::Named(NamedKey::ArrowDown), |i| i.down),
        (Key::Named(NamedKey::ArrowLeft), |i| i.left),
        (Key::Named(NamedKey::ArrowRight), |i| i.right),
        (Key::Named(NamedKey::Enter), |i| i.action),
        (Key::Named(NamedKey::Space), |i| i.action),
        (Key::Character("z".into()), |i| i.action),
        (Key::Named(NamedKey::Escape), |i| i.cancel),
        (Key::Character("x".into()), |i| i.cancel),
        (Key::Named(NamedKey::Shift), |i| i.sub),
        (Key::Character("c".into()), |i| i.sub),
    ] {
        key_down(&mut app, &key);
        assert!(check(&app.input()), "{key:?} held");
        key_up(&mut app, &key);
        assert_eq!(app.input(), wolf_core::InputSnapshot::default(), "{key:?}");
    }
}

#[test]
fn hardware_keys_join_the_touch_gamepad_and_command_123_sees_them() {
    let mut app = rendered();
    key_down(&mut app, &Key::Named(NamedKey::ArrowLeft));
    key_down(&mut app, &Key::Named(NamedKey::Enter));
    // Escape is the cancel key beside them.
    key_down(&mut app, &Key::Named(NamedKey::Escape));
    let input = app.input();
    assert!(input.left && input.action && input.cancel);
    assert_eq!(
        input.pad_buttons & 0b11,
        0b11,
        "confirm is pad button 1 and cancel pad button 2"
    );
    for code in ["ArrowLeft", "Enter", "Escape"] {
        assert!(
            input.keys.is_held(wolf_core::dik_code(code).unwrap()),
            "{code}"
        );
    }
    key_up(&mut app, &Key::Named(NamedKey::Enter));
    assert!(!app.input().action);
}

#[test]
fn the_fast_forward_key_multiplies_the_ticks_of_a_frame_when_unlocked() {
    let mut app = rendered();
    app.session.replace_settings(PlayerSettings {
        developer_options: true,
        fast_forward_speed: 3,
        ..PlayerSettings::default()
    });
    let ticks = |app: &MobileApp| app.host().tick_count;
    let before = ticks(&app);
    tick(&mut app);
    assert_eq!(ticks(&app) - before, 1);
    key_down(&mut app, &Key::Named(NamedKey::F5));
    let before = ticks(&app);
    tick(&mut app);
    assert_eq!(ticks(&app) - before, 3);
    key_up(&mut app, &Key::Named(NamedKey::F5));
    key_down(&mut app, &Key::Character("`".into()));
    let before = ticks(&app);
    tick(&mut app);
    assert_eq!(ticks(&app) - before, 3, "the backquote too");
    key_up(&mut app, &Key::Character("`".into()));
    app.session.replace_settings(PlayerSettings::default());
    key_down(&mut app, &Key::Named(NamedKey::F5));
    let before = ticks(&app);
    tick(&mut app);
    assert_eq!(ticks(&app) - before, 1, "locked");
}

#[test]
fn the_fast_forward_switch_multiplies_the_ticks_without_a_key_or_developer_mode() {
    let mut app = rendered();
    app.session.replace_settings(PlayerSettings {
        fast_forward_latch: true,
        fast_forward_speed: 4,
        ..PlayerSettings::default()
    });
    let before = app.host().tick_count;
    tick(&mut app);
    assert_eq!(app.host().tick_count - before, 4);
    app.session.replace_settings(PlayerSettings::default());
    let before = app.host().tick_count;
    tick(&mut app);
    assert_eq!(app.host().tick_count - before, 1, "switched off");
}

#[test]
fn the_ticks_and_frames_feed_the_pacing_line() {
    let mut app = rendered();
    tick(&mut app);
    tick(&mut app);
    assert_eq!(app.pacing.summary().ticks, 2);
    assert_eq!(app.pacing.summary().double_tick_wakes, 0);
    // A wake-up that is late by two ticks runs both: a catch-up.
    let due = app.timestep.next_tick();
    let late = due + app.timestep.elapsed(1) + Duration::from_millis(5);
    assert_eq!(app.tick(late).ticks, 2);
    let summary = app.pacing.summary();
    assert_eq!((summary.ticks, summary.double_tick_wakes), (4, 1));
    assert!(app.pacing.hud().double_ticks >= 1);
    // A frame drawn and presented is a record of the ring.
    assert!(app.draw_game_frame());
    app.pacing.end_frame(PresentTimes {
        at: app.epoch.elapsed(),
        acquire: Duration::ZERO,
        present: Duration::ZERO,
    });
    let records = app.pacing.records();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].ticks, 4);
}

#[test]
fn the_game_is_not_drawn_again_while_the_settings_hold_it_still() {
    let mut app = rendered();
    assert!(app.draw_game_frame(), "an open game draws every frame");
    assert!(app.draw_game_frame());
    app.open_game_drawer();
    assert!(app.session.freezes_game());
    assert!(
        app.draw_game_frame(),
        "once more, for the frame it freezes on"
    );
    app.host.record_draw(Duration::from_secs(1));
    for _ in 0..3 {
        assert!(!app.draw_game_frame(), "the frozen frame is left as it is");
    }
    assert_eq!(app.host.overlay_stats(false).draw_time_us, 1_000_000);
    // A new screen shape, or the extended map, shows behind the drawer.
    app.screen = (app.screen.0 + 2, app.screen.1);
    assert!(app.draw_game_frame());
    assert!(!app.draw_game_frame());
    let mut settings = app.session.settings().clone();
    settings.extend_map = !settings.extend_map;
    app.session.replace_settings(settings);
    assert!(app.draw_game_frame());
    assert!(!app.draw_game_frame());
    // Closed, the game draws again at every frame.
    app.session.close();
    assert!(app.draw_game_frame());
    assert!(app.draw_game_frame());
}

#[test]
fn the_start_button_of_a_controller_opens_and_closes_the_settings() {
    let mut app = rendered();
    let start = Key::Unidentified(NativeKey::Android(108));
    key_down(&mut app, &start);
    assert!(app.session.is_open());
    key_up(&mut app, &start);
    key_down(&mut app, &start);
    assert!(!app.session.is_open(), "the second press closes them");
    key_up(&mut app, &start);
    assert!(
        !app.hardware_keys.any(),
        "the game was not given the button"
    );
}

#[test]
fn the_controller_layout_of_the_settings_swaps_the_confirm_and_cancel_buttons() {
    let mut app = rendered();
    let button_a = Key::Unidentified(NativeKey::Android(96));
    key_down(&mut app, &button_a);
    assert!(
        app.input().action && !app.input().cancel,
        "Xbox: A confirms"
    );
    key_up(&mut app, &button_a);
    app.session.replace_settings(PlayerSettings {
        pad_confirm_cancel_swap: true,
        ..PlayerSettings::default()
    });
    tick(&mut app);
    key_down(&mut app, &button_a);
    assert!(
        app.input().cancel && !app.input().action,
        "Nintendo: A cancels"
    );
    key_up(&mut app, &button_a);
}

#[test]
fn extend_map_presents_the_wider_frame_and_maps_touches_across_it() {
    let mut app = app();
    app.session.replace_settings(PlayerSettings {
        extend_map: true,
        ..PlayerSettings::default()
    });
    app.sync_extend_aspect();
    app.host.render();
    // A 2400 x 1080 screen over the 320 x 240 game: 533 columns of map, made 534.
    assert_eq!(app.host().scene_size(), (534, 240));
    // Small games draw their windows larger: the frame has the scene's shape at that scale.
    let shown = app.host().shown_frame();
    assert_eq!(shown.width * 240, 534 * shown.height);
    let middle = app.map_point(1200.0, 540.0).unwrap();
    assert!(middle.inside);
    assert!((159..=161).contains(&middle.position.0), "{middle:?}");
    assert!((119..=121).contains(&middle.position.1), "{middle:?}");
    let margin = app.map_point(200.0, 540.0).unwrap();
    assert!(margin.inside && margin.position.0 < 0, "{margin:?}");
    // Off again: the game's own frame and the plain mapping.
    app.session.replace_settings(PlayerSettings::default());
    app.sync_extend_aspect();
    app.host.render();
    assert_eq!(app.host().scene_size(), (320, 240));
}

#[test]
fn the_pointer_takes_the_long_press_time_from_the_settings() {
    let mut app = rendered();
    app.session.replace_settings(PlayerSettings {
        long_press_ms: 1500,
        ..PlayerSettings::default()
    });
    tick(&mut app);
    assert_eq!(app.pointer.long_press_ms(), 1500);
}

#[test]
fn hardware_keys_let_go_when_the_window_loses_focus_or_suspends_or_a_modal_opens() {
    let mut app = rendered();
    let held = |app: &mut MobileApp| {
        key_down(app, &Key::Named(NamedKey::ArrowRight));
        key_down(app, &Key::Character("z".into()));
        key_down(app, &Key::Named(NamedKey::Control));
        assert!(app.input().right && app.input().action);
    };
    held(&mut app);
    app.on_focus(false);
    assert_eq!(app.input(), wolf_core::InputSnapshot::default(), "focus");
    held(&mut app);
    app.suspend();
    assert_eq!(app.input(), wolf_core::InputSnapshot::default(), "suspend");
    held(&mut app);
    key_down(&mut app, &Key::Named(NamedKey::F2));
    assert!(app.session.is_open());
    assert_eq!(app.input(), wolf_core::InputSnapshot::default(), "modal");
    // The release that arrives meanwhile is harmless.
    key_up(&mut app, &Key::Named(NamedKey::ArrowRight));
    assert_eq!(app.input(), wolf_core::InputSnapshot::default());
}

#[test]
fn the_modal_takes_the_keys_the_game_would_have() {
    let mut app = rendered();
    key_down(&mut app, &Key::Named(NamedKey::F2));
    assert!(app.session.is_open());
    key_down(&mut app, &Key::Named(NamedKey::ArrowDown));
    key_down(&mut app, &Key::Named(NamedKey::Enter));
    assert_eq!(app.input(), wolf_core::InputSnapshot::default());
}

#[test]
fn alt_ctrl_held_is_no_clip_for_the_host_only_when_unlocked() {
    let mut app = rendered();
    let held = |app: &mut MobileApp| {
        app.apply_settings();
        app.host.events.world.no_clip
    };
    assert!(!held(&mut app));
    key_down(&mut app, &Key::Named(NamedKey::Control));
    key_down(&mut app, &Key::Named(NamedKey::Alt));
    assert!(!held(&mut app), "locked developer gate");
    app.session.replace_settings(PlayerSettings {
        developer_options: true,
        ..PlayerSettings::default()
    });
    assert!(held(&mut app));
    key_up(&mut app, &Key::Named(NamedKey::Alt));
    assert!(!held(&mut app), "a bare Ctrl is the game's");
    let ctrl = wolf_core::dik_code("ControlLeft").unwrap();
    assert!(app.input().keys.is_held(ctrl));
    key_up(&mut app, &Key::Named(NamedKey::Control));
    assert!(!app.input().keys.is_held(ctrl));
}

#[test]
fn the_function_keys_open_the_panels_and_f12_returns_to_the_title() {
    use wolf_render::HudTab;
    let mut app = rendered();
    for (key, tab) in [
        (NamedKey::F1, HudTab::Engine),
        (NamedKey::F3, HudTab::Pictures),
        (NamedKey::F4, HudTab::Variables),
    ] {
        key_down(&mut app, &Key::Named(key));
        key_up(&mut app, &Key::Named(key));
        assert_eq!(app.host().hud.tab(), tab, "{key:?}");
        // The same key again closes it.
        key_down(&mut app, &Key::Named(key));
        key_up(&mut app, &Key::Named(key));
        assert!(!app.host().hud.is_open(), "{key:?} again");
    }
    key_down(&mut app, &Key::Named(NamedKey::F9));
    assert_eq!(app.host().hud.tab(), HudTab::Variables);
    // A held key repeats nothing.
    app.on_key(&Key::Named(NamedKey::F9), None, ElementState::Pressed, true);
    assert_eq!(app.host().hud.tab(), HudTab::Variables);
    app.host.hud.close();
    let returns = app.host().title_returns;
    key_down(&mut app, &Key::Named(NamedKey::F12));
    assert_eq!(app.host().title_returns, returns.wrapping_add(1));
    app.on_key(
        &Key::Named(NamedKey::F12),
        None,
        ElementState::Pressed,
        true,
    );
    assert_eq!(app.host().title_returns, returns.wrapping_add(1), "once");
    assert_eq!(
        app.input(),
        wolf_core::InputSnapshot::default(),
        "no game key"
    );
}

#[test]
fn an_open_panel_takes_the_arrows_and_page_keys_and_escape_closes_it() {
    use wolf_render::HudTab;
    let mut app = rendered();
    app.host.hud.toggle(HudTab::Variables);
    let page = app.host().hud.page();
    key_down(&mut app, &Key::Named(NamedKey::PageDown));
    key_up(&mut app, &Key::Named(NamedKey::PageDown));
    assert_eq!(app.host().hud.page(), page + 1, "PageDown pages on");
    key_down(&mut app, &Key::Named(NamedKey::PageUp));
    key_up(&mut app, &Key::Named(NamedKey::PageUp));
    assert_eq!(app.host().hud.page(), page);
    // The arrows are the panel's, and a key held through the opening is not stuck.
    key_down(&mut app, &Key::Named(NamedKey::ArrowDown));
    assert_eq!(app.input(), wolf_core::InputSnapshot::default());
    key_up(&mut app, &Key::Named(NamedKey::ArrowDown));
    key_down(&mut app, &Key::Named(NamedKey::Escape));
    assert!(!app.host().hud.is_open());
    key_up(&mut app, &Key::Named(NamedKey::Escape));
    assert_eq!(app.input(), wolf_core::InputSnapshot::default());
    // With the panel closed, Escape is the game's cancel again.
    key_down(&mut app, &Key::Named(NamedKey::Escape));
    assert!(app.input().cancel);
}

#[test]
fn the_modal_covers_the_panel_for_touches() {
    let mut app = rendered();
    let (w, h) = app.screen;
    app.host.hud.toggle(wolf_render::HudTab::Engine);
    app.session.toggle();
    app.on_touch(
        1,
        TouchPhase::Started,
        f64::from(w) / 2.0,
        f64::from(h) / 2.0,
    );
    assert!(app.panel_fingers.is_empty(), "the modal owns the finger");
    assert!(app.session.is_open());
}

#[test]
fn a_three_finger_hud_tap_never_clicks_the_game() {
    let mut app = rendered();
    let fingers = [(50.0, 50.0), (120.0, 60.0), (200.0, 100.0)].map(|at| screen_of(&app, at));
    for (id, at) in (1..).zip(fingers) {
        app.on_touch(id, TouchPhase::Started, at.0, at.1);
    }
    hold(&mut app);
    assert!(!app.host().input.mouse.left, "three fingers down");
    for (id, at) in (1..).zip(fingers) {
        app.on_touch(id, TouchPhase::Ended, at.0, at.1);
        tick(&mut app);
        assert!(!app.host().input.mouse.left, "finger {id} up");
    }
    assert_eq!(app.host().hud.tab(), wolf_render::HudTab::Engine);
    // The panel is open now, and owns the next finger.
    app.on_touch(4, TouchPhase::Started, fingers[0].0, fingers[0].1);
    tick(&mut app);
    assert!(!app.host().input.mouse.left);
    app.on_touch(4, TouchPhase::Ended, fingers[0].0, fingers[0].1);
    // With the panel closed the next single finger is a click again.
    app.host.hud.close();
    app.on_touch(5, TouchPhase::Started, fingers[0].0, fingers[0].1);
    hold(&mut app);
    assert!(app.host().input.mouse.left);
}

#[test]
fn three_fingers_swiped_down_open_the_settings_and_never_the_hud() {
    let mut app = rendered();
    let fingers = [(50.0, 50.0), (200.0, 60.0), (400.0, 40.0)].map(|at| screen_of(&app, at));
    for (id, at) in (1..).zip(fingers) {
        app.on_touch(id, TouchPhase::Started, at.0, at.1);
    }
    tick(&mut app);
    assert!(!app.session.is_open(), "three fingers resting");
    for (id, at) in (1..).zip(fingers) {
        app.on_touch(id, TouchPhase::Moved, at.0, at.1 + 300.0);
    }
    assert!(app.session.is_open());
    assert!(app.game_fingers.is_empty() && !app.pointer.mouse().left);
    for (id, at) in (1..).zip(fingers) {
        app.on_touch(id, TouchPhase::Ended, at.0, at.1 + 300.0);
        tick(&mut app);
    }
    assert!(app.session.is_open());
    assert!(!app.host().hud.is_open(), "no three-finger tap");
}

#[test]
fn the_first_finger_on_the_game_drives_the_mouse_alone() {
    let mut app = rendered();
    let first = screen_of(&app, (50.0, 50.0));
    let second = screen_of(&app, (200.0, 100.0));
    app.on_touch(1, TouchPhase::Started, first.0, first.1);
    hold(&mut app);
    app.on_touch(2, TouchPhase::Started, second.0, second.1);
    app.on_touch(2, TouchPhase::Moved, second.0 + 5.0, second.1);
    tick(&mut app);
    let mouse = app.host().input.mouse;
    assert_eq!((mouse.left, mouse.x, mouse.y), (true, 50, 50));
    // Lifting the first lets go; the second does not take over.
    app.on_touch(1, TouchPhase::Ended, first.0, first.1);
    tick(&mut app);
    tick(&mut app);
    assert!(!app.host().input.mouse.left);
    app.on_touch(2, TouchPhase::Moved, second.0, second.1);
    tick(&mut app);
    assert!(!app.host().input.mouse.left);
}

/// A game at rest with the on-screen gamepad as `layout` has it.
fn at_rest_with_pad(layout: wolf_host::PadLayout) -> MobileApp {
    let mut app = rendered();
    app.session.adopt(PlayerSettings {
        pad_layout: layout,
        ..app.player_settings().clone()
    });
    app.apply_settings();
    run_ticks(&mut app, 30);
    app
}

/// Where the invisible joystick tests land their finger: on the map, away from the hero.
fn on_the_map(app: &MobileApp) -> (f64, f64) {
    screen_of(app, (240.0, 130.0))
}

/// The directions the next tick sees, as `(up, down, left, right)`.
fn next_directions(app: &mut MobileApp) -> (bool, bool, bool, bool) {
    tick(app);
    let input = app.host().input;
    (input.up, input.down, input.left, input.right)
}

const NO_DIRECTION: (bool, bool, bool, bool) = (false, false, false, false);
const DOWN: (bool, bool, bool, bool) = (false, true, false, false);

#[test]
fn a_one_finger_drag_with_the_gamepad_hidden_steers_and_cancels_the_tap_walk() {
    let mut app = at_rest_with_pad(wolf_host::PadLayout::Off);
    let (x, y) = on_the_map(&app);
    app.on_touch(1, TouchPhase::Started, x, y);
    hold(&mut app);
    assert!(
        app.host().is_tap_walking(),
        "a held landing walks, as a click"
    );
    app.on_touch(1, TouchPhase::Moved, x, y + 150.0);
    assert!(!app.host().is_tap_walking(), "the drag takes over");
    assert_eq!(next_directions(&mut app), DOWN);
    let down = wolf_core::dik_code("ArrowDown").unwrap();
    assert!(app.host().input.keys.is_held(down), "command 123 too");
    // Eight ways around the place it landed, and nothing near that place.
    for ((dx, dy), want) in [
        ((150.0, 150.0), (false, true, false, true)),
        ((150.0, 0.0), (false, false, false, true)),
        ((-150.0, 0.0), (false, false, true, false)),
        ((-150.0, -150.0), (true, false, true, false)),
        ((0.0, -150.0), (true, false, false, false)),
        ((10.0, -10.0), NO_DIRECTION),
        ((0.0, 150.0), DOWN),
    ] {
        app.on_touch(1, TouchPhase::Moved, x + dx, y + dy);
        assert_eq!(next_directions(&mut app), want, "{dx} {dy}");
        assert!(!app.host().is_tap_walking(), "{dx} {dy}");
    }
    app.on_touch(1, TouchPhase::Ended, x, y + 150.0);
    assert_eq!(next_directions(&mut app), NO_DIRECTION);
    assert!(!app.host().is_tap_walking(), "the lift walks nowhere");
}

#[test]
fn the_invisible_joystick_moves_the_hero() {
    let mut app = at_rest_with_pad(wolf_host::PadLayout::Off);
    let start = (app.host().player.tile_x, app.host().player.tile_y);
    let (x, y) = on_the_map(&app);
    app.on_touch(1, TouchPhase::Started, x, y);
    // Flicked before any tick: no walk starts toward the place it landed.
    app.on_touch(1, TouchPhase::Moved, x - 150.0, y);
    run_ticks(&mut app, 30);
    assert!(!app.host().is_tap_walking());
    assert_eq!(app.host().player.tile_y, start.1);
    assert!(app.host().player.tile_x < start.0);
}

#[test]
fn a_drag_with_the_gamepad_shown_is_no_joystick() {
    let mut app = at_rest_with_pad(wolf_host::PadLayout::Classic);
    let (x, y) = on_the_map(&app);
    app.on_touch(1, TouchPhase::Started, x, y);
    hold(&mut app);
    app.on_touch(1, TouchPhase::Moved, x, y + 150.0);
    assert_eq!(next_directions(&mut app), NO_DIRECTION);
    assert!(app.host().is_tap_walking(), "the tap walk goes on");
}

#[test]
fn a_second_finger_ends_the_invisible_joystick_until_both_lift() {
    let mut app = at_rest_with_pad(wolf_host::PadLayout::Off);
    let (x, y) = on_the_map(&app);
    app.on_touch(1, TouchPhase::Started, x, y);
    app.on_touch(1, TouchPhase::Moved, x, y + 150.0);
    assert_eq!(next_directions(&mut app), DOWN);
    app.on_touch(2, TouchPhase::Started, x + 200.0, y);
    assert_eq!(next_directions(&mut app), NO_DIRECTION);
    app.on_touch(2, TouchPhase::Ended, x + 200.0, y);
    app.on_touch(1, TouchPhase::Moved, x, y + 200.0);
    assert_eq!(next_directions(&mut app), NO_DIRECTION);
    app.on_touch(1, TouchPhase::Ended, x, y + 200.0);
    app.on_touch(3, TouchPhase::Started, x, y);
    app.on_touch(3, TouchPhase::Moved, x, y + 150.0);
    assert_eq!(next_directions(&mut app), DOWN, "a new drag steers");
}

#[test]
fn a_message_takes_the_drag_from_the_invisible_joystick() {
    let mut app = at_rest_with_pad(wolf_host::PadLayout::Off);
    let (x, y) = on_the_map(&app);
    app.on_touch(1, TouchPhase::Started, x, y);
    app.on_touch(1, TouchPhase::Moved, x, y + 150.0);
    assert_eq!(next_directions(&mut app), DOWN);
    open_message(&mut app);
    assert_eq!(next_directions(&mut app), NO_DIRECTION);
    // The finger that stayed down does not walk the hero off once the message is gone.
    let enter = Key::Named(NamedKey::Enter);
    key_down(&mut app, &enter);
    run_ticks(&mut app, 3);
    key_up(&mut app, &enter);
    run_ticks(&mut app, 30);
    assert_eq!(app.host().events.shown_message(), None);
    app.on_touch(1, TouchPhase::Moved, x, y + 200.0);
    assert_eq!(next_directions(&mut app), NO_DIRECTION);

    // A drag that begins on a message is none either.
    let mut app = at_rest_with_pad(wolf_host::PadLayout::Off);
    open_message(&mut app);
    app.on_touch(1, TouchPhase::Started, x, y);
    app.on_touch(1, TouchPhase::Moved, x, y + 150.0);
    assert_eq!(next_directions(&mut app), NO_DIRECTION);
}

#[test]
fn a_game_that_reads_the_mouse_gets_no_invisible_joystick() {
    let mut app = at_rest_with_pad(wolf_host::PadLayout::Off);
    let (x, y) = on_the_map(&app);
    app.host.events.world.mouse_polled = true;
    app.on_touch(1, TouchPhase::Started, x, y);
    app.on_touch(1, TouchPhase::Moved, x, y + 150.0);
    assert!(!app.input().down);
}

#[test]
fn a_cancelled_touch_or_a_suspend_lets_go_of_the_mouse() {
    let mut app = rendered();
    let (x, y) = screen_of(&app, GAME);
    app.on_touch(1, TouchPhase::Started, x, y);
    hold(&mut app);
    assert!(app.host().input.mouse.left);
    app.on_touch(1, TouchPhase::Cancelled, x, y);
    tick(&mut app);
    assert!(!app.host().input.mouse.left);
    app.on_touch(2, TouchPhase::Started, x, y);
    app.suspend();
    assert_eq!(app.host().input, InputSnapshot::default());
    tick(&mut app);
    assert!(!app.host().input.mouse.left);
}

#[test]
fn an_input_box_takes_the_touches_and_lets_go_of_the_mouse() {
    let mut app = rendered();
    let (x, y) = screen_of(&app, GAME);
    app.on_touch(1, TouchPhase::Started, x, y);
    hold(&mut app);
    assert!(app.host().input.mouse.left);
    // The box opens during a tick: the finger on the game is let go.
    open_input_box(&mut app, true);
    assert_eq!(app.follow_text_entry(false), Some(true));
    assert!(!app.input().mouse.left);
    // A tap while the box is open is not a click.
    app.on_touch(2, TouchPhase::Started, x, y);
    assert!(!app.input().mouse.left);
}

#[test]
fn a_cancelled_touch_lifts_the_finger() {
    let mut app = app();
    let cancel = app.tracker().layout().cancel;
    app.on_touch(3, TouchPhase::Started, cancel.x, cancel.y);
    app.on_touch(3, TouchPhase::Moved, cancel.x + 1.0, cancel.y);
    assert!(app.tracker().snapshot().cancel);
    app.on_touch(3, TouchPhase::Cancelled, 0.0, 0.0);
    assert!(!app.tracker().snapshot().cancel);
}

#[test]
fn nothing_ticks_before_the_schedule_is_due() {
    let mut app = app();
    assert_eq!(app.tick(Instant::now()).ticks, 0);
}

#[test]
fn escape_is_the_cancel_key_and_the_back_button_is_not() {
    let mut app = app();
    let escape = Key::Named(NamedKey::Escape);
    app.on_key(&escape, None, ElementState::Pressed, false);
    tick(&mut app);
    assert!(app.host().input.cancel);
    app.on_key(&escape, None, ElementState::Released, false);
    tick(&mut app);
    assert!(!app.host().input.cancel);
    // The system's Back button opens the settings and the game never sees it as a key.
    app.on_key(&back(), None, ElementState::Pressed, false);
    tick(&mut app);
    assert!(app.session.is_open());
    assert!(!app.host().input.cancel);
}

#[test]
fn other_keys_do_nothing_outside_the_input_box() {
    // Z, X, C, Enter, the arrows and the like are the game's keys
    // ([`crate::hardware_keys`]); a letter without a binding does nothing.
    let mut app = app();
    app.on_key(
        &Key::Character("q".into()),
        Some("q"),
        ElementState::Pressed,
        false,
    );
    tick(&mut app);
    assert_eq!(app.host().input, InputSnapshot::default());
}

#[test]
fn the_gamepad_steps_aside_while_the_input_box_is_open() {
    let mut app = app();
    let layout = *app.tracker().layout();
    let confirm = layout.confirm;
    app.on_touch(1, TouchPhase::Started, confirm.x, confirm.y);
    open_input_box(&mut app, true);
    assert_eq!(app.follow_text_entry(false), Some(true));
    assert!(app.tracker().is_enabled(), "the controls stay on screen");
    assert_eq!(app.tracker().snapshot(), InputSnapshot::default());
    // A touch on the D-pad or the sub button is not a game input, and
    // nothing is reported twice.
    for control in [layout.dpad, layout.sub] {
        app.on_touch(2, TouchPhase::Started, control.x, control.y);
        assert_eq!(app.tracker().snapshot(), InputSnapshot::default());
    }
    assert_eq!(app.follow_text_entry(true), None);

    app.host.text_entry = None;
    assert_eq!(app.follow_text_entry(true), Some(false));
    app.on_touch(3, TouchPhase::Started, confirm.x, confirm.y);
    assert!(app.tracker().snapshot().action);
}

#[test]
fn the_confirm_button_submits_the_input_box() {
    let mut app = app();
    open_input_box(&mut app, false);
    app.on_ime_commit("hi".into());
    let confirm = app.tracker().layout().confirm;
    app.on_touch(1, TouchPhase::Started, confirm.x, confirm.y);
    assert!(app.host().text_entry.is_none(), "the box ended");
    assert_eq!(app.tracker().snapshot(), InputSnapshot::default());
    // The lift after the box closed is harmless.
    app.on_touch(1, TouchPhase::Ended, confirm.x, confirm.y);
    assert_eq!(app.tracker().snapshot(), InputSnapshot::default());
}

#[test]
fn a_soft_keyboard_enter_character_submits_the_input_box() {
    for newline in ["\n", "\r"] {
        let mut app = app();
        open_input_box(&mut app, false);
        app.on_ime_commit("hi".into());
        key_down(&mut app, &Key::Character(newline.into()));
        assert!(app.host().text_entry.is_none(), "{newline:?} ended the box");
    }
}

#[test]
fn the_cancel_button_cancels_only_a_cancellable_input_box() {
    let mut app = app();
    let cancel = app.tracker().layout().cancel;
    open_input_box(&mut app, false);
    app.on_touch(1, TouchPhase::Started, cancel.x, cancel.y);
    assert!(app.host().text_entry.is_some());

    open_input_box(&mut app, true);
    app.on_touch(2, TouchPhase::Started, cancel.x, cancel.y);
    assert!(app.host().text_entry.is_none());
}

#[test]
fn with_the_gamepad_hidden_the_lower_quarters_submit_and_cancel_the_input_box() {
    let (right, left) = (f64::from(W) * 0.75, f64::from(W) * 0.25);
    let (low, high) = (f64::from(H) * 0.75, f64::from(H) * 0.25);
    for left_handed in [false, true] {
        let (submit, cancel) = if left_handed {
            (left, right)
        } else {
            (right, left)
        };
        let mut app = app();
        app.session.replace_settings(PlayerSettings {
            pad_layout: wolf_host::PadLayout::Off,
            left_handed,
            ..PlayerSettings::default()
        });
        tick(&mut app);
        assert!(!app.tracker().shows_controls());
        let touch = |app: &mut MobileApp, id: u64, x: f64, y: f64| {
            app.on_touch(id, TouchPhase::Started, x, y);
            app.on_touch(id, TouchPhase::Ended, x, y);
            app.host().text_entry.is_some()
        };

        open_input_box(&mut app, true);
        assert!(touch(&mut app, 1, submit, high), "the upper half is inert");
        assert!(touch(&mut app, 2, cancel, high));
        assert!(!touch(&mut app, 3, submit, low), "submitted");

        // A box that cannot be cancelled stays on the cancel quarter and leaves by the other.
        open_input_box(&mut app, false);
        assert!(touch(&mut app, 4, cancel, low), "not cancellable");
        assert!(!touch(&mut app, 5, submit, low));

        open_input_box(&mut app, true);
        app.on_ime_commit("ab".into());
        assert!(!touch(&mut app, 6, cancel, low), "cancelled");
    }
}

#[test]
fn the_wheel_over_the_game_is_the_games_or_the_open_panels() {
    use winit::event::MouseScrollDelta;
    let mut app = rendered();
    app.on_wheel(MouseScrollDelta::LineDelta(0.0, 2.0));
    assert_eq!(app.input().mouse.wheel, 2);
    tick(&mut app);
    app.on_wheel(MouseScrollDelta::PixelDelta(
        winit::dpi::PhysicalPosition::new(0.0, -20.0),
    ));
    assert_eq!(app.input().mouse.wheel, -1);
    tick(&mut app);
    assert_eq!(app.input().mouse.wheel, 0);
    // The open diagnostic panel takes the wheel.
    app.host.hud.toggle(wolf_render::HudTab::Variables);
    app.on_wheel(MouseScrollDelta::LineDelta(0.0, -3.0));
    assert_eq!(app.input().mouse.wheel, 0, "not the game's");
}

#[test]
fn a_newline_commit_submits_the_input_box() {
    let mut app = app();
    open_input_box(&mut app, true);
    app.on_ime_commit("ab".into());
    assert_eq!(app.host().text_entry.as_ref().unwrap().text(), "ab");
    app.on_ime_commit("c\n".into());
    assert!(app.host().text_entry.is_none(), "typed and submitted");

    // A bare Enter commit submits what was typed without adding a line.
    open_input_box(&mut app, true);
    app.on_ime_commit("ab".into());
    app.on_ime_commit("\r\n".into());
    assert!(app.host().text_entry.is_none());
}

#[test]
fn back_submits_an_input_box_that_cannot_be_cancelled() {
    let mut app = app();
    open_input_box(&mut app, false);
    app.on_key(&back(), None, ElementState::Pressed, false);
    assert!(app.host().text_entry.is_none(), "the player is not stuck");
    assert!(!app.session.is_open());
}

#[test]
fn typed_text_goes_to_the_input_box() {
    let mut app = app();
    open_input_box(&mut app, true);
    for (key, text) in [("w", "w"), ("o", "o")] {
        app.on_key(
            &Key::Character(key.into()),
            Some(text),
            ElementState::Pressed,
            false,
        );
    }
    assert_eq!(app.host().text_entry.as_ref().unwrap().text(), "wo");
    app.on_key(
        &Key::Named(NamedKey::Backspace),
        None,
        ElementState::Pressed,
        false,
    );
    assert_eq!(app.host().text_entry.as_ref().unwrap().text(), "w");
    // Releases are not edits.
    app.on_key(
        &Key::Character("x".into()),
        Some("x"),
        ElementState::Released,
        false,
    );
    assert_eq!(app.host().text_entry.as_ref().unwrap().text(), "w");
}

#[test]
fn back_cancels_the_input_box_instead_of_the_game() {
    let mut app = app();
    open_input_box(&mut app, true);
    app.on_key(&back(), None, ElementState::Pressed, false);
    assert!(app.host().text_entry.is_none(), "the box ended");
    assert!(!app.session.is_open(), "and the settings stay shut");
}

#[test]
fn suspending_lets_go_of_everything() {
    let mut app = app();
    let confirm = app.tracker().layout().confirm;
    app.on_touch(1, TouchPhase::Started, confirm.x, confirm.y);
    app.on_key(
        &Key::Named(NamedKey::Escape),
        None,
        ElementState::Pressed,
        false,
    );
    tick(&mut app);
    assert!(app.host().input.action && app.host().input.cancel);

    app.suspend();
    assert!(!app.is_presenting());
    assert_eq!(app.host().input, InputSnapshot::default());
    tick(&mut app);
    assert_eq!(app.host().input, InputSnapshot::default());
    // The engine kept running state: it can tick on after the gap.
    assert!(app.host().tick_count > 0);
}

#[test]
fn resizing_relays_out_the_gamepad() {
    let mut app = app();
    let before = *app.tracker().layout();
    app.on_resize(PhysicalSize::new(1080, 2400));
    assert_ne!(*app.tracker().layout(), before);
    assert_eq!(
        *app.tracker().layout(),
        crate::input::HudLayout::new(1080, 2400)
    );
}

/// Phone portrait sizes, an unfolded one and a small one.
const PORTRAIT: [(u32, u32); 4] = [(1060, 2376), (1080, 2400), (1344, 2992), (720, 1280)];

#[test]
fn a_game_in_portrait_is_drawn_whole_and_clear_of_the_gamepad() {
    for (w, h) in PORTRAIT {
        let layout = crate::input::HudLayout::new(w, h);
        let controls_top = [
            layout.dpad,
            layout.confirm,
            layout.cancel,
            layout.sub,
            layout.dash,
        ]
        .iter()
        .map(|c| c.y - c.radius)
        .fold(f64::MAX, f64::min);
        // Under a camera hole, where the game starts lowest.
        let mut app = app();
        app.on_resize(PhysicalSize::new(w, h));
        app.session.set_safe_top(100);
        // A 4:3 and a 16:9 game.
        for (fw, fh) in [(640, 480), (1280, 720)] {
            for portrait in [PortraitPosition::Top, PortraitPosition::Center] {
                let view = Viewport::for_mode(ScaleMode::AspectFit, portrait, fw, fh, w, h).below(
                    app.game_top(),
                    w,
                    h,
                );
                assert!(
                    view.x + view.width <= w && view.y + view.height <= h,
                    "{w}x{h}"
                );
                assert_eq!(view.width, w, "{w}x{h}: the game fills the width");
                assert!(
                    f64::from(view.y + view.height) <= controls_top,
                    "{w}x{h}: {fw}x{fh} {portrait:?} reaches the gamepad"
                );
            }
        }
    }
}

#[test]
fn an_upright_game_starts_below_the_camera_hole_and_the_closed_handle() {
    let mut app = rendered();
    for (w, h) in PORTRAIT {
        app.on_resize(PhysicalSize::new(w, h));
        for hole in [0, 100] {
            app.session.set_safe_top(hole);
            let handle = app.session.quick_bar_layout(w, h).bounds;
            assert!(
                handle.height > hole,
                "the closed handle reaches below the hole"
            );
            let view = app.game_viewport();
            assert!(
                view.y >= handle.height,
                "{w}x{h}, hole {hole}: the game starts at {}, under the handle to {}",
                view.y,
                handle.height
            );
        }
    }
    // Sideways the game fills the height and stays where it is.
    app.on_resize(PhysicalSize::new(W, H));
    assert_eq!(app.game_viewport().y, 0);
}

#[test]
fn a_touch_on_the_game_in_portrait_lands_on_the_pixel_drawn_there() {
    for (w, h) in PORTRAIT {
        let mut app = app();
        app.on_resize(PhysicalSize::new(w, h));
        app.host.render();
        let view = game_view(&app);
        let fb = (
            app.host().framebuffer.width as i32,
            app.host().framebuffer.height as i32,
        );
        let top_left = app
            .map_point(f64::from(view.x) + 0.5, f64::from(view.y) + 0.5)
            .unwrap();
        assert!(
            top_left.inside && top_left.position == (0, 0),
            "{w}x{h}: {top_left:?}"
        );
        let bottom_right = app
            .map_point(
                f64::from(view.x + view.width) - 0.5,
                f64::from(view.y + view.height) - 0.5,
            )
            .unwrap();
        assert!(
            bottom_right.inside && bottom_right.position == (fb.0 - 1, fb.1 - 1),
            "{w}x{h}: {bottom_right:?}"
        );
        // Above and below the game is margin, not game.
        for y in [
            4.0,
            f64::from(view.y) - 4.0,
            f64::from(view.y + view.height) + 4.0,
        ] {
            assert!(
                !app.map_point(f64::from(w) / 2.0, y).unwrap().inside,
                "{w}x{h} y={y}"
            );
        }
        // A finger on the middle of the game clicks the middle of the game.
        let (x, y) = screen_of(
            &app,
            (f64::from(fb.0) / 2.0 - 0.5, f64::from(fb.1) / 2.0 - 0.5),
        );
        app.on_touch(1, TouchPhase::Started, x, y);
        hold(&mut app);
        assert!(app.host().input.mouse.left, "{w}x{h}");
        assert!(
            (app.host().input.mouse.x - fb.0 / 2).abs() <= 1
                && (app.host().input.mouse.y - fb.1 / 2).abs() <= 1,
            "{w}x{h}: ({}, {})",
            app.host().input.mouse.x,
            app.host().input.mouse.y
        );
    }
}

#[test]
fn rotating_a_running_game_keeps_the_game_and_the_fingers_held() {
    let mut app = rendered();
    let hidden = count_system_ui(&mut app);
    let confirm = app.tracker().layout().confirm;
    let (gx, gy) = screen_of(&app, GAME);
    app.on_touch(1, TouchPhase::Started, confirm.x, confirm.y);
    app.on_touch(2, TouchPhase::Started, gx, gy);
    run_ticks(&mut app, HOLD_TICKS);
    assert!(app.host().input.action && app.host().input.mouse.left);
    let ticks = app.host().tick_count;

    app.on_resize(PhysicalSize::new(H, W));
    assert!(!app.is_launcher(), "still the game");
    assert_eq!(app.screen, (H, W));
    assert_eq!(*app.tracker().layout(), crate::input::HudLayout::new(H, W));
    assert_eq!(hidden.get(), 1, "the system bars are hidden once");
    app.on_resize(PhysicalSize::new(H, W));
    assert_eq!(hidden.get(), 1, "and the echo changes nothing");
    run_ticks(&mut app, 3);
    assert!(app.host().tick_count >= ticks + 3, "the game kept running");
    assert!(app.host().input.action, "Confirm is still held");
    assert!(
        app.host().input.mouse.left,
        "the finger on the game is still down"
    );
    assert!(app.game_fingers.contains(&2));

    // The lifts that follow are still understood.
    app.on_touch(1, TouchPhase::Ended, confirm.x, confirm.y);
    app.on_touch(2, TouchPhase::Ended, gx, gy);
    run_ticks(&mut app, 2);
    assert!(!app.host().input.action && !app.host().input.mouse.left);

    // And back again: the original layout.
    app.on_resize(PhysicalSize::new(W, H));
    assert_eq!(*app.tracker().layout(), crate::input::HudLayout::new(W, H));
    assert_eq!(hidden.get(), 2);
}

#[test]
fn the_host_uses_the_high_resolution_ui_and_interactive_input() {
    let mut app = app();
    assert!(app.host().interactive_text_input);
    app.host.render();
    let frame = app.host().presentation();
    assert_eq!((frame.width, frame.height), (640, 480));
}

/// A library of `count` games, each starting a synthetic game at 30 fps,
/// except those titled `Game 1 broken`, which sorts between `Game 0` and `Game 2` as the library lists it.
struct FakeLibrary {
    count: std::rc::Rc<std::cell::Cell<usize>>,
    started: std::rc::Rc<std::cell::RefCell<Vec<String>>>,
    scans: std::rc::Rc<std::cell::Cell<u32>>,
    /// Where added games go; none when the library takes no new game.
    import_dir: Option<std::path::PathBuf>,
    removed: std::rc::Rc<std::cell::RefCell<Vec<String>>>,
    /// How many times the library was asked to hide its files from the media scanner.
    hides: std::rc::Rc<std::cell::Cell<u32>>,
    /// Where the games' settings overrides are kept; none when the library keeps none.
    game_settings: Option<std::path::PathBuf>,
}

impl GameLibrary for FakeLibrary {
    fn scan(&mut self) -> Vec<wolf_host::sideload::GameDescriptor> {
        self.scans.set(self.scans.get() + 1);
        (0..self.count.get())
            .map(|index| wolf_host::sideload::GameDescriptor {
                title: if index == 1 {
                    "Game 1 broken".to_owned()
                } else {
                    format!("Game {index}")
                },
                slug: format!("game-{index}"),
                icon: None,
                source_path: std::path::PathBuf::from(format!("/games/{index}")),
                is_archive: false,
                engine_version: "WOLF RPG v3.50".to_owned(),
                game_version: None,
                is_installable: false,
                is_favorite: false,
                is_new: false,
                last_played: None,
            })
            .collect()
    }

    fn start(&mut self, game: &wolf_host::sideload::GameDescriptor) -> Result<Session, String> {
        self.started.borrow_mut().push(game.slug.clone());
        if game.title == "Game 1 broken" {
            return Err("cannot read it".to_owned());
        }
        Ok(Session {
            host: EngineHost::new(AssetLoader::load_from(None)),
            fps: 30,
            audio: Box::new(NoAudioHandle),
            soundfont: None,
            saves: None,
        })
    }

    fn import_dir(&self) -> Option<std::path::PathBuf> {
        self.import_dir.clone()
    }

    fn settings_file(
        &self,
        game: &wolf_host::sideload::GameDescriptor,
    ) -> Option<std::path::PathBuf> {
        Some(
            self.game_settings
                .as_ref()?
                .join(format!("{}.ini", game.slug)),
        )
    }

    fn hide_from_media_scanner(&self) {
        self.hides.set(self.hides.get() + 1);
    }

    fn remove(&mut self, game: &wolf_host::sideload::GameDescriptor) -> Result<(), String> {
        self.removed.borrow_mut().push(game.slug.clone());
        self.count.set(self.count.get() - 1);
        Ok(())
    }
}

type Started = std::rc::Rc<std::cell::RefCell<Vec<String>>>;

fn launcher(count: usize) -> (MobileApp, Started, std::rc::Rc<std::cell::Cell<u32>>) {
    let started = Started::default();
    let scans = std::rc::Rc::default();
    let mut app = MobileApp::launcher(Box::new(FakeLibrary {
        count: std::rc::Rc::new(std::cell::Cell::new(count)),
        started: started.clone(),
        scans: std::rc::Rc::clone(&scans),
        import_dir: None,
        removed: Started::default(),
        hides: std::rc::Rc::default(),
        game_settings: None,
    }));
    app.on_resize(PhysicalSize::new(W, H));
    (app, started, scans)
}

/// The window pixel at the middle of `which` on the library screen.
fn spot(app: &mut MobileApp, which: LauncherSpot) -> (f64, f64) {
    match &mut app.mode {
        Mode::Launcher(scene) => scene.spot(which),
        Mode::Game => panic!("the library is not showing"),
    }
}

/// Taps `which`. A shelf tile has no dots: its `CardMenu` spot is the tile's well, which is
/// held until the action sheet is up and then let go, as a finger does.
fn tap_spot(app: &mut MobileApp, which: LauncherSpot) {
    let at = spot(app, which);
    if let LauncherSpot::CardMenu(index) = which
        && spot(app, LauncherSpot::Card(index)).0 == at.0
    {
        hold_at(app, at);
        app.on_touch(1, TouchPhase::Ended, at.0, at.1);
        return;
    }
    tap_at(app, at);
}

/// Presses `at` and holds until the action sheet is up, the finger still down.
fn hold_at(app: &mut MobileApp, at: (f64, f64)) {
    app.on_touch(1, TouchPhase::Started, at.0, at.1);
    // Slint's long press runs on the wall clock: tick until the sheet is up.
    let until = Instant::now() + Duration::from_secs(5);
    while !app.scene().unwrap().has_dialog() {
        assert!(Instant::now() < until, "no long press");
        tick(app);
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn tap_card(app: &mut MobileApp, index: usize) {
    tap_spot(app, LauncherSpot::Card(index));
}

/// Presses card `index` and holds it past the long press: the action sheet is up and the
/// finger is still down, at the returned place.
fn hold_card(app: &mut MobileApp, index: usize) -> (f64, f64) {
    let at = spot(app, LauncherSpot::Card(index));
    hold_at(app, at);
    at
}

/// Long-presses card `index`, lets go and asks to remove the game: the question is up.
fn ask_remove(app: &mut MobileApp, index: usize) {
    let at = hold_card(app, index);
    app.on_touch(1, TouchPhase::Ended, at.0, at.1);
    // On a phone, removing is on the sheet's Details tab.
    tap_spot(app, LauncherSpot::Tab(2));
    tap_spot(app, LauncherSpot::RemoveRow);
}

/// Runs the next `count` due ticks.
fn run_ticks(app: &mut MobileApp, count: u32) {
    for _ in 0..count {
        tick(app);
    }
}

#[test]
fn the_library_opens_listing_the_games_and_runs_nothing() {
    let (mut app, started, _) = launcher(3);
    assert!(app.is_launcher());
    assert_eq!(app.scene().unwrap().games().len(), 3);
    assert_eq!(app.scene().unwrap().size(), (W, H));
    let before = app.host().tick_count;
    let report = tick(&mut app);
    assert_eq!(report.ticks, 0);
    assert_eq!(app.host().tick_count, before);
    assert!(started.borrow().is_empty());
}

#[test]
fn tapping_a_card_starts_that_game() {
    let (mut app, started, _) = launcher(3);
    tap_card(&mut app, 2);
    assert!(!app.is_launcher());
    assert_eq!(*started.borrow(), ["game-2"]);
    // The game ticks at its own rate and has the touch controls.
    assert_eq!(app.fps, 30);
    assert!(app.host().interactive_text_input);
    let before = app.host().tick_count;
    assert_eq!(tick(&mut app).ticks, 1);
    assert!(app.host().tick_count > before);
}

#[test]
fn a_game_that_will_not_start_leaves_the_library_up_with_the_reason() {
    let (mut app, started, _) = launcher(3);
    tap_card(&mut app, 1);
    assert!(app.is_launcher());
    assert_eq!(*started.borrow(), ["game-1"]);
    assert_eq!(
        app.scene().unwrap().message(),
        Some("Game 1 broken: cannot read it")
    );
    // Another game still starts.
    tap_card(&mut app, 0);
    assert!(!app.is_launcher());
}

#[test]
fn sliding_scrolls_the_library_without_starting_a_game() {
    let (mut app, started, _) = launcher(12);
    let (x, y) = spot(&mut app, LauncherSpot::Card(1));
    app.on_touch(1, TouchPhase::Started, x, y);
    app.on_touch(1, TouchPhase::Moved, x, y - 100.0);
    app.on_touch(1, TouchPhase::Moved, x, y - 400.0);
    app.on_touch(1, TouchPhase::Ended, x, y - 400.0);
    assert!(app.is_launcher());
    assert!(started.borrow().is_empty());
    let (_, moved) = spot(&mut app, LauncherSpot::Card(1));
    assert!(
        moved < y,
        "the cards followed the finger: {moved} against {y}"
    );
}

#[test]
fn the_search_field_takes_the_keyboard_and_filters_the_cards() {
    let (mut app, started, _) = launcher(6);
    assert!(!app.scene().unwrap().wants_text_input());
    // The search row is shut until the player opens it with the magnifier.
    tap_spot(&mut app, LauncherSpot::SearchToggle);
    tap_spot(&mut app, LauncherSpot::Search);
    assert!(app.scene().unwrap().wants_text_input());
    // The soft keyboard commits text; a newline is its Done key and types nothing.
    app.on_ime_commit("2\n".to_owned());
    assert_eq!(app.scene().unwrap().shown_games(), [2]);
    let backspace = Key::Named(NamedKey::Backspace);
    app.on_key(&backspace, None, ElementState::Pressed, false);
    assert_eq!(app.scene().unwrap().shown_games(), [0, 1, 2, 3, 4, 5]);
    // A hardware keyboard types too, and its Enter or Shift types nothing.
    let three = Key::Character("3".into());
    app.on_key(&three, Some("3"), ElementState::Pressed, false);
    app.on_key(
        &Key::Named(NamedKey::Shift),
        None,
        ElementState::Pressed,
        false,
    );
    assert_eq!(app.scene().unwrap().shown_games(), [3]);
    assert!(started.borrow().is_empty());
    // A card of the filtered list is the game it names.
    tap_card(&mut app, 0);
    assert_eq!(*started.borrow(), ["game-3"]);
}

#[test]
fn text_typed_while_the_search_is_not_focused_goes_nowhere() {
    let (mut app, ..) = launcher(6);
    app.on_ime_commit("zzz".to_owned());
    app.on_key(
        &Key::Character("z".into()),
        Some("z"),
        ElementState::Pressed,
        false,
    );
    assert_eq!(app.scene().unwrap().shown_games(), [0, 1, 2, 3, 4, 5]);
}

#[test]
fn a_destroyed_activity_ends_the_loop_whatever_shows() {
    let destroyed = Rc::new(Cell::new(false));
    let mut app = app();
    assert!(!app.ends_with_activity(), "nothing tells of the activity");
    let seen = destroyed.clone();
    app.set_activity_ending(move || seen.get());
    assert!(!app.ends_with_activity());
    // A destroyed activity has no window: the check does not wait for one.
    app.suspend();
    destroyed.set(true);
    assert!(app.ends_with_activity());
}

#[test]
fn back_on_the_library_ends_the_app() {
    let (mut app, _, _) = launcher(2);
    assert!(!app.exit_requested());
    app.on_key(&back(), None, ElementState::Released, false);
    assert!(!app.exit_requested());
    app.on_key(&back(), None, ElementState::Pressed, false);
    assert!(app.exit_requested());
}

#[test]
fn exit_game_in_the_library_app_returns_to_the_rescanned_library() {
    let (mut app, _, scans) = launcher(3);
    tap_card(&mut app, 0);
    assert!(!app.is_launcher());
    app.host.should_exit = true;
    tick(&mut app);
    assert!(app.is_launcher());
    assert!(!app.exit_requested());
    assert!(!app.wants_exit());
    assert_eq!(scans.get(), 2);
    assert_eq!(app.scene().unwrap().games().len(), 3);
}

#[test]
fn exit_game_in_a_one_game_app_ends_the_app() {
    let mut single = app();
    assert!(!single.wants_exit());
    single.host.should_exit = true;
    tick(&mut single);
    assert!(!single.is_launcher());
    assert!(single.wants_exit());
}

#[test]
fn leaving_a_game_and_starting_another_works_twice_in_a_row() {
    let (mut app, started, _) = launcher(3);
    for index in [0, 2] {
        tap_card(&mut app, index);
        assert!(!app.is_launcher());
        app.host.should_exit = true;
        tick(&mut app);
        assert!(app.is_launcher());
        assert!(!app.wants_exit());
    }
    assert_eq!(*started.borrow(), ["game-0", "game-2"]);
    // Back on the bare list is what leaves the app.
    app.on_key(&back(), None, ElementState::Pressed, false);
    assert!(app.wants_exit());
}

fn pad_key(code: u32) -> Key {
    Key::Unidentified(NativeKey::Android(code))
}

#[test]
fn the_library_reads_a_controller_as_the_issue_lays_it_out() {
    let nav = |key: Key| launcher_key(&key, false);
    assert_eq!(
        nav(Key::Named(NamedKey::ArrowLeft)),
        Some(LauncherKey::Focus(-1, 0))
    );
    assert_eq!(
        nav(Key::Named(NamedKey::ArrowDown)),
        Some(LauncherKey::Focus(0, 1))
    );
    assert_eq!(nav(pad_key(pad::A)), Some(LauncherKey::Confirm));
    assert_eq!(nav(pad_key(pad::B)), Some(LauncherKey::Cancel));
    assert_eq!(nav(pad_key(pad::X)), Some(LauncherKey::Search));
    assert_eq!(nav(pad_key(pad::Y)), Some(LauncherKey::Details));
    assert_eq!(nav(pad_key(pad::SELECT)), Some(LauncherKey::Layout));
    assert_eq!(nav(pad_key(pad::L1)), Some(LauncherKey::Sort(false)));
    assert_eq!(nav(pad_key(pad::R1)), Some(LauncherKey::Sort(true)));
    assert_eq!(nav(Key::Character("q".into())), None);
    // The Nintendo layout swaps A and B.
    assert_eq!(
        launcher_key(&pad_key(pad::B), true),
        Some(LauncherKey::Confirm)
    );
    assert_eq!(
        launcher_key(&pad_key(pad::A), true),
        Some(LauncherKey::Cancel)
    );
}

#[test]
fn the_settings_drawer_reads_the_pad_and_the_shoulders() {
    let nav = |key: Key| settings_nav(&key, false);
    assert_eq!(nav(Key::Named(NamedKey::ArrowUp)), Some(SettingsNav::Up));
    assert_eq!(nav(pad_key(pad::A)), Some(SettingsNav::Confirm));
    assert_eq!(nav(pad_key(pad::B)), Some(SettingsNav::Back));
    assert_eq!(nav(pad_key(pad::L1)), Some(SettingsNav::PrevTab));
    assert_eq!(nav(pad_key(pad::R1)), Some(SettingsNav::NextTab));
    assert_eq!(nav(pad_key(pad::SELECT)), Some(SettingsNav::ResetDefaults));
    assert_eq!(nav(pad_key(pad::X)), None);
    assert_eq!(
        settings_nav(&pad_key(pad::B), true),
        Some(SettingsNav::Confirm)
    );
    assert_eq!(
        settings_nav(&pad_key(pad::A), true),
        Some(SettingsNav::Back)
    );
}

#[test]
fn the_controller_dpad_moves_the_library_the_settings_and_the_hints() {
    let launcher = |code: u32, swapped: bool| launcher_key(&pad_key(code), swapped);
    let settings = |code: u32, swapped: bool| settings_nav(&pad_key(code), swapped);
    for swapped in [false, true] {
        assert_eq!(
            launcher(pad::DPAD_UP, swapped),
            Some(LauncherKey::Focus(0, -1))
        );
        assert_eq!(
            launcher(pad::DPAD_DOWN, swapped),
            Some(LauncherKey::Focus(0, 1))
        );
        assert_eq!(
            launcher(pad::DPAD_LEFT, swapped),
            Some(LauncherKey::Focus(-1, 0))
        );
        assert_eq!(
            launcher(pad::DPAD_RIGHT, swapped),
            Some(LauncherKey::Focus(1, 0))
        );
        // The centre confirms whichever face button does.
        assert_eq!(
            launcher(pad::DPAD_CENTER, swapped),
            Some(LauncherKey::Confirm)
        );
        assert_eq!(settings(pad::DPAD_UP, swapped), Some(SettingsNav::Up));
        assert_eq!(settings(pad::DPAD_DOWN, swapped), Some(SettingsNav::Down));
        assert_eq!(settings(pad::DPAD_LEFT, swapped), Some(SettingsNav::Left));
        assert_eq!(settings(pad::DPAD_RIGHT, swapped), Some(SettingsNav::Right));
        assert_eq!(
            settings(pad::DPAD_CENTER, swapped),
            Some(SettingsNav::Confirm)
        );
    }
    // Pressing the D-pad is a controller in hand; the codes beside it are not.
    for code in pad::DPAD_UP..=pad::DPAD_CENTER {
        assert_eq!(
            hint_mode_for(&pad_key(code)),
            Some(InputHintMode::Controller),
            "code {code}"
        );
    }
    assert_eq!(hint_mode_for(&pad_key(pad::DPAD_UP - 1)), None);
    assert_eq!(hint_mode_for(&pad_key(pad::DPAD_CENTER + 1)), None);
    assert_eq!(
        hint_mode_for(&Key::Named(NamedKey::ArrowUp)),
        Some(InputHintMode::Keyboard)
    );
}

/// Lets the clock of the app run `ms` ahead, so a hold repeats without the test waiting.
fn advance_clock(app: &mut MobileApp, ms: u64) {
    app.epoch = app
        .epoch
        .checked_sub(Duration::from_millis(ms))
        .expect("the clock goes back");
}

/// The D-pad key and the arrow that step the library's focus (a shelf row steps sideways).
fn library_directions() -> [Key; 2] {
    [pad_key(pad::DPAD_RIGHT), Key::Named(NamedKey::ArrowRight)]
}

/// The D-pad key and the arrow that step the settings' rows.
fn settings_directions() -> [Key; 2] {
    [pad_key(pad::DPAD_DOWN), Key::Named(NamedKey::ArrowDown)]
}

#[test]
fn a_held_dpad_or_arrow_repeats_the_focus_of_the_library_until_released() {
    for key in library_directions() {
        let (mut app, _, _) = launcher(6);
        let focus = |app: &MobileApp| app.scene().unwrap().focused_index();
        key_down(&mut app, &key);
        let first = focus(&app);
        // Nothing is due before the first delay.
        app.repeat_stick();
        assert_eq!(focus(&app), first, "{key:?} early");
        advance_clock(&mut app, 400);
        app.repeat_stick();
        let second = focus(&app);
        assert_ne!(second, first, "{key:?} repeats");
        // An OS repeat of the held key is not a second step.
        app.on_key(&key, None, ElementState::Pressed, true);
        assert_eq!(focus(&app), second, "{key:?} OS repeat dropped");
        key_up(&mut app, &key);
        advance_clock(&mut app, 1000);
        app.repeat_stick();
        assert_eq!(focus(&app), second, "{key:?} released");
    }
}

#[test]
fn a_held_dpad_or_arrow_repeats_the_focus_of_the_settings_until_released() {
    for key in settings_directions() {
        let (mut app, _, _) = launcher(2);
        app.session.open();
        assert!(app.session.is_open());
        let row = |app: &MobileApp| app.session.overlay().selected_row();
        key_down(&mut app, &key);
        let first = row(&app);
        app.repeat_stick();
        assert_eq!(row(&app), first, "{key:?} early");
        advance_clock(&mut app, 400);
        app.repeat_stick();
        let second = row(&app);
        assert_ne!(second, first, "{key:?} repeats");
        app.on_key(&key, None, ElementState::Pressed, true);
        assert_eq!(row(&app), second, "{key:?} OS repeat dropped");
        key_up(&mut app, &key);
        advance_clock(&mut app, 1000);
        app.repeat_stick();
        assert_eq!(row(&app), second, "{key:?} released");
    }
}

#[test]
fn letting_go_of_everything_stops_a_held_dpad() {
    let (mut app, _, _) = launcher(6);
    let key = pad_key(pad::DPAD_RIGHT);
    key_down(&mut app, &key);
    app.release_touches();
    let held = app.scene().unwrap().focused_index();
    advance_clock(&mut app, 1000);
    app.repeat_stick();
    assert_eq!(app.scene().unwrap().focused_index(), held);
}

#[test]
fn a_stick_is_a_move_of_a_finger_the_screen_never_saw_land() {
    // A move of a finger that never landed, inside the unit square: a stick.
    assert_eq!(
        stick_event(None, TouchPhase::Moved, 0.5, -0.25),
        Some((0.5, -0.25))
    );
    // A real finger moving a little is not.
    assert_eq!(
        stick_event(Some((640.0, 360.0)), TouchPhase::Moved, 642.0, 361.0),
        None
    );
    // A finger known at a pixel that jumps into the unit square is the stick, which shares
    // its id.
    assert_eq!(
        stick_event(Some((640.0, 360.0)), TouchPhase::Moved, 1.0, 0.0),
        Some((1.0, 0.0))
    );
    assert_eq!(stick_event(None, TouchPhase::Moved, 640.0, 360.0), None);
    // The stick let go.
    assert_eq!(
        stick_event(None, TouchPhase::Ended, 0.0, 0.0),
        Some((0.0, 0.0))
    );
    assert_eq!(
        stick_event(Some((10.0, 10.0)), TouchPhase::Ended, 10.0, 10.0),
        None
    );
}

/// The library of [`FakeLibrary`] with a folder to keep what it finds of the controls in, and
/// the files of a game to scan (none for a game with nothing to scan).
struct ControlsLibrary {
    inner: FakeLibrary,
    cache: std::path::PathBuf,
    data: Option<std::path::PathBuf>,
    /// How many times the scan was asked for the files.
    scans_asked: std::rc::Rc<std::cell::Cell<u32>>,
}

impl GameLibrary for ControlsLibrary {
    fn scan(&mut self) -> Vec<wolf_host::sideload::GameDescriptor> {
        self.inner.scan()
    }

    fn start(&mut self, game: &wolf_host::sideload::GameDescriptor) -> Result<Session, String> {
        self.inner.start(game)
    }

    fn controls_cache(&self) -> Option<wolf_host::game_controls::ControlsCache> {
        Some(wolf_host::game_controls::ControlsCache::new(&self.cache))
    }

    fn scan_files(
        &self,
        _game: &wolf_host::sideload::GameDescriptor,
    ) -> Option<Arc<dyn GameFiles>> {
        self.scans_asked.set(self.scans_asked.get() + 1);
        self.data
            .as_ref()
            .map(|data| wolf_host::open_dir_files(data))
    }
}

fn controls_app(
    name: &str,
    data: Option<std::path::PathBuf>,
) -> (
    MobileApp,
    std::path::PathBuf,
    std::rc::Rc<std::cell::Cell<u32>>,
) {
    let cache = std::env::temp_dir().join(format!(
        "easywolf-app-controls-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&cache);
    let asked = std::rc::Rc::new(std::cell::Cell::new(0));
    let mut app = MobileApp::launcher(Box::new(ControlsLibrary {
        inner: FakeLibrary {
            count: std::rc::Rc::new(std::cell::Cell::new(3)),
            started: Started::default(),
            scans: std::rc::Rc::default(),
            import_dir: None,
            removed: Started::default(),
            hides: std::rc::Rc::default(),
            game_settings: None,
        },
        cache: cache.clone(),
        data,
        scans_asked: std::rc::Rc::clone(&asked),
    }));
    app.on_resize(PhysicalSize::new(W, H));
    (app, cache, asked)
}

/// The `Data` folder of the checked-in blank project: a small game whose files the controls scan reads.
fn scannable_game_data() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../wolf-parsers/tests/fixtures/blank_project/Data")
}

#[test]
fn a_game_is_scanned_while_it_plays_and_the_pad_follows_what_it_reads() {
    let (mut app, cache, asked) = controls_app("scan", Some(scannable_game_data()));
    tap_card(&mut app, 0);
    assert!(!app.is_launcher());
    assert_eq!(asked.get(), 1);
    assert_eq!(
        app.tracker().mode(),
        PadMode::Classic,
        "every button until the scan is done"
    );
    let mut frames = 0;
    while app.controls_scan.is_some() {
        frames += 1;
        assert!(frames < 100_000, "the scan must end");
        tick(&mut app);
    }
    let found = app.controls_found.get("game-0").copied().expect("found");
    assert_eq!(app.tracker().mode(), PadMode::of(&found));
    assert_eq!(
        wolf_host::game_controls::ControlsCache::new(&cache).load("game-0"),
        Some(found),
        "kept for the next start"
    );
    // Another start of the same game is not scanned again, and the pad is right at once.
    app.show_library();
    assert!(app.controls_scan.is_none());
    tap_card(&mut app, 0);
    assert_eq!(asked.get(), 1, "the files were not asked for again");
    assert_eq!(app.tracker().mode(), PadMode::of(&found));
    // A game never scanned starts with every button.
    app.show_library();
    tap_card(&mut app, 2);
    assert_eq!(app.tracker().mode(), PadMode::Classic);
    assert_eq!(asked.get(), 2);
    let _ = std::fs::remove_dir_all(&cache);
}

#[test]
fn a_game_with_nothing_to_scan_keeps_every_button_and_is_dropped_from_the_scan() {
    let (mut app, cache, asked) = controls_app("empty", None);
    tap_card(&mut app, 0);
    assert!(!app.is_launcher());
    assert_eq!(asked.get(), 1);
    assert!(app.controls_scan.is_none(), "no files: no scan");
    assert_eq!(app.tracker().mode(), PadMode::Classic);
    tick(&mut app);
    assert!(app.controls_found.is_empty());
    let _ = std::fs::remove_dir_all(&cache);
}

#[test]
fn leaving_a_game_drops_its_scan() {
    let (mut app, cache, _) = controls_app("leave", Some(scannable_game_data()));
    tap_card(&mut app, 0);
    assert!(app.controls_scan.is_some());
    app.show_library();
    assert!(app.controls_scan.is_none());
    assert!(app.controls_found.is_empty());
    let _ = std::fs::remove_dir_all(&cache);
}

#[test]
fn the_library_hints_at_keys_only_after_a_key_and_at_a_controller_after_its_button() {
    let (mut app, _, _) = launcher(2);
    let hints = |app: &MobileApp| app.scene().unwrap().input_hint_mode();
    assert_eq!(hints(&app), InputHintMode::Touch, "a phone starts bare");
    // The system's keys are no keyboard.
    for key in [
        NamedKey::AudioVolumeUp,
        NamedKey::AudioVolumeDown,
        NamedKey::AudioVolumeMute,
    ] {
        app.on_key(&Key::Named(key), None, ElementState::Pressed, false);
        assert_eq!(hints(&app), InputHintMode::Touch, "{key:?}");
    }
    // A release is no press.
    app.on_key(
        &Key::Named(NamedKey::Tab),
        None,
        ElementState::Released,
        false,
    );
    assert_eq!(hints(&app), InputHintMode::Touch);
    // A key of a keyboard.
    app.on_key(
        &Key::Named(NamedKey::Tab),
        None,
        ElementState::Pressed,
        false,
    );
    assert_eq!(hints(&app), InputHintMode::Keyboard);
    // A touch takes the hints down again.
    tap_card(&mut app, 0);
    let (mut app, _, _) = launcher(2);
    app.on_key(
        &Key::Named(NamedKey::F2),
        None,
        ElementState::Pressed,
        false,
    );
    assert_eq!(hints(&app), InputHintMode::Keyboard);
    let at = spot(&mut app, LauncherSpot::Settings);
    app.on_touch(1, TouchPhase::Started, at.0, at.1);
    assert_eq!(hints(&app), InputHintMode::Touch);
    app.on_touch(1, TouchPhase::Ended, at.0, at.1);
    // A button of a controller, which Android reports as an unidentified key with its code
    // (Select, which only switches the layout: A would start the focused game).
    let select = Key::Unidentified(NativeKey::Android(109));
    app.on_key(&select, None, ElementState::Pressed, false);
    assert_eq!(hints(&app), InputHintMode::Controller);
    // And a key of a keyboard after it.
    app.on_key(
        &Key::Character("/".into()),
        Some("/"),
        ElementState::Pressed,
        false,
    );
    assert_eq!(hints(&app), InputHintMode::Keyboard);
}

#[test]
fn back_opens_and_closes_the_settings_and_never_leaves_the_game() {
    let (mut played, _, scans) = launcher(2);
    tap_card(&mut played, 0);
    // From the first tick on, so on a title menu as well as during play.
    for opens in [true, false, true, false] {
        played.on_key(&back(), None, ElementState::Pressed, false);
        assert!(!played.is_launcher());
        assert_eq!(played.session.is_open(), opens);
        played.on_key(&back(), None, ElementState::Released, false);
    }
    assert_eq!(scans.get(), 1);
    // The same for a game that did not come from a library.
    let mut single = app();
    single.on_key(&back(), None, ElementState::Pressed, false);
    assert!(!single.is_launcher());
    assert!(single.session.is_open());
}

#[test]
fn two_fingers_resting_on_the_game_return_to_the_library() {
    let (mut app, _, scans) = launcher(2);
    tap_card(&mut app, 0);
    let (x, y) = (f64::from(W) / 2.0, f64::from(H) / 3.0);
    app.on_touch(1, TouchPhase::Started, x, y);
    // One finger is just a finger.
    run_ticks(&mut app, 90);
    assert!(!app.is_launcher());
    app.on_touch(2, TouchPhase::Started, x + 100.0, y);
    // Two seconds of a 30 tick-a-second game are 60 ticks.
    run_ticks(&mut app, 59);
    assert!(!app.is_launcher());
    run_ticks(&mut app, 1);
    assert!(app.is_launcher());
    assert_eq!(scans.get(), 2);
    // The fingers that were down do not touch the library's cards.
    assert!(app.scene().is_some_and(|scene| scene.games().len() == 2));
}

#[test]
fn lifting_a_finger_restarts_the_long_press() {
    let (mut app, _, _) = launcher(2);
    tap_card(&mut app, 0);
    let (x, y) = (f64::from(W) / 2.0, f64::from(H) / 3.0);
    app.on_touch(1, TouchPhase::Started, x, y);
    app.on_touch(2, TouchPhase::Started, x + 100.0, y);
    run_ticks(&mut app, 50);
    app.on_touch(2, TouchPhase::Ended, x + 100.0, y);
    run_ticks(&mut app, 10);
    app.on_touch(2, TouchPhase::Started, x + 100.0, y);
    run_ticks(&mut app, 50);
    assert!(!app.is_launcher(), "the count started over");
    run_ticks(&mut app, 10);
    assert!(app.is_launcher());
}

#[test]
fn two_fingers_scrolling_for_two_seconds_do_not_return_to_the_library() {
    let (mut app, _, _) = launcher(2);
    tap_card(&mut app, 0);
    // A frame drawn says where the game is, so that the fingers are on its screen.
    app.host.render();
    let (x, y) = (f64::from(W) / 2.0, f64::from(H) / 3.0);
    let both = |app: &mut MobileApp, phase, y| {
        app.on_touch(1, phase, x, y);
        app.on_touch(2, phase, x + 100.0, y);
    };
    both(&mut app, TouchPhase::Started, y);
    run_ticks(&mut app, 10);
    both(&mut app, TouchPhase::Moved, y + 200.0);
    assert!(app.pointer.mouse().wheel < 0, "dragged down: the wheel");
    run_ticks(&mut app, 90);
    assert!(!app.is_launcher());
    // Back where they landed, they are still the fingers that dragged.
    both(&mut app, TouchPhase::Moved, y);
    run_ticks(&mut app, 90);
    assert!(!app.is_launcher());
    // Lifted and rested again, they ask for the library.
    both(&mut app, TouchPhase::Ended, y);
    both(&mut app, TouchPhase::Started, y);
    run_ticks(&mut app, 60);
    assert!(app.is_launcher());
}

#[test]
fn a_thumb_on_the_dpad_and_another_on_a_button_is_just_playing() {
    let (mut app, _, _) = launcher(2);
    tap_card(&mut app, 0);
    let layout = *app.tracker().layout();
    app.on_touch(1, TouchPhase::Started, layout.dpad.x, layout.dpad.y);
    app.on_touch(2, TouchPhase::Started, layout.confirm.x, layout.confirm.y);
    run_ticks(&mut app, 300);
    assert!(!app.is_launcher());
}

// --- adding and removing games -----------------------------------------------------------

use crate::picker::fake::FakePicker;
use crate::picker::{Picked, PickedKind};

/// A temp folder to import into, removed on drop.
struct Dest(std::path::PathBuf);

impl Dest {
    fn new() -> Self {
        use std::sync::atomic::{AtomicU32, Ordering};
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "wolf-android-app-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn entries(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(&self.0)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }
}

impl Drop for Dest {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn game_dat() -> Vec<u8> {
    std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../wolf-parsers/tests/fixtures/blank_project/Data/BasicData/Game.dat"),
    )
    .unwrap()
}

fn picked(kind: PickedKind, name: &str) -> Picked {
    Picked {
        kind,
        uri: "content://picked".into(),
        name: name.into(),
    }
}

fn files() -> Vec<(String, Vec<u8>)> {
    vec![
        ("Fixture Game/Data/BasicData/Game.dat".into(), game_dat()),
        ("Fixture Game/Data/MapData/a.mps".into(), b"map".to_vec()),
        ("Fixture Game/readme.txt".into(), b"read me".to_vec()),
    ]
}

struct Rig {
    app: MobileApp,
    scans: std::rc::Rc<std::cell::Cell<u32>>,
    removed: Started,
    count: std::rc::Rc<std::cell::Cell<usize>>,
    hides: std::rc::Rc<std::cell::Cell<u32>>,
}

fn rig(count: usize, picker: Option<Arc<FakePicker>>, dest: Option<&Dest>) -> Rig {
    let scans = std::rc::Rc::<std::cell::Cell<u32>>::default();
    let removed = Started::default();
    let count = std::rc::Rc::new(std::cell::Cell::new(count));
    let hides = std::rc::Rc::<std::cell::Cell<u32>>::default();
    let mut app = MobileApp::launcher(Box::new(FakeLibrary {
        count: count.clone(),
        started: Started::default(),
        scans: scans.clone(),
        import_dir: dest.map(|d| d.0.clone()),
        removed: removed.clone(),
        hides: hides.clone(),
        game_settings: dest.map(|d| d.0.join("GameSettings")),
    }));
    if let Some(picker) = picker {
        app.set_picker(picker);
    }
    app.on_resize(PhysicalSize::new(W, H));
    Rig {
        app,
        scans,
        removed,
        count,
        hides,
    }
}

fn tap_at(app: &mut MobileApp, (x, y): (f64, f64)) {
    app.on_touch(1, TouchPhase::Started, x, y);
    app.on_touch(1, TouchPhase::Ended, x, y);
}

fn tap_add(app: &mut MobileApp) {
    tap_spot(app, LauncherSpot::Add);
}

/// Ticks until `done` holds, at most for twenty seconds.
fn tick_until(app: &mut MobileApp, done: impl Fn(&MobileApp) -> bool) {
    let until = Instant::now() + Duration::from_secs(20);
    while !done(app) {
        assert!(Instant::now() < until, "gave up waiting");
        tick(app);
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// A library over the real folder `dest/Games`, with a `Fixture Game.7z` the player put there
/// by hand and a picker that reads that archive.
fn hand_placed_archive_rig(dest: &Dest) -> (Rig, std::path::PathBuf, Arc<FakePicker>) {
    use crate::location::AppFolders;
    let files: Vec<(String, Vec<u8>)> = vec![
        ("Fixture Game/Data/BasicData/Game.dat".into(), game_dat()),
        ("Fixture Game/Data/MapData/a.mps".into(), b"map".to_vec()),
        ("Fixture Game/Game.exe".into(), b"MZ".to_vec()),
    ];
    let bytes = wolf_host::archive_fixtures::sevenz(&files, true);
    let games = dest.0.join("Games");
    std::fs::create_dir_all(&games).unwrap();
    let archive = games.join("Fixture Game.7z");
    std::fs::write(&archive, &bytes).unwrap();
    let picker = Arc::new(FakePicker {
        free: Some(u64::MAX),
        ..FakePicker::answering_zip(picked(PickedKind::File, "Fixture Game.7z"), &bytes)
    });
    let mut app = MobileApp::launcher(Box::new(crate::library::DiskLibrary {
        location: Box::new(AppFolders::new(Some(dest.0.clone()))),
        legacy: None,
        key_file: None,
        paths: Some(wolf_host::library::LibraryPaths::in_root(
            &dest.0.join("internal"),
        )),
        with_audio: false,
        registry: std::rc::Rc::default(),
        platform: std::rc::Rc::new(wolf_host::library::SilentPlatform),
        patches: None,
    }));
    app.set_picker(picker.clone());
    app.on_resize(PhysicalSize::new(W, H));
    let rig = Rig {
        app,
        scans: std::rc::Rc::default(),
        removed: Started::default(),
        count: std::rc::Rc::default(),
        hides: std::rc::Rc::default(),
    };
    (rig, archive, picker)
}

fn installed(app: &MobileApp) -> Vec<(String, bool)> {
    app.scene()
        .unwrap()
        .games()
        .iter()
        .map(|game| (game.slug.clone(), game.is_installable))
        .collect()
}

/// Taps the installable card and its "Install Game", and waits for the import to end.
fn install_the_only_card(app: &mut MobileApp) {
    tap_card(app, 0);
    tap_spot(app, LauncherSpot::Play);
    // The tap itself starts the import. A tick would also collect it, if it had ended by then.
    assert!(app.import.is_some(), "the archive is being unpacked");
    tick_until(app, |app| app.import.is_none());
}

#[test]
fn installing_a_hand_placed_archive_unpacks_it_and_asks_to_delete_it() {
    let dest = Dest::new();
    let (mut rig, archive, _picker) = hand_placed_archive_rig(&dest);
    rig.app.refresh_games();
    assert_eq!(installed(&rig.app), [("fixture-game".to_owned(), true)]);
    install_the_only_card(&mut rig.app);
    // The unpacked folder replaces the card, and the archive is still there.
    assert_eq!(installed(&rig.app), [("fixture-game".to_owned(), false)]);
    assert!(
        dest.0
            .join("Games/fixture-game/Data/BasicData/Game.dat")
            .is_file()
    );
    assert!(archive.is_file());
    let scene = rig.app.scene().unwrap();
    assert!(scene.has_dialog(), "the question about the archive is up");
    assert!(
        scene
            .dialog_text_for_test()
            .contains("is installed and ready to play")
    );
}

#[test]
fn deleting_the_original_archive_keeps_the_installed_game() {
    let dest = Dest::new();
    let (mut rig, archive, _picker) = hand_placed_archive_rig(&dest);
    rig.app.refresh_games();
    install_the_only_card(&mut rig.app);
    tap_spot(&mut rig.app, LauncherSpot::DeleteArchive);
    tick(&mut rig.app);
    assert!(!archive.exists(), "the archive is deleted");
    assert!(!rig.app.scene().unwrap().has_dialog());
    assert!(
        dest.0
            .join("Games/fixture-game/Data/BasicData/Game.dat")
            .is_file()
    );
    assert_eq!(installed(&rig.app), [("fixture-game".to_owned(), false)]);
}

#[test]
fn starting_an_installable_card_installs_it_instead_of_failing_to_play() {
    let dest = Dest::new();
    let (mut rig, archive, _picker) = hand_placed_archive_rig(&dest);
    rig.app.refresh_games();
    rig.app.start_game(0);
    assert!(
        rig.app.import.is_some(),
        "a controller's Confirm installs it"
    );
    assert!(rig.app.scene().unwrap().message().is_none());
    tick_until(&mut rig.app, |app| app.import.is_none());
    assert!(archive.is_file());
    assert_eq!(installed(&rig.app), [("fixture-game".to_owned(), false)]);
}

#[test]
fn keeping_the_original_archive_leaves_it_and_it_does_not_come_back_as_a_card() {
    let dest = Dest::new();
    let (mut rig, archive, _picker) = hand_placed_archive_rig(&dest);
    rig.app.refresh_games();
    install_the_only_card(&mut rig.app);
    tap_spot(&mut rig.app, LauncherSpot::KeepArchive);
    tick(&mut rig.app);
    assert!(archive.is_file());
    assert!(!rig.app.scene().unwrap().has_dialog());
    rig.app.refresh_games();
    assert_eq!(installed(&rig.app), [("fixture-game".to_owned(), false)]);
}

#[test]
fn a_cancelled_install_asks_nothing_and_keeps_the_card() {
    let dest = Dest::new();
    let (mut rig, archive, picker) = hand_placed_archive_rig(&dest);
    rig.app.refresh_games();
    picker
        .hold
        .store(true, std::sync::atomic::Ordering::Relaxed);
    tap_card(&mut rig.app, 0);
    tap_spot(&mut rig.app, LauncherSpot::Play);
    tick(&mut rig.app);
    assert!(rig.app.import.is_some());
    rig.app.import.as_ref().unwrap().cancel();
    picker
        .hold
        .store(false, std::sync::atomic::Ordering::Relaxed);
    tick_until(&mut rig.app, |app| app.import.is_none());
    assert!(archive.is_file());
    let scene = rig.app.scene().unwrap();
    assert_eq!(scene.message(), Some("Adding the game was cancelled."));
    assert!(!scene.has_dialog());
    assert_eq!(installed(&rig.app), [("fixture-game".to_owned(), true)]);
}

#[test]
fn add_game_is_reachable_with_an_empty_library_and_opens_the_picker() {
    let picker = Arc::new(FakePicker::default());
    let mut rig = rig(0, Some(picker.clone()), None);
    tap_add(&mut rig.app);
    assert!(rig.app.scene().unwrap().has_dialog());
    assert!(
        picker.shown.lock().unwrap().is_empty(),
        "the menu comes first"
    );
    tap_spot(&mut rig.app, LauncherSpot::AddFolder);
    assert_eq!(*picker.shown.lock().unwrap(), ["folder"]);

    tap_add(&mut rig.app);
    tap_spot(&mut rig.app, LauncherSpot::AddFile);
    assert_eq!(*picker.shown.lock().unwrap(), ["folder", "file"]);
}

#[test]
fn a_picked_folder_is_imported_with_progress_and_the_library_is_rescanned() {
    let dest = Dest::new();
    let picker = Arc::new(FakePicker::answering(
        picked(PickedKind::Folder, "Fixture Game"),
        files(),
    ));
    let mut rig = rig(1, Some(picker.clone()), Some(&dest));
    let scans_before = rig.scans.get();
    let hides_before = rig.hides.get();
    tap_add(&mut rig.app);
    tap_spot(&mut rig.app, LauncherSpot::AddFolder);
    // The picker is open; nothing is copied before its answer is taken.
    assert!(rig.app.import.is_none());
    assert!(dest.entries().is_empty());
    tick_until(&mut rig.app, |app| {
        app.scene().is_some_and(|s| s.message().is_some())
    });
    assert_eq!(
        dest.entries(),
        ["fixture-game"],
        "no staging folder is left"
    );
    assert!(dest.0.join("fixture-game/Data/MapData/a.mps").is_file());
    assert!(!dest.0.join("fixture-game/readme.txt").exists());
    let scene = rig.app.scene().unwrap();
    assert_eq!(scene.message(), Some("Added fixture-game"));
    assert!(rig.scans.get() > scans_before, "the library was rescanned");
    assert!(
        rig.hides.get() > hides_before,
        "the import re-checks the media scanner marker"
    );
}

#[test]
fn a_picked_zip_is_unpacked_to_a_game_folder_and_a_second_pick_is_already_added() {
    let dest = Dest::new();
    let archive = wolf_host::sideload::test_support::zip(&[
        (b"Fixture Game/Data/BasicData/Game.dat", &game_dat(), true),
        (b"Fixture Game/Data/MapData/a.mps", b"map", false),
        (b"Fixture Game/readme.txt", b"read me", true),
    ]);
    for round in 0..2 {
        let picker = Arc::new(FakePicker::answering_zip(
            picked(PickedKind::File, "Fixture Game.zip"),
            &archive,
        ));
        let mut rig = rig(0, Some(picker), Some(&dest));
        tap_add(&mut rig.app);
        tap_spot(&mut rig.app, LauncherSpot::AddFile);
        tick_until(&mut rig.app, |app| {
            app.import.is_none() && app.scene().is_some_and(|s| s.message().is_some())
        });
        let message = rig.app.scene().unwrap().message().unwrap().to_owned();
        // The folder, and no archive next to it, whether the pick was added or refused.
        assert_eq!(dest.entries(), ["fixture-game"]);
        if round == 0 {
            assert_eq!(message, "Added fixture-game");
            assert!(dest.0.join("fixture-game/Data/MapData/a.mps").is_file());
            assert!(!dest.0.join("fixture-game/readme.txt").exists());
        } else {
            assert_eq!(
                message,
                "\"fixture-game\" is already added. Remove it first."
            );
        }
    }
}

#[test]
fn the_import_dialog_shows_while_the_copy_runs_and_back_cancels_it() {
    let dest = Dest::new();
    let picker = Arc::new(FakePicker::answering(
        picked(PickedKind::Folder, "Fixture Game"),
        files(),
    ));
    picker
        .hold
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let mut rig = rig(0, Some(picker.clone()), Some(&dest));
    tap_add(&mut rig.app);
    tap_spot(&mut rig.app, LauncherSpot::AddFolder);
    tick_until(&mut rig.app, |app| {
        app.scene().is_some_and(|s| s.is_importing())
    });
    // Back asks to stop the copy instead of leaving the app.
    rig.app.on_key(&back(), None, ElementState::Pressed, false);
    assert!(!rig.app.exit_requested());
    picker
        .hold
        .store(false, std::sync::atomic::Ordering::Relaxed);
    tick_until(&mut rig.app, |app| app.import.is_none());
    assert!(!rig.app.scene().unwrap().is_importing());
    assert_eq!(
        rig.app.scene().unwrap().message(),
        Some("Adding the game was cancelled.")
    );
    assert_eq!(
        dest.entries(),
        Vec::<String>::new(),
        "the partial copy is gone"
    );
}

#[test]
fn the_cancel_button_stops_the_import_too() {
    let dest = Dest::new();
    let picker = Arc::new(FakePicker::answering(
        picked(PickedKind::Folder, "Fixture Game"),
        files(),
    ));
    picker
        .hold
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let mut rig = rig(0, Some(picker.clone()), Some(&dest));
    tap_add(&mut rig.app);
    tap_spot(&mut rig.app, LauncherSpot::AddFolder);
    tick_until(&mut rig.app, |app| {
        app.scene().is_some_and(|s| s.is_importing())
    });
    tap_spot(&mut rig.app, LauncherSpot::CancelImport);
    picker
        .hold
        .store(false, std::sync::atomic::Ordering::Relaxed);
    tick_until(&mut rig.app, |app| app.import.is_none());
    assert_eq!(dest.entries(), Vec::<String>::new());
}

#[test]
fn a_game_that_cannot_be_added_says_why() {
    let dest = Dest::new();
    // No game in the folder.
    let picker = Arc::new(FakePicker::answering(
        picked(PickedKind::Folder, "Docs"),
        vec![("Docs/readme.txt".into(), b"x".to_vec())],
    ));
    let mut rig = rig(0, Some(picker.clone()), Some(&dest));
    tap_add(&mut rig.app);
    tap_spot(&mut rig.app, LauncherSpot::AddFolder);
    tick_until(&mut rig.app, |app| {
        app.import.is_none() && app.scene().is_some_and(|s| s.message().is_some())
    });
    let message = rig.app.scene().unwrap().message().unwrap().to_owned();
    assert!(message.contains("game's own folder"), "{message}");
    assert_eq!(dest.entries(), Vec::<String>::new());

    // A protected one is refused in the refusal's words.
    *picker.answer.lock().unwrap() = Some(picked(PickedKind::Folder, "Pro"));
    let protected = Arc::new(FakePicker::answering(
        picked(PickedKind::Folder, "Pro"),
        vec![
            ("Pro/GamePro.exe".into(), b"MZ".to_vec()),
            ("Pro/Data.bin".into(), b"x".to_vec()),
        ],
    ));
    let mut rig = self::rig(0, Some(protected), Some(&dest));
    tap_add(&mut rig.app);
    tap_spot(&mut rig.app, LauncherSpot::AddFolder);
    tick_until(&mut rig.app, |app| {
        app.import.is_none() && app.scene().is_some_and(|s| s.message().is_some())
    });
    assert_eq!(
        rig.app.scene().unwrap().message(),
        Some(wolf_host::Refusal::Protected.to_string().as_str())
    );
}

#[test]
fn a_pick_that_is_not_a_game_file_or_was_backed_out_of_says_so_or_nothing() {
    for (kind, expected) in [
        (PickedKind::Rejected, Some(".zip")),
        (PickedKind::Error, Some("could not be opened")),
        (PickedKind::Cancelled, None),
    ] {
        let dest = Dest::new();
        let picker = Arc::new(FakePicker::answering(picked(kind, ""), Vec::new()));
        let mut rig = rig(0, Some(picker), Some(&dest));
        tap_add(&mut rig.app);
        tap_spot(&mut rig.app, LauncherSpot::AddFile);
        tick(&mut rig.app);
        assert!(rig.app.import.is_none());
        let message = rig.app.scene().unwrap().message();
        match expected {
            Some(text) => assert!(message.is_some_and(|m| m.contains(text)), "{kind:?}"),
            None => assert_eq!(message, None),
        }
    }
}

#[test]
fn without_a_picker_or_a_folder_the_player_is_told() {
    let mut no_picker = rig(0, None, None);
    tap_add(&mut no_picker.app);
    tap_spot(&mut no_picker.app, LauncherSpot::AddFolder);
    assert!(no_picker.app.scene().unwrap().message().is_some());

    let picker = Arc::new(FakePicker::answering(
        picked(PickedKind::Folder, "Fixture Game"),
        files(),
    ));
    let mut no_folder = rig(0, Some(picker), None);
    tap_add(&mut no_folder.app);
    tap_spot(&mut no_folder.app, LauncherSpot::AddFolder);
    tick(&mut no_folder.app);
    assert!(no_folder.app.import.is_none());
    assert!(no_folder.app.scene().unwrap().message().is_some());
}

#[test]
fn a_long_press_then_remove_deletes_the_game_and_keeps_its_saves() {
    let mut rig = rig(3, None, None);
    let at = hold_card(&mut rig.app, 2);
    assert!(rig.app.scene().unwrap().has_dialog(), "the action sheet");
    rig.app.on_touch(1, TouchPhase::Ended, at.0, at.1);
    assert!(
        rig.app.is_launcher(),
        "holding is not tapping: nothing started"
    );
    tap_spot(&mut rig.app, LauncherSpot::Tab(2));
    tap_spot(&mut rig.app, LauncherSpot::RemoveRow);
    assert!(
        rig.removed.borrow().is_empty(),
        "nothing is deleted before the answer"
    );
    tap_spot(&mut rig.app, LauncherSpot::ConfirmRemove);
    assert_eq!(*rig.removed.borrow(), ["game-2"]);
    assert_eq!(rig.app.scene().unwrap().games().len(), 2);
    assert_eq!(
        rig.app.scene().unwrap().message(),
        Some("Removed Game 2. Its saves and their earlier copies are kept.")
    );
    assert!(rig.scans.get() >= 2);
}

#[test]
fn the_dots_of_a_list_row_open_the_same_action_sheet_without_a_long_press() {
    let (mut app, started, _) = launcher(3);
    tap_spot(&mut app, LauncherSpot::LayoutToggle);
    tap_spot(&mut app, LauncherSpot::CardMenu(2));
    assert!(app.scene().unwrap().has_dialog());
    assert!(app.is_launcher());
    tap_spot(&mut app, LauncherSpot::Play);
    assert!(!app.is_launcher(), "Play Game starts it");
    assert_eq!(*started.borrow(), ["game-2"]);
}

#[test]
fn keeping_the_game_removes_nothing() {
    let mut rig = rig(3, None, None);
    ask_remove(&mut rig.app, 0);
    tap_spot(&mut rig.app, LauncherSpot::CancelRemove);
    assert!(rig.removed.borrow().is_empty());
    assert_eq!(rig.count.get(), 3);
    // Back closes the question too.
    ask_remove(&mut rig.app, 0);
    rig.app.on_key(&back(), None, ElementState::Pressed, false);
    rig.app.on_key(&back(), None, ElementState::Released, false);
    assert!(!rig.app.exit_requested());
    // And once more for the action sheet under it, if it is still up.
    while rig.app.scene().unwrap().has_dialog() {
        rig.app.on_key(&back(), None, ElementState::Pressed, false);
        rig.app.on_key(&back(), None, ElementState::Released, false);
    }
    assert!(!rig.app.exit_requested());
    assert!(rig.removed.borrow().is_empty());
}

/// Counts how often the system bars are hidden again.
fn count_system_ui(app: &mut MobileApp) -> Rc<Cell<u32>> {
    let hidden = Rc::new(Cell::new(0));
    let count = hidden.clone();
    app.set_system_ui(move || count.set(count.get() + 1));
    hidden
}

#[test]
fn a_resize_to_the_same_size_between_the_two_halves_of_a_tap_keeps_the_tap() {
    let mut rig = rig(0, None, None);
    let (x, y) = spot(&mut rig.app, LauncherSpot::Add);
    rig.app.on_touch(1, TouchPhase::Started, x, y);
    // Hiding the system bars makes the system send the same size again.
    rig.app.on_resize(PhysicalSize::new(W, H));
    rig.app.on_touch(1, TouchPhase::Ended, x, y);
    assert!(rig.app.scene().unwrap().has_dialog(), "the Add menu opens");
}

#[test]
fn a_resize_to_the_same_size_does_not_hide_the_system_bars_again() {
    let mut rig = rig(0, None, None);
    let hidden = count_system_ui(&mut rig.app);
    rig.app.on_resize(PhysicalSize::new(W, H));
    assert_eq!(hidden.get(), 0, "nothing changed");
    rig.app.on_resize(PhysicalSize::new(H, W));
    assert_eq!(hidden.get(), 1, "a rotation hides them once");
    // The system's echo of that rotation is ignored.
    rig.app.on_resize(PhysicalSize::new(H, W));
    assert_eq!(hidden.get(), 1);
    assert_eq!(rig.app.scene().unwrap().size(), (H, W));
}

#[test]
fn a_real_resize_between_the_two_halves_of_a_tap_cancels_it() {
    let mut rig = rig(0, None, None);
    let (x, y) = spot(&mut rig.app, LauncherSpot::Add);
    rig.app.on_touch(1, TouchPhase::Started, x, y);
    rig.app.on_resize(PhysicalSize::new(H, W));
    rig.app.on_touch(1, TouchPhase::Ended, x, y);
    assert!(!rig.app.scene().unwrap().has_dialog());
}

#[test]
fn a_resize_to_the_same_size_keeps_a_finger_held_on_the_game() {
    let mut app = app();
    count_system_ui(&mut app);
    app.on_touch(1, TouchPhase::Started, 1200.0, 540.0);
    let held = app.tracker().snapshot();
    app.on_resize(PhysicalSize::new(W, H));
    assert_eq!(app.tracker().snapshot(), held);
    assert!(app.game_fingers.contains(&1));
}

#[test]
fn the_library_lists_what_is_there_when_it_is_refreshed() {
    let mut rig = rig(1, None, None);
    rig.count.set(4);
    rig.app.refresh_games();
    assert_eq!(rig.app.scene().unwrap().games().len(), 4);
}

// --- the settings screen and the SoundFont ------------------------------------------------

/// The bytes of a SoundFont as far as the app checks: RIFF, a size and the form type.
fn soundfont_bytes(payload: usize) -> Vec<u8> {
    let mut bytes = b"RIFF".to_vec();
    bytes.extend_from_slice(&u32::try_from(payload + 4).unwrap().to_le_bytes());
    bytes.extend_from_slice(b"sfbk");
    bytes.resize(12 + payload, 0);
    bytes
}

fn soundfont_picker(name: &str, bytes: Vec<u8>) -> Arc<FakePicker> {
    Arc::new(FakePicker {
        free: Some(u64::MAX),
        ..FakePicker::answering(
            picked(PickedKind::File, name),
            vec![(name.to_owned(), bytes)],
        )
    })
}

/// The library app with the settings kept below `home`, as the entry point sets them up.
fn settings_rig(picker: Option<Arc<FakePicker>>, home: &Dest, games: &Dest) -> Rig {
    let mut rig = rig(1, picker, Some(games));
    rig.app.set_settings(
        home.0.join("internal/settings.ini"),
        home.0.join("Soundfonts"),
    );
    rig
}

/// Taps the gear: the settings modal opens over the library.
fn open_settings(app: &mut MobileApp) {
    tap_spot(app, LauncherSpot::Settings);
    assert!(app.session.is_open());
}

/// Opens the library options sheet (the SoundFont file, the shared folder).
fn open_options(app: &mut MobileApp) {
    tap_spot(app, LauncherSpot::Options);
    assert!(app.scene().unwrap().has_dialog());
}

fn option_index(app: &MobileApp, label: &str) -> Option<usize> {
    app.scene()
        .unwrap()
        .options()
        .iter()
        .position(|option| option.label == label)
}

/// Taps option `label` of the options sheet, which is up.
fn tap_option(app: &mut MobileApp, label: &str) {
    let at = option_index(app, label).unwrap_or_else(|| panic!("no option {label}"));
    tap_spot(app, LauncherSpot::Option(at));
}

fn row_value(app: &MobileApp) -> String {
    app.settings_rows().unwrap()[0].value.clone()
}

/// Chooses the SoundFont the picker answers with, and waits for the copy to end.
fn choose_soundfont(rig: &mut Rig) {
    open_options(&mut rig.app);
    tap_option(&mut rig.app, "Choose a file");
    tick_until(&mut rig.app, |app| {
        app.soundfont_job.is_none() && app.scene().is_some_and(|s| s.message().is_some())
    });
}

/// The window pixel at the middle of `which` on the open settings modal.
fn modal_spot(app: &mut MobileApp, which: wolf_host_ui::ModalSpot) -> (f64, f64) {
    let (width, height) = app.screen;
    let (x, y) = app
        .session
        .modal_spot(width, height, which)
        .expect("the modal is open");
    (f64::from(x), f64::from(y))
}

fn tap_modal(app: &mut MobileApp, which: wolf_host_ui::ModalSpot) {
    let at = modal_spot(app, which);
    tap_at(app, at);
}

/// Turns the wheel over the open modal until `spot` is well inside the window.
fn scroll_to(app: &mut MobileApp, spot: wolf_host_ui::ModalSpot) {
    // The modal may stand as a drawer at one side: the wheel must turn over the modal itself.
    app.pointer_at = (modal_spot(app, spot).0, f64::from(app.screen.1) / 2.0);
    for _ in 0..40 {
        if modal_spot(app, spot).1 < f64::from(app.screen.1) * 0.7 {
            break;
        }
        app.on_wheel(winit::event::MouseScrollDelta::LineDelta(0.0, -2.0));
    }
}

/// Opens the settings of a running game with the system Back button.
fn tap_gear_of(app: &mut MobileApp) {
    let back = Key::Named(NamedKey::BrowserBack);
    app.on_key(&back, None, ElementState::Pressed, false);
    app.on_key(&back, None, ElementState::Released, false);
}

fn game_zero_context() -> SettingsContext {
    SettingsContext::Game {
        title: "Game 0".to_owned(),
        game_id: "game-0".to_owned(),
    }
}

/// Opens "Game Settings" of the first game from its action sheet.
fn open_game_settings(app: &mut MobileApp) {
    tap_spot(app, LauncherSpot::CardMenu(0));
    tap_spot(app, LauncherSpot::GameSettings);
    assert!(app.session.is_open());
}

#[test]
fn the_library_gear_opens_the_system_settings_and_its_button_only_closes() {
    let (home, games) = (Dest::new(), Dest::new());
    let mut rig = settings_rig(None, &home, &games);
    open_settings(&mut rig.app);
    assert_eq!(rig.app.session.context(), &SettingsContext::System);
    tap_modal(&mut rig.app, wolf_host_ui::ModalSpot::Return);
    assert!(!rig.app.session.is_open());
    assert!(rig.app.is_launcher());
    assert!(!rig.app.exit_requested());
}

#[test]
fn game_settings_of_the_action_sheet_are_kept_for_that_game_alone() {
    let (home, games) = (Dest::new(), Dest::new());
    let mut rig = settings_rig(None, &home, &games);
    open_game_settings(&mut rig.app);
    assert_eq!(rig.app.session.context(), &game_zero_context());
    assert!(!rig.app.session.settings().left_handed);
    scroll_to(&mut rig.app, wolf_host_ui::ModalSpot::LeftHanded);
    tap_modal(&mut rig.app, wolf_host_ui::ModalSpot::LeftHanded);
    assert!(rig.app.session.settings().left_handed);
    tap_modal(&mut rig.app, wolf_host_ui::ModalSpot::Close);
    assert!(!rig.app.session.is_open());
    // Only the difference is on disk, in the game's file; the system's file was never written.
    let file = games.0.join("GameSettings/game-0.ini");
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains("left_handed=1"), "{text}");
    assert!(!text.contains("pad_opacity"), "{text}");
    assert!(!home.0.join("internal/settings.ini").exists());
    // The library is back on the system settings, and the context with them.
    assert_eq!(rig.app.session.context(), &SettingsContext::System);
    assert!(!rig.app.session.settings().left_handed);
    assert!(rig.app.game_scope.is_none());
    // The gear shows the system's: the game's choice did not leak into them.
    open_settings(&mut rig.app);
    assert!(!rig.app.session.settings().left_handed);
}

#[test]
fn game_settings_start_from_the_overrides_on_disk_over_the_system_settings() {
    let (home, games) = (Dest::new(), Dest::new());
    let mut rig = settings_rig(None, &home, &games);
    let file = games.0.join("GameSettings/game-0.ini");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "left_handed=1\n").unwrap();
    open_game_settings(&mut rig.app);
    assert!(rig.app.session.settings().left_handed);
    // Everything the file leaves out is the system's.
    assert_eq!(
        rig.app.session.settings().pad_opacity,
        PlayerSettings::default().pad_opacity
    );
}

#[test]
fn reset_to_defaults_drops_the_overrides_and_keeps_the_modal_open() {
    let (home, games) = (Dest::new(), Dest::new());
    let mut rig = settings_rig(None, &home, &games);
    let file = games.0.join("GameSettings/game-0.ini");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "left_handed=1\n").unwrap();
    open_game_settings(&mut rig.app);
    assert!(rig.app.session.settings().left_handed);
    tap_modal(&mut rig.app, wolf_host_ui::ModalSpot::Return);
    assert!(rig.app.session.is_open());
    assert!(!file.exists());
    assert!(!rig.app.session.settings().left_handed);
    assert!(!rig.app.session.has_unsaved());
    tap_modal(&mut rig.app, wolf_host_ui::ModalSpot::Close);
    assert!(!file.exists(), "closing writes nothing back");
}

#[test]
fn a_game_runs_with_its_overrides_and_the_library_goes_back_to_the_systems() {
    let (home, games) = (Dest::new(), Dest::new());
    let mut rig = settings_rig(None, &home, &games);
    let file = games.0.join("GameSettings/game-0.ini");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "left_handed=1\n").unwrap();
    rig.app.start_game(0);
    assert!(!rig.app.is_launcher());
    assert!(rig.app.player_settings().left_handed);
    assert_eq!(rig.app.session.context(), &game_zero_context());
    // The gear of the game edits the game's file, and its button returns to the library.
    tap_gear_of(&mut rig.app);
    assert!(rig.app.session.is_open());
    scroll_to(&mut rig.app, wolf_host_ui::ModalSpot::LeftHanded);
    tap_modal(&mut rig.app, wolf_host_ui::ModalSpot::LeftHanded);
    assert!(!rig.app.session.settings().left_handed);
    tap_modal(&mut rig.app, wolf_host_ui::ModalSpot::Return);
    assert!(rig.app.is_launcher());
    assert!(
        !file.exists(),
        "the override equals the system's settings again, so nothing is kept"
    );
    assert!(!home.0.join("internal/settings.ini").exists());
    assert_eq!(rig.app.session.context(), &SettingsContext::System);
    assert!(!rig.app.session.settings().left_handed);
}

#[test]
fn every_touch_on_the_library_modal_draws_it_again() {
    let (home, games) = (Dest::new(), Dest::new());
    let mut rig = settings_rig(None, &home, &games);
    open_settings(&mut rig.app);
    let _ = std::mem::take(&mut rig.app.overlay_dirty);
    let (x, y) = modal_spot(&mut rig.app, wolf_host_ui::ModalSpot::LeftHanded);
    for phase in [TouchPhase::Started, TouchPhase::Moved, TouchPhase::Ended] {
        rig.app.on_touch(1, phase, x, y);
        assert!(
            std::mem::take(&mut rig.app.overlay_dirty),
            "{phase:?} left the modal undrawn"
        );
    }
    // The focus pill glides after a tap: frames keep being asked for, and it comes to rest.
    let mut frames = 0;
    while rig.app.session.is_animating() && frames < 600 {
        let _ = rig
            .app
            .session
            .compose(W, H, &wolf_render::overlay::HudStats::default());
        std::thread::sleep(Duration::from_millis(5));
        frames += 1;
    }
    assert!(
        !rig.app.session.is_animating(),
        "the modal never came to rest"
    );
}

#[test]
fn the_gear_opens_the_settings_modal_over_the_library_and_back_closes_it() {
    let (home, games) = (Dest::new(), Dest::new());
    let mut rig = settings_rig(None, &home, &games);
    open_settings(&mut rig.app);
    assert!(rig.app.is_launcher(), "the library stays under the modal");
    // The system key closes the modal; on the library it leaves the app.
    rig.app.on_key(&back(), None, ElementState::Pressed, false);
    assert!(!rig.app.session.is_open());
    assert!(!rig.app.exit_requested());
    rig.app.on_key(&back(), None, ElementState::Pressed, false);
    assert!(rig.app.exit_requested());
}

#[test]
fn the_open_modal_takes_the_touches_the_library_would_get() {
    let (home, games) = (Dest::new(), Dest::new());
    let mut rig = settings_rig(None, &home, &games);
    let card = spot(&mut rig.app, LauncherSpot::Card(0));
    open_settings(&mut rig.app);
    rig.app.on_touch(1, TouchPhase::Started, card.0, card.1);
    rig.app.on_touch(1, TouchPhase::Ended, card.0, card.1);
    assert!(rig.app.is_launcher(), "no game started under the modal");
}

#[test]
fn the_options_sheet_offers_the_soundfont_file_and_back_closes_it() {
    let (home, games) = (Dest::new(), Dest::new());
    let mut rig = settings_rig(None, &home, &games);
    open_options(&mut rig.app);
    let options = rig.app.scene().unwrap().options().to_vec();
    assert_eq!(options.len(), 1);
    assert_eq!(options[0].label, "Choose a file");
    assert_eq!(options[0].detail, "Soundfont: Built-in (microGM)");
    assert_eq!(row_value(&rig.app), "Built-in (microGM)");
    rig.app.on_key(&back(), None, ElementState::Pressed, false);
    assert!(!rig.app.scene().unwrap().has_dialog());
    assert!(!rig.app.exit_requested());
    rig.app.on_key(&back(), None, ElementState::Pressed, false);
    assert!(rig.app.exit_requested());
}

#[test]
fn without_a_place_to_keep_settings_the_player_is_told() {
    let mut rig = rig(1, None, None);
    tap_spot(&mut rig.app, LauncherSpot::Settings);
    assert!(!rig.app.session.is_open());
    assert!(rig.app.scene().unwrap().message().is_some());
}

#[test]
fn choosing_a_soundfont_asks_the_picker_copies_it_and_shows_it() {
    let (home, games) = (Dest::new(), Dest::new());
    let picker = soundfont_picker("Piano.sf2", soundfont_bytes(5000));
    let mut rig = settings_rig(Some(picker.clone()), &home, &games);
    choose_soundfont(&mut rig);
    assert_eq!(*picker.shown.lock().unwrap(), ["soundfont"]);
    assert_eq!(
        rig.app.scene().unwrap().message(),
        Some("Soundfont set to Piano.sf2")
    );
    assert_eq!(row_value(&rig.app), "Piano.sf2 (5 KB)");
    assert_eq!(
        std::fs::read(home.0.join("Soundfonts/Piano.sf2")).unwrap(),
        soundfont_bytes(5000)
    );
    assert_eq!(
        wolf_host::Settings::load(&home.0.join("internal/settings.ini")).soundfont,
        wolf_host::SoundFontChoice::File("Piano.sf2".into())
    );
    // A SoundFont is not a game: nothing went to the library's folder.
    assert_eq!(games.entries(), Vec::<String>::new());
    assert!(rig.app.import.is_none());
    // The progress is gone, and the options now offer the built-in one.
    assert!(!rig.app.scene().unwrap().has_dialog());
    assert!(option_index(&rig.app, "Use the built-in one").is_some());
}

#[test]
fn a_file_that_is_no_soundfont_says_so_and_changes_nothing() {
    let (home, games) = (Dest::new(), Dest::new());
    let picker = soundfont_picker("Fake.sf2", b"definitely not a soundfont".to_vec());
    let mut rig = settings_rig(Some(picker), &home, &games);
    choose_soundfont(&mut rig);
    assert_eq!(
        rig.app.scene().unwrap().message(),
        Some("That file is not a SoundFont (.sf2).")
    );
    assert_eq!(row_value(&rig.app), "Built-in (microGM)");
    assert!(!home.0.join("internal/settings.ini").exists());
    let left = std::fs::read_dir(home.0.join("Soundfonts")).map_or(0, Iterator::count);
    assert_eq!(left, 0, "no copy, not even a hidden one");
}

#[test]
fn a_pick_that_is_not_a_sf2_or_was_backed_out_of_says_so_or_nothing() {
    for (kind, name, expected) in [
        (PickedKind::Rejected, "Data.wolf", Some(".sf2")),
        (PickedKind::File, "Game.zip", Some(".sf2")),
        (PickedKind::Error, "", Some("could not be opened")),
        (PickedKind::Cancelled, "", None),
    ] {
        let (home, games) = (Dest::new(), Dest::new());
        let picker = Arc::new(FakePicker::answering(picked(kind, name), Vec::new()));
        let mut rig = settings_rig(Some(picker), &home, &games);
        open_options(&mut rig.app);
        tap_option(&mut rig.app, "Choose a file");
        tick(&mut rig.app);
        assert!(rig.app.soundfont_job.is_none(), "{kind:?}");
        let message = rig.app.scene().unwrap().message();
        match expected {
            Some(text) => assert!(
                message.is_some_and(|m| m.contains(text)),
                "{kind:?}: {message:?}"
            ),
            None => assert_eq!(message, None, "{kind:?}"),
        }
        assert_eq!(row_value(&rig.app), "Built-in (microGM)");
    }
}

#[test]
fn a_game_pick_still_rejects_a_sf2_file() {
    // The game flow is untouched: the Java side answers `rejected` for it, and the importer
    // says what a game pick wants.
    let dest = Dest::new();
    let picker = Arc::new(FakePicker::answering(
        picked(PickedKind::Rejected, "Piano.sf2"),
        Vec::new(),
    ));
    let mut rig = rig(0, Some(picker.clone()), Some(&dest));
    tap_add(&mut rig.app);
    tap_spot(&mut rig.app, LauncherSpot::AddFile);
    tick(&mut rig.app);
    assert_eq!(*picker.shown.lock().unwrap(), ["file"]);
    let message = rig.app.scene().unwrap().message().unwrap();
    assert!(message.contains(".zip"), "{message}");
    assert!(rig.app.soundfont_job.is_none());
}

#[test]
fn cancelling_in_the_middle_of_the_copy_leaves_the_old_choice_and_no_partial_file() {
    let (home, games) = (Dest::new(), Dest::new());
    std::fs::create_dir_all(home.0.join("Soundfonts")).unwrap();
    std::fs::write(home.0.join("Soundfonts/Old.sf2"), soundfont_bytes(10)).unwrap();
    std::fs::create_dir_all(home.0.join("internal")).unwrap();
    std::fs::write(
        home.0.join("internal/settings.ini"),
        "soundfont=file:Old.sf2\n",
    )
    .unwrap();
    let picker = soundfont_picker("New.sf2", soundfont_bytes(5000));
    picker
        .hold
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let mut rig = settings_rig(Some(picker.clone()), &home, &games);
    open_options(&mut rig.app);
    tap_option(&mut rig.app, "Choose a file");
    tick_until(&mut rig.app, |app| {
        app.scene().is_some_and(|s| s.is_importing())
    });
    tap_spot(&mut rig.app, LauncherSpot::CancelImport);
    picker
        .hold
        .store(false, std::sync::atomic::Ordering::Relaxed);
    tick_until(&mut rig.app, |app| app.soundfont_job.is_none());
    assert_eq!(
        rig.app.scene().unwrap().message(),
        Some("Adding the SoundFont was cancelled.")
    );
    assert_eq!(row_value(&rig.app), "Old.sf2 (22 B)");
    let mut names: Vec<String> = std::fs::read_dir(home.0.join("Soundfonts"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(names, ["Old.sf2"]);
    assert_eq!(
        std::fs::read_to_string(home.0.join("internal/settings.ini")).unwrap(),
        "soundfont=file:Old.sf2\n"
    );
}

#[test]
fn back_in_the_middle_of_the_copy_asks_to_stop_it_and_stays_on_the_library() {
    let (home, games) = (Dest::new(), Dest::new());
    let picker = soundfont_picker("New.sf2", soundfont_bytes(5000));
    picker
        .hold
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let mut rig = settings_rig(Some(picker.clone()), &home, &games);
    open_options(&mut rig.app);
    tap_option(&mut rig.app, "Choose a file");
    tick_until(&mut rig.app, |app| {
        app.scene().is_some_and(|s| s.is_importing())
    });
    rig.app.on_key(&back(), None, ElementState::Pressed, false);
    picker
        .hold
        .store(false, std::sync::atomic::Ordering::Relaxed);
    tick_until(&mut rig.app, |app| app.soundfont_job.is_none());
    assert!(rig.app.is_launcher());
    assert!(!rig.app.exit_requested());
    assert_eq!(row_value(&rig.app), "Built-in (microGM)");
}

#[test]
fn using_the_built_in_one_deletes_the_copy_and_is_offered_only_while_a_file_is_chosen() {
    let (home, games) = (Dest::new(), Dest::new());
    let picker = soundfont_picker("Piano.sf2", soundfont_bytes(500));
    let mut rig = settings_rig(Some(picker), &home, &games);
    open_options(&mut rig.app);
    assert!(option_index(&rig.app, "Use the built-in one").is_none());
    rig.app.on_key(&back(), None, ElementState::Pressed, false);
    choose_soundfont(&mut rig);
    open_options(&mut rig.app);
    tap_option(&mut rig.app, "Use the built-in one");
    assert_eq!(row_value(&rig.app), "Built-in (microGM)");
    assert!(!home.0.join("Soundfonts/Piano.sf2").exists());
    let saved = std::fs::read_to_string(home.0.join("internal/settings.ini")).unwrap();
    assert!(saved.contains("soundfont=builtin\n"), "{saved}");
    assert_eq!(
        rig.app.scene().unwrap().message(),
        Some("Using the built-in SoundFont.")
    );
    open_options(&mut rig.app);
    assert!(option_index(&rig.app, "Use the built-in one").is_none());
}

#[test]
fn a_chosen_file_that_vanished_shows_the_built_in_one_when_the_screen_opens() {
    let (home, games) = (Dest::new(), Dest::new());
    std::fs::create_dir_all(home.0.join("internal")).unwrap();
    std::fs::write(
        home.0.join("internal/settings.ini"),
        "soundfont=file:Gone.sf2\n",
    )
    .unwrap();
    let mut rig = settings_rig(None, &home, &games);
    assert_eq!(row_value(&rig.app), "Built-in (microGM)");
    open_options(&mut rig.app);
    assert!(option_index(&rig.app, "Use the built-in one").is_none());
}

#[test]
fn the_choice_survives_a_new_app_instance() {
    let (home, games) = (Dest::new(), Dest::new());
    let picker = soundfont_picker("Piano.sf2", soundfont_bytes(5000));
    let mut first = settings_rig(Some(picker), &home, &games);
    choose_soundfont(&mut first);
    drop(first);
    let second = settings_rig(None, &home, &games);
    assert_eq!(row_value(&second.app), "Piano.sf2 (5 KB)");
}

#[test]
fn a_rotation_with_the_options_sheet_open_is_not_swallowed() {
    let (home, games) = (Dest::new(), Dest::new());
    let mut rig = settings_rig(None, &home, &games);
    let hidden = count_system_ui(&mut rig.app);
    open_options(&mut rig.app);
    // The system's echo of the same size changes nothing.
    rig.app.on_resize(PhysicalSize::new(W, H));
    assert_eq!(hidden.get(), 0);
    assert!(rig.app.scene().unwrap().has_dialog());
    // A real rotation lays the screen out again, with the sheet kept.
    rig.app.on_resize(PhysicalSize::new(H, W));
    assert_eq!(hidden.get(), 1);
    assert!(rig.app.scene().unwrap().has_dialog());
    assert_eq!(rig.app.scene().unwrap().size(), (H, W));
    rig.app.on_key(&back(), None, ElementState::Pressed, false);
    assert!(!rig.app.scene().unwrap().has_dialog());
}

#[test]
fn a_resize_to_the_same_size_between_the_halves_of_a_tap_on_settings_keeps_the_tap() {
    let (home, games) = (Dest::new(), Dest::new());
    let mut rig = settings_rig(None, &home, &games);
    let (x, y) = spot(&mut rig.app, LauncherSpot::Settings);
    rig.app.on_touch(1, TouchPhase::Started, x, y);
    rig.app.on_resize(PhysicalSize::new(W, H));
    rig.app.on_touch(1, TouchPhase::Ended, x, y);
    assert!(rig.app.session.is_open());
    // A real rotation between the halves cancels it, as for Add game.
    rig.app.on_key(&back(), None, ElementState::Pressed, false);
    rig.app.on_key(&back(), None, ElementState::Released, false);
    assert!(!rig.app.session.is_open());
    let (x, y) = spot(&mut rig.app, LauncherSpot::Settings);
    rig.app.on_touch(1, TouchPhase::Started, x, y);
    rig.app.on_resize(PhysicalSize::new(H, W));
    rig.app.on_touch(1, TouchPhase::Ended, x, y);
    assert!(!rig.app.session.is_open());
}

#[test]
fn every_button_is_on_the_screen_and_works_at_the_portrait_and_landscape_sizes() {
    let inside = |(x, y): (f64, f64), (w, h): (u32, u32)| {
        x > 0.0 && x < f64::from(w) && y > 0.0 && y < f64::from(h)
    };
    for size in PORTRAIT.iter().flat_map(|&(w, h)| [(w, h), (h, w)]) {
        let (home, games) = (Dest::new(), Dest::new());
        let picker = soundfont_picker("Piano.sf2", soundfont_bytes(500));
        picker
            .hold
            .store(true, std::sync::atomic::Ordering::Relaxed);
        let mut rig = settings_rig(Some(picker.clone()), &home, &games);
        rig.app.on_resize(PhysicalSize::new(size.0, size.1));
        // The library's header buttons and its first card.
        for which in [
            LauncherSpot::Settings,
            LauncherSpot::Add,
            LauncherSpot::Options,
            LauncherSpot::Card(0),
        ] {
            assert!(
                inside(spot(&mut rig.app, which), size),
                "{size:?}: {which:?}"
            );
        }
        // The options sheet, the copy's Cancel, then the modal by the gear.
        open_options(&mut rig.app);
        let choose = option_index(&rig.app, "Choose a file").unwrap();
        assert!(
            inside(spot(&mut rig.app, LauncherSpot::Option(choose)), size),
            "{size:?}: Choose a file"
        );
        tap_option(&mut rig.app, "Choose a file");
        tick_until(&mut rig.app, |app| {
            app.scene().is_some_and(|s| s.is_importing())
        });
        assert!(
            inside(spot(&mut rig.app, LauncherSpot::CancelImport), size),
            "{size:?}: copy Cancel"
        );
        tap_spot(&mut rig.app, LauncherSpot::CancelImport);
        picker
            .hold
            .store(false, std::sync::atomic::Ordering::Relaxed);
        tick_until(&mut rig.app, |app| app.soundfont_job.is_none());
        open_settings(&mut rig.app);
        rig.app.on_key(&back(), None, ElementState::Pressed, false);
        assert!(!rig.app.session.is_open(), "{size:?}");
    }
}

// ----- customization: favorites and the details of a game -----

mod customization {
    use super::*;
    use pretty_assertions::assert_eq;

    /// An app on a real library in a temp folder: one game, the settings in `internal`.
    struct Custom {
        app: MobileApp,
        root: Dest,
    }

    impl Custom {
        fn new(picker: Option<Arc<FakePicker>>) -> Self {
            let root = Dest::new();
            for (path, bytes) in [
                ("Games/Fixture Game/Data/BasicData/Game.dat", game_dat()),
                ("Games/Fixture Game/Game.exe", b"MZ".to_vec()),
            ] {
                let file = root.0.join(path);
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::write(file, bytes).unwrap();
            }
            let app = Self::app_over(&root, picker);
            Self { app, root }
        }

        /// A new run of the app over the files in `root`.
        fn app_over(root: &Dest, picker: Option<Arc<FakePicker>>) -> MobileApp {
            let library = crate::library::DiskLibrary {
                location: Box::new(crate::location::AppFolders::new(Some(root.0.clone()))),
                key_file: None,
                legacy: None,
                paths: Some(wolf_host::library::LibraryPaths::in_root(
                    &root.0.join("internal"),
                )),
                with_audio: false,
                registry: std::rc::Rc::default(),
                platform: std::rc::Rc::new(wolf_host::library::SilentPlatform),
                patches: None,
            };
            let mut app = MobileApp::launcher(Box::new(library));
            app.set_settings(
                root.0.join("internal/settings.ini"),
                root.0.join("Soundfonts"),
            );
            if let Some(picker) = picker {
                app.set_picker(picker);
            }
            app.on_resize(PhysicalSize::new(W, H));
            app
        }

        fn game(&self) -> wolf_host::sideload::GameDescriptor {
            self.app.scene().unwrap().games()[0].clone()
        }

        fn settings_text(&self) -> String {
            std::fs::read_to_string(self.root.0.join("internal/settings.ini")).unwrap_or_default()
        }
    }

    /// A real 8 x 8 PNG.
    fn png() -> Vec<u8> {
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(8, 8, image::Rgba([200, 30, 30, 255]))
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        bytes.into_inner()
    }

    #[test]
    fn the_favorite_row_stars_the_game_and_the_star_stays_through_a_rescan_and_a_new_run() {
        let mut custom = Custom::new(None);
        assert!(!custom.game().is_favorite);
        tap_spot(&mut custom.app, LauncherSpot::CardMenu(0));
        tap_spot(&mut custom.app, LauncherSpot::FavoriteRow);
        assert!(custom.game().is_favorite);
        assert!(
            custom.settings_text().contains("favorite=fixture-game"),
            "{}",
            custom.settings_text()
        );
        custom.app.refresh_games();
        assert!(custom.game().is_favorite, "a rescan keeps the star");
        let again = Custom::app_over(&custom.root, None);
        assert!(again.scene().unwrap().games()[0].is_favorite, "a new run");

        // The same row takes it away.
        tap_spot(&mut custom.app, LauncherSpot::FavoriteRow);
        assert!(!custom.game().is_favorite);
        assert!(!custom.settings_text().contains("favorite="));
    }

    #[test]
    fn the_details_sheet_saves_a_title_and_a_version_the_library_then_shows() {
        let mut custom = Custom::new(None);
        tap_spot(&mut custom.app, LauncherSpot::CardMenu(0));
        tap_spot(&mut custom.app, LauncherSpot::EditRow);
        tap_spot(&mut custom.app, LauncherSpot::TitleField);
        custom.app.on_ime_commit(" Remix".to_owned());
        tap_spot(&mut custom.app, LauncherSpot::SaveDetails);
        assert_eq!(custom.game().title, "EasyWolf Blank Project Remix");
        // And it is still there at the next run.
        let again = Custom::app_over(&custom.root, None);
        assert_eq!(
            again.scene().unwrap().games()[0].title,
            "EasyWolf Blank Project Remix"
        );
    }

    #[test]
    fn change_icon_opens_the_image_picker_and_the_picked_image_becomes_the_icon() {
        let picker = Arc::new(FakePicker::answering(
            picked(PickedKind::File, "cover.png"),
            vec![("cover.png".to_owned(), png())],
        ));
        let mut custom = Custom::new(Some(picker.clone()));
        tap_spot(&mut custom.app, LauncherSpot::CardMenu(0));
        tap_spot(&mut custom.app, LauncherSpot::EditRow);
        tap_spot(&mut custom.app, LauncherSpot::ChangeIcon);
        assert_eq!(*picker.shown.lock().unwrap(), ["image"]);
        tick_until(&mut custom.app, |app| {
            app.scene().unwrap().details_form().icon != wolf_host_ui::slint_launcher::IconEdit::Keep
        });
        tap_spot(&mut custom.app, LauncherSpot::SaveDetails);
        assert_eq!(custom.game().icon, Some(png()));
    }

    #[test]
    fn a_file_that_is_no_image_is_said_and_changes_nothing() {
        for (kind, bytes) in [
            (PickedKind::Rejected, png()),
            (PickedKind::File, b"not an image".to_vec()),
        ] {
            let picker = Arc::new(FakePicker::answering(
                picked(kind, "cover.png"),
                vec![("cover.png".to_owned(), bytes)],
            ));
            let mut custom = Custom::new(Some(picker));
            tap_spot(&mut custom.app, LauncherSpot::CardMenu(0));
            tap_spot(&mut custom.app, LauncherSpot::EditRow);
            tap_spot(&mut custom.app, LauncherSpot::ChangeIcon);
            tick_until(&mut custom.app, |app| app.awaiting_pick.is_none());
            let scene = custom.app.scene().unwrap();
            assert!(scene.message().is_some(), "{kind:?}: the player is told");
            assert_eq!(
                scene.details_form().icon,
                wolf_host_ui::slint_launcher::IconEdit::Keep
            );
        }
    }
}

// ----- progress notifications and the wake lock of the jobs -----

mod job_notifications {
    use super::*;
    use crate::picker::fake::PostedNotification;
    use pretty_assertions::assert_eq;
    use std::sync::atomic::Ordering;
    use wolf_host::import::Progress;

    fn progress(files: (usize, usize), bytes: (u64, u64)) -> Progress {
        Progress {
            files_done: files.0,
            files_total: files.1,
            bytes_done: bytes.0,
            bytes_total: bytes.1,
        }
    }

    fn posted(picker: &FakePicker) -> Vec<PostedNotification> {
        picker.notifications.lock().unwrap().clone()
    }

    #[test]
    fn the_import_status_shows_percent_megabytes_and_files_or_just_the_files_found() {
        const MB: u64 = 1024 * 1024;
        assert_eq!(
            import_status(&progress((3, 12), (5 * MB / 2, 10 * MB))),
            "25% \u{2022} 2.5 MB / 10.0 MB (3/12 files)"
        );
        assert_eq!(
            import_status(&progress((7, 0), (0, 0))),
            "Extracting files (7 files)..."
        );
        assert_eq!(percent_of(&progress((0, 0), (0, 0)), true), 0);
        // Never above 100, whatever the counts say.
        assert_eq!(percent_of(&progress((0, 0), (11, 10)), true), 100);
        assert_eq!(
            percent_of(&progress((0, 0), (u64::MAX, u64::MAX)), true),
            100
        );
    }

    #[test]
    fn the_removal_status_counts_files() {
        assert_eq!(
            removal_status(&progress((50, 200), (0, 0))),
            "25% \u{2022} Deleting files (50/200)"
        );
        assert_eq!(
            removal_status(&progress((0, 0), (0, 0))),
            "0% \u{2022} Deleting files (0/0)"
        );
    }

    #[test]
    fn a_notification_waits_for_a_change_and_for_a_quarter_of_a_second() {
        let mut throttle = NoticeThrottle::default();
        let start = Instant::now();
        assert!(throttle.allows(start, "0%"), "the first goes out at once");
        assert!(
            !throttle.allows(start + Duration::from_millis(10), "1%"),
            "too soon"
        );
        assert!(
            !throttle.allows(start + Duration::from_millis(400), "0%"),
            "nothing changed"
        );
        assert!(throttle.allows(start + Duration::from_millis(250), "1%"));
        assert!(!throttle.allows(start + Duration::from_millis(300), "2%"));
        throttle.reset();
        assert!(throttle.allows(start + Duration::from_millis(301), "2%"));
    }

    #[test]
    fn an_import_posts_its_progress_and_a_dismissible_end_and_holds_the_wake_lock_meanwhile() {
        let dest = Dest::new();
        let picker = Arc::new(FakePicker::answering(
            picked(PickedKind::Folder, "Fixture Game"),
            files(),
        ));
        picker.hold.store(true, Ordering::Relaxed);
        let mut rig = rig(0, Some(picker.clone()), Some(&dest));
        tap_add(&mut rig.app);
        tap_spot(&mut rig.app, LauncherSpot::AddFolder);
        tick_until(&mut rig.app, |app| app.import.is_some());
        // The start is posted at once, ongoing, and the permission was asked for.
        let first = posted(&picker);
        assert_eq!(first[0].id, NOTIFICATION_IMPORT);
        assert_eq!(first[0].title, "Importing Fixture Game...");
        assert!(first[0].ongoing);
        assert_eq!(
            picker.notification_permission_asks.load(Ordering::Relaxed),
            1
        );
        assert_eq!(*picker.wake_locks.lock().unwrap(), ["acquire"]);

        picker.hold.store(false, Ordering::Relaxed);
        tick_until(&mut rig.app, |app| app.import.is_none());
        let all = posted(&picker);
        let last = all.last().unwrap();
        assert_eq!(last.id, NOTIFICATION_IMPORT);
        assert_eq!(last.title, "Import complete");
        assert!(last.status.starts_with("Added "), "{}", last.status);
        assert!(!last.ongoing, "the player can dismiss it");
        assert!(all[..all.len() - 1].iter().all(|n| n.ongoing));
        assert_eq!(*picker.wake_locks.lock().unwrap(), ["acquire", "release"]);
    }

    #[test]
    fn a_cancelled_import_says_so_and_lets_the_lock_go() {
        let dest = Dest::new();
        let picker = Arc::new(FakePicker::answering(
            picked(PickedKind::Folder, "Fixture Game"),
            files(),
        ));
        picker.hold.store(true, Ordering::Relaxed);
        let mut rig = rig(0, Some(picker.clone()), Some(&dest));
        tap_add(&mut rig.app);
        tap_spot(&mut rig.app, LauncherSpot::AddFolder);
        tick_until(&mut rig.app, |app| {
            app.scene().is_some_and(|s| s.is_importing())
        });
        tap_spot(&mut rig.app, LauncherSpot::CancelImport);
        picker.hold.store(false, Ordering::Relaxed);
        tick_until(&mut rig.app, |app| app.import.is_none());
        let all = posted(&picker);
        let last = all.last().unwrap();
        assert_eq!(last.title, "Import cancelled");
        assert_eq!(last.status, "Fixture Game import cancelled");
        assert!(!last.ongoing);
        assert_eq!(*picker.wake_locks.lock().unwrap(), ["acquire", "release"]);
    }

    #[test]
    fn a_failed_import_posts_the_reason() {
        let dest = Dest::new();
        let picker = Arc::new(FakePicker::answering(
            picked(PickedKind::Folder, "Fixture Game"),
            files(),
        ));
        // No room for the game.
        let picker = Arc::new(FakePicker {
            free: Some(1),
            ..Arc::try_unwrap(picker).ok().unwrap()
        });
        let mut rig = rig(0, Some(picker.clone()), Some(&dest));
        tap_add(&mut rig.app);
        tap_spot(&mut rig.app, LauncherSpot::AddFolder);
        tick_until(&mut rig.app, |app| {
            app.import.is_none() && app.scene().is_some_and(|s| s.message().is_some())
        });
        let all = posted(&picker);
        let last = all.last().unwrap();
        assert_eq!(last.title, "Import failed");
        assert!(!last.status.is_empty());
        assert!(!last.ongoing);
        assert_eq!(*picker.wake_locks.lock().unwrap(), ["acquire", "release"]);
    }

    #[test]
    fn the_loop_follows_a_job_in_the_background_and_sleeps_when_there_is_none() {
        let dest = Dest::new();
        let picker = Arc::new(FakePicker::answering(
            picked(PickedKind::Folder, "Fixture Game"),
            files(),
        ));
        picker.hold.store(true, Ordering::Relaxed);
        let mut rig = rig(0, Some(picker.clone()), Some(&dest));
        // No job: the loop just waits for the window.
        assert!(matches!(rig.app.background_flow(), ControlFlow::Wait));
        tap_add(&mut rig.app);
        tap_spot(&mut rig.app, LauncherSpot::AddFolder);
        tick_until(&mut rig.app, |app| app.import.is_some());
        // The app has no window now: only the background poll runs the job to its end.
        assert!(rig.app.presenter.is_none());
        let before = Instant::now();
        match rig.app.background_flow() {
            ControlFlow::WaitUntil(at) => {
                let wait = at.saturating_duration_since(before);
                assert!(wait <= Duration::from_millis(260), "{wait:?}");
                assert!(wait >= Duration::from_millis(200), "{wait:?}");
            }
            other => panic!("expected a wake-up in a quarter second, got {other:?}"),
        }
        picker.hold.store(false, Ordering::Relaxed);
        let until = Instant::now() + Duration::from_secs(20);
        while rig.app.import.is_some() {
            assert!(Instant::now() < until, "gave up waiting");
            let _ = rig.app.background_flow();
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(matches!(rig.app.background_flow(), ControlFlow::Wait));
        assert_eq!(posted(&picker).last().unwrap().title, "Import complete");
        assert_eq!(*picker.wake_locks.lock().unwrap(), ["acquire", "release"]);
    }

    #[test]
    fn a_removal_posts_its_progress_and_end_and_holds_the_wake_lock() {
        let mut rig = PatchRig::new();
        let picker = Arc::new(FakePicker::default());
        rig.app.set_picker(picker.clone());
        rig.app.show_library();
        ask_remove(&mut rig.app, 0);
        tap_spot(&mut rig.app, LauncherSpot::ConfirmRemove);
        assert!(rig.app.remove_job.is_some());
        let first = posted(&picker);
        assert_eq!(first[0].id, NOTIFICATION_REMOVE);
        assert!(
            first[0].title.starts_with("Removing "),
            "{}",
            first[0].title
        );
        assert!(first[0].ongoing);
        assert_eq!(*picker.wake_locks.lock().unwrap(), ["acquire"]);
        tick_until(&mut rig.app, |app| app.remove_job.is_none());
        let all = posted(&picker);
        let last = all.last().unwrap();
        assert_eq!(last.id, NOTIFICATION_REMOVE);
        assert_eq!(last.title, "Removal complete");
        assert_eq!(
            last.status,
            "Removed EasyWolf Blank Project. Saves preserved."
        );
        assert!(!last.ongoing);
        assert_eq!(*picker.wake_locks.lock().unwrap(), ["acquire", "release"]);
    }

    #[test]
    fn an_import_and_a_removal_together_keep_the_lock_until_the_last_ends() {
        let dest = Dest::new();
        let picker = Arc::new(FakePicker::default());
        let mut rig = rig(0, Some(picker.clone()), Some(&dest));
        let spare = Dest::new();
        let job = RemoveJob::start("A".to_owned(), spare.0.join("gone"), None, "a".to_owned());
        rig.app.remove_job = Some(job);
        rig.app.sync_wake_lock();
        assert_eq!(*picker.wake_locks.lock().unwrap(), ["acquire"]);
        rig.app.sync_wake_lock();
        assert_eq!(
            *picker.wake_locks.lock().unwrap(),
            ["acquire"],
            "asked for once"
        );
        tick_until(&mut rig.app, |app| app.remove_job.is_none());
        assert_eq!(*picker.wake_locks.lock().unwrap(), ["acquire", "release"]);
    }
}

// ----- the About section: the repository link and the check for a newer release -----

mod about {
    use super::*;
    use pretty_assertions::assert_eq;
    use std::sync::atomic::Ordering;
    use wolf_host::update_check::{Release, UpdateStatus};

    const NEWER: &str = r#"{"tag_name":"v99.0.0","html_url":"https://evil.example"}"#;

    /// A launcher app whose picker reaches the web and answers a request for the latest
    /// release with `release`.
    fn web_app(release: Option<&str>) -> (MobileApp, Arc<FakePicker>, Dest) {
        let home = Dest::new();
        let picker = Arc::new(FakePicker::default());
        picker.web.store(true, Ordering::Relaxed);
        *picker.release.lock().unwrap() = release.map(str::to_owned);
        let (mut rig, ..) = (rig(1, Some(picker.clone()), None), ());
        rig.app.set_settings(
            home.0.join("internal/settings.ini"),
            home.0.join("Soundfonts"),
        );
        (rig.app, picker, home)
    }

    fn status(app: &MobileApp) -> UpdateStatus {
        app.session.update_status().clone()
    }

    fn checked(app: &mut MobileApp) -> UpdateStatus {
        app.check_for_updates();
        tick_until(app, |app| status(app) != UpdateStatus::Checking);
        status(app)
    }

    #[test]
    fn a_newer_release_is_reported_with_its_tag_and_an_older_or_missing_one_is_not() {
        let (mut app, picker, _home) = web_app(Some(NEWER));
        assert_eq!(status(&app), UpdateStatus::Unknown);
        assert_eq!(
            checked(&mut app),
            UpdateStatus::Available(Release {
                tag: "v99.0.0".to_owned()
            })
        );
        assert_eq!(picker.fetches.load(Ordering::Relaxed), 1);

        let (mut app, ..) = web_app(Some(r#"{"tag_name":"v0.0.1"}"#));
        assert_eq!(checked(&mut app), UpdateStatus::UpToDate);
        let (mut app, ..) = web_app(Some("<html>rate limited</html>"));
        assert_eq!(checked(&mut app), UpdateStatus::Failed);
        let (mut app, ..) = web_app(None);
        assert_eq!(checked(&mut app), UpdateStatus::Failed);
    }

    #[test]
    fn a_picker_that_cannot_reach_the_web_is_never_asked() {
        let (mut app, picker, _home) = web_app(Some(NEWER));
        picker.web.store(false, Ordering::Relaxed);
        app.check_for_updates();
        for _ in 0..20 {
            tick(&mut app);
        }
        assert_eq!(status(&app), UpdateStatus::Unknown);
        assert_eq!(picker.fetches.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn a_build_that_only_opens_links_never_asks_github() {
        let (mut app, picker, _home) = web_app(Some(NEWER));
        picker.links_only.store(true, Ordering::Relaxed);
        app.check_for_updates();
        for _ in 0..20 {
            tick(&mut app);
        }
        assert_eq!(status(&app), UpdateStatus::Unknown);
        assert_eq!(picker.fetches.load(Ordering::Relaxed), 0);
        open_system(&mut app);
        tap_modal(&mut app, wolf_host_ui::ModalSpot::Repository);
        assert_eq!(picker.urls.lock().unwrap().len(), 1);
    }

    #[test]
    fn a_check_under_way_is_not_started_twice() {
        let (mut app, picker, _home) = web_app(Some(NEWER));
        app.check_for_updates();
        app.check_for_updates();
        tick_until(&mut app, |app| status(app) != UpdateStatus::Checking);
        assert_eq!(picker.fetches.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn the_automatic_check_runs_at_most_once_a_day_and_remembers_when() {
        const T: u64 = 1_700_000_000;
        let (mut app, picker, home) = web_app(Some(NEWER));
        let fetches = || picker.fetches.load(Ordering::Relaxed);
        app.auto_check_for_updates_at(T);
        tick_until(&mut app, |app| status(app) != UpdateStatus::Checking);
        assert_eq!(fetches(), 1);
        assert!(matches!(status(&app), UpdateStatus::Available(_)));
        // Written to the file, where the next start finds it.
        let kept = wolf_host::settings::Settings::load(&home.0.join("internal/settings.ini"));
        assert_eq!(kept.last_update_check_epoch, T);
        assert!(kept.auto_check_updates);

        for later in [T, T + 60, T + 86_399] {
            app.auto_check_for_updates_at(later);
            assert_eq!(fetches(), 1, "too soon at {later}");
        }
        app.auto_check_for_updates_at(T + 86_400);
        tick_until(&mut app, |app| status(app) != UpdateStatus::Checking);
        assert_eq!(fetches(), 2);

        // A new start (a new app on the same file) is held to the same day.
        let mut again = rig(1, Some(picker.clone()), None).app;
        again.set_settings(
            home.0.join("internal/settings.ini"),
            home.0.join("Soundfonts"),
        );
        again.auto_check_for_updates_at(T + 86_400 + 5);
        assert_eq!(fetches(), 2);
        again.auto_check_for_updates_at(T + 2 * 86_400);
        tick_until(&mut again, |app| status(app) != UpdateStatus::Checking);
        assert_eq!(fetches(), 3);
    }

    #[test]
    fn the_automatic_check_is_off_when_the_player_turned_it_off_and_the_button_still_works() {
        let (mut app, picker, home) = web_app(Some(NEWER));
        std::fs::create_dir_all(home.0.join("internal")).unwrap();
        std::fs::write(
            home.0.join("internal/settings.ini"),
            "auto_check_updates=0\n",
        )
        .unwrap();
        app.set_settings(
            home.0.join("internal/settings.ini"),
            home.0.join("Soundfonts"),
        );
        app.auto_check_for_updates_at(1_700_000_000);
        for _ in 0..20 {
            tick(&mut app);
        }
        assert_eq!(status(&app), UpdateStatus::Unknown);
        assert_eq!(picker.fetches.load(Ordering::Relaxed), 0);
        // The file was not touched: no check happened.
        let kept = wolf_host::settings::Settings::load(&home.0.join("internal/settings.ini"));
        assert_eq!(kept.last_update_check_epoch, 0);
        // The manual button ignores both the switch and the day.
        assert!(matches!(checked(&mut app), UpdateStatus::Available(_)));
        assert_eq!(picker.fetches.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn the_automatic_check_needs_a_picker_that_reaches_the_web() {
        let (mut app, picker, home) = web_app(Some(NEWER));
        picker.links_only.store(true, Ordering::Relaxed);
        app.auto_check_for_updates_at(1_700_000_000);
        assert_eq!(picker.fetches.load(Ordering::Relaxed), 0);
        let kept = wolf_host::settings::Settings::load(&home.0.join("internal/settings.ini"));
        assert_eq!(
            kept.last_update_check_epoch, 0,
            "no check, nothing to remember"
        );
    }

    #[test]
    fn saving_the_settings_keeps_the_time_of_the_last_check() {
        const T: u64 = 1_700_000_000;
        let (mut app, _picker, home) = web_app(Some(NEWER));
        app.auto_check_for_updates_at(T);
        tick_until(&mut app, |app| status(app) != UpdateStatus::Checking);
        // The modal's copy of the settings is older than the check; an edit saves it all.
        let mut edited = app.session.settings().clone();
        edited.last_update_check_epoch = 0;
        edited.auto_check_updates = false;
        app.session.replace_settings(edited);
        app.save_settings(false);
        let kept = wolf_host::settings::Settings::load(&home.0.join("internal/settings.ini"));
        assert!(!kept.auto_check_updates, "the switch is the modal's");
        assert_eq!(kept.last_update_check_epoch, T, "the time is the app's");
    }

    /// Opens the settings on the System tab in a window tall enough to show its About section.
    fn open_system(app: &mut MobileApp) {
        app.on_resize(PhysicalSize::new(1280, 4800));
        tap_spot(app, LauncherSpot::Settings);
        assert!(app.session.is_open());
        app.session.open_tab(wolf_host_ui::SettingsTab::System);
        // A drawer in a tall window shows the whole tab; the centered dialog scrolls it.
        app.session
            .set_presentation(wolf_host_ui::SettingsPresentation::SideDrawer);
        app.settings_touched(true);
    }

    #[test]
    fn the_buttons_of_the_section_check_for_updates_and_open_the_repository() {
        let (mut app, picker, _home) = web_app(Some(NEWER));
        open_system(&mut app);
        tap_modal(&mut app, wolf_host_ui::ModalSpot::Repository);
        assert_eq!(
            *picker.urls.lock().unwrap(),
            ["https://github.com/mysterken/EasyWolf"]
        );
        tap_modal(&mut app, wolf_host_ui::ModalSpot::CheckUpdates);
        tick_until(&mut app, |app| {
            matches!(status(app), UpdateStatus::Available(_))
        });
        tap_modal(&mut app, wolf_host_ui::ModalSpot::ViewRelease);
        assert_eq!(
            picker.urls.lock().unwrap().last().map(String::as_str),
            Some("https://github.com/mysterken/EasyWolf/releases/tag/v99.0.0"),
            "the link is made from the tag, not taken from the answer"
        );
    }

    fn line(app: &MobileApp) -> Option<String> {
        match &app.mode {
            Mode::Launcher(scene) => scene.update_line(),
            Mode::Game => None,
        }
    }

    const LINE: &str = "EasyWolf 99.0.0 is available";

    #[test]
    fn the_library_names_a_newer_version_and_opens_its_page_or_dismisses_it_for_good() {
        let (mut app, picker, home) = web_app(Some(NEWER));
        assert_eq!(line(&app), None);
        app.auto_check_for_updates_at(1_700_000_000);
        tick_until(&mut app, |app| line(app).is_some());
        assert_eq!(line(&app).as_deref(), Some(LINE));
        app.on_resize(PhysicalSize::new(1080, 2376));
        tick(&mut app);
        tap_spot(&mut app, LauncherSpot::UpdateView);
        assert_eq!(
            *picker.urls.lock().unwrap(),
            ["https://github.com/mysterken/EasyWolf/releases/tag/v99.0.0"]
        );
        tap_spot(&mut app, LauncherSpot::UpdateDismiss);
        assert_eq!(line(&app), None);
        let kept = wolf_host::settings::Settings::load(&home.0.join("internal/settings.ini"));
        assert_eq!(kept.dismissed_update_tag, "v99.0.0");

        // Saving the settings keeps the dismissal.
        app.save_settings(false);
        let kept = wolf_host::settings::Settings::load(&home.0.join("internal/settings.ini"));
        assert_eq!(kept.dismissed_update_tag, "v99.0.0");
    }

    #[test]
    fn an_automatic_check_that_fails_says_nothing_and_a_pressed_one_says_so() {
        let (mut app, picker, _home) = web_app(None);
        app.auto_check_for_updates_at(1_700_000_000);
        tick_until(&mut app, |app| status(app) != UpdateStatus::Checking);
        assert_eq!(status(&app), UpdateStatus::Unknown);
        assert_eq!(line(&app), None);
        assert_eq!(picker.fetches.load(Ordering::Relaxed), 1);
        assert_eq!(checked(&mut app), UpdateStatus::Failed);
    }

    #[test]
    fn the_next_start_names_the_version_it_learned_before() {
        let (mut app, _picker, home) = web_app(Some(NEWER));
        app.auto_check_for_updates_at(1_700_000_000);
        tick_until(&mut app, |app| line(app).is_some());
        let picker = Arc::new(FakePicker::default());
        picker.web.store(true, Ordering::Relaxed);
        let mut again = rig(1, Some(picker.clone()), None).app;
        again.set_settings(
            home.0.join("internal/settings.ini"),
            home.0.join("Soundfonts"),
        );
        again.auto_check_for_updates_at(1_700_000_005);
        tick(&mut again);
        assert_eq!(line(&again).as_deref(), Some(LINE));
        assert_eq!(picker.fetches.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn a_link_off_the_repository_is_never_opened() {
        assert!(is_project_link("https://github.com/mysterken/EasyWolf"));
        assert!(is_project_link(
            "https://github.com/mysterken/EasyWolf/releases/tag/v1.2.3"
        ));
        for bad in [
            "https://github.com/mysterken/EasyWolf-evil",
            "https://github.com/mysterken/EasyWolfX/releases",
            "http://github.com/mysterken/EasyWolf",
            "https://evil.example/https://github.com/mysterken/EasyWolf",
            "intent://github.com/mysterken/EasyWolf",
            "",
        ] {
            assert!(!is_project_link(bad), "{bad}");
        }
    }
}

// ----- patches -----

/// An app on a real library in a temp folder: one game with a map, patches kept in `Patches`.
struct PatchRig {
    app: MobileApp,
    root: Dest,
}

impl PatchRig {
    fn new() -> Self {
        let root = Dest::new();
        for (path, bytes) in [
            ("Games/Fixture Game/Data/BasicData/Game.dat", game_dat()),
            (
                "Games/Fixture Game/Data/MapData/a.mps",
                b"base map".to_vec(),
            ),
        ] {
            let file = root.0.join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, bytes).unwrap();
        }
        let library = crate::library::DiskLibrary {
            location: Box::new(crate::location::AppFolders::new(Some(root.0.clone()))),
            key_file: None,
            legacy: None,
            paths: Some(wolf_host::library::LibraryPaths::in_root(
                &root.0.join("internal"),
            )),
            with_audio: false,
            registry: std::rc::Rc::default(),
            platform: std::rc::Rc::new(wolf_host::library::SilentPlatform),
            patches: Some(PatchStore::new(root.0.join("Patches"))),
        };
        let mut app = MobileApp::launcher(Box::new(library));
        app.on_resize(PhysicalSize::new(W, H));
        Self { app, root }
    }

    fn store(&self) -> PatchStore {
        PatchStore::new(self.root.0.join("Patches"))
    }

    fn scene(&self) -> &LauncherScene {
        self.app.scene().unwrap()
    }

    /// Opens the first game's sheet (unless it is up) on its Patches tab.
    fn open_patches(&mut self) {
        if !self.scene().has_dialog() {
            tap_spot(&mut self.app, LauncherSpot::CardMenu(0));
        }
        tap_spot(&mut self.app, LauncherSpot::Tab(1));
    }

    /// Adds a patch of `files` by way of the picker, a folder named `name`.
    fn add_patch(&mut self, name: &str, files: &[(&str, &[u8])]) {
        let files: Vec<(String, Vec<u8>)> = files
            .iter()
            .map(|(path, bytes)| (format!("{name}/{path}"), bytes.to_vec()))
            .collect();
        let picker = Arc::new(FakePicker {
            free: Some(u64::MAX),
            ..FakePicker::answering(picked(PickedKind::Folder, name), files)
        });
        self.app.set_picker(picker);
        tap_spot(&mut self.app, LauncherSpot::AddPatch);
        let before = self.scene().message().map(str::to_owned);
        tap_spot(&mut self.app, LauncherSpot::AddPatchFolder);
        tick_until(&mut self.app, |app| {
            app.scene().is_some_and(|s| {
                !s.is_importing() && s.message().is_some() && s.message() != before.as_deref()
            })
        });
    }

    fn rows(&self) -> Vec<(String, bool)> {
        self.scene()
            .patch_rows()
            .iter()
            .map(|row| (row.name.clone(), row.enabled))
            .collect()
    }

    /// What the game reads for `MapData/a.mps` when it is started now, then back to the
    /// library.
    fn started_map(&mut self) -> Option<Vec<u8>> {
        self.app.show_library();
        self.app.start_game(0);
        tick_until(&mut self.app, |app| !app.is_launcher());
        let bytes = self.app.host.files.as_ref().unwrap().read("MapData/a.mps");
        self.app.show_library();
        bytes
    }
}

#[test]
fn a_library_without_patches_and_a_packaged_game_show_nothing_about_them() {
    let (app, ..) = launcher(2);
    assert!(!app.scene().unwrap().patches_available());
    // A packaged game has no library screen at all.
    let packaged = MobileApp::new(idle_host(), 60);
    assert!(packaged.scene().is_none());
    assert!(!packaged.is_launcher());
}

#[test]
fn the_cards_of_a_library_that_keeps_patches_have_the_button_and_the_screen_opens() {
    let mut rig = PatchRig::new();
    assert!(rig.scene().patches_available());
    rig.open_patches();
    assert_eq!(rig.scene().patches_game(), Some(0));
    assert!(rig.scene().patch_rows().is_empty());
    assert!(rig.app.scene().unwrap().is_patches_open());
    // Back returns to the library, and another Back leaves the app.
    rig.app.on_key(&back(), None, ElementState::Pressed, false);
    rig.app.on_key(&back(), None, ElementState::Released, false);
    assert!(!rig.app.scene().unwrap().is_patches_open());
}

#[test]
fn a_picked_patch_is_added_listed_and_serves_its_bytes_to_the_next_start() {
    let mut rig = PatchRig::new();
    assert_eq!(rig.started_map(), Some(b"base map".to_vec()));
    rig.open_patches();
    rig.add_patch(
        "English",
        &[
            ("Data/mapdata/A.MPS", b"patched map"),
            ("Game.exe", b"MZ"),
            ("readme.txt", b"hi"),
        ],
    );
    let message = rig.scene().message().unwrap();
    assert!(
        message.starts_with("Added patch English (1 file)."),
        "{message}"
    );
    assert!(
        message.contains("2 files outside the Data folder"),
        "{message}"
    );
    assert_eq!(rig.rows(), [("English".to_owned(), true)]);
    assert!(
        rig.root
            .0
            .join("Patches/fixture-game/english/mapdata/A.MPS")
            .is_file()
    );
    assert_eq!(
        std::fs::read_dir(rig.root.0.join("Patches/fixture-game"))
            .unwrap()
            .count(),
        2,
        "the patch and its list, no staging folder"
    );
    // The player went back and the card is marked; the game starts patched.
    assert_eq!(rig.started_map(), Some(b"patched map".to_vec()));
    rig.open_patches();
    assert_eq!(rig.rows(), [("English".to_owned(), true)]);
    // Reading the game's own file never changed it.
    assert_eq!(
        std::fs::read(rig.root.0.join("Games/Fixture Game/Data/MapData/a.mps")).unwrap(),
        b"base map"
    );
}

#[test]
fn turning_a_patch_off_moving_it_and_removing_it_change_what_the_game_starts_with() {
    let mut rig = PatchRig::new();
    rig.open_patches();
    rig.add_patch("Older", &[("MapData/a.mps", b"older")]);
    rig.add_patch("Newer", &[("MapData/a.mps", b"newer")]);
    assert_eq!(
        rig.rows(),
        [("Newer".to_owned(), true), ("Older".to_owned(), true)]
    );
    assert_eq!(rig.started_map(), Some(b"newer".to_vec()));
    rig.open_patches();

    // Move Newer down: Older wins.
    tap_spot(&mut rig.app, LauncherSpot::PatchMenu(0));
    tap_spot(&mut rig.app, LauncherSpot::MoveDown(0));
    assert_eq!(
        rig.rows(),
        [("Older".to_owned(), true), ("Newer".to_owned(), true)]
    );
    assert_eq!(rig.started_map(), Some(b"older".to_vec()));
    rig.open_patches();

    // Turn Older off: Newer shows.
    tap_spot(&mut rig.app, LauncherSpot::PatchSwitch(0));
    assert_eq!(rig.rows()[0], ("Older".to_owned(), false));
    assert_eq!(rig.started_map(), Some(b"newer".to_vec()));
    rig.open_patches();

    // Remove Newer after the question: the base shows.
    tap_spot(&mut rig.app, LauncherSpot::PatchMenu(1));
    tap_spot(&mut rig.app, LauncherSpot::RemovePatch(1));
    assert_eq!(rig.rows().len(), 2, "not before it is confirmed");
    tap_spot(&mut rig.app, LauncherSpot::ConfirmRemovePatch);
    assert_eq!(rig.rows(), [("Older".to_owned(), false)]);
    assert!(!rig.root.0.join("Patches/fixture-game/newer").exists());
    assert!(
        rig.scene()
            .message()
            .is_some_and(|m| m == "Removed patch Newer.")
    );
    assert_eq!(rig.started_map(), Some(b"base map".to_vec()));
}

#[test]
fn reset_to_original_turns_every_patch_off_and_keeps_them() {
    let mut rig = PatchRig::new();
    rig.open_patches();
    rig.add_patch("One", &[("MapData/a.mps", b"one")]);
    rig.add_patch("Two", &[("MapData/a.mps", b"two")]);
    assert_eq!(rig.started_map(), Some(b"two".to_vec()));
    rig.open_patches();
    tap_spot(&mut rig.app, LauncherSpot::ResetPatches);
    assert_eq!(
        rig.rows(),
        [("Two".to_owned(), false), ("One".to_owned(), false)]
    );
    assert!(rig.scene().message().unwrap().contains("original files"));
    assert_eq!(rig.started_map(), Some(b"base map".to_vec()));
    assert_eq!(rig.store().list("fixture-game").len(), 2, "kept");
    // And back on again, by hand.
    rig.open_patches();
    tap_spot(&mut rig.app, LauncherSpot::PatchSwitch(1));
    assert_eq!(rig.started_map(), Some(b"one".to_vec()));
}

#[test]
fn a_pick_that_is_no_patch_says_so_and_a_cancel_says_nothing_and_both_leave_nothing() {
    let mut rig = PatchRig::new();
    rig.open_patches();
    rig.add_patch("Notes", &[("readme.txt", b"hi"), ("Game.exe", b"MZ")]);
    let message = rig.scene().message().unwrap();
    assert!(message.contains("does not look like a patch"), "{message}");
    assert!(!rig.root.0.join("Patches").exists(), "nothing was written");
    assert!(rig.rows().is_empty());

    // A Data.wolf cannot be a patch.
    let picker = Arc::new(FakePicker::answering(
        picked(PickedKind::File, "Data.wolf"),
        Vec::new(),
    ));
    rig.app.set_picker(picker.clone());
    tap_spot(&mut rig.app, LauncherSpot::AddPatch);
    tap_spot(&mut rig.app, LauncherSpot::AddPatchFile);
    tick_until(&mut rig.app, |app| {
        app.scene().is_some_and(|s| {
            s.message()
                .is_some_and(|m| m.contains(".wolf file cannot be a patch"))
        })
    });
    assert!(!rig.root.0.join("Patches").exists());

    // Backing out of the picker is no message at all.
    let picker = Arc::new(FakePicker::answering(
        picked(PickedKind::Cancelled, ""),
        Vec::new(),
    ));
    rig.app.set_picker(picker);
    rig.app.scene().unwrap();
    let before = rig.scene().message().map(str::to_owned);
    tap_spot(&mut rig.app, LauncherSpot::AddPatch);
    tap_spot(&mut rig.app, LauncherSpot::AddPatchFolder);
    run_ticks(&mut rig.app, 20);
    assert_eq!(rig.scene().message().map(str::to_owned), before);
    assert!(!rig.scene().is_importing());
}

#[test]
fn a_patch_import_shows_its_dialog_and_back_stops_it() {
    let mut rig = PatchRig::new();
    rig.open_patches();
    let picker = Arc::new(FakePicker {
        free: Some(u64::MAX),
        hold: Arc::new(std::sync::atomic::AtomicBool::new(true)),
        ..FakePicker::answering(
            picked(PickedKind::Folder, "Slow"),
            vec![("Slow/MapData/a.mps".into(), b"slow".to_vec())],
        )
    });
    let hold = picker.hold.clone();
    rig.app.set_picker(picker);
    tap_spot(&mut rig.app, LauncherSpot::AddPatch);
    tap_spot(&mut rig.app, LauncherSpot::AddPatchFolder);
    tick_until(&mut rig.app, |app| {
        app.scene().is_some_and(LauncherScene::is_importing)
    });
    rig.app.on_key(&back(), None, ElementState::Pressed, false);
    rig.app.on_key(&back(), None, ElementState::Released, false);
    hold.store(false, std::sync::atomic::Ordering::Relaxed);
    tick_until(&mut rig.app, |app| {
        app.scene().is_some_and(|s| !s.is_importing())
    });
    let message = rig.scene().message().unwrap().to_owned();
    assert!(
        message.contains("cancelled") || message.starts_with("Added patch"),
        "{message}"
    );
    // Whatever happened, a cancel leaves no staging folder.
    let left: Vec<String> = std::fs::read_dir(rig.root.0.join("Patches/fixture-game"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with('.'))
        .collect();
    assert!(left.is_empty(), "{left:?}");
}

/// An audio engine that records what it is asked and reports when it is dropped.
struct DropProbe {
    inner: wolf_core::RecordingAudio,
    dropped: std::rc::Rc<std::cell::Cell<bool>>,
}

impl wolf_core::AudioEngine for DropProbe {
    fn play_sound(&self, sound: &wolf_core::audio::SoundEffect) {
        self.inner.play_sound(sound);
    }
    fn play_bgm(&self, bgm: &wolf_core::BgmTrack) {
        self.inner.play_bgm(bgm);
    }
    fn stop_bgm(&self) {
        self.inner.stop_bgm();
    }
    fn play_bgs(&self, channel: i32, bgs: &wolf_core::BgmTrack) {
        self.inner.play_bgs(channel, bgs);
    }
    fn stop_bgs(&self, channel: i32) {
        self.inner.stop_bgs(channel);
    }
    fn stop_sounds(&self, channel: Option<i32>) {
        self.inner.stop_sounds(channel);
    }
}

impl Drop for DropProbe {
    fn drop(&mut self) {
        self.dropped.set(true);
    }
}

#[test]
fn returning_to_the_library_silences_the_game_and_releases_its_audio_engine() {
    use wolf_core::AudioEngine;
    let mut rig = rig(1, None, None);
    let recording = wolf_core::RecordingAudio::new();
    let dropped = std::rc::Rc::<std::cell::Cell<bool>>::default();
    rig.app.host.audio = Box::new(DropProbe {
        inner: recording.clone(),
        dropped: dropped.clone(),
    });
    // The session wraps the game's audio the way a started game's is, which is what held the
    // engine alive after the game ended.
    rig.app.install_settings();
    let track = wolf_core::BgmTrack::from_percents("BGM/Town.ogg".to_owned(), 100, 100);
    recording.play_bgm(&track);
    recording.play_bgs(0, &track);
    recording.play_bgs(7, &track);
    assert!(!dropped.get());

    rig.app.show_library();

    let log = recording.log();
    assert_eq!(log.bgm, None, "the music stopped");
    assert!(
        log.bgs.is_empty(),
        "every BGS channel stopped: {:?}",
        log.bgs
    );
    assert!(log.sound_stops.contains(&None), "the sound effects stopped");
    assert!(dropped.get(), "nothing keeps the audio engine alive");
    assert!(rig.app.scene().is_some(), "the library is showing");
}

#[test]
fn removing_a_game_from_the_library_removes_its_patches() {
    let mut rig = PatchRig::new();
    rig.open_patches();
    rig.add_patch("English", &[("MapData/a.mps", b"p")]);
    rig.app.show_library();
    // A long press on the card, then Remove Game, asks to remove the game.
    ask_remove(&mut rig.app, 0);
    assert!(rig.scene().has_dialog(), "the remove question");
    tap_spot(&mut rig.app, LauncherSpot::ConfirmRemove);
    tick_until(&mut rig.app, |app| app.remove_job.is_none());
    assert!(!rig.root.0.join("Games/Fixture Game").exists());
    assert!(!rig.root.0.join("Patches/fixture-game").exists());
}

#[test]
fn a_removal_shows_a_progress_strip_without_cancel_and_ends_with_a_notice() {
    let mut rig = PatchRig::new();
    rig.app.show_library();
    ask_remove(&mut rig.app, 0);
    tap_spot(&mut rig.app, LauncherSpot::ConfirmRemove);
    // Right after the tap the strip is up, and Back and Cancel cannot stop the work.
    let scene = rig.app.scene().unwrap();
    assert!(scene.is_importing(), "the progress strip is up");
    assert!(!scene.is_import_cancellable(), "and has no Cancel button");
    assert!(rig.app.remove_job.is_some());
    rig.app.on_key(&back(), None, ElementState::Pressed, false);
    assert!(
        !rig.app.wants_exit(),
        "Back does not leave the app meanwhile"
    );
    tick_until(&mut rig.app, |app| app.remove_job.is_none());
    let scene = rig.app.scene().unwrap();
    assert!(!scene.is_importing(), "the strip is gone");
    assert!(
        scene.is_import_cancellable(),
        "the next work can be cancelled"
    );
    assert!(scene.is_notice());
    assert_eq!(
        scene.message(),
        Some("Removed EasyWolf Blank Project. Its saves and their earlier copies are kept.")
    );
    assert!(scene.games().is_empty(), "the library was scanned again");
    assert!(!rig.root.0.join("Games/Fixture Game").exists());
}

// ----- saves -----

/// Where the rig's saves of the one game are kept.
fn saves_of(rig: &PatchRig) -> SaveStore {
    SaveStore::new(
        crate::files::saves_dir(&rig.root.0.join("internal")),
        crate::files::saves_backup_dir(&rig.root.0.join("internal")),
    )
}

impl PatchRig {
    /// Writes `Save/<name>` of the game.
    fn write_save(&self, name: &str, bytes: &[u8]) {
        let file = saves_of(self)
            .save_dir("fixture-game")
            .unwrap()
            .join("Save")
            .join(name);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, bytes).unwrap();
    }

    fn read_save(&self, name: &str) -> Option<Vec<u8>> {
        let file = saves_of(self)
            .save_dir("fixture-game")
            .unwrap()
            .join("Save")
            .join(name);
        std::fs::read(file).ok()
    }

    /// Opens the first game's sheet (unless it is up) on its Saves tab.
    fn open_saves(&mut self) {
        if !self.scene().has_dialog() {
            tap_spot(&mut self.app, LauncherSpot::CardMenu(0));
        }
        tap_spot(&mut self.app, LauncherSpot::Tab(0));
    }

    /// Ticks until no work shows and a message is there that was not before.
    fn finish_task(&mut self, before: Option<String>) -> String {
        tick_until(&mut self.app, |app| {
            app.scene().is_some_and(|s| {
                !s.is_importing() && s.message().is_some() && s.message() != before.as_deref()
            })
        });
        self.scene().message().unwrap().to_owned()
    }

    /// Imports the `files` of a folder called `name` as saves, up to the question.
    fn pick_saves(&mut self, name: &str, files: &[(&str, &[u8])]) -> Arc<FakePicker> {
        let files: Vec<(String, Vec<u8>)> = files
            .iter()
            .map(|(path, bytes)| ((*path).to_owned(), bytes.to_vec()))
            .collect();
        let picker = Arc::new(FakePicker {
            free: Some(u64::MAX),
            ..FakePicker::answering(picked(PickedKind::Folder, name), files)
        });
        self.app.set_picker(picker.clone());
        tap_spot(&mut self.app, LauncherSpot::ImportSaves);
        tap_spot(&mut self.app, LauncherSpot::ImportFolder);
        picker
    }

    /// Exports through a dialog that answers `answer`; the export goes to `out`.
    fn export_to(&mut self, answer: Picked, out: &std::path::Path) -> Arc<FakePicker> {
        let picker = Arc::new(FakePicker {
            create_answer: std::sync::Mutex::new(Some(answer)),
            output: std::sync::Mutex::new(Some(out.to_owned())),
            ..FakePicker::default()
        });
        self.app.set_picker(picker.clone());
        tap_spot(&mut self.app, LauncherSpot::ExportSaves);
        picker
    }
}

#[test]
fn a_library_that_keeps_no_saves_offers_none() {
    let (app, ..) = launcher(2);
    assert!(!app.scene().unwrap().saves_available());
    let rig = PatchRig::new();
    assert!(rig.scene().saves_available());
}

/// The sheet's saves come with the frame that opens it: left for the next touch, they were
/// filled in under that tap.
#[test]
fn a_sheet_opened_by_a_long_press_has_its_saves_before_the_next_touch() {
    let mut rig = PatchRig::new();
    hold_card(&mut rig.app, 0);
    tick(&mut rig.app);
    assert_eq!(rig.scene().saves_game(), Some(0));
}

#[test]
fn a_change_of_language_rewords_the_saves_of_the_open_sheet() {
    use wolf_text::{Language, set_language_on_this_thread};
    set_language_on_this_thread(Some(Language::English));
    let mut rig = PatchRig::new();
    hold_card(&mut rig.app, 0);
    tick(&mut rig.app);
    let Mode::Launcher(scene) = &mut rig.app.mode else {
        panic!("the library is up");
    };
    scene.set_saves_view(crate::launcher_scene::SavesView {
        current: vec![wolf_host::save_history::CurrentSave {
            file: "Save/SaveData01.sav".to_owned(),
            saved_millis: 0,
        }],
        ..SavesView::default()
    });
    let english = rig.scene().save_rows_text();
    rig.app
        .set_locale(|| set_language_on_this_thread(Some(Language::Japanese)));

    rig.app.on_configuration_changed();

    let japanese = rig.scene().save_rows_text();
    set_language_on_this_thread(Some(Language::English));
    assert_ne!(english[0].0, japanese[0].0, "the row's name");
    assert_ne!(english[0].1, japanese[0].1, "when it was saved");
}

#[test]
fn the_saves_screen_opens_on_the_summary_and_goes_back() {
    let mut rig = PatchRig::new();
    rig.open_saves();
    assert_eq!(rig.scene().saves_game(), Some(0));
    assert!(rig.scene().saves_view().current.is_empty());
    assert!(!rig.scene().saves_view().can_undo);
    rig.app.on_key(&back(), None, ElementState::Pressed, false);
    rig.app.on_key(&back(), None, ElementState::Released, false);
    assert!(!rig.scene().is_saves_open());

    rig.write_save("SaveData01.sav", b"one");
    rig.write_save("System.sav", b"sys");
    rig.open_saves();
    let mut files: Vec<String> = rig
        .scene()
        .saves_view()
        .current
        .iter()
        .map(|save| save.file.clone())
        .collect();
    files.sort();
    assert_eq!(files, ["Save/SaveData01.sav", "Save/System.sav"]);
}

#[test]
fn exporting_writes_a_zip_with_the_saves_and_a_marker_and_says_so() {
    let mut rig = PatchRig::new();
    rig.write_save("SaveData01.sav", b"slot one");
    rig.write_save("System.sav", b"system");
    rig.open_saves();
    let out = rig.root.0.join("made.zip");
    let picker = rig.export_to(picked(PickedKind::File, "made.zip"), &out);
    let before = rig.scene().message().map(str::to_owned);
    let message = rig.finish_task(before);
    assert_eq!(message, "Saves exported (2 files).");
    let names = picker.created_names.lock().unwrap().clone();
    assert_eq!(names.len(), 1);
    let day = names[0]
        .strip_prefix("fixture-game-saves-")
        .and_then(|rest| rest.strip_suffix(".zip"))
        .unwrap_or_default();
    assert!(
        day.len() == 8 && day.bytes().all(|b| b.is_ascii_digit()),
        "{names:?}"
    );
    let archive = std::fs::read(&out).unwrap();
    assert!(archive.starts_with(b"PK"));
    for name in [
        "easywolf-saves.txt",
        "Save/SaveData01.sav",
        "Save/System.sav",
    ] {
        assert!(
            archive.windows(name.len()).any(|w| w == name.as_bytes()),
            "{name} missing from the archive"
        );
    }
    // The notice is good news, and nothing in the saves changed.
    assert_eq!(rig.read_save("System.sav"), Some(b"system".to_vec()));
}

#[test]
fn a_dialog_the_player_backs_out_of_changes_and_says_nothing() {
    let mut rig = PatchRig::new();
    rig.write_save("System.sav", b"system");
    rig.open_saves();
    let out = rig.root.0.join("never.zip");
    rig.export_to(picked(PickedKind::Cancelled, ""), &out);
    for _ in 0..20 {
        tick(&mut rig.app);
    }
    assert_eq!(rig.scene().message(), None);
    assert!(!rig.scene().is_importing());
    assert!(!out.exists());
    assert!(rig.app.awaiting_create.is_none());
}

#[test]
fn with_no_saves_the_dialog_is_not_even_opened() {
    let mut rig = PatchRig::new();
    rig.open_saves();
    let out = rig.root.0.join("never.zip");
    // The sheet offers no Export: a tap where it would be asks for nothing.
    let picker = rig.export_to(picked(PickedKind::File, "never.zip"), &out);
    assert_eq!(rig.scene().message(), None);
    assert!(picker.shown.lock().unwrap().is_empty());
    // And the app refuses it, however it is asked.
    rig.app.ask_saves_export();
    assert_eq!(
        rig.scene().message(),
        Some("There are no saves to export yet.")
    );
    assert!(picker.shown.lock().unwrap().is_empty());
    assert!(!out.exists());
}

#[test]
fn an_export_that_cannot_open_its_document_reports_an_error() {
    let mut rig = PatchRig::new();
    rig.write_save("System.sav", b"system");
    rig.open_saves();
    let out = rig.root.0.join("made.zip");
    let picker = Arc::new(FakePicker {
        create_answer: std::sync::Mutex::new(Some(picked(PickedKind::File, "made.zip"))),
        output: std::sync::Mutex::new(Some(out.clone())),
        output_fails: std::sync::atomic::AtomicBool::new(true),
        ..FakePicker::default()
    });
    rig.app.set_picker(picker);
    tap_spot(&mut rig.app, LauncherSpot::ExportSaves);
    let message = rig.finish_task(None);
    assert!(
        message.starts_with("The saves could not be exported:"),
        "{message}"
    );
    assert!(!out.exists());
}

#[test]
fn importing_asks_first_then_replaces_keeps_a_backup_and_undo_brings_it_back() {
    let mut rig = PatchRig::new();
    rig.write_save("SaveData01.sav", b"mine one");
    rig.write_save("System.sav", b"mine system");
    rig.open_saves();
    rig.pick_saves(
        "Backup",
        &[
            ("Save/SaveData01.sav", b"theirs one"),
            ("Save/SaveData02.sav", b"theirs two"),
        ],
    );
    tick_until(&mut rig.app, |app| {
        app.scene()
            .is_some_and(|s| s.dialog_text_for_test().starts_with("Replace"))
    });
    assert!(
        rig.scene()
            .dialog_text_for_test()
            .starts_with("Replace 2 files with the saves from Backup?"),
        "{}",
        rig.scene().dialog_text_for_test()
    );
    // Nothing changed yet.
    assert_eq!(rig.read_save("SaveData01.sav"), Some(b"mine one".to_vec()));
    assert_eq!(rig.read_save("SaveData02.sav"), None);

    tap_spot(&mut rig.app, LauncherSpot::ReplaceSaves);
    let message = rig.finish_task(None);
    assert_eq!(
        message,
        "2 files restored, your previous saves are kept (Undo last import)."
    );
    assert_eq!(
        rig.read_save("SaveData01.sav"),
        Some(b"theirs one".to_vec())
    );
    assert_eq!(
        rig.read_save("SaveData02.sav"),
        Some(b"theirs two".to_vec())
    );
    // A merge: what the pick does not hold stays.
    assert_eq!(rig.read_save("System.sav"), Some(b"mine system".to_vec()));
    assert!(rig.scene().saves_view().can_undo);
    assert!(saves_of(&rig).has_backup("fixture-game"));

    tap_spot(&mut rig.app, LauncherSpot::UndoSaves);
    assert_eq!(
        rig.scene().message(),
        Some("Your previous saves are back (2 files).")
    );
    assert_eq!(rig.read_save("SaveData01.sav"), Some(b"mine one".to_vec()));
    assert_eq!(rig.read_save("SaveData02.sav"), None);
    assert_eq!(rig.read_save("System.sav"), Some(b"mine system".to_vec()));
    assert!(!rig.scene().saves_view().can_undo);
    assert!(!saves_of(&rig).has_backup("fixture-game"));
}

#[test]
fn the_cards_count_the_saves_after_an_import_an_undo_and_a_game() {
    let mut rig = PatchRig::new();
    let archive = wolf_host::sideload::test_support::zip(&[
        (b"Data/BasicData/Game.dat", &game_dat(), false),
        (b"Data/MapData/a.mps", b"base map", false),
    ]);
    std::fs::write(rig.root.0.join("Games/Zip Game.zip"), archive).unwrap();
    rig.app.refresh_games();
    assert!(rig.scene().games()[1].is_archive);
    assert_eq!(rig.scene().save_counts(), [0, 0]);

    tap_spot(&mut rig.app, LauncherSpot::CardMenu(1));
    rig.pick_saves(
        "Backup",
        &[
            ("Game/Save/SaveData01.sav", b"one"),
            ("Game/Save/SaveData02.sav", b"two"),
        ],
    );
    tick_until(&mut rig.app, |app| {
        app.scene()
            .is_some_and(|s| s.dialog_text_for_test().starts_with("Replace"))
    });
    tap_spot(&mut rig.app, LauncherSpot::ReplaceSaves);
    rig.finish_task(None);
    assert_eq!(rig.scene().save_counts(), [0, 2]);

    tap_spot(&mut rig.app, LauncherSpot::UndoSaves);
    assert_eq!(rig.scene().save_counts(), [0, 0]);

    // A save the game writes shows when the library is listed again.
    rig.write_save("SaveData01.sav", b"played");
    rig.app.refresh_games();
    assert_eq!(rig.scene().save_counts(), [1, 0]);
}

#[test]
fn declining_the_question_leaves_the_saves_and_makes_no_backup() {
    let mut rig = PatchRig::new();
    rig.write_save("SaveData01.sav", b"mine");
    rig.open_saves();
    rig.pick_saves("Backup", &[("Save/SaveData01.sav", b"theirs")]);
    tick_until(&mut rig.app, |app| {
        app.scene()
            .is_some_and(|s| s.dialog_text_for_test().starts_with("Replace"))
    });
    tap_spot(&mut rig.app, LauncherSpot::KeepSaves);
    for _ in 0..10 {
        tick(&mut rig.app);
    }
    assert!(rig.app.saves_pending.is_none());
    assert!(rig.scene().dialog_text_for_test().is_empty());
    assert_eq!(rig.read_save("SaveData01.sav"), Some(b"mine".to_vec()));
    assert!(!saves_of(&rig).has_backup("fixture-game"));
    assert!(!rig.scene().saves_view().can_undo);
}

#[test]
fn a_pick_without_saves_says_so_and_a_pick_that_is_nothing_says_what_to_pick() {
    let mut rig = PatchRig::new();
    rig.write_save("SaveData01.sav", b"mine");
    rig.open_saves();
    rig.pick_saves("Notes", &[("readme.txt", b"hi")]);
    let message = rig.finish_task(None);
    assert_eq!(message, "There are no saves in it.");
    assert!(rig.scene().dialog_text_for_test().is_empty());
    assert!(rig.app.saves_pending.is_none());
    assert_eq!(rig.read_save("SaveData01.sav"), Some(b"mine".to_vec()));

    // A cancelled picker says nothing.
    let picker = Arc::new(FakePicker::answering(
        picked(PickedKind::Cancelled, ""),
        Vec::new(),
    ));
    rig.app.set_picker(picker);
    if let Mode::Launcher(scene) = &mut rig.app.mode {
        scene.set_message(None);
    }
    tap_spot(&mut rig.app, LauncherSpot::ImportSaves);
    tap_spot(&mut rig.app, LauncherSpot::ImportFile);
    for _ in 0..10 {
        tick(&mut rig.app);
    }
    assert_eq!(rig.scene().message(), None);

    // A file that is no zip is refused in plain words.
    let picker = Arc::new(FakePicker::answering(
        picked(PickedKind::File, "notes.txt"),
        Vec::new(),
    ));
    rig.app.set_picker(picker);
    tap_spot(&mut rig.app, LauncherSpot::ImportSaves);
    tap_spot(&mut rig.app, LauncherSpot::ImportFile);
    let message = rig.finish_task(None);
    assert_eq!(
        message,
        "Pick the folder or the .zip file that holds the saves."
    );
}

#[test]
fn a_pick_that_points_outside_the_save_folder_is_refused_and_nothing_changes() {
    let mut rig = PatchRig::new();
    rig.write_save("SaveData01.sav", b"mine");
    rig.open_saves();
    rig.pick_saves(
        "Evil",
        &[("Save/ok.sav", b"fine"), ("Save/../../escape.sav", b"x")],
    );
    let message = rig.finish_task(None);
    assert!(message.contains("outside the save folder"), "{message}");
    assert_eq!(rig.read_save("SaveData01.sav"), Some(b"mine".to_vec()));
    assert_eq!(rig.read_save("ok.sav"), None);
    assert!(!saves_of(&rig).has_backup("fixture-game"));
}

#[test]
fn back_stops_a_restore_and_leaves_no_staging_folder() {
    let mut rig = PatchRig::new();
    rig.write_save("SaveData01.sav", b"mine");
    rig.open_saves();
    let picker = rig.pick_saves("Slow", &[("Save/SaveData01.sav", b"theirs")]);
    picker
        .hold
        .store(true, std::sync::atomic::Ordering::Relaxed);
    tick_until(&mut rig.app, |app| {
        app.scene()
            .is_some_and(|s| s.dialog_text_for_test().starts_with("Replace"))
    });
    tap_spot(&mut rig.app, LauncherSpot::ReplaceSaves);
    tick_until(&mut rig.app, |app| {
        app.scene().is_some_and(LauncherScene::is_importing)
    });
    rig.app.on_key(&back(), None, ElementState::Pressed, false);
    rig.app.on_key(&back(), None, ElementState::Released, false);
    picker
        .hold
        .store(false, std::sync::atomic::Ordering::Relaxed);
    tick_until(&mut rig.app, |app| {
        app.scene().is_some_and(|s| !s.is_importing())
    });
    let message = rig.scene().message().unwrap().to_owned();
    assert!(
        message.contains("cancelled") || message.contains("restored"),
        "{message}"
    );
    if message.contains("cancelled") {
        assert_eq!(rig.read_save("SaveData01.sav"), Some(b"mine".to_vec()));
        assert!(!saves_of(&rig).has_backup("fixture-game"));
    }
    let internal = rig.root.0.join("internal");
    for dir in [internal.join("Saves"), internal.join("SavesBackup")] {
        let left: Vec<String> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with('.'))
            .collect();
        assert!(left.is_empty(), "{left:?}");
    }
}

// --- the shared folder: the Settings row, the one-time question, the return to the app ---

mod shared_folder {
    use super::*;
    use crate::location::SharedFolderState;
    use pretty_assertions::assert_eq;
    use std::cell::RefCell;
    use wolf_host::sideload::GameDescriptor;

    /// A library whose shared-folder state and games a test changes from outside.
    #[derive(Clone, Default)]
    struct Shared {
        /// The folder the player chose for the games, and whether they may choose one.
        custom: Rc<RefCell<Option<std::path::PathBuf>>>,
        can_choose: Rc<Cell<bool>>,
        state: Rc<RefCell<SharedFolderState>>,
        games: Rc<RefCell<Vec<GameDescriptor>>>,
        scans: Rc<Cell<u32>>,
        prepares: Rc<Cell<u32>>,
    }

    impl GameLibrary for Shared {
        fn scan(&mut self) -> Vec<GameDescriptor> {
            self.scans.set(self.scans.get() + 1);
            self.games.borrow().clone()
        }

        fn start(&mut self, _: &GameDescriptor) -> Result<Session, String> {
            Err("not in this test".to_owned())
        }

        fn prepare(&self) {
            self.prepares.set(self.prepares.get() + 1);
        }

        fn describe_location(&self) -> Option<String> {
            Some(match &*self.state.borrow() {
                SharedFolderState::On(games) => format!("Shared folder: {}", games.display()),
                _ => "App folder".to_owned(),
            })
        }

        fn shared_folder(&self) -> SharedFolderState {
            self.state.borrow().clone()
        }

        fn can_choose_games_dir(&self) -> bool {
            self.can_choose.get()
        }

        fn set_custom_games_dir(&mut self, dir: Option<std::path::PathBuf>) -> bool {
            *self.custom.borrow_mut() = dir;
            true
        }
    }

    const SHARED_GAMES: &str = "/storage/emulated/0/EasyWolf/Games";

    fn game_at(title: &str, path: &str) -> GameDescriptor {
        GameDescriptor {
            title: title.to_owned(),
            slug: title.to_lowercase().replace(' ', "-"),
            icon: None,
            source_path: path.into(),
            is_archive: false,
            engine_version: "WOLF RPG v3.50".to_owned(),
            game_version: None,
            is_installable: false,
            is_favorite: false,
            is_new: false,
            last_played: None,
        }
    }

    /// The app over `library`, with settings kept below `home` and a picker that records.
    fn app_over(library: &Shared, home: &Dest) -> (MobileApp, Arc<FakePicker>) {
        let picker = Arc::new(FakePicker::default());
        let mut app = MobileApp::launcher(Box::new(library.clone()));
        app.set_picker(picker.clone());
        app.set_settings(
            home.0.join("internal/settings.ini"),
            home.0.join("Soundfonts"),
        );
        app.on_resize(PhysicalSize::new(W, H));
        (app, picker)
    }

    fn opened(picker: &FakePicker) -> u32 {
        picker
            .settings_opened
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    fn row_labels(app: &MobileApp) -> Vec<&'static str> {
        app.settings_rows()
            .unwrap()
            .iter()
            .map(|row| row.label)
            .collect()
    }

    fn shared_row(app: &MobileApp) -> String {
        app.settings_rows()
            .unwrap()
            .iter()
            .find(|row| row.label == "Shared folder")
            .map(|row| row.value.clone())
            .expect("a Shared folder row")
    }

    #[test]
    fn the_row_says_off_on_and_old_android_and_only_off_opens_the_system_page() {
        let home = Dest::new();
        let library = Shared::default();
        let (mut app, picker) = app_over(&library, &home);
        let games = std::path::PathBuf::from(SHARED_GAMES);

        for (state, value, taps) in [
            (
                SharedFolderState::Off(games.clone()),
                "Off, tap to allow",
                1,
            ),
            (
                SharedFolderState::On(games.clone()),
                &format!("On: {SHARED_GAMES}"),
                0,
            ),
            (
                SharedFolderState::NeedsAndroid11,
                "Needs Android 11 or newer",
                0,
            ),
            (
                SharedFolderState::Unavailable,
                "Not available on this device",
                0,
            ),
        ] {
            *library.state.borrow_mut() = state;
            // Back on the library: the options are built when the screen shows.
            app.show_library();
            assert_eq!(row_labels(&app), ["Soundfont", "Shared folder"]);
            assert_eq!(shared_row(&app), value);
            open_options(&mut app);
            let before = opened(&picker);
            if taps == 1 {
                tap_option(&mut app, "Shared folder");
            } else {
                assert!(option_index(&app, "Shared folder").is_none(), "{value}");
                app.on_key(&back(), None, ElementState::Pressed, false);
            }
            assert_eq!(opened(&picker) - before, taps, "{value}");
            assert!(
                !app.scene().unwrap().has_dialog(),
                "{value}: the tap acts at once, with no dialog"
            );
        }
    }

    const TREE: &str = "content://com.android.externalstorage.documents/tree/";

    /// An app whose library lets the player choose the games folder, over a picker that
    /// answers the folder picker with `answer`.
    fn choosing_app(
        library: &Shared,
        home: &Dest,
        answer: Option<Picked>,
    ) -> (MobileApp, Arc<FakePicker>) {
        library.can_choose.set(true);
        *library.state.borrow_mut() = SharedFolderState::On(SHARED_GAMES.into());
        let picker = Arc::new(FakePicker {
            answer: std::sync::Mutex::new(answer),
            external: Some("/storage/emulated/0".to_owned()),
            ..FakePicker::default()
        });
        let mut app = MobileApp::launcher(Box::new(library.clone()));
        app.set_picker(picker.clone());
        app.set_settings(
            home.0.join("internal/settings.ini"),
            home.0.join("Soundfonts"),
        );
        app.on_resize(PhysicalSize::new(W, H));
        (app, picker)
    }

    fn folder_answer(id: &str) -> Picked {
        Picked {
            kind: PickedKind::Folder,
            uri: format!("{TREE}{id}"),
            name: "Wolf".to_owned(),
        }
    }

    fn settings_text(home: &Dest) -> String {
        std::fs::read_to_string(home.0.join("internal/settings.ini")).unwrap_or_default()
    }

    #[test]
    fn the_option_appears_only_where_the_games_folder_can_be_chosen() {
        let home = Dest::new();
        let library = Shared::default();
        *library.state.borrow_mut() = SharedFolderState::On(SHARED_GAMES.into());
        let (app, _) = app_over(&library, &home);
        assert!(option_index(&app, "Change Shared Games Folder").is_none());
        assert!(option_index(&app, "Use the Default Games Folder").is_none());
        let (app, _) = choosing_app(&library, &home, None);
        assert!(option_index(&app, "Change Shared Games Folder").is_some());
        assert!(
            option_index(&app, "Use the Default Games Folder").is_none(),
            "nothing was chosen yet"
        );
    }

    #[test]
    #[cfg(unix)]
    fn the_picked_folder_becomes_the_games_folder_and_stays_for_the_next_run() {
        let home = Dest::new();
        let library = Shared::default();
        let (mut app, picker) = choosing_app(
            &library,
            &home,
            Some(folder_answer("primary%3AGames%2FWolf")),
        );
        let (scans, prepares) = (library.scans.get(), library.prepares.get());
        open_options(&mut app);
        tap_option(&mut app, "Change Shared Games Folder");
        assert_eq!(*picker.shown.lock().unwrap(), ["folder"]);
        tick_until(&mut app, |app| app.awaiting_pick.is_none());
        assert_eq!(
            library.custom.borrow().as_deref(),
            Some(std::path::Path::new("/storage/emulated/0/Games/Wolf"))
        );
        assert!(
            settings_text(&home).contains("shared_games_dir=/storage/emulated/0/Games/Wolf"),
            "{}",
            settings_text(&home)
        );
        assert!(library.prepares.get() > prepares, "the folder is made");
        assert!(library.scans.get() > scans, "the library is listed again");
        assert!(app.scene().unwrap().is_notice());
        // The way back is offered now.
        assert!(option_index(&app, "Use the Default Games Folder").is_some());

        // A new run of the app finds the folder again.
        let again = Shared::default();
        let (_next, _) = choosing_app(&again, &home, None);
        assert_eq!(
            again.custom.borrow().as_deref(),
            Some(std::path::Path::new("/storage/emulated/0/Games/Wolf"))
        );
    }

    #[test]
    #[cfg(unix)]
    fn the_default_folder_comes_back_with_its_option() {
        let home = Dest::new();
        let library = Shared::default();
        let (mut app, _) = choosing_app(
            &library,
            &home,
            Some(folder_answer("primary%3AGames%2FWolf")),
        );
        open_options(&mut app);
        tap_option(&mut app, "Change Shared Games Folder");
        tick_until(&mut app, |app| app.awaiting_pick.is_none());
        assert!(library.custom.borrow().is_some());
        open_options(&mut app);
        tap_option(&mut app, "Use the Default Games Folder");
        assert_eq!(*library.custom.borrow(), None);
        assert!(!settings_text(&home).contains("shared_games_dir"));
        assert!(option_index(&app, "Use the Default Games Folder").is_none());
    }

    #[test]
    fn a_folder_off_the_storage_is_said_and_changes_nothing() {
        for answer in [
            Picked {
                kind: PickedKind::Folder,
                uri: "content://com.android.providers.downloads.documents/tree/downloads"
                    .to_owned(),
                name: "Download".to_owned(),
            },
            // The whole of the storage is no games folder.
            folder_answer("primary%3A"),
            Picked {
                kind: PickedKind::File,
                uri: "content://picked".to_owned(),
                name: "game.zip".to_owned(),
            },
        ] {
            let home = Dest::new();
            let library = Shared::default();
            let (mut app, _) = choosing_app(&library, &home, Some(answer.clone()));
            open_options(&mut app);
            tap_option(&mut app, "Change Shared Games Folder");
            tick_until(&mut app, |app| app.awaiting_pick.is_none());
            assert!(app.scene().unwrap().message().is_some(), "{answer:?}");
            assert_eq!(*library.custom.borrow(), None, "{answer:?}");
            assert!(!settings_text(&home).contains("shared_games_dir"));
        }
    }

    #[test]
    fn backing_out_of_the_picker_changes_nothing_and_says_nothing() {
        let home = Dest::new();
        let library = Shared::default();
        let (mut app, _) = choosing_app(
            &library,
            &home,
            Some(Picked {
                kind: PickedKind::Cancelled,
                uri: String::new(),
                name: String::new(),
            }),
        );
        open_options(&mut app);
        tap_option(&mut app, "Change Shared Games Folder");
        tick_until(&mut app, |app| app.awaiting_pick.is_none());
        assert_eq!(*library.custom.borrow(), None);
        assert!(app.scene().unwrap().message().is_none());
    }

    #[test]
    fn a_build_without_a_shared_folder_has_no_such_row() {
        let home = Dest::new();
        let library = Shared::default();
        let (mut app, picker) = app_over(&library, &home);
        assert_eq!(row_labels(&app), ["Soundfont"]);
        // And it asks nothing.
        app.offer_shared_folder();
        assert!(!app.scene().unwrap().has_dialog());
        assert_eq!(opened(&picker), 0);
    }

    #[test]
    fn the_question_is_shown_once_and_allow_opens_the_page() {
        let home = Dest::new();
        let library = Shared::default();
        *library.state.borrow_mut() = SharedFolderState::Off(SHARED_GAMES.into());
        let (mut app, picker) = app_over(&library, &home);
        app.offer_shared_folder();
        assert!(app.scene().unwrap().has_dialog());
        let text = app.scene().unwrap().dialog_text_for_test();
        assert!(text.contains("EasyWolf can keep your games in"), "{text}");
        assert_eq!(opened(&picker), 0, "nothing opens before the answer");

        tap_spot(&mut app, LauncherSpot::AllowShared);
        assert_eq!(opened(&picker), 1);
        assert!(!app.scene().unwrap().has_dialog());
        let saved = std::fs::read_to_string(home.0.join("internal/settings.ini")).unwrap();
        assert!(saved.contains("shared_folder_asked=1"), "{saved}");

        // A new run of the app does not ask again, and Settings keeps the row.
        let (mut again, picker) = app_over(&library, &home);
        again.offer_shared_folder();
        assert!(!again.scene().unwrap().has_dialog());
        assert_eq!(shared_row(&again), "Off, tap to allow");
        assert_eq!(opened(&picker), 0);
    }

    #[test]
    fn not_now_and_back_are_remembered_too_and_open_nothing() {
        for use_back in [false, true] {
            let home = Dest::new();
            let library = Shared::default();
            *library.state.borrow_mut() = SharedFolderState::Off(SHARED_GAMES.into());
            let (mut app, picker) = app_over(&library, &home);
            app.offer_shared_folder();
            if use_back {
                app.on_key(&back(), None, ElementState::Pressed, false);
            } else {
                tap_spot(&mut app, LauncherSpot::SkipShared);
            }
            run_ticks(&mut app, 2);
            assert!(!app.scene().unwrap().has_dialog());
            assert!(!app.exit_requested(), "Back closed the question only");
            assert_eq!(opened(&picker), 0);

            let (mut again, _) = app_over(&library, &home);
            again.offer_shared_folder();
            assert!(!again.scene().unwrap().has_dialog(), "back: {use_back}");
            assert_eq!(shared_row(&again), "Off, tap to allow");
        }
    }

    #[test]
    fn nothing_is_asked_where_access_is_on_or_the_device_cannot_have_it() {
        for state in [
            SharedFolderState::On(SHARED_GAMES.into()),
            SharedFolderState::NeedsAndroid11,
            SharedFolderState::Unavailable,
            SharedFolderState::Hidden,
        ] {
            let home = Dest::new();
            let library = Shared::default();
            *library.state.borrow_mut() = state.clone();
            let (mut app, _) = app_over(&library, &home);
            app.offer_shared_folder();
            assert!(!app.scene().unwrap().has_dialog(), "{state:?}");
        }
    }

    #[test]
    fn coming_back_with_access_newly_granted_rescans_and_prepares_once() {
        let home = Dest::new();
        let library = Shared::default();
        *library.state.borrow_mut() = SharedFolderState::Off(SHARED_GAMES.into());
        let (mut app, _) = app_over(&library, &home);
        assert!(app.scene().unwrap().games().is_empty());
        let scans = library.scans.get();

        // The player allowed access in the system's page; a game lies in the shared folder.
        library.games.borrow_mut().push(game_at(
            "Hand Copied",
            &format!("{SHARED_GAMES}/Hand Copied"),
        ));
        *library.state.borrow_mut() = SharedFolderState::On(SHARED_GAMES.into());
        app.on_focus(true);
        assert_eq!(library.scans.get(), scans + 1);
        assert_eq!(
            library.prepares.get(),
            1,
            "the folders are made when it is granted"
        );
        assert_eq!(app.scene().unwrap().games().len(), 1);

        // Nothing changed: no new scan on the next focus gain.
        app.on_focus(true);
        assert_eq!(library.scans.get(), scans + 1);

        // Revoked: the shared game is hidden again.
        library.games.borrow_mut().clear();
        *library.state.borrow_mut() = SharedFolderState::Off(SHARED_GAMES.into());
        app.on_focus(true);
        assert_eq!(library.scans.get(), scans + 2);
        assert!(app.scene().unwrap().games().is_empty());
    }

    #[test]
    fn the_settings_row_follows_the_permission_when_the_app_comes_back() {
        let home = Dest::new();
        let library = Shared::default();
        *library.state.borrow_mut() = SharedFolderState::Off(SHARED_GAMES.into());
        let (mut app, _) = app_over(&library, &home);
        assert_eq!(shared_row(&app), "Off, tap to allow");
        open_options(&mut app);
        assert!(option_index(&app, "Shared folder").is_some());
        *library.state.borrow_mut() = SharedFolderState::On(SHARED_GAMES.into());
        app.on_focus(true);
        assert_eq!(shared_row(&app), format!("On: {SHARED_GAMES}"));
        assert!(app.scene().unwrap().has_dialog(), "the sheet stays");
        assert!(
            option_index(&app, "Shared folder").is_none(),
            "nothing is left to allow"
        );
    }

    #[test]
    fn the_steps_a_resume_takes_read_the_permission_and_list_the_games_again() {
        let home = Dest::new();
        let library = Shared::default();
        *library.state.borrow_mut() = SharedFolderState::Off(SHARED_GAMES.into());
        let (mut app, _) = app_over(&library, &home);
        library.games.borrow_mut().push(game_at(
            "Hand Copied",
            &format!("{SHARED_GAMES}/Hand Copied"),
        ));
        *library.state.borrow_mut() = SharedFolderState::On(SHARED_GAMES.into());
        // `resume` needs a window; the steps it takes are run here.
        assert!(app.sync_shared_folder());
        app.refresh_games();
        assert_eq!(app.scene().unwrap().games().len(), 1);
        assert_eq!(library.prepares.get(), 1);
    }

    #[test]
    fn the_hint_the_add_dialog_and_the_removal_name_the_shared_folder_only_while_it_is_on() {
        let home = Dest::new();
        let library = Shared::default();
        library.games.borrow_mut().push(game_at(
            "Shared Game",
            &format!("{SHARED_GAMES}/Shared Game"),
        ));
        library.games.borrow_mut().push(game_at(
            "Own Game",
            "/storage/emulated/0/Android/data/x/files/Games/Own Game",
        ));
        *library.state.borrow_mut() = SharedFolderState::On(SHARED_GAMES.into());
        let (mut app, _) = app_over(&library, &home);
        app.show_library();
        let titles: Vec<String> = app
            .scene()
            .unwrap()
            .games()
            .iter()
            .map(|g| g.title.clone())
            .collect();
        assert_eq!(
            titles,
            ["Shared Game", "Own Game"],
            "the fake lists in its order, which the cards sort by title"
        );

        tap_add(&mut app);
        let text = app.scene().unwrap().dialog_text_for_test();
        assert!(
            text.contains(&format!("Shared folder: {SHARED_GAMES}")),
            "{text}"
        );
        app.on_key(&back(), None, ElementState::Pressed, false);
        assert!(!app.scene().unwrap().has_dialog());

        ask_remove(&mut app, 1);
        let text = app.scene().unwrap().dialog_text_for_test();
        assert!(text.contains("from shared storage"), "{text}");
        assert!(
            text.replace(' ', "")
                .contains(&format!("{SHARED_GAMES}/SharedGame")),
            "{text}"
        );
        tap_spot(&mut app, LauncherSpot::CancelRemove);

        ask_remove(&mut app, 0);
        let text = app.scene().unwrap().dialog_text_for_test();
        assert!(
            text.contains("deletes the game's files from the app"),
            "{text}"
        );
        tap_spot(&mut app, LauncherSpot::CancelRemove);

        // Access off: the old words for every game, and no mention of the shared folder.
        *library.state.borrow_mut() = SharedFolderState::Off(SHARED_GAMES.into());
        app.on_focus(true);
        tap_add(&mut app);
        assert!(
            !app.scene()
                .unwrap()
                .dialog_text_for_test()
                .contains("Shared folder")
        );
    }

    /// A real library of the default build: the app folders, no shared folder anywhere.
    #[test]
    fn the_default_builds_library_has_no_shared_folder_row_and_asks_nothing() {
        let root = Dest::new();
        let library = crate::library::DiskLibrary {
            location: Box::new(crate::location::AppFolders::new(Some(root.0.clone()))),
            key_file: None,
            legacy: None,
            paths: Some(wolf_host::library::LibraryPaths::in_root(
                &root.0.join("internal"),
            )),
            with_audio: false,
            registry: Rc::default(),
            platform: std::rc::Rc::new(wolf_host::library::SilentPlatform),
            patches: None,
        };
        let mut app = MobileApp::launcher(Box::new(library));
        app.set_settings(
            root.0.join("internal/settings.ini"),
            root.0.join("Soundfonts"),
        );
        app.on_resize(PhysicalSize::new(W, H));
        app.offer_shared_folder();
        assert!(!app.scene().unwrap().has_dialog());
        assert_eq!(row_labels(&app), ["Soundfont"]);
        assert_eq!(app.settings_rows().unwrap()[0].value, "Built-in (microGM)");
    }

    /// The storage build's real location over temp folders, with the access flipped by the
    /// test as the system's page would.
    #[cfg(feature = "all-files")]
    #[test]
    fn a_game_copied_into_the_shared_folder_appears_when_the_app_comes_back_with_access() {
        use crate::location::test_support::FakeAccess;
        use crate::location::{AppFolders, SharedFolder};

        let root = Dest::new();
        let access = Rc::new(Cell::new(false));
        let library = crate::library::DiskLibrary {
            location: Box::new(SharedFolder::new(
                AppFolders::new(Some(root.0.join("app"))),
                Some(root.0.join("sd/EasyWolf")),
                Box::new(FakeAccess {
                    sdk: 34,
                    granted: access.clone(),
                }),
            )),
            key_file: None,
            legacy: None,
            paths: Some(wolf_host::library::LibraryPaths::in_root(
                &root.0.join("internal"),
            )),
            with_audio: false,
            registry: Rc::default(),
            platform: std::rc::Rc::new(wolf_host::library::SilentPlatform),
            patches: None,
        };
        // A file manager put a game there while the access was off.
        let game_dir = root.0.join("sd/EasyWolf/Games/Hand Copied/Data/BasicData");
        std::fs::create_dir_all(&game_dir).unwrap();
        std::fs::write(game_dir.join("Game.dat"), game_dat()).unwrap();

        let mut app = MobileApp::launcher(Box::new(library));
        app.set_settings(
            root.0.join("internal/settings.ini"),
            root.0.join("Soundfonts"),
        );
        app.on_resize(PhysicalSize::new(W, H));
        assert!(app.scene().unwrap().games().is_empty());
        app.offer_shared_folder();
        assert!(
            app.scene().unwrap().has_dialog(),
            "access is off: asked once"
        );
        tap_spot(&mut app, LauncherSpot::SkipShared);

        access.set(true);
        app.on_focus(true);
        let games = app.scene().unwrap().games();
        assert_eq!(games.len(), 1);
        assert!(
            games[0]
                .source_path
                .ends_with("sd/EasyWolf/Games/Hand Copied")
        );
        assert!(
            root.0.join("sd/EasyWolf/.nomedia").is_file(),
            "the marker was made"
        );
        assert_eq!(
            shared_row(&app),
            format!("On: {}", root.0.join("sd/EasyWolf/Games").display())
        );

        access.set(false);
        app.show_library();
        app.on_focus(true);
        assert!(app.scene().unwrap().games().is_empty());
        assert!(
            game_dir.join("Game.dat").is_file(),
            "revoking deleted nothing"
        );
    }
}

/// The automatic control type follows the running game.
mod automatic_control {
    use super::*;
    use pretty_assertions::assert_eq;
    use wolf_core::actor::CharacterSettings;
    use wolf_host::DpadStyle;

    fn moves_in(app: &mut MobileApp, directions: u8) {
        app.host.events.set_character_settings(CharacterSettings {
            directions,
            ..CharacterSettings::default()
        });
        app.apply_settings();
    }

    #[test]
    fn the_pad_follows_the_directions_of_the_game() {
        let mut app = app();
        app.apply_settings();
        assert_eq!(app.tracker.options().style, DpadStyle::Automatic);
        moves_in(&mut app, 8);
        assert_eq!(app.tracker.options().style, DpadStyle::Octagon8Way);
        moves_in(&mut app, 4);
        assert_eq!(app.tracker.options().style, DpadStyle::Automatic);
    }

    #[test]
    fn the_pad_is_not_swapped_under_the_finger_on_it() {
        let mut app = rendered();
        app.apply_settings();
        let dpad = app.tracker.layout().dpad;
        app.on_touch(1, TouchPhase::Started, dpad.x + dpad.radius * 0.6, dpad.y);
        assert!(app.tracker.holds_dpad());
        moves_in(&mut app, 8);
        assert_eq!(app.tracker.options().style, DpadStyle::Automatic);
        app.on_touch(1, TouchPhase::Ended, dpad.x, dpad.y);
        app.apply_settings();
        assert_eq!(app.tracker.options().style, DpadStyle::Octagon8Way);
    }
}

/// The player's settings in the running game: the saved file shapes the gamepad, the gear
/// opens the modal that freezes the game, and an edit is written back.
mod settings_wiring {
    use super::*;
    use crate::input::HudLayout;
    use pretty_assertions::assert_eq;
    use wolf_host::PadLayout;
    use wolf_host_ui::ModalSpot;

    /// A game-mode app whose settings file holds `text` (none: no file yet).
    fn app_with(text: Option<&str>) -> (MobileApp, Dest) {
        let dest = Dest::new();
        let file = dest.0.join("settings.ini");
        if let Some(text) = text {
            std::fs::write(&file, text).unwrap();
        }
        let mut app = app();
        app.set_settings(file, dest.0.join("Soundfonts"));
        (app, dest)
    }

    /// Opens the game's settings the way a phone does: with the system Back button.
    fn tap_gear(app: &mut MobileApp, _id: u64) {
        let back = Key::Named(NamedKey::BrowserBack);
        app.on_key(&back, None, ElementState::Pressed, false);
        app.on_key(&back, None, ElementState::Released, false);
    }

    /// Where `spot` of the open modal is on the screen.
    fn spot(app: &mut MobileApp, spot: ModalSpot) -> (f64, f64) {
        let (x, y) = app
            .session
            .modal_spot(W, H, spot)
            .expect("the modal is open");
        (f64::from(x), f64::from(y))
    }

    /// Taps the modal's "Return to Launcher" button with finger `id`.
    fn tap_launcher_button(app: &mut MobileApp, id: u64) {
        let (x, y) = spot(app, ModalSpot::Return);
        app.on_touch(id, TouchPhase::Started, x, y);
        app.on_touch(id, TouchPhase::Ended, x, y);
    }

    #[test]
    fn return_to_launcher_ends_the_game_for_the_rescanned_library() {
        let (mut app, _, scans) = launcher(2);
        tap_card(&mut app, 0);
        assert!(!app.is_launcher());
        tap_gear(&mut app, 1);
        assert!(app.session.is_open());
        tap_launcher_button(&mut app, 2);
        assert!(app.is_launcher());
        assert!(!app.session.is_open());
        assert_eq!(scans.get(), 2);
        assert!(app.scene().is_some_and(|scene| scene.games().len() == 2));
    }

    #[test]
    fn return_to_launcher_without_a_library_only_closes_the_modal() {
        let (mut app, _kept) = app_with(None);
        tap_gear(&mut app, 1);
        assert!(app.session.is_open());
        tap_launcher_button(&mut app, 2);
        assert!(!app.session.is_open());
        assert!(!app.is_launcher());
        // The request was spent: the next modal does not return anywhere either.
        assert!(!app.session.take_return_to_launcher());
    }

    #[test]
    fn the_saved_gamepad_shapes_the_controls_the_game_starts_with() {
        let (right, _kept) = app_with(None);
        let (left, _kept2) = app_with(Some("left_handed=true\n"));
        let options = PadOptions {
            left_handed: true,
            ..PadOptions::default()
        };
        assert_eq!(
            right.tracker().layout(),
            &HudLayout::with_options(W, H, &PadOptions::default())
        );
        assert_eq!(
            left.tracker().layout(),
            &HudLayout::with_options(W, H, &options)
        );
        assert_ne!(left.tracker().layout(), right.tracker().layout());
    }

    #[test]
    fn settings_changed_outside_the_modal_reach_the_pad_on_the_next_tick() {
        let (mut app, _kept) = app_with(None);
        let wanted = PlayerSettings {
            pad_opacity: 0.9,
            pad_scale: 1.3,
            left_handed: true,
            pad_layout: PadLayout::Classic,
            ..app.player_settings().clone()
        };
        app.session.adopt(wanted.clone());
        // Nothing has applied them yet.
        assert_eq!(app.tracker().options(), &PadOptions::default());
        tick(&mut app);
        assert_eq!(app.tracker().options(), &PadOptions::from_settings(&wanted));
        assert_eq!(
            app.tracker().layout(),
            &HudLayout::with_options(W, H, &PadOptions::from_settings(&wanted))
        );
        assert!(app.tracker().shows_controls());
        // And back, again by the tick alone.
        app.session.adopt(PlayerSettings {
            pad_layout: PadLayout::Off,
            ..wanted
        });
        tick(&mut app);
        assert!(!app.tracker().shows_controls());
    }

    #[test]
    fn the_ticks_feed_the_frame_rate_and_the_tick_time_of_the_overlay() {
        let (mut app, _kept) = app_with(None);
        assert_eq!(app.host().overlay_stats(false).fps, 0.0);
        // Longer than the host's half-second measuring window.
        for _ in 0..(app.fps * 3 / 2) {
            tick(&mut app);
        }
        let fps = app.host().overlay_stats(false).fps;
        assert!(
            (fps - app.fps as f32).abs() < app.fps as f32 * 0.2,
            "{fps} fps at {} ticks per second",
            app.fps
        );
    }

    #[test]
    fn the_ui_font_reaches_the_overlay_and_comes_off_again() {
        let (mut app, _kept) = app_with(None);
        let face = Arc::new(
            wolf_render::FontFace::from_vec(wolf_render::test_font::synthetic_font("Test Sans"), 0)
                .unwrap(),
        );
        assert!(app.session.font().is_none());
        app.set_ui_font(Some(face));
        assert!(app.session.font().is_some() && app.ui_font.is_some());
        assert!(
            std::mem::take(&mut app.overlay_dirty),
            "the overlay is redrawn"
        );
        app.set_ui_font(None);
        assert!(app.session.font().is_none() && app.ui_font.is_none());
    }

    #[test]
    fn the_scale_mode_decides_where_a_touch_lands_on_the_game() {
        use wolf_host::ScaleMode;
        let (mut app, _kept) = app_with(None);
        app.host.render();
        let game_width = f64::from(app.host().framebuffer.width);
        let inside = |app: &MobileApp, x: f64, y: f64| app.map_point(x, y).unwrap().inside;
        // The game on 2400 x 1080 by aspect: the sides are black bars.
        assert!(!inside(&app, 100.0, 500.0));
        let wanted = |app: &MobileApp, scale_mode| PlayerSettings {
            scale_mode,
            ..app.player_settings().clone()
        };
        let stretch = wanted(&app, ScaleMode::Stretch);
        app.session.adopt(stretch);
        let point = app.map_point(100.0, 500.0).unwrap();
        assert!(point.inside, "the game fills the screen");
        assert_eq!(
            f64::from(point.position.0),
            (100.0 / 2400.0 * game_width).floor()
        );
        // Whole multiples: 2x leaves 560 pixels at each side.
        let integer = wanted(&app, ScaleMode::IntegerScale);
        app.session.adopt(integer);
        assert!(!inside(&app, 559.0, 500.0));
        assert!(inside(&app, 560.5, 500.0));
    }

    #[test]
    fn the_portrait_position_decides_where_a_touch_lands_on_the_game() {
        use wolf_host::PortraitPosition;
        let (mut app, _kept) = app_with(None);
        app.on_resize(PhysicalSize::new(1060, 2376));
        app.host.render();
        let inside = |app: &MobileApp, y: f64| app.map_point(530.0, y).unwrap().inside;
        // Top (the default): 2 % of 2376 is 48 px of margin, then the game, 795 px high.
        assert_eq!(
            app.player_settings().portrait_position,
            PortraitPosition::Top
        );
        assert!(!inside(&app, 40.0) && inside(&app, 50.0) && inside(&app, 840.0));
        assert!(!inside(&app, 850.0), "the deck below is not the game");
        let centered = PlayerSettings {
            portrait_position: PortraitPosition::Center,
            ..app.player_settings().clone()
        };
        app.session.adopt(centered);
        assert!(!inside(&app, 50.0) && !inside(&app, 780.0));
        assert!(inside(&app, 800.0) && inside(&app, 1580.0));
        assert!(!inside(&app, 1590.0));
    }

    #[test]
    fn opacity_size_and_layout_follow_the_settings() {
        let (app, _kept) = app_with(Some("pad_opacity=1.0\npad_scale=1.5\npad_layout=off\n"));
        let options = app.tracker().options();
        assert_eq!(options.opacity, 1.0);
        assert_eq!(options.scale, 1.5);
        assert_eq!(options.layout, PadLayout::Off);
        assert!(!app.tracker().shows_controls());
    }

    #[test]
    fn the_directional_style_follows_the_settings() {
        use wolf_host::DpadStyle;
        let (app, _kept) = app_with(None);
        assert_eq!(app.tracker().options().style, DpadStyle::Automatic);
        for (text, style) in [
            ("cross_4way", DpadStyle::Cross4Way),
            ("octagon_8way", DpadStyle::Octagon8Way),
            ("8way", DpadStyle::Octagon8Way),
            ("joystick", DpadStyle::Joystick),
            ("dynamic_joystick", DpadStyle::DynamicJoystick),
        ] {
            let (app, _kept) = app_with(Some(&format!("dpad_style={text}\n")));
            assert_eq!(app.tracker().options().style, style, "{text}");
            assert_eq!(
                app.tracker().shows_dpad(),
                style != DpadStyle::DynamicJoystick
            );
        }
    }

    #[test]
    fn the_haptics_setting_decides_whether_a_tick_buzzes() {
        let (on, _kept) = app_with(None);
        let (off, _kept2) = app_with(Some("haptics=false\n"));
        assert!(crate::haptics::wants_buzz(1, on.player_settings().haptics));
        assert!(!crate::haptics::wants_buzz(
            1,
            off.player_settings().haptics
        ));
    }

    #[test]
    fn the_gear_opens_the_modal_and_the_game_stands_still() {
        let (mut app, _kept) = app_with(None);
        assert!(!app.session.is_open());
        tap_gear(&mut app, 1);
        assert!(app.session.is_open());
        assert!(app.overlay_dirty);
        let before = app.host().tick_count;
        for _ in 0..5 {
            assert_eq!(tick(&mut app).ticks, 0);
        }
        assert_eq!(app.host().tick_count, before);
        // Back closes it and the game runs again.
        app.on_key(
            &Key::Named(NamedKey::BrowserBack),
            None,
            ElementState::Pressed,
            false,
        );
        assert!(!app.session.is_open());
        assert!(tick(&mut app).ticks > 0);
    }

    #[test]
    fn touches_on_the_modal_never_reach_the_game() {
        let (mut app, _kept) = app_with(None);
        tap_gear(&mut app, 1);
        // A finger down on the modal, anywhere.
        app.on_touch(2, TouchPhase::Started, 100.0, 100.0);
        assert!(app.game_fingers.is_empty());
        assert_eq!(app.pointer.finger(), None);
        app.on_touch(2, TouchPhase::Ended, 100.0, 100.0);
        assert!(app.game_fingers.is_empty());
        assert!(!app.pointer.mouse().left, "nor a click of its lift");
    }

    #[test]
    fn a_finger_on_the_dynamic_joystick_is_not_a_finger_on_the_game() {
        let (mut app, _kept) = app_with(Some("dpad_style=dynamic_joystick\n"));
        let (left, right) = (f64::from(W) * 0.25, f64::from(W) * 0.75);
        let y = f64::from(H) * 0.5;
        // The left half takes hold of the joystick: it never drives the mouse, so the
        // release is no tap and walks nowhere.
        app.on_touch(1, TouchPhase::Started, left, y);
        assert_eq!(app.tracker().control_of(1), Some(TouchControl::Dpad));
        assert!(app.game_fingers.is_empty(), "the joystick's finger");
        assert_eq!(app.pointer.finger(), None);
        app.on_touch(1, TouchPhase::Ended, left, y);
        assert!(app.pointer.take_tap().is_none());
        assert!(app.game_fingers.is_empty());
        // The right half is the game's, as it is without the joystick.
        app.on_touch(2, TouchPhase::Started, right, y);
        assert_eq!(app.tracker().control_of(2), Some(TouchControl::GameArea));
        assert!(app.game_fingers.contains(&2));
        app.on_touch(2, TouchPhase::Ended, right, y);
        // A second finger in the left half while the joystick is held is the game's.
        app.on_touch(3, TouchPhase::Started, left, y);
        app.on_touch(4, TouchPhase::Started, 50.0, 50.0);
        assert!(!app.game_fingers.contains(&3));
        assert!(app.game_fingers.contains(&4));
    }

    #[test]
    fn the_top_right_corner_of_a_game_is_the_games_and_draws_no_gear() {
        let (mut app, _kept) = app_with(None);
        let (x, y) = (f64::from(W) - 30.0, 30.0);
        app.on_touch(1, TouchPhase::Started, x, y);
        assert!(!app.session.is_open(), "no gear to press");
        assert!(!app.game_fingers.is_empty(), "the touch is the game's");
        app.on_touch(1, TouchPhase::Ended, x, y);
        assert!(!app.session.is_open());
    }

    #[test]
    fn a_game_opens_its_settings_as_a_drawer_and_the_library_by_its_width() {
        let (mut library, _, _) = launcher(2);
        assert_eq!(
            library.session.presentation(),
            SettingsPresentation::CenteredModal
        );
        tap_card(&mut library, 0);
        assert_eq!(
            library.session.presentation(),
            SettingsPresentation::SideDrawer,
            "a game started from the library"
        );
        // The library is wide enough on this landscape screen to open its settings as a
        // drawer too ...
        library.show_library();
        assert_eq!(
            library.session.presentation(),
            SettingsPresentation::SideDrawer,
            "and back in the library on a wide screen"
        );
        // ... and a dialog on a narrow portrait one.
        library.on_resize(PhysicalSize::new(H, W));
        library.show_library();
        assert_eq!(
            library.session.presentation(),
            SettingsPresentation::CenteredModal,
            "and back in the library on a narrow screen"
        );
    }

    #[test]
    fn f2_opens_the_modal_from_a_keyboard() {
        let (mut app, _kept) = app_with(None);
        let f2 = Key::Named(NamedKey::F2);
        app.on_key(&f2, None, ElementState::Pressed, false);
        assert!(app.session.is_open());
        app.on_key(&f2, None, ElementState::Pressed, false);
        assert!(!app.session.is_open());
    }

    #[test]
    fn an_edit_is_written_to_the_file_and_read_back() {
        let (mut app, dest) = app_with(None);
        let file = dest.0.join("settings.ini");
        assert!(!file.exists());
        app.on_key(
            &Key::Named(NamedKey::F2),
            None,
            ElementState::Pressed,
            false,
        );
        // Reset-to-defaults changes nothing on a fresh app; edit a toggle instead: the
        // first row is the pad layout, a choice that Right moves on.
        app.on_key(
            &Key::Named(NamedKey::ArrowRight),
            None,
            ElementState::Pressed,
            false,
        );
        let edited = app.player_settings().clone();
        assert_ne!(edited, PlayerSettings::default());
        let saved = PlayerSettings::load(&file);
        assert_eq!(saved.pad_layout, edited.pad_layout);
        // The gamepad follows at once.
        assert_eq!(app.tracker().options().layout, edited.pad_layout);
    }

    #[test]
    fn a_finger_that_slides_off_a_switch_edits_nothing_and_a_tap_flips_it_once() {
        let (mut app, _kept) = app_with(None);
        tap_gear(&mut app, 1);
        scroll_to(&mut app, ModalSpot::LeftHanded);
        let (x, y) = spot(&mut app, ModalSpot::LeftHanded);
        // Pressed on the switch, the finger slides away and lifts elsewhere on the card.
        app.on_touch(2, TouchPhase::Started, x, y);
        assert!(
            !app.player_settings().left_handed,
            "a press alone flips nothing"
        );
        for step in 0..31 {
            app.on_touch(2, TouchPhase::Moved, x - 8.0 * f64::from(step), y);
        }
        app.on_touch(2, TouchPhase::Ended, x - 240.0, y);
        assert_eq!(app.player_settings(), &PlayerSettings::default());
        assert!(app.modal_fingers.is_empty());
        assert!(app.session.is_open(), "moving never closes the modal");
        // A tap flips it once.
        app.on_touch(3, TouchPhase::Started, x, y);
        app.on_touch(3, TouchPhase::Ended, x, y);
        assert!(app.player_settings().left_handed);
    }

    #[test]
    fn a_finger_dragged_along_a_slider_sets_it_and_a_press_does_not_repeat() {
        let (mut app, _kept) = app_with(None);
        tap_gear(&mut app, 1);
        scroll_to(&mut app, ModalSpot::OpacityLeft);
        let (left, y) = spot(&mut app, ModalSpot::OpacityLeft);
        let (right, _) = spot(&mut app, ModalSpot::OpacityRight);
        app.on_touch(2, TouchPhase::Started, left, y);
        // The page scrolls, and a scrolling page holds a press back for a moment (to tell a
        // drag of the page from a touch of a control): a finger rests that long before it moves.
        std::thread::sleep(Duration::from_millis(150));
        tick(&mut app);
        // A finger moves in many small steps, as the touch screen reports it.
        let mut at = left;
        while at < right + 60.0 {
            at += 20.0;
            app.on_touch(2, TouchPhase::Moved, at, y);
        }
        assert_eq!(app.player_settings().pad_opacity, 1.0);
        app.on_touch(2, TouchPhase::Moved, left - 60.0, y);
        assert_eq!(app.player_settings().pad_opacity, 0.1);
        app.on_touch(2, TouchPhase::Ended, left - 60.0, y);
        assert!(
            !app.session.has_unsaved(),
            "the edit was saved once, at lift"
        );
    }

    #[test]
    fn lifting_the_finger_from_the_modal_leaves_nothing_unsaved() {
        let (mut app, _kept) = app_with(None);
        tap_gear(&mut app, 1);
        let (x, y) = (f64::from(W) / 2.0, f64::from(H) / 2.0);
        app.on_touch(2, TouchPhase::Started, x, y);
        app.on_touch(2, TouchPhase::Moved, x + 40.0, y);
        app.on_touch(2, TouchPhase::Ended, x + 40.0, y);
        assert!(app.modal_fingers.is_empty());
        assert!(!app.session.has_unsaved());
    }
}

/// Starting a game from a library that reads it on a worker thread ([`MobileApp::start_game`]).
mod background_start {
    use super::*;
    use pretty_assertions::assert_eq;

    /// A library over `Games/Fixture Game` holding the `Game.dat` given.
    fn app_with_game(game_dat: Vec<u8>) -> (MobileApp, Dest) {
        let root = Dest::new();
        for (path, bytes) in [
            ("Games/Fixture Game/Data/BasicData/Game.dat", game_dat),
            ("Games/Fixture Game/Data/MapData/a.mps", b"map".to_vec()),
        ] {
            let file = root.0.join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, bytes).unwrap();
        }
        let library = crate::library::DiskLibrary {
            location: Box::new(crate::location::AppFolders::new(Some(root.0.clone()))),
            key_file: None,
            legacy: None,
            paths: Some(wolf_host::library::LibraryPaths::in_root(
                &root.0.join("internal"),
            )),
            with_audio: false,
            registry: std::rc::Rc::default(),
            platform: std::rc::Rc::new(wolf_host::library::SilentPlatform),
            patches: None,
        };
        let mut app = MobileApp::launcher(Box::new(library));
        app.on_resize(PhysicalSize::new(W, H));
        (app, root)
    }

    #[test]
    fn a_game_is_read_in_the_background_and_begins_once_it_is() {
        let (mut app, _root) = app_with_game(game_dat());
        app.start_game(0);
        assert!(
            app.is_launcher(),
            "the call returns before the game is read"
        );
        assert!(app.start_job.is_some());
        let scene = app.scene().unwrap();
        assert!(scene.is_importing());
        assert!(!scene.is_import_cancellable());
        let title = scene.games()[0].title.clone();
        assert_eq!(
            scene.import_title(),
            Some(format!("Starting {title}...").as_str())
        );
        tick_until(&mut app, |app| !app.is_launcher());
        assert!(app.start_job.is_none());
    }

    #[test]
    fn a_tap_on_a_game_that_is_starting_is_ignored() {
        let (mut app, _root) = app_with_game(game_dat());
        app.start_game(0);
        assert!(app.start_job.is_some());
        let first = app.start_job.as_ref().map(|start| start.game.slug.clone());
        app.start_game(0);
        app.remove_game(0);
        assert_eq!(
            app.start_job.as_ref().map(|start| start.game.slug.clone()),
            first,
            "the job that runs is the first one"
        );
        assert!(app.remove_job.is_none(), "nothing else starts over it");
        assert!(app.is_launcher());
        tick_until(&mut app, |app| !app.is_launcher());
    }

    #[test]
    fn keys_wait_while_a_game_is_starting() {
        let (mut app, _root) = app_with_game(game_dat());
        app.start_game(0);
        let key = Key::Named(NamedKey::Enter);
        app.on_launcher_key(&key, None, ElementState::Pressed, false);
        assert!(app.is_launcher());
        assert!(
            app.start_job.is_some(),
            "Confirm did not start a second one"
        );
        tick_until(&mut app, |app| !app.is_launcher());
    }

    #[test]
    fn the_game_orientation_lasts_from_the_loading_to_the_way_back_to_the_library() {
        const LAUNCHER: (i32, i32) = (13, 13);
        const GAME: (i32, i32) = (11, 13);
        let (mut app, root) = app_with_game(game_dat());
        let picker = std::sync::Arc::new(wolf_host::picker::fake::FakePicker::default());
        app.set_picker(picker.clone());
        let asked = || picker.orientations.lock().unwrap().clone();
        assert_eq!(asked(), [LAUNCHER]);

        app.start_game(0);
        assert_eq!(asked(), [LAUNCHER, GAME], "as the loading begins");
        tick_until(&mut app, |app| !app.is_launcher());
        assert_eq!(asked(), [LAUNCHER, GAME]);
        app.show_library();
        assert_eq!(asked(), [LAUNCHER, GAME, LAUNCHER]);

        // A start that fails.
        std::fs::remove_dir_all(root.0.join("Games/Fixture Game")).unwrap();
        app.start_game(0);
        tick_until(&mut app, |app| app.start_job.is_none());
        assert!(app.is_launcher());
        assert_eq!(asked(), [LAUNCHER, GAME, LAUNCHER, GAME, LAUNCHER]);
    }

    #[test]
    fn a_game_that_cannot_be_read_leaves_its_reason_on_the_library() {
        let (mut app, root) = app_with_game(game_dat());
        let title = app.scene().unwrap().games()[0].title.clone();
        // The game goes away after the library listed it.
        std::fs::remove_dir_all(root.0.join("Games/Fixture Game")).unwrap();
        app.start_game(0);
        assert!(app.start_job.is_some());
        tick_until(&mut app, |app| app.start_job.is_none());
        assert!(app.is_launcher());
        let scene = app.scene().unwrap();
        assert!(!scene.is_importing(), "the bar is taken down");
        let message = scene.message().expect("the reason is shown");
        assert!(message.starts_with(&format!("{title}: ")), "{message}");
        // The library answers again: a tap starts another try.
        app.start_game(0);
        assert!(app.start_job.is_some());
        tick_until(&mut app, |app| app.start_job.is_none());
    }
}

// ----- notifications that clear themselves, extraction, duplicates -----

mod library_ux {
    use super::*;
    use crate::location::AppFolders;
    use crate::picker::fake::PostedNotification;
    use pretty_assertions::assert_eq;
    use std::sync::atomic::Ordering;

    /// A library over the real folder `dest/Games` that remembers what is new.
    fn disk_rig(dest: &Dest, picker: Arc<FakePicker>) -> Rig {
        std::fs::create_dir_all(dest.0.join("Games")).unwrap();
        let mut app = MobileApp::launcher(Box::new(crate::library::DiskLibrary {
            location: Box::new(AppFolders::new(Some(dest.0.clone()))),
            legacy: None,
            key_file: None,
            paths: Some(wolf_host::library::LibraryPaths::in_root(
                &dest.0.join("internal"),
            )),
            with_audio: false,
            registry: std::rc::Rc::default(),
            platform: std::rc::Rc::new(wolf_host::library::SilentPlatform),
            patches: None,
        }));
        app.set_picker(picker);
        app.on_resize(PhysicalSize::new(W, H));
        Rig {
            app,
            scans: std::rc::Rc::default(),
            removed: Started::default(),
            count: std::rc::Rc::default(),
            hides: std::rc::Rc::default(),
        }
    }

    fn folder_picker(name: &str, files: Vec<(String, Vec<u8>)>) -> Arc<FakePicker> {
        Arc::new(FakePicker {
            free: Some(u64::MAX),
            ..FakePicker::answering(picked(PickedKind::Folder, name), files)
        })
    }

    /// Adds the folder the picker holds and waits for the import to end (or to ask).
    fn add_folder(rig: &mut Rig) {
        // A line left by an earlier answer would end the wait below before the import began.
        if let Mode::Launcher(scene) = &mut rig.app.mode {
            scene.set_message(None);
        }
        tap_add(&mut rig.app);
        tap_spot(&mut rig.app, LauncherSpot::AddFolder);
        tick_until(&mut rig.app, |app| app.awaiting_pick.is_none());
        tick_until(&mut rig.app, |app| {
            app.import.is_none()
                && (app.pending_duplicate.is_some()
                    || app.scene().is_some_and(|scene| scene.message().is_some()))
        });
    }

    fn finished_posts(picker: &FakePicker) -> Vec<PostedNotification> {
        picker
            .notifications
            .lock()
            .unwrap()
            .iter()
            .filter(|note| !note.ongoing)
            .cloned()
            .collect()
    }

    fn cancelled(picker: &FakePicker, id: u32) -> bool {
        picker.cancelled_notifications.lock().unwrap().contains(&id)
    }

    fn new_slugs(rig: &Rig) -> Vec<String> {
        let mut slugs: Vec<String> = rig
            .app
            .library_state()
            .expect("a disk library keeps its state")
            .new_slugs()
            .into_iter()
            .collect();
        slugs.sort();
        slugs
    }

    /// Two builds of one title: the second one has a bigger `DataBase.dat`.
    fn build(database: usize) -> Vec<(String, Vec<u8>)> {
        let mut files = files();
        files.push((
            "Fixture Game/Data/BasicData/DataBase.dat".into(),
            vec![3; database],
        ));
        files
    }

    #[test]
    fn an_import_that_ends_in_front_of_the_library_leaves_no_notification() {
        let dest = Dest::new();
        let picker = folder_picker("Fixture Game", files());
        let mut rig = disk_rig(&dest, picker.clone());
        rig.app.window_focused = true;
        add_folder(&mut rig);
        assert!(finished_posts(&picker).is_empty(), "nothing to say twice");
        assert!(cancelled(&picker, NOTIFICATION_IMPORT));
        assert_eq!(rig.app.notification_import_slug, None);
        assert_eq!(
            new_slugs(&rig),
            ["fixture-game"],
            "the game is new all the same"
        );
    }

    #[test]
    fn an_import_that_ends_in_the_background_stays_until_that_game_is_started() {
        let dest = Dest::new();
        let picker = folder_picker("Fixture Game", files());
        let mut rig = disk_rig(&dest, picker.clone());
        rig.app.window_focused = false;
        add_folder(&mut rig);
        let done = finished_posts(&picker);
        assert_eq!(done.len(), 1);
        assert_eq!(done[0].id, NOTIFICATION_IMPORT);
        assert_eq!(done[0].title, "Import complete");
        assert!(!cancelled(&picker, NOTIFICATION_IMPORT));
        assert_eq!(
            rig.app.notification_import_slug.as_deref(),
            Some("fixture-game")
        );

        // Another game's start leaves it alone.
        rig.app.note_launched("some-other-game");
        assert!(!cancelled(&picker, NOTIFICATION_IMPORT));
        assert_eq!(new_slugs(&rig), ["fixture-game"]);
        // Its own start takes it away, and the game is no longer new.
        rig.app.note_launched("fixture-game");
        assert!(cancelled(&picker, NOTIFICATION_IMPORT));
        assert_eq!(rig.app.notification_import_slug, None);
        assert!(new_slugs(&rig).is_empty());
        let state = rig.app.library_state().unwrap();
        assert!(state.last_played().contains_key("fixture-game"));
    }

    #[test]
    fn a_failed_import_is_cleared_when_the_library_is_looked_at_again() {
        let dest = Dest::new();
        let picker = folder_picker("Notes", vec![("Notes/readme.txt".into(), b"hi".to_vec())]);
        let mut rig = disk_rig(&dest, picker.clone());
        rig.app.window_focused = false;
        add_folder(&mut rig);
        let done = finished_posts(&picker);
        assert_eq!(done.len(), 1);
        assert_eq!(done[0].title, "Import failed");
        assert!(rig.app.pending_clear_import_on_launcher);
        assert!(!cancelled(&picker, NOTIFICATION_IMPORT));

        rig.app.on_focus(true);
        assert!(cancelled(&picker, NOTIFICATION_IMPORT));
        assert!(!rig.app.pending_clear_import_on_launcher);
        assert_eq!(rig.app.notification_import_slug, None);
    }

    #[test]
    fn a_removal_notification_follows_the_focus_too() {
        for focused in [true, false] {
            let dest = Dest::new();
            let picker = folder_picker("Fixture Game", files());
            let mut rig = disk_rig(&dest, picker.clone());
            add_folder(&mut rig);
            picker.cancelled_notifications.lock().unwrap().clear();
            picker.notifications.lock().unwrap().clear();
            rig.app.window_focused = focused;
            ask_remove(&mut rig.app, 0);
            tap_spot(&mut rig.app, LauncherSpot::ConfirmRemove);
            assert!(
                rig.app.remove_job.is_some(),
                "the removal runs in the background"
            );
            assert_eq!(rig.app.active_remove_slug.as_deref(), Some("fixture-game"));
            tick_until(&mut rig.app, |app| app.remove_job.is_none());
            assert_eq!(rig.app.active_remove_slug, None);
            let done: Vec<_> = finished_posts(&picker)
                .into_iter()
                .filter(|note| note.id == NOTIFICATION_REMOVE)
                .collect();
            if focused {
                assert!(done.is_empty(), "the result is on the screen already");
                assert!(cancelled(&picker, NOTIFICATION_REMOVE));
            } else {
                assert_eq!(done.len(), 1);
                assert_eq!(done[0].title, "Removal complete");
                assert!(rig.app.pending_clear_remove_on_launcher);
                rig.app.on_focus(true);
                assert!(cancelled(&picker, NOTIFICATION_REMOVE));
                assert!(!rig.app.pending_clear_remove_on_launcher);
            }
        }
    }

    #[test]
    fn removing_the_game_a_notification_is_about_takes_the_notification_away() {
        let dest = Dest::new();
        let picker = folder_picker("Fixture Game", files());
        let mut rig = disk_rig(&dest, picker.clone());
        add_folder(&mut rig);
        assert_eq!(
            rig.app.notification_import_slug.as_deref(),
            Some("fixture-game")
        );
        rig.app
            .finish_removal("Fixture Game", "fixture-game", Ok(()));
        assert_eq!(rig.app.notification_import_slug, None);
        assert!(cancelled(&picker, NOTIFICATION_IMPORT));
        assert!(new_slugs(&rig).is_empty());
    }

    #[test]
    fn extracting_a_zip_in_place_keeps_its_slug_and_its_new_mark() {
        for was_new in [true, false] {
            let dest = Dest::new();
            let games = dest.0.join("Games");
            std::fs::create_dir_all(&games).unwrap();
            let bytes = wolf_host::sideload::test_support::zip(&[
                (b"Fixture Game/Data/BasicData/Game.dat", &game_dat(), true),
                (b"Fixture Game/Data/MapData/a.mps", b"map", false),
            ]);
            let archive = games.join("Fixture Game.zip");
            std::fs::write(&archive, &bytes).unwrap();
            let picker = Arc::new(FakePicker {
                free: Some(u64::MAX),
                ..FakePicker::answering_zip(picked(PickedKind::File, "Fixture Game.zip"), &bytes)
            });
            let mut rig = disk_rig(&dest, picker);
            rig.app.refresh_games();
            assert_eq!(installed(&rig.app), [("fixture-game".to_owned(), false)]);
            if was_new {
                rig.app.library_state().unwrap().mark_new("fixture-game");
            }

            rig.app.extract_game(0);
            assert!(rig.app.import.is_some(), "the zip is being unpacked");
            tick_until(&mut rig.app, |app| app.import.is_none());

            assert!(games.join("fixture-game/Data/BasicData/Game.dat").is_file());
            assert!(archive.is_file(), "the zip stays until the player says so");
            // The folder takes the zip's place: one card, the same slug.
            assert_eq!(installed(&rig.app), [("fixture-game".to_owned(), false)]);
            assert_eq!(new_slugs(&rig).len(), usize::from(was_new));
            let scene = rig.app.scene().unwrap();
            assert!(scene.has_dialog(), "the question about the zip is up");
            tap_spot(&mut rig.app, LauncherSpot::DeleteArchive);
            tick(&mut rig.app);
            assert!(!archive.exists(), "the zip is deleted");
            assert_eq!(installed(&rig.app), [("fixture-game".to_owned(), false)]);
        }
    }

    #[test]
    fn a_copy_of_a_game_is_asked_about_and_keep_both_replace_and_cancel_answer_it() {
        // The same files under another name: an exact copy.
        let copy = || {
            folder_picker("Renamed Copy", {
                files()
                    .into_iter()
                    .map(|(name, bytes)| (name.replace("Fixture Game", "Renamed Copy"), bytes))
                    .collect()
            })
        };
        let dest = Dest::new();
        let mut rig = disk_rig(&dest, folder_picker("Fixture Game", files()));
        add_folder(&mut rig);
        assert_eq!(new_slugs(&rig), ["fixture-game"]);
        let games = dest.0.join("Games");

        // The copy is asked about; nothing was written.
        let picker = copy();
        rig.app.set_picker(picker);
        rig.app.window_focused = true;
        add_folder(&mut rig);
        let asked = rig
            .app
            .pending_duplicate
            .as_ref()
            .expect("the player is asked");
        assert_eq!(asked.found.existing_slug, "fixture-game");
        assert_eq!(asked.found.kind, wolf_host::importer::DuplicateKind::Exact);
        assert!(rig.app.scene().unwrap().has_dialog());
        assert_eq!(std::fs::read_dir(&games).unwrap().count(), 1);

        // Cancel adds nothing.
        rig.app.answer_duplicate(LauncherEvent::DuplicateCancel);
        assert!(rig.app.pending_duplicate.is_none());
        assert_eq!(std::fs::read_dir(&games).unwrap().count(), 1);

        // Keep both adds the copy beside it.
        rig.app.set_picker(copy());
        add_folder(&mut rig);
        rig.app.answer_duplicate(LauncherEvent::DuplicateKeepBoth);
        tick_until(&mut rig.app, |app| app.import.is_none());
        assert_eq!(std::fs::read_dir(&games).unwrap().count(), 2);
    }

    #[test]
    fn replacing_a_game_keeps_the_marks_it_had() {
        let dest = Dest::new();
        let mut rig = disk_rig(&dest, folder_picker("Fixture Game", build(5)));
        add_folder(&mut rig);
        rig.app.library_state().unwrap().clear_new("fixture-game");
        let games = dest.0.join("Games");

        rig.app.set_picker(folder_picker("Fixture Game v2", {
            build(9)
                .into_iter()
                .map(|(name, bytes)| (name.replace("Fixture Game", "Fixture Game v2"), bytes))
                .collect()
        }));
        add_folder(&mut rig);
        let asked = rig
            .app
            .pending_duplicate
            .as_ref()
            .expect("the same title is asked about");
        assert_eq!(
            asked.found.kind,
            wolf_host::importer::DuplicateKind::SameTitle
        );
        rig.app.answer_duplicate(LauncherEvent::DuplicateReplace);
        tick_until(&mut rig.app, |app| app.import.is_none());

        let mut names: Vec<String> = std::fs::read_dir(&games)
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(
            names,
            ["fixture-game"],
            "replaced in place, nothing left over"
        );
        let database = games.join("fixture-game/Data/BasicData/DataBase.dat");
        assert_eq!(std::fs::metadata(database).unwrap().len(), 9);
        assert!(new_slugs(&rig).is_empty(), "an update is not a new game");
    }

    #[test]
    fn while_a_task_runs_the_library_stays_usable_but_starting_and_removing_wait() {
        let dest = Dest::new();
        let (mut rig, _archive, picker) = hand_placed_archive_rig(&dest);
        rig.app.refresh_games();
        picker.hold.store(true, Ordering::Relaxed);
        tap_card(&mut rig.app, 0);
        tap_spot(&mut rig.app, LauncherSpot::Play);
        tick(&mut rig.app);
        assert!(rig.app.import.is_some());

        for event in [
            LauncherEvent::Launch(0),
            LauncherEvent::Remove(0),
            LauncherEvent::InstallGame(0),
            LauncherEvent::ExtractGame(0),
        ] {
            assert!(rig.app.refuse_while_busy(event), "{event:?} waits");
        }
        assert!(
            rig.app
                .scene()
                .unwrap()
                .message()
                .is_some_and(|text| text.contains("Wait for the current task")),
        );
        // Looking around is not held up.
        for event in [
            LauncherEvent::ToggleFavorite(0),
            LauncherEvent::CancelImport,
        ] {
            assert!(!rig.app.refuse_while_busy(event), "{event:?} runs");
        }
        rig.app.import.as_ref().unwrap().cancel();
        picker.hold.store(false, Ordering::Relaxed);
        tick_until(&mut rig.app, |app| app.import.is_none());
    }

    #[test]
    fn a_game_being_removed_cannot_be_starred() {
        let mut rig = rig(3, None, None);
        rig.app.active_remove_slug = Some("game-2".to_owned());
        assert!(rig.app.refuse_while_busy(LauncherEvent::ToggleFavorite(2)));
        assert!(!rig.app.refuse_while_busy(LauncherEvent::ToggleFavorite(0)));
    }
}

/// The window pixel in the middle of `bounds`.
fn middle_of(bounds: wolf_render::overlay::HudBounds) -> (f64, f64) {
    let half = |size: u32| i32::try_from(size / 2).unwrap_or(0);
    (
        f64::from(bounds.x + half(bounds.width)),
        f64::from(bounds.y + half(bounds.height)),
    )
}

/// Where the quick bar island's handle is.
fn quick_handle(app: &MobileApp) -> (f64, f64) {
    middle_of(app.session.quick_bar_layout(W, H).handle)
}

/// Where `button` of the open quick bar island is.
fn quick_button(app: &MobileApp, button: wolf_host_ui::QuickButton) -> (f64, f64) {
    let layout = app.session.quick_bar_layout(W, H);
    let (_, at) = layout
        .buttons
        .iter()
        .find(|(shown, _)| *shown == button)
        .unwrap_or_else(|| panic!("{button:?} is on the strip"));
    middle_of(*at)
}

/// A game whose strip is open.
fn with_quick_strip() -> MobileApp {
    let mut app = rendered();
    let handle = quick_handle(&app);
    app.on_touch(40, TouchPhase::Started, handle.0, handle.1);
    app.on_touch(40, TouchPhase::Ended, handle.0, handle.1);
    app
}

#[test]
fn the_quick_actions_strip_is_on_by_default_beside_the_on_screen_gamepad() {
    let app = rendered();
    let settings = app.session.settings();
    assert_eq!(settings.pad_layout, wolf_host::PadLayout::Classic);
    assert!(settings.quick_bar);
    assert!(app.session.quick_bar_shown());
}

#[test]
fn a_tap_on_the_quick_handle_opens_the_strip_and_never_reaches_the_game() {
    let mut app = rendered();
    assert!(app.session.quick_bar_shown(), "a game shows the island");
    assert!(!app.session.quick_bar().is_expanded());
    let handle = quick_handle(&app);
    app.on_touch(1, TouchPhase::Started, handle.0, handle.1);
    assert!(app.game_fingers.is_empty(), "the game saw no finger land");
    tick(&mut app);
    assert!(!app.host().input.mouse.left, "and no click");
    app.on_touch(1, TouchPhase::Ended, handle.0, handle.1);
    assert!(app.session.quick_bar().is_expanded());
    assert!(app.pointer.take_tap().is_none(), "nor its lift");
    // A second tap, on the handle where it is now, closes it.
    let handle = quick_handle(&app);
    app.on_touch(2, TouchPhase::Started, handle.0, handle.1);
    app.on_touch(2, TouchPhase::Ended, handle.0, handle.1);
    assert!(!app.session.quick_bar().is_expanded());
}

#[test]
fn the_quick_set_button_opens_the_settings_drawer() {
    let mut app = with_quick_strip();
    let set = quick_button(&app, wolf_host_ui::QuickButton::Settings);
    app.on_touch(2, TouchPhase::Started, set.0, set.1);
    assert!(!app.session.is_open(), "it acts on the lift");
    app.on_touch(2, TouchPhase::Ended, set.0, set.1);
    assert!(app.session.is_open());
    assert!(
        !app.session.quick_bar_shown(),
        "the drawer covers the island"
    );
    assert!(!app.session.quick_bar().is_expanded());
}

#[test]
fn the_quick_ff_button_latches_fast_forward() {
    let mut app = with_quick_strip();
    app.session.replace_settings(PlayerSettings {
        fast_forward_speed: 3,
        ..PlayerSettings::default()
    });
    let ff = quick_button(&app, wolf_host_ui::QuickButton::FastForward);
    app.on_touch(2, TouchPhase::Started, ff.0, ff.1);
    app.on_touch(2, TouchPhase::Ended, ff.0, ff.1);
    assert!(app.session.settings().fast_forward_latch);
    let before = app.host().tick_count;
    tick(&mut app);
    assert_eq!(app.host().tick_count - before, 3);
    app.on_touch(3, TouchPhase::Started, ff.0, ff.1);
    app.on_touch(3, TouchPhase::Ended, ff.0, ff.1);
    assert!(!app.session.settings().fast_forward_latch);
}

#[test]
fn holding_the_quick_ctrl_and_sub_buttons_holds_their_keys_until_the_lift() {
    use wolf_core::QuickKey;
    let mut app = with_quick_strip();
    let ctrl = quick_button(&app, wolf_host_ui::QuickButton::Key(QuickKey::Ctrl));
    let sub = quick_button(&app, wolf_host_ui::QuickButton::Key(QuickKey::Sub));
    app.on_touch(2, TouchPhase::Started, ctrl.0, ctrl.1);
    assert!(app.input().keys.is_held(wolf_core::key_input::DIK_LCONTROL));
    app.on_touch(3, TouchPhase::Started, sub.0, sub.1);
    let input = app.input();
    assert!(input.sub && input.keys.is_held(wolf_core::key_input::DIK_LSHIFT));
    assert!(
        input.keys.is_held(wolf_core::key_input::DIK_LCONTROL),
        "both at once"
    );
    tick(&mut app);
    assert!(app.host().input.sub, "the game reads them on its tick");
    // A finger sliding off its button still holds it, and the game never sees it move.
    app.on_touch(2, TouchPhase::Moved, ctrl.0 - 400.0, ctrl.1 + 100.0);
    assert!(app.game_fingers.is_empty());
    assert!(app.input().keys.is_held(wolf_core::key_input::DIK_LCONTROL));
    app.on_touch(2, TouchPhase::Ended, ctrl.0 - 400.0, ctrl.1 + 100.0);
    assert!(!app.input().keys.is_held(wolf_core::key_input::DIK_LCONTROL));
    app.on_touch(3, TouchPhase::Cancelled, sub.0, sub.1);
    assert_eq!(app.input(), InputSnapshot::default());
}

#[test]
fn a_key_the_game_was_found_to_read_gets_a_quick_button() {
    use wolf_core::QuickKey;
    /// `DIK_A`.
    const A: u8 = 0x1E;
    let mut app = rendered();
    let mut found = wolf_core::KeyRequirements::NONE;
    found.extra_keys.set(A, true);
    app.begin_controls("game", Some(found), None);
    assert_eq!(app.session.quick_bar().game_keys(), [QuickKey::Keyboard(A)]);
    let handle = quick_handle(&app);
    app.on_touch(1, TouchPhase::Started, handle.0, handle.1);
    app.on_touch(1, TouchPhase::Ended, handle.0, handle.1);
    let key = quick_button(&app, wolf_host_ui::QuickButton::Key(QuickKey::Keyboard(A)));
    app.on_touch(2, TouchPhase::Started, key.0, key.1);
    assert!(app.input().keys.is_held(A));
    app.on_touch(2, TouchPhase::Ended, key.0, key.1);
    assert!(!app.input().keys.is_held(A));
    // A game not scanned yet offers only the island's own buttons.
    app.begin_controls("other", None, None);
    assert!(app.session.quick_bar().game_keys().is_empty());
}

#[test]
fn the_pill_hides_for_the_input_box_and_lets_go_when_the_focus_goes() {
    use wolf_core::QuickKey;
    let mut app = with_quick_strip();
    let ctrl = quick_button(&app, wolf_host_ui::QuickButton::Key(QuickKey::Ctrl));
    app.on_touch(2, TouchPhase::Started, ctrl.0, ctrl.1);
    app.on_focus(false);
    assert!(!app.input().keys.is_held(wolf_core::key_input::DIK_LCONTROL));
    app.on_focus(true);

    // A tick that opened the input box hides the island, and one that closed it shows it again.
    open_input_box(&mut app, true);
    assert_eq!(app.follow_text_entry(false), Some(true));
    assert!(
        !app.session.quick_bar_shown(),
        "the input box has the touches"
    );
    let handle = quick_handle(&app);
    app.on_touch(5, TouchPhase::Started, handle.0, handle.1);
    assert!(
        app.quick_fingers.is_empty(),
        "the island takes no finger meanwhile"
    );
    app.on_touch(5, TouchPhase::Ended, handle.0, handle.1);
    app.host.text_entry = None;
    assert_eq!(app.follow_text_entry(true), Some(false));
    assert!(app.session.quick_bar_shown(), "and gives them back");
}

#[derive(Debug, Default)]
struct RecordedSpeech(std::cell::RefCell<Vec<String>>);

impl wolf_host::SpeechEngine for RecordedSpeech {
    fn speak(&self, request: &wolf_core::SpeechRequest<'_>) -> bool {
        self.0.borrow_mut().push(request.text.to_owned());
        true
    }

    fn cancel(&self) {
        self.0.borrow_mut().push("cancel".to_owned());
    }
}

#[test]
fn the_game_speaks_with_the_apps_voice_until_the_app_is_left() {
    let mut app = app();
    let voice = Rc::new(RecordedSpeech::default());
    app.set_speech_engine(Rc::clone(&voice) as Rc<dyn wolf_host::SpeechEngine>);
    let request = wolf_core::SpeechRequest {
        text: "hello",
        voice: None,
        speed: None,
        volume: None,
        absolute: false,
    };
    assert!(app.host.events.world.strings.speak(&request));
    app.suspend();
    assert_eq!(*voice.0.borrow(), ["hello", "cancel"]);
}

/// Custom controls of a game: its `<slug>.controls.toml`, the controller buttons it rebinds and
/// the Gamepad Remapping list of the settings modal.
mod custom_controls {
    use super::*;
    use crate::hardware_keys::pad;
    use pretty_assertions::assert_eq;
    use wolf_host::custom_controls::{
        ButtonBehavior, ControlTarget, CustomControlsProfile, GamepadBinding, load_profile,
        save_profile,
    };

    fn button(code: u32) -> Key {
        Key::Unidentified(NativeKey::Android(code))
    }

    /// Scrolls the Controls tab to the first line of the gamepad list and presses its Bind button.
    fn tap_first_gamepad_bind(app: &mut MobileApp) {
        tap_scrolled(app, wolf_host_ui::ModalSpot::Gamepad(0, 0));
    }

    /// Scrolls the Controls tab to the list's "+ Add Key" button and presses it.
    fn tap_add_key(app: &mut MobileApp) {
        tap_scrolled(app, wolf_host_ui::ModalSpot::GamepadAddKey);
    }

    /// Scrolls the Controls tab until `spot` is on the screen and presses it.
    fn tap_scrolled(app: &mut MobileApp, spot: wolf_host_ui::ModalSpot) {
        scroll_to(app, spot);
        tap_modal(app, spot);
    }

    fn press_release(app: &mut MobileApp, key: &Key) {
        app.on_key(key, None, ElementState::Pressed, false);
        app.on_key(key, None, ElementState::Released, false);
    }

    fn controls_file(games: &Dest) -> std::path::PathBuf {
        games.0.join("GameSettings/game-0.controls.toml")
    }

    fn write_profile(games: &Dest, binding: GamepadBinding) {
        let file = controls_file(games);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let mut profile = CustomControlsProfile::new();
        profile.gamepad = vec![binding];
        save_profile(&file, &profile).unwrap();
    }

    #[test]
    fn a_games_controls_file_binds_its_buttons_while_it_runs_and_not_after() {
        let (home, games) = (Dest::new(), Dest::new());
        let mut rig = settings_rig(None, &home, &games);
        write_profile(&games, GamepadBinding::new(pad::X, ControlTarget::Cancel));
        rig.app.start_game(0);
        assert!(!rig.app.is_launcher());
        rig.app
            .on_key(&button(pad::X), None, ElementState::Pressed, false);
        assert!(rig.app.input().cancel, "X is the cancel key now");
        rig.app
            .on_key(&button(pad::X), None, ElementState::Released, false);
        assert!(!rig.app.input().cancel);
        // The list of the settings modal holds the binding.
        assert_eq!(
            rig.app.session.gamepad_bindings(),
            [GamepadBinding::new(pad::X, ControlTarget::Cancel)]
        );
        // Back on the library nothing is bound or listed.
        rig.app.show_library();
        assert!(rig.app.session.gamepad_bindings().is_empty());
        assert!(!rig.app.hardware_keys.any());
    }

    #[test]
    fn the_tap_to_walk_preset_walks_by_tapping_with_the_setting_off() {
        let (home, games) = (Dest::new(), Dest::new());
        let mut rig = settings_rig(None, &home, &games);
        let file = controls_file(&games);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(games.0.join("GameSettings/game-0.ini"), "tap_to_walk=0\n").unwrap();
        let mut profile = CustomControlsProfile::new();
        profile.preset = wolf_host::custom_controls::TouchPreset::TapToWalk;
        save_profile(&file, &profile).unwrap();
        rig.app.start_game(0);
        assert!(!rig.app.player_settings().tap_to_walk);
        assert!(rig.app.host.tap_to_walk);
        assert!(!rig.app.tracker.shows_dpad());
    }

    #[test]
    fn a_game_without_a_controls_file_keeps_the_usual_buttons() {
        let (home, games) = (Dest::new(), Dest::new());
        let mut rig = settings_rig(None, &home, &games);
        rig.app.start_game(0);
        rig.app
            .on_key(&button(pad::X), None, ElementState::Pressed, false);
        assert!(!rig.app.input().cancel);
        assert!(rig.app.session.gamepad_bindings().is_empty());
    }

    #[test]
    fn a_button_bound_to_the_settings_opens_and_closes_them() {
        let (home, games) = (Dest::new(), Dest::new());
        let mut rig = settings_rig(None, &home, &games);
        write_profile(&games, GamepadBinding::new(pad::Y, ControlTarget::Settings));
        rig.app.start_game(0);
        press_release(&mut rig.app, &button(pad::Y));
        assert!(rig.app.session.is_open());
    }

    #[test]
    fn a_toggle_binding_latches_and_the_library_lets_it_go() {
        let (home, games) = (Dest::new(), Dest::new());
        let mut rig = settings_rig(None, &home, &games);
        write_profile(
            &games,
            GamepadBinding {
                code: pad::L1,
                target: ControlTarget::Dash,
                behavior: ButtonBehavior::Toggle,
            },
        );
        rig.app.start_game(0);
        press_release(&mut rig.app, &button(pad::L1));
        assert!(
            rig.app.input().sub,
            "the toggle stays down after the release"
        );
        // Opening the settings lets go of everything.
        tap_gear_of(&mut rig.app);
        assert!(rig.app.session.is_open());
        assert!(!rig.app.hardware_keys.any());
    }

    #[test]
    fn the_next_controller_button_binds_the_waiting_line_and_is_kept() {
        let (home, games) = (Dest::new(), Dest::new());
        let mut rig = settings_rig(None, &home, &games);
        rig.app.start_game(0);
        tap_gear_of(&mut rig.app);
        assert!(rig.app.session.is_open());
        tap_first_gamepad_bind(&mut rig.app);
        assert!(rig.app.session.is_capturing_gamepad());
        // Start is not remappable: the line keeps waiting and the modal stays open.
        press_release(&mut rig.app, &button(pad::START));
        assert!(rig.app.session.is_capturing_gamepad());
        assert!(rig.app.session.is_open());
        // Any other key is the list's, not the game's.
        press_release(&mut rig.app, &Key::Named(NamedKey::ArrowUp));
        assert!(rig.app.session.is_capturing_gamepad());
        press_release(&mut rig.app, &button(pad::X));
        assert!(!rig.app.session.is_capturing_gamepad());
        let bound = rig.app.session.gamepad_bindings().to_vec();
        assert_eq!(bound.len(), 1);
        assert_eq!(bound[0].code, pad::X);
        // Applied at once, and kept beside the game's settings.
        let kept = load_profile(&controls_file(&games)).expect("controls file written");
        assert_eq!(kept.gamepad, bound);
        assert_eq!(rig.app.hardware_keys.snapshot(), InputSnapshot::default());
        tap_modal(&mut rig.app, wolf_host_ui::ModalSpot::Close);
        rig.app
            .on_key(&button(pad::X), None, ElementState::Pressed, false);
        assert!(rig.app.hardware_keys.any(), "X is bound now");
    }

    #[test]
    fn back_gives_up_the_wait_for_a_button_and_binds_nothing() {
        let (home, games) = (Dest::new(), Dest::new());
        let mut rig = settings_rig(None, &home, &games);
        rig.app.start_game(0);
        tap_gear_of(&mut rig.app);
        tap_first_gamepad_bind(&mut rig.app);
        assert!(rig.app.session.is_capturing_gamepad());
        press_release(&mut rig.app, &Key::Named(NamedKey::BrowserBack));
        assert!(!rig.app.session.is_capturing_gamepad());
        assert!(rig.app.session.is_open(), "Back only ended the wait");
        assert!(rig.app.session.gamepad_bindings().is_empty());
        assert!(!controls_file(&games).exists());
    }

    #[test]
    fn add_key_opens_a_picker_that_a_physical_key_answers_and_binds_the_next_button() {
        let (home, games) = (Dest::new(), Dest::new());
        let mut rig = settings_rig(None, &home, &games);
        rig.app.start_game(0);
        tap_gear_of(&mut rig.app);
        tap_add_key(&mut rig.app);
        assert!(rig.app.session.is_picking_gamepad_key());
        assert!(!rig.app.session.is_capturing_gamepad());
        // A physical key is the key picked: its line waits for a controller button.
        press_release(&mut rig.app, &Key::Character("m".into()));
        assert!(!rig.app.session.is_picking_gamepad_key());
        assert!(rig.app.session.is_capturing_gamepad());
        press_release(&mut rig.app, &button(pad::X));
        assert!(!rig.app.session.is_capturing_gamepad());
        let bound = rig.app.session.gamepad_bindings().to_vec();
        assert_eq!(
            bound,
            vec![GamepadBinding::new(pad::X, ControlTarget::Dik(0x32))]
        );
        let kept = load_profile(&controls_file(&games)).expect("controls file written");
        assert_eq!(kept.gamepad, bound);
    }

    /// Taps below "+ Add Key" until the picker's box, the first thing there, takes the keyboard.
    fn tap_query_box(app: &mut MobileApp) {
        let (x, button) = modal_spot(app, wolf_host_ui::ModalSpot::GamepadAddKey);
        // From under the button itself.
        let mut y = button + 40.0;
        while !app.session.is_typing_gamepad_query() {
            y += 8.0;
            assert!(y < button + 300.0, "no box under the button");
            tap_at(app, (x, y));
        }
    }

    #[test]
    fn the_key_picker_of_the_settings_raises_the_keyboard_only_for_its_box() {
        let (home, games) = (Dest::new(), Dest::new());
        let mut rig = settings_rig(None, &home, &games);
        rig.app.start_game(0);
        tap_gear_of(&mut rig.app);
        rig.app.keyboard_change();
        tap_add_key(&mut rig.app);
        assert_eq!(rig.app.keyboard_change(), None);
        tap_query_box(&mut rig.app);
        assert_eq!(rig.app.keyboard_change(), Some(true));
        // The back gesture may have hidden it unseen: another tap asks again.
        tap_query_box(&mut rig.app);
        let again = modal_spot(&mut rig.app, wolf_host_ui::ModalSpot::GamepadAddKey);
        assert_eq!(rig.app.keyboard_change(), None, "nothing was tapped");
        press_release(&mut rig.app, &Key::Character("m".into()));
        assert!(
            rig.app.session.gamepad_picker_has_query(),
            "typed, not picked"
        );
        press_release(&mut rig.app, &Key::Named(NamedKey::Backspace));
        press_release(
            &mut rig.app,
            &Key::Character(
                "
"
                .into(),
            ),
        );
        assert_eq!(rig.app.keyboard_change(), Some(false), "Done hides it");
        assert!(rig.app.session.is_picking_gamepad_key());
        tap_query_box(&mut rig.app);
        assert_eq!(rig.app.keyboard_change(), Some(true));
        // A tap beside the box hides it.
        tap_at(&mut rig.app, (again.0, again.1 - 60.0));
        assert_eq!(rig.app.keyboard_change(), Some(false));
    }

    #[test]
    fn typed_text_narrows_the_picker_and_done_picks_the_first_match() {
        let (home, games) = (Dest::new(), Dest::new());
        let mut rig = settings_rig(None, &home, &games);
        rig.app.start_game(0);
        tap_gear_of(&mut rig.app);
        tap_add_key(&mut rig.app);
        rig.app.on_ime_commit("p7".to_owned());
        assert!(rig.app.session.is_picking_gamepad_key(), "no newline yet");
        rig.app.on_ime_commit("\n".to_owned());
        assert!(!rig.app.session.is_picking_gamepad_key());
        assert!(rig.app.session.is_capturing_gamepad());
        press_release(&mut rig.app, &button(pad::Y));
        assert_eq!(
            rig.app.session.gamepad_bindings(),
            [GamepadBinding::new(pad::Y, ControlTarget::Pad(7))]
        );
    }

    #[test]
    fn enter_and_backspace_edit_the_query_of_the_picker_once_one_is_typed() {
        let (home, games) = (Dest::new(), Dest::new());
        let mut rig = settings_rig(None, &home, &games);
        rig.app.start_game(0);
        tap_gear_of(&mut rig.app);
        tap_add_key(&mut rig.app);
        rig.app.on_ime_commit("zz".to_owned());
        press_release(&mut rig.app, &Key::Named(NamedKey::Backspace));
        press_release(&mut rig.app, &Key::Named(NamedKey::Backspace));
        assert!(
            rig.app.session.is_picking_gamepad_key(),
            "Backspace only edited"
        );
        // With no query Enter is the key: the Enter key is picked.
        press_release(&mut rig.app, &Key::Named(NamedKey::Enter));
        assert!(rig.app.session.is_capturing_gamepad());
        press_release(&mut rig.app, &button(pad::X));
        assert_eq!(
            rig.app.session.gamepad_bindings()[0].target,
            ControlTarget::Dik(0x1C)
        );
    }

    #[test]
    fn back_closes_the_picker_and_keeps_the_modal_open() {
        let (home, games) = (Dest::new(), Dest::new());
        let mut rig = settings_rig(None, &home, &games);
        rig.app.start_game(0);
        tap_gear_of(&mut rig.app);
        tap_add_key(&mut rig.app);
        press_release(&mut rig.app, &Key::Named(NamedKey::Escape));
        assert!(!rig.app.session.is_picking_gamepad_key());
        assert!(!rig.app.session.is_capturing_gamepad());
        assert!(rig.app.session.is_open());
        assert!(rig.app.session.gamepad_bindings().is_empty());
    }

    #[test]
    fn the_library_game_settings_edit_the_same_controls_file() {
        let (home, games) = (Dest::new(), Dest::new());
        let mut rig = settings_rig(None, &home, &games);
        write_profile(&games, GamepadBinding::new(pad::X, ControlTarget::Cancel));
        open_game_settings(&mut rig.app);
        assert_eq!(rig.app.session.gamepad_bindings().len(), 1);
        tap_modal(&mut rig.app, wolf_host_ui::ModalSpot::Close);
        // The system settings carry no list.
        open_settings(&mut rig.app);
        assert!(rig.app.session.gamepad_bindings().is_empty());
    }
}

#[test]
fn a_vblank_paced_presenter_is_asked_for_the_next_frame_at_once() {
    let now = Instant::now();
    assert_eq!(
        next_motion_frame(true, Some(now), now),
        NextFrame {
            redraw: true,
            wake: None
        }
    );
}

#[test]
fn an_unpaced_presenter_draws_at_most_every_display_interval() {
    let last = Instant::now();
    let due = last + UNPACED_FRAME_INTERVAL;
    // Too soon after the last frame: wait for it to be due.
    assert_eq!(
        next_motion_frame(false, Some(last), last + Duration::from_millis(3)),
        NextFrame {
            redraw: false,
            wake: Some(due)
        }
    );
    // Due, and on the first frame: draw, and wake for the following one.
    for (last_render, now) in [(Some(last), due), (None, last)] {
        assert_eq!(
            next_motion_frame(false, last_render, now),
            NextFrame {
                redraw: true,
                wake: Some(now + UNPACED_FRAME_INTERVAL)
            }
        );
    }
}

#[test]
fn the_players_motion_settings_reach_the_host() {
    let mut app = app();
    for (interpolate, subpixel, smoothing) in [
        (false, false, CameraSmoothing::Smooth),
        (true, true, CameraSmoothing::Off),
    ] {
        let mut settings = app.session.settings().clone();
        settings.frame_interpolation = interpolate;
        settings.subpixel_scrolling = subpixel;
        settings.camera_smoothing = smoothing;
        app.session.replace_settings(settings);
        app.apply_settings();
        assert_eq!(app.host.frame_interpolation, interpolate);
        assert_eq!(app.host.subpixel_scrolling, subpixel);
        assert_eq!(app.host.camera_smoothing, smoothing);
    }
}

#[test]
fn a_still_game_asks_for_no_frame_between_ticks_and_keeps_no_frame_time() {
    let mut app = rendered();
    assert!(!app.draws_between_ticks(), "nothing moves");
    assert!(app.draw_game_frame());
    assert!(app.last_render.is_some());
    app.open_game_drawer();
    assert!(app.draw_game_frame());
    assert_eq!(app.last_render, None, "the pause is not a frame interval");
    assert!(!app.draws_between_ticks());
}

#[test]
fn an_earlier_copy_of_a_save_is_restored_after_asking() {
    use wolf_core::SaveFiles;
    let mut rig = PatchRig::new();
    let saves = saves_of(&rig).save_dir("fixture-game").unwrap();
    {
        let game = wolf_host::DiskGameFolder::new(&saves).keeping_history(
            wolf_host::save_history::SaveHistory::of_saves_folder(&saves),
        );
        assert!(game.write("Save/SaveData01.sav", b"first"));
        assert!(game.write("Save/SaveData01.sav", b"second"));
    }
    rig.open_saves();
    assert_eq!(rig.scene().saves_view().copies.len(), 1);
    tap_spot(&mut rig.app, LauncherSpot::RestoreCopy(0));
    assert_eq!(
        rig.read_save("SaveData01.sav").unwrap(),
        b"second",
        "asked first"
    );
    tap_spot(&mut rig.app, LauncherSpot::ConfirmRestoreCopy);
    assert_eq!(rig.read_save("SaveData01.sav").unwrap(), b"first");
    assert_eq!(rig.scene().saves_view().copies.len(), 2);
}

#[test]
fn a_panel_opened_without_a_change_is_drawn_with_the_time_of_now() {
    let mut app = app();
    assert_eq!(app.session.moment_time(), (0, 0), "nothing has told it yet");
    // As the quick bar opens it: no setting is touched.
    assert!(app.session.open_panel(PlayPanelKind::Messages));
    app.redraw_game();
    assert!(app.session.moment_time().0 > 0);
}

#[test]
fn a_change_of_language_is_read_while_the_app_runs() {
    // Undeclared, Android restarts the activity for it instead, and nothing changes.
    let manifest = include_str!("../../Cargo.toml");
    let declared = manifest
        .lines()
        .find(|line| line.starts_with("config_changes"))
        .expect("the activity's config_changes");
    for kind in ["locale", "layoutDirection"] {
        assert!(
            declared.split(['"', '|']).any(|named| named == kind),
            "{kind}"
        );
    }

    let mut app = app();
    let reads = std::rc::Rc::new(std::cell::Cell::new(0));
    let counted = reads.clone();
    app.set_locale(move || counted.set(counted.get() + 1));
    app.on_configuration_changed();
    assert_eq!(reads.get(), 1);
    assert!(app.overlay_dirty);
}

#[test]
fn a_controller_opens_the_panels_and_back_closes_them() {
    let pad_key = |code| Key::Unidentified(NativeKey::Android(code));
    let mut app = app();
    app.on_key(&pad_key(pad::SELECT), None, ElementState::Pressed, false);
    assert_eq!(app.session.panel(), Some(PlayPanelKind::Messages));
    app.on_key(&pad_key(pad::SELECT), None, ElementState::Released, false);
    app.on_key(&back(), None, ElementState::Pressed, false);
    assert_eq!(app.session.panel(), None);
    assert!(!app.session.is_open(), "Back opens no settings behind it");

    // B closes it and is still down: its repeats are not the game's cancel.
    app.on_key(&pad_key(pad::SELECT), None, ElementState::Pressed, false);
    app.on_key(&pad_key(pad::B), None, ElementState::Pressed, false);
    assert_eq!(app.session.panel(), None);
    app.on_key(&pad_key(pad::B), None, ElementState::Pressed, true);
    assert!(!app.hardware_keys.snapshot().cancel);

    // This game keeps no moments: the right stick's button stays the game's.
    app.on_key(&pad_key(pad::THUMBR), None, ElementState::Pressed, false);
    assert_eq!(app.session.panel(), None);
    assert_eq!(
        app.hardware_keys.snapshot().pad_buttons & (1 << 11),
        1 << 11
    );
}
