//! Unit tests of the `system_info` module.

use super::*;
use crate::variables::EventScope;
use pretty_assertions::assert_eq;

const SCOPE: EventScope = EventScope {
    map_id: 1,
    event_id: 0,
};

#[test]
fn tile_size_mode_is_read_only() {
    assert!(is_read_only_system(SYSTEM_TILE_SIZE_MODE));
}

#[test]
fn the_date_and_time_variables_are_read_only() {
    assert_eq!(
        [
            SYSTEM_YEAR,
            SYSTEM_MONTH,
            SYSTEM_DAY,
            SYSTEM_HOUR,
            SYSTEM_MINUTE,
            SYSTEM_SECOND
        ],
        [77, 78, 79, 80, 81, 82]
    );
    for n in SYSTEM_DATE_TIME {
        assert!(is_read_only_system(n), "variable {n}");
    }
    assert!(!is_read_only_system(76));
    assert!(!is_read_only_system(83));
}

fn game_dat(settings: Vec<u8>, words: Vec<u16>) -> WolfGameDat {
    WolfGameDat {
        is_utf8: true,
        settings_bytes: settings,
        fps: 60,
        base_font_size: 16,
        tile_size: 16,
        title: Default::default(),
        magic_string: Default::default(),
        decrypt_key: Vec::new(),
        font: Default::default(),
        sub_fonts: Default::default(),
        default_pc_graphic: Default::default(),
        title_plus: None,
        loading_graphic: None,
        loading_gauge: None,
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

/// The Sample Game's `Game.dat` words (saved by editor 3.73: word 18 is 373) and first ten
/// settings bytes.
fn sample_game() -> WolfGameDat {
    let words = vec![
        0, 1, 1, 2, 2, 4, 4, 8, 8, 16, 16, 32, 32, 64, 64, 10_000, 320, 240, 373, 0, 0, 27_000,
        1_000,
    ];
    game_dat(vec![16, 8, 8, 1, 60, 1, 1, 3, 0, 1], words)
}

#[test]
fn a_saving_editor_above_3_40_replaces_a_pinned_version_of_3_40_or_more() {
    let adjusted = |version: u16, saved_by: u16| {
        let mut game = sample_game();
        game.words[WORD_ADJUSTED_VERSION] = version;
        game.words[WORD_SAVED_EDITOR_VERSION] = saved_by;
        SystemInfo::from_game_dat(&game).adjusted_version
    };
    assert_eq!(adjusted(358, 367), 367);
    assert_eq!(adjusted(358, 363), 363);
    assert_eq!(adjusted(340, 341), 341);
    // A pinned version below 3.40, or a saving editor of 3.40 or less, leaves the word.
    assert_eq!(adjusted(327, 367), 327);
    assert_eq!(adjusted(339, 367), 339);
    assert_eq!(adjusted(358, 340), 358);
    assert_eq!(adjusted(358, 0), 358);
    // A file too short to hold the saving editor keeps the pinned word.
    let mut short = sample_game();
    short.words[WORD_ADJUSTED_VERSION] = 358;
    short.words.truncate(WORD_SAVED_EDITOR_VERSION);
    assert_eq!(SystemInfo::from_game_dat(&short).adjusted_version, 358);
}

#[test]
fn sys_115_follows_a_pinned_editor_version() {
    let with_version = |version: u16| {
        let mut game = sample_game();
        game.words[WORD_ADJUSTED_VERSION] = version;
        let info = SystemInfo::from_game_dat(&game);
        (info.adjusted_version, info.game_exe_version)
    };
    // A v3.30 game's Game.dat pins 330 and its start map compares it.
    assert_eq!(with_version(330), (330, 330));
    assert_eq!(with_version(300), (300, 300));
    // "Latest" resolves to the saving editor's version (the sample's word 18 is 373), and
    // variable 115 keeps Game.exe's own.
    assert_eq!(with_version(10_000), (373, 369), "\"Latest\"");
    assert_eq!(with_version(299), (299, 369), "before the v3 line");
    assert_eq!(with_version(0), (0, 369));
    let mut vars = VariableStore::new();
    let mut game = sample_game();
    game.words[WORD_ADJUSTED_VERSION] = 330;
    SystemInfo::from_game_dat(&game).apply(&mut vars);
    assert_eq!(vars.system.get(&115), Some(&330));
    assert_eq!(vars.system.get(&114), Some(&330));
}

/// `Game.dat` words 1..=14 as the Sample Game and another Wolf game hold them.
fn game_with_speed_words(words: [u16; 14]) -> WolfGameDat {
    let mut game = sample_game();
    game.words[1..=14].copy_from_slice(&words);
    game
}

#[test]
fn speed_tables_come_from_alternating_game_dat_words() {
    let game = game_with_speed_words([1, 1, 2, 2, 3, 3, 4, 4, 12, 12, 16, 16, 32, 32]);
    let info = SystemInfo::from_game_dat(&game);
    assert_eq!(info.hero_speed_table, [1, 2, 3, 4, 12, 16, 32]);
    assert_eq!(info.event_speed_table, [1, 2, 3, 4, 12, 16, 32]);
    let game = game_with_speed_words([1, 9, 2, 8, 4, 7, 8, 6, 16, 5, 32, 4, 64, 3]);
    let info = SystemInfo::from_game_dat(&game);
    assert_eq!(info.hero_speed_table, [1, 2, 4, 8, 16, 32, 64]);
    assert_eq!(info.event_speed_table, [9, 8, 7, 6, 5, 4, 3]);
}

#[test]
fn a_zero_or_missing_speed_word_keeps_the_standard_advance() {
    let mut game = game_with_speed_words([0; 14]);
    assert_eq!(
        SystemInfo::from_game_dat(&game).hero_speed_table,
        [1, 2, 4, 8, 16, 32, 64]
    );
    game.words.truncate(6);
    game.words[1] = 5;
    let info = SystemInfo::from_game_dat(&game);
    assert_eq!(info.hero_speed_table, [5, 2, 4, 8, 16, 32, 64]);
    assert_eq!(info.event_speed_table, [1, 2, 4, 8, 16, 32, 64]);
}

#[test]
fn step_duration_follows_the_speed_table_and_tile_size() {
    let sample = SystemInfo {
        tile_size: 16,
        ..SystemInfo::default()
    };
    assert_eq!(sample.step_duration(true, 3, 1), 4, "half tile");
    assert_eq!(sample.step_duration(true, 3, 2), 8, "whole tile");
    let own_speeds = SystemInfo {
        tile_size: 16,
        hero_speed_table: [1, 2, 3, 4, 12, 16, 32],
        ..SystemInfo::default()
    };
    assert_eq!(own_speeds.step_duration(true, 3, 1), 8);
    assert_eq!(own_speeds.step_duration(true, 3, 2), 16);
    assert_eq!(
        own_speeds.step_duration(false, 3, 2),
        8,
        "events keep theirs"
    );
    let large_tiles = SystemInfo {
        tile_size: 32,
        hero_speed_table: [1, 2, 4, 16, 32, 64, 128],
        ..SystemInfo::default()
    };
    assert_eq!(large_tiles.step_duration(true, 3, 1), 4);
    assert_eq!(large_tiles.step_duration(true, 3, 2), 8);
    assert_eq!(sample.step_duration(true, 200, 2), 1, "past the table");
    assert_eq!(sample.step_duration(true, 0, 0), 32, "units of at least 1");
}

#[test]
fn step_duration_rounds_up_when_the_speed_does_not_divide_the_distance() {
    let info = SystemInfo {
        tile_size: 32,
        hero_speed_table: [1, 2, 4, 24, 32, 64, 128],
        event_speed_table: [1, 2, 4, 24, 32, 64, 128],
        ..SystemInfo::default()
    };
    // 128 / 24 = 5.33 and 64 / 24 = 2.67: the last, shorter tick still counts.
    assert_eq!(info.step_duration(true, 3, 2), 6, "whole tile");
    assert_eq!(info.step_duration(true, 3, 1), 3, "half tile");
    assert_eq!(info.step_duration(false, 3, 2), 6, "events too");
    assert_eq!(info.step_duration(true, 4, 2), 4, "divisible stays exact");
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
            adjusted_version: 373,
            adjusted_version_readable: true,
            game_exe_version: 369,
            screen_width: 320,
            screen_height: 240,
            tile_size: 16,
            resolution_multiplier: 1,
            movement_unit: 0,
            // The sample's speed words are the standard doubling.
            hero_speed_table: [1, 2, 4, 8, 16, 32, 64],
            event_speed_table: [1, 2, 4, 8, 16, 32, 64],
            // The ten settings bytes stop short of bytes 11 and 12.
            letter_spacing: 0,
            message_spacing: 6,
            choice_separation: 6,
            hero_full_hitbox: true,
            character_settings: CharacterSettings {
                diagonal_sprites: true,
                directions: 8,
                ..CharacterSettings::default()
            },
            // The ten settings bytes stop short of byte 39: v2 games play volume 0 at full.
            zero_volume_is_full: true,
            shadows: true,
            picture_bilinear: false,
            legacy_choice_window: false,
            compat: CompatProfile::latest(),
            legacy_windows: false,
            // The ten settings bytes stop short of byte 35.
            short_settings: true,
            // Version word 10_000 ("Latest") is a v3.x game: the spacing is read
            // even from the short vector, in the tile-scaled branch the short
            // vector picks.
            line_spacing: LineSpacing::GameDat {
                tile: 16,
                legacy: true
            },
            text_encoding: WolfEncoding::Utf8,
            // Ten settings bytes: a build whose saves are not decoded.
            // 10 settings bytes: no longer than v2.24's, so a v2 game.
            native_save_magic: Some(0x7D),
            executable_save_magic: None,
            // The parsed footer, kept as read.
            footer_byte: sample_game().footer_byte,
            font_mode: FontMode::Smooth,
            frame_step: 1,
        }
    );
}

/// A `Game.dat` settings vector of `len` bytes with the tile size `tile` (byte 0).
fn spacing_settings(len: usize, tile: u8) -> Vec<u8> {
    let mut settings = vec![0; len];
    settings[0] = tile;
    settings
}

/// The rule of a vector of `len` bytes and tile size `tile` in the
/// `legacy` branch or the screen one.
fn rule(len: usize, tile: u8, legacy: bool) -> LineSpacing {
    LineSpacing::from_settings(&spacing_settings(len, tile)).with_legacy(legacy)
}

#[test]
fn v3_games_read_the_line_spacing_from_a_short_settings_vector() {
    let spacing_for = |version: u16| {
        let mut game = sample_game();
        game.words[WORD_ADJUSTED_VERSION] = version;
        // Ten settings bytes: too short to hold the line spacing byte.
        let mut settings = vec![0; 10];
        settings[0] = 16;
        game.settings_bytes = settings;
        SystemInfo::from_game_dat(&game).line_spacing
    };
    // The short vector also picks the tile-scaled branch.
    assert_eq!(
        spacing_for(334),
        LineSpacing::GameDat {
            tile: 16,
            legacy: true
        }
    );
    assert_eq!(
        spacing_for(300),
        LineSpacing::GameDat {
            tile: 16,
            legacy: true
        }
    );
    assert_eq!(
        spacing_for(299),
        LineSpacing::Fixed,
        "no line spacing byte below v3"
    );
    assert_eq!(spacing_for(224), LineSpacing::Fixed);
    // The settings-only entry point keeps the length gate.
    assert_eq!(LineSpacing::from_settings(&[16; 10]), LineSpacing::Fixed);
}

/// The line spacing a game of `version` and a settings vector of `len`
/// bytes (tile 16, line spacing byte 6) gets.
fn spacing_of_game(version: u16, len: usize) -> (LineSpacing, i32) {
    let mut game = sample_game();
    game.words[WORD_ADJUSTED_VERSION] = version;
    game.settings_bytes = spacing_settings(len, 16);
    game.settings_bytes[SETTING_LINE_SPACING] = 6;
    if len > SETTING_SCREEN_RELATIVE_WINDOWS {
        // Not the stored 0 that selects the legacy windows.
        game.settings_bytes[SETTING_SCREEN_RELATIVE_WINDOWS] = 1;
    }
    let info = SystemInfo::from_game_dat(&game);
    (info.line_spacing, info.line_spacing.pixels(6, 1))
}

#[test]
fn v2_games_scale_the_line_spacing_by_the_tile_size() {
    // 22 settings bytes (v2.24): byte 11 is read, in the tile-scaled branch.
    let (rule, pixels) = spacing_of_game(229, 22);
    assert_eq!(
        rule,
        LineSpacing::GameDat {
            tile: 16,
            legacy: true
        }
    );
    // `units' = trunc(6 * 16 / 32) = 3`, `trunc(2 * 3 / 2) = 3`.
    assert_eq!(pixels, 3);
    assert_eq!(
        spacing_of_game(210, 21).0,
        rule,
        "the 21-byte v2 vector too"
    );
}

#[test]
fn v3_games_with_a_full_settings_vector_keep_the_screen_branch() {
    let (rule, pixels) = spacing_of_game(373, 0x29);
    assert_eq!(
        rule,
        LineSpacing::GameDat {
            tile: 16,
            legacy: false
        }
    );
    // Screen branch: `trunc(2 * 6 / 2) = 6`, not scaled by the tile.
    assert_eq!(pixels, 6);
    assert_eq!(rule.pixels(3, 2), 6);
}

#[test]
fn the_draw_multiplier_is_twice_the_scale_of_the_frame_the_text_is_laid_out_on() {
    assert_eq!(draw_multiplier(1), 2, "the logical frame, retro included");
    assert_eq!(draw_multiplier(2), 4);
}

#[test]
fn the_screen_branch_is_the_variable_times_half_the_draw_multiplier() {
    // Sample at 640 x 480 (byte 11 = 3, scale 2): `trunc(4 * 3 / 2) = 6`,
    // whatever the tile size.
    for tile in [16, 32] {
        let rule = rule(0x29, tile, false);
        assert_eq!(rule.message_units(2, 3), 3);
        assert_eq!(rule.pixels(3, 2), 6);
        assert_eq!(rule.pixels(0, 2), 0);
        // Odd products truncate: 5 * 2 / 2 = 5, 5 * 4 / 2 = 10.
        assert_eq!(rule.pixels(5, 1), 5);
        assert_eq!(rule.pixels(-1, 1), -1);
    }
    assert_eq!(rule(0x29, 16, false).pixels(9, 1), 9);
}

#[test]
fn v300_utf8_choices_are_the_variable_scaled_by_the_tile_then_halved_by_e0() {
    // Byte 12 = 9, tile 16, scale 1 (e0 = 2): `units' = trunc(9 * 16 / 32)
    // = 4`, `trunc(2 * 4 / 2) = 4` logical pixels: rows 12 + 4 = 16 apart.
    let rule = rule(0x29, 16, true);
    assert_eq!(rule.pixels(9, 1), 4);
    // The same rule at 2x (the presentation frame): twice that.
    assert_eq!(rule.pixels(9, 2), 8);
}

#[test]
fn v300_utf8_messages_are_three_logical_pixels() {
    // Byte 11 = 6: `units' = 3`, `trunc(2 * 3 / 2) = 3`.
    let rule = rule(0x29, 16, true);
    assert_eq!(rule.message_units(2, 6), 6);
    assert_eq!(rule.pixels(6, 1), 3);
}

#[test]
fn the_legacy_tile_is_capped_at_32() {
    assert_eq!(rule(0x29, 32, true).pixels(6, 1), 6);
    assert_eq!(rule(0x29, 48, true).pixels(6, 1), 6);
    // A negative byte reads as a signed one and shrinks the spacing.
    assert_eq!(rule(0x29, 0xf0, true).pixels(6, 2), -6);
}

#[test]
fn the_space_override_scales_by_the_tile_after_the_halving_in_the_legacy_branch() {
    // Screen: `trunc(e0 * override / 2)`, as the variables.
    let screen = rule(0x29, 16, false);
    assert_eq!(screen.override_pixels(5, 2), 10);
    assert_eq!(screen.override_pixels(5, 1), 5);
    // Legacy, tile 16: `trunc(e0 * 5 / 2)` first, then `* 16 / 32`. At
    // e0 = 2 that is 5 -> 2, as the variables' order gives.
    let legacy = rule(0x29, 16, true);
    assert_eq!(legacy.override_pixels(5, 1), 2);
    assert_eq!(legacy.override_pixels(7, 1), 3);
    assert_eq!(legacy.pixels(7, 1), 3);
    // At e0 = 4 the orders part: `trunc(4 * 5 / 2) = 10` -> 5, where the
    // variables give `trunc(5 * 16 / 32) = 2` -> `trunc(4 * 2 / 2) = 4`.
    assert_eq!(legacy.override_pixels(5, 2), 5);
    assert_eq!(legacy.pixels(5, 2), 4);
}

#[test]
fn the_settings_length_picks_the_build_whose_saves_are_written() {
    let magic = |len: usize| {
        SystemInfo::from_game_dat(&game_dat(vec![0; len], Vec::new())).native_save_magic
    };
    // Every historical length names its build's magic.
    assert_eq!(
        [0x14, 0x15, 0x16, 0x20, 0x23, 0x26, 0x29, 0x2b].map(magic),
        [0x7B, 0x7D, 0x80, 0x9E, 0x8A, 0x99, 0x9E, 0x9E].map(Some)
    );
    // No parsed `Game.dat` is left without one: a custom length is
    // deduced. The fixture is UTF-8 with a late version, so settings
    // longer than v2.24's are a UTF-8 3.x build, and shorter a v2 game.
    assert_eq!([0, 0x13].map(magic), [Some(0x7D); 2]);
    assert_eq!([0x17, 0x27, 0x2a, 0x2c, 0x80].map(magic), [Some(0x9B); 5]);
}

#[test]
fn an_unlisted_settings_length_is_deduced_from_the_footer_text_and_version() {
    let deduce = deduce_native_save_magic;
    // Table lengths ignore the other inputs.
    assert_eq!(deduce(0x20, V2_GAME_DAT_FOOTER, true, 100), 0x9E);
    // The lowest magic that ships with the length, so no build of the data refuses it.
    assert_eq!(deduce(0x23, 0x00, false, 100), 0x8A);
    assert_eq!(deduce(0x14, 0x00, true, 400), 0x7B);
    // A v2 footer, an old version or short settings: the v2 game.
    assert_eq!(deduce(0x30, V2_GAME_DAT_FOOTER, true, 400), 0x7D);
    // `0xCC` is the Pro `CommonEvent.dat` footer, not a `Game.dat` one.
    assert_eq!(deduce(0x30, 0xCC, true, 400), 0x9B);
    assert_eq!(deduce(0x30, 0x00, false, 219), 0x7D);
    assert_eq!(deduce(0x10, 0x00, false, 400), 0x7D);
    // Then UTF-8, then a late version, then the Sample Game build.
    assert_eq!(deduce(0x30, 0x00, true, 400), 0x9B);
    assert_eq!(deduce(0x30, 0x00, false, 370), 0xA0);
    assert_eq!(deduce(0x30, 0x00, false, 369), 0x9E);
    assert_eq!(deduce(0x17, 0x00, false, 220), 0x9E);
}

#[test]
fn settings_without_the_line_spacing_byte_keep_the_fixed_constant() {
    // Below 12 bytes there is no byte 11 to read.
    for len in [1, 10, 11] {
        for legacy in [false, true] {
            let rule = rule(len, 16, legacy);
            assert_eq!(rule, LineSpacing::Fixed, "{len:#x} bytes");
            assert_eq!(rule.message_units(2, 6), 2);
            assert_eq!(rule.pixels(2, 2), 4);
            assert_eq!(rule.override_pixels(2, 1), 2);
        }
    }
    // The v2 game (0x15 bytes) and v2.24 (0x16) hold it.
    for len in [12, 0x15, 0x16, 0x26] {
        assert_ne!(rule(len, 16, false), LineSpacing::Fixed, "{len:#x} bytes");
    }
}

#[test]
fn the_legacy_flag_and_the_tile_size_come_from_the_target_and_game_dat() {
    let mut game = sample_game();
    // A v2.x game whose vector lacks byte 11 keeps the fixed spacing.
    game.words[WORD_ADJUSTED_VERSION] = 224;
    assert_eq!(
        SystemInfo::from_game_dat(&game).line_spacing,
        LineSpacing::Fixed
    );
    game.words[WORD_ADJUSTED_VERSION] = 10_000;
    game.settings_bytes = spacing_settings(0x29, 16);
    game.settings_bytes[11] = 3;
    game.settings_bytes[35] = 1;
    let info = SystemInfo::from_game_dat(&game);
    assert!(!info.legacy_windows);
    assert_eq!(
        info.line_spacing,
        LineSpacing::GameDat {
            tile: 16,
            legacy: false
        }
    );
    assert_eq!(info.line_spacing.message_units(2, info.message_spacing), 3);
    let info = info.with_legacy_windows(true);
    assert!(info.legacy_windows);
    assert_eq!(
        info.line_spacing,
        LineSpacing::GameDat {
            tile: 16,
            legacy: true
        }
    );
}

#[test]
fn variables_158_and_159_start_at_bytes_11_and_12_or_the_initialisers_6() {
    let at = |vars: &VariableStore, n: u32| vars.get_int(SCOPE, 9_000_000 + n.cast_signed());
    let mut game = sample_game();
    game.settings_bytes = spacing_settings(0x29, 16);
    game.settings_bytes[11] = 3;
    game.settings_bytes[12] = 5;
    let mut vars = VariableStore::new();
    SystemInfo::from_game_dat(&game).apply(&mut vars);
    assert_eq!((at(&vars, 158), at(&vars, 159)), (3, 5));
    // A vector too short for byte 11 or 12 keeps the executable's 6 there.
    for (len, expected) in [(0, (6, 6)), (11, (6, 6)), (12, (0, 6)), (13, (0, 0))] {
        game.settings_bytes = vec![0; len];
        let mut vars = VariableStore::new();
        SystemInfo::from_game_dat(&game).apply(&mut vars);
        assert_eq!((at(&vars, 158), at(&vars, 159)), expected, "{len} bytes");
    }
    // Both are read-only for events (the setter stops at 150).
    assert!(!vars.set_int(SCOPE, 9_000_000 + 158, 1));
}

#[test]
fn the_font_mode_is_settings_byte_14() {
    // The Sample Game's byte 14 is 0; the UTF-8 3.x game's is 2 (retro). A Game.dat
    // that stops short of it, and a value no target has, read as smooth.
    let mut game = sample_game();
    assert_eq!(SystemInfo::from_game_dat(&game).font_mode, FontMode::Smooth);
    game.settings_bytes = sample_game_settings();
    assert_eq!(SystemInfo::from_game_dat(&game).font_mode, FontMode::Smooth);
    for (byte, mode) in [
        (1, FontMode::OneBit),
        (2, FontMode::Retro),
        (3, FontMode::Smooth),
    ] {
        game.settings_bytes[14] = byte;
        assert_eq!(SystemInfo::from_game_dat(&game).font_mode, mode);
    }
    assert!(FontMode::Smooth.is_smooth());
    assert!(!FontMode::OneBit.is_smooth() && !FontMode::Retro.is_smooth());
    assert_eq!(SystemInfo::default().font_mode, FontMode::Smooth);
}

#[test]
fn the_frame_step_is_60_over_the_frames_a_second() {
    // `60 / fps`, byte 4 read as an `i8`, 1 below
    // 1 (`jl` keeps `ecx = 1`).
    assert_eq!([60, 30, 20, 15, 1, 0].map(frame_step), [1, 2, 3, 4, 60, 60]);
    assert_eq!(frame_step(200), 60, "-56 as an i8");
    // Game.exe's 0 above 60 is kept at 1.
    assert_eq!(frame_step(120), 1);
    let mut game = sample_game();
    game.fps = 30;
    assert_eq!(SystemInfo::from_game_dat(&game).frame_step, 2);
    assert_eq!(SystemInfo::default().frame_step, 1);
}

#[test]
fn the_choice_window_reads_key_input_from_version_3_63() {
    let at = |adjusted_version| SystemInfo {
        adjusted_version,
        compat: CompatProfile::from_adjusted_version(adjusted_version, V230_GAME_DAT_FOOTER),
        ..SystemInfo::default()
    };
    assert!(at(10_000).choice_reads_key_input(), "the Sample Game's");
    assert!(at(363).choice_reads_key_input());
    assert!(!at(362).choice_reads_key_input());
}

/// The Sample Game's 41 settings bytes (byte 35 is 1).
fn sample_game_settings() -> Vec<u8> {
    vec![
        16, 8, 8, 1, 60, 1, 1, 3, 0, 1, 0, 3, 5, 0, 0, 4, 4, 5, 0, 0, 1, 1, 1, 0, 1, 1, 1, 1, 1, 1,
        1, 1, 1, 1, 0, 1, 3, 1, 1, 0, 1,
    ]
}

#[test]
fn the_choice_separation_is_settings_byte_12_or_6() {
    // The Sample Game's byte 12 is 5; a Game.dat without it keeps 6.
    let mut game = sample_game();
    game.settings_bytes = sample_game_settings();
    let info = SystemInfo::from_game_dat(&game);
    assert_eq!(info.choice_separation(), 5);
    assert_eq!(
        SystemInfo::from_game_dat(&sample_game()).choice_separation(),
        6
    );
    assert_eq!(SystemInfo::default().choice_separation(), 6);
    // System variable 159 reads it, and events cannot write it.
    let mut vars = VariableStore::new();
    info.apply(&mut vars);
    let raw = 9_000_000 + SYSTEM_CHOICE_SEPARATION.cast_signed();
    assert_eq!(vars.get_int(SCOPE, raw), 5);
    assert!(!vars.set_int(SCOPE, raw, 7), "159 is read-only");
}

#[test]
fn window_defaults_follow_the_screen_in_the_sample_game() {
    let mut game = sample_game();
    game.settings_bytes = sample_game_settings();
    let info = SystemInfo::from_game_dat(&game);
    assert!(!info.legacy_windows);
    // 320 / 2, trunc(240 × 4.3 / 15) = trunc(68.8), 240 / 30.
    assert_eq!(
        info.window_defaults(),
        [
            // The boot's write of -1: 320 / 40, trunc(240 × 9.5 / 15), and
            // the choice center.
            (1, 8),
            (2, 152),
            (3, 160),
            (4, 48),
            (5, 160),
            (6, 68),
            (8, 12),
            (9, 120),
            (14, 1),
            (26, 8),
            (27, 8),
            (125, 5),
            // Keyboard input text: trunc(320 × 4.7 / 20), trunc(240 × 12.5 / 15).
            (40, 75),
            (41, 200),
            // The message wait (Sys[10]) of a 3.x game: 1 frame.
            (10, 1),
        ]
    );
    assert_eq!(info.choice_center(), (160, 48));
    let mut vars = VariableStore::new();
    info.apply_window_defaults(&mut vars);
    assert_eq!(vars.get_int(SCOPE, 9_000_002), 152);
    assert_eq!(vars.get_int(SCOPE, 9_000_026), 8);
    assert!(vars.set_int(SCOPE, 9_000_026, 3), "events may change them");
}

#[test]
fn apply_sets_the_movement_direction_count_for_common_event_40() {
    // System variable 155, "[RO] Character Movement Direction (4/8)":
    // Game.dat settings byte 2. CE 40 builds `<<FIND_PATH_DIR\cself[53]..>>`
    // from it, so 0 would answer nothing.
    for directions in [4, 8] {
        let info = SystemInfo {
            character_settings: CharacterSettings {
                directions,
                ..CharacterSettings::default()
            },
            ..SystemInfo::default()
        };
        let mut vars = VariableStore::new();
        info.apply(&mut vars);
        assert_eq!(vars.get_int(SCOPE, 9_000_155), i32::from(directions));
    }
    assert!(
        !VariableStore::new().set_int(SCOPE, 9_000_155, 8),
        "read-only"
    );
}

#[test]
fn apply_sets_the_tile_size_mode_and_the_master_volumes() {
    // System variable 84 is the screen resolution's mode, whatever the
    // tile size; the setup starts the master volumes 100..=102 (BGM, BGS,
    // SE) at 100.
    let applied = |screen_width: i32, screen_height: i32, tile_size: i32| {
        let info = SystemInfo {
            screen_width,
            screen_height,
            tile_size,
            ..SystemInfo::default()
        };
        let mut vars = VariableStore::new();
        info.apply(&mut vars);
        vars
    };
    for (width, height, tile_size, mode) in [
        (320, 240, 16, 0),
        (640, 480, 32, 1),
        (800, 600, 40, 2),
        (1024, 576, 32, -1),
        // 16 pixel tiles do not make a screen 320 x 240.
        (1024, 576, 16, -1),
        // Nor do other tile sizes change a listed resolution's mode.
        (320, 240, 32, 0),
        // Both sides have to match.
        (640, 400, 32, -1),
    ] {
        assert_eq!(
            applied(width, height, tile_size).get_int(SCOPE, 9_000_084),
            mode,
            "{width} x {height}, tile size {tile_size}"
        );
    }
    let vars = applied(320, 240, 16);
    for n in 100..=102 {
        assert_eq!(vars.get_int(SCOPE, 9_000_000 + n), 100, "variable {n}");
    }
}

#[test]
fn apply_starts_the_key_config_and_the_scaling_mode() {
    let mut vars = VariableStore::new();
    SystemInfo::default().apply(&mut vars);
    let read = |n: i32| vars.get_int(SCOPE, 9_000_000 + n);
    assert_eq!(
        [read(52), read(53), read(54), read(55), read(56), read(57)],
        [144, 145, 146, 301, 302, 303]
    );
    assert_eq!(read(140), 0);
    assert_eq!(vars.system_string(1), "Z");
    assert_eq!(vars.system_string(4), "ボタン1");
}

#[test]
fn font_thickness_defaults_to_5() {
    // Game.exe initializes the font thickness to 5.
    let info = SystemInfo::default();
    assert!(info.window_defaults().contains(&(SYSTEM_FONT_THICKNESS, 5)));
    let mut vars = VariableStore::new();
    info.apply_window_defaults(&mut vars);
    assert_eq!(vars.get_int(SCOPE, 9_000_125), 5);
}

#[test]
fn settings_byte_35_stored_as_1_takes_the_screen_branch() {
    let mut game = sample_game();
    game.settings_bytes = sample_game_settings();
    assert_eq!(game.settings_bytes[35], 1);
    let info = SystemInfo::from_game_dat(&game);
    assert!(!info.legacy_windows);
    assert!(!info.windows_use_tile_branch());
    assert_eq!(
        info.line_spacing,
        LineSpacing::GameDat {
            tile: 16,
            legacy: false
        }
    );
    assert_eq!(info.choice_center(), (160, 48));
    assert_eq!(info.window_position_defaults(), [8, 152, 160, 48]);
}

#[test]
fn settings_byte_35_stored_as_0_takes_the_tile_branch() {
    let mut game = sample_game();
    game.settings_bytes = sample_game_settings();
    game.settings_bytes[35] = 0;
    let info = SystemInfo::from_game_dat(&game);
    assert!(info.legacy_windows);
    assert!(info.windows_use_tile_branch());
    assert!(!info.short_settings);
    assert_eq!(
        info.line_spacing,
        LineSpacing::GameDat {
            tile: 16,
            legacy: true
        }
    );
    // 6 units scaled by the 16 pixel tile.
    assert_eq!(info.line_spacing.pixels(6, 1), 3);
    assert_eq!(info.choice_center(), (160, 85));
    assert_eq!(info.window_position_defaults(), [8, 152, 160, 85]);
}

#[test]
fn the_boot_resolves_the_window_positions_before_any_event_writes_them() {
    let mut game = sample_game();
    game.settings_bytes = sample_game_settings();
    for (byte_35, expected) in [(0, [8, 152, 160, 85]), (1, [8, 152, 160, 48])] {
        game.settings_bytes[35] = byte_35;
        let mut vars = VariableStore::new();
        SystemInfo::from_game_dat(&game).apply_window_defaults(&mut vars);
        assert_eq!(
            [1, 2, 3, 4].map(|n| vars.system_var(n)),
            expected,
            "byte 35 = {byte_35}"
        );
    }
}

#[test]
fn the_choice_center_is_170_in_the_legacy_branch() {
    // The legacy branch loads 0xAA (170) for any other value; only 1 centers
    // at height / 5. A target can select it over a stored 1: the UTF-8 3.x
    // game's byte is 1 and its cell 0.
    let mut game = sample_game();
    game.settings_bytes = sample_game_settings();
    let screen = SystemInfo::from_game_dat(&game);
    assert_eq!(screen.choice_center(), (160, 48));
    let info = screen.with_legacy_windows(true);
    assert_eq!(info.choice_center(), (160, 85));
    assert_eq!(info.window_defaults()[4..6], [(5, 160), (6, 68)]);
    // The tile branch's keyboard input text: trunc(16 × 4.7), 16 × 12.5.
    assert_eq!(info.window_defaults()[12..14], [(40, 75), (41, 200)]);
    // The height part is divided by the draw multiplier, not by what
    // variable 119 reads (2 here too, natively confirmed): 85 logical for a game of up to 320 x 240 (drawn at 2x), 170
    // for a larger one at multiplier 1.
    assert_eq!(info.draw_multiplier(), 2);
    assert_eq!(info.resolution_multiplier, 1);
    assert_eq!(info.choice_center().1, 85);
    let larger = SystemInfo {
        screen_width: 640,
        screen_height: 480,
        ..info
    };
    assert_eq!(larger.choice_center().1, 170);
    let multiplied = SystemInfo {
        resolution_multiplier: 2,
        ..larger
    };
    assert_eq!(multiplied.choice_center().1, 85);
}

#[test]
fn v300_utf8_draws_at_2x_so_its_legacy_margin_is_7_and_its_choice_center_85() {
    // Tile 16, the legacy branch, a 320 x 240 world drawn at 2x; the layout
    // divisor `resolution_multiplier` stays 1 (variable 119 reads 2).
    let v300_utf8 = SystemInfo {
        screen_width: 320,
        screen_height: 240,
        tile_size: 16,
        legacy_windows: true,
        ..SystemInfo::default()
    };
    assert_eq!(v300_utf8.resolution_multiplier, 1);
    assert_eq!(v300_utf8.draw_multiplier(), 2);
    assert_eq!(v300_utf8.window_defaults()[9..11], [(26, 7), (27, 7)]);
    assert_eq!(v300_utf8.choice_center(), (160, 85));
    // The screen branch is unchanged.
    let screen = SystemInfo {
        legacy_windows: false,
        ..v300_utf8
    };
    assert_eq!(screen.window_defaults()[9..11], [(26, 8), (27, 8)]);
    assert_eq!(screen.choice_center(), (160, 48));
}

#[test]
fn a_short_settings_vector_takes_the_tile_branch() {
    // The v2 game's vector is 21 bytes, v2.24's 22: no byte 35, and the
    // unconfirmed executables kept laying their windows out from the tile
    // size, and scaled the line spacing by it.
    let game_with = |len: usize| {
        let mut game = sample_game();
        game.settings_bytes = sample_game_settings();
        game.settings_bytes.resize(len, 0);
        game
    };
    for len in [21, 22, 35] {
        let info = SystemInfo::from_game_dat(&game_with(len));
        assert!(info.short_settings, "{len} bytes");
        assert!(!info.legacy_windows, "{len} bytes");
        assert!(info.windows_use_tile_branch(), "{len} bytes");
        // The spacing byte is read and scaled by the tile size, as the
        // windows' layout is.
        assert_eq!(
            info.line_spacing,
            LineSpacing::GameDat {
                tile: 16,
                legacy: true
            },
            "{len} bytes"
        );
        // Tile 16 on a 320 x 240 screen: icon (160, 68.8 -> 68) as the
        // tile branch gives, margins 14 and center (160, 170) divided
        // by the draw scale (2), as a confirmed v2.01 executable does.
        assert_eq!(info.window_defaults()[4..6], [(5, 160), (6, 68)], "{len}");
        assert_eq!(info.window_defaults()[9..11], [(26, 7), (27, 7)], "{len}");
        assert_eq!(info.choice_center(), (160, 85), "{len} bytes");
    }
    // A larger screen is not enlarged: its divisor is the multiplier (1), as
    // the v2 game's 640 x 480 always was.
    let v2 = SystemInfo {
        screen_width: 640,
        screen_height: 480,
        tile_size: 32,
        ..SystemInfo::from_game_dat(&game_with(21))
    };
    assert!(v2.short_settings);
    assert_eq!(v2.choice_center(), (320, 170));
    assert_eq!(v2.window_defaults()[9..11], [(26, 14), (27, 14)]);
    // 41 bytes (the Sample Game's) and 36 (byte 35 present): screen.
    for len in [36, 41] {
        let info = SystemInfo::from_game_dat(&game_with(len));
        assert!(!info.short_settings, "{len} bytes");
        assert!(!info.windows_use_tile_branch(), "{len} bytes");
        assert_eq!(info.window_defaults()[9..11], [(26, 8), (27, 8)], "{len}");
        assert_eq!(info.choice_center(), (160, 48), "{len} bytes");
    }
    // The UTF-8 3.x game's flag is still the legacy branch, whatever the length.
    let v300_utf8 = SystemInfo::from_game_dat(&game_with(41)).with_legacy_windows(true);
    assert!(v300_utf8.windows_use_tile_branch());
    assert_eq!(v300_utf8.choice_center(), (160, 85));
    let short = SystemInfo::from_game_dat(&game_with(21)).with_legacy_windows(true);
    assert_eq!(short.choice_center(), (160, 85));
    // No Game.dat: the executable's own initial cell, the screen branch.
    let none = SystemInfo::default();
    assert!(!none.short_settings && !none.windows_use_tile_branch());
    assert_eq!(none.choice_center(), (320, 96));
}

#[test]
fn a_short_settings_vector_keeps_its_tile_scaled_spacing_when_the_target_flag_is_false() {
    // The host joins the target's flag onto what `Game.dat` selected and
    // passes `false` for a game it does not list. A 22 byte vector (tile 16,
    // spacing byte 6) must stay on the tile-scaled spacing (3 px at 1x).
    let mut game = sample_game();
    game.settings_bytes = sample_game_settings();
    game.settings_bytes.resize(22, 0);
    let info = SystemInfo::from_game_dat(&game);
    assert!(info.short_settings && !info.legacy_windows);
    let tile_scaled = LineSpacing::GameDat {
        tile: 16,
        legacy: true,
    };
    assert_eq!(info.line_spacing, tile_scaled);
    let info = info.with_legacy_windows(false);
    assert!(!info.legacy_windows);
    assert_eq!(info.line_spacing, tile_scaled);
    // A vector that does reach byte 35 still follows the flag alone.
    game.settings_bytes.resize(41, 0);
    let info = SystemInfo::from_game_dat(&game).with_legacy_windows(false);
    assert!(!info.short_settings);
    assert_eq!(
        info.line_spacing,
        LineSpacing::GameDat {
            tile: 16,
            legacy: false
        }
    );
}

#[test]
fn a_choice_separation_follows_the_tile_size_of_a_legacy_window() {
    // Tile 16 halves it (9 -> 4) before the scale, whatever the rule; the
    // tile 32 of the v2 game leaves it, and a window with margins is
    // untouched.
    for rule in [
        LineSpacing::Fixed,
        LineSpacing::GameDat {
            tile: 16,
            legacy: true,
        },
    ] {
        assert_eq!(rule.choice_pixels(9, 2, Some(16)), 8, "{rule:?}");
    }
    assert_eq!(LineSpacing::Fixed.choice_pixels(21, 1, Some(32)), 21);
    assert_eq!(LineSpacing::Fixed.choice_pixels(9, 2, None), 18);
    assert_eq!(LineSpacing::Fixed.choice_pixels(21, 1, Some(40)), 21);
}

#[test]
fn window_defaults_follow_the_tile_size_otherwise() {
    let info = SystemInfo {
        screen_width: 640,
        screen_height: 480,
        tile_size: 32,
        legacy_windows: true,
        ..SystemInfo::default()
    };
    let defaults = info.window_defaults();
    // 10 × 32, trunc(32 × 4.3) = trunc(137.6), 14.
    assert_eq!(
        defaults[4..],
        [
            (5, 320),
            (6, 137),
            (8, 22),
            (9, 120),
            (14, 1),
            (26, 14),
            (27, 14),
            (125, 5),
            // The keyboard input text: trunc(32 × 4.7) = trunc(150.4), 32 × 12.5.
            (40, 150),
            (41, 400),
            (10, 1),
        ]
    );
    assert_eq!(info.choice_center(), (320, 170));
    let old = SystemInfo {
        adjusted_version: 229,
        compat: CompatProfile::from_adjusted_version(229, V230_GAME_DAT_FOOTER),
        ..info
    };
    assert_eq!(old.window_defaults()[9..11], [(26, -999), (27, -999)]);
}

#[test]
fn the_message_wait_boots_at_one_in_a_3x_game_and_zero_before_3_00() {
    // Sys[10] boots to 1 on real Windows in 3.396, 3.599, 3.691 and 3.739
    // (Windows-confirmed 2026-12-18); 2.x data keeps 0 (not evidenced).
    let wait = |adjusted_version: i32| {
        let info = SystemInfo {
            adjusted_version,
            ..SystemInfo::default()
        };
        let mut vars = VariableStore::new();
        info.apply_window_defaults(&mut vars);
        vars.system_var(SYSTEM_MESSAGE_WAIT)
    };
    assert_eq!(wait(LATEST_ADJUSTED_VERSION), 1);
    assert_eq!(wait(369), 1);
    assert_eq!(wait(MESSAGE_WAIT_DEFAULT_VERSION), 1);
    assert_eq!(wait(MESSAGE_WAIT_DEFAULT_VERSION - 1), 0);
    assert_eq!(wait(PRE_V230_ADJUSTED_VERSION), 0);
    // Writes are stored verbatim: 0, -1, 1.
    let mut vars = VariableStore::new();
    SystemInfo::default().apply_window_defaults(&mut vars);
    for value in [0, -1, 1] {
        assert!(vars.set_int(SCOPE, 9_000_010, value));
        assert_eq!(vars.get_int(SCOPE, 9_000_010), value);
    }
}

#[test]
fn the_base_font_size_follows_the_screen_width() {
    // width >= 800 is 28, >= 640 is 22, else 12;
    // the width is the physical one divided by the multiplier.
    let size = |width| {
        let info = SystemInfo {
            screen_width: width,
            ..SystemInfo::default()
        };
        let defaults = info.window_defaults();
        defaults
            .iter()
            .find(|&&(n, _)| n == SYSTEM_BASE_FONT_SIZE)
            .map(|&(_, value)| value)
    };
    assert_eq!(size(320), Some(12));
    assert_eq!(size(639), Some(12));
    assert_eq!(size(640), Some(22));
    assert_eq!(size(799), Some(22));
    assert_eq!(size(800), Some(28));
}

#[test]
fn settings_that_stop_short_of_byte_39_play_volume_zero_at_full() {
    // A v2 `Game.dat` (21 or 22 settings bytes) has no such byte: its volume 0 is full.
    for len in [10, 21, 22, 39] {
        let info = SystemInfo::from_game_dat(&game_dat(vec![0; len], Vec::new()));
        assert!(info.zero_volume_is_full, "{len} settings bytes");
    }
    // With the byte present, it decides.
    for (byte, expected) in [(0, false), (1, true)] {
        let mut settings = vec![0; 40];
        settings[SETTING_ZERO_VOLUME_IS_FULL] = byte;
        let info = SystemInfo::from_game_dat(&game_dat(settings, Vec::new()));
        assert_eq!(info.zero_volume_is_full, expected, "byte {byte}");
    }
}

#[test]
fn short_game_dat_keeps_game_exe_defaults() {
    let info = SystemInfo::from_game_dat(&game_dat(Vec::new(), vec![0; 16]));
    assert_eq!(info.adjusted_version, 0);
    assert_eq!((info.screen_width, info.screen_height), (320, 240));
    assert_eq!(info.tile_size, 32);
    assert_eq!((info.movement_unit, info.hero_full_hitbox), (0, false));
}

#[test]
fn v2_game_dat_screen_comes_from_the_parsers_tile_size_fallback() {
    // v2.0x files have no resolution words; the parser derives the screen
    // from the tile size and the system variables follow.
    let mut game = game_dat(vec![40], vec![0; 16]);
    (game.resolution_width, game.resolution_height) = (800, 600);
    let info = SystemInfo::from_game_dat(&game);
    assert_eq!((info.screen_width, info.screen_height), (800, 600));
    assert_eq!(info.tile_size, 40);
}

#[test]
fn v2_0x_games_take_the_legacy_choice_window() {
    // The 2.0x `Game.dat` footer (`0xC2`) marks the v2 game, whose
    // adjusted version word is 10000 all the same; the Sample Game and
    // an adjusted version below 2.30 are told apart as well.
    let mut v200 = game_dat(vec![32], vec![0; 16]);
    v200.footer_byte = V2_GAME_DAT_FOOTER;
    v200.words[15] = 10_000;
    assert!(SystemInfo::from_game_dat(&v200).legacy_choice_window);
    assert!(!SystemInfo::from_game_dat(&sample_game()).legacy_choice_window);
    let mut words = vec![0; 18];
    words[15] = 229;
    assert!(SystemInfo::from_game_dat(&game_dat(vec![16], words)).legacy_choice_window);
}

/// A `Game.dat` whose word 15 is "Latest" (10 000), with the given header text mode, footer and
/// word 18 (`None`: a file that stops after word 17).
fn latest_game(utf8: bool, footer: u8, saved_editor_version: Option<u16>) -> WolfGameDat {
    let mut words = vec![0; 18];
    words[15] = 10_000;
    if let Some(version) = saved_editor_version {
        words.push(version);
    }
    let mut game = game_dat(vec![32], words);
    game.is_utf8 = utf8;
    game.footer_byte = footer;
    game
}

#[test]
fn an_editor_before_3_26_keeps_its_touch_check_on_every_step_for_latest_data() {
    let every = |footer, saved| {
        SystemInfo::from_game_dat(&latest_game(true, footer, saved))
            .compat
            .touch_checks_every_step
    };
    assert!(every(0xC3, Some(310)));
    assert!(!every(0xC3, Some(326)));
    assert!(!every(0xC3, None));
    assert!(!every(0xC4, Some(310)));
}

#[test]
fn latest_adjusted_version_is_229_when_the_header_is_not_utf8() {
    // Probed on Game.exe 3.691: header byte 9 other than 'U' reads 229 whatever the footer.
    for footer in [0xC2, 0xC3, 0xC4] {
        for saved in [None, Some(222), Some(373)] {
            let info = SystemInfo::from_game_dat(&latest_game(false, footer, saved));
            assert_eq!(info.adjusted_version, PRE_V230_ADJUSTED_VERSION);
            assert_eq!(info.adjusted_version, 229);
            assert!(info.legacy_choice_window, "footer {footer:#04X}");
        }
    }
}

#[test]
fn latest_adjusted_version_is_the_saving_editors_version_for_utf8_data_floored_at_330() {
    // Game.exe 3.691 and 3.396 read max(word 18, 330) for UTF-8 data with a footer of 0xC4:
    // saved by 3.06 (word 18 = 300) it is 330, by 3.39 and 3.73 the word itself.
    let info = SystemInfo::from_game_dat(&latest_game(true, 0xC4, Some(300)));
    assert_eq!(info.adjusted_version, 330);
    for saved in [331, 335, 338, 339, 373] {
        let info = SystemInfo::from_game_dat(&latest_game(true, 0xC4, Some(saved)));
        assert_eq!(info.adjusted_version, i32::from(saved));
    }
    // A UTF-8 file that stops before word 18 keeps Game.exe's own start value (369).
    let short = SystemInfo::from_game_dat(&latest_game(true, 0xC4, None));
    assert_eq!(short.adjusted_version, GAME_EXE_VERSION);
}

#[test]
fn word_18_is_compared_as_a_signed_16_bit_value() {
    // Game.exe 3.396 compares with `jg` on 16-bit registers: a stored 0x8000 or more is negative
    // and takes the floor.
    for stored in [0x8000_u16, 0xFFFF] {
        let mut game = latest_game(true, 0xC4, None);
        game.words.push(stored);
        assert_eq!(SystemInfo::from_game_dat(&game).adjusted_version, 330);
    }
}

#[test]
fn utf8_latest_data_with_a_footer_below_c4_gets_the_pre_3_30_value() {
    // Executables before 3.30 (3.06, 3.17, 3.19 and one more, read statically) only normalize
    // non-UTF-8 data, so the word stays Latest there: every gate they know is open, none of the
    // 3.30 ones. Static evidence on those builds only; the footer standing for the shipped
    // executable's era is an assumption.
    for footer in [0xC2, 0xC3] {
        for saved in [None, Some(0), Some(300), Some(319), Some(329)] {
            let info = SystemInfo::from_game_dat(&latest_game(true, footer, saved));
            assert_eq!(info.adjusted_version, PRE_V330_LATEST_VERSION);
            assert_eq!(info.adjusted_version, 329);
            // The legacy choice window of a 0xC2 footer is the footer's own rule, not this one.
            if footer == 0xC3 {
                assert!(!info.legacy_choice_window, "the 230 gates stay open");
                assert!(info.compat.choice_margins_enabled);
            }
            assert!(!info.compat.erase_resets_effects);
            // Not a 3.30 gate: players of this era already keep a moved picture's link.
            assert!(info.compat.picture_move_preserves_link);
            assert!(!info.compat.shift_v2_tile_passability_slots);
        }
    }
}

#[test]
fn footer_c3_data_saved_by_a_3_30x_editor_keeps_that_editors_version() {
    // Editors 3.30 to 3.303 still write footer 0xC3 (3.311 is the first with 0xC4), and their
    // executables know the 330 gates while leaving a UTF-8 Latest word alone: the gates open.
    // Static evidence on 3.303 (330 gate, no Rule B) and 3.311 (first 0xC4); era reach: 3.30x.
    for saved in [330, 331, 373] {
        let info = SystemInfo::from_game_dat(&latest_game(true, 0xC3, Some(saved)));
        assert_eq!(info.adjusted_version, i32::from(saved));
        assert!(info.compat.erase_resets_effects && info.compat.picture_move_preserves_link);
    }
    let info = SystemInfo::from_game_dat(&latest_game(true, 0xC3, Some(330)));
    assert!(!info.compat.choice_reads_key_input && !info.compat.erase_halts_move_route);
    // A negative word (signed 16-bit) is not a version.
    let info = SystemInfo::from_game_dat(&latest_game(true, 0xC3, Some(0x8001)));
    assert_eq!(info.adjusted_version, PRE_V330_LATEST_VERSION);
}

#[test]
fn variable_114_reads_zero_for_data_an_editor_before_3_50_saved() {
    // Game.exe builds before Ver 3.50 have no variable 114 (3.05 to 3.396 confirmed: the getter
    // returns 0); the first build that returns the word is by 3.599. Static evidence, saving
    // editor standing for the executable; the resolved version still drives the gates.
    let read = |utf8: bool, footer: u8, saved: Option<u16>| {
        let info = SystemInfo::from_game_dat(&latest_game(utf8, footer, saved));
        let mut vars = VariableStore::new();
        info.apply(&mut vars);
        (
            info.adjusted_version,
            info.sys_114(),
            vars.system.get(&114).copied(),
        )
    };
    for saved in [Some(0), Some(300), Some(339), Some(349)] {
        let (resolved, sys114, stored) = read(true, 0xC4, saved);
        assert_eq!((sys114, stored), (0, Some(0)), "saved by {saved:?}");
        assert!(resolved >= 330, "the gates keep the resolved version");
    }
    // 3.50 and later: the word.
    assert_eq!(read(true, 0xC4, Some(350)), (350, 350, Some(350)));
    assert_eq!(read(true, 0xC4, Some(373)), (373, 373, Some(373)));
    // A file too short for word 18 reads as the newest with footer 0xC4, as older without.
    assert_eq!(read(true, 0xC4, None), (369, 369, Some(369)));
    assert_eq!(read(true, 0xC3, None).1, 0);
    // Pre-3.30 rows and 2.x data: 0.
    assert_eq!(read(true, 0xC3, Some(319)), (329, 0, Some(0)));
    assert_eq!(read(false, 0xC2, None), (229, 0, Some(0)));
    // A word below "Latest" is still hidden when the saving editor is older.
    let mut game = latest_game(true, 0xC3, Some(319));
    game.words[15] = 300;
    assert_eq!(SystemInfo::from_game_dat(&game).sys_114(), 0);
}

#[test]
fn utf8_data_saved_by_editor_3_39_runs_with_the_later_gates_closed() {
    // The gates that open after 3.39 follow the resolved version, not "Latest".
    let old = SystemInfo::from_game_dat(&latest_game(true, 0xC4, Some(339))).compat;
    assert!(old.erase_resets_effects && old.picture_move_preserves_link);
    assert!(!old.choice_reads_key_input, "363");
    assert!(!old.erase_halts_move_route, "369");
    assert!(!old.find_path_defaults_to_map_loop, "373");
    let new = SystemInfo::from_game_dat(&latest_game(true, 0xC4, Some(373))).compat;
    assert_eq!(new, CompatProfile::latest());
    // 330 keeps only the 330 gates.
    let v306 = SystemInfo::from_game_dat(&latest_game(true, 0xC4, Some(300))).compat;
    assert!(v306.erase_resets_effects && !v306.erase_halts_move_route);
}

#[test]
fn a_word_below_3_40_stands_whatever_the_header() {
    for utf8 in [false, true] {
        let mut game = latest_game(utf8, 0xC3, Some(373));
        for version in [0, 300, 339] {
            game.words[15] = version;
            assert_eq!(
                SystemInfo::from_game_dat(&game).adjusted_version,
                i32::from(version)
            );
        }
    }
}

#[test]
fn variable_115_stays_on_game_exes_own_version_for_latest_data() {
    // Not probed: only word 15 was read, so the raw word still decides variable 115.
    for (utf8, saved) in [(false, Some(222)), (true, Some(300)), (true, Some(339))] {
        let info = SystemInfo::from_game_dat(&latest_game(utf8, 0xC4, saved));
        assert_eq!(info.game_exe_version, GAME_EXE_VERSION);
    }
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
        (114, 373),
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
    // 320 x 240: natively confirmed (v3.396, v3.599, v3.691, v3.739) at 2.
    assert_eq!(vars.get_int(SCOPE, 9_000_119), 2);
    assert!(vars.set_int(SCOPE, 9_000_120, 1), "120 is writable");
    assert!(vars.set_int(SCOPE, 9_000_013, 1), "13 is writable");
}

#[test]
fn the_title_bar_template_replaces_its_tags() {
    assert_eq!(
        title_bar("<TITLE> - <TITLE_PLUS><SOFT>", "Game", "v1.2", false),
        "Game - v1.2"
    );
    assert_eq!(
        title_bar("<SOFT><TITLE>", "Game", "", true),
        "【ソフトウェア】Game"
    );
    // Other angle brackets stay, a replaced title is not expanded again,
    // and a template without tags is the title.
    assert_eq!(
        title_bar("a < b <X> <TITLE", "G", "P", false),
        "a < b <X> <TITLE"
    );
    assert_eq!(
        title_bar("<TITLE><TITLE>", "<SOFT>", "", true),
        "<SOFT><SOFT>"
    );
    assert_eq!(title_bar("Plain", "Game", "Plus", false), "Plain");
    assert_eq!(title_bar("", "Game", "Plus", false), "");
}

#[test]
fn settings_byte_18_selects_the_bilinear_picture_draw_mode() {
    let mut game = sample_game();
    game.settings_bytes = vec![0; 40];
    assert!(!SystemInfo::from_game_dat(&game).picture_bilinear);
    game.settings_bytes[18] = 1;
    assert!(SystemInfo::from_game_dat(&game).picture_bilinear);
    // Only 1 is bilinear; any other value is nearest.
    game.settings_bytes[18] = 2;
    assert!(!SystemInfo::from_game_dat(&game).picture_bilinear);
    // Settings that stop short of byte 18 are nearest, as is the default.
    game.settings_bytes = vec![1; 18];
    assert!(!SystemInfo::from_game_dat(&game).picture_bilinear);
    assert!(!SystemInfo::default().picture_bilinear);
}

/// The v2.02a and v2.10 `Game.exe` (file version `1.0`) read system variables 113 and up, and 51,
/// 69, 70, 75, 76 and 83, as -1; with the v2.24 executable, or none known, the screen and tile
/// sizes read as usual. Their data reads as 2.29 either way (confirmed on
/// v2.02a, v2.10, v2.20, v2.24).
#[test]
fn a_pre_v220_executable_reads_its_missing_system_variables_as_minus_one() {
    use wolf_parsers::ExeVersion;
    let read = |executable: Option<ExeVersion>, n: u32| {
        let info = SystemInfo {
            compat: CompatProfile::from_adjusted_version(229, 0xC2).with_executable(executable),
            ..SystemInfo::default()
        };
        let mut vars = VariableStore::default();
        info.apply(&mut vars);
        vars.get_int(SCOPE, 9_000_000 + i32::try_from(n).unwrap())
    };
    let old = Some(ExeVersion::PRE_V220_GAME);
    let v224 = Some(ExeVersion {
        major: 2,
        minor: 24,
    });
    for latest in [None, v224] {
        assert_eq!(
            read(latest, SYSTEM_SCREEN_WIDTH),
            SystemInfo::default().screen_width
        );
        assert_eq!(
            read(latest, SYSTEM_SCREEN_HEIGHT),
            SystemInfo::default().screen_height
        );
        assert_eq!(
            read(latest, SYSTEM_TILE_SIZE),
            SystemInfo::default().tile_size
        );
    }
    for n in [
        51, 69, 70, 75, 76, 83, 113, 114, 115, 116, 117, 118, 119, 200,
    ] {
        assert_eq!(read(old, n), -1, "variable {n}");
    }
    // The cases the old getter lists still answer.
    assert_eq!(read(old, 112), read(None, 112));
    assert_eq!(
        read(old, SYSTEM_TILE_SIZE_MODE),
        read(None, SYSTEM_TILE_SIZE_MODE)
    );
}

#[test]
fn screen_branch_message_window_x_is_screen_width_over_40() {
    // Windows-confirmed 2026-12-18 on 3.599, 3.691 and 3.739; 3.396 keeps tile / 2 (see
    // `tests/it/windows_boot_defaults.rs`).
    for (width, height, expected_x) in [(320, 240, 8), (640, 480, 16), (800, 600, 20)] {
        let mut game = sample_game();
        game.settings_bytes = sample_game_settings();
        game.settings_bytes[35] = 1;
        game.words[16] = width;
        game.words[17] = height;
        let info = SystemInfo::from_game_dat(&game);
        assert!(!info.windows_use_tile_branch());
        assert_eq!(
            info.window_position_defaults()[0],
            expected_x,
            "{width}x{height}"
        );
        let mut vars = VariableStore::new();
        info.apply_window_defaults(&mut vars);
        assert_eq!(vars.system_var(1), expected_x);
        assert!(vars.set_int(SCOPE, 9_000_001, 123));
        assert!(vars.set_int(SCOPE, 9_000_001, -1));
        assert_eq!(vars.system_var(1), expected_x);
    }
}

/// Variable 119 reads 2 at the natural 320 x 240 screen and the multiplier above it, as the
/// official runtimes do; layout keeps dividing by the draw multiplier. Natively confirmed on
/// v3.396, v3.599, v3.691 and v3.739 at 320 x 240; other eras unverified.
#[test]
fn variable_119_reads_2_at_320x240_and_the_multiplier_on_larger_screens_pinned_v3396_v3599_v3691_v3739()
 {
    let read = |info: &SystemInfo| {
        let mut vars = VariableStore::new();
        info.apply(&mut vars);
        vars.get_int(SCOPE, 9_000_119)
    };
    for (version, width, height, multiplier, expected) in [
        (339, 320, 240, 1, 2),
        (359, 320, 240, 1, 2),
        (369, 320, 240, 1, 2),
        (373, 320, 240, 1, 2),
        (373, 320, 200, 1, 2),
        (369, 640, 480, 1, 1),
        (369, 800, 600, 1, 1),
        (369, 640, 480, 2, 2),
    ] {
        let info = SystemInfo {
            adjusted_version: version,
            screen_width: width,
            screen_height: height,
            resolution_multiplier: multiplier,
            ..SystemInfo::default()
        };
        assert_eq!(
            read(&info),
            expected,
            "v{version} {width}x{height} m{multiplier}"
        );
    }
}

/// What variable 119 reads does not move the choice hit layout: it still follows the layout
/// multiplier, 1 in a small game.
#[test]
fn variable_119_does_not_change_the_choice_hit_multiplier() {
    let info = SystemInfo {
        screen_width: 320,
        screen_height: 240,
        ..SystemInfo::default()
    };
    let mut vars = VariableStore::new();
    info.apply(&mut vars);
    assert_eq!(vars.get_int(SCOPE, 9_000_119), 2);
    assert_eq!(crate::ChoiceHitSettings::of(&vars).multiplier, 1);
}

#[test]
fn sys_157_is_the_signed_letter_spacing_byte() {
    let mut game = sample_game();
    game.settings_bytes = spacing_settings(0x29, 16);
    game.settings_bytes[10] = 0xfa;
    let info = SystemInfo::from_game_dat(&game);
    assert_eq!(info.letter_spacing, -6);
    let mut vars = VariableStore::new();
    info.apply(&mut vars);
    assert_eq!(vars.system.get(&157), Some(&-6));
    // A vector too short for the byte leaves it at 0.
    game.settings_bytes = vec![16, 8, 8, 1, 60, 1, 1, 3, 0, 1];
    assert_eq!(SystemInfo::from_game_dat(&game).letter_spacing, 0);
}

#[test]
fn settings_byte_17_picks_the_font_language_modulo_100() {
    let mut game = sample_game();
    game.settings_bytes = vec![0; 40];
    let language = |game: &WolfGameDat| SystemInfo::from_game_dat(game).compat.font_language;
    assert_eq!(language(&game), 0);
    game.settings_bytes[17] = 5;
    assert_eq!(language(&game), 5);
    // A negative remainder names no table.
    game.settings_bytes[17] = 0xff;
    assert_eq!(language(&game), u8::MAX);
    // Settings that stop short of byte 17 keep the runtime's own default.
    game.settings_bytes = vec![0; 17];
    assert_eq!(language(&game), 1);
}
