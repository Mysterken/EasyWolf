use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use pretty_assertions::assert_eq;

use super::command::{say_input, spd_say_arguments};
use super::*;

/// How long a test waits for the worker or a child before it gives up.
const PATIENCE: Duration = Duration::from_secs(10);

/// A voice that reports what it is asked.
struct Recording(Sender<String>);

impl VoiceBackend for Recording {
    fn speak(&mut self, utterance: &Utterance) -> Result<(), String> {
        let _ = self.0.send(format!("speak {}", utterance.text));
        Ok(())
    }

    fn stop(&mut self) {
        let _ = self.0.send("stop".to_owned());
    }
}

fn recording() -> (DesktopSpeech, Receiver<String>) {
    let (calls, log) = mpsc::channel();
    let speech = DesktopSpeech::with_voice(move || Ok(Box::new(Recording(calls))));
    (speech, log)
}

fn next(log: &Receiver<String>) -> String {
    log.recv_timeout(PATIENCE).expect("the voice was not asked")
}

fn request(text: &str) -> SpeechRequest<'_> {
    SpeechRequest {
        text,
        voice: None,
        speed: None,
        volume: None,
        absolute: false,
    }
}

#[test]
fn requests_reach_the_voice_and_closing_silences_it() {
    let (speech, log) = recording();
    assert!(speech.speak(&request("one")));
    assert_eq!(next(&log), "speak one");
    speech.cancel();
    assert_eq!(next(&log), "stop");
    // Nothing to say still silences what is being spoken.
    assert!(speech.speak(&request("  ")));
    assert_eq!(next(&log), "stop");
    drop(speech);
    let closing: Vec<String> = log.try_iter().collect();
    assert_eq!(closing.last().map(String::as_str), Some("stop"));
}

/// A voice whose opening is reported on the first channel.
fn watched() -> (DesktopSpeech, Receiver<()>, Receiver<String>) {
    let (opened, openings) = mpsc::channel();
    let (calls, log) = mpsc::channel();
    let speech = DesktopSpeech::with_voice(move || {
        let _ = opened.send(());
        Ok(Box::new(Recording(calls)))
    });
    (speech, openings, log)
}

#[test]
fn the_voice_is_not_opened_until_there_is_something_to_say() {
    let (speech, openings, log) = watched();
    speech.cancel();
    assert!(speech.speak(&request("  ")));
    assert!(
        openings.recv_timeout(Duration::from_millis(200)).is_err(),
        "opened with nothing to say"
    );
    assert!(speech.speak(&request("one")));
    openings.recv_timeout(PATIENCE).expect("the voice opens");
    assert_eq!(next(&log), "speak one");
    assert!(speech.speak(&request("two")));
    assert_eq!(next(&log), "speak two");
    assert!(openings.try_recv().is_err(), "opened once");
}

#[test]
fn closing_without_a_word_never_opens_the_voice() {
    let (speech, openings, log) = watched();
    drop(speech);
    assert!(openings.try_recv().is_err());
    assert!(log.try_recv().is_err());
}

#[test]
fn only_the_newest_of_the_waiting_requests_is_spoken() {
    let (release, released) = mpsc::channel::<()>();
    let (calls, log) = mpsc::channel();
    let speech = DesktopSpeech::with_voice(move || {
        let _ = released.recv_timeout(PATIENCE);
        Ok(Box::new(Recording(calls)))
    });
    for text in ["one", "two", "three"] {
        assert!(speech.speak(&request(text)));
    }
    release.send(()).expect("the worker is waiting");
    assert_eq!(next(&log), "speak three");
}

#[test]
fn a_system_without_a_voice_refuses_once_it_knows() {
    let speech = DesktopSpeech::with_voice(|| Err("no voice here".to_owned()));
    let deadline = Instant::now() + PATIENCE;
    while speech.speak(&request("anyone?")) {
        assert!(Instant::now() < deadline, "the requests are still accepted");
        thread::sleep(Duration::from_millis(1));
    }
    assert!(!speech.speak(&request("anyone?")));
}

fn utterance(text: &str, speed: Option<i32>, volume: Option<i32>) -> Utterance {
    Utterance {
        text: text.to_owned(),
        voice: None,
        speed,
        volume,
    }
}

fn voices() -> Vec<(String, String)> {
    vec![
        ("Alex".to_owned(), "en_US".to_owned()),
        ("Kyoko".to_owned(), "ja_JP".to_owned()),
    ]
}

#[test]
fn spd_say_gets_its_own_scales_and_the_text_after_the_options() {
    let arguments = |speed, volume| spd_say_arguments(&utterance("-x\0y", speed, volume), &[]);
    assert_eq!(
        arguments(None, None),
        ["--rate", "0", "--volume", "100", "--", "-xy"]
    );
    assert_eq!(
        arguments(Some(10), Some(0)),
        ["--rate", "100", "--volume", "-100", "--", "-xy"]
    );
    assert_eq!(
        arguments(Some(-10), Some(50)),
        ["--rate", "-100", "--volume", "0", "--", "-xy"]
    );

    let mut japanese = utterance("hi", None, None);
    japanese.voice = Some("Microsoft Haruka Desktop - Japanese".to_owned());
    assert_eq!(
        spd_say_arguments(&japanese, &voices()),
        [
            "--rate",
            "0",
            "--volume",
            "100",
            "--synthesis-voice",
            "Kyoko",
            "--",
            "hi"
        ]
    );
}

#[test]
fn say_reads_a_text_that_cannot_open_a_command_of_its_own() {
    let (arguments, text) = say_input(&utterance("a [[volm 9]] b", None, Some(50)), &voices());
    assert_eq!(arguments, ["-r", "175", "-f", "-"]);
    assert_eq!(text, "[[volm 0.50]] a ((volm 9]] b");

    let mut named = utterance("hi", Some(10), None);
    named.voice = Some("alex".to_owned());
    let (arguments, text) = say_input(&named, &voices());
    assert_eq!(arguments, ["-r", "525", "-v", "Alex", "-f", "-"]);
    assert_eq!(text, "[[volm 1.00]] hi");
}

/// The commands, played by a shell script that logs how it is called.
#[cfg(unix)]
mod commands {
    use std::fs;
    use std::io::Write;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};

    use pretty_assertions::assert_eq;
    use tempfile::TempDir;

    use super::super::command::{CommandVoice, Program};
    use super::{PATIENCE, VoiceBackend, thread, utterance};
    use std::time::{Duration, Instant};

    const SCRIPT: &str = r#"#!/bin/sh
dir=${0%/*}
printf '%s\n' "$*" >> "$dir/calls"
case "$1" in
--list-synthesis-voices)
    printf '%20s%10s%10s\n' NAME LANGUAGE VARIANT
    printf '%20s%10s%10s\n' 'English (America)' en-US none
    printf '%20s%10s%10s\n' Japanese ja none
    ;;
-v)
    printf 'Alex                en_US    # Most people recognize me.\n'
    printf 'Bad News            en_US    # The light you see.\n'
    ;;
-r)
    cat > "$dir/heard.part"
    mv "$dir/heard.part" "$dir/heard"
    exec sleep 60
    ;;
esac
"#;

    /// [`SCRIPT`] as an executable in a folder of its own. A shell writes it:
    /// a file this process held open for writing could be "busy" to run
    /// while another test's child still holds a copy of the handle.
    fn script() -> (TempDir, PathBuf) {
        let folder = tempfile::tempdir().expect("a temporary folder");
        let path = folder.path().join("voice");
        let mut shell = Command::new("/bin/sh")
            .args(["-c", r#"cat > "$1" && chmod +x "$1""#, "sh"])
            .arg(&path)
            .stdin(Stdio::piped())
            .spawn()
            .expect("a shell");
        shell
            .stdin
            .take()
            .expect("its input")
            .write_all(SCRIPT.as_bytes())
            .expect("the script");
        assert!(shell.wait().expect("the shell ends").success());
        (folder, path)
    }

    fn calls(folder: &Path) -> Vec<String> {
        fs::read_to_string(folder.join("calls"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    #[test]
    fn spd_say_is_cancelled_before_the_next_text_and_once_on_stop() {
        let (folder, path) = script();
        let mut voice = CommandVoice::open(Program::SpdSay, path).expect("it lists voices");
        let mut japanese = utterance("one", None, None);
        japanese.voice = Some("Haruka".to_owned());
        voice.speak(&japanese).expect("it speaks");
        voice
            .speak(&utterance("two", None, None))
            .expect("it speaks");
        voice.stop();
        voice.stop();
        assert_eq!(
            calls(folder.path()),
            [
                "--list-synthesis-voices",
                "--rate 0 --volume 100 --synthesis-voice Japanese -- one",
                "--cancel",
                "--rate 0 --volume 100 -- two",
                "--cancel",
            ]
        );
    }

    #[test]
    fn say_hears_the_text_and_is_ended_to_stop_it() {
        let (folder, path) = script();
        let mut voice = CommandVoice::open(Program::Say, path).expect("it lists voices");
        let mut named = utterance("good news", None, None);
        named.voice = Some("bad news".to_owned());
        voice.speak(&named).expect("it starts");
        let heard = folder.path().join("heard");
        let deadline = Instant::now() + PATIENCE;
        while !heard.exists() {
            assert!(Instant::now() < deadline, "the text did not arrive");
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            fs::read_to_string(heard).expect("the text"),
            "[[volm 1.00]] good news"
        );
        let stopping = Instant::now();
        voice.stop();
        assert!(stopping.elapsed() < PATIENCE);
        assert_eq!(calls(folder.path()), ["-v ?", "-r 175 -v Bad News -f -"]);
    }

    #[test]
    fn a_system_without_the_command_has_no_voice() {
        let folder = tempfile::tempdir().expect("a temporary folder");
        let missing = folder.path().join("spd-say");
        assert!(CommandVoice::open(Program::SpdSay, missing).is_err());
        assert!(CommandVoice::open(Program::SpdSay, PathBuf::from("/bin/false")).is_err());
    }
}
