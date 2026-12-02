//! The settings modal's UI cues (micro-acoustics and haptics).

use super::*;
use pretty_assertions::assert_eq;

const SIZE: (u32, u32) = (960, 540);

fn overlay(settings: &PlayerSettings) -> SlintOverlay {
    let mut overlay = SlintOverlay::new(settings, &[], SettingsTab::Controls);
    overlay.resize(SIZE.0, SIZE.1);
    overlay
}

fn tap(overlay: &mut SlintOverlay, which: ModalSpot) {
    overlay.refresh();
    let (x, y) = overlay.spot(which);
    #[allow(clippy::cast_precision_loss)]
    let (x, y) = (x as f32, y as f32);
    overlay.dispatch_pointer(x, y, PointerPhase::Press);
    overlay.dispatch_pointer(x, y, PointerPhase::Release);
}

#[test]
fn opening_is_one_thud_and_a_modal_at_rest_is_silent() {
    let mut overlay = overlay(&PlayerSettings::default());
    assert_eq!(overlay.take_ui_cues(), [UiCue::SheetThud]);
    let mut settings = PlayerSettings::default();
    for _ in 0..30 {
        overlay.advance(Duration::from_millis(16));
        overlay.refresh();
        overlay.store(&mut settings, true);
        assert_eq!(overlay.take_ui_cues(), [], "an idle frame is silent");
    }
}

#[test]
fn a_tap_on_a_switch_latches_once_and_the_switch_back_latches_again() {
    let mut settings = PlayerSettings::default();
    let mut overlay = overlay(&settings);
    overlay.take_ui_cues();
    tap(&mut overlay, ModalSpot::LeftHanded);
    overlay.store(&mut settings, true);
    assert!(settings.left_handed);
    assert_eq!(overlay.take_ui_cues(), [UiCue::ToggleLatch]);
    overlay.store(&mut settings, true);
    assert_eq!(overlay.take_ui_cues(), [], "stored once, heard once");
    tap(&mut overlay, ModalSpot::LeftHanded);
    overlay.store(&mut settings, true);
    assert!(!settings.left_handed);
    assert_eq!(overlay.take_ui_cues(), [UiCue::ToggleLatch]);
}

#[test]
fn a_switch_the_keyboard_flipped_latches_when_shown() {
    let mut settings = PlayerSettings::default();
    let mut overlay = overlay(&settings);
    overlay.take_ui_cues();
    settings.haptics = !settings.haptics;
    overlay.show(&settings, SettingsTab::Controls, None);
    assert_eq!(overlay.take_ui_cues(), [UiCue::ToggleLatch]);
    overlay.show(&settings, SettingsTab::Controls, None);
    assert_eq!(overlay.take_ui_cues(), [], "showing it again is silent");
}

#[test]
fn a_tab_a_choice_and_the_selected_row_tick() {
    let mut settings = PlayerSettings::default();
    let mut overlay = overlay(&settings);
    overlay.take_ui_cues();
    overlay.show(&settings, SettingsTab::Audio, None);
    assert_eq!(overlay.take_ui_cues(), [UiCue::FocusTick], "a tab");
    overlay.show(&settings, SettingsTab::Audio, Some(1));
    assert_eq!(overlay.take_ui_cues(), [UiCue::FocusTick], "a row");
    overlay.show(&settings, SettingsTab::Audio, Some(2));
    assert_eq!(overlay.take_ui_cues(), [UiCue::FocusTick], "the next row");
    settings.theme_mode = ThemeMode::Light;
    overlay.show(&settings, SettingsTab::Audio, Some(2));
    assert_eq!(overlay.take_ui_cues(), [UiCue::FocusTick], "a choice");
}

#[test]
fn taking_the_ring_away_and_dragging_a_slider_make_no_sound() {
    let mut settings = PlayerSettings::default();
    let mut overlay = overlay(&settings);
    overlay.show(&settings, SettingsTab::Audio, Some(1));
    overlay.take_ui_cues();
    // A finger takes the ring away: not a step.
    overlay.show(&settings, SettingsTab::Audio, None);
    assert_eq!(overlay.take_ui_cues(), []);
    // A slider moves in many small steps: none of them ticks.
    for volume in [90, 80, 70, 60] {
        settings.master_volume = volume;
        overlay.show(&settings, SettingsTab::Audio, None);
        assert_eq!(overlay.take_ui_cues(), [], "volume {volume}");
    }
}

#[test]
fn a_switch_and_a_tab_in_one_frame_are_both_listed_and_the_latch_is_the_strongest() {
    let mut settings = PlayerSettings::default();
    let mut overlay = overlay(&settings);
    overlay.take_ui_cues();
    overlay.show(&settings, SettingsTab::Audio, Some(1));
    settings.no_clip = true;
    overlay.show(&settings, SettingsTab::Audio, Some(1));
    let cues = overlay.take_ui_cues();
    assert_eq!(cues, [UiCue::FocusTick, UiCue::ToggleLatch]);
    assert_eq!(UiCue::strongest(&cues), Some(UiCue::ToggleLatch));
}

#[test]
fn a_drawer_thuds_as_it_begins_to_go_out_and_a_dialog_when_it_goes() {
    let mut drawer = overlay(&PlayerSettings::default());
    drawer.set_presentation(SettingsPresentation::SideDrawer);
    drawer.take_ui_cues();
    assert!(drawer.begin_close());
    assert_eq!(drawer.take_ui_cues(), [UiCue::SheetThud]);
    assert!(!drawer.begin_close(), "once");
    assert_eq!(drawer.take_ui_cues(), [], "going out is one thud");

    let mut dialog = overlay(&PlayerSettings::default());
    dialog.take_ui_cues();
    assert!(!dialog.begin_close(), "a dialog goes at once");
    assert_eq!(dialog.take_ui_cues(), [UiCue::SheetThud]);
}

#[test]
fn opening_again_forgets_what_the_last_time_left_and_is_one_thud() {
    let settings = PlayerSettings::default();
    let mut overlay = overlay(&settings);
    overlay.begin_close();
    overlay.show(&settings, SettingsTab::Audio, Some(3));
    overlay.reset_for_reopen(&settings, &[], SettingsTab::Controls);
    assert_eq!(overlay.take_ui_cues(), [UiCue::SheetThud]);
}
