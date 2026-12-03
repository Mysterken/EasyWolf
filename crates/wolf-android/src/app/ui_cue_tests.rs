//! The cues of the library and the settings modal reach the UI output and the vibrator
//!: drained once, heard under the volume sliders, felt under `haptics`.

use super::*;
use pretty_assertions::assert_eq;
use std::cell::RefCell;
use wolf_host::AssetLoader;
use wolf_host::native_audio::UiVoice;
use wolf_host::native_audio::output::Mixing;
use wolf_host::native_audio::{channel_count, sample_rate};

const W: u32 = 2400;
const H: u32 = 1080;

/// A game-mode app whose settings file holds `text`, its UI sound going into the mixer returned
/// and its buzzes into the list returned.
struct Rig {
    app: MobileApp,
    source: rodio::mixer::MixerSource,
    buzzes: Rc<RefCell<Vec<UiCue>>>,
    folder: std::path::PathBuf,
}

impl Rig {
    fn new(name: &str, settings: &str) -> Self {
        let folder = std::env::temp_dir().join(format!(
            "wolf-android-ui-cues-{}-{name}",
            std::process::id()
        ));
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("settings.ini");
        std::fs::write(&file, settings).unwrap();
        let mut app = MobileApp::new(EngineHost::new(AssetLoader::load_from(None)), 60);
        app.on_resize(PhysicalSize::new(W, H));
        app.set_settings(file, folder.join("Soundfonts"));
        let (handle, source) = rodio::mixer::mixer(channel_count(2), sample_rate(48_000));
        app.set_ui_audio(UiAudio::with_voice(
            UiVoice::new(Mixing::Direct(handle), 48_000),
            Instant::now(),
        ));
        let buzzes = Rc::new(RefCell::new(Vec::new()));
        let log = Rc::clone(&buzzes);
        app.set_ui_haptics(move |cue| log.borrow_mut().push(cue));
        Self {
            app,
            source,
            buzzes,
            folder,
        }
    }

    /// Opens the settings the way a phone does: with the system Back button.
    fn open_settings(&mut self) {
        let back = Key::Named(NamedKey::BrowserBack);
        self.app.on_key(&back, None, ElementState::Pressed, false);
        self.app.on_key(&back, None, ElementState::Released, false);
        // The modal raises its opening cue when it is composed, as a redraw does.
        let _ = self
            .app
            .session
            .compose(W, H, &wolf_render::overlay::HudStats::default());
    }

    fn heard(&mut self) -> f32 {
        self.source
            .by_ref()
            .take(9_600)
            .fold(0.0, |peak: f32, sample| peak.max(sample.abs()))
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

#[test]
fn the_modal_opening_is_heard_and_felt_once() {
    let mut rig = Rig::new("opens", "");
    rig.open_settings();
    assert!(rig.app.session.is_open());
    rig.app.feel_ui_cues(Instant::now());
    assert_eq!(*rig.buzzes.borrow(), [UiCue::SheetThud]);
    // The cues were drained: a second frame plays and buzzes nothing more.
    rig.app.feel_ui_cues(Instant::now());
    assert_eq!(rig.buzzes.borrow().len(), 1);
    assert_eq!(rig.app.session.take_ui_cues(), []);
    assert!(rig.heard() > 0.0, "the thud reached the UI output");
}

#[test]
fn haptics_off_keeps_the_sound_and_drops_the_buzz() {
    let mut rig = Rig::new("no-buzz", "haptics=false\n");
    rig.open_settings();
    rig.app.feel_ui_cues(Instant::now());
    assert_eq!(*rig.buzzes.borrow(), []);
    assert!(rig.heard() > 0.0);
}

#[test]
fn a_muted_player_feels_the_cue_but_hears_nothing() {
    let mut rig = Rig::new("muted", "se_volume=0\n");
    rig.open_settings();
    rig.app.feel_ui_cues(Instant::now());
    assert_eq!(*rig.buzzes.borrow(), [UiCue::SheetThud]);
    assert_eq!(rig.heard(), 0.0);
}

#[test]
fn a_frame_without_a_cue_makes_no_sound_and_no_buzz() {
    let mut rig = Rig::new("quiet", "");
    rig.app.feel_ui_cues(Instant::now());
    assert_eq!(*rig.buzzes.borrow(), []);
    assert_eq!(rig.heard(), 0.0);
}

#[test]
fn a_library_at_rest_raises_no_cue_and_opens_no_device() {
    let mut app = MobileApp::new(EngineHost::new(AssetLoader::load_from(None)), 60);
    app.on_resize(PhysicalSize::new(W, H));
    app.set_ui_audio(UiAudio::on_device());
    app.set_ui_haptics(|_| panic!("nothing was raised"));
    app.feel_ui_cues(Instant::now());
    assert!(!app.ui_audio.is_open(), "no cue, no output");
    // The default app is silent and never buzzes.
    let mut bare = MobileApp::new(EngineHost::new(AssetLoader::load_from(None)), 60);
    bare.feel_ui_cues(Instant::now());
    assert!(!bare.ui_audio.is_open());
}

#[test]
fn the_app_going_to_the_background_closes_the_ui_output() {
    let mut app = MobileApp::new(EngineHost::new(AssetLoader::load_from(None)), 60);
    app.suspend();
    assert!(!app.ui_audio.is_open());
}
