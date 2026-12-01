use std::cell::RefCell;
use std::rc::Rc;

use pretty_assertions::assert_eq;
use wolf_core::{SaveFiles, SpeechRequest, StringHost};

use super::*;
use crate::{AssetLoader, EngineHost, MemoryGameFolder, SpeechGain, Volumes, scaled_speech};

/// What an engine was asked, in order.
type Log = Rc<RefCell<Vec<String>>>;

#[derive(Debug)]
struct Recording {
    name: &'static str,
    log: Log,
}

impl SpeechEngine for Recording {
    fn speak(&self, request: &SpeechRequest<'_>) -> bool {
        self.log.borrow_mut().push(format!(
            "{} {} {:?} abs={}",
            self.name, request.text, request.volume, request.absolute
        ));
        true
    }

    fn cancel(&self) {
        self.log.borrow_mut().push(format!("{} cancel", self.name));
    }
}

fn recording(name: &'static str, log: &Log) -> Box<dyn SpeechEngine> {
    Box::new(Recording {
        name,
        log: log.clone(),
    })
}

fn request(volume: Option<i32>, absolute: bool) -> SpeechRequest<'static> {
    SpeechRequest {
        text: "Hi",
        voice: Some("Zira"),
        speed: Some(1),
        volume,
        absolute,
    }
}

/// What command 122 would be answered by the host's installed folder.
fn speaks(host: &EngineHost) -> bool {
    host.events.world.strings.speak(&request(Some(100), false))
}

#[test]
fn a_host_without_an_engine_does_not_speak() {
    let host = EngineHost::new(AssetLoader::load_from(None));
    assert!(!speaks(&host));
    assert!(!NullSpeech.speak(&request(None, false)));
}

#[test]
fn the_engine_speaks_for_a_folder_installed_before_or_after_it() {
    let log = Log::default();
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    // Installed over the folder the boot made.
    host.set_speech_engine(recording("a", &log));
    assert!(speaks(&host));
    // A new folder keeps the engine, and keeps its own files.
    let folder = Rc::new(MemoryGameFolder::new(host.files.clone()));
    assert!(folder.write("Save/note.txt", b"kept"));
    host.set_game_folder(folder);
    assert!(speaks(&host));
    assert_eq!(
        host.events.world.strings.read_file("Save/note.txt"),
        Some(b"kept".to_vec())
    );
    // A new engine silences the one it replaces.
    host.set_speech_engine(recording("b", &log));
    assert!(speaks(&host));
    assert_eq!(
        *log.borrow(),
        [
            "a Hi Some(100) abs=false",
            "a Hi Some(100) abs=false",
            "a cancel",
            "b Hi Some(100) abs=false",
        ]
    );
}

/// A folder with a voice and answers of its own, as the browser's is.
struct TalkingFolder;

impl SaveFiles for TalkingFolder {
    fn read(&self, _: &str) -> Option<Vec<u8>> {
        None
    }

    fn write(&self, _: &str, _: &[u8]) -> bool {
        false
    }
}

impl StringHost for TalkingFolder {
    fn read_file(&self, _: &str) -> Option<Vec<u8>> {
        Some(b"file".to_vec())
    }

    fn write_file(&self, _: &str, _: &[u8]) -> bool {
        true
    }

    fn list_folder(&self, _: &str) -> Option<Vec<String>> {
        Some(vec!["entry".to_owned()])
    }

    fn speak(&self, _: &SpeechRequest<'_>) -> bool {
        true
    }

    fn game_title(&self) -> Option<(String, String)> {
        Some(("Title".to_owned(), "Plus".to_owned()))
    }

    fn sound_duration_ms(&self, _: &str) -> Option<u64> {
        Some(1_500)
    }
}

#[test]
fn a_folder_keeps_every_service_of_its_own() {
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    host.set_game_folder(Rc::new(TalkingFolder));
    let strings = &host.events.world.strings;
    assert_eq!(strings.read_file("a"), Some(b"file".to_vec()));
    assert!(strings.write_file("a", b""));
    assert_eq!(strings.list_folder("a"), Some(vec!["entry".to_owned()]));
    assert_eq!(
        strings.game_title(),
        Some(("Title".to_owned(), "Plus".to_owned()))
    );
    assert_eq!(strings.sound_duration_ms("a"), Some(1_500));
    assert!(speaks(&host), "its own voice, with no engine installed");
}

#[test]
fn the_players_master_slider_scales_speech_unless_abs() {
    let log = Log::default();
    let volumes = |master, se| Volumes {
        master,
        se,
        ..Volumes::FULL
    };
    let gain = SpeechGain::new(volumes(0.5, 1.0));
    let engine = scaled_speech(recording("s", &log), gain.clone());
    assert!(engine.speak(&request(Some(80), false)));
    assert!(engine.speak(&request(None, false)));
    assert!(engine.speak(&request(Some(80), true)));
    assert!(engine.speak(&request(None, true)));
    // A slider moved later reaches the next utterance.
    gain.set(volumes(0.0, 1.0));
    assert!(engine.speak(&request(Some(80), false)));
    // The music sliders are not the voice's, and command 122 has applied the SE one.
    gain.set(Volumes {
        bgm: 0.0,
        bgs: 0.0,
        se: 0.5,
        ..Volumes::FULL
    });
    assert!(engine.speak(&request(Some(80), false)));
    engine.cancel();
    assert_eq!(
        *log.borrow(),
        [
            "s Hi Some(40) abs=false",
            "s Hi Some(50) abs=false",
            "s Hi Some(80) abs=true",
            "s Hi None abs=true",
            "s Hi Some(0) abs=false",
            "s Hi Some(80) abs=false",
            "s cancel",
        ]
    );
}

#[test]
fn a_scaled_engine_that_cannot_speak_says_so() {
    let engine = scaled_speech(Box::new(NullSpeech), SpeechGain::new(Volumes::FULL));
    assert!(!engine.speak(&request(Some(80), false)));
}
