//! A game that keeps its settings in a save loads it on its first tick, before its title screen:
//! the saved scene fades in from black, and its music is held for half a second to see whether the
//! game sets its own. The engine used to play the saved track at once, so the title's start-up
//! carried a fraction of a second of the music of whatever scene the settings were last saved in.

use wolf_core::interpreter::{OPCODE_SAVE_LOAD, SYSTEM_STRING_PLAYING_BGM};
use wolf_core::{AudioRequest, BgmChange, RecordingAudio};
use wolf_host::{EngineHost, MemoryFiles};

use crate::support::{self, command};

const SAVED_TRACK: &str = "BGM/saved.mp3";
const TITLE_TRACK: &str = "BGM/title.mp3";
const SLOT: i32 = 1;

/// Plays `file` as the game's own music command would.
fn play(file: &str) -> AudioRequest {
    AudioRequest::Bgm(BgmChange::Play {
        file: file.to_owned(),
        volume: 100,
        pitch: 100,
        fade: 0,
        start: 0,
        loop_start: 0,
        pan: 0,
    })
}

/// A game with a save in slot 1 that was written while `SAVED_TRACK` played, and a fresh run of
/// it, with the audio it plays on.
fn fresh_run() -> (EngineHost, RecordingAudio) {
    let (mut first, saves) = support::native_host(MemoryFiles::new());
    first
        .events
        .world
        .variables
        .set_system_string(SYSTEM_STRING_PLAYING_BGM, SAVED_TRACK.to_owned());
    support::save_to(&mut first, SLOT);

    let (mut host, _) = support::native_host(MemoryFiles::new());
    host.set_save_files(saves);
    let audio = RecordingAudio::new();
    host.set_audio(Box::new(audio.clone()));
    (host, audio)
}

fn tracks(audio: &RecordingAudio) -> Vec<String> {
    audio
        .log()
        .bgm_history
        .into_iter()
        .map(|track| track.file)
        .collect()
}

#[test]
fn the_saved_music_of_a_load_at_boot_waits_and_plays_when_the_game_sets_none() {
    let (mut host, audio) = fresh_run();
    support::start(&mut host, &[command(OPCODE_SAVE_LOAD, &[1, SLOT])]);
    support::run(&mut host, 20);
    assert_eq!(
        tracks(&audio),
        Vec::<String>::new(),
        "silent while it fades in"
    );
    support::run(&mut host, 20);
    assert_eq!(tracks(&audio), [SAVED_TRACK]);
}

#[test]
fn the_music_the_game_sets_during_the_wait_replaces_the_saved_one() {
    let (mut host, audio) = fresh_run();
    support::start(&mut host, &[command(OPCODE_SAVE_LOAD, &[1, SLOT])]);
    support::run(&mut host, 21);
    host.events.world.audio_requests.push(play(TITLE_TRACK));
    support::run(&mut host, 40);
    assert_eq!(
        tracks(&audio),
        [TITLE_TRACK],
        "the saved track never played"
    );
}

#[test]
fn a_load_after_the_first_tick_plays_its_music_at_once() {
    let (mut host, audio) = fresh_run();
    support::run(&mut host, 3);
    support::start(&mut host, &[command(OPCODE_SAVE_LOAD, &[1, SLOT])]);
    support::run(&mut host, 2);
    assert_eq!(tracks(&audio), [SAVED_TRACK]);
}
