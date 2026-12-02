// crates/wolf-desktop/src/app/ui_cue_tests.rs
//! The settings modal's cues at the game window: drained once a frame, played on the game's own
//! output under the player's volume, driven without a window or a device.

use rodio::mixer::{MixerSource, mixer};
use wolf_host::PlayerSettings;
use wolf_host::native_audio::output::Mixing;
use wolf_host::native_audio::{UiVoice, channel_count, sample_rate};

use super::*;
use crate::app::tests::{Rig, rig_with};

const WINDOW: (u32, u32) = (1280, 720);

/// A game window whose UI voice plays into the mixer that is returned.
fn heard(tag: &str, settings: PlayerSettings) -> (Rig, MixerSource) {
    let mut rig = rig_with(tag, settings);
    let (handle, source) = mixer(channel_count(2), sample_rate(48_000));
    rig.app
        .set_ui_voice(Some(UiVoice::new(Mixing::Direct(handle), 48_000)));
    (rig, source)
}

fn loudest(source: MixerSource) -> f32 {
    source
        .take(4_800)
        .fold(0.0, |peak: f32, sample| peak.max(sample.abs()))
}

/// Opens the modal and composes the frame it opens in.
fn open_modal(app: &mut DesktopApp) {
    app.session.toggle();
    app.session
        .compose(WINDOW.0, WINDOW.1, &wolf_render::HudStats::default());
}

#[test]
fn the_modal_opening_is_heard_once() {
    let (mut rig, source) = heard("cue-open", PlayerSettings::default());
    open_modal(&mut rig.app);
    rig.app.feel_ui_cues();
    assert!(loudest(source) > 0.0, "the sheet's thud reached the mixer");
    // Told once: the next frame of the open modal raises nothing.
    assert_eq!(rig.app.session.take_ui_cues(), []);
}

#[test]
fn a_muted_player_hears_no_cue_and_the_cue_is_still_drained() {
    let settings = PlayerSettings {
        master_volume: 0,
        ..PlayerSettings::default()
    };
    let (mut rig, source) = heard("cue-muted", settings);
    open_modal(&mut rig.app);
    rig.app.feel_ui_cues();
    assert_eq!(loudest(source), 0.0);
    assert_eq!(rig.app.session.take_ui_cues(), [], "nothing is kept back");
}

#[test]
fn a_window_without_a_device_drains_its_cues_and_plays_nothing() {
    let mut rig = rig_with("cue-no-device", PlayerSettings::default());
    open_modal(&mut rig.app);
    rig.app.feel_ui_cues();
    assert_eq!(rig.app.session.take_ui_cues(), []);
}
