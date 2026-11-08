//! MIDI background music: Standard MIDI Files synthesized through a
//! SoundFont with `rustysynth` and streamed as a `rodio` source.
//!
//! Synthesis, the SoundFont loader and the MIDI source are shared with the other native front ends
//! ([`wolf_host::native_audio`]); what is the desktop's is where to find a SoundFont.
//!
//! There is always a SoundFont: when no file is configured or found, or the
//! configured one cannot be read, the General MIDI SoundFont built into the
//! binary plays instead.

use std::fmt;
use std::path::{Path, PathBuf};

use wolf_host::native_audio::{SOUNDFONT_ENV, SoundFontCandidate, SoundFontInput, SoundFontLoader};

/// The engine's own General MIDI SoundFont (microGM, 2.6 MB, WTFPL), the
/// last resort when no other SoundFont is available.
const EMBEDDED_SOUNDFONT: &[u8] = include_bytes!("../../wolf-web/assets/soundfont.sf2");

/// System-wide General MIDI SoundFont files, in order of preference. Windows
/// ships none (its MIDI synthesizer has no `.sf2`).
#[cfg(not(windows))]
const SYSTEM_SOUNDFONTS: &[&str] = &[
    "/usr/share/sounds/sf2/FluidR3_GM.sf2",
    "/usr/share/sounds/sf2/default-GM.sf2",
    "/usr/share/soundfonts/default.sf2",
];
#[cfg(windows)]
const SYSTEM_SOUNDFONTS: &[&str] = &[];

/// Where a SoundFont comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SoundFontSource {
    /// A `.sf2` file on disk.
    File(PathBuf),
    /// The SoundFont built into the binary.
    Embedded,
}

impl fmt::Display for SoundFontSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::File(path) => write!(f, "{}", path.display()),
            Self::Embedded => f.write_str("built-in General MIDI"),
        }
    }
}

/// The SoundFont to use: `EASYWOLF_SOUNDFONT`, else a `.sf2` in the game
/// folder (the data directory's parent), else one in the data directory,
/// else a system SoundFont, else the one built into the binary.
pub fn find_soundfont(data_dir: Option<&Path>) -> SoundFontSource {
    let env = std::env::var_os(SOUNDFONT_ENV).map(PathBuf::from);
    if let Some(path) = env.as_deref().filter(|path| !path.is_file()) {
        eprintln!(
            "warning: {SOUNDFONT_ENV}={} is not a file; searching elsewhere",
            path.display()
        );
    }
    resolve_soundfont(env, data_dir, SYSTEM_SOUNDFONTS)
}

/// [`find_soundfont`] with explicit inputs.
fn resolve_soundfont(
    env: Option<PathBuf>,
    data_dir: Option<&Path>,
    system: &[&str],
) -> SoundFontSource {
    first_soundfont(env, data_dir, system).map_or(SoundFontSource::Embedded, SoundFontSource::File)
}

/// [`find_soundfont`] with explicit inputs.
fn first_soundfont(
    env: Option<PathBuf>,
    data_dir: Option<&Path>,
    system: &[&str],
) -> Option<PathBuf> {
    if let Some(path) = env.filter(|path| path.is_file()) {
        return Some(path);
    }
    if let Some(dir) = data_dir {
        let game_dir = match dir.parent() {
            Some(parent) if parent.as_os_str().is_empty() => Path::new("."),
            Some(parent) => parent,
            None => dir,
        };
        if let Some(path) = sf2_in(game_dir).or_else(|| sf2_in(dir)) {
            return Some(path);
        }
    }
    system.iter().map(PathBuf::from).find(|path| path.is_file())
}

/// The first `.sf2` file in `dir` by name.
fn sf2_in(dir: &Path) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|path| {
            path.is_file()
                && path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("sf2"))
        })
        .min()
}

/// The loader of the SoundFont at `source`. A file that cannot be read gives way to the built-in
/// SoundFont, so music is never lost to a bad path.
pub fn soundfont_loader(source: &SoundFontSource) -> SoundFontLoader {
    let embedded = || {
        SoundFontCandidate::new(
            SoundFontSource::Embedded.to_string(),
            SoundFontInput::Static(EMBEDDED_SOUNDFONT),
        )
    };
    let mut candidates = Vec::new();
    if let SoundFontSource::File(path) = source {
        candidates.push(SoundFontCandidate::new(
            path.display().to_string(),
            SoundFontInput::File(path.clone()),
        ));
    }
    candidates.push(embedded());
    SoundFontLoader::new(move || candidates).with_notice(|message| {
        eprintln!("warning: {message}");
        log::warn!("{message}");
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use rustysynth::{MidiFile, MidiFileLoopType, SoundFont};
    use std::io::Cursor;
    use std::sync::{Arc, OnceLock};
    use wolf_host::native_audio::test_support::{one_note_midi, wait_for};
    use wolf_host::native_audio::{MidiSource, SoundFontSlot, load_soundfont};

    /// The built-in SoundFont, loaded once for every test.
    pub(crate) fn test_soundfont() -> Option<Arc<SoundFont>> {
        static SOUNDFONT: OnceLock<Option<Arc<SoundFont>>> = OnceLock::new();
        SOUNDFONT
            .get_or_init(|| {
                Some(Arc::new(
                    load_soundfont(&mut Cursor::new(EMBEDDED_SOUNDFONT)).ok()?,
                ))
            })
            .clone()
    }

    /// A slot holding an already loaded SoundFont.
    pub(crate) fn loaded_slot(soundfont: Arc<SoundFont>) -> SoundFontSlot {
        Arc::new(OnceLock::from(Some(soundfont)))
    }

    fn parse(bytes: &[u8]) -> Arc<MidiFile> {
        let midi =
            MidiFile::new_with_loop_type(&mut Cursor::new(bytes), MidiFileLoopType::RpgMaker)
                .unwrap();
        Arc::new(midi)
    }

    fn peak(samples: impl Iterator<Item = f32>) -> f32 {
        samples.fold(0.0, |peak, sample| peak.max(sample.abs()))
    }

    #[test]
    fn a_missing_file_gives_way_to_the_built_in_soundfont() {
        let loader = soundfont_loader(&SoundFontSource::File(PathBuf::from(
            "/nonexistent/easywolf.sf2",
        )));
        assert!(!loader.failed());
        let slot = loader.slot();
        wait_for(&slot);
        assert!(std::sync::Arc::ptr_eq(&slot, &loader.slot()), "loaded once");
        // The built-in SoundFont took the missing file's place.
        assert!(!loader.failed());
        assert!(matches!(slot.get(), Some(Some(_))));
    }

    #[test]
    fn loader_falls_back_when_a_file_is_not_a_soundfont() {
        let dir = std::env::temp_dir().join(format!("easywolf-sf2-bad-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let bad = dir.join("bad.sf2");
        std::fs::write(&bad, b"not a soundfont").unwrap();
        let slot = soundfont_loader(&SoundFontSource::File(bad)).slot();
        wait_for(&slot);
        assert!(matches!(slot.get(), Some(Some(_))));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_embedded_soundfont_loads_and_plays_a_note() {
        let loader = soundfont_loader(&SoundFontSource::Embedded);
        let slot = loader.slot();
        wait_for(&slot);
        assert!(!loader.failed());
        let source = MidiSource::offline(parse(&one_note_midi()), slot, false);
        let samples: Vec<f32> = source.collect();
        assert!(samples.len() >= 44_100, "{} samples", samples.len());
        assert!(peak(samples.into_iter()) > 0.01);
    }

    #[test]
    fn nothing_found_resolves_to_the_embedded_soundfont() {
        let root = std::env::temp_dir().join(format!("easywolf-sf2-none-{}", std::process::id()));
        let data = root.join("Data");
        std::fs::create_dir_all(&data).unwrap();
        let missing = Some(root.join("missing.sf2"));
        assert_eq!(
            resolve_soundfont(missing, Some(&data), &[]),
            SoundFontSource::Embedded
        );
        assert_eq!(
            resolve_soundfont(None, None, &[]),
            SoundFontSource::Embedded
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_loose_or_configured_file_takes_precedence_over_the_embedded_one() {
        let root = std::env::temp_dir().join(format!("easywolf-sf2-pref-{}", std::process::id()));
        let data = root.join("Data");
        std::fs::create_dir_all(&data).unwrap();
        // A `.sf2` beside the data directory beats the embedded fallback.
        let loose = data.join("Game.sf2");
        std::fs::write(&loose, b"").unwrap();
        assert_eq!(
            resolve_soundfont(None, Some(&data), &[]),
            SoundFontSource::File(loose)
        );
        // The environment variable's file beats both.
        let env = root.join("env.sf2");
        std::fs::write(&env, b"").unwrap();
        assert_eq!(
            resolve_soundfont(Some(env.clone()), Some(&data), &[]),
            SoundFontSource::File(env)
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn soundfont_search_order() {
        let root = std::env::temp_dir().join(format!("easywolf-sf2-{}", std::process::id()));
        let data = root.join("Data");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(root.join("sys")).unwrap();
        let system = root.join("sys/system.sf2");
        std::fs::write(&system, b"").unwrap();
        let system_list = [system.to_str().unwrap()];
        let missing = Some(root.join("missing.sf2"));

        // System only, then the data directory, then the game folder.
        assert_eq!(
            first_soundfont(missing.clone(), Some(&data), &system_list[..0]),
            None
        );
        assert_eq!(
            first_soundfont(missing.clone(), Some(&data), &system_list),
            Some(system.clone())
        );
        std::fs::write(data.join("Game.SF2"), b"").unwrap();
        assert_eq!(
            first_soundfont(missing.clone(), Some(&data), &system_list),
            Some(data.join("Game.SF2"))
        );
        std::fs::write(root.join("b.sf2"), b"").unwrap();
        std::fs::write(root.join("a.sf2"), b"").unwrap();
        assert_eq!(
            first_soundfont(missing, Some(&data), &system_list),
            Some(root.join("a.sf2"))
        );
        // The variable wins when it names a file.
        assert_eq!(
            first_soundfont(Some(system.clone()), Some(&data), &[]),
            Some(system)
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
