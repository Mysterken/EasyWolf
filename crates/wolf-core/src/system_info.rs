//! The read-only system variables: values Game.exe answers from its own
//! state, which events read but cannot write.
//!
//! Confirmed in Game.exe: the system variable getter
//! answers 111..=119 from engine globals, and the setter has no
//! case for them, so a write is dropped without an error. The editor labels
//! the same entries `[RO]` (`Editor.Lang.SystemValue.txt`).
//!
//! | Variable | Name | Game.exe source |
//! |---|---|---|
//! | 111 | Window Active? (1: Yes) | |
//! | 112 | Test Play? (1: Yes) | global |
//! | 114 | Adjusted Version (x100) | `Game.dat` word 15, as `i16` |
//! | 115 | Game.exe Version (x100) | `VS_FIXEDFILEINFO`: major * 100 + minor / 10 |
//! | 116 | Screen Width | `Game.dat` word 16 (drawn width / multiplier) |
//! | 117 | Screen Height | `Game.dat` word 17 (drawn height / multiplier) |
//! | 118 | Tile Size | `Game.dat` settings byte 0, as `i8` |
//! | 119 | Screen Resolution Multiplier | global, 1 or 2 |
//! | 156 | Character Movement Unit (0: 0.5 / 1: 1) | `Game.dat` settings byte 8, as `i8` |

use wolf_parsers::WolfGameDat;

use crate::actor::CharacterSettings;
use crate::contact::StepUnit;
use crate::variables::VariableStore;

/// Game.exe 3.691's version as system variable 115 reports it: the file
/// version's major part times 100 plus its minor part divided by 10
/// (`3.691` → `3 * 100 + 691 / 10`).
pub const GAME_EXE_VERSION: i32 = 369;

/// System variable 111 "Window Active? (1: Yes)", which the host keeps up
/// to date.
pub const SYSTEM_WINDOW_ACTIVE: u32 = 111;

/// System variables events cannot write: the editor's `[RO]` entries that
/// Game.exe's setter has no case for. Its switch covers
/// `0..=150` and drops everything above, so 155..=160 are read-only too.
pub const READ_ONLY_SYSTEM: [u32; 25] = [
    24, 31, 32, 39, 43, 44, 45, 46, 47, 108, 111, 112, 114, 115, 116, 117, 118, 119, 143, 155, 156,
    157, 158, 159, 160,
];

/// True if events cannot write system variable `n`.
pub fn is_read_only_system(n: u32) -> bool {
    READ_ONLY_SYSTEM.contains(&n)
}

/// `Game.dat` word holding the adjusted version (sys 114).
const WORD_ADJUSTED_VERSION: usize = 15;
/// `Game.dat` words holding the screen width and height (sys 116, 117).
const WORD_SCREEN_WIDTH: usize = 16;
const WORD_SCREEN_HEIGHT: usize = 17;
/// `Game.dat` settings byte holding the tile size (sys 118).
const SETTING_TILE_SIZE: usize = 0;
/// `Game.dat` settings byte holding the movement unit (sys 156; editor
/// "Default Character Movement Unit": 0 "0.5 Tile", 1 "1 Tile").
const SETTING_MOVEMENT_UNIT: usize = 8;
/// `Game.dat` settings byte holding the default hitbox (editor "Default
/// Hitbox": 0 "1x0.5 Tile", 1 "1x1 Tile"); the hero's is
/// `byte == 1`.
const SETTING_DEFAULT_HITBOX: usize = 9;
/// `Game.dat` settings byte holding "Character Sprite Direction" (8:
/// "8-Directional";, read by the character constructor).
const SETTING_SPRITE_DIRECTIONS: usize = 1;
/// `Game.dat` settings byte holding "Character Movement Direction" (4 or 8;, read by random moves and faces).
const SETTING_MOVE_DIRECTIONS: usize = 2;
/// Game.dat settings byte 39, read through by command 140: when
/// 1, a sound's volume of 0 plays at 100 %.
const SETTING_ZERO_VOLUME_IS_FULL: usize = 39;
/// Game.dat settings byte 5, read through by the character
/// graphics: when 1, characters cast shadows.
const SETTING_SHADOWS: usize = 5;
/// System variable 156 "Character Movement Unit".
const SYSTEM_MOVEMENT_UNIT: u32 = 156;

/// The values behind system variables 111..=119.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SystemInfo {
    /// 111: the game window has the focus.
    pub window_active: bool,
    /// 112: started from the editor's test play.
    pub test_play: bool,
    /// 114: the version the game data asks Game.exe to behave as (x100).
    pub adjusted_version: i32,
    /// 115: [`GAME_EXE_VERSION`].
    pub game_exe_version: i32,
    /// 116: the game's screen width in pixels.
    pub screen_width: i32,
    /// 117: the game's screen height in pixels.
    pub screen_height: i32,
    /// 118: the tile size in pixels.
    pub tile_size: i32,
    /// 119: how many times larger Game.exe draws the screen.
    pub resolution_multiplier: i32,
    /// 156: the characters' movement unit, 0 (half a tile) or 1 (a tile).
    pub movement_unit: i32,
    /// The hero's "1x1 Hitbox" (not a system variable): it widens the
    /// trigger checks by half a tile ([`crate::contact`]).
    pub hero_full_hitbox: bool,
    /// Diagonal sprites and movement directions (not system variables),
    /// for the characters' routes ([`crate::actor`]).
    pub character_settings: CharacterSettings,
    /// Game.dat settings byte 39 is 1: command 140 plays a volume of 0 at
    /// 100 % (not a system variable).
    pub zero_volume_is_full: bool,
    /// Game.dat settings byte 5 is 1: characters cast the shadows of
    /// `SysDataBase` type 9 (not a system variable).
    pub shadows: bool,
}

impl Default for SystemInfo {
    /// Game.exe's values before `Game.dat` is read: adjusted version 10000, 640 x 480, tile size 32,
    /// multiplier 1, settings bytes 8 and 9 zero. A running game's window is active, and it is not a
    /// test play.
    fn default() -> Self {
        Self {
            window_active: true,
            test_play: false,
            adjusted_version: 10_000,
            game_exe_version: GAME_EXE_VERSION,
            screen_width: 640,
            screen_height: 480,
            tile_size: 32,
            resolution_multiplier: 1,
            movement_unit: 0,
            hero_full_hitbox: false,
            // Provisional: Game.exe's values for settings bytes 1 and 2
            // before Game.dat is read are not confirmed.
            character_settings: CharacterSettings::default(),
            zero_volume_is_full: false,
            // Provisional: not confirmed before Game.dat is read.
            shadows: false,
        }
    }
}

impl SystemInfo {
    /// How far the game's characters step: [`Self::movement_unit`] read
    /// as Game.exe reads settings byte 8 (`1 + (byte == 1)`).
    pub fn step_unit(&self) -> StepUnit {
        StepUnit::from_settings_byte(u8::try_from(self.movement_unit).unwrap_or(0))
    }

    /// The values `game` gives, defaults where it is too short.
    ///
    /// The multiplier stays 1: Game.exe sets 2 behind opaque predicates whose condition is not confirmed.
    pub fn from_game_dat(game: &WolfGameDat) -> Self {
        let defaults = Self::default();
        let word = |index: usize, default: i32| {
            game.words
                .get(index)
                .map_or(default, |&w| i32::from(w.cast_signed()))
        };
        let setting = |index: usize| game.settings_bytes.get(index).copied();
        Self {
            adjusted_version: word(WORD_ADJUSTED_VERSION, defaults.adjusted_version),
            screen_width: word(WORD_SCREEN_WIDTH, defaults.screen_width),
            screen_height: word(WORD_SCREEN_HEIGHT, defaults.screen_height),
            tile_size: setting(SETTING_TILE_SIZE)
                .map_or(defaults.tile_size, |b| i32::from(b.cast_signed())),
            movement_unit: setting(SETTING_MOVEMENT_UNIT)
                .map_or(defaults.movement_unit, |b| i32::from(b.cast_signed())),
            hero_full_hitbox: setting(SETTING_DEFAULT_HITBOX)
                .map_or(defaults.hero_full_hitbox, |b| b == 1),
            character_settings: CharacterSettings {
                diagonal_sprites: setting(SETTING_SPRITE_DIRECTIONS)
                    .map_or(defaults.character_settings.diagonal_sprites, |b| b == 8),
                directions: setting(SETTING_MOVE_DIRECTIONS)
                    .unwrap_or(defaults.character_settings.directions),
            },
            zero_volume_is_full: setting(SETTING_ZERO_VOLUME_IS_FULL)
                .map_or(defaults.zero_volume_is_full, |b| b == 1),
            shadows: setting(SETTING_SHADOWS).map_or(defaults.shadows, |b| b == 1),
            ..defaults
        }
    }

    /// Writes the values into `vars`' system variables 111..=119 (113 is
    /// unused and reads 0) and 156.
    pub fn apply(&self, vars: &mut VariableStore) {
        let values = [
            (SYSTEM_WINDOW_ACTIVE, i32::from(self.window_active)),
            (112, i32::from(self.test_play)),
            (114, self.adjusted_version),
            (115, self.game_exe_version),
            (116, self.screen_width),
            (117, self.screen_height),
            (118, self.tile_size),
            (119, self.resolution_multiplier),
            (SYSTEM_MOVEMENT_UNIT, self.movement_unit),
        ];
        for (n, value) in values {
            vars.system.insert(n, value);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::variables::EventScope;
    use pretty_assertions::assert_eq;

    const SCOPE: EventScope = EventScope {
        map_id: 1,
        event_id: 0,
    };

    fn game_dat(settings: Vec<u8>, words: Vec<u16>) -> WolfGameDat {
        WolfGameDat {
            is_utf8: true,
            settings_bytes: settings,
            fps: 60,
            base_font_size: 16,
            title: Default::default(),
            magic_string: Default::default(),
            decrypt_key: Vec::new(),
            font: Default::default(),
            sub_fonts: Default::default(),
            default_pc_graphic: Default::default(),
            title_plus: None,
            strings: Vec::new(),
            file_size: 0,
            unknown_size: 0,
            words,
            resolution_width: 320,
            resolution_height: 240,
            int_offset1: 0,
            int_offset2: 0,
            payload: Vec::new(),
            footer_byte: 0xC4,
        }
    }

    /// The Sample Game's `Game.dat` words and first ten settings bytes.
    fn sample_game() -> WolfGameDat {
        let words = vec![
            0, 1, 1, 2, 2, 4, 4, 8, 8, 16, 16, 32, 32, 64, 64, 10_000, 320, 240, 369, 0, 0, 27_000,
            1_000,
        ];
        game_dat(vec![16, 8, 8, 1, 60, 1, 1, 3, 0, 1], words)
    }

    #[test]
    fn reads_the_sample_games_values() {
        let info = SystemInfo::from_game_dat(&sample_game());
        assert_eq!(info.step_unit(), StepUnit::Half, "\"0.5 Tile\"");
        assert_eq!(
            info,
            SystemInfo {
                window_active: true,
                test_play: false,
                adjusted_version: 10_000,
                game_exe_version: 369,
                screen_width: 320,
                screen_height: 240,
                tile_size: 16,
                resolution_multiplier: 1,
                movement_unit: 0,
                hero_full_hitbox: true,
                character_settings: CharacterSettings {
                    diagonal_sprites: true,
                    directions: 8,
                },
                zero_volume_is_full: false,
                shadows: true,
            }
        );
    }

    #[test]
    fn short_game_dat_keeps_game_exe_defaults() {
        let info = SystemInfo::from_game_dat(&game_dat(Vec::new(), vec![0; 16]));
        assert_eq!(info.adjusted_version, 0);
        assert_eq!((info.screen_width, info.screen_height), (640, 480));
        assert_eq!(info.tile_size, 32);
        assert_eq!((info.movement_unit, info.hero_full_hitbox), (0, false));
    }

    #[test]
    fn words_and_settings_read_as_signed() {
        let mut words = vec![0; 18];
        words[15] = 0xFFFF;
        let info = SystemInfo::from_game_dat(&game_dat(vec![0xF0], words));
        assert_eq!((info.adjusted_version, info.tile_size), (-1, -16));
    }

    #[test]
    fn events_cannot_overwrite_them() {
        let mut vars = VariableStore::new();
        SystemInfo::from_game_dat(&sample_game()).apply(&mut vars);
        for (n, value) in [
            (111, 1),
            (112, 0),
            (114, 10_000),
            (115, 369),
            (116, 320),
            (156, 0),
        ] {
            let raw = 9_000_000 + n;
            assert_eq!(vars.get_int(SCOPE, raw), value, "sys {n}");
            assert!(!vars.set_int(SCOPE, raw, 7), "sys {n} is read-only");
            assert_eq!(vars.get_int(SCOPE, raw), value, "sys {n} unchanged");
        }
        assert_eq!(vars.get_int(SCOPE, 9_000_117), 240);
        assert_eq!(vars.get_int(SCOPE, 9_000_118), 16);
        assert_eq!(vars.get_int(SCOPE, 9_000_119), 1);
        assert!(vars.set_int(SCOPE, 9_000_120, 1), "120 is writable");
        assert!(vars.set_int(SCOPE, 9_000_013, 1), "13 is writable");
    }
}
