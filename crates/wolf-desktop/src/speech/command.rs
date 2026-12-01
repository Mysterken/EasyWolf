//! The voices that are a command of the system's: `say` on macOS, and
//! Speech Dispatcher's `spd-say` elsewhere.
//!
//! The two stop differently. `say` speaks for as long as it runs, so ending
//! the process silences it. `spd-say` only hands the text to the Speech
//! Dispatcher daemon, so silencing it takes a second call (`--cancel`),
//! which also drops what the daemon's other clients have queued.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use wolf_core::{pick_voice, speech_rate, speech_volume};

use super::{Utterance, VoiceBackend};

/// How long a call that should return at once may take, a daemon's start
/// included.
const CALL_LIMIT: Duration = Duration::from_secs(5);

/// How often a call is looked at while it runs.
const POLL: Duration = Duration::from_millis(5);

/// `say`'s and the SAPI default's rough speaking speed, in words per minute.
const NORMAL_WPM: f32 = 175.0;

/// Which command speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Program {
    /// macOS's `say`.
    Say,
    /// Speech Dispatcher's `spd-say`.
    SpdSay,
}

impl Program {
    /// The one this system has, if it has any.
    #[cfg(not(windows))]
    fn of_this_system() -> Self {
        if cfg!(target_os = "macos") {
            Self::Say
        } else {
            Self::SpdSay
        }
    }

    fn file(self) -> &'static str {
        match self {
            Self::Say => "say",
            Self::SpdSay => "spd-say",
        }
    }

    /// The arguments that list its voices.
    fn list_arguments(self) -> &'static [&'static str] {
        match self {
            Self::Say => &["-v", "?"],
            Self::SpdSay => &["--list-synthesis-voices"],
        }
    }

    /// The `(name, language)` pairs of its voice list.
    fn voices(self, listing: &str) -> Vec<(String, String)> {
        let line_voice = match self {
            Self::Say => say_voice,
            Self::SpdSay => spd_voice,
        };
        listing.lines().filter_map(line_voice).collect()
    }
}

/// The last word of `text`, and what stands before it.
fn split_last_word(text: &str) -> Option<(&str, &str)> {
    let (head, last) = text.trim_end().rsplit_once(char::is_whitespace)?;
    Some((head.trim(), last))
}

/// A line of `say -v ?`: `Name With Spaces    en_US    # a sample`.
fn say_voice(line: &str) -> Option<(String, String)> {
    let (voice, _sample) = line.split_once('#')?;
    let (name, lang) = split_last_word(voice)?;
    Some((name.to_owned(), lang.to_owned()))
}

/// A line of `spd-say --list-synthesis-voices`: the name (which may have
/// spaces), the language and the variant. The heading is not a voice.
fn spd_voice(line: &str) -> Option<(String, String)> {
    let (rest, _variant) = split_last_word(line)?;
    let (name, lang) = split_last_word(rest)?;
    (lang != "LANGUAGE").then(|| (name.to_owned(), lang.to_owned()))
}

/// The voice of `voices` the utterance names, `None` for the default one.
fn chosen<'a>(utterance: &Utterance, voices: &'a [(String, String)]) -> Option<&'a str> {
    let index = pick_voice(utterance.voice.as_deref()?, voices)?;
    voices.get(index).map(|(name, _)| name.as_str())
}

/// `spd-say`'s arguments for `utterance`. Its rate and volume run from -100
/// to 100: the rate's ends stand for SAPI's -10 and 10, and the volume's for
/// silence and full.
pub(super) fn spd_say_arguments(utterance: &Utterance, voices: &[(String, String)]) -> Vec<String> {
    // Both are within -100..=100.
    #[allow(clippy::cast_possible_truncation)]
    let rate = (speech_rate(utterance.speed).log(3.0) * 100.0).round() as i32;
    #[allow(clippy::cast_possible_truncation)]
    let volume = (speech_volume(utterance.volume) * 200.0 - 100.0).round() as i32;
    let mut arguments = vec![
        "--rate".to_owned(),
        rate.to_string(),
        "--volume".to_owned(),
        volume.to_string(),
    ];
    if let Some(name) = chosen(utterance, voices) {
        arguments.extend(["--synthesis-voice".to_owned(), name.to_owned()]);
    }
    // After `--`, a text that starts with a dash is not an option. An
    // argument cannot hold a NUL.
    arguments.extend(["--".to_owned(), utterance.text.replace('\0', "")]);
    arguments
}

/// `say`'s arguments for `utterance`, and the text it reads from its
/// standard input. The volume is a command inside that text, so the game's
/// own text must not open one (`[[`).
pub(super) fn say_input(
    utterance: &Utterance,
    voices: &[(String, String)],
) -> (Vec<String>, String) {
    let wpm = (NORMAL_WPM * speech_rate(utterance.speed)).round();
    let mut arguments = vec!["-r".to_owned(), wpm.to_string()];
    if let Some(name) = chosen(utterance, voices) {
        arguments.extend(["-v".to_owned(), name.to_owned()]);
    }
    arguments.extend(["-f".to_owned(), "-".to_owned()]);
    let text = format!(
        "[[volm {:.2}]] {}",
        speech_volume(utterance.volume),
        utterance.text.replace('[', "(")
    );
    (arguments, text)
}

/// Runs a call that ends on its own and returns what it wrote. A failure, or
/// a call still running after `limit` (which is ended), is an error.
fn run(program: &PathBuf, arguments: &[String], limit: Duration) -> Result<String, String> {
    let name = program.display();
    let mut child = Command::new(program)
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("{name}: {error}"))?;
    // Read meanwhile: a long voice list would otherwise fill the pipe.
    let (sender, output) = mpsc::channel();
    if let Some(mut pipe) = child.stdout.take() {
        thread::spawn(move || {
            let mut bytes = Vec::new();
            let read = pipe.read_to_end(&mut bytes).map(|_| bytes);
            let _ = sender.send(read);
        });
    }
    let deadline = Instant::now() + limit;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => thread::sleep(POLL),
            outcome => {
                end(child);
                return Err(match outcome {
                    Err(error) => format!("{name}: {error}"),
                    Ok(_) => format!("{name} did not answer"),
                });
            }
        }
    };
    if !status.success() {
        return Err(format!("{name} failed ({status})"));
    }
    // A daemon it started may keep the pipe open: do not wait for that.
    let bytes = output
        .recv_timeout(limit)
        .map_err(|_| format!("{name} did not close its output"))?
        .map_err(|error| format!("{name}: {error}"))?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Ends `child` and collects it.
fn end(mut child: Child) {
    let _ = child.kill();
    let _ = child.wait();
}

/// A voice that is a command.
pub(super) struct CommandVoice {
    program: Program,
    path: PathBuf,
    voices: Vec<(String, String)>,
    /// The running `say`.
    speaking: Option<Child>,
    /// Whether the daemon was given something that may still be spoken.
    queued: bool,
}

impl CommandVoice {
    /// `path` as `program`, which must list its voices: so it is there, and
    /// so is the service behind it.
    pub(super) fn open(program: Program, path: PathBuf) -> Result<Self, String> {
        let arguments: Vec<String> = program
            .list_arguments()
            .iter()
            .map(|&argument| argument.to_owned())
            .collect();
        let voices = program.voices(&run(&path, &arguments, CALL_LIMIT)?);
        Ok(Self {
            program,
            path,
            voices,
            speaking: None,
            queued: false,
        })
    }

    fn say(&mut self, utterance: &Utterance) -> Result<(), String> {
        let (arguments, text) = say_input(utterance, &self.voices);
        let failed = |error: std::io::Error| format!("{}: {error}", self.path.display());
        let mut child = Command::new(&self.path)
            .args(arguments)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(failed)?;
        // Dropping the pipe ends the text.
        let written = child
            .stdin
            .take()
            .map_or(Ok(()), |mut pipe| pipe.write_all(text.as_bytes()));
        self.speaking = Some(child);
        written.map_err(failed)
    }

    fn spd_say(&mut self, utterance: &Utterance) -> Result<(), String> {
        let arguments = spd_say_arguments(utterance, &self.voices);
        self.queued = true;
        run(&self.path, &arguments, CALL_LIMIT).map(drop)
    }
}

impl VoiceBackend for CommandVoice {
    fn speak(&mut self, utterance: &Utterance) -> Result<(), String> {
        self.stop();
        match self.program {
            Program::Say => self.say(utterance),
            Program::SpdSay => self.spd_say(utterance),
        }
    }

    fn stop(&mut self) {
        if let Some(child) = self.speaking.take() {
            end(child);
        }
        if std::mem::take(&mut self.queued) {
            // Nothing to do about a daemon that is gone: it is silent.
            let _ = run(&self.path, &["--cancel".to_owned()], CALL_LIMIT);
        }
    }
}

/// This system's command voice.
#[cfg(not(windows))]
pub(super) fn open() -> Result<Box<dyn VoiceBackend>, String> {
    let program = Program::of_this_system();
    let voice = CommandVoice::open(program, PathBuf::from(program.file()))?;
    Ok(Box::new(voice))
}
