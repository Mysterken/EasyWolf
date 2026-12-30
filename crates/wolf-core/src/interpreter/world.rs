//! The world an event runs against (`EventWorld`), its requests to the runner, and the
//! sound bookkeeping it keeps for saves.

use super::*;
use crate::clock_tape::ClockTape;

impl EventWorld {
    /// A handle on the game's one generator, the one the variables hold:
    /// event commands, routes, `8_000_000 + x` references and system
    /// variable 110 all draw from and re-seed it.
    pub fn random(&self) -> SharedRandom {
        self.variables.random().share()
    }

    /// Starts the game's generator over as `random`.
    pub fn set_random(&self, random: SeededRandom) {
        self.variables.random().replace(random);
    }

    /// The game's generator replays `tape` from here on.
    pub fn set_random_tape(&self, tape: TapeRandom) {
        self.variables.random().replace_tape(tape);
    }

    /// The game's clock readings are `tape` from here on.
    pub fn set_clock_tape(&self, tape: ClockTape) {
        self.variables.clock_tape().install(tape);
    }

    /// Back to boot values (command 174), keeping what the host
    /// installed: the common events, the saves, the string services, the
    /// measuring of images and text, and the settings it took from the
    /// system information. The databases are the game's files' again.
    pub fn reset_game(&mut self) {
        if let Some(boot) = &self.databases_at_boot {
            self.databases = Databases::clone(boot);
        }
        // A fact of the machine, which a new game keeps.
        let system_language = self.variables.system_language;
        let basic_folder = std::mem::take(&mut self.variables.basic_folder);
        let random = self.random();
        let clock = self.variables.clock_tape().share();
        *self = Self {
            common_events: std::mem::take(&mut self.common_events),
            databases: std::mem::take(&mut self.databases),
            databases_at_boot: self.databases_at_boot.take(),
            saves: std::mem::take(&mut self.saves),
            pictures: self.pictures.for_a_new_game(),
            load_copy: std::mem::take(&mut self.load_copy),
            strings: std::mem::take(&mut self.strings),
            metrics: self.metrics.clone(),
            zero_volume_is_full: self.zero_volume_is_full,
            text_encoding: self.text_encoding,
            choice_ignores_key_input: self.choice_ignores_key_input,
            basic_keys_follow_key_input: self.basic_keys_follow_key_input,
            message_showing_is_sampled: self.message_showing_is_sampled,
            frame_step: self.frame_step,
            ..Self::default()
        };
        self.variables.system_language = system_language;
        self.variables.basic_folder = basic_folder;
        self.variables.keep_random(&random);
        self.variables.keep_clock_tape(&clock);
    }
}

/// A map event command 173 erases.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EraseRequest {
    /// The ID of the map event to erase.
    pub event_id: u32,
    /// Frames of the fade; 0 erases on the next map update.
    pub frames: i32,
    /// For the running event itself, the map it runs on: the erase is
    /// dropped when another map is shown.
    pub map_id: Option<u32>,
}

/// A map event command 130 moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EventTransferRequest {
    /// The ID of the map event to move.
    pub event_id: u32,
    /// The destination of the event's body, in half tiles. Out of range
    /// values are the runner's to refuse.
    pub x: i32,
    /// The destination's Y position in half tiles.
    pub y: i32,
}

/// A party follower command 130 moves (`target` `-7..=-3`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FollowerTransferRequest {
    /// The follower's index, `0..=4` for the targets `-3..=-7`.
    pub follower: usize,
    /// The destination in half tiles. Out of range values are the runner's to refuse.
    pub x: i32,
    /// The destination's Y position in half tiles.
    pub y: i32,
}

/// System string 33, "`RO` Playing BGM File".
pub const SYSTEM_STRING_PLAYING_BGM: u32 = 33;

/// System string 68, "Current Keyboard Input Text": the text of the
/// keyboard input box (command 122 source 3) while the event waits on it,
/// copied each frame (the system string
/// switch reads it there, case 68).
pub const SYSTEM_STRING_KEYBOARD_INPUT: u32 = 68;

impl EventWorld {
    /// Records the music playing, as events read it: its BGM list row
    /// (`number`, command 124 "Playing BGM Number"; `None` when the music
    /// is not from the list) and its file (system string 33, "`RO` Playing
    /// BGM File"; the name as the list or map settings give it,
    /// provisional).
    pub fn set_playing_bgm(&mut self, number: Option<i32>, file: &str) {
        record_playing_bgm(&mut self.playing_bgm, &mut self.variables, number, file);
    }

    /// Starts map `map_id`'s music as Game.exe's map load does: records it as playing and sets system variables 95 / 96
    /// (`record_bgm_levels`), then 95 once more to the volume the map
    /// gives: a file's volume line (100 without one), or the
    /// list row's volume, 0 reading 100 only under settings byte 39.
    /// Returns the track for the host's mixer;
    /// `None` (and nothing changed) when the map names no music.
    ///
    /// Not modelled: a map whose number stops the music (-1) leaves 95 at
    /// the last volume played.
    pub fn start_map_bgm(&mut self, map_id: u32) -> Option<BgmTrack> {
        let music = map_music(&self.databases, map_id)?;
        let levels = (music.volume, music.pitch);
        let vars = &mut self.variables;
        record_bgm_levels(vars, self.playing_bgm, music.number, &music.file, levels);
        let volume = match music.number {
            Some(_) if music.volume == 0 && self.zero_volume_is_full => 100,
            _ => music.volume,
        };
        vars.system.insert(SYSTEM_BGM_VOLUME, volume);
        self.set_playing_bgm(music.number, &music.file);
        Some(BgmTrack::from_percents(
            music.file,
            music.volume,
            music.pitch,
        ))
    }

    /// Applies map `map_id`'s background sound as Game.exe's map load does ([`map_bgs`]) and
    /// returns what the host's mixer is to carry out, in order.
    ///
    /// A map that says "no change" asks for nothing. Any other map stops every channel but 0
    /// (the fade is [`MAP_BGS_FADE`] frames), then channel 0 stops or plays the map's sound; a
    /// sound already playing there on the same terms is left to play on, so a map load does
    /// not restart it. [`Self::playing_bgs`] follows.
    pub fn start_map_bgs(&mut self, map_id: u32) -> Vec<AudioRequest> {
        let sound = match map_bgs(&self.databases, map_id) {
            MapBgs::Keep => return Vec::new(),
            MapBgs::Stop => None,
            MapBgs::Play(sound) => Some(SavedBgs {
                file: sound.file,
                volume: sound.volume,
                pitch: sound.pitch,
                pan: 0,
                number: sound.number,
            }),
        };
        let stop = BgmChange::Stop { fade: MAP_BGS_FADE };
        let previous = std::mem::take(&mut self.playing_bgs);
        let mut requests: Vec<AudioRequest> = previous
            .keys()
            .filter(|&&channel| channel != 0)
            .map(|&channel| AudioRequest::Bgs {
                channel,
                change: stop.clone(),
            })
            .collect();
        let playing = previous.get(&0);
        match &sound {
            Some(sound)
                if playing.is_some_and(|p| {
                    (&p.file, p.volume, p.pitch) == (&sound.file, sound.volume, sound.pitch)
                }) => {}
            Some(sound) => requests.push(AudioRequest::Bgs {
                channel: 0,
                change: BgmChange::Play {
                    file: sound.file.clone(),
                    volume: sound.volume,
                    pitch: sound.pitch,
                    fade: MAP_BGS_FADE,
                    start: 0,
                    loop_start: 0,
                    pan: sound.pan,
                },
            }),
            None if playing.is_some() => requests.push(AudioRequest::Bgs {
                channel: 0,
                change: stop,
            }),
            None => {}
        }
        if let Some(sound) = sound {
            self.playing_bgs.insert(0, sound);
        }
        requests
    }

    /// The file of transition image `row`: `SysDataBase` type 11
    /// "Transition Types", field 0 "Filename (Monochrome)", as command 160
    /// loads it. `None`
    /// for a missing row or an empty name.
    pub fn transition_image_file(&self, row: i32) -> Option<String> {
        let address = DbAddress {
            type_name: None,
            type_index: TRANSITION_IMAGE_TYPE,
            data_name: None,
            data_index: row,
            field_name: None,
            field_index: 0,
        };
        match self.databases.get(DbKind::System, &address)? {
            DbCell::Str(file) if !file.is_empty() => Some(file),
            _ => None,
        }
    }
}

/// System variables 95 / 96 for music starting at `levels` (volume %,
/// pitch %), from BGM list row `number` or, for `None`, from a file by
/// name; call it before recording the music as playing. Game.exe
///
/// - the list row already playing changes neither;
/// - the file already playing is changed in place:
///   95 and 96 take the levels as given;
/// - other music: [`bgm_volume_percent`] and [`bgm_pitch_percent`] of the
///   levels.
///
/// A stop changes neither.
pub(super) fn record_bgm_levels(
    variables: &mut VariableStore,
    playing_bgm: Option<i32>,
    number: Option<i32>,
    file: &str,
    (volume, pitch): (i32, i32),
) {
    let (volume, pitch) = match number {
        Some(_) if number == playing_bgm => return,
        None if !file.is_empty() && variables.system_string(SYSTEM_STRING_PLAYING_BGM) == file => {
            (volume, pitch)
        }
        _ => (bgm_volume_percent(volume), bgm_pitch_percent(pitch)),
    };
    variables.system.insert(SYSTEM_BGM_VOLUME, volume);
    variables.system.insert(SYSTEM_BGM_PITCH, pitch);
}

/// Notes in `playing` what a background sound request does: a play puts the sound on its
/// channel, a stop takes the channel (-1: every channel) off. Sound effects change nothing.
pub(super) fn record_playing_bgs(
    playing: &mut BTreeMap<i32, SavedBgs>,
    request: &AudioRequest,
    number: Option<i32>,
) {
    let AudioRequest::Bgs { channel, change } = request else {
        return;
    };
    match change {
        BgmChange::Play {
            file,
            volume,
            pitch,
            pan,
            ..
        } => {
            playing.insert(
                *channel,
                SavedBgs {
                    file: file.clone(),
                    volume: *volume,
                    pitch: *pitch,
                    pan: *pan,
                    number,
                },
            );
        }
        BgmChange::Stop { .. } if *channel == -1 => playing.clear(),
        BgmChange::Stop { .. } => {
            playing.remove(channel);
        }
    }
}

/// [`EventWorld::set_playing_bgm`] on the parts of a world.
pub(super) fn record_playing_bgm(
    playing_bgm: &mut Option<i32>,
    variables: &mut VariableStore,
    number: Option<i32>,
    file: &str,
) {
    *playing_bgm = number;
    variables
        .system_strings
        .insert(SYSTEM_STRING_PLAYING_BGM, file.to_owned());
}
