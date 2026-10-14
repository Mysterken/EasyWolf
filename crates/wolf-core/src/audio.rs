//! Audio requests (sound effects and background music) and the platform
//! trait that plays them. No audio I/O happens here.

use std::cell::RefCell;
use std::rc::Rc;

use crate::database::{Databases, DbAddress, DbCell, DbKind};

/// System database type listing sound effects: file, volume %, pitch %.
pub const SE_LIST_TYPE: i32 = 3;
/// System database type listing background music: file, volume %, pitch %.
pub const BGM_LIST_TYPE: i32 = 1;
/// System database type of the map settings; one row per map ID.
pub const MAP_SETTINGS_TYPE: i32 = 0;
/// Map settings "BGM Number (From List)" value meaning "use the BGM
/// filename field" (its name: "BGM Filename (Number=-3)").
pub const BGM_FROM_FILENAME: i32 = -3;

/// A sound effect to play once.
#[derive(Debug, Clone, PartialEq)]
pub struct SoundEffect {
    /// Path relative to the `Data` directory, such as `SE/System_Get2_wolf.ogg`.
    pub file: String,
    /// Gain: `1.0` plays the file as is (WOLF's 100 %).
    pub volume: f32,
    /// Playback speed: `1.0` is the file's own pitch (WOLF's 100 %).
    pub pitch: f32,
    /// `-1.0` left to `1.0` right.
    pub pan: f32,
}

impl SoundEffect {
    /// The effect `file` at WOLF's `volume` / `pitch` percentages (gain up
    /// to 2, speed 0.5 to 2) and `pan` (`-1.0` to `1.0`).
    pub fn from_percents(file: String, volume: i32, pitch: i32, pan: f32) -> Self {
        Self {
            file,
            volume: percent(volume, 2.0),
            pitch: percent(pitch, 2.0).max(0.5),
            pan,
        }
    }
}

/// A looping background music track.
#[derive(Debug, Clone, PartialEq)]
pub struct BgmTrack {
    pub file: String,
    pub volume: f32,
    pub pitch: f32,
}

/// A change of background music asked for by an event (command 140), for
/// the host to carry out. Percentages as the command gives them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BgmChange {
    Play {
        file: String,
        volume: i32,
        pitch: i32,
    },
    Stop,
}

impl BgmChange {
    /// The track to play, or `None` to stop.
    pub fn track(&self) -> Option<BgmTrack> {
        match self {
            Self::Play {
                file,
                volume,
                pitch,
            } => Some(BgmTrack {
                file: file.clone(),
                volume: percent(*volume, 4.0),
                pitch: percent(*pitch, 4.0),
            }),
            Self::Stop => None,
        }
    }
}

/// Plays audio for the engine. Implementations decide how (or whether);
/// calls must not block.
pub trait AudioEngine {
    fn play_sound(&self, sound: &SoundEffect);
    /// Replaces the playing track (if any) with `bgm`, looping.
    fn play_bgm(&self, bgm: &BgmTrack);
    fn stop_bgm(&self);
}

/// An [`AudioEngine`] that plays nothing.
#[derive(Debug, Clone, Copy, Default)]
pub struct NullAudio;

impl AudioEngine for NullAudio {
    fn play_sound(&self, _sound: &SoundEffect) {}
    fn play_bgm(&self, _bgm: &BgmTrack) {}
    fn stop_bgm(&self) {}
}

/// What a [`RecordingAudio`] was asked to do.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AudioLog {
    pub sounds: Vec<SoundEffect>,
    /// The track playing, if any.
    pub bgm: Option<BgmTrack>,
    /// Every track started, in order.
    pub bgm_history: Vec<BgmTrack>,
}

/// An [`AudioEngine`] that plays nothing and records every request; clones
/// share one log, so a test can keep one while the engine owns another.
#[derive(Debug, Clone, Default)]
pub struct RecordingAudio {
    log: Rc<RefCell<AudioLog>>,
}

impl RecordingAudio {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn log(&self) -> AudioLog {
        self.log.borrow().clone()
    }
}

impl AudioEngine for RecordingAudio {
    fn play_sound(&self, sound: &SoundEffect) {
        self.log.borrow_mut().sounds.push(sound.clone());
    }

    fn play_bgm(&self, bgm: &BgmTrack) {
        let mut log = self.log.borrow_mut();
        log.bgm = Some(bgm.clone());
        log.bgm_history.push(bgm.clone());
    }

    fn stop_bgm(&self) {
        self.log.borrow_mut().bgm = None;
    }
}

/// WOLF's percentages as factors: `percent / 100`, clamped to `0..=max`.
pub fn percent(value: i32, max: f32) -> f32 {
    (value as f32 / 100.0).clamp(0.0, max)
}

/// The track map `map_id` plays: its map settings row in the system
/// database either names a file (`BGM_FROM_FILENAME`, "file\r\nvolume\r\n
/// pitch\r\n..." in the "BGM Filename" field) or a row of the BGM list.
/// `None` for other numbers (no change), missing rows or empty names.
pub fn map_bgm(databases: &Databases, map_id: u32) -> Option<BgmTrack> {
    let row = i32::try_from(map_id).ok()?;
    let number = match system_cell(databases, MAP_SETTINGS_TYPE, row, 1)? {
        DbCell::Int(n) => n,
        DbCell::Str(_) => return None,
    };
    let (file, volume, pitch) = if number == BGM_FROM_FILENAME {
        let DbCell::Str(spec) = system_cell(databases, MAP_SETTINGS_TYPE, row, 5)? else {
            return None;
        };
        parse_audio_spec(&spec)
    } else if number >= 0 {
        list_entry(databases, BGM_LIST_TYPE, number)?
    } else {
        return None;
    };
    (!file.is_empty()).then(|| BgmTrack {
        file,
        volume: percent(volume, 4.0),
        pitch: percent(pitch, 4.0),
    })
}

/// The BGM list row map `map_id` plays, when its settings pick one from
/// the list (what command 124 reads as "Playing BGM Number (Only BGM
/// Selected from `SysDB`)"); `None` for a file name, no music, or a row the
/// list does not have.
pub fn map_bgm_number(databases: &Databases, map_id: u32) -> Option<i32> {
    let row = i32::try_from(map_id).ok()?;
    match system_cell(databases, MAP_SETTINGS_TYPE, row, 1)? {
        DbCell::Int(n) if n >= 0 && list_entry(databases, BGM_LIST_TYPE, n).is_some() => Some(n),
        _ => None,
    }
}

/// Row `n` of a system database sound list: `(file, volume %, pitch %)`.
pub fn list_entry(databases: &Databases, list_type: i32, n: i32) -> Option<(String, i32, i32)> {
    let DbCell::Str(file) = system_cell(databases, list_type, n, 0)? else {
        return None;
    };
    let int = |field| match system_cell(databases, list_type, n, field) {
        Some(DbCell::Int(v)) => v,
        _ => 100,
    };
    Some((file, int(1), int(2)))
}

/// `"file\r\nvolume\r\npitch\r\n..."`, volume and pitch defaulting to 100.
pub fn parse_audio_spec(spec: &str) -> (String, i32, i32) {
    let mut parts = spec.split('\n').map(|part| part.trim_end_matches('\r'));
    let file = parts.next().unwrap_or("").trim().to_owned();
    let mut number = || {
        parts
            .next()
            .and_then(|p| p.trim().parse().ok())
            .unwrap_or(100)
    };
    let volume = number();
    let pitch = number();
    (file, volume, pitch)
}

fn system_cell(databases: &Databases, type_index: i32, data: i32, field: i32) -> Option<DbCell> {
    let address = DbAddress {
        type_name: None,
        type_index,
        data_name: None,
        data_index: data,
        field_name: None,
        field_index: field,
    };
    databases.get(DbKind::System, &address)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::test_system_database;
    use pretty_assertions::assert_eq;

    fn databases() -> Databases {
        Databases {
            system: Some(test_system_database()),
            ..Databases::default()
        }
    }

    #[test]
    fn parses_audio_specs() {
        // Sample Game map settings, "Dungeon".
        assert_eq!(
            parse_audio_spec("BGM/Dungeon02_Koya.mid\r\n80\r\n100\r\n0"),
            ("BGM/Dungeon02_Koya.mid".to_owned(), 80, 100)
        );
        assert_eq!(
            parse_audio_spec("BGM/a.ogg"),
            ("BGM/a.ogg".to_owned(), 100, 100)
        );
        assert_eq!(parse_audio_spec(""), (String::new(), 100, 100));
        assert_eq!(parse_audio_spec("x\r\nloud"), ("x".to_owned(), 100, 100));
    }

    #[test]
    fn resolves_map_bgm_from_filename_or_list() {
        let dbs = databases();
        // Map 0: number -3, the filename field.
        assert_eq!(
            map_bgm(&dbs, 0),
            Some(BgmTrack {
                file: "BGM/Field01_Juno.mid".to_owned(),
                volume: 1.0,
                pitch: 1.0,
            })
        );
        // Map 1: list row 1 (110 %, 90 %).
        assert_eq!(
            map_bgm(&dbs, 1),
            Some(BgmTrack {
                file: "BGM/Battle.ogg".to_owned(),
                volume: 1.1,
                pitch: 0.9,
            })
        );
        // Map 2: -1, no change; map 9: no row; no system database.
        assert_eq!(map_bgm(&dbs, 2), None);
        assert_eq!(map_bgm(&dbs, 9), None);
        assert_eq!(map_bgm(&Databases::default(), 0), None);
        // Only a list row has a number.
        assert_eq!(map_bgm_number(&dbs, 0), None);
        assert_eq!(map_bgm_number(&dbs, 1), Some(1));
        assert_eq!(map_bgm_number(&dbs, 2), None);
        assert_eq!(map_bgm_number(&Databases::default(), 0), None);
    }

    #[test]
    fn reads_sound_list_entries() {
        let dbs = databases();
        assert_eq!(
            list_entry(&dbs, SE_LIST_TYPE, 1),
            Some(("SystemFile/SE_Cursor.ogg".to_owned(), 50, 120))
        );
        assert_eq!(list_entry(&dbs, SE_LIST_TYPE, 7), None);
        assert_eq!(percent(250, 2.0), 2.0);
        assert_eq!(percent(-5, 2.0), 0.0);
    }

    #[test]
    fn recording_audio_shares_its_log() {
        let audio = RecordingAudio::new();
        let engine: Box<dyn AudioEngine> = Box::new(audio.clone());
        let sound = SoundEffect {
            file: "SE/a.ogg".to_owned(),
            volume: 1.0,
            pitch: 1.0,
            pan: 0.0,
        };
        let track = BgmTrack {
            file: "BGM/b.ogg".to_owned(),
            volume: 0.8,
            pitch: 1.0,
        };
        engine.play_sound(&sound);
        engine.play_bgm(&track);
        let log = audio.log();
        assert_eq!(
            (log.sounds, log.bgm.clone()),
            (vec![sound], Some(track.clone()))
        );
        engine.stop_bgm();
        assert_eq!(audio.log().bgm, None);
        assert_eq!(audio.log().bgm_history, vec![track]);
    }
}
