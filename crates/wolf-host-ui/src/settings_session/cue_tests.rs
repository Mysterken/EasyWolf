//! The UI cues the session hands its front end (micro-acoustics and haptics).

use super::*;
use pretty_assertions::assert_eq;

use crate::settings_overlay::SettingsTab;

const WINDOW: (u32, u32) = (1280, 720);

fn session() -> SettingsSession {
    SettingsSession::new(PlayerSettings::default())
}

fn compose_once(session: &mut SettingsSession) {
    session.compose(WINDOW.0, WINDOW.1, &HudStats::default());
}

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
fn a_closed_modal_and_an_idle_open_one_raise_no_cue() {
    let mut session = session();
    for _ in 0..5 {
        compose_once(&mut session);
        assert_eq!(session.take_ui_cues(), []);
    }
    session.toggle();
    compose_once(&mut session);
    assert_eq!(session.take_ui_cues(), [UiCue::SheetThud], "opened");
    for _ in 0..20 {
        compose_once(&mut session);
        assert_eq!(session.take_ui_cues(), [], "an idle frame is silent");
    }
}

#[test]
fn the_modal_thuds_when_it_opens_and_when_it_closes_by_key_or_button() {
    let mut session = session();
    session.toggle();
    compose_once(&mut session);
    assert_eq!(session.take_ui_cues(), [UiCue::SheetThud]);
    session.toggle();
    compose_once(&mut session);
    assert_eq!(session.take_ui_cues(), [UiCue::SheetThud], "closed by key");
    compose_once(&mut session);
    assert_eq!(session.take_ui_cues(), [], "once");

    session.toggle();
    compose_once(&mut session);
    session.take_ui_cues();
    tap(&mut session, ModalSpot::Close);
    compose_once(&mut session);
    assert_eq!(
        session.take_ui_cues(),
        [UiCue::SheetThud],
        "closed by the button"
    );
}

#[test]
fn a_drawer_thuds_on_its_way_out_too() {
    let mut session = session();
    session.set_presentation(SettingsPresentation::SideDrawer);
    session.toggle();
    compose_once(&mut session);
    assert_eq!(session.take_ui_cues(), [UiCue::SheetThud]);
    session.toggle();
    compose_once(&mut session);
    assert_eq!(session.take_ui_cues(), [UiCue::SheetThud]);
    compose_once(&mut session);
    assert_eq!(session.take_ui_cues(), [], "going out is one thud");
}

#[test]
fn a_keyboard_or_pad_step_ticks_and_a_flipped_switch_latches() {
    let mut session = session();
    session.overlay.open(SettingsTab::Audio);
    compose_once(&mut session);
    session.take_ui_cues();
    session.nav(SettingsNav::Down);
    assert_eq!(session.take_ui_cues(), [UiCue::FocusTick]);
    session.nav(SettingsNav::NextTab);
    assert_eq!(session.take_ui_cues(), [UiCue::FocusTick], "a tab");
}

#[test]
fn a_tap_on_a_switch_latches_through_the_session() {
    let mut session = session();
    session.toggle();
    compose_once(&mut session);
    session.take_ui_cues();
    tap(&mut session, ModalSpot::LeftHanded);
    assert!(session.settings().left_handed);
    assert_eq!(session.take_ui_cues(), [UiCue::ToggleLatch]);
    tap(&mut session, ModalSpot::LeftHanded);
    assert_eq!(session.take_ui_cues(), [UiCue::ToggleLatch]);
}

#[test]
fn a_reopened_modal_thuds_once_not_once_for_the_close_it_replaced() {
    let mut session = session();
    session.toggle();
    compose_once(&mut session);
    session.toggle();
    compose_once(&mut session);
    session.toggle();
    compose_once(&mut session);
    assert_eq!(session.take_ui_cues(), [UiCue::SheetThud]);
}
