// crates/wolf-desktop/src/app/runtime_tests.rs
//! A pack's `[runtime]` table at the window: the focus mutes and pauses the game, and a close
//! request asks first, driven without a window.

use std::time::Duration;

use pretty_assertions::assert_eq;
use wolf_host::PlayerSettings;
use wolf_host::pack_config::{PackConfig, SettingsPolicy, TargetPlatform};

use super::*;
use crate::app::tests::{Rig, rig_with_policy};
use crate::runtime::CloseAnswer;

fn rig_of(tag: &str, runtime: &str) -> Rig {
    let policy: SettingsPolicy =
        PackConfig::parse(&format!("preset = \"full\"\n[runtime]\n{runtime}\n"))
            .resolve(TargetPlatform::Desktop);
    rig_with_policy(tag, PlayerSettings::default(), policy)
}

#[test]
fn mute_on_unfocus_silences_the_sound_while_away_and_restores_it() {
    let mut rig = rig_of("rt-mute", "mute_on_unfocus = true");
    assert!(!rig.app.session.is_focus_muted());
    rig.app.on_focused(false);
    assert!(rig.app.session.is_focus_muted());
    rig.app.on_focused(true);
    assert!(!rig.app.session.is_focus_muted());
}

#[test]
fn a_pack_that_does_not_mute_leaves_the_sound_alone_out_of_focus() {
    let mut rig = rig_of("rt-nomute", "mute_on_unfocus = false");
    rig.app.on_focused(false);
    assert!(!rig.app.session.is_focus_muted());
}

#[test]
fn the_unpackaged_game_is_never_muted_or_paused() {
    let mut rig = rig_with_policy(
        "rt-unpackaged",
        PlayerSettings::default(),
        SettingsPolicy::unpackaged(TargetPlatform::Desktop),
    );
    rig.app.on_focused(false);
    assert!(!rig.app.session.is_focus_muted());
    rig.app.run_ticks(2, Instant::now());
    assert_eq!(rig.app.host.tick_count, 2);
}

#[test]
fn pause_on_unfocus_holds_the_ticks_until_the_focus_returns() {
    let mut rig = rig_of("rt-pause", "pause_on_unfocus = true");
    rig.app.run_ticks(1, Instant::now());
    assert_eq!(rig.app.host.tick_count, 1);
    rig.app.on_focused(false);
    rig.app.run_ticks(3, Instant::now());
    assert_eq!(rig.app.host.tick_count, 1, "paused out of focus");
    rig.app.on_focused(true);
    rig.app.run_ticks(2, Instant::now());
    assert_eq!(rig.app.host.tick_count, 3, "resumed with the focus");
}

#[test]
fn confirm_on_exit_asks_first_and_a_second_close_inside_the_window_closes() {
    let mut rig = rig_of("rt-confirm", "confirm_on_exit = true");
    rig.app.run_ticks(1, Instant::now());
    let now = Instant::now();
    assert_eq!(rig.app.close_answer(now), CloseAnswer::Ask);
    assert!(
        rig.app.title_flash.is_some(),
        "the title says to close again"
    );
    assert_eq!(
        rig.app.close_answer(now + Duration::from_secs(1)),
        CloseAnswer::Close
    );
}

#[test]
fn confirm_on_exit_lets_a_game_that_has_not_started_close_at_once() {
    let mut rig = rig_of("rt-confirm-early", "confirm_on_exit = true");
    assert_eq!(rig.app.close_answer(Instant::now()), CloseAnswer::Close);
}

#[test]
fn without_confirm_on_exit_the_first_close_closes() {
    let mut rig = rig_of("rt-noconfirm", "confirm_on_exit = false");
    rig.app.run_ticks(1, Instant::now());
    assert_eq!(rig.app.close_answer(Instant::now()), CloseAnswer::Close);
}

#[test]
fn branding_window_title_names_the_window_and_beats_the_games_own_title() {
    let policy = PackConfig::parse("[branding]\nwindow_title = \"Dark Pixel RPG\"\n")
        .resolve(TargetPlatform::Desktop);
    let rig = rig_with_policy("rt-title", PlayerSettings::default(), policy);
    assert_eq!(rig.app.title_shown, "Dark Pixel RPG");
    let plain = rig_with_policy(
        "rt-title-plain",
        PlayerSettings::default(),
        SettingsPolicy::unpackaged(TargetPlatform::Desktop),
    );
    assert_eq!(plain.app.title_shown, "test");
}
