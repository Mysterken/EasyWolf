//! The launcher's UI cues: which presses raise
//! which cue, and that a library at rest raises none.

use super::*;
use pretty_assertions::assert_eq;

const WIDE: (u32, u32) = (2156, 2344);
const SMALL: (u32, u32) = (960, 540);

fn descriptor(title: &str) -> GameDescriptor {
    GameDescriptor {
        title: title.to_owned(),
        slug: title.to_lowercase().replace(' ', "-"),
        icon: None,
        source_path: std::path::PathBuf::from(format!("/games/{title}")),
        is_archive: false,
        engine_version: "WOLF RPG v3.31".to_owned(),
        game_version: None,
        is_installable: false,
        is_favorite: false,
        is_new: false,
        last_played: None,
    }
}

fn launcher(count: usize, size: (u32, u32)) -> SlintLauncher {
    let mut launcher = SlintLauncher::new();
    let list: Vec<GameDescriptor> = (0..count)
        .map(|at| descriptor(&format!("Game {at}")))
        .collect();
    launcher.set_games(&list, vec![String::new(); count]);
    launcher.set_saves_available(true);
    launcher.set_patches_available(true);
    launcher.resize(size.0, size.1);
    launcher.refresh();
    launcher
}

fn tap(launcher: &mut SlintLauncher, which: LauncherSpot) {
    launcher.refresh();
    let (x, y) = launcher.spot(which);
    #[allow(clippy::cast_precision_loss)]
    let (x, y) = (x as f32, y as f32);
    launcher.dispatch_pointer(x, y, PointerPhase::Press);
    launcher.dispatch_pointer(x, y, PointerPhase::Release);
    launcher.refresh();
}

#[test]
fn a_library_at_rest_raises_no_cue_however_many_frames_pass() {
    let mut launcher = launcher(4, SMALL);
    assert_eq!(launcher.take_ui_cues(), []);
    for _ in 0..30 {
        launcher.advance(Duration::from_millis(16));
        launcher.refresh();
        launcher.take_events();
        assert_eq!(launcher.take_ui_cues(), [], "an idle frame is silent");
    }
}

#[test]
fn each_move_of_the_focus_ticks_and_a_held_end_does_not() {
    let mut launcher = launcher(5, SMALL);
    launcher.focus_next();
    assert_eq!(launcher.take_ui_cues(), [UiCue::FocusTick]);
    launcher.focus_down(2);
    launcher.focus_up(2);
    launcher.focus_prev();
    assert_eq!(
        launcher.take_ui_cues(),
        [UiCue::FocusTick],
        "four steps in a frame are one tick, not four"
    );
    // Against the first card the focus does not move, so nothing ticks.
    launcher.focus_prev();
    launcher.focus_up(3);
    assert_eq!(launcher.take_ui_cues(), []);
    launcher.set_focused_index(4);
    launcher.take_ui_cues();
    launcher.focus_next();
    launcher.focus_down(2);
    assert_eq!(launcher.take_ui_cues(), [], "the last card holds");
}

#[test]
fn an_empty_library_has_no_focus_to_tick() {
    let mut launcher = launcher(0, SMALL);
    launcher.focus_next();
    launcher.focus_down(3);
    assert_eq!(launcher.take_ui_cues(), []);
}

#[test]
fn starting_a_game_chimes_once() {
    let mut launcher = launcher(4, SMALL);
    launcher.set_focused_index(2);
    launcher.take_ui_cues();
    assert!(launcher.press_primary());
    assert_eq!(launcher.take_events(), [LauncherUiEvent::Launch(2)]);
    assert_eq!(launcher.take_ui_cues(), [UiCue::LaunchChime]);
    assert_eq!(launcher.take_ui_cues(), [], "told once");
}

#[test]
fn a_game_started_from_its_sheet_is_a_thud_then_the_chime_and_the_chime_wins() {
    let mut launcher = launcher(3, SMALL);
    launcher.set_focused_index(1);
    launcher.take_ui_cues();
    assert!(launcher.open_focused_actions());
    assert_eq!(launcher.take_ui_cues(), [UiCue::SheetThud]);
    assert!(launcher.press_primary());
    assert_eq!(launcher.take_acts(), [LauncherUiEvent::Launch(1)]);
    // The sheet goes down with it; a front end plays the stronger of the two.
    assert_eq!(
        launcher.take_ui_cues(),
        [UiCue::LaunchChime, UiCue::SheetThud]
    );
}

#[test]
fn a_touch_on_the_play_button_of_the_sheet_chimes_too() {
    let mut launcher = launcher(2, WIDE);
    launcher.take_ui_cues();
    assert!(launcher.open_focused_actions());
    launcher.refresh();
    assert_eq!(launcher.take_ui_cues(), [UiCue::SheetThud]);
    tap(&mut launcher, LauncherSpot::Play);
    assert_eq!(launcher.take_acts(), [LauncherUiEvent::Launch(0)]);
    assert!(launcher.take_ui_cues().contains(&UiCue::LaunchChime));
}

#[test]
fn a_sheet_thuds_once_when_it_opens_and_once_when_it_closes() {
    let mut launcher = launcher(3, SMALL);
    launcher.set_focused_index(1);
    launcher.take_ui_cues();
    assert!(launcher.open_focused_actions());
    assert_eq!(launcher.take_ui_cues(), [UiCue::SheetThud], "opened");
    for _ in 0..10 {
        launcher.advance(Duration::from_millis(16));
        assert_eq!(launcher.take_ui_cues(), [], "an open sheet is silent");
    }
    assert!(launcher.back());
    assert_eq!(launcher.take_ui_cues(), [UiCue::SheetThud], "closed");
    assert!(!launcher.back(), "nothing left to close");
    assert_eq!(launcher.take_ui_cues(), []);
}

#[test]
fn a_sheet_the_host_raises_thuds_too_and_a_question_over_it_thuds_again() {
    let mut launcher = launcher(2, WIDE);
    launcher.show_saves(0, false);
    assert_eq!(launcher.take_ui_cues(), [UiCue::SheetThud]);
    launcher.ask_import_saves(3, "backup");
    launcher.refresh();
    assert_eq!(launcher.take_ui_cues(), [UiCue::SheetThud]);
}

#[test]
fn a_switched_patch_latches() {
    let mut launcher = launcher(2, WIDE);
    let patch = PatchData {
        name: "Translation".to_owned(),
        enabled: true,
    };
    launcher.show_patches(1, &[patch]);
    launcher.refresh();
    launcher.take_ui_cues();
    tap(&mut launcher, LauncherSpot::PatchSwitch(0));
    assert_eq!(launcher.take_acts(), [LauncherUiEvent::TogglePatch(0)]);
    assert_eq!(launcher.take_ui_cues(), [UiCue::ToggleLatch]);
}

#[test]
fn the_layout_turn_latches_and_the_order_steps_tick() {
    let mut launcher = launcher(3, SMALL);
    launcher.toggle_layout();
    assert_eq!(launcher.take_ui_cues(), [UiCue::ToggleLatch]);
    launcher.step_sort(true);
    assert_eq!(launcher.take_ui_cues(), [UiCue::FocusTick]);
}

#[test]
fn a_press_only_the_host_carries_out_makes_no_cue_of_its_own() {
    let mut launcher = launcher(2, WIDE);
    tap(&mut launcher, LauncherSpot::Settings);
    assert_eq!(launcher.take_events(), [LauncherUiEvent::OpenSettings]);
    assert_eq!(
        launcher.take_ui_cues(),
        [],
        "the settings modal makes its own thud when it opens"
    );
}
