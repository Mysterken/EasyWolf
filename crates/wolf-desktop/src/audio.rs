//! Desktop audio through `rodio`: sound effects and looping background
//! music from the game's `Data` directory.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rodio::source::ChannelVolume;
use rodio::{Decoder, OutputStream, OutputStreamHandle, Sink, Source};
use wolf_core::{AudioEngine, BgmTrack, SoundEffect};

/// Decoded files kept in memory; the cache is emptied when it grows past this.
pub const SOUND_CACHE_LIMIT: usize = 64;

/// Encoded file bytes, shared between plays.
type SoundBytes = Arc<[u8]>;

/// An open output device.
struct Output {
    /// Dropping the stream stops all audio, so it lives as long as the host.
    _stream: OutputStream,
    handle: OutputStreamHandle,
    bgm: RefCell<Option<Sink>>,
}

/// Plays audio on the default output device, or nothing when there is none
/// (headless machines, containers): every call is then a no-op.
pub struct DesktopAudio {
    data_dir: Option<PathBuf>,
    output: Option<Output>,
    cache: RefCell<HashMap<PathBuf, SoundBytes>>,
    /// Files already reported as unplayable, so each is reported once.
    reported: RefCell<HashSet<String>>,
}

impl DesktopAudio {
    /// Opens the default output device; without one, logs a warning and
    /// stays silent.
    pub fn new(data_dir: Option<PathBuf>) -> Self {
        let output = match OutputStream::try_default() {
            Ok((stream, handle)) => Some(Output {
                _stream: stream,
                handle,
                bgm: RefCell::new(None),
            }),
            Err(error) => {
                eprintln!("warning: no audio output ({error}); running silent");
                None
            }
        };
        Self {
            output,
            ..Self::silent(data_dir)
        }
    }

    /// Resolves and decodes files but never opens a device.
    pub fn silent(data_dir: Option<PathBuf>) -> Self {
        Self {
            data_dir,
            output: None,
            cache: RefCell::new(HashMap::new()),
            reported: RefCell::new(HashSet::new()),
        }
    }

    pub fn has_output(&self) -> bool {
        self.output.is_some()
    }

    /// The file `relative` names: `Data/<relative>` (WOLF `\\` separators
    /// allowed), else its file name inside `Data/<fallback>/`.
    pub fn resolve(&self, relative: &str, fallback: &str) -> Option<PathBuf> {
        let dir = self.data_dir.as_deref()?;
        let normalized = relative.replace('\\', "/");
        let file_name = Path::new(&normalized).file_name()?;
        [dir.join(&normalized), dir.join(fallback).join(file_name)]
            .into_iter()
            .find(|path| path.is_file())
    }

    /// The decoded file at `relative`, or `None` (reported once) when it is
    /// missing, MIDI, or not a supported format.
    pub fn decode(&self, relative: &str, fallback: &str) -> Option<Decoder<Cursor<SoundBytes>>> {
        let bytes = self.bytes(relative, fallback)?;
        Decoder::new(Cursor::new(bytes))
            .map_err(|error| self.report(relative, &error.to_string()))
            .ok()
    }

    /// File bytes, cached.
    fn bytes(&self, relative: &str, fallback: &str) -> Option<SoundBytes> {
        if is_midi(relative) {
            self.report(relative, "MIDI playback is not supported");
            return None;
        }
        let Some(path) = self.resolve(relative, fallback) else {
            self.report(relative, "file not found");
            return None;
        };
        if let Some(bytes) = self.cache.borrow().get(&path) {
            return Some(Arc::clone(bytes));
        }
        let bytes: SoundBytes = std::fs::read(&path)
            .map_err(|error| self.report(relative, &error.to_string()))
            .ok()?
            .into();
        let mut cache = self.cache.borrow_mut();
        if cache.len() >= SOUND_CACHE_LIMIT {
            cache.clear();
        }
        cache.insert(path, Arc::clone(&bytes));
        Some(bytes)
    }

    fn report(&self, file: &str, reason: &str) {
        if self.reported.borrow_mut().insert(file.to_owned()) {
            eprintln!("warning: cannot play {file}: {reason}");
        }
    }
}

impl AudioEngine for DesktopAudio {
    fn play_sound(&self, sound: &SoundEffect) {
        let Some(output) = &self.output else {
            return;
        };
        let Some(source) = self.decode(&sound.file, "SE") else {
            return;
        };
        let (left, right) = pan_gains(sound.pan);
        let source = source
            .convert_samples::<f32>()
            .amplify(sound.volume)
            .speed(sound.pitch);
        let panned = ChannelVolume::new(source, vec![left, right]);
        if let Err(error) = output.handle.play_raw(panned) {
            self.report(&sound.file, &error.to_string());
        }
    }

    fn play_bgm(&self, bgm: &BgmTrack) {
        let Some(output) = &self.output else {
            return;
        };
        self.stop_bgm();
        let Some(bytes) = self.bytes(&bgm.file, "BGM") else {
            return;
        };
        let looped = match Decoder::new_looped(Cursor::new(bytes)) {
            Ok(looped) => looped,
            Err(error) => return self.report(&bgm.file, &error.to_string()),
        };
        match Sink::try_new(&output.handle) {
            Ok(sink) => {
                sink.append(looped.amplify(bgm.volume).speed(bgm.pitch));
                *output.bgm.borrow_mut() = Some(sink);
            }
            Err(error) => self.report(&bgm.file, &error.to_string()),
        }
    }

    fn stop_bgm(&self) {
        if let Some(output) = &self.output {
            if let Some(sink) = output.bgm.borrow_mut().take() {
                sink.stop();
            }
        }
    }
}

fn is_midi(file: &str) -> bool {
    Path::new(file)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("mid") || ext.eq_ignore_ascii_case("midi"))
}

/// Left and right gains for `pan` (`-1.0` left .. `1.0` right): the far
/// side fades out, the near side stays at full gain.
pub fn pan_gains(pan: f32) -> (f32, f32) {
    let pan = pan.clamp(-1.0, 1.0);
    ((1.0 - pan).min(1.0), (1.0 + pan).min(1.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn sample_data() -> Option<PathBuf> {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.targets/wolf_game/Data");
        if dir.is_dir() {
            Some(dir)
        } else {
            eprintln!("skipped: {} not found", dir.display());
            None
        }
    }

    fn sound(file: &str) -> SoundEffect {
        SoundEffect {
            file: file.to_owned(),
            volume: 1.0,
            pitch: 1.0,
            pan: 0.0,
        }
    }

    #[test]
    fn pans_by_fading_the_far_side() {
        assert_eq!(pan_gains(0.0), (1.0, 1.0));
        assert_eq!(pan_gains(-1.0), (1.0, 0.0));
        assert_eq!(pan_gains(0.5), (0.5, 1.0));
        assert_eq!(pan_gains(7.0), (0.0, 1.0));
    }

    #[test]
    fn missing_files_and_devices_do_not_panic() {
        let audio = DesktopAudio::silent(None);
        assert!(!audio.has_output());
        audio.play_sound(&sound("SE/Nope.ogg"));
        audio.play_bgm(&BgmTrack {
            file: "BGM/Nope.ogg".to_owned(),
            volume: 1.0,
            pitch: 1.0,
        });
        audio.stop_bgm();
        assert!(audio.decode("SE/Nope.ogg", "SE").is_none());
        // A directory without the file, a non-audio file, and MIDI.
        let dir = std::env::temp_dir().join(format!("easywolf-audio-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("SE")).unwrap();
        std::fs::write(dir.join("SE/bad.ogg"), b"not vorbis").unwrap();
        let audio = DesktopAudio::silent(Some(dir.clone()));
        assert!(audio.decode("SE/missing.ogg", "SE").is_none());
        assert!(audio.decode("SE/bad.ogg", "SE").is_none());
        assert!(audio.decode("BGM/Town.mid", "BGM").is_none());
        assert!(audio.reported.borrow().contains("BGM/Town.mid"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolves_files_relative_to_data_or_their_folder() {
        let Some(dir) = sample_data() else {
            return;
        };
        let audio = DesktopAudio::silent(Some(dir.clone()));
        let get = dir.join("SE/System_Get2_wolf.ogg");
        assert_eq!(
            audio.resolve("SE/System_Get2_wolf.ogg", "SE"),
            Some(get.clone())
        );
        assert_eq!(
            audio.resolve(r"SE\System_Get2_wolf.ogg", "SE"),
            Some(get.clone())
        );
        assert_eq!(audio.resolve("System_Get2_wolf.ogg", "SE"), Some(get));
        assert_eq!(audio.resolve("SE/Nope.ogg", "SE"), None);
    }

    #[test]
    fn sample_game_sound_effects_decode() {
        let Some(dir) = sample_data() else {
            return;
        };
        let audio = DesktopAudio::silent(Some(dir));
        for file in [
            "SE/System_Get2_wolf.ogg",
            "SE/Effect_Bomb1_panop.ogg",
            "SystemFile/SE_Enter.ogg",
            "SystemFile/SE_Cursor.ogg",
        ] {
            let decoder = audio.decode(file, "SE").unwrap_or_else(|| panic!("{file}"));
            assert!(
                decoder.sample_rate() > 0 && decoder.channels() > 0,
                "{file}"
            );
            assert!(decoder.take(1024).count() > 0, "{file} has samples");
        }
        // Decoded twice, read once: the second comes from the cache.
        audio.decode("SE/System_Get2_wolf.ogg", "SE").unwrap();
        assert_eq!(audio.cache.borrow().len(), 4);
    }
}
