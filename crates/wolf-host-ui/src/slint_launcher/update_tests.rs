//! The line that says a newer version is out: where it is, what presses it and the focus.

use super::*;
use pretty_assertions::assert_eq;
use wolf_host::update_check::Release;

/// A folded phone and a window of a computer, in logical pixels.
const SIZES: [(u32, u32); 2] = [(360, 780), (1280, 720)];

fn release() -> Release {
    Release {
        tag: "v0.2.0".to_owned(),
    }
}

fn shelf(count: usize, size: (u32, u32)) -> SlintLauncher {
    let mut launcher = SlintLauncher::new();
    launcher.set_pixel_scale(1.0);
    let games: Vec<GameDescriptor> = (0..count)
        .map(|at| GameDescriptor {
            title: format!("Stand-in {at}"),
            slug: format!("stand-in-{at}"),
            icon: None,
            source_path: std::path::PathBuf::from(format!("/games/{at}")),
            is_archive: false,
            engine_version: "WOLF RPG v3.31".to_owned(),
            game_version: None,
            is_installable: false,
            is_favorite: false,
            is_new: false,
            last_played: None,
        })
        .collect();
    launcher.set_games(&games, vec![String::new(); count]);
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
fn the_line_names_the_version_and_its_buttons_answer_a_press() {
    for size in SIZES {
        let mut launcher = shelf(3, size);
        assert_eq!(launcher.update_line(), None, "nothing known");
        launcher.set_update(Some(&release()));
        assert_eq!(
            launcher.update_line().as_deref(),
            Some("EasyWolf 0.2.0 is available")
        );
        launcher.refresh();
        let view = launcher.spot(LauncherSpot::UpdateView);
        let dismiss = launcher.spot(LauncherSpot::UpdateDismiss);
        assert!(
            view.0 > 0 && view.0 < dismiss.0,
            "{size:?}: {view:?} {dismiss:?}"
        );
        assert!(dismiss.0 + 30 < size.0 as i32, "{size:?}: {dismiss:?}");
        // Below the shelf: it covers no game.
        let card = launcher.spot(LauncherSpot::Card(0));
        assert!(view.1 > card.1 + 40, "{size:?}: {view:?} {card:?}");
        launcher.take_events();
        tap(&mut launcher, LauncherSpot::UpdateView);
        assert_eq!(launcher.take_events(), [LauncherUiEvent::ViewUpdate]);
        tap(&mut launcher, LauncherSpot::UpdateDismiss);
        assert_eq!(launcher.take_events(), [LauncherUiEvent::DismissUpdate]);
        launcher.set_update(None);
        assert_eq!(launcher.update_line(), None);
    }
}

#[test]
fn the_line_takes_no_focus_until_the_keys_go_below_the_games() {
    for size in SIZES {
        let mut launcher = shelf(2, size);
        launcher.set_update(Some(&release()));
        assert_eq!(launcher.focused_index(), 0, "the focus stays");
        assert!(launcher.press_primary());
        assert_eq!(launcher.take_events(), [LauncherUiEvent::Launch(0)]);

        launcher.focus_down(launcher.columns());
        assert_eq!(launcher.activate_focused(), None, "the line has it now");
        assert!(launcher.press_primary());
        assert_eq!(launcher.take_events(), [LauncherUiEvent::ViewUpdate]);
        launcher.focus_next();
        assert!(launcher.press_primary());
        assert_eq!(launcher.take_events(), [LauncherUiEvent::DismissUpdate]);
        launcher.focus_prev();
        assert!(launcher.press_primary());
        assert_eq!(launcher.take_events(), [LauncherUiEvent::ViewUpdate]);

        launcher.focus_up(launcher.columns());
        assert_eq!(launcher.activate_focused(), Some(0), "back on the card");
    }
}

#[test]
fn the_last_card_is_followed_by_the_line_and_the_back_key_leaves_it() {
    let mut launcher = shelf(2, (1280, 720));
    launcher.set_update(Some(&release()));
    launcher.focus_next();
    assert_eq!(launcher.activate_focused(), Some(1));
    launcher.focus_next();
    assert_eq!(launcher.activate_focused(), None);
    assert!(launcher.back());
    assert_eq!(launcher.activate_focused(), Some(1));
}

#[test]
fn an_empty_library_reaches_the_line_and_a_line_that_goes_gives_the_focus_back() {
    let mut empty = shelf(0, (360, 780));
    empty.set_update(Some(&release()));
    empty.focus_down(1);
    assert!(empty.press_primary());
    assert_eq!(empty.take_events(), [LauncherUiEvent::ViewUpdate]);

    let mut launcher = shelf(1, (360, 780));
    launcher.set_update(Some(&release()));
    launcher.focus_down(launcher.columns());
    launcher.set_update(None);
    assert_eq!(launcher.activate_focused(), Some(0));
    launcher.focus_down(launcher.columns());
    assert_eq!(launcher.activate_focused(), Some(0), "nothing below");
}
