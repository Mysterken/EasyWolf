//! Choosing the SoundFont that plays the MIDI music: a `.sf2` the player picked is checked, copied
//! into the app's own `Soundfonts` folder on a worker thread, and then made the setting
//! ([`SoundFontJob`]). The picker's file is read once, when it is chosen; the copy is what plays
//! from then on, so the choice survives the picker's grant, and the app holds no permission.
//!
//! The copy goes to a hidden name first and is renamed into place, like an imported game, so the
//! folder never holds half a SoundFont; a cancel or an error deletes it and leaves the old choice.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use wolf_host::import::Progress;
use wolf_host::settings::is_plain_file_name;
use wolf_host::{Settings, SoundFontChoice};

use crate::picker::{Picked, Picker};

/// The extension of a SoundFont file, and of its copy.
const EXTENSION: &str = ".sf2";
/// What a copy is called before it is whole.
const COPYING_PREFIX: &str = ".copying-";
/// The copy buffer's size.
const CHUNK: usize = 256 * 1024;
/// The most bytes of a pick's name kept in the copy's, so that the name and a number fit a file
/// system's limit.
const MAX_STEM_BYTES: usize = 200;
/// The name a pick with none is given.
const UNNAMED: &str = "soundfont";

/// Whether `head`, the first bytes of a file, are a SoundFont 2's: a RIFF chunk whose form type is
/// `sfbk`.
pub fn is_soundfont_header(head: &[u8]) -> bool {
    head.len() >= 12 && &head[..4] == b"RIFF" && &head[8..12] == b"sfbk"
}

/// Whether `name` is that of a SoundFont file.
pub fn is_soundfont_name(name: &str) -> bool {
    name.len() > EXTENSION.len()
        && name
            .get(name.len() - EXTENSION.len()..)
            .is_some_and(|tail| tail.eq_ignore_ascii_case(EXTENSION))
}

/// The name of the copy of a pick called `picked_name`: its name, made one plain file name, with
/// `.sf2`; a name taken in `dir` gets a number (`Piano-2.sf2`).
pub fn stored_name(picked_name: &str, dir: &Path) -> String {
    let stem = picked_name
        .get(..picked_name.len().saturating_sub(EXTENSION.len()))
        .filter(|_| is_soundfont_name(picked_name))
        .unwrap_or(picked_name);
    let mut stem: String = stem
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '/' | '\\') {
                '_'
            } else {
                c
            }
        })
        .collect();
    while stem.contains("..") {
        stem = stem.replace("..", "_");
    }
    let mut stem = stem.trim().trim_start_matches('.').trim().to_owned();
    while stem.len() > MAX_STEM_BYTES {
        stem.pop();
    }
    if stem.is_empty() {
        stem = UNNAMED.to_owned();
    }
    let taken = |name: &str| dir.join(name).symlink_metadata().is_ok();
    let first = format!("{stem}{EXTENSION}");
    let name = if taken(&first) {
        (2..)
            .map(|n| format!("{stem}-{n}{EXTENSION}"))
            .find(|name| !taken(name))
            .unwrap_or(first)
    } else {
        first
    };
    if is_plain_file_name(&name) {
        name
    } else {
        format!("{UNNAMED}{EXTENSION}")
    }
}

/// Deletes the copy `name` in `dir`, if there is one. A name that is no plain file name is left
/// alone: the settings file is the player's to edit.
pub fn delete_copy(dir: &Path, name: &str) {
    if !is_plain_file_name(name) {
        return;
    }
    match std::fs::remove_file(dir.join(name)) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => log::warn!("cannot delete the SoundFont copy {name}: {error}"),
    }
}

/// Why a SoundFont was not set. `Display` is for the player.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SoundFontError {
    /// The file does not start as a SoundFont 2.
    NotSoundFont,
    /// The device has too little room for the copy.
    NoSpace {
        /// Bytes the copy needs.
        needed: u64,
        /// Bytes the device has free.
        free: u64,
    },
    /// The player cancelled.
    Cancelled,
    /// The picker or the storage failed.
    Failed(String),
}

impl std::fmt::Display for SoundFontError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotSoundFont => f.write_str("That file is not a SoundFont (.sf2)."),
            Self::NoSpace { needed, free } => write!(
                f,
                "Not enough free space: the SoundFont needs {} and {} is free.",
                size_text(*needed),
                size_text(*free)
            ),
            Self::Cancelled => f.write_str("Cancelled."),
            Self::Failed(why) => write!(f, "The SoundFont could not be set: {why}"),
        }
    }
}

impl std::error::Error for SoundFontError {}

/// `bytes` in megabytes, rounded up, for a message.
fn size_text(bytes: u64) -> String {
    format!("{} MB", bytes.div_ceil(1_000_000))
}

fn failed(error: impl std::fmt::Display) -> SoundFontError {
    SoundFontError::Failed(error.to_string())
}

/// What the worker and the screen share.
#[derive(Default)]
struct Shared {
    progress: Mutex<Progress>,
    cancel: AtomicBool,
}

/// A SoundFont being copied and chosen.
pub struct SoundFontJob {
    name: String,
    shared: Arc<Shared>,
    worker: Option<JoinHandle<Result<Settings, SoundFontError>>>,
}

impl SoundFontJob {
    /// Starts checking and copying `picked` into `dir` on a thread of its own. When the copy is
    /// whole, `base` with the new choice is written to `settings_file` and the copy `base` chose
    /// before is deleted. The outcome is the settings written.
    pub fn start(
        picker: Arc<dyn Picker>,
        picked: Picked,
        dir: PathBuf,
        settings_file: PathBuf,
        base: Settings,
    ) -> Self {
        let shared = Arc::new(Shared::default());
        let name = if picked.name.is_empty() {
            UNNAMED.to_owned()
        } else {
            picked.name.clone()
        };
        let worker = {
            let shared = shared.clone();
            std::thread::spawn(move || {
                let job = Work {
                    picker: &*picker,
                    picked: &picked,
                    dir: &dir,
                    settings_file: &settings_file,
                    base: &base,
                    shared: &shared,
                };
                job.run()
            })
        };
        Self {
            name,
            shared,
            worker: Some(worker),
        }
    }

    /// The name the player picked it by.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Returns how far the copy has come.
    pub fn progress(&self) -> Progress {
        *self
            .shared
            .progress
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    /// Asks the copy to stop; it deletes what it wrote and ends with
    /// [`SoundFontError::Cancelled`].
    pub fn cancel(&self) {
        self.shared.cancel.store(true, Ordering::Relaxed);
    }

    /// The outcome, once the worker has ended; `None` while it runs. Asked again after that it
    /// gives `None`.
    pub fn finished(&mut self) -> Option<Result<Settings, SoundFontError>> {
        if !self.worker.as_ref()?.is_finished() {
            return None;
        }
        let outcome = self.worker.take()?.join();
        Some(outcome.unwrap_or_else(|_| Err(failed("the copy stopped unexpectedly"))))
    }
}

/// What the worker thread runs on.
struct Work<'a> {
    picker: &'a dyn Picker,
    picked: &'a Picked,
    dir: &'a Path,
    settings_file: &'a Path,
    base: &'a Settings,
    shared: &'a Shared,
}

impl Work<'_> {
    fn cancelled(&self) -> bool {
        self.shared.cancel.load(Ordering::Relaxed)
    }

    fn report(&self, progress: Progress) {
        *self
            .shared
            .progress
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = progress;
    }

    fn run(&self) -> Result<Settings, SoundFontError> {
        let source = self.picker.open_source(self.picked).map_err(failed)?;
        let size = source
            .list()
            .map_err(failed)?
            .first()
            .map(|entry| entry.size)
            .ok_or_else(|| failed("the file is empty"))?;
        let mut input = source.open(0).map_err(|error| {
            failed(format!("{} could not be opened: {error}", self.picked.name))
        })?;
        // The check comes first: a file that is no SoundFont is turned down before a byte of it
        // is kept.
        let mut head = [0u8; 12];
        input
            .read_exact(&mut head)
            .map_err(|_| SoundFontError::NotSoundFont)?;
        if !is_soundfont_header(&head) {
            return Err(SoundFontError::NotSoundFont);
        }
        std::fs::create_dir_all(self.dir).map_err(failed)?;
        if size > 0
            && let Some(free) = self.picker.free_bytes(self.dir)
            && free < size
        {
            return Err(SoundFontError::NoSpace { needed: size, free });
        }
        let name = stored_name(&self.picked.name, self.dir);
        let staging = self.dir.join(format!("{COPYING_PREFIX}{name}"));
        let target = self.dir.join(&name);
        // A copy a crash left behind.
        let _ = std::fs::remove_file(&staging);
        let total = Progress {
            files_total: 1,
            bytes_total: size,
            ..Progress::default()
        };
        let result = self
            .copy(&head, &mut input, &staging, total)
            .and_then(|()| std::fs::rename(&staging, &target).map_err(failed))
            .and_then(|()| self.choose(&name, &target));
        if result.is_err() {
            let _ = std::fs::remove_file(&staging);
        }
        result
    }

    /// The whole file, `head` (already read) and the rest of `input`, into `staging`.
    fn copy(
        &self,
        head: &[u8],
        input: &mut dyn Read,
        staging: &Path,
        total: Progress,
    ) -> Result<(), SoundFontError> {
        let mut output = std::fs::File::create(staging).map_err(failed)?;
        output.write_all(head).map_err(failed)?;
        let mut done = head.len() as u64;
        let mut buffer = vec![0; CHUNK];
        self.report(Progress {
            bytes_done: done,
            ..total
        });
        loop {
            if self.cancelled() {
                return Err(SoundFontError::Cancelled);
            }
            let read = input.read(&mut buffer).map_err(failed)?;
            if read == 0 {
                break;
            }
            output.write_all(&buffer[..read]).map_err(failed)?;
            done += read as u64;
            self.report(Progress {
                bytes_done: done,
                ..total
            });
        }
        output.sync_all().map_err(failed)?;
        // A size the provider got wrong is what was copied.
        self.report(Progress {
            files_done: 1,
            bytes_done: done,
            bytes_total: done,
            ..total
        });
        Ok(())
    }

    /// The copy `name`, whole at `target`, becomes the setting; the one chosen before is deleted.
    /// On an error the setting is as it was and `target` is deleted.
    fn choose(&self, name: &str, target: &Path) -> Result<Settings, SoundFontError> {
        let outcome = (|| {
            if self.cancelled() {
                return Err(SoundFontError::Cancelled);
            }
            let mut settings = self.base.clone();
            settings.soundfont = SoundFontChoice::File(name.to_owned());
            settings
                .save(self.settings_file)
                .map_err(|error| failed(format!("the setting could not be saved: {error}")))?;
            Ok(settings)
        })();
        match &outcome {
            Ok(_) => {
                if let SoundFontChoice::File(previous) = &self.base.soundfont
                    && previous != name
                {
                    delete_copy(self.dir, previous);
                }
            }
            Err(_) => {
                let _ = std::fs::remove_file(target);
            }
        }
        outcome
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::picker::PickedKind;
    use crate::picker::fake::FakePicker;
    use pretty_assertions::assert_eq;
    use std::io::{self, Read};
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::{Duration, Instant};
    use wolf_host::SoundFontChoice;
    use wolf_host::import::{GameSource, SourceEntry};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let dir = std::env::temp_dir().join(format!(
                "wolf-android-soundfonts-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn names(&self, sub: &str) -> Vec<String> {
            let mut names: Vec<String> = std::fs::read_dir(self.0.join(sub))
                .map(|entries| {
                    entries
                        .flatten()
                        .map(|e| e.file_name().to_string_lossy().into_owned())
                        .collect()
                })
                .unwrap_or_default();
            names.sort();
            names
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// The start of a SoundFont 2 file: a RIFF chunk of form type `sfbk`, then `payload`.
    fn soundfont(payload: &[u8]) -> Vec<u8> {
        let mut bytes = b"RIFF".to_vec();
        bytes.extend_from_slice(&u32::try_from(payload.len() + 4).unwrap().to_le_bytes());
        bytes.extend_from_slice(b"sfbk");
        bytes.extend_from_slice(payload);
        bytes
    }

    fn pick(name: &str) -> Picked {
        Picked {
            kind: PickedKind::File,
            uri: "content://doc/1".into(),
            name: name.into(),
        }
    }

    fn picker_of(name: &str, bytes: Vec<u8>) -> Arc<FakePicker> {
        Arc::new(FakePicker {
            free: Some(u64::MAX),
            ..FakePicker::answering(pick(name), vec![(name.to_owned(), bytes)])
        })
    }

    fn wait(job: &mut SoundFontJob) -> Result<Settings, SoundFontError> {
        let until = Instant::now() + Duration::from_secs(20);
        loop {
            if let Some(outcome) = job.finished() {
                return outcome;
            }
            assert!(Instant::now() < until, "the copy never ended");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn chosen(name: &str) -> Settings {
        Settings::parse(&format!("soundfont=file:{name}\n"))
    }

    /// A job copying the file `name` with `bytes` into `temp/Soundfonts`, over `base`.
    fn start(temp: &TempDir, name: &str, bytes: Vec<u8>, base: Settings) -> SoundFontJob {
        SoundFontJob::start(
            picker_of(name, bytes),
            pick(name),
            temp.0.join("Soundfonts"),
            temp.0.join("internal/settings.ini"),
            base,
        )
    }

    #[test]
    fn a_soundfont_starts_with_riff_and_the_form_type_sfbk() {
        assert!(is_soundfont_header(&soundfont(b"")[..12]));
        assert!(is_soundfont_header(&soundfont(b"more bytes after it")));
        for bad in [
            &b""[..],
            b"RIFF",
            b"RIFF\0\0\0\0sfbk"[..11].as_ref(),
            b"RIFF\0\0\0\0WAVE",
            b"RIFX\0\0\0\0sfbk",
            b"riff\0\0\0\0sfbk",
            b"MThd\0\0\0\x06\0\0\0\x01",
            b"PK\x03\x04\0\0\0\0\0\0\0\0",
        ] {
            assert!(!is_soundfont_header(bad), "{bad:?}");
        }
    }

    #[test]
    fn only_a_name_ending_in_sf2_is_a_soundfont() {
        for name in ["Piano.sf2", "piano.SF2", "a b.Sf2"] {
            assert!(is_soundfont_name(name), "{name}");
        }
        for name in [
            "",
            "sf2",
            "Piano.sf2.txt",
            "Data.wolf",
            "Game.zip",
            "Piano.sf3",
        ] {
            assert!(!is_soundfont_name(name), "{name}");
        }
    }

    #[test]
    fn the_copy_is_named_for_the_pick_and_a_taken_name_gets_a_number() {
        let temp = TempDir::new();
        let dir = temp.0.join("Soundfonts");
        assert_eq!(stored_name("Piano.sf2", &dir), "Piano.sf2");
        assert_eq!(stored_name("My Piano.SF2", &dir), "My Piano.sf2");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("Piano.sf2"), b"x").unwrap();
        assert_eq!(stored_name("Piano.sf2", &dir), "Piano-2.sf2");
        std::fs::write(dir.join("Piano-2.sf2"), b"x").unwrap();
        assert_eq!(stored_name("Piano.sf2", &dir), "Piano-3.sf2");
        // A folder of that name is as taken as a file.
        std::fs::create_dir(dir.join("Organ.sf2")).unwrap();
        assert_eq!(stored_name("Organ.sf2", &dir), "Organ-2.sf2");
    }

    #[test]
    fn the_copys_name_is_always_one_plain_file_name() {
        let temp = TempDir::new();
        for hostile in [
            "../../evil.sf2",
            "a/b/c.sf2",
            r"..\..\evil.sf2",
            ".hidden.sf2",
            "..sf2",
            "...sf2",
            "tab\there.sf2",
            "line\nbreak.sf2",
            ".sf2",
            "",
            "   .sf2",
            &format!("{}.sf2", "x".repeat(400)),
            &format!("{}.sf2", "日".repeat(200)),
        ] {
            let name = stored_name(hostile, &temp.0);
            assert!(
                wolf_host::settings::is_plain_file_name(&name),
                "{hostile:?}: {name:?}"
            );
            assert!(name.ends_with(".sf2"), "{hostile:?}: {name:?}");
        }
        assert_eq!(stored_name("", &temp.0), "soundfont.sf2");
    }

    #[test]
    fn a_valid_soundfont_is_copied_and_chosen_and_nothing_else_is_left() {
        let temp = TempDir::new();
        let bytes = soundfont(&[7; 5000]);
        let mut job = start(&temp, "Piano.sf2", bytes.clone(), Settings::default());
        assert_eq!(job.name(), "Piano.sf2");
        let settings = wait(&mut job).unwrap();
        assert_eq!(
            settings.soundfont,
            SoundFontChoice::File("Piano.sf2".into())
        );
        assert_eq!(
            std::fs::read(temp.0.join("Soundfonts/Piano.sf2")).unwrap(),
            bytes
        );
        assert_eq!(temp.names("Soundfonts"), ["Piano.sf2"], "no hidden copy");
        // The setting is on disk, where the next start reads it.
        assert_eq!(
            Settings::load(&temp.0.join("internal/settings.ini")),
            settings
        );
        let progress = job.progress();
        assert_eq!((progress.files_done, progress.files_total), (1, 1));
        assert_eq!(progress.bytes_done, bytes.len() as u64);
        assert_eq!(progress.bytes_done, progress.bytes_total);
        assert!(job.finished().is_none(), "the outcome is given once");
    }

    #[test]
    fn choosing_another_file_deletes_the_previous_copy_and_keeps_other_settings() {
        let temp = TempDir::new();
        let soundfonts = temp.0.join("Soundfonts");
        std::fs::create_dir_all(&soundfonts).unwrap();
        std::fs::write(soundfonts.join("Old.sf2"), soundfont(b"old")).unwrap();
        let mut base = Settings::parse("tap_walk=on\n");
        base.soundfont = SoundFontChoice::File("Old.sf2".into());
        let settings = wait(&mut start(&temp, "New.sf2", soundfont(b"new"), base)).unwrap();
        assert_eq!(temp.names("Soundfonts"), ["New.sf2"]);
        assert_eq!(settings.soundfont, SoundFontChoice::File("New.sf2".into()));
        for text in [
            settings.to_text(),
            std::fs::read_to_string(temp.0.join("internal/settings.ini")).unwrap(),
        ] {
            assert!(text.contains("soundfont=file:New.sf2\n"), "{text}");
            assert!(
                text.ends_with("tap_walk=on\n"),
                "the other key is kept: {text}"
            );
        }
    }

    #[test]
    fn choosing_a_file_with_the_name_of_the_current_one_keeps_both_until_the_switch() {
        let temp = TempDir::new();
        let soundfonts = temp.0.join("Soundfonts");
        std::fs::create_dir_all(&soundfonts).unwrap();
        std::fs::write(soundfonts.join("Piano.sf2"), soundfont(b"old")).unwrap();
        let settings = wait(&mut start(
            &temp,
            "Piano.sf2",
            soundfont(b"new"),
            chosen("Piano.sf2"),
        ))
        .unwrap();
        assert_eq!(
            settings.soundfont,
            SoundFontChoice::File("Piano-2.sf2".into())
        );
        assert_eq!(
            temp.names("Soundfonts"),
            ["Piano-2.sf2"],
            "the old copy went"
        );
    }

    #[test]
    fn a_file_that_is_no_soundfont_changes_nothing() {
        for bytes in [
            b"not a soundfont at all".to_vec(),
            Vec::new(),
            b"RIFF".to_vec(),
            b"RIFF\0\0\0\0WAVEfmt ".to_vec(),
        ] {
            let temp = TempDir::new();
            let soundfonts = temp.0.join("Soundfonts");
            std::fs::create_dir_all(&soundfonts).unwrap();
            std::fs::write(soundfonts.join("Old.sf2"), soundfont(b"old")).unwrap();
            let error = wait(&mut start(&temp, "Fake.sf2", bytes, chosen("Old.sf2"))).unwrap_err();
            assert_eq!(error, SoundFontError::NotSoundFont);
            assert_eq!(error.to_string(), "That file is not a SoundFont (.sf2).");
            assert_eq!(temp.names("Soundfonts"), ["Old.sf2"], "the old copy stays");
            assert!(
                !temp.0.join("internal/settings.ini").exists(),
                "no setting is written"
            );
        }
    }

    #[test]
    fn too_little_room_is_an_error_before_anything_is_written() {
        let temp = TempDir::new();
        let bytes = soundfont(&[0; 4000]);
        let picker = Arc::new(FakePicker {
            free: Some(100),
            ..FakePicker::answering(pick("Big.sf2"), vec![("Big.sf2".to_owned(), bytes.clone())])
        });
        let mut job = SoundFontJob::start(
            picker,
            pick("Big.sf2"),
            temp.0.join("Soundfonts"),
            temp.0.join("internal/settings.ini"),
            Settings::default(),
        );
        let error = wait(&mut job).unwrap_err();
        assert_eq!(
            error,
            SoundFontError::NoSpace {
                needed: bytes.len() as u64,
                free: 100
            }
        );
        assert!(
            error.to_string().starts_with("Not enough free space"),
            "{error}"
        );
        assert_eq!(temp.names("Soundfonts"), Vec::<String>::new());
        assert!(!temp.0.join("internal/settings.ini").exists());
    }

    #[test]
    fn a_setting_that_cannot_be_saved_leaves_the_old_choice_and_no_copy() {
        let temp = TempDir::new();
        // A folder where the settings file should be: the rename over it fails.
        std::fs::create_dir_all(temp.0.join("internal/settings.ini/inside")).unwrap();
        let error = wait(&mut start(
            &temp,
            "Piano.sf2",
            soundfont(b"x"),
            Settings::default(),
        ))
        .unwrap_err();
        assert!(matches!(error, SoundFontError::Failed(_)), "{error:?}");
        assert!(error.to_string().contains("could not be saved"), "{error}");
        assert_eq!(temp.names("Soundfonts"), Vec::<String>::new());
    }

    #[test]
    fn a_source_that_cannot_be_opened_is_an_error() {
        let temp = TempDir::new();
        let picker = Arc::new(FakePicker {
            free: Some(u64::MAX),
            ..FakePicker::default()
        });
        let mut job = SoundFontJob::start(
            picker,
            pick("Gone.sf2"),
            temp.0.join("Soundfonts"),
            temp.0.join("internal/settings.ini"),
            Settings::default(),
        );
        assert!(matches!(wait(&mut job), Err(SoundFontError::Failed(_))));
        assert_eq!(temp.names("Soundfonts"), Vec::<String>::new());
    }

    /// A SoundFont of `total` bytes that stalls once `gate` is shut, after `stall_at` bytes.
    struct SlowSource {
        total: usize,
        stall_at: usize,
        gate: Arc<std::sync::atomic::AtomicBool>,
    }

    struct SlowReader {
        source: Arc<SlowSource>,
        at: usize,
        head: Vec<u8>,
    }

    impl Read for SlowReader {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            while self.at >= self.source.stall_at && !self.source.gate.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(2));
            }
            let count = buffer.len().min(self.source.total - self.at).min(64 * 1024);
            for (offset, byte) in buffer[..count].iter_mut().enumerate() {
                *byte = self.head.get(self.at + offset).copied().unwrap_or(0);
            }
            self.at += count;
            Ok(count)
        }
    }

    struct SlowPicker(Arc<SlowSource>);

    struct ArcSource(Arc<SlowSource>);

    impl GameSource for ArcSource {
        fn list(&self) -> Result<Vec<SourceEntry>, String> {
            Ok(vec![SourceEntry {
                path: "Slow.sf2".into(),
                size: self.0.total as u64,
            }])
        }

        fn open(&self, _: usize) -> io::Result<Box<dyn Read>> {
            Ok(Box::new(SlowReader {
                source: Arc::clone(&self.0),
                at: 0,
                head: soundfont(&[]),
            }))
        }
    }

    impl Picker for SlowPicker {
        fn pick_folder(&self) {}
        fn pick_file(&self) {}
        fn pick_soundfont(&self) {}
        fn take_picked(&self) -> Option<Picked> {
            None
        }
        fn open_source<'a>(&'a self, _: &Picked) -> Result<Box<dyn GameSource + 'a>, String> {
            Ok(Box::new(ArcSource(Arc::clone(&self.0))))
        }
        fn free_bytes(&self, _: &Path) -> Option<u64> {
            Some(u64::MAX)
        }
    }

    #[test]
    fn a_cancel_in_the_middle_of_the_copy_leaves_the_old_choice_and_no_partial_file() {
        let temp = TempDir::new();
        let soundfonts = temp.0.join("Soundfonts");
        std::fs::create_dir_all(&soundfonts).unwrap();
        std::fs::write(soundfonts.join("Old.sf2"), soundfont(b"old")).unwrap();
        let source = Arc::new(SlowSource {
            total: 4 * 1024 * 1024,
            stall_at: 1024 * 1024,
            gate: Arc::default(),
        });
        let mut job = SoundFontJob::start(
            Arc::new(SlowPicker(Arc::clone(&source))),
            pick("Slow.sf2"),
            soundfonts.clone(),
            temp.0.join("internal/settings.ini"),
            chosen("Old.sf2"),
        );
        // Wait until a megabyte is in the hidden copy, then stop it.
        let until = Instant::now() + Duration::from_secs(20);
        while job.progress().bytes_done < 1024 * 1024 {
            assert!(Instant::now() < until, "the copy never began");
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(
            temp.names("Soundfonts").iter().any(|n| n.starts_with('.')),
            "the copy is under a hidden name until it is whole: {:?}",
            temp.names("Soundfonts")
        );
        assert!(job.finished().is_none());
        job.cancel();
        source.gate.store(true, Ordering::Relaxed);
        assert_eq!(wait(&mut job).unwrap_err(), SoundFontError::Cancelled);
        assert_eq!(temp.names("Soundfonts"), ["Old.sf2"]);
        assert!(!temp.0.join("internal/settings.ini").exists());
    }

    #[test]
    fn a_stale_hidden_copy_does_not_block_a_new_one() {
        let temp = TempDir::new();
        let soundfonts = temp.0.join("Soundfonts");
        std::fs::create_dir_all(&soundfonts).unwrap();
        std::fs::write(soundfonts.join(".copying-Piano.sf2"), b"a crash left this").unwrap();
        wait(&mut start(
            &temp,
            "Piano.sf2",
            soundfont(b"x"),
            Settings::default(),
        ))
        .unwrap();
        assert_eq!(temp.names("Soundfonts"), ["Piano.sf2"]);
    }

    #[test]
    fn deleting_a_copy_touches_only_a_plain_name_in_the_folder() {
        let temp = TempDir::new();
        let soundfonts = temp.0.join("Soundfonts");
        std::fs::create_dir_all(&soundfonts).unwrap();
        std::fs::write(soundfonts.join("Piano.sf2"), b"x").unwrap();
        std::fs::write(temp.0.join("outside.sf2"), b"x").unwrap();
        delete_copy(&soundfonts, "../outside.sf2");
        delete_copy(&soundfonts, "missing.sf2");
        assert!(temp.0.join("outside.sf2").exists());
        delete_copy(&soundfonts, "Piano.sf2");
        assert_eq!(temp.names("Soundfonts"), Vec::<String>::new());
    }
}
