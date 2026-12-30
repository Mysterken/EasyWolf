use super::card::CARD_BLEED;
use super::*;
use crate::settings_overlay::KEY_CHOICES;
use pretty_assertions::assert_eq;
use slint::Model;

const SIZE: (u32, u32) = (960, 540);

fn overlay(settings: &PlayerSettings) -> SlintOverlay {
    let mut overlay = SlintOverlay::new(settings, &[], SettingsTab::Controls);
    overlay.resize(SIZE.0, SIZE.1);
    overlay
}

/// Presses and lifts the pointer at the spot of `which`.
fn tap(overlay: &mut SlintOverlay, which: ModalSpot) {
    overlay.refresh();
    let (x, y) = overlay.spot(which);
    #[allow(clippy::cast_precision_loss)]
    let (x, y) = (x as f32, y as f32);
    overlay.dispatch_pointer(x, y, PointerPhase::Press);
    overlay.dispatch_pointer(x, y, PointerPhase::Release);
}

#[test]
fn what_is_shown_is_read_back_unchanged() {
    let shown = PlayerSettings {
        pad_opacity: 0.35,
        pad_scale: 1.2,
        long_press_ms: 650,
        tap_dash_mode: TapDashMode::AutoFar,
        master_volume: 45,
        bgm_volume: 0,
        fast_forward_speed: 7,
        left_handed: true,
        hud_mode: HudMode::Detailed,
        hud_corner: HudCorner::BottomLeft,
        scale_mode: ScaleMode::Stretch,
        filter_mode: FilterMode::Linear,
        pad_layout: PadLayout::Off,
        developer_options: true,
        ui_scale: 0.85,
        theme_mode: ThemeMode::Light,
        portrait_position: PortraitPosition::Center,
        quick_bar: false,
        probe_taps: false,
        margin_taps: false,
        swipe_step_mm: 11.0,
        ..PlayerSettings::default()
    };
    let mut overlay = overlay(&shown);
    let mut read = PlayerSettings::default();
    // Nothing was edited, so nothing is carried over: a value that sits between steps (an
    // edited file) is not snapped by merely opening the modal.
    overlay.store(&mut read, true);
    assert_eq!(read, PlayerSettings::default());
    let mut again = shown.clone();
    overlay.store(&mut again, true);
    assert_eq!(again, shown);
}

#[test]
fn the_soundfont_choice_lists_the_built_in_one_the_files_and_a_missing_choice() {
    let settings = PlayerSettings {
        soundfont: SoundFontChoice::File("gone.sf2".to_owned()),
        ..PlayerSettings::default()
    };
    let names = soundfont_names(
        &settings,
        &[
            "a.sf2".to_owned(),
            "../escape.sf2".to_owned(),
            "b.sf2".to_owned(),
        ],
    );
    assert_eq!(names, ["Built-in", "a.sf2", "b.sf2", "gone.sf2"]);
    let none = soundfont_names(&PlayerSettings::default(), &[]);
    assert_eq!(none, ["Built-in"]);
}

#[test]
fn the_tap_dash_chips_follow_the_settings_and_edit_them() {
    let mut settings = PlayerSettings::default();
    let mut overlay = overlay(&settings);
    assert_eq!(overlay.ui.get_tap_dash_mode(), 1, "double tap");
    // The chips in their order.
    for (chip, mode) in [
        (2, TapDashMode::AutoFar),
        (0, TapDashMode::Off),
        (1, TapDashMode::DoubleTap),
    ] {
        overlay.ui.set_tap_dash_mode(chip);
        overlay.store(&mut settings, true);
        assert_eq!(settings.tap_dash_mode, mode, "chip {chip}");
        overlay.show(&settings, SettingsTab::Touch, None);
        assert_eq!(overlay.ui.get_tap_dash_mode(), chip);
    }
}

#[test]
fn a_tap_on_a_switch_is_an_edit_and_a_second_one_undoes_it() {
    let mut settings = PlayerSettings::default();
    let mut overlay = overlay(&settings);
    tap(&mut overlay, ModalSpot::LeftHanded);
    overlay.store(&mut settings, true);
    assert!(settings.left_handed);
    tap(&mut overlay, ModalSpot::LeftHanded);
    overlay.store(&mut settings, true);
    assert_eq!(settings, PlayerSettings::default());
}

#[test]
fn the_quick_actions_switch_follows_the_setting_and_edits_it() {
    let mut settings = PlayerSettings::default();
    let mut overlay = overlay(&settings);
    assert!(overlay.ui.get_quick_bar(), "on by default");

    overlay.ui.set_quick_bar(false);
    overlay.store(&mut settings, true);
    assert!(!settings.quick_bar);

    // A settings change made elsewhere reaches the switch.
    settings.quick_bar = true;
    overlay.show(&settings, SettingsTab::Touch, None);
    assert!(overlay.ui.get_quick_bar());
}

#[test]
fn the_probing_margin_and_swipe_controls_follow_the_settings_and_edit_them() {
    let mut settings = PlayerSettings::default();
    let mut overlay = overlay(&settings);
    assert!(
        overlay.ui.get_probe_taps() && overlay.ui.get_margin_taps(),
        "on by default"
    );
    assert_eq!(overlay.ui.get_swipe_step_mm(), 8.0);

    overlay.ui.set_probe_taps(false);
    overlay.ui.set_margin_taps(false);
    // A drag leaves the slider between steps: it lands on the nearest whole millimetre.
    overlay.ui.set_swipe_step_mm(12.4);
    overlay.store(&mut settings, true);
    assert!(!settings.probe_taps && !settings.margin_taps);
    assert_eq!(settings.swipe_step_mm, 12.0);

    // A settings change made elsewhere reaches the controls.
    settings.probe_taps = true;
    settings.swipe_step_mm = 5.0;
    overlay.show(&settings, SettingsTab::Touch, None);
    assert!(overlay.ui.get_probe_taps() && !overlay.ui.get_margin_taps());
    assert_eq!(overlay.ui.get_swipe_step_mm(), 5.0);
}

#[test]
fn the_smoothness_controls_follow_the_settings_and_edit_them() {
    let mut settings = PlayerSettings::default();
    let mut overlay = overlay(&settings);
    assert!(
        overlay.ui.get_frame_interpolation() && overlay.ui.get_subpixel_scrolling(),
        "on by default"
    );
    assert_eq!(overlay.ui.get_camera_smoothing(), 0, "off by default");

    for (at, smoothing) in [
        (2, CameraSmoothing::Smooth),
        (1, CameraSmoothing::Subtle),
        (0, CameraSmoothing::Off),
    ] {
        overlay.ui.set_camera_smoothing(at);
        overlay.store(&mut settings, true);
        assert_eq!(settings.camera_smoothing, smoothing);
    }
    overlay.ui.set_frame_interpolation(false);
    overlay.ui.set_subpixel_scrolling(false);
    overlay.store(&mut settings, true);
    assert!(!settings.frame_interpolation && !settings.subpixel_scrolling);

    // A settings change made elsewhere reaches the controls.
    settings.frame_interpolation = true;
    settings.camera_smoothing = CameraSmoothing::Smooth;
    overlay.show(&settings, SettingsTab::Display, None);
    assert!(overlay.ui.get_frame_interpolation() && !overlay.ui.get_subpixel_scrolling());
    assert_eq!(overlay.ui.get_camera_smoothing(), 2);
}

#[test]
fn the_smoothness_switches_latch_and_the_camera_follow_ticks() {
    let mut settings = PlayerSettings::default();
    let mut overlay = overlay(&settings);
    overlay.take_ui_cues();

    overlay.ui.set_frame_interpolation(false);
    overlay.store(&mut settings, true);
    assert_eq!(overlay.take_ui_cues(), [UiCue::ToggleLatch]);

    overlay.ui.set_subpixel_scrolling(false);
    overlay.store(&mut settings, true);
    assert_eq!(overlay.take_ui_cues(), [UiCue::ToggleLatch]);

    overlay.ui.set_camera_smoothing(1);
    overlay.store(&mut settings, true);
    assert_eq!(overlay.take_ui_cues(), [UiCue::FocusTick]);
}

/// Every tab at a phone's and an unfolded foldable's size, composited over the launcher's
/// canvas and written out when `LAUNCHER_DUMP` names a folder (a look at the layout).
#[test]
fn the_console_settings_are_dumped_for_a_look() {
    let Ok(folder) = std::env::var("LAUNCHER_DUMP") else {
        return;
    };
    let settings = PlayerSettings {
        developer_options: true,
        ..PlayerSettings::default()
    };
    let sound_fonts = vec!["Built-in".to_owned(), "GeneralUser.sf2".to_owned()];
    for (tag, (width, height)) in [
        ("phone", (1080u32, 2400u32)),
        ("foldable", (2156, 2344)),
        ("small", (960, 540)),
    ] {
        for (name, tab) in [
            ("controls", SettingsTab::Controls),
            ("touch", SettingsTab::Touch),
            ("display", SettingsTab::Display),
            ("audio", SettingsTab::Audio),
        ] {
            let mut overlay = SlintOverlay::new(&settings, &sound_fonts, tab);
            overlay.resize(width, height);
            let mut frame = vec![0u32; width as usize * height as usize];
            overlay.render(&mut frame);
            let mut rgb = Vec::with_capacity(frame.len() * 3);
            for pixel in frame {
                let [alpha, red, green, blue] = pixel.to_be_bytes();
                let behind = [0x08u32, 0x09, 0x0c];
                for (channel, back) in [red, green, blue].into_iter().zip(behind) {
                    let covered = u32::from(channel) + back * (255 - u32::from(alpha)) / 255;
                    rgb.push(u8::try_from(covered.min(255)).unwrap());
                }
            }
            let file =
                std::fs::File::create(format!("{folder}/settings_{name}_{tag}.png")).unwrap();
            let mut encoder = png::Encoder::new(file, width, height);
            encoder.set_color(png::ColorType::Rgb);
            encoder.set_depth(png::BitDepth::Eight);
            encoder
                .write_header()
                .unwrap()
                .write_image_data(&rgb)
                .unwrap();
        }
    }
}

/// The frame the modal draws now, in full.
fn frame(overlay: &mut SlintOverlay) -> Vec<u32> {
    let mut frame = vec![0u32; SIZE.0 as usize * SIZE.1 as usize];
    overlay.render(&mut frame);
    frame
}

/// Lets the animations that run finish, and the whole redraw that follows them
/// ([`SlintOverlay::settles_at`]): the clock moves by wall time off the web, so how many steps
/// that takes depends on the machine.
fn settle(overlay: &mut SlintOverlay) {
    for step in 0..100 {
        if step >= 6 && !overlay.is_animating() && overlay.settles_at().is_none() {
            return;
        }
        std::thread::sleep(Duration::from_millis(60));
        overlay.advance(Duration::from_millis(60));
        overlay.refresh();
    }
    panic!("the modal never came to rest");
}

#[test]
fn a_tab_and_a_choice_change_in_the_frame_they_are_drawn_in() {
    let mut overlay = overlay(&PlayerSettings::default());
    overlay.refresh();
    settle(&mut overlay);
    // With the glides off a tab and a choice switch at once: nothing is left to interpolate, so
    // the first frame is the last and no further frame is asked for.
    overlay.ui.set_motion(false);
    overlay.refresh();
    overlay.ui.set_active_tab(2);
    overlay.ui.set_scale_mode(2);
    overlay.ui.set_texture_filter(1);
    assert!(overlay.refresh());
    assert!(!overlay.is_animating());
    std::thread::sleep(Duration::from_millis(150));
    overlay.advance(Duration::from_millis(150));
    // The bar's highlight is placed by the tab once it has changed: one more frame, in which it
    // jumps (no glide), and then nothing.
    overlay.refresh();
    assert!(
        !overlay.is_animating(),
        "a further frame would still be moving"
    );
    settle(&mut overlay);
    assert!(!overlay.refresh(), "with nothing left to draw");
}

#[test]
fn the_glides_start_after_the_first_frame_and_leave_nothing_running_at_rest() {
    let mut overlay = overlay(&PlayerSettings::default());
    assert!(
        !overlay.ui.get_motion(),
        "the first frame is drawn in place"
    );
    assert!(overlay.refresh());
    assert!(!overlay.ui.get_motion(), "and the clock has not ticked yet");
    overlay.advance(Duration::from_millis(1));
    assert!(
        overlay.ui.get_motion(),
        "the glides are on from the tick after"
    );
    settle(&mut overlay);
    assert!(!overlay.is_animating());
    assert!(!overlay.refresh(), "a modal at rest draws nothing");

    // A tab switched to now slides in, and rests when it has arrived.
    overlay.ui.set_active_tab(2);
    assert!(overlay.refresh());
    assert!(overlay.is_animating(), "the page and the pill are moving");
    settle(&mut overlay);
    assert!(!overlay.is_animating(), "and they came to rest");
    assert!(!overlay.refresh(), "with nothing left to draw");
}

#[test]
fn reopening_the_modal_shows_its_tab_in_place_before_the_glides_return() {
    let settings = PlayerSettings::default();
    let mut overlay = overlay(&settings);
    overlay.refresh();
    settle(&mut overlay);
    assert!(overlay.ui.get_motion());
    overlay.reset_for_reopen(&settings, &[], SettingsTab::Audio);
    assert!(!overlay.ui.get_motion(), "off while it opens on its tab");
    assert!(overlay.refresh());
    overlay.advance(Duration::from_millis(1));
    assert!(overlay.ui.get_motion(), "on again after its first frame");
    assert!(!overlay.is_animating(), "nothing glided to the tab");
}

#[test]
fn a_lifted_finger_leaves_no_hover_behind() {
    let mut fresh = overlay(&PlayerSettings::default());
    fresh.refresh();
    settle(&mut fresh);
    let untouched = frame(&mut fresh);
    let mut tapped = overlay(&PlayerSettings::default());
    tap(&mut tapped, ModalSpot::Reset);
    assert_eq!(tapped.take_events(), [SlintEvent::ResetTab]);
    settle(&mut tapped);
    assert!(
        frame(&mut tapped) == untouched,
        "a tint stayed on the button"
    );
}

#[test]
fn the_modal_says_what_it_is_about() {
    let mut overlay = overlay(&PlayerSettings::default());
    assert_eq!(overlay.ui.get_context_eyebrow(), "EASYWOLF SYSTEM");
    assert_eq!(overlay.ui.get_context_title(), "System Settings");
    assert_eq!(
        overlay.ui.get_context_subtitle(),
        "Global defaults applied to all games"
    );
    assert_eq!(overlay.ui.get_return_button_text(), "Close");
    overlay.set_context(
        "GAME OVERRIDE",
        "Game Settings",
        "Sample Game",
        "Return to Launcher",
        true,
    );
    assert_eq!(overlay.ui.get_context_eyebrow(), "GAME OVERRIDE");
    assert_eq!(overlay.ui.get_context_title(), "Game Settings");
    assert_eq!(overlay.ui.get_context_subtitle(), "Sample Game");
    assert_eq!(overlay.ui.get_return_button_text(), "Return to Launcher");
    assert!(overlay.ui.get_show_return_button());
    overlay.set_context("GAME OVERRIDE", "Game Settings", "Sample Game", "", false);
    assert!(!overlay.ui.get_show_return_button());
}

#[test]
fn the_buttons_report_what_was_pressed_once() {
    let mut overlay = overlay(&PlayerSettings::default());
    for (which, event) in [
        (ModalSpot::Return, SlintEvent::ReturnToLauncher),
        (ModalSpot::Reset, SlintEvent::ResetTab),
        (ModalSpot::Close, SlintEvent::Close),
        (ModalSpot::CloseX, SlintEvent::Close),
    ] {
        tap(&mut overlay, which);
        assert_eq!(overlay.take_events(), [event], "{which:?}");
        assert!(overlay.take_events().is_empty());
    }
}

/// The alpha of the pixel at (`x`, `y`) of `frame`, one of the modal's at `SIZE`.
fn alpha_at(frame: &[u32], x: u32, y: u32) -> u32 {
    frame[(y * SIZE.0 + x) as usize] >> 24
}

#[test]
fn the_modal_has_five_tabs_and_the_developer_rows_follow_the_switch_on_the_system_tab() {
    let locked = PlayerSettings::default();
    let unlocked = PlayerSettings {
        developer_options: true,
        ..PlayerSettings::default()
    };
    let mut overlay = SlintOverlay::new(&locked, &[], SettingsTab::System);
    overlay.resize(SIZE.0, SIZE.1);
    assert_eq!(overlay.ui.get_tab_count(), 5);
    // Tall enough that the whole System page shows without scrolling.
    overlay.resize(960, 1800);
    let tall = |overlay: &mut SlintOverlay| {
        let mut frame = vec![0u32; 960 * 1800];
        overlay.render(&mut frame);
        frame
    };
    let without = tall(&mut overlay);
    overlay.show(&unlocked, SettingsTab::System, None);
    assert_ne!(
        tall(&mut overlay),
        without,
        "the developer rows appear under the switch"
    );
    overlay.show(&locked, SettingsTab::System, None);
    assert_eq!(tall(&mut overlay), without, "and go again with the switch");
}

#[test]
fn the_developer_mode_switch_edits_the_setting_without_the_settings_file() {
    let mut settings = PlayerSettings::default();
    let mut overlay = SlintOverlay::new(&settings, &[], SettingsTab::System);
    overlay.set_presentation(SettingsPresentation::SideDrawer);
    overlay.resize(960, 4800);
    overlay.refresh();
    assert!(!overlay.ui.get_developer_options());
    tap(&mut overlay, ModalSpot::DeveloperSwitch);
    assert!(overlay.ui.get_developer_options(), "the press flipped it");
    overlay.store(&mut settings, true);
    assert!(settings.developer_options);
    // The rows it unlocks are there at once, and the panel button reports where it is.
    overlay.advance(Duration::from_millis(16));
    overlay.refresh();
    tap(&mut overlay, ModalSpot::Diagnostic);
    assert_eq!(overlay.take_events(), [SlintEvent::OpenDiagnostic]);
    tap(&mut overlay, ModalSpot::DeveloperSwitch);
    overlay.store(&mut settings, true);
    assert!(!settings.developer_options);
}

#[test]
fn the_display_note_sits_flush_under_diagnostics() {
    let settings = PlayerSettings::default();
    let mut overlay = SlintOverlay::new(&settings, &[], SettingsTab::Display);
    overlay.resize(960, 1800);
    let mut frame = vec![0u32; 960 * 1800];
    overlay.render(&mut frame);
    let gap = |overlay: &SlintOverlay| {
        overlay.ui.get_display_note_y() - overlay.ui.get_diagnostics_end_y()
    };
    assert_eq!(
        gap(&overlay),
        0.0,
        "nothing is between the last card and the note"
    );
    // The developer switch lives on the System tab: turning it on moves nothing here.
    let unlocked = PlayerSettings {
        developer_options: true,
        ..PlayerSettings::default()
    };
    overlay.show(&unlocked, SettingsTab::Display, None);
    overlay.render(&mut frame);
    assert_eq!(gap(&overlay), 0.0, "the Display tab has no developer rows");
}

fn about(updates: bool) -> About {
    About {
        version: "0.1.0".to_owned(),
        links: true,
        updates,
    }
}

/// A System tab in a window tall enough to show all of it.
fn display_tab() -> SlintOverlay {
    let mut overlay = SlintOverlay::new(&PlayerSettings::default(), &[], SettingsTab::System);
    // A drawer is as high as the window; a dialog would stop at 680 logical pixels.
    overlay.set_presentation(SettingsPresentation::SideDrawer);
    overlay.resize(960, 4800);
    overlay
}

#[test]
fn the_about_section_names_the_version_and_opens_the_repository_and_the_check() {
    let mut overlay = display_tab();
    overlay.set_about(Some(&about(true)));
    overlay.refresh();
    assert_eq!(overlay.ui.get_app_version(), "0.1.0");
    tap(&mut overlay, ModalSpot::Repository);
    assert_eq!(overlay.take_events(), [SlintEvent::OpenRepository]);
    tap(&mut overlay, ModalSpot::CheckUpdates);
    assert_eq!(overlay.take_events(), [SlintEvent::CheckForUpdates]);
}

#[test]
fn a_front_end_that_cannot_check_shows_no_check_row() {
    let mut overlay = display_tab();
    overlay.set_about(Some(&about(false)));
    overlay.refresh();
    let with_check = {
        let mut other = display_tab();
        other.set_about(Some(&about(true)));
        other.refresh();
        other.ui.get_check_row_shown()
    };
    assert!(with_check);
    assert!(!overlay.ui.get_check_row_shown());
    assert!(overlay.ui.get_about_shown(), "the version still shows");
}

#[test]
fn the_automatic_update_check_switch_shows_and_edits_the_setting() {
    let mut settings = PlayerSettings::default();
    let mut overlay = display_tab();
    overlay.show(&settings, SettingsTab::System, None);
    assert!(overlay.ui.get_auto_check_updates(), "on by default");
    overlay.ui.set_auto_check_updates(false);
    overlay.store(&mut settings, true);
    assert!(!settings.auto_check_updates);
    // The check time is the app's, not an edit of the modal.
    assert_eq!(settings.last_update_check_epoch, 0);
    // A settings change from outside is shown.
    settings.auto_check_updates = true;
    overlay.show(&settings, SettingsTab::System, None);
    assert!(overlay.ui.get_auto_check_updates());
}

#[test]
fn no_about_means_no_section() {
    let mut overlay = display_tab();
    overlay.refresh();
    assert!(!overlay.ui.get_about_shown(), "nothing set, nothing shown");
    overlay.set_about(Some(&about(true)));
    overlay.refresh();
    assert!(overlay.ui.get_about_shown());
    overlay.set_about(None);
    overlay.refresh();
    assert!(!overlay.ui.get_about_shown());
}

#[test]
fn a_newer_release_shows_a_banner_that_opens_its_page() {
    use wolf_host::update_check::{Release, UpdateStatus};
    let mut overlay = display_tab();
    overlay.set_about(Some(&about(true)));
    overlay.refresh();
    assert!(!overlay.ui.get_update_available());
    overlay.set_update_status(&UpdateStatus::Available(Release {
        tag: "v0.2.0".to_owned(),
    }));
    overlay.refresh();
    // The row is new: its button reports where it stands once the frame has settled.
    overlay.advance(Duration::from_millis(16));
    overlay.refresh();
    assert!(overlay.ui.get_update_available());
    assert_eq!(
        overlay.ui.get_update_banner(),
        "EasyWolf v0.2.0 is available!"
    );
    tap(&mut overlay, ModalSpot::ViewRelease);
    assert_eq!(overlay.take_events(), [SlintEvent::ViewRelease]);
    overlay.set_update_status(&UpdateStatus::UpToDate);
    overlay.refresh();
    assert!(!overlay.ui.get_update_available());
    assert_eq!(overlay.ui.get_update_status(), 2);
}

#[test]
fn the_check_reports_its_progress_in_the_row() {
    use wolf_host::update_check::UpdateStatus;
    let mut overlay = display_tab();
    overlay.set_about(Some(&about(true)));
    for (status, shown) in [
        (UpdateStatus::Unknown, 0),
        (UpdateStatus::Checking, 1),
        (UpdateStatus::UpToDate, 2),
        (UpdateStatus::Failed, 4),
    ] {
        overlay.set_update_status(&status);
        assert_eq!(overlay.ui.get_update_status(), shown, "{status:?}");
    }
}

#[test]
fn a_place_past_the_last_tab_falls_back_to_the_first() {
    let mut overlay = SlintOverlay::new(&PlayerSettings::default(), &[], SettingsTab::Audio);
    overlay.resize(SIZE.0, SIZE.1);
    let mut settings = PlayerSettings::default();
    // The fourth place is Audio, the fifth System, and a place past it falls back to the first
    // tab.
    overlay.ui.set_active_tab(3);
    assert_eq!(overlay.store(&mut settings, false), SettingsTab::Audio);
    overlay.ui.set_active_tab(4);
    assert_eq!(overlay.store(&mut settings, false), SettingsTab::System);
    overlay.ui.set_active_tab(5);
    assert_eq!(overlay.store(&mut settings, false), SettingsTab::Controls);
}

#[test]
fn a_drawer_hugs_the_right_edge_and_a_dialog_floats_in_the_middle() {
    let mut overlay = overlay(&PlayerSettings::default());
    assert_eq!(overlay.presentation(), SettingsPresentation::CenteredModal);
    // The top right corner of the window: backdrop around a dialog.
    let dialog = frame(&mut overlay);
    assert!(alpha_at(&dialog, SIZE.0 - 2, 2) < 255);
    assert_eq!(alpha_at(&dialog, SIZE.0 / 2, SIZE.1 / 2), 255);
    overlay.set_presentation(SettingsPresentation::SideDrawer);
    overlay.settle_drawer_open();
    assert_eq!(overlay.presentation(), SettingsPresentation::SideDrawer);
    let drawer = frame(&mut overlay);
    assert_eq!(
        alpha_at(&drawer, SIZE.0 - 2, 2),
        255,
        "the drawer is as high as the window"
    );
    assert_eq!(alpha_at(&drawer, SIZE.0 - 2, SIZE.1 - 2), 255);
    assert!(
        alpha_at(&drawer, 4, SIZE.1 / 2) < 255,
        "the game shows at the left"
    );
    overlay.set_presentation(SettingsPresentation::CenteredModal);
    assert!(alpha_at(&frame(&mut overlay), SIZE.0 - 2, 2) < 255);
}

#[test]
fn a_press_outside_closes_a_dialog_and_a_drawer_alike() {
    let mut overlay = overlay(&PlayerSettings::default());
    for mode in [
        SettingsPresentation::CenteredModal,
        SettingsPresentation::SideDrawer,
    ] {
        overlay.set_presentation(mode);
        overlay.settle_drawer_open();
        tap(&mut overlay, ModalSpot::Outside);
        assert_eq!(overlay.take_events(), [SlintEvent::Close], "{mode:?}");
    }
}

#[test]
fn the_back_hint_is_for_a_keyboard_or_a_pad() {
    let mut overlay = overlay(&PlayerSettings::default());
    let bare = frame(&mut overlay);
    overlay.set_show_key_hints(true);
    assert_ne!(frame(&mut overlay), bare, "[B] BACK shows");
    overlay.set_show_key_hints(false);
    assert_eq!(frame(&mut overlay), bare);
}

#[test]
fn a_press_on_the_card_is_not_a_press_on_the_backdrop() {
    let mut overlay = overlay(&PlayerSettings::default());
    overlay.refresh();
    // The middle of the card holds no widget of its own.
    overlay.dispatch_pointer(480.0, 330.0, PointerPhase::Press);
    overlay.dispatch_pointer(480.0, 330.0, PointerPhase::Release);
    assert!(!overlay.take_events().contains(&SlintEvent::Close));
    // A corner of the window is the backdrop.
    overlay.dispatch_pointer(4.0, 4.0, PointerPhase::Press);
    overlay.dispatch_pointer(4.0, 4.0, PointerPhase::Release);
    assert_eq!(overlay.take_events(), [SlintEvent::Close]);
}

#[test]
fn a_slider_dragged_in_small_moves_keeps_going_and_settles_on_a_step_at_the_lift() {
    let mut settings = PlayerSettings::default();
    let mut overlay = overlay(&settings);
    overlay.refresh();
    let (left, y) = overlay.spot(ModalSpot::OpacityLeft);
    let (right, _) = overlay.spot(ModalSpot::OpacityRight);
    #[allow(clippy::cast_precision_loss)]
    let (y, mut x) = (y as f32, left as f32);
    overlay.dispatch_pointer(x, y, PointerPhase::Press);
    // The page scrolls, and a scrolling page holds a press back for a moment (to tell a drag of
    // the page from a touch of a control) before it reaches the slider.
    std::thread::sleep(Duration::from_millis(150));
    overlay.advance(Duration::from_millis(150));
    #[allow(clippy::cast_precision_loss)]
    while x < right as f32 {
        x += 3.0;
        overlay.dispatch_pointer(x, y, PointerPhase::Move);
        overlay.store(&mut settings, false);
    }
    assert!(settings.pad_opacity > 0.9, "{}", settings.pad_opacity);
    overlay.dispatch_pointer(x, y, PointerPhase::Release);
    overlay.store(&mut settings, true);
    let steps = settings.pad_opacity * 20.0;
    assert!(
        (steps - steps.round()).abs() < 1e-3,
        "{}",
        settings.pad_opacity
    );
    assert!((overlay.shown_master_volume() - 1.0).abs() < 1e-6);
}

#[test]
fn the_fast_forward_slider_belongs_to_the_system_tab_and_follows_a_drag() {
    assert_eq!(SliderKind::FastForward.tab(), SettingsTab::System);
    let mut settings = PlayerSettings {
        developer_options: true,
        fast_forward_speed: 2,
        ..PlayerSettings::default()
    };
    let mut overlay = SlintOverlay::new(&settings, &[], SettingsTab::System);
    overlay.set_presentation(SettingsPresentation::SideDrawer);
    overlay.resize(960, 4800);
    overlay.settle_drawer_open();
    overlay.refresh();
    overlay.advance(Duration::from_millis(16));
    overlay.refresh();
    let track = overlay.ui.get_fast_forward_track();
    assert!(track.right > track.left, "the tile reports its track");
    let scale = overlay.scale;
    // A press at the far end of the track sets the top speed, as the slider itself would.
    overlay.dispatch_pointer(
        (track.right - SLIDER_INSET) * scale,
        track.y * scale,
        PointerPhase::Press,
    );
    overlay.dispatch_pointer(
        (track.right - SLIDER_INSET) * scale,
        track.y * scale,
        PointerPhase::Release,
    );
    overlay.store(&mut settings, true);
    assert_eq!(settings.fast_forward_speed, 10);
    // On another tab the same spot is no slider.
    overlay.show(&settings, SettingsTab::Display, None);
    assert!(overlay.slider_at(track.left + 20.0, track.y).is_none());
}

#[test]
fn the_frame_has_a_translucent_backdrop_that_does_not_darken_with_each_draw() {
    let mut overlay = overlay(&PlayerSettings::default());
    let mut frame = vec![0u32; (SIZE.0 * SIZE.1) as usize];
    assert!(overlay.render(&mut frame), "the first frame is drawn");
    let corner = frame[0];
    // Premultiplied 0xAARRGGBB: the backdrop is black at a partial alpha.
    assert_eq!(corner & 0x00ff_ffff, 0);
    let alpha = corner >> 24;
    assert!(alpha > 0 && alpha < 255, "{alpha}");
    assert!(
        !overlay.render(&mut frame),
        "nothing changed, nothing is drawn"
    );

    // A change draws again over a cleared buffer, and the backdrop is as it was.
    tap(&mut overlay, ModalSpot::LeftHanded);
    assert!(overlay.render(&mut frame));
    assert_eq!(frame[0], corner);
    // The card is nearly opaque slate; the layer form is the same premultiplied pixels.
    let mut colors = vec![Color::TRANSPARENT; frame.len()];
    overlay.copy_to_layer(&mut colors);
    assert_eq!(colors[0].a, u8::try_from(alpha).unwrap());
    let middle = colors[(SIZE.1 as usize / 2) * SIZE.0 as usize + 40];
    assert_eq!(middle.a, colors[0].a, "outside the card it is the backdrop");
}

#[test]
fn the_layer_takes_the_frame_as_it_was_drawn_premultiplied() {
    let mut overlay = overlay(&PlayerSettings::default());
    let mut frame = vec![0u32; (SIZE.0 * SIZE.1) as usize];
    assert!(overlay.render(&mut frame));
    let mut colors = vec![Color::TRANSPARENT; frame.len()];
    overlay.copy_to_layer(&mut colors);
    assert!(!overlay.has_fresh_frame(), "copying takes the frame");
    let translucent = frame
        .iter()
        .filter(|p| !matches!(*p >> 24, 0 | 255))
        .count();
    assert!(
        translucent > 0,
        "the backdrop and the card edge are partly clear"
    );
    for (at, (color, packed)) in colors.iter().zip(&frame).enumerate() {
        // The same bytes, not a division of them: a straight-alpha layer would differ in
        // every translucent pixel.
        assert_eq!(color.to_u32_argb(), *packed, "pixel {at}");
        assert!(color.r <= color.a && color.g <= color.a && color.b <= color.a);
    }
}

#[test]
fn the_library_settings_are_a_drawer_on_a_wide_window_and_a_dialog_on_a_narrow_one() {
    use SettingsPresentation::{CenteredModal, SideDrawer};
    // A landscape phone, a desktop window and an unfolded foldable are wide.
    assert_eq!(
        SettingsPresentation::for_library(2400, 1080, 1.0),
        SideDrawer
    );
    assert_eq!(
        SettingsPresentation::for_library(1280, 720, 1.0),
        SideDrawer
    );
    assert_eq!(
        SettingsPresentation::for_library(2560, 1600, 1.0),
        SideDrawer
    );
    // A near-square foldable is 680 logical pixels across at the default size, just short of
    // the 700 a drawer needs; the Small size makes room for one.
    assert_eq!(
        SettingsPresentation::for_library(2156, 2344, 1.0),
        CenteredModal
    );
    assert_eq!(
        SettingsPresentation::for_library(2156, 2344, 0.85),
        SideDrawer
    );
    // A portrait phone is narrow: 1080 x 2400 is 440 logical pixels across.
    assert_eq!(
        SettingsPresentation::for_library(1080, 2400, 1.0),
        CenteredModal
    );
    // Too tall for its width, however wide it is in logical pixels.
    assert_eq!(
        SettingsPresentation::for_library(1000, 1300, 1.0),
        CenteredModal
    );
    assert_eq!(SettingsPresentation::for_library(0, 0, 1.0), CenteredModal);
}

#[test]
fn a_resize_draws_the_modal_again_and_the_scale_follows_the_short_side() {
    let mut overlay = overlay(&PlayerSettings::default());
    let mut frame = vec![0u32; (SIZE.0 * SIZE.1) as usize];
    assert!(overlay.render(&mut frame));
    overlay.resize(SIZE.0, SIZE.1);
    assert!(!overlay.render(&mut frame), "the same size is left alone");
    overlay.resize(1060, 2376);
    assert_eq!(overlay.size(), (1060, 2376));
    assert!((overlay.scale - 1060.0 / LOGICAL_PHONE_SHORT_SIDE).abs() < 1e-3);
    let mut tall = vec![0u32; 1060 * 2376];
    assert!(overlay.render(&mut tall));
}

#[test]
fn each_form_factor_gets_a_canvas_of_its_own_proportions() {
    let normal = 1.0;
    // A dense phone, in portrait or landscape: a logical short side of 440.
    assert!((scale_for(1080, 2400, normal) - 1080.0 / 440.0).abs() < 1e-3);
    assert!((scale_for(2400, 1080, normal) - 1080.0 / 440.0).abs() < 1e-3);
    // The unfolded foldable and a tablet: 680.
    assert!((scale_for(2156, 2344, normal) - 2156.0 / 680.0).abs() < 1e-3);
    assert!((scale_for(1000, 1000, normal) - 1000.0 / 680.0).abs() < 1e-3);
    // A small window keeps one logical pixel to a pixel up to twice that.
    assert!((scale_for(960, 540, normal) - 540.0 / 520.0).abs() < 1e-3);
    assert_eq!(scale_for(640, 480, normal), 1.0);
    assert_eq!(scale_for(1600, 880, normal), 880.0 / 520.0);
    // The edge between a phone's aspect and a tablet's.
    assert!((scale_for(1000, 1700, normal) - 1000.0 / 440.0).abs() < 1e-3);
    assert!((scale_for(1000, 1690, normal) - 1000.0 / 680.0).abs() < 1e-3);
}

#[test]
fn a_desktop_monitor_is_not_laid_out_as_a_phone() {
    let normal = 1.0;
    // The guess from the window takes a 1080p monitor for a dense landscape phone: 2.45x.
    assert!((scale_with(UiPreset::Adaptive, 1920, 1080, normal) - 1080.0 / 440.0).abs() < 1e-3);
    // The desktop preset lays it out at a logical short side of 720, whatever the monitor.
    let desktop = |width, height| scale_with(UiPreset::Desktop, width, height, normal);
    assert!((desktop(1920, 1080) - 1.5).abs() < 1e-3);
    assert!((desktop(2560, 1440) - 2.0).abs() < 1e-3);
    assert!((desktop(3840, 2160) - 3.0).abs() < 1e-3);
    // An ultrawide or a 16:10 panel follows its short side, not its shape.
    assert!((desktop(3440, 1440) - 2.0).abs() < 1e-3);
    assert!((desktop(1920, 1200) - 1200.0 / 720.0).abs() < 1e-3);
    // A window up to the logical side is not shrunk, and the factor never goes below 1:1.
    assert_eq!(desktop(640, 480), 1.0);
    assert_eq!(desktop(1280, 720), 1.0);
    assert_eq!(desktop(0, 720), 1.0);
    // The player's factor and the ceiling still apply.
    assert!(
        (scale_with(UiPreset::Desktop, 1920, 1080, 1.2) - 1.8).abs() < 1e-3,
        "1.5 x 1.2"
    );
    assert_eq!(scale_with(UiPreset::Desktop, 7680, 4320, 1.2), 4.5);
}

#[test]
fn the_preset_defaults_to_the_guess_from_the_window() {
    // No test sets the process-wide preset, so the touch front ends' behavior is the default.
    assert_eq!(UiPreset::default(), UiPreset::Adaptive);
    assert_eq!(ui_preset(), UiPreset::Adaptive);
}

#[test]
fn the_player_factor_applies_and_the_result_fits_the_window() {
    let base = scale_for(2156, 2344, 1.0);
    assert!((scale_for(2156, 2344, 0.85) - base * 0.85).abs() < 1e-3);
    assert!((scale_for(2156, 2344, 1.2) - base * 1.2).abs() < 1e-3);
    // A factor off the presets snaps to the nearest one: Small, Medium or Large.
    for (factor, preset) in [
        (0.0, 0.85),
        (0.75, 0.85),
        (0.92, 0.85),
        (0.95, 1.0),
        (1.1, 1.0),
        (1.15, 1.2),
        (1.5, 1.2),
        (9.0, 1.2),
        (f32::NAN, 1.0),
    ] {
        assert_eq!(
            scale_for(2156, 2344, factor),
            scale_for(2156, 2344, preset),
            "{factor}"
        );
    }
    // A tiny window keeps a canvas the modal fits in; a huge one stops growing.
    assert_eq!(scale_for(200, 100, 0.85), 0.5);
    assert_eq!(scale_for(2000, 4000, 1.2), 4.5);
    assert_eq!(scale_for(0, 10, 1.0), 1.0);
}

#[test]
fn picking_a_ui_size_resizes_the_modal_and_is_carried_into_the_settings() {
    let mut settings = PlayerSettings::default();
    let mut overlay = SlintOverlay::new(&settings, &[], SettingsTab::Display);
    overlay.resize(1060, 2376);
    assert_eq!(overlay.ui.get_ui_size(), 1, "Medium");
    let before = overlay.scale;
    // The player's pick, as the component holds it: Large.
    overlay.ui.set_ui_size(2);
    overlay.store(&mut settings, true);
    assert_eq!(settings.ui_scale, 1.2);
    assert!((overlay.scale - before * 1.2).abs() < 1e-3);
    assert!(overlay.has_fresh_frame(), "the modal is drawn again");
    overlay.ui.set_portrait_position(1);
    overlay.store(&mut settings, true);
    assert_eq!(settings.portrait_position, PortraitPosition::Center);
    // A reset from outside is shown and the scale follows it.
    settings.ui_scale = 0.85;
    overlay.show(&settings, SettingsTab::Display, None);
    assert_eq!(overlay.ui.get_ui_size(), 0, "Small");
    assert!((overlay.scale - before * 0.85).abs() < 1e-3);
    // A factor off the presets (an old settings file's) shows as the nearest size.
    settings.ui_scale = 1.4;
    overlay.show(&settings, SettingsTab::Display, None);
    assert_eq!(overlay.ui.get_ui_size(), 2, "Large");
}

#[test]
fn each_ui_size_selects_its_chip_and_a_picked_chip_lands_on_its_preset() {
    let mut settings = PlayerSettings::default();
    let mut overlay = SlintOverlay::new(&settings, &[], SettingsTab::Display);
    overlay.resize(1060, 2376);
    for (chip, scale) in [(0, 0.85f32), (1, 1.0), (2, 1.2)] {
        settings.ui_scale = scale;
        // Row 5, the UI Size row, has the pad's ring.
        overlay.show(&settings, SettingsTab::Display, Some(5));
        assert_eq!(overlay.ui.get_ui_size(), chip, "{scale}");
        assert_eq!(overlay.ui.get_focused_row(), 5);
        assert!((overlay.scale - scale_for(1060, 2376, scale)).abs() < 1e-3);
    }
    for (chip, scale) in [(0, 0.85f32), (2, 1.2), (1, 1.0)] {
        overlay.ui.set_ui_size(chip);
        overlay.store(&mut settings, true);
        assert_eq!(settings.ui_scale, scale, "chip {chip}");
    }
    // A chip the component has no option for is ignored.
    overlay.ui.set_ui_size(7);
    overlay.store(&mut settings, true);
    assert_eq!(settings.ui_scale, 1.0);
}

#[test]
fn a_drag_on_the_page_between_the_rows_scrolls_it() {
    // A window short enough that the Display page does not fit the card.
    let mut overlay = SlintOverlay::new(&PlayerSettings::default(), &[], SettingsTab::Display);
    overlay.resize(1280, 400);
    let mut before = vec![0u32; 1280 * 400];
    assert!(overlay.render(&mut before));
    // A finger drags up over the page from its left padding, where no widget lies: the
    // drawer is the right 480 pixels of the window, and its page pads 12 from its edge.
    let (x, mut y) = (1280.0 - 480.0 + 6.0, 280.0);
    overlay.dispatch_pointer(x, y, PointerPhase::Press);
    overlay.advance(Duration::from_millis(16));
    while y > 120.0 {
        y -= 10.0;
        overlay.dispatch_pointer(x, y, PointerPhase::Move);
        overlay.advance(Duration::from_millis(16));
    }
    overlay.dispatch_pointer(x, y, PointerPhase::Release);
    let mut after = vec![0u32; 1280 * 400];
    assert!(overlay.render(&mut after), "the page moved");
    assert!(before != after);
    // The drag was a scroll, not a press on anything.
    assert!(overlay.take_events().is_empty());
}

#[test]
fn cycling_the_ui_scale_keeps_the_backdrop_full_size_and_the_render_inside_the_buffer() {
    let mut settings = PlayerSettings::default();
    let mut overlay = SlintOverlay::new(&settings, &[], SettingsTab::Display);
    // A drawer, whose card reaches the bottom-right corner.
    overlay.set_presentation(SettingsPresentation::SideDrawer);
    overlay.settle_drawer_open();
    let (width, height) = (1060, 2376);
    overlay.resize(width, height);
    let mut frame = vec![0u32; width as usize * height as usize];
    assert!(overlay.render(&mut frame));
    let backdrop = frame[0];
    assert!(backdrop >> 24 > 0, "the backdrop is drawn");
    let last = frame.len() - 1;
    for pick in [1.0, 0.85, 1.2, 0.85, 1.0, 1.2] {
        settings.ui_scale = pick;
        let before = overlay.scale;
        overlay.show(&settings, SettingsTab::Display, None);
        let changed = (scale_for(width, height, pick) - before).abs() > f32::EPSILON;
        assert_eq!(
            overlay.render(&mut frame),
            changed,
            "{pick:?} redraws on a change"
        );
        // The scale went through, the buffer did not change, and the backdrop still reaches
        // the top-left corner of it (it used to shrink towards it); the drawer, at the right
        // edge, is what fills the bottom-right one.
        let wanted = scale_for(width, height, pick);
        assert!((overlay.scale - wanted).abs() < 1e-3, "{pick:?}");
        assert_eq!(overlay.size(), (width, height));
        assert_eq!(frame[0], backdrop, "{pick:?} top-left corner");
        assert_ne!(frame[last], backdrop, "{pick:?} bottom-right corner");
    }
}

/// A slider is the host's from the press: it takes the value at once, follows the pointer
/// wherever it drifts across the page, and the page never scrolls under it.
#[test]
fn a_slider_takes_the_press_and_the_drag_at_once_and_the_page_never_sees_them() {
    let mut overlay = overlay(&PlayerSettings::default());
    overlay.refresh();
    let (left, y) = overlay.spot(ModalSpot::OpacityLeft);
    let (right, _) = overlay.spot(ModalSpot::OpacityRight);
    #[allow(clippy::cast_precision_loss)]
    let (left, right, y) = (left as f32, right as f32, y as f32);
    // No time passes between the events: no 100 ms for a scroll to be told from a press.
    overlay.dispatch_pointer(right, y, PointerPhase::Press);
    assert!(
        (overlay.ui.get_pad_opacity() - 1.0).abs() < 1e-6,
        "at the press"
    );
    let before = overlay.ui.get_pad_scale();
    overlay.dispatch_pointer(left, y + 150.0, PointerPhase::Move);
    assert!(
        (overlay.ui.get_pad_opacity() - 0.1).abs() < 1e-6,
        "across the page too"
    );
    overlay.dispatch_pointer((left + right) / 2.0, y - 150.0, PointerPhase::Move);
    let middle = overlay.ui.get_pad_opacity();
    assert!(middle > 0.4 && middle < 0.7, "{middle}");
    overlay.dispatch_pointer((left + right) / 2.0, y, PointerPhase::Release);
    assert_eq!(overlay.ui.get_pad_scale(), before, "no other slider moved");
    assert!(overlay.take_events().is_empty());
    // The page stayed where it was.
    let (_, after) = overlay.spot(ModalSpot::OpacityLeft);
    #[allow(clippy::cast_precision_loss)]
    let after = after as f32;
    assert_eq!(after, y);
}

#[test]
fn the_wheel_scrolls_the_page_under_the_pointer() {
    let mut overlay = SlintOverlay::new(&PlayerSettings::default(), &[], SettingsTab::Display);
    overlay.resize(960, 540);
    let mut before = vec![0u32; 960 * 540];
    assert!(overlay.render(&mut before));
    assert!(overlay.scroll(480, 300, 0.0, -300.0));
    let mut after = vec![0u32; 960 * 540];
    assert!(overlay.render(&mut after), "the page moved");
    assert!(before != after);
    // Back up: the page returns to where it was.
    assert!(overlay.scroll(480, 300, 0.0, 3000.0));
    let mut again = vec![0u32; 960 * 540];
    overlay.render(&mut again);
    assert!(again == before);
    assert!(overlay.take_events().is_empty());
    // Nothing to take it before the modal has a size.
    let mut unsized_overlay =
        SlintOverlay::new(&PlayerSettings::default(), &[], SettingsTab::Display);
    assert!(!unsized_overlay.scroll(1, 1, 0.0, -10.0));
}

#[test]
fn a_drawer_slides_in_and_out_over_a_moment() {
    let mut overlay = overlay(&PlayerSettings::default());
    overlay.set_presentation(SettingsPresentation::SideDrawer);
    assert_eq!(overlay.drawer_progress(), 0.0);
    assert!(overlay.is_animating());
    std::thread::sleep(Duration::from_millis(30));
    overlay.advance(Duration::from_millis(16));
    let half = overlay.drawer_progress();
    assert!(half > 0.1 && half <= 1.0, "{half}");
    std::thread::sleep(Duration::from_millis(150));
    overlay.advance(Duration::from_millis(16));
    assert_eq!(overlay.drawer_progress(), 1.0);
    assert!(!overlay.has_closed() && !overlay.is_closing());
    // Out again: it is going until the slide is done.
    assert!(overlay.begin_close());
    assert!(overlay.is_closing() && !overlay.has_closed());
    assert!(!overlay.begin_close(), "once");
    std::thread::sleep(Duration::from_millis(200));
    overlay.advance(Duration::from_millis(16));
    assert_eq!(overlay.drawer_progress(), 0.0);
    assert!(overlay.has_closed());
    // A dialog goes at once: there is no slide to wait for.
    let mut dialog = SlintOverlay::new(&PlayerSettings::default(), &[], SettingsTab::Controls);
    dialog.resize(SIZE.0, SIZE.1);
    assert!(!dialog.begin_close());
}

/// A touch on a drawer that is coming in is aimed at where it will be, so a press at once
/// after opening reaches what it aims at.
#[test]
fn a_touch_on_a_drawer_still_coming_in_lands_where_it_will_be() {
    let mut overlay = overlay(&PlayerSettings::default());
    overlay.set_presentation(SettingsPresentation::SideDrawer);
    assert_eq!(overlay.drawer_progress(), 0.0);
    tap(&mut overlay, ModalSpot::LeftHanded);
    assert_eq!(overlay.drawer_progress(), 1.0);
    assert!(overlay.ui.get_left_handed());
}

#[test]
fn a_swipe_to_the_right_closes_a_drawer_and_a_vertical_one_does_not() {
    let mut overlay = overlay(&PlayerSettings::default());
    overlay.set_presentation(SettingsPresentation::SideDrawer);
    overlay.settle_drawer_open();
    overlay.refresh();
    // Below the bar of tabs, which a swipe cannot start from.
    let (x, y) = (SIZE.0 as f32 - 300.0, SWIPE_EXCLUDED_TOP + 20.0);
    overlay.dispatch_pointer(x, y, PointerPhase::Press);
    overlay.dispatch_pointer(x + 60.0, y + 2.0, PointerPhase::Move);
    assert!(overlay.take_events().is_empty(), "too short");
    overlay.dispatch_pointer(x + 20.0, y + 200.0, PointerPhase::Move);
    overlay.dispatch_pointer(x + 120.0, y + 200.0, PointerPhase::Move);
    assert!(overlay.take_events().is_empty(), "mostly down is a scroll");
    overlay.dispatch_pointer(x + 120.0, y + 200.0, PointerPhase::Release);
    overlay.dispatch_pointer(x, y, PointerPhase::Press);
    overlay.dispatch_pointer(x + 100.0, y + 60.0, PointerPhase::Move);
    assert!(overlay.take_events().is_empty(), "too slanted");
    overlay.dispatch_pointer(x + 200.0, y + 20.0, PointerPhase::Move);
    assert_eq!(overlay.take_events(), [SlintEvent::Close]);
    overlay.dispatch_pointer(x + 220.0, y + 20.0, PointerPhase::Release);
    assert!(overlay.take_events().is_empty(), "one close for one swipe");
    // A dialog has no such swipe.
    let mut dialog = SlintOverlay::new(&PlayerSettings::default(), &[], SettingsTab::Controls);
    dialog.resize(SIZE.0, SIZE.1);
    dialog.refresh();
    dialog.dispatch_pointer(x, y + 80.0, PointerPhase::Press);
    dialog.dispatch_pointer(x + 200.0, y + 80.0, PointerPhase::Move);
    assert!(dialog.take_events().is_empty());
}

/// The bounding box `(left, top, right, bottom)` of what differs between two frames.
#[allow(clippy::cast_possible_truncation)]
fn changed_box(before: &[u32], after: &[u32]) -> Option<(u32, u32, u32, u32)> {
    let mut found: Option<(u32, u32, u32, u32)> = None;
    for (at, (a, b)) in before.iter().zip(after).enumerate() {
        if a != b {
            let (x, y) = (at as u32 % SIZE.0, at as u32 / SIZE.0);
            found = Some(found.map_or((x, y, x, y), |(l, t, r, bt)| {
                (l.min(x), t.min(y), r.max(x), bt.max(y))
            }));
        }
    }
    found
}

#[test]
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn the_selected_row_gets_a_ring_that_moves_nothing() {
    let settings = PlayerSettings::default();
    let mut overlay = overlay(&settings);
    let plain = frame(&mut overlay);
    let track = overlay.ui.get_pad_opacity_track();
    let (before_left, before_scale) = (
        overlay.spot(ModalSpot::OpacityLeft),
        overlay.ui.get_pad_scale_track(),
    );

    // Row 3 of the Controls tab is Pad Opacity.
    overlay.show(&settings, SettingsTab::Controls, Some(3));
    // The frames number the rows with the hidden one counted.
    assert_eq!(overlay.ui.get_focused_row(), 4);
    let ringed = frame(&mut overlay);
    let (left, top, right, bottom) = changed_box(&plain, &ringed).expect("a ring is drawn");
    // Around the opacity slider and nothing else: the row above and the one below are not touched.
    let (slider_y, scale_y) = (track.y as u32, before_scale.y as u32);
    assert!(
        top < slider_y && slider_y < bottom,
        "{top}..{bottom} holds {slider_y}"
    );
    assert!(
        bottom < scale_y,
        "the ring ends above the next row's slider: {bottom} < {scale_y}"
    );
    assert!(right - left > 100, "the ring is as wide as the slider");
    // The ring is drawn over the layout: no row moved.
    assert_eq!(overlay.spot(ModalSpot::OpacityLeft), before_left);
    assert_eq!(overlay.ui.get_pad_scale_track().y, before_scale.y);

    // No row, no ring: the first frame again.
    overlay.show(&settings, SettingsTab::Controls, None);
    assert_eq!(overlay.ui.get_focused_row(), -1);
    assert!(frame(&mut overlay) == plain);
}

#[test]
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn the_ring_hugs_the_control_of_the_row_not_the_row() {
    let settings = PlayerSettings::default();
    let mut overlay = overlay(&settings);
    let plain = frame(&mut overlay);
    let (switch_x, switch_y) = overlay.spot(ModalSpot::LeftHanded);

    // Row 2 of the Controls tab is Left-Handed: a 48 x 28 switch at the right end of a wide row.
    overlay.show(&settings, SettingsTab::Controls, Some(2));
    let ringed = frame(&mut overlay);
    let (left, top, right, bottom) = changed_box(&plain, &ringed).expect("a ring is drawn");
    assert!(
        left as i32 <= switch_x && switch_x <= right as i32,
        "{left}..{right} holds the switch at {switch_x}"
    );
    assert!(
        top as i32 <= switch_y && switch_y <= bottom as i32,
        "{top}..{bottom} holds the switch at {switch_y}"
    );
    // Not the width of the row: the label's side of it is not ringed.
    assert!(
        right - left < SIZE.0 / 4,
        "the ring is {} pixels wide, around the switch only",
        right - left
    );
    assert!(bottom - top < 64, "and {} pixels high", bottom - top);
}

#[test]
fn the_ui_sounds_switch_follows_the_settings_and_edits_them() {
    let mut settings = PlayerSettings::default();
    let mut overlay = SlintOverlay::new(&settings, &[], SettingsTab::Audio);
    overlay.resize(SIZE.0, SIZE.1);
    assert!(overlay.ui.get_ui_sounds(), "on by default");

    overlay.ui.set_ui_sounds(false);
    overlay.store(&mut settings, true);
    assert!(!settings.ui_sounds);
    // Nothing else of the audio page moved with it.
    assert_eq!(settings.se_volume, PlayerSettings::default().se_volume);

    // A change made elsewhere reaches the switch, and flipping it back is carried over too.
    settings.ui_sounds = true;
    overlay.show(&settings, SettingsTab::Audio, None);
    assert!(overlay.ui.get_ui_sounds());
    overlay.ui.set_ui_sounds(false);
    overlay.store(&mut settings, true);
    assert!(!settings.ui_sounds);
}

#[test]
fn a_pack_that_hides_ui_sounds_does_not_show_its_row() {
    use crate::slint_ui::Shown;
    use wolf_host::pack_config::PackConfig;
    let hidden = PackConfig::parse("preset = \"full\"\n[ui]\nhidden_settings = [\"ui_sounds\"]\n")
        .resolve(TargetPlatform::Desktop);
    let mut overlay = SlintOverlay::new(&PlayerSettings::default(), &[], SettingsTab::Audio);
    assert!(overlay.ui.global::<Shown>().get_ui_sounds());
    overlay.set_policy(hidden);
    assert!(!overlay.ui.global::<Shown>().get_ui_sounds());
}

#[test]
fn only_the_shown_tab_takes_the_focus_and_the_ring_scrolls_into_view() {
    let settings = PlayerSettings::default();
    let mut overlay = SlintOverlay::new(&settings, &[], SettingsTab::Display);
    overlay.resize(SIZE.0, SIZE.1);
    overlay.refresh();
    let (top, bottom) = (overlay.ui.get_pages_top(), overlay.ui.get_pages_bottom());
    let track_y = |overlay: &SlintOverlay| overlay.ui.get_ui_size_y();
    assert!(
        track_y(&overlay) > bottom,
        "the UI Size row starts below the page's fold"
    );

    // Row 3 of the Display tab is UI Size.
    overlay.show(&settings, SettingsTab::Display, Some(3));
    overlay.refresh();
    let y = track_y(&overlay);
    assert!(
        top < y && y < bottom,
        "{top} < {y} < {bottom}: the page scrolled to the row"
    );

    // Back to the first row: the page returns to its top.
    overlay.show(&settings, SettingsTab::Display, Some(0));
    overlay.refresh();
    assert!(track_y(&overlay) > bottom);
}

#[test]
fn a_finger_on_the_modal_takes_the_ring_away() {
    let settings = PlayerSettings::default();
    let mut overlay = overlay(&settings);
    overlay.show(&settings, SettingsTab::Controls, Some(2));
    assert_eq!(overlay.ui.get_focused_row(), 3);
    overlay.set_focused_row(None);
    assert_eq!(overlay.ui.get_focused_row(), -1);
    // A settle (a tap's release) keeps what the host last said.
    overlay.show(&settings, SettingsTab::Controls, Some(3));
    let mut edited = settings.clone();
    overlay.store(&mut edited, true);
    assert_eq!(overlay.ui.get_focused_row(), 4);
}

#[test]
fn the_fast_forward_switch_and_the_gamepad_layout_reach_the_settings_and_back() {
    let mut settings = PlayerSettings::default();
    let mut overlay = SlintOverlay::new(&settings, &[], SettingsTab::System);
    overlay.resize(SIZE.0, SIZE.1);
    assert!(!overlay.ui.get_fast_forward_latch());
    assert_eq!(overlay.ui.get_gamepad_layout(), GAMEPAD_BOTTOM_CONFIRMS);
    overlay.ui.set_fast_forward_latch(true);
    overlay.ui.set_gamepad_layout(GAMEPAD_RIGHT_CONFIRMS);
    overlay.store(&mut settings, true);
    assert!(settings.fast_forward_latch);
    assert!(settings.pad_confirm_cancel_swap);
    settings.fast_forward_latch = false;
    settings.pad_confirm_cancel_swap = false;
    overlay.show(&settings, SettingsTab::System, None);
    assert!(!overlay.ui.get_fast_forward_latch());
    assert_eq!(overlay.ui.get_gamepad_layout(), GAMEPAD_BOTTOM_CONFIRMS);
    // Picking the same layer again changes nothing.
    overlay.store(&mut settings, true);
    assert!(!settings.pad_confirm_cancel_swap);
}

#[test]
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn the_card_bounds_of_a_drawer_are_its_strip_and_follow_the_scale() {
    let mut overlay = overlay(&PlayerSettings::default());
    overlay.set_presentation(SettingsPresentation::SideDrawer);
    let bounds = overlay.card_bounds().unwrap();
    let logical = (SIZE.0 as f32 / overlay.scale * DRAWER_SHARE).min(DRAWER_MAX_WIDTH);
    let expected = (logical * overlay.scale).ceil() as u32 + CARD_BLEED;
    assert_eq!(bounds.width, expected);
    assert_eq!(bounds.x as u32 + bounds.width, SIZE.0);
    assert_eq!((bounds.y, bounds.height), (0, SIZE.1));
    // The card is inside the strip, to its left edge.
    assert!(bounds.width as f32 >= logical * overlay.scale);
}

#[test]
fn outside_the_card_bounds_of_a_dialog_there_is_only_the_backdrop() {
    // A desktop window, a phone held upright (the card is as wide as the window lets it), a
    // short window and a large screen, at the smallest and largest interface sizes.
    for (width, height) in [(1280, 720), (1080, 2400), (640, 360), (3840, 2160)] {
        for ui_scale in [0.85, 1.0, 1.2] {
            let settings = PlayerSettings {
                ui_scale,
                ..PlayerSettings::default()
            };
            let mut overlay = SlintOverlay::new(&settings, &[], SettingsTab::Controls);
            assert_eq!(overlay.card_bounds(), None, "no size yet");
            overlay.resize(width, height);
            let mut pixels = vec![0u32; width as usize * height as usize];
            assert!(overlay.render(&mut pixels));
            let bounds = overlay.card_bounds().unwrap();
            let case = format!("{width}x{height} at {ui_scale}: {bounds:?}");
            let (left, top) = (bounds.x as usize, bounds.y as usize);
            let (right, bottom) = (left + bounds.width as usize, top + bounds.height as usize);
            assert!(left > 0 && top > 0, "{case}");
            assert!(right < width as usize && bottom < height as usize, "{case}");
            let backdrop = pixels[0];
            assert_eq!(backdrop >> 24, 0x88, "{case}");
            let stray = pixels.iter().enumerate().find(|(at, pixel)| {
                let (x, y) = (at % width as usize, at / width as usize);
                let inside = (left..right).contains(&x) && (top..bottom).contains(&y);
                // A logical size that rounds short can leave the window's last column or row
                // clear; no frame draws there.
                let rounded_off =
                    **pixel == 0 && (x + 1 == width as usize || y + 1 == height as usize);
                !inside && !rounded_off && **pixel != backdrop
            });
            assert_eq!(stray, None, "{case}");
            // And the bounds are no wider than the card and its bleed need: the row through the
            // middle leaves the backdrop within the bleed and a pixel of rounding.
            let middle = (top + bottom) / 2 * width as usize;
            let first = (left..right).find(|x| pixels[middle + x] != backdrop);
            let slack = CARD_BLEED as usize + 1;
            assert!(
                first.is_some_and(|x| x - left <= slack),
                "{case}: {first:?}"
            );
        }
    }
}

#[test]
fn a_drag_along_the_bar_of_tabs_does_not_close_the_drawer() {
    let mut overlay = overlay(&PlayerSettings::default());
    overlay.set_presentation(SettingsPresentation::SideDrawer);
    overlay.settle_drawer_open();
    overlay.refresh();
    // The header, the banner and the bar of tabs: a long, flat drag to the right.
    for y in [20.0, 70.0, SWIPE_EXCLUDED_TOP - 10.0] {
        let x = SIZE.0 as f32 - 400.0;
        overlay.dispatch_pointer(x, y, PointerPhase::Press);
        overlay.dispatch_pointer(x + 150.0, y, PointerPhase::Move);
        overlay.dispatch_pointer(x + 300.0, y, PointerPhase::Move);
        assert!(!overlay.take_events().contains(&SlintEvent::Close), "y {y}");
        overlay.dispatch_pointer(x + 300.0, y, PointerPhase::Release);
        assert!(!overlay.take_events().contains(&SlintEvent::Close), "y {y}");
    }
}

#[test]
fn the_theme_mode_switches_the_palette() {
    let mut settings = PlayerSettings::default();
    let mut overlay = SlintOverlay::new(&settings, &[], SettingsTab::Display);
    overlay.resize(SIZE.0, SIZE.1);
    let light = |overlay: &SlintOverlay| overlay.ui.global::<Pal>().get_light();
    assert!(!light(&overlay));
    let mut dark_frame = vec![0u32; (SIZE.0 * SIZE.1) as usize];
    overlay.render(&mut dark_frame);
    settings.theme_mode = ThemeMode::Light;
    overlay.show(&settings, SettingsTab::Display, None);
    assert!(light(&overlay));
    let mut light_frame = vec![0u32; (SIZE.0 * SIZE.1) as usize];
    assert!(overlay.render(&mut light_frame), "drawn again");
    assert!(light_frame != dark_frame);
    // The system's theme follows what the window says; unknown is dark.
    settings.theme_mode = ThemeMode::System;
    overlay.show(&settings, SettingsTab::Display, None);
    assert!(!light(&overlay));
    overlay.set_system_light(Some(true));
    assert!(light(&overlay));
    overlay.set_system_light(Some(false));
    assert!(!light(&overlay));
    // The player's pick on the chips reaches the settings.
    overlay.ui.set_theme_mode(1);
    overlay.store(&mut settings, true);
    assert_eq!(settings.theme_mode, ThemeMode::Light);
    assert!(light(&overlay));
}

#[test]
fn a_second_modal_on_the_same_thread_works() {
    let first = overlay(&PlayerSettings::default());
    let mut second = overlay(&PlayerSettings::default());
    assert!(second.refresh());
    drop(first);
}

#[test]
fn every_spot_is_inside_the_window_in_the_wide_and_the_compact_layout() {
    // Windows of a desktop, a phone and a tablet-class screen, the dialog and the drawer alike.
    for (width, height) in [(960, 540), (1280, 720), (1060, 2376), (2156, 2344)] {
        let settings = PlayerSettings {
            developer_options: true,
            ..PlayerSettings::default()
        };
        let mut overlay = SlintOverlay::new(&settings, &[], SettingsTab::Controls);
        overlay.resize(width, height);
        overlay.refresh();
        let mut seen = Vec::new();
        for which in [
            ModalSpot::CloseX,
            ModalSpot::Reset,
            ModalSpot::Return,
            ModalSpot::Close,
            ModalSpot::LeftHanded,
            ModalSpot::OpacityLeft,
            ModalSpot::OpacityRight,
            ModalSpot::Outside,
        ] {
            let (x, y) = overlay.spot(which);
            let inside = (0..i32::try_from(width).unwrap()).contains(&x)
                && (0..i32::try_from(height).unwrap()).contains(&y);
            assert!(inside, "{which:?} at ({x}, {y}) of {width}x{height}");
            seen.push((x, y));
        }
        // The buttons do not sit on one another.
        for (a, b) in [(1, 2), (1, 3), (2, 3), (0, 3)] {
            assert_ne!(seen[a], seen[b], "{width}x{height}");
        }
    }
}

#[test]
fn the_buttons_work_in_the_compact_layout_too() {
    let mut overlay = SlintOverlay::new(&PlayerSettings::default(), &[], SettingsTab::Controls);
    overlay.resize(1060, 2376);
    for (which, event) in [
        (ModalSpot::Return, SlintEvent::ReturnToLauncher),
        (ModalSpot::Reset, SlintEvent::ResetTab),
        (ModalSpot::Close, SlintEvent::Close),
        (ModalSpot::CloseX, SlintEvent::Close),
    ] {
        tap(&mut overlay, which);
        assert_eq!(overlay.take_events(), [event], "{which:?}");
    }
}

#[test]
fn a_switch_works_on_the_compact_layout_too() {
    let mut settings = PlayerSettings::default();
    let mut overlay = SlintOverlay::new(&settings, &[], SettingsTab::Controls);
    overlay.resize(1060, 2376);
    tap(&mut overlay, ModalSpot::LeftHanded);
    overlay.store(&mut settings, true);
    assert!(settings.left_handed);
}

/// The frame of `overlay` at `(width, height)`, as straight pixels.
fn frame_of(overlay: &mut SlintOverlay, width: u32, height: u32) -> Vec<u32> {
    let mut frame = vec![0u32; width as usize * height as usize];
    overlay.refresh();
    overlay.render(&mut frame);
    frame
}

#[test]
fn a_drawer_is_480_logical_pixels_wide_on_the_right_edge_and_as_high_as_the_window() {
    let (width, height) = (1280u32, 720u32);
    let mut overlay = SlintOverlay::new(&PlayerSettings::default(), &[], SettingsTab::Controls);
    overlay.set_presentation(SettingsPresentation::SideDrawer);
    overlay.settle_drawer_open();
    overlay.resize(width, height);
    let frame = frame_of(&mut overlay, width, height);
    let at = |x: u32, y: u32| frame[(y * width + x) as usize];
    let scrim = at(10, height / 2);
    assert!(scrim >> 24 > 0 && scrim >> 24 < 0xFF, "a translucent scrim");
    // The drawer is opaque from its left edge to the window's right edge, top to bottom:
    // 480 logical pixels of the window's scale wide.
    let scale = scale_for(width, height, 1.0);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let left_edge = width - (480.0 * scale).round() as u32;
    for y in [0, height / 2, height - 1] {
        assert_eq!(at(width - 1, y) >> 24, 0xFF, "right edge at {y}");
        assert_eq!(at(left_edge + 30, y) >> 24, 0xFF, "inside, at {y}");
    }
    assert_eq!(
        at(left_edge - 4, height / 2),
        scrim,
        "the scrim ends at the drawer"
    );
    assert_eq!(at(width / 4, 5), scrim);
    // Its two left corners are rounded: the very corner pixels show the scrim still.
    assert_eq!(at(left_edge, 0), scrim);
    assert_eq!(at(left_edge, height - 1), scrim);
}

#[test]
fn a_narrow_window_gets_a_dialog_inset_by_a_margin_and_no_bottom_sheet() {
    let (width, height) = (1060u32, 2376u32);
    let mut overlay = SlintOverlay::new(&PlayerSettings::default(), &[], SettingsTab::Controls);
    overlay.resize(width, height);
    let frame = frame_of(&mut overlay, width, height);
    let at = |x: u32, y: u32| frame[(y * width + x) as usize];
    let scrim = at(10, 10);
    assert!(scrim >> 24 > 0 && scrim >> 24 < 0xFF);
    // At the phone's scale the window is 440 logical pixels wide: the dialog is 416 of them,
    // 12 from each side, and 680 high, in the middle of the height.
    let scale = scale_for(width, height, 1.0);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let dialog_height = (680.0 * scale).round() as u32;
    let top = (height - dialog_height) / 2;
    assert_eq!(at(width / 2, top - 8), scrim, "scrim above the dialog");
    assert_eq!(at(width / 2, height / 2) >> 24, 0xFF, "the dialog");
    assert_eq!(at(10, height / 2), scrim, "a margin at the left");
    assert_eq!(at(width - 10, height / 2), scrim, "and at the right");
    assert_eq!(
        at(width / 2, height - 1),
        scrim,
        "no sheet across the bottom"
    );
    // All four corners are rounded.
    assert_eq!(at(30, top), scrim);
    assert_eq!(at(width - 30, top + dialog_height - 1), scrim);
}

#[test]
fn a_press_beside_the_card_closes_it_and_one_on_it_does_not() {
    for (width, height, outside, inside, mode) in [
        // A drawer: the game to the left of it; its header (empty near its middle).
        (
            1280,
            720,
            (100.0, 400.0),
            (900.0, 40.0),
            SettingsPresentation::SideDrawer,
        ),
        // A dialog: the game above it; its middle.
        (
            1060,
            2376,
            (500.0, 300.0),
            (700.0, 1200.0),
            SettingsPresentation::CenteredModal,
        ),
    ] {
        let mut overlay = SlintOverlay::new(&PlayerSettings::default(), &[], SettingsTab::Controls);
        overlay.set_presentation(mode);
        overlay.settle_drawer_open();
        overlay.resize(width, height);
        overlay.refresh();
        overlay.dispatch_pointer(inside.0, inside.1, PointerPhase::Press);
        overlay.dispatch_pointer(inside.0, inside.1, PointerPhase::Release);
        assert_eq!(overlay.take_events(), [], "{width}x{height}: on the drawer");
        overlay.dispatch_pointer(outside.0, outside.1, PointerPhase::Press);
        overlay.dispatch_pointer(outside.0, outside.1, PointerPhase::Release);
        assert_eq!(
            overlay.take_events(),
            [SlintEvent::Close],
            "{width}x{height}: beside the drawer"
        );
    }
}

#[test]
fn the_dpad_style_is_shown_and_carried_back() {
    for (style, index) in [
        (DpadStyle::Automatic, 0),
        (DpadStyle::Cross4Way, 1),
        (DpadStyle::Octagon8Way, 2),
        (DpadStyle::Joystick, 3),
        (DpadStyle::DynamicJoystick, 4),
    ] {
        let mut settings = PlayerSettings {
            dpad_style: style,
            ..PlayerSettings::default()
        };
        let mut overlay = SlintOverlay::new(&settings, &[], SettingsTab::Controls);
        assert_eq!(overlay.ui.get_dpad_style(), index, "{style:?} is shown");
        // Read back unchanged: nothing is an edit.
        let before = settings.clone();
        overlay.store(&mut settings, true);
        assert_eq!(settings, before);
    }
    // The player's pick on the chips, as the component holds it, lands in the settings and
    // only that.
    let mut settings = PlayerSettings::default();
    let mut overlay = SlintOverlay::new(&settings, &[], SettingsTab::Controls);
    overlay.ui.set_dpad_style(3);
    overlay.store(&mut settings, true);
    assert_eq!(
        settings,
        PlayerSettings {
            dpad_style: DpadStyle::Joystick,
            ..PlayerSettings::default()
        }
    );
    // An index outside the chips is no pick.
    overlay.ui.set_dpad_style(9);
    overlay.store(&mut settings, true);
    assert_eq!(settings.dpad_style, DpadStyle::Joystick);
    // A reset from outside is shown.
    settings.dpad_style = DpadStyle::DynamicJoystick;
    overlay.show(&settings, SettingsTab::Controls, None);
    assert_eq!(overlay.ui.get_dpad_style(), 4);
}

/// The names the key steppers offer, in order.
fn key_names(overlay: &SlintOverlay) -> Vec<String> {
    let names = overlay.ui.get_key_names();
    (0..slint::Model::row_count(&names))
        .filter_map(|row| slint::Model::row_data(&names, row))
        .map(|name| name.to_string())
        .collect()
}

/// The places of the Confirm, Cancel and Sub keys the steppers show.
fn key_indices(overlay: &SlintOverlay) -> (i32, i32, i32) {
    (
        overlay.ui.get_key_confirm_index(),
        overlay.ui.get_key_cancel_index(),
        overlay.ui.get_key_sub_index(),
    )
}

/// The place of `code` in the curated key list.
fn choice_index(code: u32) -> i32 {
    index(KEY_CHOICES.iter().position(|key| *key == code).unwrap())
}

#[test]
fn the_key_steppers_show_the_three_bindings_among_the_curated_keys() {
    let settings = PlayerSettings {
        key_confirm: 157, // Space
        key_cancel: 101,  // Esc
        key_sub: 130,     // A
        ..PlayerSettings::default()
    };
    let overlay = overlay(&settings);
    let names = key_names(&overlay);
    assert_eq!(names.len(), KEY_CHOICES.len());
    assert_eq!(&names[..3], ["Z", "X", "C"]);
    assert_eq!(
        key_indices(&overlay),
        (choice_index(157), choice_index(101), choice_index(130))
    );
    let shown = |at: i32| names[usize::try_from(at).unwrap()].clone();
    let (confirm, cancel, sub) = key_indices(&overlay);
    assert_eq!(
        (shown(confirm), shown(cancel), shown(sub)),
        ("SPACE".to_owned(), "ESC".to_owned(), "A".to_owned())
    );
}

#[test]
fn stepping_a_key_onto_another_rows_key_swaps_the_two_at_once() {
    let mut settings = PlayerSettings::default();
    let mut overlay = overlay(&settings);
    // Confirm onto A, a free key: only Confirm changes.
    overlay.ui.set_key_confirm_index(choice_index(130));
    overlay.store(&mut settings, true);
    assert_eq!(
        (settings.key_confirm, settings.key_cancel, settings.key_sub),
        (130, 145, 146)
    );
    // Confirm onto X, Cancel's key: Cancel takes Confirm's old A, and shows it before any settle.
    overlay.ui.set_key_confirm_index(choice_index(145));
    overlay.store(&mut settings, false);
    assert_eq!(
        (settings.key_confirm, settings.key_cancel, settings.key_sub),
        (145, 130, 146)
    );
    assert_eq!(
        key_indices(&overlay),
        (choice_index(145), choice_index(130), choice_index(146))
    );
    // Nothing more changed: a store with no edit leaves the keys alone.
    overlay.store(&mut settings, true);
    assert_eq!(
        (settings.key_confirm, settings.key_cancel, settings.key_sub),
        (145, 130, 146)
    );
}

#[test]
fn a_key_a_game_bound_outside_the_list_shows_and_survives_other_edits() {
    // DIK_F5 (0x3F) is no curated key.
    let custom = 100 + 0x3F;
    assert!(!KEY_CHOICES.contains(&custom));
    let mut settings = PlayerSettings {
        key_sub: custom,
        ..PlayerSettings::default()
    };
    let mut overlay = overlay(&settings);
    let names = key_names(&overlay);
    assert_eq!(names.len(), KEY_CHOICES.len() + 1);
    assert_eq!(names.last().map(String::as_str), Some("F5"));
    assert_eq!(overlay.ui.get_key_sub_index(), index(KEY_CHOICES.len()));

    // An edit of another setting leaves the binding as the game made it.
    overlay.ui.set_haptics(!settings.haptics);
    overlay.store(&mut settings, true);
    assert_eq!(settings.key_sub, custom);
    assert_eq!(overlay.ui.get_key_sub_index(), index(KEY_CHOICES.len()));

    // A game rebinding Confirm behind the modal's back adds that key too: the extra keys follow
    // the rows' order (Confirm, Cancel, Sub), and Sub's stepper follows its key to its new place.
    let other = 100 + 0x40; // F6
    settings.key_confirm = other;
    overlay.show(&settings, SettingsTab::Controls, None);
    let names = key_names(&overlay);
    assert_eq!(&names[KEY_CHOICES.len()..], ["F6", "F5"]);
    assert_eq!(
        key_indices(&overlay),
        (
            index(KEY_CHOICES.len()),
            choice_index(145),
            index(KEY_CHOICES.len() + 1)
        )
    );
    // Stepping Sub off its custom key drops it from the list once shown again.
    overlay.ui.set_key_sub_index(choice_index(146));
    overlay.store(&mut settings, true);
    assert_eq!(settings.key_sub, 146);
    assert_eq!(&key_names(&overlay)[KEY_CHOICES.len()..], ["F6"]);
    assert_eq!(overlay.ui.get_key_confirm_index(), index(KEY_CHOICES.len()));
}

#[test]
fn resetting_the_controls_tab_restores_z_x_c_and_the_bottom_confirm_button() {
    let mut settings = PlayerSettings {
        key_confirm: 130,
        key_cancel: 131,
        key_sub: 100 + 0x3F,
        pad_confirm_cancel_swap: true,
        ..PlayerSettings::default()
    };
    let mut overlay = overlay(&settings);
    let mut modal = crate::settings_overlay::SettingsOverlay::new();
    modal.open(SettingsTab::Controls);
    modal.reset_current_tab(&mut settings);
    assert_eq!(
        (settings.key_confirm, settings.key_cancel, settings.key_sub),
        (144, 145, 146)
    );
    assert!(!settings.pad_confirm_cancel_swap);
    overlay.show(&settings, SettingsTab::Controls, None);
    assert_eq!(key_indices(&overlay), (0, 1, 2));
    assert_eq!(key_names(&overlay).len(), KEY_CHOICES.len());
    assert_eq!(overlay.ui.get_gamepad_layout(), GAMEPAD_BOTTOM_CONFIRMS);
}

fn remap_rows() -> Vec<GamepadRemapRow> {
    ["Confirm", "Cancel", "Key Q"]
        .map(|target| GamepadRemapRow {
            target: target.to_owned(),
            button: String::new(),
            bound: false,
            toggle: false,
            capturing: false,
        })
        .to_vec()
}

fn picker_view(items: &[&str]) -> GamepadPickerView {
    GamepadPickerView {
        tabs: ["Game", "Core", "A–Z"].map(str::to_owned).to_vec(),
        tab: 1,
        query: String::new(),
        typing: false,
        items: items.iter().map(|item| (*item).to_owned()).collect(),
    }
}

#[test]
fn add_key_sits_beside_reset_and_opens_the_picker_it_is_handed() {
    let settings = PlayerSettings::default();
    let mut overlay = overlay(&settings);
    overlay.set_gamepad_remap(Some(&remap_rows()));
    overlay.refresh();
    assert!(!overlay.ui.get_gamepad_picker_open());
    let (add, reset) = (
        overlay.spot(ModalSpot::GamepadAddKey),
        overlay.spot(ModalSpot::GamepadReset),
    );
    assert_eq!(add.1, reset.1, "the two buttons share a line");
    assert!(add.0 < reset.0, "+ Add Key is left of Reset");
    // The button is far down the page: the press itself is tried where the page scrolls to it
    // (the Android app's tests); here the component's callbacks are the presses.
    overlay.ui.invoke_gamepad_add_key_clicked();
    assert_eq!(overlay.take_events(), [SlintEvent::GamepadAddKey]);
    overlay.ui.invoke_gamepad_picker_picked(2);
    overlay.ui.invoke_gamepad_picker_tab_clicked(1);
    assert_eq!(
        overlay.take_events(),
        [
            SlintEvent::GamepadPickerPick(2),
            SlintEvent::GamepadPickerTab(1)
        ]
    );

    overlay.set_gamepad_picker(Some(&picker_view(&["OK", "Back", "Sub"])));
    assert!(overlay.ui.get_gamepad_picker_open());
    assert_eq!(overlay.ui.get_gamepad_picker_tab(), 1);
    assert_eq!(overlay.ui.get_gamepad_picker_tabs().row_count(), 3);
    assert_eq!(overlay.ui.get_gamepad_picker_items().row_count(), 3);
    overlay.set_gamepad_picker(None);
    assert!(!overlay.ui.get_gamepad_picker_open());
    assert_eq!(overlay.ui.get_gamepad_picker_items().row_count(), 0);
}

#[test]
fn the_picker_shows_the_query_that_is_typed() {
    let settings = PlayerSettings::default();
    let mut overlay = overlay(&settings);
    overlay.set_gamepad_remap(Some(&remap_rows()));
    let mut view = picker_view(&["LCtrl"]);
    view.tabs.clear();
    view.query = "ctrl".to_owned();
    overlay.set_gamepad_picker(Some(&view));
    assert_eq!(overlay.ui.get_gamepad_picker_query(), "ctrl");
    assert_eq!(overlay.ui.get_gamepad_picker_tabs().row_count(), 0);
}

#[test]
fn the_language_list_opens_and_a_choice_is_stored() {
    wolf_text::set_language_on_this_thread(Some(wolf_text::Language::English));
    let mut settings = PlayerSettings::default();
    // The rows of the list, from its top: Automatic (52 px), English (44 px), Japanese (44 px).
    for (below, chosen) in [
        (75.0, MenuLanguage::English),
        (120.0, MenuLanguage::Japanese),
    ] {
        let mut overlay = SlintOverlay::new(&settings, &[], SettingsTab::System);
        overlay.resize(SIZE.0, SIZE.1);
        overlay.refresh();
        let (x, y) = overlay.spot(ModalSpot::Language);
        #[allow(clippy::cast_precision_loss)]
        let (x, y) = (x as f32, y as f32);
        let scale = overlay.scale;
        for y in [y - 16.0 * scale, y + below * scale] {
            overlay.dispatch_pointer(x, y, PointerPhase::Press);
            overlay.dispatch_pointer(x, y, PointerPhase::Release);
            overlay.refresh();
        }
        overlay.store(&mut settings, true);
        assert_eq!(settings.menu_language, chosen);
    }
}
