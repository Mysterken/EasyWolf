use super::*;
use pretty_assertions::assert_eq;
use wolf_core::RecordingAudio;
use wolf_render::Color;
use wolf_render::overlay::HudCorner;

use crate::settings_overlay::SettingsTab;
use wolf_host::settings::{CameraSmoothing, HudMode, TapDashMode};

fn session() -> SettingsSession {
    SettingsSession::new(PlayerSettings::default())
}

fn open_on_audio(session: &mut SettingsSession) {
    session.overlay.open(SettingsTab::Audio);
}

fn host() -> EngineHost {
    EngineHost::new(wolf_host::AssetLoader::load_from(None))
}

/// A face with a glyph for every printable ASCII character.
fn ascii_face() -> Arc<wolf_render::FontFace> {
    use wolf_render::test_font::{TestGlyph, synthetic_font_with};
    let glyphs: Vec<TestGlyph> = (' '..='~')
        .map(|c| TestGlyph {
            c,
            advance: 600,
            bottom: 0,
        })
        .collect();
    let bytes = synthetic_font_with("Ascii", &glyphs, 800);
    Arc::new(wolf_render::FontFace::from_vec(bytes, 0).unwrap())
}

/// The window of a pointer test, and a layer drawn once so the Slint modal has its size.
const WINDOW: (u32, u32) = (1280, 720);

/// Opens the modal's frame for `session` (it is sized and laid out by its first compose).
fn compose_once(session: &mut SettingsSession) {
    session.compose(WINDOW.0, WINDOW.1, &HudStats::default());
}

/// A tap on the widget `spot` of the open modal: press and release at the same place.
fn tap(session: &mut SettingsSession, spot: ModalSpot) {
    let (x, y) = session
        .slint
        .as_ref()
        .expect("the modal is open")
        .spot(spot);
    assert!(session.press(x, y, WINDOW.0, WINDOW.1));
    assert!(session.release(x, y, WINDOW.0, WINDOW.1));
}

#[test]
fn the_pill_is_slints_and_the_overlay_font_leaves_it_as_it_is() {
    let (w, h) = (960, 540);
    let stats = HudStats {
        fps: 60.0,
        ..HudStats::default()
    };
    let mut session = SettingsSession::new(PlayerSettings {
        hud_mode: HudMode::Standard,
        hud_corner: HudCorner::TopRight,
        ..PlayerSettings::default()
    });
    let pill = session.compose(w, h, &stats).pixels().to_vec();
    let drawn: Vec<usize> = (0..pill.len()).filter(|i| pill[*i].a != 0).collect();
    assert!(!drawn.is_empty(), "the island is drawn");
    // Only the capsule in the top right corner: nothing in the left half or the lower half.
    let (columns, rows): (Vec<usize>, Vec<usize>) = drawn
        .iter()
        .map(|i| (i % w as usize, i / w as usize))
        .unzip();
    assert!(*columns.iter().min().unwrap() > w as usize / 2);
    assert!(*rows.iter().max().unwrap() < h as usize / 4);
    // A translucent fill and some opaque text.
    assert!(pill.iter().any(|p| p.a != 0 && p.a < 255));

    // The overlay's font is for the console's text; the Slint pill is the same in either.
    session.set_font(Some(ascii_face()));
    assert!(session.font().is_some());
    assert_eq!(session.compose(w, h, &stats).pixels(), pill);
    session.set_font(None);
    assert_eq!(session.compose(w, h, &stats).pixels(), pill);
}

#[test]
fn the_pill_moves_with_its_corner_and_goes_when_switched_off() {
    let (w, h) = (960, 540);
    let stats = HudStats::default();
    let mut session = SettingsSession::new(PlayerSettings {
        hud_mode: HudMode::Minimal,
        hud_corner: HudCorner::TopLeft,
        ..PlayerSettings::default()
    });
    let top_left = session.compose(w, h, &stats).pixels().to_vec();
    assert!(top_left[(20 * w as usize) + 40].a != 0, "in the top left");
    session.settings.hud_corner = HudCorner::BottomRight;
    let bottom_right = session.compose(w, h, &stats).pixels().to_vec();
    assert!(
        top_left[(20 * w as usize) + 40].a != 0 && bottom_right[(20 * w as usize) + 40].a == 0,
        "the old corner is cleared"
    );
    assert!(
        bottom_right
            .iter()
            .rev()
            .take(w as usize * 40)
            .any(|p| p.a != 0)
    );
    session.settings.hud_mode = HudMode::Off;
    assert!(
        session
            .compose(w, h, &stats)
            .pixels()
            .iter()
            .all(|p| p.a == 0),
        "nothing of the island is left"
    );
}

#[test]
fn an_open_panel_is_slints_and_a_press_outside_its_card_closes_it() {
    let (w, h) = (1280, 720);
    let mut session = SettingsSession::new(PlayerSettings {
        developer_options: true,
        ..PlayerSettings::default()
    });
    let mut host = host();
    session.sync_host(&mut host, false);
    assert!(host.hud.is_external(), "the session draws the panel");
    host.hud.toggle(wolf_render::HudTab::Engine);
    let dimmed = session
        .compose_with_host(w, h, &HudStats::default(), Some(&host))
        .pixels()
        .to_vec();
    assert!(dimmed[0].a > 0, "the backdrop covers the game's corner");
    assert!(
        dimmed[(h as usize / 2) * w as usize + w as usize / 2].a > 200,
        "the card is nearly opaque"
    );
    // A press in the corner is the panel's; the next sync lets the Slint panel answer it.
    assert!(host.hud.handle_click(2, 2, w, h));
    assert!(host.hud.is_open(), "answered by the next tick");
    session.sync_host(&mut host, false);
    assert!(!host.hud.is_open());
    let cleared = session.compose_with_host(w, h, &HudStats::default(), Some(&host));
    assert!(cleared.pixels().iter().all(|p| p.a == 0));
}

#[test]
fn the_quick_tools_flip_the_developer_settings_only_while_it_is_unlocked() {
    let mut session = SettingsSession::new(PlayerSettings::default());
    session.toggle_tool(HudTool::NoClip);
    session.toggle_tool(HudTool::Collisions);
    assert!(!session.settings().no_clip, "locked: nothing");
    assert!(!session.settings().show_collision);
    assert!(!session.has_unsaved());

    session.settings.developer_options = true;
    let mut host = host();
    session.toggle_tool(HudTool::NoClip);
    session.toggle_tool(HudTool::Collisions);
    session.toggle_tool(HudTool::EventIds);
    assert!(session.no_clip());
    assert!(session.has_unsaved(), "an edit to save");
    session.sync_host(&mut host, false);
    assert!(host.events.world.no_clip);
    assert!(host.debug_options().show_collision && host.debug_options().show_event_ids);
    session.toggle_tool(HudTool::NoClip);
    session.sync_host(&mut host, false);
    assert!(!host.events.world.no_clip);
}

#[test]
fn the_panels_stepper_speeds_the_game_up_without_a_key() {
    let mut session = SettingsSession::new(PlayerSettings {
        developer_options: true,
        fast_forward_speed: 3,
        ..PlayerSettings::default()
    });
    assert_eq!(session.tick_multiplier(false), 1);
    session.hud_speed = 5;
    assert_eq!(session.tick_multiplier(false), 5);
    assert_eq!(session.tick_multiplier(true), 5, "the faster of the two");
    session.hud_speed = 2;
    assert_eq!(session.tick_multiplier(true), 3);
    session.settings.developer_options = false;
    assert_eq!(session.tick_multiplier(true), 1, "locked: none");
}

#[test]
fn the_launcher_button_closes_the_modal_and_is_taken_once() {
    let mut session = session();
    assert!(!session.take_return_to_launcher());
    session.toggle();
    compose_once(&mut session);
    tap(&mut session, ModalSpot::Return);
    assert!(!session.is_open());
    assert!(session.take_return_to_launcher());
    assert!(!session.take_return_to_launcher());
}

fn owned(texts: [&str; 4]) -> (String, String, String, String) {
    let [a, b, c, d] = texts.map(str::to_owned);
    (a, b, c, d)
}

fn sample_game() -> SettingsContext {
    SettingsContext::Game {
        title: "Sample Game".to_owned(),
        game_id: "sample-game".to_owned(),
    }
}

#[test]
fn the_system_settings_over_the_library_have_a_close_button_that_only_closes() {
    let mut session = session();
    session.set_context(SettingsContext::System, false);
    session.toggle();
    compose_once(&mut session);
    tap(&mut session, ModalSpot::Return);
    assert!(!session.is_open());
    assert!(!session.take_return_to_launcher());
    assert!(!session.take_reset_to_defaults());
}

#[test]
fn without_a_launcher_the_in_game_button_quits_the_game() {
    for context in [SettingsContext::System, sample_game()] {
        let mut session = session();
        session.set_context(context.clone(), true);
        assert_eq!(context.footer(true, true).label(), "Return to Launcher");
        assert_eq!(context.footer(true, false).label(), "Quit Game");
        session.set_has_launcher(false);
        session.toggle();
        compose_once(&mut session);
        tap(&mut session, ModalSpot::Return);
        assert!(!session.is_open());
        // Taken as the other button is: the front end ends the app on it.
        assert!(session.take_return_to_launcher());
        assert!(!session.take_reset_to_defaults());
    }
    // Over a library the button is not the quit button, launcher or not.
    assert_eq!(
        SettingsContext::System.footer(false, false).label(),
        "Close"
    );
}

#[test]
fn a_games_settings_in_the_game_return_to_the_launcher() {
    let mut session = session();
    session.set_context(sample_game(), true);
    session.toggle();
    compose_once(&mut session);
    tap(&mut session, ModalSpot::Return);
    assert!(!session.is_open());
    assert!(session.take_return_to_launcher());
    assert!(!session.take_reset_to_defaults());
}

#[test]
fn a_games_settings_over_the_library_reset_and_stay_open_showing_the_defaults() {
    let mut session = SettingsSession::new(PlayerSettings {
        master_volume: 20,
        ..PlayerSettings::default()
    });
    session.set_context(sample_game(), false);
    session.toggle();
    compose_once(&mut session);
    tap(&mut session, ModalSpot::Return);
    assert!(session.is_open());
    assert!(!session.take_return_to_launcher());
    assert!(session.take_reset_to_defaults());
    assert!(!session.take_reset_to_defaults());
    // Nothing was edited: the reset is the front end's to carry out.
    assert!(!session.has_unsaved());
    session.apply_defaults(PlayerSettings::default());
    assert_eq!(session.settings().master_volume, 100);
    assert!(!session.has_unsaved());
    compose_once(&mut session);
    assert_eq!(session.settings().master_volume, 100);
}

#[test]
fn the_modal_is_headed_by_its_context_from_the_first_frame() {
    let mut session = session();
    session.set_context(sample_game(), false);
    assert_eq!(session.context(), &sample_game());
    session.toggle();
    compose_once(&mut session);
    let slint = session.slint.as_ref().unwrap();
    assert_eq!(
        slint.context(),
        owned([
            "GAME OVERRIDE",
            "Game Settings",
            "Sample Game",
            "Reset to Defaults"
        ])
    );
    // Switching while it is open changes the header at once.
    session.set_context(SettingsContext::System, false);
    let slint = session.slint.as_ref().unwrap();
    assert_eq!(
        slint.context(),
        owned([
            "EASYWOLF SYSTEM",
            "System Settings",
            "Global defaults applied to all games",
            "Close"
        ])
    );
}

#[test]
fn the_modal_toggles_and_freezes_the_game() {
    let mut session = session();
    assert!(!session.is_open() && !session.freezes_game());
    session.toggle();
    assert!(session.is_open() && session.freezes_game());
    session.toggle();
    assert!(!session.freezes_game());
}

#[test]
fn open_opens_once_and_never_closes() {
    let mut session = session();
    session.open();
    assert!(session.is_open());
    session.open();
    assert!(session.is_open(), "opening an open modal leaves it open");
    session.close();
    assert!(!session.is_open());
}

#[test]
fn input_is_taken_only_while_open() {
    let mut session = session();
    assert!(!session.nav(SettingsNav::Down));
    assert!(!session.press(5, 5, 1280, 720));
    session.toggle();
    assert!(session.nav(SettingsNav::Down));
    compose_once(&mut session);
    assert!(session.press(5, 5, 1280, 720), "the backdrop is taken too");
    assert!(
        session.is_open(),
        "a press only closes the modal once it is lifted"
    );
    assert!(session.release(5, 5, 1280, 720));
    assert!(!session.is_open(), "a tap outside the card closes it");
}

#[test]
fn a_closed_modal_has_no_gear_to_press_and_takes_every_touch_to_the_game() {
    let mut session = session();
    let (w, h) = (1280, 720);
    // The corners where the gear sat, with the HUD in either corner, and the middle.
    for corner in [HudCorner::TopRight, HudCorner::TopLeft] {
        session.settings.hud_mode = HudMode::Standard;
        session.settings.hud_corner = corner;
        for (x, y) in [
            (w - 40, 40),
            (40, 40),
            (40, h - 40),
            (w - 40, h - 40),
            (640, 360),
        ] {
            let (x, y) = (i32::try_from(x).unwrap(), i32::try_from(y).unwrap());
            assert!(!session.press(x, y, w, h), "({x}, {y}) goes to the game");
            assert!(!session.is_open());
        }
    }
    // The key still opens it, and a press then belongs to the modal.
    session.toggle();
    assert!(session.is_open());
}

#[test]
fn the_modal_stands_as_a_dialog_until_it_is_made_a_drawer() {
    let mut session = session();
    assert_eq!(session.presentation(), SettingsPresentation::CenteredModal);
    session.set_presentation(SettingsPresentation::SideDrawer);
    assert_eq!(session.presentation(), SettingsPresentation::SideDrawer);
    let (w, h) = (1280, 720);
    session.toggle();
    let drawn = |session: &mut SettingsSession| {
        session
            .compose(w, h, &HudStats::default())
            .pixels()
            .to_vec()
    };
    // The first compose creates self.slint and starts the 180 ms drawer slide.
    let _ = drawn(&mut session);
    std::thread::sleep(Duration::from_millis(220));
    let drawer = drawn(&mut session);
    // The top right corner of the window is the drawer's card, not the backdrop.
    let corner = drawer[w as usize - 3 + 2 * w as usize];
    assert_eq!(corner.a, 255, "the drawer reaches the corner");
    // Changing the stance while it is open takes effect on the next frame.
    session.set_presentation(SettingsPresentation::CenteredModal);
    let dialog = drawn(&mut session);
    assert!(dialog[w as usize - 3 + 2 * w as usize].a < 255);
    // And a modal opened afterwards keeps the stance chosen.
    session.set_presentation(SettingsPresentation::SideDrawer);
    session.close();
    session.toggle();
    let _ = drawn(&mut session);
    std::thread::sleep(Duration::from_millis(220));
    assert_eq!(drawn(&mut session)[w as usize - 3 + 2 * w as usize].a, 255);
}

#[test]
fn an_edit_is_reported_for_saving_once() {
    let mut session = session();
    assert!(!session.take_save(false));
    session.toggle();
    session.nav(SettingsNav::NextTab);
    assert!(!session.has_unsaved(), "moving between tabs edits nothing");
    open_on_audio(&mut session);
    session.nav(SettingsNav::Left);
    assert_eq!(session.settings().master_volume, 95);
    assert!(session.has_unsaved());
    assert!(!session.take_save(true), "a held pointer defers the save");
    assert!(session.take_save(false));
    assert!(!session.take_save(false), "once per edit");
    session.nav(SettingsNav::Left);
    assert!(session.take_save(false));
}

#[test]
fn a_tap_on_the_modal_can_edit_the_settings() {
    let mut session = session();
    session.toggle();
    compose_once(&mut session);
    tap(&mut session, ModalSpot::LeftHanded);
    assert!(session.settings().left_handed);
    assert!(session.take_save(false));
    tap(&mut session, ModalSpot::LeftHanded);
    assert_eq!(session.settings(), &PlayerSettings::default());
}

#[test]
fn a_drag_edits_a_slider_and_nothing_else() {
    let (w, h) = WINDOW;
    let mut session = session();
    // Without the Button layout tiles the switch and the slider are both in the window.
    session.set_policy(
        wolf_host::pack_config::PackConfig::parse(
            "preset = \"full\"\n[ui]\nhidden_settings = [\"button_layout\"]\n",
        )
        .resolve(wolf_host::pack_config::TargetPlatform::Desktop),
    );
    // Closed: no drag.
    assert!(!session.drag(640, 360, w, h));

    // A tap flips the switch once; a finger that presses it and slides away to lift elsewhere
    // edits nothing more.
    session.overlay.open(SettingsTab::Controls);
    compose_once(&mut session);
    tap(&mut session, ModalSpot::LeftHanded);
    assert!(session.settings().left_handed);
    assert!(session.take_save(false));
    let (x, y) = session.modal_spot(w, h, ModalSpot::LeftHanded).unwrap();
    assert!(session.press(x, y, w, h));
    for step in (0..=400).step_by(20) {
        session.drag(x - step, y, w, h);
    }
    session.release(x - 400, y, w, h);
    assert!(session.settings().left_handed);
    assert!(!session.has_unsaved(), "sliding off a switch is no edit");

    // Over a slider it follows the pointer, and is an edit.
    assert!(session.take_save(false) || !session.has_unsaved());
    let (left, y) = session.modal_spot(w, h, ModalSpot::OpacityLeft).unwrap();
    let (right, _) = session.modal_spot(w, h, ModalSpot::OpacityRight).unwrap();
    assert!(session.press(left, y, w, h));
    // The page scrolls, and a scrolling page holds a press back for a moment (to tell a drag of
    // the page from a touch of a control) before it reaches the slider.
    std::thread::sleep(std::time::Duration::from_millis(150));
    compose_once(&mut session);
    assert!(session.drag(right + 40, y, w, h));
    assert_eq!(session.settings().pad_opacity, 1.0, "the ends hold");
    assert!(session.has_unsaved());
    assert!(!session.take_save(true), "a held pointer defers the save");
    session.release(right, y, w, h);
    assert!(session.take_save(false));
}

#[test]
fn reset_tab_puts_back_only_the_shown_tab() {
    let mut session = SettingsSession::new(PlayerSettings {
        left_handed: true,
        master_volume: 40,
        ..PlayerSettings::default()
    });
    session.toggle();
    compose_once(&mut session);
    tap(&mut session, ModalSpot::Reset);
    assert!(session.is_open());
    assert!(
        !session.settings().left_handed,
        "the Controls tab was reset"
    );
    assert_eq!(
        session.settings().master_volume,
        40,
        "the Audio tab was not"
    );
    assert!(session.take_save(false));
}

#[test]
fn the_close_buttons_close_the_modal() {
    for spot in [ModalSpot::CloseX, ModalSpot::Close] {
        let mut session = session();
        session.toggle();
        compose_once(&mut session);
        tap(&mut session, spot);
        assert!(!session.is_open(), "{spot:?}");
        assert!(!session.take_return_to_launcher());
    }
}

#[test]
fn keyboard_edits_show_in_the_modal_and_a_slider_keeps_its_steps() {
    let mut session = session();
    open_on_audio(&mut session);
    compose_once(&mut session);
    session.nav(SettingsNav::Left);
    assert_eq!(session.settings().master_volume, 95);
    let shown = session.slint.as_ref().unwrap().shown_master_volume();
    assert!((shown - 0.95).abs() < 1e-6);
    // The modal is on the Audio tab; the System tab comes next, then the first one again.
    session.nav(SettingsNav::NextTab);
    assert_eq!(
        session.slint.as_ref().unwrap().shown_tab(),
        SettingsTab::System.index()
    );
    session.nav(SettingsNav::NextTab);
    assert_eq!(
        session.slint.as_ref().unwrap().shown_tab(),
        SettingsTab::Controls.index()
    );
}

#[test]
fn replacing_the_settings_is_an_edit_only_when_they_differ() {
    let mut session = session();
    session.replace_settings(PlayerSettings::default());
    assert!(!session.has_unsaved());
    session.replace_settings(PlayerSettings {
        master_volume: 10,
        ..PlayerSettings::default()
    });
    assert!(session.has_unsaved());
    assert_eq!(session.settings().master_volume, 10);
}

#[test]
fn the_volumes_follow_the_edits_through_the_wrapped_audio() {
    let recording = RecordingAudio::new();
    let mut session = SettingsSession::new(PlayerSettings {
        master_volume: 50,
        ..PlayerSettings::default()
    });
    let audio = session.wrap_audio(Box::new(recording.clone()));
    audio.play_bgm(&wolf_core::BgmTrack::from_percents(
        "BGM/a.ogg".into(),
        100,
        100,
    ));
    assert!((recording.log().bgm.unwrap().volume - 0.5).abs() < 1e-6);

    let mut host = host();
    session.sync_host(&mut host, false);
    assert!(recording.log().bgm_levels.is_empty(), "unchanged volumes");
    session.replace_settings(PlayerSettings {
        master_volume: 100,
        ..session.settings().clone()
    });
    session.sync_host(&mut host, false);
    assert_eq!(recording.log().bgm_levels, vec![2.0]);
    session.sync_host(&mut host, false);
    assert_eq!(recording.log().bgm_levels.len(), 1, "applied once per edit");
}

#[test]
fn losing_the_focus_silences_the_master_volume_and_regaining_it_restores_the_level() {
    let recording = RecordingAudio::new();
    let mut session = SettingsSession::new(PlayerSettings {
        master_volume: 50,
        ..PlayerSettings::default()
    });
    let audio = session.wrap_audio(Box::new(recording.clone()));
    audio.play_bgm(&wolf_core::BgmTrack::from_percents(
        "BGM/a.ogg".into(),
        100,
        100,
    ));
    let mut host = host();
    session.sync_host(&mut host, false);

    session.set_focus_muted(true);
    assert!(session.is_focus_muted());
    assert_eq!(recording.log().bgm_levels.len(), 1, "the music is silenced");
    assert!(recording.log().bgm_levels[0].abs() < 1e-6);
    assert_eq!(session.settings().master_volume, 50, "the setting stays");
    session.set_focus_muted(true);
    assert_eq!(
        recording.log().bgm_levels.len(),
        1,
        "muting twice is a no-op"
    );
    // A sync while muted keeps it silent.
    session.sync_host(&mut host, false);
    assert_eq!(recording.log().bgm_levels.len(), 1);

    session.set_focus_muted(false);
    assert!(!session.is_focus_muted());
    assert_eq!(recording.log().bgm_levels.len(), 2);
    assert!(
        (recording.log().bgm_levels[1] - 1.0).abs() < 1e-6,
        "back at the player's 50 %"
    );
}

#[test]
fn clearing_the_audio_lets_go_of_the_wrapped_engine() {
    struct Probe(std::rc::Rc<std::cell::Cell<bool>>);
    impl wolf_core::AudioEngine for Probe {
        fn play_sound(&self, _: &wolf_core::audio::SoundEffect) {}
        fn play_bgm(&self, _: &wolf_core::BgmTrack) {}
        fn stop_bgm(&self) {}
    }
    impl Drop for Probe {
        fn drop(&mut self) {
            self.0.set(true);
        }
    }

    let dropped = std::rc::Rc::<std::cell::Cell<bool>>::default();
    let mut session = session();
    let audio = session.wrap_audio(Box::new(Probe(dropped.clone())));
    drop(audio);
    assert!(!dropped.get(), "the volume handle still holds the engine");
    session.clear_audio();
    assert!(dropped.get(), "the engine is gone with its handle");
    // A second clear, or a sync with no audio, is harmless.
    session.clear_audio();
    session.sync_host(&mut host(), false);
}

#[test]
fn the_host_follows_the_tap_switches_and_no_clip() {
    let mut session = session();
    let mut host = host();
    session.sync_host(&mut host, false);
    assert!(host.tap_to_walk && host.tap_interact);
    assert!(!host.events.world.no_clip);

    session.replace_settings(PlayerSettings {
        tap_to_walk: false,
        tap_to_interact: false,
        tap_assist: true,
        ..PlayerSettings::default()
    });
    session.sync_host(&mut host, false);
    assert!(!host.tap_to_walk && !host.tap_interact && host.tap_assist);

    // No-clip, saved or held, counts only with the developer options unlocked.
    session.replace_settings(PlayerSettings {
        no_clip: true,
        ..PlayerSettings::default()
    });
    session.sync_host(&mut host, false);
    assert!(!host.events.world.no_clip, "locked");
    session.sync_host(&mut host, true);
    assert!(!host.events.world.no_clip, "locked: the held chord too");
    session.replace_settings(PlayerSettings {
        developer_options: true,
        ..PlayerSettings::default()
    });
    session.sync_host(&mut host, false);
    assert!(!host.events.world.no_clip, "unlocked, switched off");
    session.sync_host(&mut host, true);
    assert!(host.events.world.no_clip, "the held chord");
    session.sync_host(&mut host, false);
    assert!(!host.events.world.no_clip, "let go");
    session.replace_settings(PlayerSettings {
        no_clip: true,
        developer_options: true,
        ..PlayerSettings::default()
    });
    session.sync_host(&mut host, false);
    assert!(host.events.world.no_clip, "unlocked");
    session.sync_host(&mut host, false);
    assert!(session.no_clip());
}

#[test]
fn the_host_follows_the_tap_dash_mode_as_the_pad_edits_it() {
    let mut session = session();
    let mut host = host();
    host.tap_dash_mode = TapDashMode::Off;
    session.sync_host(&mut host, false);
    assert_eq!(host.tap_dash_mode, TapDashMode::DoubleTap, "the default");

    session.replace_settings(PlayerSettings {
        tap_dash_mode: TapDashMode::Off,
        ..PlayerSettings::default()
    });
    session.sync_host(&mut host, false);
    assert_eq!(host.tap_dash_mode, TapDashMode::Off);

    // The keyboard and the pad: the third row of the Touch tab.
    session.open();
    session.overlay.open(SettingsTab::Touch);
    for input in [SettingsNav::Down, SettingsNav::Down, SettingsNav::Left] {
        session.nav(input);
    }
    assert_eq!(session.settings().tap_dash_mode, TapDashMode::AutoFar);
    session.sync_host(&mut host, false);
    assert_eq!(host.tap_dash_mode, TapDashMode::AutoFar);
}

#[test]
fn the_host_follows_the_pointer_settings_and_the_overlays_only_when_unlocked() {
    let mut session = session();
    let mut host = host();
    session.sync_host(&mut host, false);
    assert!(host.two_finger_cancel);
    assert_eq!(host.long_press_ms, 500);
    assert!(
        host.probe_taps && host.margin_taps,
        "on by default, over the engine's off"
    );
    assert_eq!(host.swipe_step_mm, 8.0);
    assert!(!host.debug_options().show_collision && !host.debug_options().show_event_ids);

    session.replace_settings(PlayerSettings {
        two_finger_cancel: false,
        probe_taps: false,
        margin_taps: false,
        swipe_step_mm: 14.0,
        long_press_ms: 900,
        show_collision: true,
        show_event_ids: true,
        ..PlayerSettings::default()
    });
    session.sync_host(&mut host, false);
    assert!(!host.two_finger_cancel);
    assert!(!host.probe_taps && !host.margin_taps);
    assert_eq!(host.swipe_step_mm, 14.0);
    assert_eq!(host.long_press_ms, 900);
    assert!(
        !host.debug_options().show_collision && !host.debug_options().show_event_ids,
        "the developer options are locked"
    );

    session.replace_settings(PlayerSettings {
        developer_options: true,
        show_collision: true,
        show_event_ids: false,
        ..PlayerSettings::default()
    });
    session.sync_host(&mut host, false);
    assert!(host.debug_options().show_collision && !host.debug_options().show_event_ids);
}

#[test]
fn the_fast_forward_multiplier_needs_the_developer_options_and_a_held_key() {
    for speed in 2..=8 {
        let mut session = session();
        session.replace_settings(PlayerSettings {
            developer_options: true,
            fast_forward_speed: speed,
            ..PlayerSettings::default()
        });
        assert_eq!(session.tick_multiplier(true), speed);
        assert_eq!(session.tick_multiplier(false), 1, "key up");
    }
    let mut locked = session();
    locked.replace_settings(PlayerSettings {
        fast_forward_speed: 5,
        ..PlayerSettings::default()
    });
    assert_eq!(locked.tick_multiplier(true), 1, "locked");
    // The setting's own range is the limit.
    let mut wild = session();
    wild.replace_settings(PlayerSettings {
        developer_options: true,
        fast_forward_speed: 99,
        ..PlayerSettings::default()
    });
    assert_eq!(wild.tick_multiplier(true), 10);
    wild.replace_settings(PlayerSettings {
        developer_options: true,
        fast_forward_speed: 0,
        ..PlayerSettings::default()
    });
    assert_eq!(wild.tick_multiplier(true), 2);
}

#[test]
fn the_fast_forward_switch_runs_the_game_fast_without_a_key_or_developer_mode() {
    let mut session = session();
    assert_eq!(session.tick_multiplier(false), 1);
    session.replace_settings(PlayerSettings {
        fast_forward_latch: true,
        fast_forward_speed: 5,
        ..PlayerSettings::default()
    });
    assert_eq!(
        session.tick_multiplier(false),
        5,
        "no key, no developer mode"
    );
    assert_eq!(session.tick_multiplier(true), 5);
    session.replace_settings(PlayerSettings {
        fast_forward_latch: true,
        developer_options: true,
        fast_forward_speed: 4,
        ..PlayerSettings::default()
    });
    assert_eq!(session.tick_multiplier(false), 4);
    assert_eq!(session.tick_multiplier(true), 4);
    session.replace_settings(PlayerSettings {
        fast_forward_latch: true,
        fast_forward_speed: 99,
        ..PlayerSettings::default()
    });
    assert_eq!(session.tick_multiplier(false), 10, "the range is the limit");
}

#[test]
fn a_drawer_in_place_redraws_only_inside_itself() {
    let mut session = session();
    session.set_presentation(SettingsPresentation::SideDrawer);
    session.open();
    compose_once(&mut session);
    let whole = session.layer().dirty().to_vec();
    assert_eq!(whole.len(), 1);
    assert_eq!(
        whole[0].width, WINDOW.0,
        "a drawer that opens is copied whole"
    );
    std::thread::sleep(Duration::from_millis(220));
    for _ in 0..4 {
        compose_once(&mut session);
    }
    assert!(!session.slint.as_ref().unwrap().drawer_is_moving());
    let backdrop = session.layer().pixels()[0];
    assert!(backdrop.a > 0, "the game is dimmed beside the drawer");
    // Changes inside the drawer, one after another.
    for _ in 0..3 {
        tap(&mut session, ModalSpot::LeftHanded);
        compose_once(&mut session);
    }
    assert_only_the_card_changed(&session);
    assert_eq!(
        session.layer().pixels()[0],
        backdrop,
        "the backdrop is kept"
    );
    let bounds = session.slint.as_ref().unwrap().card_bounds().unwrap();
    assert!(bounds.x > 0, "the drawer is a strip on the right");
}

/// The whole frame the open modal holds now, as the layer would take it.
fn whole_frame(session: &mut SettingsSession) -> Vec<Color> {
    let mut pixels = vec![Color::TRANSPARENT; WINDOW.0 as usize * WINDOW.1 as usize];
    let slint = session.slint.as_mut().expect("the modal is open");
    slint.copy_to_layer(&mut pixels);
    pixels
}

/// Asserts that the last change of the layer was the card alone.
fn assert_only_the_card_changed(session: &SettingsSession) {
    let bounds = session.slint.as_ref().unwrap().card_bounds().unwrap();
    let changed = session.layer().dirty();
    assert!(!changed.is_empty());
    for rect in changed {
        assert!(
            i64::from(rect.x) >= i64::from(bounds.x)
                && i64::from(rect.y) >= i64::from(bounds.y)
                && i64::from(rect.x + rect.width) <= i64::from(bounds.x) + i64::from(bounds.width)
                && i64::from(rect.y + rect.height)
                    <= i64::from(bounds.y) + i64::from(bounds.height),
            "{rect:?} outside {bounds:?}"
        );
    }
}

#[test]
fn a_dialog_redraws_only_its_card_after_the_first_frame() {
    let mut session = session();
    session.open();
    compose_once(&mut session);
    let [first] = session.layer().dirty() else {
        panic!("one rectangle");
    };
    assert_eq!(
        (first.width, first.height),
        WINDOW,
        "the backdrop is drawn once"
    );
    let backdrop = session.layer().pixels()[0];
    assert!(backdrop.a > 0, "the game is dimmed around the card");
    for _ in 0..3 {
        let revision = session.layer().revision();
        tap(&mut session, ModalSpot::LeftHanded);
        compose_once(&mut session);
        assert_ne!(session.layer().revision(), revision, "the switch moved");
        assert_only_the_card_changed(&session);
    }
    let drawn = session.layer().drawn().to_vec();
    assert_eq!(drawn.len(), 1);
    assert_eq!(
        (drawn[0].width, drawn[0].height),
        WINDOW,
        "the whole window is still the overlay's"
    );
    let held = session.layer().pixels().to_vec();
    assert!(
        held == whole_frame(&mut session),
        "the parts add up to the frame"
    );

    // Another page, then the other palette: whatever changes, it is on the card.
    session.open_tab(SettingsTab::Display);
    session.nav(SettingsNav::Down);
    compose_once(&mut session);
    assert_only_the_card_changed(&session);
    let held = session.layer().pixels().to_vec();
    assert!(held == whole_frame(&mut session), "another page");
    let mut light = session.settings().clone();
    light.theme_mode = wolf_host::settings::ThemeMode::Light;
    session.apply_defaults(light);
    compose_once(&mut session);
    assert_only_the_card_changed(&session);
    let held = session.layer().pixels().to_vec();
    assert!(held == whole_frame(&mut session), "another palette");

    // A new interface size moves the card's edges: that frame is copied whole, and the old
    // card leaves nothing behind.
    session.settings.ui_scale = 0.85;
    session.nav(SettingsNav::Down);
    compose_once(&mut session);
    assert_eq!(session.layer().dirty()[0].width, WINDOW.0);
    let held = session.layer().pixels().to_vec();
    assert!(held == whole_frame(&mut session));

    // So is a change from a dialog to a drawer and back.
    session.set_presentation(SettingsPresentation::SideDrawer);
    compose_once(&mut session);
    assert_eq!(session.layer().dirty()[0].width, WINDOW.0);
    session.set_presentation(SettingsPresentation::CenteredModal);
    compose_once(&mut session);
    assert_eq!(session.layer().dirty()[0].width, WINDOW.0);
    let held = session.layer().pixels().to_vec();
    assert!(held == whole_frame(&mut session));
}

/// Closes the modal and composes until it has been put aside.
fn close_and_compose(session: &mut SettingsSession) {
    session.close();
    for _ in 0..8 {
        compose_once(session);
        if session.slint.is_none() {
            return;
        }
        std::thread::sleep(Duration::from_millis(60));
    }
    panic!("the modal stays");
}

#[test]
fn a_screen_that_composes_no_overlay_gets_its_frames_back() {
    let mut session = session();
    session.open();
    compose_once(&mut session);
    let shown = session.layer().pixels().to_vec();

    session.release_frames();
    assert!(!session.layer().pixels().is_empty(), "the modal is open");

    // Closed, with no compose after it.
    session.close();
    session.release_frames();
    assert!(session.layer().pixels().is_empty());
    let parked = session.slint_parked.as_ref().expect("put aside");
    assert_eq!(parked.frame_len(), 0);
    assert!(session.slint.is_none());

    session.open();
    compose_once(&mut session);
    assert_eq!(session.layer().pixels(), shown, "drawn as before");
    assert_eq!(session.layer().size(), WINDOW);
}

#[test]
fn reopening_the_modal_reuses_it_and_draws_it_as_a_new_one() {
    let mut session = session();
    session.open();
    compose_once(&mut session);
    let first = session.slint.as_ref().unwrap().window_handle();
    tap(&mut session, ModalSpot::LeftHanded);
    compose_once(&mut session);
    close_and_compose(&mut session);
    assert!(!session.freezes_game());
    assert!(!session.is_animating());
    let parked = session
        .slint_parked
        .as_ref()
        .expect("kept for the next time");
    assert_eq!(parked.frame_len(), 0, "without its frame");
    assert!(
        session.layer().pixels().iter().all(|p| p.a == 0),
        "and not drawn"
    );

    // Changed while it was away, and opened on another tab.
    let mut settings = session.settings().clone();
    settings.master_volume = 40;
    session.adopt(settings.clone());
    session.open_tab(SettingsTab::Audio);
    assert!(session.freezes_game());
    compose_once(&mut session);
    let slint = session.slint.as_ref().unwrap();
    assert!(
        std::rc::Weak::ptr_eq(&slint.window_handle(), &first),
        "the same component"
    );
    assert!(session.slint_parked.is_none());
    assert_eq!(slint.shown_tab(), SettingsTab::Audio.index());
    assert!((slint.shown_master_volume() - 0.4).abs() < 1e-6);
    let [whole] = session.layer().dirty() else {
        panic!("one rectangle");
    };
    assert_eq!((whole.width, whole.height), WINDOW, "backdrop and all");
    let reopened = session.layer().pixels().to_vec();

    let mut fresh = SettingsSession::new(settings.clone());
    fresh.open_tab(SettingsTab::Audio);
    compose_once(&mut fresh);
    assert!(
        reopened == fresh.layer().pixels(),
        "no trace of the last time"
    );
    assert_eq!(
        session.settings(),
        &settings,
        "reopening edits nothing of the settings"
    );
    // And from then on it changes its card alone again.
    session.open_tab(SettingsTab::Controls);
    session.nav(SettingsNav::Down);
    compose_once(&mut session);
    assert_only_the_card_changed(&session);
}

#[test]
fn a_reopened_modal_holds_no_slider_and_no_press_from_the_last_time() {
    let mut session = session();
    session.open();
    compose_once(&mut session);
    let (x, y) = session.slint.as_ref().unwrap().spot(ModalSpot::OpacityLeft);
    assert!(session.press(x, y, WINDOW.0, WINDOW.1));
    // Closed by a key while the finger holds the slider.
    close_and_compose(&mut session);
    session.open();
    compose_once(&mut session);
    let before = session.settings().clone();
    let (right, _) = session
        .slint
        .as_ref()
        .unwrap()
        .spot(ModalSpot::OpacityRight);
    assert!(session.drag(right, y, WINDOW.0, WINDOW.1));
    assert!(session.release(right, y, WINDOW.0, WINDOW.1));
    assert_eq!(session.settings(), &before, "the slider was let go");
    assert!(session.is_open());
    // And it takes presses as a new one does.
    tap(&mut session, ModalSpot::CloseX);
    assert!(!session.is_open());
}

#[test]
fn a_reopened_modal_offers_the_soundfonts_and_the_export_word_of_now() {
    let mut session = session();
    session.open_tab(SettingsTab::Audio);
    compose_once(&mut session);
    close_and_compose(&mut session);
    session.set_soundfonts(vec!["piano.sf2".to_owned()]);
    let mut settings = session.settings().clone();
    settings.soundfont = SoundFontChoice::File("piano.sf2".to_owned());
    session.adopt(settings.clone());
    session.set_export_status("Saved");
    session.open();
    compose_once(&mut session);
    let reopened = session.layer().pixels().to_vec();

    let mut fresh = SettingsSession::new(settings);
    fresh.set_soundfonts(vec!["piano.sf2".to_owned()]);
    fresh.set_export_status("Saved");
    fresh.open_tab(SettingsTab::Audio);
    compose_once(&mut fresh);
    assert!(reopened == fresh.layer().pixels());
}

/// Makes the panel's snapshot count as just taken, however long the test takes from here.
fn hold_snapshot(session: &mut SettingsSession) {
    session
        .hud_snapshot
        .as_mut()
        .expect("the panel has a snapshot")
        .at = Duration::MAX;
}

/// Whether a snapshot has been taken since [`hold_snapshot`].
fn snapshot_was_taken(session: &SettingsSession) -> bool {
    session
        .hud_snapshot
        .is_some_and(|stamp| stamp.at != Duration::MAX)
}

/// A developer's session with the panel open on `tab` and drawn once.
fn session_with_panel(tab: HudTab) -> (SettingsSession, EngineHost) {
    let mut session = SettingsSession::new(PlayerSettings {
        developer_options: true,
        ..PlayerSettings::default()
    });
    let mut host = host();
    session.sync_host(&mut host, false);
    host.hud.toggle(tab);
    compose_panel(&mut session, &host);
    (session, host)
}

fn compose_panel(session: &mut SettingsSession, host: &EngineHost) {
    session.compose_with_host(WINDOW.0, WINDOW.1, &HudStats::default(), Some(host));
}

#[test]
fn the_panels_snapshot_is_due_on_a_change_of_view_or_after_the_interval() {
    let view = HudPanelView {
        window: WINDOW,
        ui_scale: 1.0f32.to_bits(),
        tab: HudTab::Engine,
        page: 0,
        scroll: 0,
        pan: 0,
        tools: HudTools {
            no_clip: false,
            collisions: false,
            event_ids: false,
            speed: 1,
            enabled: true,
        },
    };
    let at = Duration::from_secs(5);
    let last = Some(HudSnapshotStamp { view, at });
    assert!(HudSnapshotStamp::is_due(None, view, at), "the first");
    let due = |after: u64| HudSnapshotStamp::is_due(last, view, at + Duration::from_millis(after));
    assert!(!due(0));
    assert!(!due(16));
    assert!(!due(99));
    assert!(due(100));
    let scrolled = HudPanelView { scroll: 1, ..view };
    assert!(HudSnapshotStamp::is_due(last, scrolled, at));
    // Sixty frames a second take eight to ten snapshots in it.
    let mut held = None;
    let taken = (0..60u64)
        .filter(|frame| {
            let now = Duration::from_micros(frame * 16_667);
            let due = HudSnapshotStamp::is_due(held, view, now);
            if due {
                held = Some(HudSnapshotStamp { view, at: now });
            }
            due
        })
        .count();
    assert!((8..=10).contains(&taken), "{taken}");
}

#[test]
fn a_panel_with_only_live_figures_ticking_is_not_made_again_at_once() {
    let (mut session, mut host) = session_with_panel(HudTab::Engine);
    hold_snapshot(&mut session);
    let revision = session.layer().revision();
    for _ in 0..5 {
        host.step();
        compose_panel(&mut session, &host);
    }
    assert!(!snapshot_was_taken(&session));
    assert_eq!(
        session.layer().revision(),
        revision,
        "nothing to draw or upload"
    );
    assert_eq!(session.layer().drawn().len(), 1, "the panel stays up");
    // The interval over, the next frame has the figures of then.
    session.hud_snapshot.as_mut().unwrap().at = Duration::ZERO;
    std::thread::sleep(HUD_REFRESH_INTERVAL);
    compose_panel(&mut session, &host);
    assert!(session.hud_snapshot.unwrap().at >= HUD_REFRESH_INTERVAL);
    assert_ne!(session.layer().revision(), revision, "the ticks show");
}

#[test]
fn what_the_player_does_to_the_panel_is_shown_on_the_next_frame() {
    let (mut session, mut host) = session_with_panel(HudTab::Engine);
    let mut shows_at_once =
        |what: &str, change: &mut dyn FnMut(&mut SettingsSession, &mut EngineHost)| {
            hold_snapshot(&mut session);
            let revision = session.layer().revision();
            change(&mut session, &mut host);
            compose_panel(&mut session, &host);
            assert!(snapshot_was_taken(&session), "{what}");
            assert_ne!(session.layer().revision(), revision, "{what}: drawn");
        };
    shows_at_once("a scroll", &mut |_, host| {
        assert!(host.hud_scroll(1));
        assert_eq!(host.hud.scroll(), 1);
    });
    shows_at_once("another tab", &mut |_, host| {
        host.hud.select(HudTab::Variables);
    });
    shows_at_once("another page", &mut |_, host| host.hud.page_next());
    shows_at_once("a pan", &mut |_, host| {
        assert!(host.hud.handle_pan(-100, 40));
    });
    shows_at_once("a quick tool", &mut |session, _| {
        session.toggle_tool(HudTool::Collisions);
    });
    shows_at_once("the stepper", &mut |session, _| session.hud_speed = 4);
    shows_at_once("the interface size", &mut |session, _| {
        session.settings.ui_scale = 1.2;
    });
    shows_at_once("another face, which empties the rows", &mut |session, _| {
        session.set_font(Some(ascii_face()));
    });
}

#[test]
fn a_press_on_the_panel_a_new_window_size_and_a_reopened_panel_refresh_at_once() {
    let (mut session, mut host) = session_with_panel(HudTab::Engine);

    // A press that leaves the view as it was: on the card, on no control.
    hold_snapshot(&mut session);
    assert!(host.hud.handle_click(640, 600, WINDOW.0, WINDOW.1));
    session.sync_host(&mut host, false);
    assert!(host.hud.is_open());
    compose_panel(&mut session, &host);
    assert!(snapshot_was_taken(&session), "a press");

    hold_snapshot(&mut session);
    session.compose_with_host(960, 540, &HudStats::default(), Some(&host));
    assert!(snapshot_was_taken(&session), "a resized window");
    compose_panel(&mut session, &host);

    // Closed (the island takes its place, or nothing does) and opened again.
    for mode in [HudMode::Minimal, HudMode::Off] {
        session.settings.hud_mode = mode;
        hold_snapshot(&mut session);
        host.hud.close();
        compose_panel(&mut session, &host);
        assert_eq!(session.hud_snapshot, None, "{mode:?}");
        host.hud.toggle(HudTab::Engine);
        compose_panel(&mut session, &host);
        assert!(snapshot_was_taken(&session), "{mode:?}");
    }

    // The modal over it, and gone again.
    hold_snapshot(&mut session);
    session.open();
    compose_panel(&mut session, &host);
    close_and_compose(&mut session);
    compose_panel(&mut session, &host);
    assert!(snapshot_was_taken(&session), "after the modal");

    // A new host.
    session.rebind();
    assert_eq!(session.hud_snapshot, None);
}

#[test]
fn compose_draws_the_hud_and_then_the_modal_and_never_a_gear() {
    let mut session = session();
    let (w, h) = (1280, 720);
    let stats = HudStats {
        fps: 60.0,
        ..HudStats::default()
    };
    let layer = session.compose(w, h, &stats);
    assert!(
        layer.drawn().is_empty(),
        "nothing over the game while the HUD is off"
    );
    assert!(
        layer
            .pixels()
            .iter()
            .all(|pixel| *pixel == Color::TRANSPARENT)
    );

    session.settings.hud_mode = HudMode::Minimal;
    let layer = session.compose(w, h, &stats);
    assert_eq!(layer.drawn().len(), 1, "the HUD alone");
    let inked = layer
        .pixels()
        .iter()
        .filter(|pixel| **pixel != Color::TRANSPARENT)
        .count();
    assert!(inked > 0);

    session.toggle();
    let layer = session.compose(w, h, &stats);
    assert_eq!(layer.drawn().len(), 1);
    assert_eq!(layer.drawn()[0].width, w, "the modal covers the window");

    session.toggle();
    let layer = session.compose(w, h, &stats);
    let covered = layer.pixels()[(h as usize / 2) * w as usize + w as usize / 2];
    assert_eq!(covered, Color::TRANSPARENT, "the backdrop is gone");
}

#[test]
fn compose_with_a_closed_panel_matches_compose() {
    let (w, h) = (1280, 720);
    let stats = HudStats::default();
    let mut plain = session();
    let expected = plain.compose(w, h, &stats).pixels().to_vec();
    let mut with_host = session();
    let host = host();
    let layer = with_host.compose_with_host(w, h, &stats, Some(&host));
    assert_eq!(layer.pixels(), expected.as_slice());
}

#[test]
fn an_open_panel_takes_the_window_in_place_of_the_hud() {
    use wolf_render::HudTab;
    let mut session = session();
    session.settings.hud_mode = HudMode::Minimal;
    let mut host = host();
    host.hud.toggle(HudTab::Engine);
    let (w, h) = (1280, 720);
    let stats = HudStats::default();
    let layer = session.compose_with_host(w, h, &stats, Some(&host));
    let [whole] = layer.drawn() else {
        panic!("one full-window region");
    };
    assert_eq!((whole.width, whole.height), (w, h));
    let corner = layer.pixels()[0];
    assert_ne!(corner, Color::TRANSPARENT, "the backdrop dims the window");

    host.hud.close();
    let layer = session.compose_with_host(w, h, &stats, Some(&host));
    assert_eq!(layer.drawn().len(), 1, "the HUD is back");
    assert_eq!(layer.pixels()[0], Color::TRANSPARENT);
}

#[test]
fn the_modal_wins_over_the_panel() {
    use wolf_render::HudTab;
    let mut session = session();
    let mut host = host();
    host.hud.toggle(HudTab::Engine);
    session.toggle();
    let (w, h) = (1280, 720);
    let with_both = session
        .compose_with_host(w, h, &HudStats::default(), Some(&host))
        .pixels()
        .to_vec();
    let modal_alone = session
        .compose(w, h, &HudStats::default())
        .pixels()
        .to_vec();
    assert_eq!(with_both, modal_alone);
}

#[test]
fn the_developer_row_closes_the_modal_and_opens_the_panel_on_the_engine_tab() {
    use wolf_render::HudTab;
    let mut session = SettingsSession::new(PlayerSettings {
        developer_options: true,
        ..PlayerSettings::default()
    });
    let mut host = host();
    session.sync_host(&mut host, false);
    session.overlay.open(SettingsTab::System);
    assert!(
        session.nav(SettingsNav::Down),
        "to the panel row under the Developer Mode switch"
    );
    assert!(session.is_open());
    assert!(!host.hud.is_open());

    assert!(session.nav(SettingsNav::Confirm));
    assert!(!session.is_open(), "the modal is closed at once");
    assert!(!host.hud.is_open(), "the panel opens with the next sync");
    session.sync_host(&mut host, false);
    assert_eq!(host.hud.tab(), HudTab::Engine);

    // The request is spent: another sync does not toggle the panel off.
    session.sync_host(&mut host, false);
    assert_eq!(host.hud.tab(), HudTab::Engine);
}

#[test]
fn a_tap_on_the_developer_button_opens_the_panel_even_over_another_tab() {
    use wolf_render::HudTab;
    let mut session = SettingsSession::new(PlayerSettings {
        developer_options: true,
        ..PlayerSettings::default()
    });
    let mut host = host();
    host.hud.toggle(HudTab::Audio);
    session.overlay.open(SettingsTab::System);
    // A drawer in a window tall enough that the foot of the System page, where the developer
    // rows are, shows without scrolling (a dialog is at most 680 logical pixels high).
    session.set_presentation(SettingsPresentation::SideDrawer);
    let (w, h) = (1280, 4800);
    session.compose(w, h, &HudStats::default());
    let (x, y) = session
        .modal_spot(w, h, ModalSpot::Diagnostic)
        .expect("the modal is open");
    assert!(session.press(x, y, w, h));
    assert!(session.release(x, y, w, h));
    assert!(!session.is_open());
    session.sync_host(&mut host, false);
    assert_eq!(host.hud.tab(), HudTab::Engine);
}

/// Opens the System tab of `session` as a drawer in a window tall enough to show all of it.
fn open_system(session: &mut SettingsSession) -> (u32, u32) {
    session.overlay.open(SettingsTab::System);
    session.set_presentation(SettingsPresentation::SideDrawer);
    let size = (1280, 4800);
    session.compose(size.0, size.1, &HudStats::default());
    size
}

fn about_of_this_app() -> About {
    About {
        version: wolf_host::update_check::APP_VERSION.to_owned(),
        links: true,
        updates: true,
    }
}

#[test]
fn the_repository_button_asks_the_front_end_to_open_the_repository_once() {
    let mut session = SettingsSession::new(PlayerSettings::default());
    session.set_about(Some(about_of_this_app()));
    let (w, h) = open_system(&mut session);
    assert_eq!(session.take_open_url(), None);
    let (x, y) = session.modal_spot(w, h, ModalSpot::Repository).unwrap();
    assert!(session.press(x, y, w, h));
    assert!(session.release(x, y, w, h));
    assert!(session.is_open(), "a link does not close the settings");
    assert_eq!(
        session.take_open_url().as_deref(),
        Some("https://github.com/mysterken/EasyWolf")
    );
    assert_eq!(session.take_open_url(), None, "asked once");
}

#[test]
fn the_export_button_asks_for_the_log_once_and_shows_how_it_went() {
    let mut session = SettingsSession::new(PlayerSettings::default());
    let (w, h) = open_system(&mut session);
    assert!(!session.take_log_export());
    let (x, y) = session.modal_spot(w, h, ModalSpot::ExportLogs).unwrap();
    session.press(x, y, w, h);
    session.release(x, y, w, h);
    assert!(session.is_open(), "an export does not close the settings");
    assert!(session.take_log_export());
    assert!(!session.take_log_export(), "asked once");
    session.set_export_status("Saved to ~/Game/easywolf.log");
    assert_eq!(session.export_status(), "Saved to ~/Game/easywolf.log");
    // A second press clears the old line until the front end answers.
    session.press(x, y, w, h);
    session.release(x, y, w, h);
    assert_eq!(session.export_status(), "");
}

#[test]
fn the_check_button_asks_for_a_check_and_shows_it_under_way() {
    use wolf_host::update_check::UpdateStatus;
    let mut session = SettingsSession::new(PlayerSettings::default());
    session.set_about(Some(about_of_this_app()));
    let (w, h) = open_system(&mut session);
    assert!(!session.take_update_check());
    let (x, y) = session.modal_spot(w, h, ModalSpot::CheckUpdates).unwrap();
    session.press(x, y, w, h);
    session.release(x, y, w, h);
    assert!(session.take_update_check());
    assert!(!session.take_update_check(), "asked once");
    assert_eq!(session.update_status(), &UpdateStatus::Checking);
}

#[test]
fn the_banner_opens_the_page_of_the_release_it_names() {
    use wolf_host::update_check::{Release, UpdateStatus};
    let mut session = SettingsSession::new(PlayerSettings::default());
    session.set_about(Some(about_of_this_app()));
    session.set_update_status(UpdateStatus::Available(Release {
        tag: "v9.9.9".to_owned(),
    }));
    let (w, h) = open_system(&mut session);
    let (x, y) = session.modal_spot(w, h, ModalSpot::ViewRelease).unwrap();
    session.press(x, y, w, h);
    session.release(x, y, w, h);
    assert_eq!(
        session.take_open_url().as_deref(),
        Some("https://github.com/mysterken/EasyWolf/releases/tag/v9.9.9")
    );
}

#[test]
fn a_status_set_before_the_modal_opens_is_shown_when_it_does() {
    use wolf_host::update_check::{Release, UpdateStatus};
    let mut session = SettingsSession::new(PlayerSettings::default());
    session.set_about(Some(about_of_this_app()));
    session.set_update_status(UpdateStatus::Available(Release {
        tag: "v0.2.0".to_owned(),
    }));
    open_system(&mut session);
    assert!(
        session
            .modal_spot(1280, 4800, ModalSpot::ViewRelease)
            .is_some()
    );
}

#[test]
fn a_games_own_settings_have_no_about() {
    let mut session = SettingsSession::new(PlayerSettings::default());
    session.set_about(Some(about_of_this_app()));
    session.set_context(sample_game(), false);
    session.overlay.open(SettingsTab::Display);
    session.compose(1280, 4800, &HudStats::default());
    assert!(!session.slint.as_ref().unwrap().is_about_shown());
    session.set_context(SettingsContext::System, false);
    assert!(session.slint.as_ref().unwrap().is_about_shown());
}

#[test]
fn the_audio_tab_gets_the_players_levels() {
    let mut session = session();
    session.settings.master_volume = 40;
    let mut host = host();
    session.sync_host(&mut host, false);
    host.hud.toggle(wolf_render::HudTab::Audio);
    // The same panel with other levels differs, so the levels reached it.
    let paint = |host: &EngineHost| {
        let mut pixels = vec![Color::TRANSPARENT; 800 * 600];
        host.render_diagnostic_overlay(&mut OverlayCanvas::from_slice(800, 600, &mut pixels));
        pixels
    };
    let first = paint(&host);
    session.settings.master_volume = 90;
    session.edited();
    session.sync_host(&mut host, false);
    assert_ne!(paint(&host), first);
}

#[test]
fn adopted_settings_apply_without_asking_to_be_saved() {
    let mut session = session();
    let mut host = host();
    session.sync_host(&mut host, false);
    session.adopt(PlayerSettings {
        tap_to_walk: false,
        ..PlayerSettings::default()
    });
    assert!(!session.has_unsaved());
    session.sync_host(&mut host, false);
    assert!(!host.tap_to_walk);
    session.adopt(session.settings().clone());
    assert!(!session.take_save(false));
}

#[test]
fn a_new_host_gets_everything_again_after_a_rebind() {
    let mut session = SettingsSession::new(PlayerSettings {
        tap_to_walk: false,
        ..PlayerSettings::default()
    });
    let mut first = host();
    session.sync_host(&mut first, false);
    assert!(!first.tap_to_walk);
    let mut second = host();
    session.sync_host(&mut second, false);
    assert!(second.tap_to_walk, "nothing changed, nothing applied");
    session.rebind();
    session.sync_host(&mut second, false);
    assert!(!second.tap_to_walk);
}

#[test]
fn overlay_stats_come_from_the_host_measurements() {
    let mut host = host();
    let idle = host.overlay_stats(false);
    assert_eq!((idle.fps, idle.frame_time_ms), (0.0, 0.0));
    assert_eq!(idle.heap_bytes, None);
    host.record_ticks(
        std::time::Duration::ZERO,
        1,
        std::time::Duration::from_micros(40),
    );
    host.record_ticks(
        std::time::Duration::from_secs(1),
        60,
        std::time::Duration::from_micros(2400),
    );
    host.record_draw(std::time::Duration::from_micros(700));
    let stats = host.overlay_stats(false);
    assert!(stats.fps > 55.0 && stats.fps < 65.0, "{}", stats.fps);
    assert!((stats.frame_time_ms - 1000.0 / stats.fps).abs() < 1e-3);
    assert_eq!((stats.tick_time_us, stats.draw_time_us), (40, 700));
}

#[test]
fn the_modal_reopens_on_the_tab_it_showed_last() {
    let mut session = session();
    assert_eq!(session.last_tab(), SettingsTab::Controls);
    session.toggle();
    assert!(session.nav(SettingsNav::NextTab));
    assert!(session.nav(SettingsNav::NextTab));
    assert_eq!(session.last_tab(), SettingsTab::Display);
    session.close();
    assert!(!session.is_open());
    session.open();
    assert_eq!(session.overlay().active_tab(), Some(SettingsTab::Display));
    session
        .modal_spot(WINDOW.0, WINDOW.1, ModalSpot::Close)
        .expect("open");
    assert_eq!(session.slint.as_ref().unwrap().shown_tab(), 2);
    // A tab picked on the modal itself is remembered too.
    session.toggle();
    session.toggle();
    assert_eq!(session.overlay().active_tab(), Some(SettingsTab::Display));
}

#[test]
fn a_drawer_slides_out_before_its_modal_is_dropped() {
    let mut session = session();
    session.set_presentation(SettingsPresentation::SideDrawer);
    session.open();
    compose_once(&mut session);
    assert!(session.slint.is_some());
    assert!(session.is_animating(), "it slides in");
    session.close();
    assert!(!session.is_open(), "the game does not wait for the slide");
    compose_once(&mut session);
    assert!(session.slint.is_some(), "still on its way out");
    assert!(session.is_animating());
    std::thread::sleep(Duration::from_millis(220));
    for _ in 0..4 {
        compose_once(&mut session);
    }
    assert!(session.slint.is_none(), "gone once it has slid out");
    assert!(!session.is_animating());
    // Opened again while it goes out: the drawer starts over.
    session.open();
    compose_once(&mut session);
    session.close();
    compose_once(&mut session);
    session.open();
    compose_once(&mut session);
    assert!(
        session
            .slint
            .as_ref()
            .is_some_and(|slint| !slint.is_closing())
    );
}

#[test]
fn the_wheel_scrolls_the_open_modal_and_nothing_while_it_is_closed() {
    let mut session = session();
    assert!(!session.scroll(100, 100, 0.0, -50.0, WINDOW.0, WINDOW.1));
    session.overlay.open(SettingsTab::Display);
    assert!(session.scroll(640, 360, 0.0, -50.0, WINDOW.0, WINDOW.1));
}

#[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
/// Presses along the title row of the open panel, from the right, until a copy chip answers.
fn press_copy_chip(
    session: &mut SettingsSession,
    host: &mut EngineHost,
    which: crate::slint_hud::HudCopy,
) -> Option<HudClip> {
    let (w, h) = (1280, 720);
    let scale = crate::slint_overlay::scale_for(w, h, 1.0);
    let y = ((720.0 / scale - 900.0_f32.min(720.0 / scale - 16.0)) / 2.0 + 28.0) * scale;
    // From just left of the Close chip (56 wide, 8 apart) leftwards: Close would shut the panel.
    let card = (1280.0 / scale - 16.0).min(760.0);
    let mut x = ((1280.0 / scale + card) / 2.0 - 14.0 - 56.0 - 10.0) * scale;
    while x > w as f32 / 2.0 {
        host.hud.handle_click(x as i32, y as i32, w, h);
        session.sync_host(host, false);
        if let Some(clip) = session.take_hud_copy()
            && clip.copy == which
        {
            return Some(clip);
        }
        x -= 3.0;
    }
    None
}

#[test]
fn the_copy_chip_hands_the_open_tab_to_the_front_end_and_the_report_chip_all_of_it() {
    use crate::slint_hud::HudCopy;
    use wolf_render::HudTab;
    let mut session = session();
    let mut host = host();
    host.hud.toggle(HudTab::Variables);
    // The first sync hands the panel's drawing to Slint.
    session.sync_host(&mut host, false);
    session.compose_with_host(1280, 720, &HudStats::default(), Some(&host));

    let tab = press_copy_chip(&mut session, &mut host, HudCopy::Tab).expect("the Copy chip");
    assert!(
        tab.text.starts_with("Variables that are set"),
        "the variable tab as a list, not one page: {}",
        tab.text
    );
    let report =
        press_copy_chip(&mut session, &mut host, HudCopy::Report).expect("the Report chip");
    assert!(report.text.starts_with("EasyWolf "), "{}", report.text);
    for heading in ["## Engine", "## Variables", "## Faults", "## Recent log"] {
        assert!(report.text.contains(heading), "{heading}: {}", report.text);
    }
    // The Bundle chip hands over the report too: the front end saves it in the bundle (or, with
    // no bundle to save, copies it).
    let bundle =
        press_copy_chip(&mut session, &mut host, HudCopy::Bundle).expect("the Bundle chip");
    assert!(bundle.text.starts_with("EasyWolf "), "{}", bundle.text);
    // Each press is handed over once.
    assert_eq!(session.take_hud_copy(), None);
}

#[test]
fn a_copy_word_shows_on_the_chip_until_the_tab_changes() {
    use crate::slint_hud::HudCopy;
    use wolf_render::HudTab;
    let mut session = session();
    let mut host = host();
    host.hud.toggle(HudTab::Engine);
    // The first sync hands the panel's drawing to Slint.
    session.sync_host(&mut host, false);
    session.compose_with_host(1280, 720, &HudStats::default(), Some(&host));
    session.set_hud_copy_status(HudCopy::Tab, "Copied");
    let hud = session.hud.as_ref().unwrap();
    assert_eq!(hud.ui_copy_note(), "Copied");
    session.set_hud_copy_status(HudCopy::Tab, "");
    assert_eq!(session.hud.as_ref().unwrap().ui_copy_note(), "");
}

fn sys(host: &EngineHost, n: u32) -> i32 {
    host.events.world.variables.system_var(n)
}

fn set_sys(host: &mut EngineHost, n: i32, value: i32) {
    let scope = wolf_core::EventScope {
        map_id: 0,
        event_id: 0,
    };
    host.events
        .world
        .variables
        .set_int(scope, 9_000_000 + n, value);
}

#[test]
fn the_settings_reach_the_engines_system_variables() {
    let mut session = SettingsSession::new(PlayerSettings {
        bgm_volume: 40,
        se_volume: 30,
        key_confirm: 150,
        key_cancel: 151,
        key_sub: 152,
        filter_mode: wolf_host::settings::FilterMode::Linear,
        ..PlayerSettings::default()
    });
    let mut host = host();
    session.sync_host(&mut host, false);
    assert_eq!(
        (sys(&host, 100), sys(&host, 101), sys(&host, 102)),
        (40, 40, 30)
    );
    assert_eq!(
        (sys(&host, 52), sys(&host, 53), sys(&host, 54)),
        (150, 151, 152)
    );
    assert_eq!(sys(&host, 140), 1);

    // An edit made in the modal reaches them on the next sync; the game's own BGS stays.
    set_sys(&mut host, 101, 70);
    session.sync_host(&mut host, false);
    let mut edited = session.settings().clone();
    edited.bgm_volume = 20;
    edited.filter_mode = wolf_host::settings::FilterMode::Nearest;
    session.replace_settings(edited);
    session.sync_host(&mut host, false);
    assert_eq!(sys(&host, 100), 20);
    assert_eq!(sys(&host, 101), 70, "the game's independent BGS stays");
    assert_eq!(sys(&host, 140), 0);
}

#[test]
fn the_games_system_variables_reach_the_settings_and_the_volume_handle() {
    let mut session = session();
    let recording = RecordingAudio::default();
    let audio = session.wrap_audio(Box::new(recording));
    let mut host = host();
    host.set_audio(audio);
    session.sync_host(&mut host, false);
    assert!(!session.has_unsaved());

    set_sys(&mut host, 100, 55);
    set_sys(&mut host, 102, 25);
    set_sys(&mut host, 52, 160);
    set_sys(&mut host, 140, 1);
    session.sync_host(&mut host, false);
    let settings = session.settings();
    assert_eq!((settings.bgm_volume, settings.se_volume), (55, 25));
    assert_eq!(settings.key_confirm, 160);
    assert_eq!(
        settings.filter_mode,
        wolf_host::settings::FilterMode::Linear
    );
    assert!(session.has_unsaved(), "the change is reported for saving");
    assert!(session.take_save(false));

    // Settled: another sync changes nothing more.
    session.sync_host(&mut host, false);
    assert!(!session.has_unsaved());

    // A rebind pushes the settings back onto a new host.
    session.rebind();
    let mut next = self::host();
    session.sync_host(&mut next, false);
    assert_eq!(sys(&next, 100), 55);
    assert_eq!(sys(&next, 140), 1);
}

/// A session whose front end shows the quick bar island.
fn quick_session() -> SettingsSession {
    let mut session = session();
    session.set_quick_bar_visible(true);
    session
}

/// The center of `bounds`.
fn center_of(bounds: HudBounds) -> (i32, i32) {
    (
        bounds.x + i32::try_from(bounds.width / 2).unwrap(),
        bounds.y + i32::try_from(bounds.height / 2).unwrap(),
    )
}

/// Opens the island's strip with a tap on its handle (finger 1).
fn expand_quick_bar(session: &mut SettingsSession) {
    let (x, y) = center_of(session.quick_bar_layout(WINDOW.0, WINDOW.1).handle);
    assert!(session.quick_bar_press(1, x, y, WINDOW.0, WINDOW.1));
    assert!(session.quick_bar_release(1));
    assert!(session.quick_bar().is_expanded());
}

/// The center of `button` on the open strip.
fn quick_button(session: &SettingsSession, button: crate::quick_bar::QuickButton) -> (i32, i32) {
    let layout = session.quick_bar_layout(WINDOW.0, WINDOW.1);
    let &(_, bounds) = layout
        .buttons
        .iter()
        .find(|(held, _)| *held == button)
        .expect("the strip has the button");
    center_of(bounds)
}

#[test]
fn a_hidden_quick_bar_leaves_the_layer_empty() {
    let stats = HudStats::default();
    // The front end has not shown it: nothing is drawn, the empty pass is still skipped.
    let mut session = session();
    assert!(session.settings().quick_bar);
    assert!(
        session
            .compose(WINDOW.0, WINDOW.1, &stats)
            .drawn()
            .is_empty()
    );
    assert!(!session.quick_bar_press(1, 1270, 360, WINDOW.0, WINDOW.1));
    // Shown, but the player turned it off.
    let mut session = quick_session();
    session.settings.quick_bar = false;
    assert!(
        session
            .compose(WINDOW.0, WINDOW.1, &stats)
            .drawn()
            .is_empty()
    );
    let (x, y) = center_of(session.quick_bar_layout(WINDOW.0, WINDOW.1).handle);
    assert!(!session.quick_bar_press(1, x, y, WINDOW.0, WINDOW.1));
}

#[test]
fn a_shown_quick_bar_is_drawn_alone_once_and_beside_the_hud() {
    let stats = HudStats {
        fps: 60.0,
        ..HudStats::default()
    };
    let mut session = quick_session();
    let tab = session.quick_bar_layout(WINDOW.0, WINDOW.1).bounds;
    let layer = session.compose(WINDOW.0, WINDOW.1, &stats);
    let [drawn] = layer.drawn() else {
        panic!("the island alone: {:?}", layer.drawn());
    };
    assert_eq!(
        (
            i64::from(drawn.x),
            i64::from(drawn.y),
            drawn.width,
            drawn.height
        ),
        (i64::from(tab.x), i64::from(tab.y), tab.width, tab.height)
    );
    let revision = layer.revision();
    // Nothing changed: no new pixels to upload.
    let layer = session.compose(WINDOW.0, WINDOW.1, &stats);
    assert_eq!(layer.revision(), revision);

    // With the performance pill: both on the layer.
    session.settings.hud_mode = HudMode::Minimal;
    assert_eq!(session.compose(WINDOW.0, WINDOW.1, &stats).drawn().len(), 2);
    // Hidden again, and the HUD off: the layer is empty.
    session.set_quick_bar_visible(false);
    session.settings.hud_mode = HudMode::Off;
    assert!(
        session
            .compose(WINDOW.0, WINDOW.1, &stats)
            .drawn()
            .is_empty()
    );
}

#[test]
fn the_quick_bar_set_button_opens_the_settings() {
    let mut session = quick_session();
    expand_quick_bar(&mut session);
    let (x, y) = quick_button(&session, crate::quick_bar::QuickButton::Settings);
    assert!(session.quick_bar_press(2, x, y, WINDOW.0, WINDOW.1));
    assert!(!session.is_open(), "the lift acts");
    assert!(session.quick_bar_release(2));
    assert!(session.is_open());
    assert!(
        !session.quick_bar().is_expanded(),
        "the island closes behind it"
    );
    // The island hides under the modal and takes no press.
    assert!(!session.quick_bar_shown());
    assert!(!session.quick_bar_press(3, x, y, WINDOW.0, WINDOW.1));
}

#[test]
fn the_quick_bar_ff_button_toggles_the_fast_forward_latch() {
    let mut session = quick_session();
    expand_quick_bar(&mut session);
    let (x, y) = quick_button(&session, crate::quick_bar::QuickButton::FastForward);
    assert_eq!(session.tick_multiplier(false), 1);
    assert!(session.quick_bar_press(2, x, y, WINDOW.0, WINDOW.1));
    assert!(session.quick_bar_release(2));
    assert!(session.settings().fast_forward_latch);
    assert!(session.tick_multiplier(false) > 1);
    assert!(session.quick_bar().is_expanded(), "it stays open");
    assert!(session.quick_bar_press(2, x, y, WINDOW.0, WINDOW.1));
    assert!(session.quick_bar_release(2));
    assert!(!session.settings().fast_forward_latch);
    assert!(!session.has_unsaved(), "the latch is never saved");
}

#[test]
fn holding_a_quick_bar_key_is_game_input_until_it_is_let_go() {
    use crate::quick_bar::QuickButton;
    use wolf_core::QuickKey;
    let mut session = quick_session();
    session.set_quick_keys(vec![QuickKey::Ctrl, QuickKey::Keyboard(0x1E)]);
    expand_quick_bar(&mut session);
    assert_eq!(
        session.quick_bar_input(),
        wolf_core::InputSnapshot::default()
    );

    let (x, y) = quick_button(&session, QuickButton::Key(QuickKey::Ctrl));
    assert!(session.quick_bar_press(2, x, y, WINDOW.0, WINDOW.1));
    let (x, y) = quick_button(&session, QuickButton::Key(QuickKey::Sub));
    assert!(session.quick_bar_press(3, x, y, WINDOW.0, WINDOW.1));
    let (x, y) = quick_button(&session, QuickButton::Key(QuickKey::Keyboard(0x1E)));
    assert!(session.quick_bar_press(4, x, y, WINDOW.0, WINDOW.1));
    let input = session.quick_bar_input();
    assert!(input.keys.is_held(0x1D), "Left Ctrl");
    assert!(input.sub && input.keys.is_held(0x2A), "Sub");
    assert!(input.keys.is_held(0x1E), "the game's A key");

    assert!(session.quick_bar_release(2));
    assert!(!session.quick_bar_input().keys.is_held(0x1D));
    session.quick_bar_release_all();
    assert_eq!(
        session.quick_bar_input(),
        wolf_core::InputSnapshot::default()
    );
    // A press off the island is the game's.
    assert!(!session.quick_bar_press(5, 10, 10, WINDOW.0, WINDOW.1));
    assert!(!session.quick_bar_release(5));
}

#[test]
fn the_quick_bar_keys_join_the_front_ends_input() {
    use crate::quick_bar::QuickButton;
    use wolf_core::QuickKey;
    let mut session = quick_session();
    session.set_quick_keys(vec![QuickKey::PadButton(5)]);
    expand_quick_bar(&mut session);
    let mut input = wolf_core::InputSnapshot {
        left: true,
        action: true,
        pad_buttons: 0b1,
        ..wolf_core::InputSnapshot::default()
    };
    input.keys.set(0x2C, true);
    let own = input;
    // Nothing held on the island: the input is left as it was.
    session.add_quick_bar_input(&mut input);
    assert_eq!(input, own);

    let (x, y) = quick_button(&session, QuickButton::Key(QuickKey::Ctrl));
    assert!(session.quick_bar_press(2, x, y, WINDOW.0, WINDOW.1));
    let (x, y) = quick_button(&session, QuickButton::Key(QuickKey::PadButton(5)));
    assert!(session.quick_bar_press(3, x, y, WINDOW.0, WINDOW.1));
    session.add_quick_bar_input(&mut input);
    assert!(input.left && input.action, "the front end's own keys stay");
    assert!(input.keys.is_held(0x2C) && input.keys.is_held(0x1D));
    assert_eq!(input.pad_buttons, 0b1_0001, "pad buttons 1 and 5");

    // Hidden (an input box opened): the island holds nothing for the game any more.
    session.set_quick_bar_visible(false);
    let mut input = own;
    session.add_quick_bar_input(&mut input);
    assert_eq!(input, own);
}

/// The volumes the voice is asked to speak at.
#[derive(Debug, Default)]
struct SpokenVolumes(std::rc::Rc<std::cell::RefCell<Vec<Option<i32>>>>);

impl wolf_host::SpeechEngine for SpokenVolumes {
    fn speak(&self, request: &wolf_core::SpeechRequest<'_>) -> bool {
        self.0.borrow_mut().push(request.volume);
        true
    }
}

/// The SE slider reaches command 122 as system variable 102, so the voice's
/// wrapper must not apply it a second time.
#[test]
fn the_sliders_scale_a_spoken_command_once() {
    let mut session = SettingsSession::new(PlayerSettings {
        master_volume: 80,
        se_volume: 50,
        ..PlayerSettings::default()
    });
    let mut host = host();
    session.sync_host(&mut host, false);
    let voice = SpokenVolumes::default();
    let spoken = voice.0.clone();
    host.set_speech_engine(session.wrap_speech(Box::new(voice)));
    let speak = wolf_parsers::EventCommand {
        str_args: vec![wolf_parsers::WolfString::new("<<MS_VOICE_PLAY>>Hi")],
        ..wolf_core::test_support::command(122, &[3_000_000, 0x40200, 0])
    };
    let mut interpreter = wolf_core::EventInterpreter::new();
    let scope = wolf_core::variables::EventScope {
        map_id: 0,
        event_id: 0,
    };
    interpreter.start(scope, &[speak]);
    interpreter.resume(&wolf_core::ControlInput::NONE, &mut host.events.world);
    // 100, under SE 50 %, under master 80 %.
    assert_eq!(*spoken.borrow(), [Some(40)]);
}

#[test]
fn the_smoothness_settings_reach_the_host_at_the_start_and_after_an_edit() {
    let mut session = SettingsSession::new(PlayerSettings {
        frame_interpolation: false,
        subpixel_scrolling: false,
        camera_smoothing: CameraSmoothing::Smooth,
        ..PlayerSettings::default()
    });
    let mut host = host();
    session.sync_host(&mut host, false);
    assert!(!host.frame_interpolation);
    assert!(!host.subpixel_scrolling);
    assert_eq!(host.camera_smoothing, CameraSmoothing::Smooth);

    session.replace_settings(PlayerSettings {
        frame_interpolation: true,
        subpixel_scrolling: true,
        camera_smoothing: CameraSmoothing::Subtle,
        ..PlayerSettings::default()
    });
    session.sync_host(&mut host, false);
    assert!(host.frame_interpolation);
    assert!(host.subpixel_scrolling);
    assert_eq!(host.camera_smoothing, CameraSmoothing::Subtle);
}

/// A copy of the layer kept from the rectangles it reports, as the GPU texture is.
fn follow(layer: &wolf_host::overlay_layer::OverlayLayer, copy: &mut Vec<Color>, seen: &mut u64) {
    use wolf_host::overlay_layer::LayerUpload;
    match layer.upload_since((*seen != 0).then_some(*seen)) {
        LayerUpload::Current => {}
        LayerUpload::Changed(rects) => {
            let stride = layer.size().0 as usize;
            for rect in rects {
                for (row, pixels) in (rect.y..).zip(layer.rows(*rect)) {
                    let start = row as usize * stride + rect.x as usize;
                    copy[start..start + pixels.len()].copy_from_slice(pixels);
                }
            }
        }
        LayerUpload::Whole => layer.pixels().clone_into(copy),
    }
    *seen = layer.revision();
}

#[test]
fn a_pill_brought_up_to_date_in_place_is_the_pill_drawn_anew() {
    let modes = [HudMode::Minimal, HudMode::Standard, HudMode::Detailed];
    let corners = [
        HudCorner::TopLeft,
        HudCorner::TopRight,
        HudCorner::BottomLeft,
        HudCorner::BottomRight,
    ];
    for (w, h) in [(960, 540), (1080, 2400)] {
        let mut session = SettingsSession::new(PlayerSettings::default());
        let (mut copy, mut seen, mut in_place) = (Vec::new(), 0, 0);
        let mut round = 0_u16;
        for mode in modes {
            for corner in corners {
                session.settings.hud_mode = mode;
                session.settings.hud_corner = corner;
                for _ in 0..3 {
                    round += 1;
                    let stats = HudStats {
                        fps: f32::from(61 - round % 40),
                        frame_time_ms: f32::from(round % 23),
                        tick_time_us: u64::from(round) * 37,
                        heap_bytes: (round % 4 != 0).then(|| usize::from(round) << 20),
                        ..HudStats::default()
                    };
                    let layer = session.compose(w, h, &stats);
                    in_place += usize::from(layer.dirty() != layer.drawn());
                    follow(layer, &mut copy, &mut seen);
                    let mut fresh = SettingsSession::new(session.settings.clone());
                    let whole = fresh.compose(w, h, &stats).pixels();
                    let case = format!("{w}x{h} {mode:?} {corner:?} round {round}");
                    assert!(session.layer.pixels() == whole, "{case}");
                    assert!(copy == whole, "{case}: the copy missed a change");
                }
            }
        }
        assert!(in_place > 0, "nothing was brought up to date in place");
    }
}

#[test]
fn a_pill_wider_than_the_window_does_not_spill_into_the_next_row() {
    // A narrow portrait screen: the detailed pill is as wide as the window and starts past its
    // left edge.
    let (w, h) = (1080, 2400);
    let mut session = SettingsSession::new(PlayerSettings {
        hud_mode: HudMode::Detailed,
        hud_corner: HudCorner::TopLeft,
        ..PlayerSettings::default()
    });
    let layer = session.compose(w, h, &HudStats::default());
    let drawn = layer.drawn()[0];
    assert!(drawn.x > 0 && drawn.x + drawn.width == w, "{drawn:?}");
    let spilled = layer
        .pixels()
        .chunks_exact(w as usize)
        .flat_map(|row| &row[..drawn.x as usize])
        .filter(|pixel| pixel.a != 0)
        .count();
    assert_eq!(spilled, 0);
}

#[test]
fn a_return_to_the_title_keeps_the_players_volumes_keys_and_filter() {
    let chosen = PlayerSettings {
        bgm_volume: 30,
        se_volume: 40,
        key_confirm: 144,
        filter_mode: FilterMode::Linear,
        ..PlayerSettings::default()
    };
    let mut session = SettingsSession::new(chosen.clone());
    let mut host = host();
    session.sync_host(&mut host, false);
    host.return_to_title();
    session.sync_host(&mut host, false);
    let kept = session.settings();
    assert_eq!(
        (
            kept.bgm_volume,
            kept.se_volume,
            kept.key_confirm,
            kept.filter_mode
        ),
        (30, 40, 144, FilterMode::Linear)
    );
    assert_eq!(host.events.world.variables.system_var(SYS_BGM_VOLUME), 30);
    assert_eq!(host.events.world.variables.system_var(SYS_SE_VOLUME), 40);
}
