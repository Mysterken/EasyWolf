//! Unit tests of the `compat` module.

use super::*;
use crate::system_info::SystemInfo;
use pretty_assertions::assert_eq;
use wolf_parsers::WolfGameDat;

/// A `Game.dat` of `footer_byte` whose word 15 (the adjusted version) is `version`.
fn game_dat(footer_byte: u8, version: u16) -> WolfGameDat {
    let mut words = vec![0; 16];
    if let Some(word) = words.get_mut(15) {
        *word = version;
    }
    WolfGameDat {
        is_utf8: true,
        settings_bytes: vec![0; 10],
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
        footer_byte,
    }
}

#[test]
fn the_default_profile_is_the_latest_with_no_legacy_workaround() {
    let latest = CompatProfile::default();
    assert_eq!(latest, CompatProfile::latest());
    assert_eq!(SystemInfo::default().compat, latest);
    assert!(latest.erase_halts_move_route);
    assert!(latest.erase_resets_effects);
    assert!(latest.picture_move_preserves_link);
    assert!(latest.erased_picture_reads_minus_one);
    assert!(latest.find_path_defaults_to_map_loop);
    assert!(latest.choice_margins_enabled);
    assert!(latest.choice_reads_key_input);
    assert!(latest.variable_bit_operators_and_sqrt);
    assert!(latest.string_condition_extended_operators);
    assert!(latest.real_angle_adds_full_turn);
    assert!(!latest.shift_v2_tile_passability_slots);
    assert!(!latest.basic_keys_follow_key_input);
    assert!(!latest.message_showing_is_sampled);
    assert!(!latest.legacy_choice_window());
}

#[test]
fn the_v2_presets_keep_every_legacy_workaround() {
    for profile in [CompatProfile::v200(), CompatProfile::v224()] {
        assert!(!profile.erase_halts_move_route);
        assert!(!profile.erase_resets_effects);
        assert!(!profile.picture_move_preserves_link);
        assert!(!profile.find_path_defaults_to_map_loop);
        assert!(!profile.choice_margins_enabled);
        assert!(!profile.choice_reads_key_input);
        assert!(profile.shift_v2_tile_passability_slots);
        assert!(profile.basic_keys_follow_key_input);
        assert!(profile.message_showing_is_sampled);
        assert!(profile.legacy_choice_window());
    }
}

#[test]
fn the_v3_presets_open_the_gates_in_order() {
    // 3.00: past the 2.30 gates, short of 3.30.
    let v300 = CompatProfile::v300();
    assert!(v300.choice_margins_enabled);
    assert!(!v300.shift_v2_tile_passability_slots);
    assert!(!v300.erase_resets_effects);
    assert!(!v300.picture_move_preserves_link);
    assert!(!v300.choice_reads_key_input);
    assert!(!v300.basic_keys_follow_key_input);
    // 3.30: effects reset and the link kept, the route still plays on.
    let v330 = CompatProfile::v330();
    assert!(v330.erase_resets_effects);
    assert!(v330.picture_move_preserves_link);
    assert!(!v330.choice_reads_key_input);
    assert!(!v330.erase_halts_move_route);
    // 3.69: the erase halts the route; the loop default comes at 3.73.
    let v369 = CompatProfile::v369();
    assert!(v369.choice_reads_key_input);
    assert!(v369.erase_halts_move_route);
    assert!(!v369.find_path_defaults_to_map_loop);
    assert!(v369.variable_bit_operators_and_sqrt);
    assert!(v369.string_condition_extended_operators);
    assert!(!v369.real_angle_adds_full_turn);
    assert!(!v330.variable_bit_operators_and_sqrt);
    assert!(!v330.string_condition_extended_operators);
}

#[test]
fn every_gate_flips_exactly_at_its_threshold() {
    let at = |version| CompatProfile::from_adjusted_version(version, V230_GAME_DAT_FOOTER);
    assert!(at(229).shift_v2_tile_passability_slots);
    assert!(!at(230).shift_v2_tile_passability_slots);
    assert!(!at(229).choice_margins_enabled);
    assert!(at(230).choice_margins_enabled);
    assert!(!at(329).erase_resets_effects);
    assert!(at(330).erase_resets_effects);
    assert!(!at(324).picture_move_preserves_link);
    assert!(at(325).picture_move_preserves_link);
    assert!(!at(339).erased_picture_reads_minus_one);
    assert!(at(340).erased_picture_reads_minus_one);
    assert!(!at(362).choice_reads_key_input);
    assert!(at(363).choice_reads_key_input);
    assert!(!at(368).erase_halts_move_route);
    assert!(at(369).erase_halts_move_route);
    assert!(!at(372).find_path_defaults_to_map_loop);
    assert!(at(373).find_path_defaults_to_map_loop);
    assert!(!at(349).variable_bit_operators_and_sqrt);
    assert!(at(350).variable_bit_operators_and_sqrt);
    assert!(!at(349).picture_show_preserves_motion);
    assert!(at(350).picture_show_preserves_motion);
    assert!(!at(349).picture_at_pixel_reads);
    assert!(at(350).picture_at_pixel_reads);
    assert!(!at(349).string_condition_extended_operators);
    assert!(at(350).string_condition_extended_operators);
    assert!(!at(372).real_angle_adds_full_turn);
    assert!(at(373).real_angle_adds_full_turn);
    assert!(!at(221).screen_size_sysvars_enabled);
    assert!(at(222).screen_size_sysvars_enabled);
    assert!(!at(349).string_cut_regex_and_temp_db_enabled);
    assert!(at(350).string_cut_regex_and_temp_db_enabled);
    assert!(!at(366).regex_extract_one_enabled);
    assert!(at(367).regex_extract_one_enabled);
    assert!(!at(305).negative_picture_screen_tone);
    assert!(at(306).negative_picture_screen_tone);
    assert!(!at(299).picture_pattern_last_cell);
    assert!(at(300).picture_pattern_last_cell);
    assert!(!at(299).extended_autotile_slots);
    assert!(at(300).extended_autotile_slots);
}

#[test]
fn tilesets_have_32_autotile_slots_from_version_300() {
    assert!(!CompatProfile::v200().extended_autotile_slots);
    assert!(!CompatProfile::v224().extended_autotile_slots);
    assert!(CompatProfile::v300().extended_autotile_slots);
    assert!(CompatProfile::v369().extended_autotile_slots);
    assert!(CompatProfile::latest().extended_autotile_slots);
    assert!(CompatProfile::default().extended_autotile_slots);
}

#[test]
fn negative_pictures_take_the_screen_tone_from_version_306() {
    assert!(!CompatProfile::v200().negative_picture_screen_tone);
    assert!(!CompatProfile::v224().negative_picture_screen_tone);
    assert!(
        !CompatProfile::from_adjusted_version(229, V230_GAME_DAT_FOOTER)
            .negative_picture_screen_tone
    );
    assert!(!CompatProfile::v300().negative_picture_screen_tone);
    assert!(CompatProfile::v330().negative_picture_screen_tone);
    assert!(CompatProfile::v369().negative_picture_screen_tone);
    assert!(CompatProfile::latest().negative_picture_screen_tone);
}

#[test]
fn the_picture_info_table_grows_with_each_era() {
    let max = |version| {
        CompatProfile::from_adjusted_version(version, V230_GAME_DAT_FOOTER).picture_info_max_field
    };
    assert_eq!((max(210), max(224), max(225)), (20, 20, 20));
    assert_eq!((max(226), max(299)), (22, 22));
    assert_eq!((max(300), max(346), max(349)), (24, 24, 24));
    assert_eq!((max(350), max(369)), (35, 35));
    assert_eq!(CompatProfile::latest().picture_info_max_field, 35);
}

#[test]
fn screen_size_variables_read_0_before_ver_2_22_but_the_engine_keeps_the_screen() {
    use crate::system_info::{SYSTEM_SCREEN_HEIGHT, SYSTEM_SCREEN_WIDTH};
    use crate::variables::VariableStore;
    let read = |version: i32| {
        let info = SystemInfo {
            screen_width: 640,
            screen_height: 480,
            compat: CompatProfile::from_adjusted_version(version, V230_GAME_DAT_FOOTER),
            ..SystemInfo::default()
        };
        let mut vars = VariableStore::new();
        info.apply(&mut vars);
        (
            vars.system_var(SYSTEM_SCREEN_WIDTH),
            vars.system_var(SYSTEM_SCREEN_HEIGHT),
            vars.screen_size(),
        )
    };
    assert_eq!(read(210), (0, 0, (640, 480)));
    assert_eq!(read(222), (640, 480, (640, 480)));
}

#[test]
fn the_v2_footer_keeps_the_legacy_choice_window_at_any_version() {
    let old_footer = CompatProfile::from_adjusted_version(10_000, V2_GAME_DAT_FOOTER);
    assert!(old_footer.legacy_choice_window());
    assert!(old_footer.basic_keys_follow_key_input);
    assert!(old_footer.message_showing_is_sampled);
    assert!(!old_footer.choice_margins_enabled);
    // Only the choice-window group follows the footer; the numeric gates do not.
    assert!(old_footer.erase_halts_move_route);
}

#[test]
fn a_game_dat_derives_its_profile_from_the_normalized_version() {
    // A "Latest" word in a header that is not UTF-8 is 229, below every 2.30 gate, whatever the footer.
    for footer in [V2_GAME_DAT_FOOTER, 0xC3, V230_GAME_DAT_FOOTER] {
        let mut game = game_dat(footer, 10_000);
        game.is_utf8 = false;
        let info = SystemInfo::from_game_dat(&game);
        assert_eq!(info.adjusted_version, 229);
        assert_eq!(
            info.compat,
            CompatProfile::from_adjusted_version(229, footer)
        );
        assert!(info.compat.shift_v2_tile_passability_slots);
        assert!(info.compat.legacy_choice_window());
        assert!(info.legacy_choice_window);
    }
    // The same word in a UTF-8 header is the version of the editor that saved the file; saved by
    // 3.73 that opens every gate.
    let mut saved_by_373 = game_dat(V230_GAME_DAT_FOOTER, 10_000);
    saved_by_373.words.extend([0, 0, 373]);
    let latest = SystemInfo::from_game_dat(&saved_by_373);
    assert_eq!(latest.adjusted_version, 373);
    assert_eq!(latest.compat, CompatProfile::latest());
    assert!(!latest.legacy_choice_window);
}

#[test]
fn the_system_info_helpers_follow_the_profile() {
    let era = |version: u16, footer| SystemInfo::from_game_dat(&game_dat(footer, version));
    let v224 = era(224, V230_GAME_DAT_FOOTER);
    assert_eq!(v224.compat, CompatProfile::v224());
    assert!(!v224.choice_reads_key_input());
    assert!(v224.basic_keys_follow_key_input());
    assert!(v224.message_showing_is_sampled());
    let v369 = era(369, V230_GAME_DAT_FOOTER);
    assert_eq!(v369.compat, CompatProfile::v369());
    assert!(v369.choice_reads_key_input());
    assert!(!v369.basic_keys_follow_key_input());
    assert!(!v369.message_showing_is_sampled());
    // 2.30 is the first version with choice margins.
    assert_eq!(v369.window_defaults()[9..11], [(26, 7), (27, 7)]);
    assert_eq!(v224.window_defaults()[9..11], [(26, -999), (27, -999)]);
}

#[test]
fn the_picture_hover_leaves_the_far_edges_out_from_version_364() {
    let hover = |version| {
        CompatProfile::from_adjusted_version(version, V230_GAME_DAT_FOOTER)
            .picture_hover_excludes_far_edges
    };
    assert!(!hover(363));
    assert!(hover(PICTURE_HOVER_EXCLUSIVE_VERSION));
    assert!(CompatProfile::latest().picture_hover_excludes_far_edges);
    assert!(!CompatProfile::v330().picture_hover_excludes_far_edges);
    assert!(CompatProfile::v369().picture_hover_excludes_far_edges);
}

#[test]
fn without_an_executable_the_data_version_places_the_picture_box() {
    let at = |version| CompatProfile::from_adjusted_version(version, 0);
    assert_eq!(at(299).picture_box, PictureBox::FloatFloor);
    assert_eq!(at(300).picture_box, PictureBox::IntegerOffsets);
    assert_eq!(
        at(300).with_executable(None).picture_box,
        PictureBox::IntegerOffsets
    );
}

#[test]
fn the_executable_build_places_the_picture_box() {
    let placed = |major, minor| {
        let version = ExeVersion { major, minor };
        CompatProfile::latest()
            .with_executable(Some(version))
            .picture_box
    };
    assert_eq!(placed(3, 175), PictureBox::FrameTruncate);
    assert_eq!(placed(3, 206), PictureBox::FrameTruncate);
    assert_eq!(placed(3, 207), PictureBox::IntegerOffsets);
    assert_eq!(placed(3, 688), PictureBox::IntegerOffsets);
    assert_eq!(placed(3, 689), PictureBox::FloatTruncate);
    assert_eq!(placed(3, 693), PictureBox::FloatTruncate);
    assert_eq!(placed(1, 0), PictureBox::FloatFloor);
}

#[test]
fn inline_speed_overshoot_is_gated_by_data_version_and_executable() {
    let by_data = |version| {
        CompatProfile::from_adjusted_version(version, V230_GAME_DAT_FOOTER).inline_speed_overshoot
    };
    assert_eq!(by_data(326), InlineSpeedOvershoot::None);
    assert_eq!(by_data(327), InlineSpeedOvershoot::DeltaClamp);
    assert_eq!(by_data(359), InlineSpeedOvershoot::DeltaClamp);
    assert_eq!(by_data(360), InlineSpeedOvershoot::SavedPosMap);
    let by_build = |major, minor| {
        CompatProfile::latest()
            .with_executable(Some(wolf_parsers::ExeVersion { major, minor }))
            .inline_speed_overshoot
    };
    assert_eq!(by_build(1, 0), InlineSpeedOvershoot::None);
    assert_eq!(by_build(2, 22), InlineSpeedOvershoot::None);
    assert_eq!(by_build(3, 270), InlineSpeedOvershoot::None);
    assert_eq!(by_build(3, 273), InlineSpeedOvershoot::DeltaClamp);
    assert_eq!(by_build(3, 396), InlineSpeedOvershoot::DeltaClamp);
    assert_eq!(by_build(3, 600), InlineSpeedOvershoot::SavedPosMap);
}

#[test]
fn the_executable_build_opens_the_font_system_strings() {
    let opened = |major, minor| {
        CompatProfile::latest()
            .with_executable(Some(ExeVersion { major, minor }))
            .font_slot_strings
    };
    assert!(!opened(3, 691));
    assert!(opened(3, 693));
    assert!(!CompatProfile::latest().font_slot_strings);
}

#[test]
fn picture_textures_are_premultiplied_from_ver_3_631() {
    let by_data = |version| {
        CompatProfile::from_adjusted_version(version, V230_GAME_DAT_FOOTER).pma_picture_textures
    };
    assert!(!by_data(200));
    assert!(!by_data(362));
    assert!(by_data(363));
    assert!(CompatProfile::latest().pma_picture_textures);
    let by_build = |major, minor| {
        CompatProfile::latest()
            .with_executable(Some(ExeVersion { major, minor }))
            .pma_picture_textures
    };
    assert!(!by_build(1, 0));
    assert!(!by_build(2, 291));
    assert!(!by_build(3, 396));
    assert!(!by_build(3, 630));
    assert!(by_build(3, 631));
    assert!(by_build(3, 693));
}

#[test]
fn nearest_stretches_read_the_pixel_centre_from_ver_3() {
    let by_data = |version| {
        CompatProfile::from_adjusted_version(version, V230_GAME_DAT_FOOTER).nearest_pixel_centre
    };
    assert!(!by_data(229));
    assert!(by_data(300));
    assert!(CompatProfile::latest().nearest_pixel_centre);
    let by_build = |major, minor| {
        CompatProfile::latest()
            .with_executable(Some(ExeVersion { major, minor }))
            .nearest_pixel_centre
    };
    assert!(!by_build(1, 0));
    assert!(!by_build(2, 271));
    assert!(by_build(3, 385));
    assert!(by_build(3, 693));
}

#[test]
fn the_executable_build_decides_whether_an_empty_sub_font_takes_the_ui_font() {
    let fills = |major, minor| {
        CompatProfile::latest()
            .with_executable(Some(ExeVersion { major, minor }))
            .empty_sub_font_default
    };
    assert!(!fills(2, 271));
    assert!(!fills(3, 205));
    assert!(fills(3, 206));
    assert!(fills(3, 273));
    assert!(fills(3, 691));
    assert!(fills(4, 0));
    // An unknown executable changes nothing.
    assert!(!CompatProfile::latest().empty_sub_font_default);
}

#[test]
fn v2_20_to_v2_27_bordered_space_is_two_px_while_we_code_stays_v300() {
    for version in [220, 223, 227] {
        let compat = CompatProfile::from_adjusted_version(version, V230_GAME_DAT_FOOTER);
        assert!(compat.bordered_space_two_px, "{version}");
        assert!(!compat.border_width_code, "{version}");
    }
    let compat = CompatProfile::from_adjusted_version(219, V230_GAME_DAT_FOOTER);
    assert!(!compat.bordered_space_two_px);
    let compat = CompatProfile::from_adjusted_version(300, V230_GAME_DAT_FOOTER);
    assert!(compat.bordered_space_two_px && compat.border_width_code);
}

#[test]
fn a_build_before_v2_20_keeps_the_scale_for_a_bordered_space_whatever_its_data_reads_as() {
    // The data of these builds reads as 2.29, which alone would turn the literal 2 on.
    let data = CompatProfile::from_adjusted_version(229, V230_GAME_DAT_FOOTER);
    assert!(data.bordered_space_two_px);
    let old = data.with_executable(Some(ExeVersion::PRE_V220_GAME));
    assert!(!old.bordered_space_two_px);
    let v223 = data.with_executable(Some(ExeVersion {
        major: 2,
        minor: 23,
    }));
    assert!(v223.bordered_space_two_px);
}

#[test]
fn a_bordered_space_adds_nothing_in_a_pre_v2_20_exe_and_two_px_in_any_other_v2_exe() {
    let data = CompatProfile::from_adjusted_version(229, V230_GAME_DAT_FOOTER);
    assert!(!data.bordered_space_zero);
    assert!(
        data.with_executable(Some(ExeVersion::PRE_V220_GAME))
            .bordered_space_zero
    );
    assert!(!data.with_executable(None).bordered_space_zero);
    let v2 = |minor| ExeVersion { major: 2, minor };
    for minor in [20, 23, 71] {
        let compat = data.with_executable(Some(v2(minor)));
        assert!(
            !compat.bordered_space_zero && compat.bordered_space_two_px,
            "2.{minor}"
        );
    }
    // An old-data game under a v2.2x exe keeps the literal 2 (the exe decides, not the data).
    let old_data = CompatProfile::from_adjusted_version(100, V230_GAME_DAT_FOOTER);
    assert!(!old_data.bordered_space_two_px);
    assert!(old_data.with_executable(Some(v2(23))).bordered_space_two_px);
    let v3 = old_data.with_executable(Some(ExeVersion { major: 3, minor: 0 }));
    assert!(!v3.bordered_space_zero && !v3.bordered_space_two_px);
}

#[test]
fn a_build_before_v2_20_rounds_a_space_advance_half_up() {
    let data = CompatProfile::from_adjusted_version(229, V230_GAME_DAT_FOOTER);
    assert!(!data.space_advance_half_round);
    assert!(
        data.with_executable(Some(ExeVersion::PRE_V220_GAME))
            .space_advance_half_round
    );
    for (major, minor) in [(2, 23), (3, 691)] {
        let build = data.with_executable(Some(ExeVersion { major, minor }));
        assert!(!build.space_advance_half_round, "{major}.{minor}");
    }
    assert!(!data.with_executable(None).space_advance_half_round);
}

#[test]
fn host_locale_names_round_trip_and_default_to_japanese() {
    assert_eq!(HostLocale::default(), HostLocale::Japanese);
    for locale in [HostLocale::Japanese, HostLocale::English] {
        assert_eq!(HostLocale::from_name(locale.name()), Some(locale));
    }
    assert_eq!(HostLocale::from_name(" EN "), Some(HostLocale::English));
    assert_eq!(HostLocale::from_name("ja"), Some(HostLocale::Japanese));
    assert_eq!(HostLocale::from_name("fr"), None);
    assert_eq!(HostLocale::from_name(""), None);
}

#[test]
fn a_shift_jis_face_falls_to_fixed_pitch_only_for_a_pre_v220_game_on_an_english_host() {
    let old = ExeVersion::PRE_V220_GAME;
    let v220 = ExeVersion {
        major: 2,
        minor: 20,
    };
    let v3 = ExeVersion {
        major: 3,
        minor: 500,
    };
    let profile = |version: Option<ExeVersion>, locale| {
        CompatProfile::latest()
            .with_executable(version)
            .with_host_locale(locale)
    };
    // Japanese is the default: the Shift-JIS name is read, whatever the build.
    assert!(!CompatProfile::latest().ansi_face_falls_to_fixed_pitch());
    for version in [Some(old), Some(v220), Some(v3), None] {
        assert!(!profile(version, HostLocale::Japanese).ansi_face_falls_to_fixed_pitch());
    }
    assert!(profile(Some(old), HostLocale::English).ansi_face_falls_to_fixed_pitch());
    for version in [Some(v220), Some(v3), None] {
        assert!(
            !profile(version, HostLocale::English).ansi_face_falls_to_fixed_pitch(),
            "{version:?}"
        );
    }
}

#[test]
fn ansi_text_reads_as_a_code_page_only_for_a_pre_v220_game_on_an_english_host() {
    let old = ExeVersion::PRE_V220_GAME;
    let v220 = ExeVersion {
        major: 2,
        minor: 20,
    };
    let v3 = ExeVersion {
        major: 3,
        minor: 500,
    };
    let profile = |version: Option<ExeVersion>, locale| {
        CompatProfile::latest()
            .with_executable(version)
            .with_host_locale(locale)
    };
    assert!(!CompatProfile::latest().ansi_text_reads_as_code_page());
    for version in [Some(old), Some(v220), Some(v3), None] {
        assert!(!profile(version, HostLocale::Japanese).ansi_text_reads_as_code_page());
    }
    assert!(profile(Some(old), HostLocale::English).ansi_text_reads_as_code_page());
    for version in [Some(v220), Some(v3), None] {
        assert!(
            !profile(version, HostLocale::English).ansi_text_reads_as_code_page(),
            "{version:?}"
        );
    }
}

#[test]
fn a_missing_named_face_falls_to_fixed_pitch_only_for_a_v3_game_on_an_english_host() {
    let profile = |version: Option<ExeVersion>, locale| {
        CompatProfile::latest()
            .with_executable(version)
            .with_host_locale(locale)
    };
    let v3 = Some(ExeVersion {
        major: 3,
        minor: 270,
    });
    let others = [Some(ExeVersion::PRE_V220_GAME), None];
    assert!(profile(v3, HostLocale::English).missing_named_face_falls_to_fixed_pitch());
    assert!(!profile(v3, HostLocale::Japanese).missing_named_face_falls_to_fixed_pitch());
    for version in others {
        for locale in [HostLocale::English, HostLocale::Japanese] {
            assert!(!profile(version, locale).missing_named_face_falls_to_fixed_pitch());
        }
    }
    assert!(!CompatProfile::latest().missing_named_face_falls_to_fixed_pitch());
}

#[test]
fn variable_30_is_a_clock_reading_from_v224_on() {
    assert!(CompatProfile::v200().stored_play_millis);
    assert!(CompatProfile::from_adjusted_version(223, V230_GAME_DAT_FOOTER).stored_play_millis);
    assert!(!CompatProfile::v224().stored_play_millis);
    assert!(!CompatProfile::v369().stored_play_millis);
    assert!(!CompatProfile::latest().stored_play_millis);
}

#[test]
fn a_ruby_at_the_end_of_a_message_loses_its_last_byte_up_to_v2_24() {
    let v2 = |minor| Some(ExeVersion { major: 2, minor });
    let data = CompatProfile::from_adjusted_version(229, V230_GAME_DAT_FOOTER);
    assert!(!data.ruby_drops_last_byte);
    assert!(
        data.with_executable(Some(ExeVersion::PRE_V220_GAME))
            .ruby_drops_last_byte
    );
    for (minor, drops) in [(20, true), (24, true), (264, false), (271, false)] {
        let compat = data.with_executable(v2(minor));
        assert_eq!(compat.ruby_drops_last_byte, drops, "2.{minor}");
    }
    let old_data = CompatProfile::from_adjusted_version(223, V230_GAME_DAT_FOOTER);
    assert!(old_data.ruby_drops_last_byte);
}

#[test]
fn common_events_follow_the_map_from_build_3_170() {
    let by_data = |version| {
        CompatProfile::from_adjusted_version(version, V230_GAME_DAT_FOOTER).common_events_follow_map
    };
    assert!(!by_data(229));
    assert!(!by_data(329), "3.06, 3.11 and 3.30 all ship this");
    assert!(by_data(330));
    let by_build = |data, major, minor| {
        CompatProfile::from_adjusted_version(data, V230_GAME_DAT_FOOTER)
            .with_executable(Some(ExeVersion { major, minor }))
            .common_events_follow_map
    };
    assert!(!by_build(329, 3, 113));
    assert!(by_build(329, 3, 170));
    assert!(!by_build(373, 2, 21));
    assert!(
        by_build(373, 0, 1),
        "the engine's own executable says nothing"
    );
}

#[test]
fn pen_y_record_order_follows_the_executable_and_the_data() {
    use wolf_parsers::ExeVersion;
    let before = |data: i32, build: Option<(u16, u16)>| {
        CompatProfile::from_adjusted_version(data, 0xC4)
            .with_executable(build.map(|(major, minor)| ExeVersion { major, minor }))
            .pen_y_records_before_move
    };
    assert!(!before(367, Some((3, 634))));
    assert!(!before(367, Some((3, 666))));
    assert!(before(367, Some((3, 678))));
    assert!(before(367, Some((3, 691))));
    assert!(!before(365, Some((3, 691))));
    assert!(!before(224, Some((2, 24))));
    assert!(!before(229, Some((1, 0))));
    assert!(before(366, None));
    assert!(!before(365, None));
}

#[test]
fn the_player_of_the_game_decides_what_a_tile_past_its_set_does() {
    let open = |version: i32, exe: Option<ExeVersion>| {
        CompatProfile::from_adjusted_version(version, 0xC2)
            .with_executable(exe)
            .tiles_past_set_open
    };
    assert!(open(229, None));
    assert!(!open(300, None));
    assert!(open(
        300,
        Some(ExeVersion {
            major: 2,
            minor: 281
        })
    ));
    assert!(open(229, Some(ExeVersion::PRE_V220_GAME)));
    assert!(!open(
        229,
        Some(ExeVersion {
            major: 3,
            minor: 691
        })
    ));
}
