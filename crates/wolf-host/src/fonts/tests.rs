use std::borrow::Cow;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::OnceLock;
use wolf_core::system_info::V230_GAME_DAT_FOOTER;

use super::stand_in::SEGOE_UI_STAND_IN;
use super::*;
use crate::files::MemoryFiles;
use pretty_assertions::assert_eq;
use wolf_parsers::wolfx::test_support::{Wrap, font_with, wrap};
use wolf_render::test_font::{
    TEST_GLYPHS, TestGlyph, synthetic_font, synthetic_font_named, synthetic_font_named_with_tables,
    synthetic_font_with, synthetic_font_with_tables, synthetic_half_width_font,
};

/// [`super::assign_fonts`] for the latest data, as on Windows and Android: with no stand-in
/// for Segoe UI, so that these tests choose alike on every host.
fn assign_fonts(
    engine: &mut FontEngine,
    names: &[String; FONT_SLOTS],
    game: &FontLibrary,
    system: Option<&FontLibrary>,
) -> Vec<FontAssignment> {
    assign_with_stand_in(engine, names, game, system, None)
}

/// [`super::assign_fonts`] for the latest data, with the font that stands in for Segoe UI given.
fn assign_with_stand_in(
    engine: &mut FontEngine,
    names: &[String; FONT_SLOTS],
    game: &FontLibrary,
    system: Option<&FontLibrary>,
    stand_in: Option<&[u8]>,
) -> Vec<FontAssignment> {
    let compat = CompatProfile::latest();
    match system {
        Some(system) => super::assign_with(
            engine,
            names,
            game,
            Some(&move || system),
            &compat,
            stand_in,
        ),
        None => super::assign_with(engine, names, game, None, &compat, stand_in),
    }
}

/// [`super::assign_fonts_on_demand`] for the latest data.
fn assign_fonts_on_demand(
    engine: &mut FontEngine,
    names: &[String; FONT_SLOTS],
    game: &FontLibrary,
    host: Option<HostFonts>,
) -> Vec<FontAssignment> {
    super::assign_fonts_on_demand(engine, names, game, host, &CompatProfile::latest())
}

/// [`super::primary_face`] for the latest data.
fn primary_face(
    name: &str,
    game: &FontLibrary,
    system: Option<&FontLibrary>,
    weight: fontdb::Weight,
) -> Option<FontFace> {
    super::primary_face(name, game, system, weight, &CompatProfile::latest())
}

/// [`super::find_slot_face`] for the latest data.
fn find_slot_face(
    slot: usize,
    name: &str,
    game: &FontLibrary,
    libraries: &[&FontLibrary],
) -> Option<FontFace> {
    super::find_slot_face(slot, name, game, libraries, &CompatProfile::latest())
}

fn library(families: &[&str]) -> FontLibrary {
    let mut library = FontLibrary::new();
    for family in families {
        library.add_font_data(synthetic_font(family));
    }
    library
}

/// A font of `family` whose OS/2 table gives it `weight`.
fn weighted_font(family: &str, weight: u16) -> Vec<u8> {
    let mut os2 = vec![0u8; 78];
    os2[4..6].copy_from_slice(&weight.to_be_bytes());
    synthetic_font_with_tables(family, &TEST_GLYPHS, 800, vec![(*b"OS/2", os2)])
}

/// A library holding `family` in each of `weights`.
fn weighted_library(faces: &[(&str, &[u16])]) -> FontLibrary {
    let mut library = FontLibrary::new();
    for (family, weights) in faces {
        for weight in *weights {
            library.add_font_data(weighted_font(family, *weight));
        }
    }
    library
}

fn names(names: [&str; FONT_SLOTS]) -> [String; FONT_SLOTS] {
    names.map(str::to_owned)
}

#[test]
fn families_are_found_ignoring_case_spaces_and_editor_spellings() {
    let library = library(&["Segoe UI", "MS Gothic", "Meiryo"]);
    assert_eq!(library.len(), 3);
    assert_eq!(library.find("segoe ui").unwrap().family, "Segoe UI");
    assert_eq!(library.find("SegoeUI").unwrap().family, "Segoe UI");
    // The editor writes MS Gothic in full-width letters and katakana.
    assert_eq!(library.find("ＭＳ ゴシック").unwrap().family, "MS Gothic");
    assert_eq!(library.find("メイリオ").unwrap().family, "Meiryo");
    assert_eq!(library.find("Arial Black"), None);
    assert_eq!(library.find(""), None);
}

#[test]
fn font_files_are_found_by_extension_in_the_data_folder() {
    let mut files = MemoryFiles::new();
    for path in [
        "Fonts.TTF",
        "a.otf",
        "b.ttc",
        "c.fnt",
        "d.ttf.wolfx",
        "E.OTF.WOLFX",
        "f.ttc.wolfx",
        "g.png.wolfx",
        "h.dat.wolfx",
        "i.fnt.wolfx",
        "j.wolfx",
        "readme.txt",
    ] {
        files.insert(path, Vec::new());
    }
    assert_eq!(
        font_file_paths(&files),
        [
            "E.OTF.WOLFX",
            "Fonts.TTF",
            "a.otf",
            "b.ttc",
            "d.ttf.wolfx",
            "f.ttc.wolfx"
        ]
    );
    assert!(font_file_paths(&MemoryFiles::new()).is_empty());
}

#[test]
fn font_files_are_found_in_nested_folders() {
    let mut files = MemoryFiles::new();
    for path in [
        "root.ttf",
        "fonts/a.ttf",
        "Font/sub/deep/B.OTF",
        "System/c.ttc",
        "Data/Font/d.ttf",
        "Data/fonts/x/e.TtF",
        "BasicData/f.ttf",
        // Four folders below the root; five is one too many.
        "Other/p/q/r/g.ttf",
        "Other/p/q/r/s/h.ttf",
        // The same depth is reached from a font folder, not from the root.
        "System/a/b/c/d/i.ttf",
        "System/a/b/c/d/e/j.ttf",
        "fonts/notes.txt",
        "fonts/sub/k.ttf.bak",
    ] {
        files.insert(path, Vec::new());
    }
    assert_eq!(
        font_file_paths(&files),
        [
            "BasicData/f.ttf",
            "Data/Font/d.ttf",
            "Data/fonts/x/e.TtF",
            "Font/sub/deep/B.OTF",
            "Other/p/q/r/g.ttf",
            "System/a/b/c/d/i.ttf",
            "System/c.ttc",
            "fonts/a.ttf",
            "root.ttf",
        ]
    );
}

#[test]
fn nested_game_fonts_are_registered_once() {
    // `fonts/` is reached from the root walk and as a folder of its own:
    // its font is registered once.
    let mut files = MemoryFiles::new();
    files.insert("fonts/Custom.ttf", synthetic_font("Nested Face"));
    assert_eq!(font_file_paths(&files), ["fonts/Custom.ttf"]);
    let library = game_font_library(&files);
    assert_eq!(library.len(), 1);
    assert_eq!(library.find("Nested Face").unwrap().family, "Nested Face");
}

#[test]
fn game_fonts_load_from_the_data_folder() {
    let mut files = MemoryFiles::new();
    files.insert("Custom.ttf", synthetic_font("Custom Face"));
    files.insert("Broken.ttf", b"not a font".to_vec());
    let library = game_font_library(&files);
    assert_eq!(library.len(), 1);
    assert_eq!(library.find("Custom Face").unwrap().index, 0);
}

#[test]
fn a_wolfx_file_is_refused_even_under_a_font_name() {
    let mut files = MemoryFiles::new();
    files.insert("Custom.ttf", synthetic_font("Custom Face"));
    let mut disguised = b"WOLFX".to_vec();
    disguised.extend(synthetic_font("Locked Face"));
    files.insert("Locked.ttf", disguised);
    let library = game_font_library(&files);
    assert_eq!(library.len(), 1);
    assert!(library.find("Locked Face").is_none());
}

/// The synthetic font `family` wrapped the way a creator's keyless font file is.
fn wrapped_font(family: &str) -> Vec<u8> {
    wrap(&synthetic_font(family), &Wrap::keyless())
}

#[test]
fn a_keyless_wrapped_font_is_listed_and_loaded_in_memory() {
    let mut files = MemoryFiles::new();
    files.insert("Custom.ttf", synthetic_font("Custom Face"));
    files.insert("Wrapped One.ttf.wolfx", wrapped_font("Wrapped One"));
    files.insert("Fonts/Wrapped Two.OTF.WOLFX", wrapped_font("Wrapped Two"));
    files.insert(
        "Data/fonts/deep/Wrapped Three.ttc.wolfx",
        wrapped_font("Wrapped Three"),
    );
    assert_eq!(
        font_file_paths(&files),
        [
            "Custom.ttf",
            "Data/fonts/deep/Wrapped Three.ttc.wolfx",
            "Fonts/Wrapped Two.OTF.WOLFX",
            "Wrapped One.ttf.wolfx",
        ]
    );
    let library = game_font_library(&files);
    assert_eq!(library.len(), 4);
    for family in ["Custom Face", "Wrapped One", "Wrapped Two", "Wrapped Three"] {
        assert_eq!(library.find(family).unwrap().family, family);
    }
    // The decoded font is what the parser got: the face's bytes are a plain font.
    let face = library.find("Wrapped One").unwrap();
    assert_eq!(*face.bytes, synthetic_font("Wrapped One")[..]);
}

#[test]
fn a_wrapped_file_that_is_not_a_font_is_neither_listed_nor_loaded() {
    let mut files = MemoryFiles::new();
    files.insert("Custom.ttf", synthetic_font("Custom Face"));
    let image = wrap(&font_with(b"\x89PNG\r\n\x1a\n", 900), &Wrap::keyless());
    files.insert("Portrait.png.wolfx", image.clone());
    files.insert("Data.dat.wolfx", image.clone());
    assert_eq!(font_file_paths(&files), ["Custom.ttf"]);
    let library = game_font_library(&files);
    assert_eq!(library.len(), 1);

    // Wrapped bytes that are not a font add no face, whatever name they were found under.
    let mut library = FontLibrary::new();
    library.add_font_data(image);
    assert!(library.is_empty());
}

#[test]
fn a_keyed_or_corrupt_wrapped_font_adds_no_face() {
    let font = synthetic_font("Keyed Face");
    let keyed_string = wrap(
        &font,
        &Wrap {
            string_id: 5,
            ..Wrap::keyless()
        },
    );
    let keyed_number = wrap(
        &font,
        &Wrap {
            number_id: 12,
            ..Wrap::keyless()
        },
    );
    let mut corrupt = wrapped_font("Keyed Face");
    let last = corrupt.len() - 1;
    corrupt[last] ^= 0xff;
    let mut files = MemoryFiles::new();
    files.insert("Custom.ttf", synthetic_font("Custom Face"));
    files.insert("a.ttf.wolfx", keyed_string.clone());
    files.insert("b.ttf.wolfx", keyed_number);
    files.insert("c.ttf.wolfx", corrupt);
    files.insert("d.ttf.wolfx", b"WOLFX\x00\x01\x02".to_vec());
    // They are font files by name, so they are read, and none of them yields a face.
    assert_eq!(font_file_paths(&files).len(), 5);
    let library = game_font_library(&files);
    assert_eq!(library.len(), 1);
    assert!(library.find("Keyed Face").is_none());

    let mut library = FontLibrary::new();
    library.add_font_data(keyed_string);
    assert!(library.is_empty());
}

#[test]
fn a_game_with_only_wrapped_fonts_falls_back_to_the_stand_in_font() {
    let mut files = MemoryFiles::new();
    files.insert("Fancy.ttf.wolfx", b"WOLFX\x00\x01\x02".to_vec());
    let game = game_font_library(&files);
    assert!(game.is_empty());
    let mut system = FontLibrary::new();
    system.add_font_data(synthetic_font("MS Gothic"));
    let mut engine = FontEngine::new();
    assign_fonts(
        &mut engine,
        &names(["Fancy", "", "", ""]),
        &game,
        Some(&system),
    );
    assert_eq!(engine.font_name(0), Some("MS Gothic"));
}

#[test]
fn the_primary_face_is_what_assign_fonts_loads_at_the_given_weight() {
    let game = library(&["Primary"]);
    let face = primary_face("primary", &game, None, DEFAULT_UI_FONT_WEIGHT).unwrap();
    assert_eq!(face.family, "Primary");
    // The synthetic font has the one face, whatever the weight asked.
    assert_eq!(
        primary_face("Primary", &game, None, fontdb::Weight(700)).map(|f| f.bytes),
        Some(face.bytes.clone())
    );
    assert_eq!(face.weight, 400, "the face's own weight");
    let mut engine = FontEngine::new();
    assign_fonts(&mut engine, &names(["Primary", "", "", ""]), &game, None);
    assert_eq!(engine.font_name(0), Some(face.family.as_str()));
    assert!(primary_face("Missing", &FontLibrary::new(), None, DEFAULT_UI_FONT_WEIGHT).is_none());
}

#[test]
fn each_slot_gets_the_family_it_names() {
    let game = library(&["Primary", "Sub One", "Unused"]);
    let mut engine = FontEngine::new();
    let assigned = assign_fonts(
        &mut engine,
        &names(["Primary", "sub one", "Missing", ""]),
        &game,
        None,
    );
    assert_eq!(engine.loaded_slots(), [0, 1]);
    assert_eq!(engine.font_name(1), Some("Sub One"));
    assert_eq!(assigned.len(), 2);
    assert_eq!(assigned[0].slot, Some(0));
}

#[test]
fn the_games_fonts_win_over_the_hosts() {
    let game = library(&["Shared"]);
    let system = library(&["Shared", "Other"]);
    let mut engine = FontEngine::new();
    // Both libraries hold "Shared": it is taken from the game's, and
    // "Other", which only the host has, from the host's.
    let assigned = assign_fonts(
        &mut engine,
        &names(["Shared", "Other", "", ""]),
        &game,
        Some(&system),
    );
    assert_eq!(
        assigned
            .iter()
            .map(|a| (a.slot, a.family.as_str()))
            .collect::<Vec<_>>(),
        [(Some(0), "Shared"), (Some(1), "Other")]
    );
}

#[test]
fn windows_sans_serifs_alias_to_metric_compatible_fonts_before_wide_ones() {
    // DejaVu Sans is wider than Segoe UI and Arial; Liberation Sans, Arial
    // itself, Arimo and Noto Sans match them closely.
    let wanted = |installed: &[&str], asked: &str| {
        let mut engine = FontEngine::new();
        assign_fonts(
            &mut engine,
            &names([asked, "", "", ""]),
            &FontLibrary::new(),
            Some(&library(installed)),
        );
        engine.font_name(0).map(str::to_owned)
    };
    let dejavu_first = ["DejaVu Sans", "Noto Sans", "Liberation Sans"];
    assert_eq!(
        wanted(&dejavu_first, "Segoe UI").as_deref(),
        Some("Liberation Sans")
    );
    assert_eq!(
        wanted(&dejavu_first, "Arial").as_deref(),
        Some("Liberation Sans")
    );
    assert_eq!(
        wanted(&["DejaVu Sans", "Noto Sans"], "Segoe UI").as_deref(),
        Some("Noto Sans")
    );
    assert_eq!(
        wanted(&["DejaVu Sans", "Arimo"], "Tahoma").as_deref(),
        Some("Arimo")
    );
    // An installed Segoe UI is the game's own font.
    assert_eq!(
        wanted(&["Liberation Sans", "Segoe UI"], "Segoe UI").as_deref(),
        Some("Segoe UI")
    );
    // Other families do not alias; the stand-ins still prefer the
    // narrow fonts to DejaVu Sans.
    assert_eq!(
        wanted(&["Liberation Sans"], "Comic Sans MS").as_deref(),
        Some("Liberation Sans")
    );
    assert_eq!(
        wanted(&["DejaVu Sans", "Liberation Sans"], "Comic Sans MS").as_deref(),
        Some("Liberation Sans")
    );
}

#[test]
fn roboto_stands_in_for_a_windows_sans_on_android() {
    // Android ships Roboto, not Liberation Sans or Arial; the wide DejaVu
    // Sans is still the last resort.
    let mut engine = FontEngine::new();
    assign_fonts(
        &mut engine,
        &names(["Segoe UI", "Arial", "", ""]),
        &FontLibrary::new(),
        Some(&library(&["DejaVu Sans", "Roboto"])),
    );
    assert_eq!(engine.font_name(0), Some("Roboto"));
    assert_eq!(engine.font_name(1), Some("Roboto"));
}

#[test]
fn android_cjk_families_stand_in_for_a_missing_primary() {
    for family in ["Noto Serif CJK JP", "Noto Sans CJK KR", "MotoyaLMaru"] {
        let mut engine = FontEngine::new();
        assign_fonts(
            &mut engine,
            &names(["Missing", "", "", ""]),
            &FontLibrary::new(),
            Some(&library(&[family])),
        );
        assert_eq!(engine.font_name(0), Some(family));
    }
}

#[test]
fn a_named_sub_font_aliases_too() {
    let system = library(&["DejaVu Sans", "Liberation Sans"]);
    let mut engine = FontEngine::new();
    assign_fonts(
        &mut engine,
        &names(["Segoe UI", "Arial", "", ""]),
        &FontLibrary::new(),
        Some(&system),
    );
    assert_eq!(engine.font_name(1), Some("Liberation Sans"));
}

/// A library holding the face of family `Own Gothic`, full name `Own Gothic Medium` and
/// `PostScript` name `OwnGothic-Medium`.
fn own_gothic() -> FontLibrary {
    let mut library = FontLibrary::new();
    library.add_font_data(synthetic_font_named(
        "Own Gothic",
        "Own Gothic Medium",
        "OwnGothic-Medium",
    ));
    library
}

#[test]
fn a_games_own_font_is_also_found_by_full_name_or_file_name() {
    let system = library(&["MS Gothic"]);
    let mut engine = FontEngine::new();
    for name in [
        "Own Gothic",
        "Own Gothic Medium",
        "Own Gothic Medium.ttf",
        "Own Gothic.OTF",
        "own gothic medium.TTC",
    ] {
        assign_fonts(&mut engine, &names([name; 4]), &own_gothic(), Some(&system));
        for slot in 0..FONT_SLOTS {
            // The engine reports a loaded face by its full name.
            assert_eq!(
                engine.font_name(slot),
                Some("Own Gothic Medium"),
                "{name} in {slot}"
            );
        }
    }
    // A PostScript name is no name, and only one extension is dropped.
    for name in [
        "OwnGothic-Medium",
        "Own Gothic Medium.ttf.ttf",
        "Own Gothic Medium.woff",
    ] {
        assign_fonts(
            &mut engine,
            &names([name, "", "", ""]),
            &own_gothic(),
            Some(&system),
        );
        assert_eq!(engine.font_name(0), Some("MS Gothic"), "{name}");
    }
    // The preview of the primary face finds it too.
    let face = primary_face(
        "Own Gothic Medium",
        &own_gothic(),
        Some(&system),
        fontdb::Weight::NORMAL,
    );
    assert_eq!(face.map(|face| face.family).as_deref(), Some("Own Gothic"));
}

#[test]
fn an_installed_font_is_not_found_by_a_file_name() {
    let mut system = own_gothic();
    system.add_font_data(synthetic_font("MS Gothic"));
    let mut engine = FontEngine::new();
    for name in ["Own Gothic.ttf", "Own Gothic Medium.ttf"] {
        assign_fonts(
            &mut engine,
            &names([name, "", "", ""]),
            &FontLibrary::new(),
            Some(&system),
        );
        assert_eq!(engine.font_name(0), Some("MS Gothic"), "{name}");
    }
}

#[test]
fn a_family_match_anywhere_wins_over_a_full_name() {
    // The installed family of that name, not the game's face of that full name.
    let system = library(&["Own Gothic Medium", "MS Gothic"]);
    let face = primary_face(
        "Own Gothic Medium",
        &own_gothic(),
        Some(&system),
        fontdb::Weight::NORMAL,
    );
    assert_eq!(
        face.map(|face| face.family).as_deref(),
        Some("Own Gothic Medium")
    );
}

#[test]
fn a_slot_naming_no_family_takes_ms_gothic() {
    let game = library(&["JK Gothic M"]);
    let system = library(&["Meiryo", "MS Gothic", "Segoe UI"]);
    let mut engine = FontEngine::new();
    assign_fonts(
        &mut engine,
        &names(["JKGothicM-Medium", "Nowhere", "JK Gothic M", ""]),
        &game,
        Some(&system),
    );
    // The primary and the sub-font that name no family are drawn in MS Gothic, not in
    // the stand-in chain's Meiryo; the one that names a family keeps it.
    assert_eq!(engine.font_name(0), Some("MS Gothic"));
    assert_eq!(engine.font_name(1), Some("MS Gothic"));
    assert_eq!(engine.font_name(2), Some("JK Gothic M"));
}

#[test]
fn without_ms_gothic_an_unknown_family_takes_the_stand_in_chain() {
    let system = library(&["Meiryo", "Segoe UI"]);
    let mut engine = FontEngine::new();
    assign_fonts(
        &mut engine,
        &names(["Own Gothic Medium", "", "", ""]),
        &FontLibrary::new(),
        Some(&system),
    );
    assert_eq!(engine.font_name(0), Some("Meiryo"));
}

#[test]
fn an_unnamed_primary_font_takes_ms_gothic_ahead_of_meiryo() {
    let system = library(&["Meiryo", "MS Gothic"]);
    let mut engine = FontEngine::new();
    assign_fonts(
        &mut engine,
        &names(["", "", "", ""]),
        &FontLibrary::new(),
        Some(&system),
    );
    assert_eq!(engine.font_name(0), Some("MS Gothic"));
}

#[test]
fn arial_black_falls_back_to_a_metric_compatible_arial() {
    // A sub-font "Arial Black" absent from the host draws in
    // Arial's stand-in rather than the primary font.
    let system = library(&["Noto Sans CJK JP", "Liberation Sans"]);
    let mut engine = FontEngine::new();
    assign_fonts(
        &mut engine,
        &names(["Segoe UI", "Arial Black", "", ""]),
        &FontLibrary::new(),
        Some(&system),
    );
    assert_eq!(engine.font_name(1), Some("Liberation Sans"));
}

#[test]
fn a_stand_in_for_a_fixed_pitch_japanese_face_draws_half_width_latin() {
    // The game places each letter half a character apart, as `MS Gothic` is wide; a stand-in
    // with proportional letters would leave them unevenly spaced and overlapping.
    let mut system = FontLibrary::new();
    for family in ["Noto Sans CJK JP", "Noto Serif CJK JP"] {
        system.add_font_data(synthetic_half_width_font(family));
    }
    let mut engine = FontEngine::new();
    assign_fonts(
        &mut engine,
        &names(["ＭＳ ゴシック", "MS Mincho", "Segoe UI", "MS PGothic"]),
        &FontLibrary::new(),
        Some(&system),
    );
    let widths = [0, 1, 2, 3].map(|slot| engine.advance(slot, 'm', 10));
    // The proportional faces asked for keep the stand-in's own letters.
    assert_eq!(widths, [5, 5, 8, 8]);
    assert_eq!(engine.advance(0, 'W', 10), 9);
}

#[test]
fn a_fixed_pitch_japanese_face_that_is_there_keeps_its_letters() {
    let mut system = FontLibrary::new();
    system.add_font_data(synthetic_half_width_font("MS Gothic"));
    let mut engine = FontEngine::new();
    assign_fonts(
        &mut engine,
        &names(["ＭＳ ゴシック", "", "", ""]),
        &FontLibrary::new(),
        Some(&system),
    );
    assert_eq!(engine.advance(0, 'm', 10), 8);
}

#[test]
fn the_primary_font_falls_back_to_a_stand_in_family() {
    let system = library(&["DejaVu Sans", "Noto Sans CJK JP"]);
    let mut engine = FontEngine::new();
    let assigned = assign_fonts(
        &mut engine,
        &names(["Segoe UI", "Arial Black", "", ""]),
        &FontLibrary::new(),
        Some(&system),
    );
    // Japanese-capable families come first; a missing sub-font takes
    // the same stand-in rather than staying empty.
    assert_eq!(engine.loaded_slots(), [0, 1]);
    assert_eq!(engine.font_name(0), Some("Noto Sans CJK JP"));
    assert_eq!(engine.font_name(1), Some("Noto Sans CJK JP"));
    // (The synthetic DejaVu Sans has no `✔`, so it is also the symbol
    // fallback; the real one has it.)
    assert_eq!(assigned.iter().filter(|a| a.slot.is_some()).count(), 2);
}

#[test]
fn sub_font_target_weights_follow_the_family_name() {
    let primary = DEFAULT_UI_FONT_WEIGHT;
    let weight = |slot, name| slot_target_weight(slot, name, primary);
    assert_eq!(weight(0, "Arial Black"), primary);
    assert_eq!(weight(1, "Arial Black"), fontdb::Weight::BLACK);
    assert_eq!(weight(2, "Segoe UI Heavy"), fontdb::Weight::BLACK);
    assert_eq!(weight(3, "Segoe UI Bold"), fontdb::Weight::BOLD);
    assert_eq!(weight(1, "Segoe UI Semibold"), fontdb::Weight::SEMIBOLD);
    assert_eq!(weight(1, "Meiryo"), fontdb::Weight::NORMAL);
    assert_eq!(weight(2, ""), fontdb::Weight::NORMAL);
}

#[test]
fn sub_font_arial_black_resolves_heavy_weight_when_aliasing_or_falling_back() {
    // Aliased to a sans family: its heaviest face, not the Regular one.
    let sans = weighted_library(&[("Liberation Sans", &[400, 700])]);
    let face = find_slot_face(1, "Arial Black", &FontLibrary::new(), &[&sans]).unwrap();
    assert_eq!(
        (face.family.as_str(), face.weight),
        ("Liberation Sans", 700)
    );
    // Falling back to a primary stand-in: its Black face when it has one.
    let cjk = weighted_library(&[("Noto Sans CJK JP", &[400, 700, 900])]);
    let face = find_slot_face(1, "Arial Black", &FontLibrary::new(), &[&cjk]).unwrap();
    assert_eq!(
        (face.family.as_str(), face.weight),
        ("Noto Sans CJK JP", 900)
    );
    let mut engine = FontEngine::new();
    assign_fonts(
        &mut engine,
        &names(["Segoe UI", "Arial Black", "", ""]),
        &FontLibrary::new(),
        Some(&cjk),
    );
    assert_eq!(engine.loaded_slots(), [0, 1]);
    // The primary font stays at its own weight.
    let primary = find_slot_face(0, "Segoe UI", &FontLibrary::new(), &[&cjk]).unwrap();
    assert_eq!(primary.weight, 400);
}

#[test]
fn style_suffixes_in_a_family_name_select_that_weight_of_the_base_family() {
    let segoe = weighted_library(&[("Segoe UI", &[400, 600, 700])]);
    let weight = |slot, name| {
        find_slot_face(slot, name, &FontLibrary::new(), &[&segoe])
            .unwrap()
            .weight
    };
    assert_eq!(weight(1, "Segoe UI Bold"), 700);
    assert_eq!(weight(1, "Segoe UI Semibold"), 600);
    assert_eq!(weight(0, "Segoe UI Bold"), 700);
    assert_eq!(weight(1, "Segoe UI"), 400);
    // A missing base family still aliases at the suffix's weight.
    let liberation = weighted_library(&[("Liberation Sans", &[400, 700])]);
    let face = find_slot_face(1, "Segoe UI Bold", &FontLibrary::new(), &[&liberation]).unwrap();
    assert_eq!(
        (face.family.as_str(), face.weight),
        ("Liberation Sans", 700)
    );
}

/// A font of `family` with a glyph for each of `chars`.
fn font_covering(family: &str, chars: &[char]) -> Vec<u8> {
    let glyphs: Vec<TestGlyph> = TEST_GLYPHS
        .iter()
        .copied()
        .chain(chars.iter().map(|&c| TestGlyph {
            c,
            advance: 600,
            bottom: 0,
        }))
        .collect();
    synthetic_font_with(family, &glyphs, 800)
}

/// Yeh final, Beh initial, Reh final and Ain initial: the pre-shaped "Arabic" of a game's
/// language menu.
const ARABIC_FORMS: [char; 4] = ['\u{FEF2}', '\u{FE91}', '\u{FEAE}', '\u{FECB}'];

#[test]
fn variant_markers_are_stripped_from_a_family_name() {
    let normalized = |name| normalize_variant(name).map(|(base, weight)| (base, weight.0));
    assert_eq!(
        normalized("Noto Naskh Arabic Regular 2"),
        Some(("Noto Naskh Arabic", 400))
    );
    assert_eq!(
        normalized("Noto Naskh Arabic Bold 2"),
        Some(("Noto Naskh Arabic", 700))
    );
    assert_eq!(
        normalized("Noto Naskh Arabic 3"),
        Some(("Noto Naskh Arabic", 400))
    );
    assert_eq!(normalized("Segoe UI Regular"), Some(("Segoe UI", 400)));
    assert_eq!(normalized("Segoe UI Semibold"), Some(("Segoe UI", 600)));
    // Nothing to strip, or nothing left of the name, or a digit that belongs to it.
    assert_eq!(normalized("Noto Naskh Arabic"), None);
    assert_eq!(normalized("Font2"), None);
    assert_eq!(normalized("Regular"), None);
    assert_eq!(normalized("2"), None);
}

#[test]
fn an_arabic_font_the_host_lacks_resolves_to_a_face_with_arabic_glyphs() {
    // The game's own "Noto Naskh Arabic Regular 2" is not among its fonts, and the host
    // has no Noto Arabic either: Arial has the presentation forms, Meiryo has none.
    let mut system = FontLibrary::new();
    system.add_font_data(font_covering("Meiryo", &[]));
    system.add_font_data(font_covering("Arial", &ARABIC_FORMS));
    let mut engine = FontEngine::new();
    let assigned = assign_fonts(
        &mut engine,
        &names(["Meiryo", "", "", "Noto Naskh Arabic Regular 2"]),
        &FontLibrary::new(),
        Some(&system),
    );
    assert_eq!(engine.font_name(3), Some("Arial"));
    assert!(assigned.iter().any(|a| a.slot == Some(3)));
    for c in ARABIC_FORMS {
        assert!(engine.covers(c), "{c:?}");
    }
}

#[test]
fn the_noto_arabic_family_wins_over_the_windows_faces() {
    let mut system = FontLibrary::new();
    system.add_font_data(font_covering("Arial", &ARABIC_FORMS));
    system.add_font_data(font_covering("Noto Sans Arabic", &ARABIC_FORMS));
    let regular = find_slot_face(
        3,
        "Noto Naskh Arabic Regular 2",
        &FontLibrary::new(),
        &[&system],
    )
    .unwrap();
    assert_eq!(regular.family, "Noto Sans Arabic");
    let mut system = FontLibrary::new();
    system.add_font_data(font_covering("Arial", &ARABIC_FORMS));
    system.add_font_data(font_covering("Segoe UI", &ARABIC_FORMS));
    let face = find_slot_face(
        3,
        "Noto Naskh Arabic Regular 2",
        &FontLibrary::new(),
        &[&system],
    )
    .unwrap();
    assert_eq!(face.family, "Arial");
}

#[test]
fn a_numbered_font_name_finds_its_base_family_in_the_named_weight() {
    let naskh = weighted_library(&[("Noto Naskh Arabic", &[400, 700])]);
    let weight = |name| find_slot_face(3, name, &FontLibrary::new(), &[&naskh]).unwrap();
    let regular = weight("Noto Naskh Arabic Regular 2");
    assert_eq!(
        (regular.family.as_str(), regular.weight),
        ("Noto Naskh Arabic", 400)
    );
    let bold = weight("Noto Naskh Arabic Bold 2");
    assert_eq!(
        (bold.family.as_str(), bold.weight),
        ("Noto Naskh Arabic", 700)
    );
}

#[test]
fn the_arabic_chain_serves_arabic_names_only() {
    // Tahoma is on the Arabic chain and on no other.
    let mut system = FontLibrary::new();
    system.add_font_data(font_covering("Tahoma", &ARABIC_FORMS));
    let face = find_slot_face(3, "Droid Arabic Kufi", &FontLibrary::new(), &[&system]).unwrap();
    assert_eq!(face.family, "Tahoma");
    assert_eq!(
        find_slot_face(3, "onryou", &FontLibrary::new(), &[&system]),
        None
    );
}

#[test]
fn vertical_at_prefix_in_font_family_is_stripped_to_match_base_family() {
    let library = library(&["MS Mincho"]);
    assert_eq!(library.find("@ＭＳ 明朝").unwrap().family, "MS Mincho");
    assert_eq!(library.find("＠ＭＳ 明朝").unwrap().family, "MS Mincho");
    assert_eq!(library.find("@MS Mincho").unwrap().family, "MS Mincho");
    assert_eq!(library.find("@"), None);
    let found = find_slot_face(2, "@ＭＳ 明朝", &FontLibrary::new(), &[&library]).unwrap();
    assert_eq!(found.family, "MS Mincho");
}

#[test]
fn empty_sub_font_slots_remain_unassigned() {
    let system = library(&["Noto Sans CJK JP"]);
    let mut engine = FontEngine::new();
    assign_fonts(
        &mut engine,
        &names(["Segoe UI", "", "", " "]),
        &FontLibrary::new(),
        Some(&system),
    );
    assert_eq!(engine.loaded_slots(), [0]);
    for slot in 1..FONT_SLOTS {
        assert_eq!(
            find_slot_face(slot, "", &FontLibrary::new(), &[&system]),
            None
        );
    }
    assert_eq!(
        find_slot_face(3, " ", &FontLibrary::new(), &[&system]),
        None
    );
}

#[test]
fn named_sub_font_missing_from_host_falls_back_to_primary_fallbacks() {
    let system = library(&["Noto Sans CJK JP"]);
    let mut engine = FontEngine::new();
    assign_fonts(
        &mut engine,
        &names(["Segoe UI", "", "onryou", "Meiryo"]),
        &FontLibrary::new(),
        Some(&system),
    );
    assert_eq!(engine.loaded_slots(), [0, 2, 3]);
    assert_eq!(engine.font_name(2), Some("Noto Sans CJK JP"));
    // A bold sub-font takes the stand-in's bold face.
    let cjk = weighted_library(&[("Noto Sans CJK JP", &[400, 700])]);
    let face = find_slot_face(2, "onryou Bold", &FontLibrary::new(), &[&cjk]).unwrap();
    assert_eq!(face.weight, 700);
    // Nothing to stand in: the slot stays empty.
    assert_eq!(
        find_slot_face(2, "onryou", &FontLibrary::new(), &[&FontLibrary::new()]),
        None
    );
}

#[test]
fn nothing_is_loaded_without_fonts() {
    let mut engine = FontEngine::new();
    let assigned = assign_fonts(
        &mut engine,
        &names(["Segoe UI", "", "", ""]),
        &FontLibrary::new(),
        Some(&FontLibrary::new()),
    );
    assert_eq!(assigned, []);
    assert!(engine.loaded_slots().is_empty());
    assert!(!engine.covers('a'));
}

#[test]
fn the_fallback_font_is_added_only_when_no_loaded_font_covers_kana() {
    // The synthetic fonts all have kana, so a game font that covers it
    // needs no fallback...
    let game = library(&["Primary"]);
    let system = library(&["Noto Sans CJK JP"]);
    let mut engine = FontEngine::new();
    assign_fonts(
        &mut engine,
        &names(["Primary", "", "", ""]),
        &game,
        Some(&system),
    );
    assert_eq!(engine.fallback_name(), None);
    // ...and neither does the stand-in that replaces a missing primary.
    let mut engine = FontEngine::new();
    assign_fonts(
        &mut engine,
        &names(["Missing", "", "", ""]),
        &FontLibrary::new(),
        Some(&system),
    );
    assert_eq!(engine.font_name(0), Some("Noto Sans CJK JP"));
    assert_eq!(engine.fallback_name(), None);
}

/// A game library whose one font, `Latin`, has no kana.
fn latin_game() -> FontLibrary {
    let mut library = FontLibrary::new();
    let glyphs = [TestGlyph {
        c: 'm',
        advance: 600,
        bottom: 0,
    }];
    library.add_font_data(synthetic_font_with("Latin", &glyphs, 800));
    library
}

#[test]
fn every_japanese_family_is_a_fallback_for_kana() {
    // The game's own primary font has no kana, so the fallback is the family the host has.
    for family in ["BIZ-UDGothic", "MS PGothic", "MS UI Gothic", "Meiryo UI"] {
        let mut engine = FontEngine::new();
        let system = library(&[family]);
        let assigned = assign_fonts(
            &mut engine,
            &names(["Latin", "", "", ""]),
            &latin_game(),
            Some(&system),
        );
        assert_eq!(
            assigned[1..],
            [FontAssignment {
                slot: None,
                family: family.to_owned()
            }]
        );
        assert!(engine.covers('あ'), "{family}");
    }
}

#[test]
fn proportional_ui_japanese_fonts_are_preferred_as_fallbacks() {
    // Game.exe's wrapping and spacing follow the order Windows links the
    // faces from Segoe UI: Meiryo UI and MS UI Gothic before Yu Gothic UI.
    assert_eq!(
        JAPANESE_FALLBACKS,
        [
            "Meiryo UI",
            "MS UI Gothic",
            "MS PGothic",
            "Meiryo",
            "MS Gothic",
            "Yu Gothic",
            "Yu Gothic UI",
            "BIZ-UDGothic",
            "Hiragino Sans",
            "Noto Sans CJK JP",
            "Noto Sans JP",
            "IPAexGothic",
            "IPAGothic",
            "TakaoPGothic",
            "VL Gothic",
            "Noto Serif CJK JP",
            "MotoyaLMaru",
            "MotoyaGothic",
        ]
    );
    for (installed, expected) in [
        (&["Meiryo UI", "Yu Gothic UI"][..], "Meiryo UI"),
        (&["Yu Gothic UI", "MS UI Gothic"][..], "MS UI Gothic"),
        (&["Yu Gothic UI"][..], "Yu Gothic UI"),
    ] {
        let system = library(installed);
        let assigned = super::assign_fonts(
            &mut FontEngine::new(),
            &names(["Latin", "", "", ""]),
            &latin_game(),
            Some(&system),
            &before_empty_sub_fonts_fill(),
        );
        assert_eq!(
            assigned[1..],
            [FontAssignment {
                slot: None,
                family: expected.to_owned()
            }],
            "{installed:?}"
        );
    }
}

/// A font of `family` whose only glyph is `✔`.
fn checkmark_font(family: &str) -> Vec<u8> {
    let glyphs = ['✔', '✨'].map(|c| TestGlyph {
        c,
        advance: 1000,
        bottom: 0,
    });
    synthetic_font_with(family, &glyphs, 800)
}

fn checkmark_only_font(family: &str) -> Vec<u8> {
    let glyph = TestGlyph {
        c: '✔',
        advance: 1000,
        bottom: 0,
    };
    synthetic_font_with(family, &[glyph], 800)
}

fn symbol_assignments(assigned: &[FontAssignment]) -> Vec<&str> {
    assigned
        .iter()
        .filter(|a| a.slot.is_none())
        .map(|a| a.family.as_str())
        .collect()
}

#[test]
fn a_symbol_font_supplies_the_shop_checkmark() {
    assert_eq!(
        SYMBOL_FALLBACKS,
        [
            "Segoe UI Symbol",
            "DejaVu Sans",
            "Noto Sans Symbols 2",
            "Noto Sans Symbols",
            "Segoe UI Emoji",
            "Apple Symbols",
        ]
    );
    // CE 86 prints U+2714, which Segoe UI lacks; Windows links it from
    // Segoe UI Symbol.
    let mut system = library(&["Segoe UI"]);
    system.add_font_data(checkmark_font("Segoe UI Symbol"));
    let mut engine = FontEngine::new();
    let assigned = assign_fonts(
        &mut engine,
        &names(["Segoe UI", "", "", ""]),
        &FontLibrary::new(),
        Some(&system),
    );
    assert!(!engine.has_font(1));
    assert_eq!(engine.font_name(0), Some("Segoe UI"));
    assert!(engine.covers('✔'));
    assert_eq!(symbol_assignments(&assigned), ["Segoe UI Symbol"]);
}

#[test]
fn the_first_listed_symbol_family_is_loaded() {
    let mut system = FontLibrary::new();
    system.add_font_data(checkmark_font("Noto Sans Symbols"));
    system.add_font_data(checkmark_font("DejaVu Sans"));
    let mut engine = FontEngine::new();
    let assigned = assign_fonts(
        &mut engine,
        &names(["", "", "", ""]),
        &FontLibrary::new(),
        Some(&system),
    );
    // DejaVu Sans stands in for the primary font and already has it.
    assert_eq!(engine.font_name(0), Some("DejaVu Sans"));
    assert_eq!(symbol_assignments(&assigned), Vec::<&str>::new());

    let mut system = FontLibrary::new();
    system.add_font_data(checkmark_font("Noto Sans Symbols"));
    system.add_font_data(checkmark_font("Noto Sans Symbols 2"));
    let mut engine = FontEngine::new();
    let assigned = assign_fonts(
        &mut engine,
        &names(["", "", "", ""]),
        &FontLibrary::new(),
        Some(&system),
    );
    assert_eq!(symbol_assignments(&assigned), ["Noto Sans Symbols 2"]);
}

#[test]
fn no_symbol_font_is_loaded_when_a_font_already_has_the_checkmark() {
    let mut system = FontLibrary::new();
    system.add_font_data(checkmark_font("Segoe UI Symbol"));
    let mut game = FontLibrary::new();
    game.add_font_data(checkmark_font("Own"));
    let mut engine = FontEngine::new();
    let assigned = assign_fonts(
        &mut engine,
        &names(["Own", "", "", ""]),
        &game,
        Some(&system),
    );
    assert_eq!(symbol_assignments(&assigned), Vec::<&str>::new());
    assert!(engine.covers('✔'));
}

#[test]
fn a_symbol_font_is_still_loaded_when_the_font_lacks_the_sparkle() {
    let mut system = FontLibrary::new();
    system.add_font_data(checkmark_font("Segoe UI Symbol"));
    let mut game = FontLibrary::new();
    game.add_font_data(checkmark_only_font("Own"));
    let mut engine = FontEngine::new();
    let assigned = assign_fonts(
        &mut engine,
        &names(["Own", "", "", ""]),
        &game,
        Some(&system),
    );
    assert_eq!(symbol_assignments(&assigned), vec!["Segoe UI Symbol"]);
    assert!(engine.covers('✨'));
}

#[test]
fn windows_font_folders_are_probed_on_unix_hosts() {
    // WSL mounts the C: drive at /mnt/c, MSYS-style layouts at /c.
    assert_eq!(
        HOST_WINDOWS_FONT_DIRS,
        ["/mnt/c/Windows/Fonts", "/c/Windows/Fonts"]
    );
}

#[test]
fn the_primary_weight_is_what_gdi_matches_for_lf_weight_500() {
    // SysVar 125 = 5 is `lfWeight` 500: 100 from both Segoe UI's Regular and
    // Semibold (the lighter wins the tie), 100 from Meiryo's Regular and 200
    // from its Bold.
    let system = FontLibrary::system();
    let same = |a: &FontFace, b: &FontFace| (&a.bytes, a.index) == (&b.bytes, b.index);
    for family in ["Meiryo", "Segoe UI"] {
        if let (Some(regular), Some(weighted)) = (
            system.find(family),
            system.find_with_weight(family, DEFAULT_UI_FONT_WEIGHT),
        ) {
            assert!(same(&regular, &weighted), "{family} stays Regular");
        }
    }
}

#[test]
fn an_unadorned_family_prefers_regular_over_semibold_on_a_tie() {
    let segoe = weighted_library(&[("Segoe UI", &[400, 600, 700])]);
    let face = find_slot_face(0, "Segoe UI", &FontLibrary::new(), &[&segoe]).unwrap();
    assert_eq!(face.weight, 400);
    let face = segoe
        .find_with_weight("Segoe UI", DEFAULT_UI_FONT_WEIGHT)
        .unwrap();
    assert_eq!(face.weight, 400);
}

#[test]
fn an_unknown_family_probes_yu_gothic_ui_before_ms_gothic() {
    let both = library(&["MS Gothic", "Yu Gothic UI"]);
    let face = find_slot_face(1, "No Such Family", &FontLibrary::new(), &[&both]).unwrap();
    assert_eq!(face.family, "Yu Gothic UI");
    let only_ms = library(&["MS Gothic"]);
    let face = find_slot_face(1, "No Such Family", &FontLibrary::new(), &[&only_ms]).unwrap();
    assert_eq!(face.family, "MS Gothic");
}

#[test]
#[cfg(target_os = "windows")]
fn the_japanese_fallback_is_loaded_in_the_regular_weight() {
    // GDI font linking of Segoe UI points to the Regular faces; the Semibold
    // of a UI face is wider and overflows CE 143's 584 px lines.
    let system = FontLibrary::system();
    let mut engine = FontEngine::new();
    let assigned = assign_fonts(
        &mut engine,
        &names(["Segoe UI", "", "", ""]),
        &FontLibrary::new(),
        Some(&system),
    );
    let Some(family) = assigned
        .iter()
        .find(|a| a.slot.is_none() && JAPANESE_FALLBACKS.contains(&a.family.as_str()))
        .map(|a| a.family.clone())
    else {
        return; // no Windows fonts on this host
    };
    let (Some(regular), Some(semibold)) = (
        system.find(&family),
        system.find_with_weight(&family, DEFAULT_UI_FONT_WEIGHT),
    ) else {
        return;
    };
    if regular.bytes == semibold.bytes {
        return; // the host has no Semibold face
    }
    let line = "\u{3000}ユーザデータベースのタイプ「防具」が更新されていません。";
    let width = |face: &FontFace| {
        let mut engine = FontEngine::new();
        engine.load_font_face(0, &face.bytes, face.index).unwrap();
        engine.text_width(0, line, 24)
    };
    assert_eq!(engine.text_width(0, line, 24), width(&regular), "{family}");
    assert_ne!(width(&semibold), width(&regular), "{family}");
}

#[test]
fn the_ui_font_is_the_first_candidate_that_builds() {
    let dir = std::env::temp_dir().join(format!("easywolf-ui-font-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (absent, junk, good) = (
        dir.join("absent.ttf"),
        dir.join("junk.ttf"),
        dir.join("Roboto-Regular.ttf"),
    );
    std::fs::write(&junk, b"not a font").unwrap();
    std::fs::write(&good, synthetic_font("Roboto")).unwrap();
    let font = load_ui_font(&[absent.as_path(), junk.as_path(), good.as_path()])
        .expect("the third candidate builds");
    assert!(font.has_glyph('m'));
    assert!(load_ui_font(&[absent.as_path(), junk.as_path()]).is_none());
    assert!(load_ui_font(&[]).is_none());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_font_file_too_large_to_build_is_passed_over() {
    let dir = std::env::temp_dir().join(format!("easywolf-big-font-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (big, small) = (dir.join("big.ttf"), dir.join("small.ttf"));
    // A valid font followed by padding past the limit: still too large to build.
    let mut bytes = synthetic_font("Big");
    bytes.resize(usize::try_from(UI_FONT_MAX_BYTES).unwrap() + 1, 0);
    std::fs::write(&big, bytes).unwrap();
    std::fs::write(&small, synthetic_font("Small")).unwrap();
    assert!(load_ui_font(&[big.as_path()]).is_none());
    assert!(load_ui_font(&[big.as_path(), small.as_path()]).is_some());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_host_ui_font_is_read_once_and_shared() {
    let (first, second) = (FontLibrary::system_ui_font(), FontLibrary::system_ui_font());
    assert_eq!(first.is_some(), second.is_some());
    if let (Some(first), Some(second)) = (first, second) {
        assert!(Arc::ptr_eq(&first, &second));
    }
}

#[test]
fn fonts_are_loaded_from_extra_folders_that_exist() {
    let dir = std::env::temp_dir().join(format!("easywolf-fonts-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("meiryo.ttf"), synthetic_font("Meiryo")).unwrap();
    std::fs::write(dir.join("notes.txt"), b"not a font").unwrap();
    let missing = dir.join("absent");
    let mut library = FontLibrary::new();
    library.add_font_dirs(&[missing.as_path(), dir.as_path()]);
    assert_eq!(library.len(), 1);
    assert_eq!(library.find("Meiryo").unwrap().family, "Meiryo");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// `font` with its `name` table replaced by Windows (3, 1, 0x409) records of `names`.
fn with_names(font: &[u8], names: &[(u16, &str)]) -> Vec<u8> {
    let be16 = |n: usize| u16::try_from(n).unwrap().to_be_bytes();
    let mut strings = Vec::new();
    let mut records = Vec::new();
    for (id, text) in names {
        let utf16: Vec<u8> = text.encode_utf16().flat_map(u16::to_be_bytes).collect();
        for field in [3, 1, 0x409, usize::from(*id), utf16.len(), strings.len()] {
            records.extend(be16(field));
        }
        strings.extend(utf16);
    }
    let mut table = [
        0u16.to_be_bytes(),
        be16(names.len()),
        be16(6 + records.len()),
    ]
    .concat();
    table.extend(records);
    table.extend(strings);

    let count = usize::from(u16::from_be_bytes([font[4], font[5]]));
    let mut tables = Vec::new();
    for n in 0..count {
        let entry = &font[12 + n * 16..28 + n * 16];
        let offset = u32::from_be_bytes(entry[8..12].try_into().unwrap()) as usize;
        let length = u32::from_be_bytes(entry[12..16].try_into().unwrap()) as usize;
        let data = if &entry[..4] == b"name" {
            table.clone()
        } else {
            font[offset..offset + length].to_vec()
        };
        tables.push((entry[..4].to_vec(), data));
    }
    let mut out = font[..12].to_vec();
    let mut offset = 12 + count * 16;
    let mut body = Vec::new();
    for (tag, data) in &tables {
        out.extend(tag);
        out.extend(0u32.to_be_bytes());
        out.extend(u32::try_from(offset + body.len()).unwrap().to_be_bytes());
        out.extend(u32::try_from(data.len()).unwrap().to_be_bytes());
        body.extend(data);
        while body.len() % 4 != 0 {
            body.push(0);
        }
    }
    offset = out.len();
    assert_eq!(offset, 12 + count * 16);
    out.extend(body);
    out
}

#[test]
fn a_name_id_1_family_is_found_beside_the_typographic_family() {
    // GDI matches name ID 1 and 16, never the full name (4) or the PostScript name (6):
    // `fontdb` keeps only ID 16 when a font has both, so ID 1 is indexed on its own.
    let font = with_names(
        &synthetic_font("Example Sans"),
        &[
            (1, "Example Sans Light"),
            (4, "Example Sans Light Regular"),
            (6, "ExampleSans-Light"),
            (16, "Example Sans"),
            (17, "Light"),
        ],
    );
    let mut library = FontLibrary::new();
    library.add_font_data(font);
    assert_eq!(library.len(), 1);
    assert!(library.find("Example Sans Light").is_some());
    assert!(library.find("Example Sans").is_some());
    assert_eq!(library.find("Example Sans Light Regular"), None);
    assert_eq!(library.find("ExampleSans-Light"), None);
}

/// A game library whose `Complete` family draws every character a fallback is added for.
fn complete_game_library() -> FontLibrary {
    let mut library = FontLibrary::new();
    library.add_font_data(font_covering("Complete", &['あ', '✔', '✨', '한']));
    // The runtime's default font, which the key input box is drawn in.
    library.add_font_data(synthetic_font("MS UI Gothic"));
    library
}

/// A host library no test may read.
fn untouched_host() -> &'static FontLibrary {
    panic!("the host's fonts were read")
}

fn host_with_elsewhere() -> &'static FontLibrary {
    static HOST: OnceLock<FontLibrary> = OnceLock::new();
    HOST.get_or_init(|| library(&["Elsewhere"]))
}

#[test]
fn the_host_library_is_not_read_while_the_games_fonts_resolve_everything() {
    let mut engine = FontEngine::new();
    let assigned = super::assign_fonts_on_demand(
        &mut engine,
        &names(["Complete", "Complete", "", ""]),
        &complete_game_library(),
        Some(untouched_host),
        &before_empty_sub_fonts_fill(),
    );
    assert_eq!(assigned.len(), 2);
}

#[test]
fn a_family_the_game_lacks_is_read_from_the_host() {
    let mut engine = FontEngine::new();
    assign_fonts_on_demand(
        &mut engine,
        &names(["Complete", "Elsewhere", "", ""]),
        &complete_game_library(),
        Some(host_with_elsewhere),
    );
    assert_eq!(engine.font_name(1), Some("Elsewhere"));
}

/// A folder of font files kept for the whole test run: a completion reads them when a
/// lookup reaches them, after the probe.
fn font_folder(name: &str, fonts: &[(&str, Vec<u8>)]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("easywolf-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for (file, bytes) in fonts {
        let path = dir.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }
    dir
}

/// Host font files no test may probe.
fn untouched_files() -> &'static HostFontFiles {
    panic!("the host's font files were probed")
}

/// The host's font files beyond a quick index holding only "Quick": "Rare", "Other", and a
/// light face of a family the fallback tables name.
fn rare_files() -> &'static HostFontFiles {
    static FILES: OnceLock<HostFontFiles> = OnceLock::new();
    FILES.get_or_init(|| {
        let dir = font_folder(
            "rare-fonts",
            &[
                ("rare.ttf", synthetic_font("Rare")),
                ("other.otf", synthetic_font("Other")),
                ("segoeuil.ttf", weighted_font("Segoe UI", 300)),
            ],
        );
        HostFontFiles::probe(&[dir])
    })
}

fn partial(families: &[&str], rest: HostFiles) -> FontLibrary {
    FontLibrary {
        rest: Some(rest),
        ..library(families)
    }
}

#[test]
fn a_partial_host_index_is_completed_only_for_a_family_it_and_the_game_lack() {
    let quick = partial(&["Quick"], untouched_files);
    let game = library(&["Bundled"]);
    let mut engine = FontEngine::new();
    assign_fonts(
        &mut engine,
        &names(["Quick", "Bundled", "", " "]),
        &game,
        Some(&quick),
    );
    assert_eq!(engine.font_name(0), Some("Quick"));
    let face = primary_face("Quick", &game, Some(&quick), DEFAULT_UI_FONT_WEIGHT);
    assert_eq!(face.map(|f| f.family), Some("Quick".to_owned()));

    let quick = partial(&["Quick"], rare_files);
    let mut engine = FontEngine::new();
    assign_fonts(
        &mut engine,
        &names(["Quick", "Rare", "", ""]),
        &game,
        Some(&quick),
    );
    assert_eq!(engine.font_name(1), Some("Rare"));
    let face = primary_face("Rare", &game, Some(&quick), DEFAULT_UI_FONT_WEIGHT);
    assert_eq!(face.map(|f| f.family), Some("Rare".to_owned()));
}

#[test]
fn a_completion_adds_only_the_files_of_the_families_a_lookup_can_ask_for() {
    let quick = partial(&["Quick"], rare_files);
    let completed = quick.completed_for(&["Quick", "Rare"], &FontLibrary::new());
    let Cow::Owned(completed) = completed else {
        panic!("a family the quick index lacks is installed");
    };
    // "Rare" for the slot, and the light Segoe UI face a stand-in lookup can reach; never
    // "Other", which no lookup names.
    assert_eq!(completed.len(), quick.len() + 2);
    assert!(completed.has_family("Rare"));
    assert!(completed.has_family("Segoe UI"));
    assert!(!completed.has_family("Other"));
    assert!(completed.rest.is_none());
}

/// Host font files beyond a quick index whose families no lookup names: unlike
/// [`rare_files`], no face of a stand-in or fallback family is left outside the index.
fn unrelated_files() -> &'static HostFontFiles {
    static FILES: OnceLock<HostFontFiles> = OnceLock::new();
    FILES.get_or_init(|| {
        let dir = font_folder(
            "unrelated-fonts",
            &[
                ("rare.ttf", synthetic_font("Rare")),
                ("other.otf", synthetic_font("Other")),
            ],
        );
        HostFontFiles::probe(&[dir])
    })
}

/// A quick index holding MS Gothic (the unknown-family stand-in), completed from
/// [`unrelated_files`].
fn quick_host_with_ms_gothic() -> &'static FontLibrary {
    static HOST: OnceLock<FontLibrary> = OnceLock::new();
    HOST.get_or_init(|| partial(&["Quick", "MS Gothic"], unrelated_files))
}

#[test]
fn a_family_installed_nowhere_takes_its_stand_in_without_reading_another_host_font() {
    let quick = quick_host_with_ms_gothic();
    assert!(
        matches!(
            quick.completed_for(&["Missing Font", ""], &FontLibrary::new()),
            Cow::Borrowed(_)
        ),
        "no host file holds a family the assignment asks for"
    );
    let mut engine = FontEngine::new();
    let assigned = super::assign_fonts_on_demand(
        &mut engine,
        &names(["Quick", "Missing Font", "", ""]),
        &FontLibrary::new(),
        Some(quick_host_with_ms_gothic),
        &before_empty_sub_fonts_fill(),
    );
    assert_eq!(engine.font_name(0), Some("Quick"));
    assert_eq!(engine.font_name(1), Some("MS Gothic"));
    assert_eq!(assigned.len(), 2);
}

#[test]
fn the_probe_lists_font_files_by_the_families_of_their_name_tables() {
    let named = with_names(
        &synthetic_font("Example Sans"),
        &[
            (1, "Example Sans Light"),
            (4, "Example Sans Light Regular"),
            (16, "Example Sans"),
        ],
    );
    let dir = font_folder(
        "probed-fonts",
        &[
            ("light.ttf", named),
            ("nested/deep.TTF", synthetic_font("Deep")),
            ("notes.txt", b"not a font".to_vec()),
            ("broken.ttf", b"no".to_vec()),
        ],
    );
    let files = HostFontFiles::probe(std::slice::from_ref(&dir));
    std::fs::remove_dir_all(&dir).unwrap();
    // A file too short for a font header is not listed; the text file is not opened.
    assert_eq!(files.len(), 2);
    let of = |family: &str| -> Vec<String> {
        let wanted = HashSet::from([family_key(family)]);
        files
            .files_of(&wanted)
            .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
            .collect()
    };
    assert_eq!(of("Example Sans Light"), ["light.ttf"]);
    assert_eq!(of("Example Sans"), ["light.ttf"]);
    assert_eq!(of("Example Sans Light Regular"), ["light.ttf"]);
    assert_eq!(of("Deep"), ["deep.TTF"]);
}

#[test]
fn the_quick_index_reads_the_known_files_of_a_font_folder() {
    let dir = std::env::temp_dir().join(format!("easywolf-quick-fonts-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    assert!(FontLibrary::quick_index(&dir, untouched_files).is_none());
    std::fs::write(dir.join("arial.ttf"), synthetic_font("Arial")).unwrap();
    std::fs::write(dir.join("unlisted.ttf"), synthetic_font("Unlisted")).unwrap();
    let quick = FontLibrary::quick_index(&dir, untouched_files);
    std::fs::remove_dir_all(&dir).unwrap();
    let quick = quick.expect("a known file is there");
    assert!(quick.has_family("arial"));
    assert!(
        !quick.has_family("Unlisted"),
        "only the known files are read"
    );
    assert!(quick.rest.is_some());
}

/// A host with a primary font, a symbol font and a Hangul font.
fn host_with_symbol_and_hangul() -> FontLibrary {
    let mut system = library(&["Segoe UI"]);
    system.add_font_data(checkmark_font("Segoe UI Symbol"));
    system.add_font_data(font_covering("Malgun Gothic", &['한']));
    system
}

#[test]
fn symbol_and_hangul_fallbacks_are_read_at_the_first_glyph_that_needs_them() {
    let system = host_with_symbol_and_hangul();
    let mut engine = FontEngine::new();
    let assigned = assign_fonts(
        &mut engine,
        &names(["Segoe UI", "", "", ""]),
        &FontLibrary::new(),
        Some(&system),
    );
    assert_eq!(
        symbol_assignments(&assigned),
        ["Segoe UI Symbol", "Malgun Gothic"]
    );
    assert_eq!(
        engine.pending_fallbacks(),
        2,
        "nothing is read at assignment"
    );
    assert!(!engine.covers_held('✔'));
    assert!(engine.covers('✔'));
    assert_eq!(
        engine.pending_fallbacks(),
        1,
        "the checkmark read the symbol font only"
    );
    assert!(engine.covers('한'));
    assert_eq!(engine.pending_fallbacks(), 0);
}

#[test]
fn a_second_assignment_leaves_an_unread_fallback_unread() {
    let system = host_with_symbol_and_hangul();
    let mut engine = FontEngine::new();
    for _ in 0..2 {
        assign_fonts(
            &mut engine,
            &names(["Segoe UI", "", "", ""]),
            &FontLibrary::new(),
            Some(&system),
        );
        assert_eq!(engine.pending_fallbacks(), 2);
    }
    assert!(engine.covers('✨'));
}

#[test]
fn a_host_fallback_font_file_is_not_read_before_a_glyph_needs_it() {
    let dir = font_folder(
        "deferred-symbol",
        &[("seguisym.ttf", checkmark_font("Segoe UI Symbol"))],
    );
    let mut system = library(&["Segoe UI"]);
    system.add_font_dirs(&[&dir]);
    let assign = || {
        let mut engine = FontEngine::new();
        let assigned = assign_fonts(
            &mut engine,
            &names(["Segoe UI", "", "", ""]),
            &FontLibrary::new(),
            Some(&system),
        );
        assert_eq!(symbol_assignments(&assigned), ["Segoe UI Symbol"]);
        engine
    };
    let (read_early, read_late) = (assign(), assign());
    assert!(read_early.covers('✔'));
    // The file is gone before the other engine's first checkmark: it held none of its bytes.
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(!read_late.covers('✔'));
    assert_eq!(read_late.pending_fallbacks(), 0);
}

#[test]
fn the_font_prewarm_thread_starts_once_and_does_its_work_off_the_caller() {
    use std::sync::atomic::AtomicBool;
    use std::sync::mpsc::channel;
    let started = AtomicBool::new(false);
    let (done, finished) = channel();
    let caller = std::thread::current().id();
    let first = done.clone();
    assert!(start_once(&started, "prewarm-test", move || {
        first.send(std::thread::current().id()).unwrap();
    }));
    let worker = finished
        .recv_timeout(std::time::Duration::from_secs(10))
        .expect("the work runs");
    assert_ne!(worker, caller, "the work runs on its own thread");
    // A second call starts nothing: the indexes are built once per process.
    assert!(!start_once(&started, "prewarm-test", move || {
        done.send(std::thread::current().id()).unwrap();
    }));
    assert!(
        finished
            .recv_timeout(std::time::Duration::from_millis(50))
            .is_err()
    );
}

/// The family an unknown named sub-font takes in a game of `compat`.
fn unknown_font_family(compat: &CompatProfile) -> String {
    let both = library(&["Yu Gothic UI", "MS Gothic"]);
    super::find_slot_face(1, "NoSuchFont", &FontLibrary::new(), &[&both], compat)
        .unwrap()
        .family
}

#[test]
fn unknown_named_font_takes_ms_gothic_before_ver_3() {
    assert_eq!(unknown_font_family(&CompatProfile::v224()), "MS Gothic");
}

#[test]
fn unknown_named_font_takes_ms_gothic_in_data_of_3_27() {
    let compat = CompatProfile::from_adjusted_version(327, V230_GAME_DAT_FOOTER);
    assert_eq!(unknown_font_family(&compat), "MS Gothic");
}

#[test]
fn unknown_named_font_takes_the_ui_probe_from_ver_3_34() {
    let compat = CompatProfile::from_adjusted_version(334, V230_GAME_DAT_FOOTER);
    assert_eq!(unknown_font_family(&compat), "Yu Gothic UI");
}

/// `Probe Serif` and its bold italic face, whose full name says so.
fn probe_serif() -> [Vec<u8>; 2] {
    let face = |full: &str, weight: u16, italic: u8| {
        let mut os2 = vec![0u8; 78];
        os2[4..6].copy_from_slice(&weight.to_be_bytes());
        os2[63] = italic;
        synthetic_font_named_with_tables("Probe Serif", full, "ProbeSerif", vec![(*b"OS/2", os2)])
    };
    [
        face("Probe Serif", 400, 0),
        face("Probe Serif Bold Italic", 700, 1),
    ]
}

#[test]
fn installed_font_is_found_by_its_full_name() {
    let mut host = FontLibrary::new();
    for bytes in probe_serif() {
        host.add_font_data(bytes);
    }
    let face = find_slot_face(1, "Probe Serif Bold Italic", &FontLibrary::new(), &[&host]).unwrap();
    assert_eq!((face.family.as_str(), face.weight), ("Probe Serif", 700));
}

/// Host font files holding the faces of [`probe_serif`] under names that do not say them.
fn probe_serif_files() -> &'static HostFontFiles {
    static FILES: OnceLock<HostFontFiles> = OnceLock::new();
    FILES.get_or_init(|| {
        let [regular, bold_italic] = probe_serif();
        let dir = font_folder(
            "full-name-fonts",
            &[("p.ttf", regular), ("pz.ttf", bold_italic)],
        );
        HostFontFiles::probe(&[dir])
    })
}

#[test]
fn the_quick_index_is_completed_by_full_name() {
    let quick = partial(&["Quick"], probe_serif_files);
    let completed = quick.completed_for(&["Probe Serif Bold Italic"], &FontLibrary::new());
    let face = find_slot_face(
        1,
        "Probe Serif Bold Italic",
        &FontLibrary::new(),
        &[&completed],
    )
    .unwrap();
    assert_eq!((face.family.as_str(), face.weight), ("Probe Serif", 700));
}

#[test]
fn font_thickness_six_keeps_the_regular_face_of_a_family_with_bold() {
    let game = weighted_library(&[("Family", &[400, 700])]);
    let mut engine = FontEngine::new();
    assign_fonts(&mut engine, &names(["Family", "", "", ""]), &game, None);
    engine.set_thickness_variable(6);
    let face = primary_face("Family", &game, None, DEFAULT_UI_FONT_WEIGHT).unwrap();
    assert_eq!(face.weight, 400);
}

#[test]
fn an_unnamed_primary_font_takes_ms_ui_gothic_over_the_japanese_fallbacks() {
    let host = library(&[
        "Meiryo",
        "Yu Gothic",
        "MS Gothic",
        "Meiryo UI",
        "MS UI Gothic",
    ]);
    let face = find_slot_face(0, "", &FontLibrary::new(), &[&host]).unwrap();
    assert_eq!(face.family, "MS UI Gothic");
    let face = primary_face("", &FontLibrary::new(), Some(&host), DEFAULT_UI_FONT_WEIGHT).unwrap();
    assert_eq!(face.family, "MS UI Gothic");
    for (held, taken) in [
        (&["Yu Gothic", "MS Gothic", "Meiryo UI"][..], "Meiryo UI"),
        (&["Yu Gothic", "MS Gothic"][..], "MS Gothic"),
        (&["Yu Gothic"][..], "Yu Gothic"),
    ] {
        let face = find_slot_face(0, "", &FontLibrary::new(), &[&library(held)]).unwrap();
        assert_eq!(face.family, taken);
    }
}

#[test]
fn the_default_font_is_the_runtimes_pick_whatever_slot_zero_names() {
    let glyph = |advance| {
        [TestGlyph {
            c: 'a',
            advance,
            bottom: 0,
        }]
    };
    let mut game = FontLibrary::new();
    game.add_font_data(synthetic_font_with("Wide", &glyph(1000), 800));
    game.add_font_data(synthetic_font_with("MS UI Gothic", &glyph(500), 800));
    let names = [
        "Wide".to_string(),
        String::new(),
        String::new(),
        String::new(),
    ];
    let mut engine = FontEngine::new();
    assign_fonts(&mut engine, &names, &game, None);
    let (slot_zero, default) = (
        engine.advance(0, 'a', 16),
        engine.advance(engine.default_ui_slot(), 'a', 16),
    );
    assert_eq!((slot_zero, default), (16, 8));
    // Without the face, the key input box keeps the primary font.
    let mut engine = FontEngine::new();
    let mut game = FontLibrary::new();
    game.add_font_data(synthetic_font_with("Wide", &glyph(1000), 800));
    assign_fonts(&mut engine, &names, &game, None);
    assert_eq!(engine.default_ui_slot(), 0);
}

/// The profile of a game whose executable is before the runtime gives an unnamed sub-font the UI
/// font.
fn before_empty_sub_fonts_fill() -> CompatProfile {
    CompatProfile::latest()
}

/// The profile of a game whose 3.273 executable fills an unnamed sub-font in, with the data
/// language `language`.
fn filling_compat(language: u8) -> CompatProfile {
    CompatProfile::latest()
        .with_executable(Some(wolf_parsers::ExeVersion {
            major: 3,
            minor: 273,
        }))
        .with_font_language(language)
}

/// The family an unnamed sub-font takes in `slot 2` of a game of `compat`, with `installed`.
fn empty_slot_family(compat: &CompatProfile, installed: &[&str]) -> Option<String> {
    let system = library(installed);
    super::find_slot_face(2, "", &FontLibrary::new(), &[&system], compat).map(|face| face.family)
}

#[test]
fn an_empty_sub_font_slot_takes_the_default_ui_font_not_slot_zero() {
    let installed = ["Microsoft JhengHei", "Segoe UI", "Tahoma"];
    let western = filling_compat(6);
    assert_eq!(
        empty_slot_family(&western, &installed).as_deref(),
        Some("Segoe UI")
    );
    // The named slot keeps its own face.
    let system = library(&installed);
    let named = super::find_slot_face(
        0,
        "Microsoft JhengHei",
        &FontLibrary::new(),
        &[&system],
        &western,
    );
    assert_eq!(
        named.map(|face| face.family).as_deref(),
        Some("Microsoft JhengHei")
    );
}

#[test]
fn the_default_ui_font_follows_the_data_language() {
    let installed = [
        "Yu Gothic UI",
        "Meiryo",
        "Tahoma",
        "Segoe UI",
        "Malgun Gothic",
    ];
    let family = |language| empty_slot_family(&filling_compat(language), &installed);
    assert_eq!(family(0).as_deref(), Some("Yu Gothic UI"));
    assert_eq!(family(1).as_deref(), Some("Yu Gothic UI"));
    assert_eq!(family(2).as_deref(), Some("Malgun Gothic"));
    assert_eq!(family(5).as_deref(), Some("Tahoma"));
    assert_eq!(family(6).as_deref(), Some("Segoe UI"));
    assert_eq!(family(7).as_deref(), Some("Segoe UI"));
    // A table's later families stand in for an earlier one that is not installed.
    assert_eq!(
        empty_slot_family(&filling_compat(1), &["Meiryo"]).as_deref(),
        Some("Meiryo")
    );
    // A language without a table fills nothing.
    assert_eq!(family(42), None);
}

#[test]
fn an_empty_sub_font_slot_stays_unassigned_before_the_runtime_fills_it() {
    let compat = before_empty_sub_fonts_fill();
    assert!(!compat.empty_sub_font_default);
    assert_eq!(empty_slot_family(&compat, &["Segoe UI", "Meiryo"]), None);
}

/// The profile of a game executable of `version` on a host of `locale`.
fn pre_v220_on(locale: wolf_core::HostLocale) -> CompatProfile {
    CompatProfile::latest()
        .with_executable(Some(wolf_parsers::ExeVersion::PRE_V220_GAME))
        .with_host_locale(locale)
}

#[test]
fn a_shift_jis_face_name_draws_courier_new_on_an_english_host_only() {
    let host = library(&["Courier New", "MS Gothic", "Meiryo", "JK Gothic M Medium"]);
    let face = |name: &str, compat: &CompatProfile| {
        super::find_slot_face(0, name, &FontLibrary::new(), &[&host], compat)
            .unwrap()
            .family
    };
    let english = pre_v220_on(wolf_core::HostLocale::English);
    let japanese = pre_v220_on(wolf_core::HostLocale::Japanese);
    // English host: a name the code page cannot read draws the fixed-pitch face.
    assert_eq!(face("メイリオ", &english), "Courier New");
    // The legacy Japanese faces are still found: their files carry the mojibake spelling.
    assert_eq!(face("ＭＳ ゴシック", &english), "MS Gothic");
    // An ASCII name is looked up as it is.
    assert_eq!(face("MS Gothic", &english), "MS Gothic");
    assert_eq!(face("JK Gothic M Medium", &english), "JK Gothic M Medium");
    // Japanese host: the name is read, today's behaviour.
    assert_eq!(face("ＭＳ ゴシック", &japanese), "MS Gothic");
    assert_eq!(face("メイリオ", &japanese), "Meiryo");
    // From v2.20 the build asks with a wide-character name: no mapping, on either host.
    let later = CompatProfile::latest().with_host_locale(wolf_core::HostLocale::English);
    assert_eq!(face("ＭＳ ゴシック", &later), "MS Gothic");
    // A host without Courier New keeps the lookup it has.
    let without = library(&["MS Gothic"]);
    let found = super::find_slot_face(
        0,
        "ＭＳ ゴシック",
        &FontLibrary::new(),
        &[&without],
        &english,
    );
    assert_eq!(found.unwrap().family, "MS Gothic");
}

#[test]
fn a_slot_drawn_in_the_ansi_fallback_reads_its_text_as_the_code_page() {
    let host = library(&["Courier New", "MS Gothic", "Meiryo", "JK Gothic M Medium"]);
    let slots = |compat: &CompatProfile| {
        let mut engine = FontEngine::new();
        let asked = names([
            "メイリオ",
            "ＭＳ ゴシック",
            "JK Gothic M Medium",
            "MS Gothic",
        ]);
        super::assign_fonts(
            &mut engine,
            &asked,
            &FontLibrary::new(),
            Some(&host),
            compat,
        );
        [0, 1, 2, 3].map(|slot| engine.slot_reads_code_page(slot))
    };
    // The English host reads the Shift-JIS bytes of the name as no face: the fallback face
    // draws the text in the code page. The legacy faces keep their Shift-JIS charset.
    assert_eq!(
        slots(&pre_v220_on(wolf_core::HostLocale::English)),
        [true, false, false, false]
    );
    // The Japanese host, and a build from v2.20, read Shift-JIS.
    assert_eq!(
        slots(&pre_v220_on(wolf_core::HostLocale::Japanese)),
        [false; 4]
    );
    let later = CompatProfile::latest().with_host_locale(wolf_core::HostLocale::English);
    assert_eq!(slots(&later), [false; 4]);
}

#[test]
fn the_host_library_is_completed_with_courier_new_only_where_a_name_will_draw_it() {
    let english = pre_v220_on(wolf_core::HostLocale::English);
    let japanese = pre_v220_on(wolf_core::HostLocale::Japanese);
    assert_eq!(
        completion_names(&["ＭＳ ゴシック", ""], &english),
        ["ＭＳ ゴシック", "", "Courier New"]
    );
    assert_eq!(
        completion_names(&["ＭＳ ゴシック"], &japanese),
        ["ＭＳ ゴシック"]
    );
    assert_eq!(completion_names(&["MS Gothic"], &english), ["MS Gothic"]);
}

#[test]
fn a_missing_named_face_draws_courier_new_in_a_v3_game_on_an_english_host_only() {
    let host = library(&["Courier New", "MS Gothic", "Yu Gothic UI"]);
    let face = |name: &str, locale| {
        let compat = CompatProfile::latest()
            .with_executable(Some(wolf_parsers::ExeVersion {
                major: 3,
                minor: 270,
            }))
            .with_host_locale(locale);
        super::find_slot_face(0, name, &FontLibrary::new(), &[&host], &compat)
            .unwrap()
            .family
    };
    assert_eq!(
        face("Meiryo", wolf_core::HostLocale::English),
        "Courier New"
    );
    assert_eq!(
        face("Meiryo", wolf_core::HostLocale::Japanese),
        "Yu Gothic UI"
    );
    // An installed face is untouched on both.
    for locale in [
        wolf_core::HostLocale::English,
        wolf_core::HostLocale::Japanese,
    ] {
        assert_eq!(face("MS Gothic", locale), "MS Gothic");
    }
}

#[test]
fn a_missing_mincho_takes_the_serif_windows_substitutes_for_it() {
    let system = library(&["MingLiU-ExtB", "PMingLiU-ExtB", "SimSun", "MS Gothic"]);
    let face = |name| {
        find_slot_face(2, name, &FontLibrary::new(), &[&system])
            .unwrap()
            .family
    };
    assert_eq!(face("ＭＳ 明朝"), "MingLiU-ExtB");
    assert_eq!(face("ＭＳ Ｐ明朝"), "PMingLiU-ExtB");
    assert_eq!(face("MS PMincho"), "PMingLiU-ExtB");
    // Without them SimSun serves; the face itself wins where it is installed.
    let simsun = library(&["SimSun", "MS Gothic"]);
    let found = find_slot_face(2, "ＭＳ Ｐ明朝", &FontLibrary::new(), &[&simsun]).unwrap();
    assert_eq!(found.family, "SimSun");
    let own = library(&["MS PMincho", "PMingLiU-ExtB"]);
    let found = find_slot_face(2, "ＭＳ Ｐ明朝", &FontLibrary::new(), &[&own]).unwrap();
    assert_eq!(found.family, "MS PMincho");
}

/// [`super::assign_fonts`] for the latest data, as on Linux, macOS and the web.
fn assign_fonts_standing_in(
    engine: &mut FontEngine,
    names: &[String; FONT_SLOTS],
    system: Option<&FontLibrary>,
) -> Vec<FontAssignment> {
    let game = FontLibrary::new();
    assign_with_stand_in(engine, names, &game, system, Some(SEGOE_UI_STAND_IN))
}

#[test]
fn an_installed_segoe_ui_wins_over_the_stand_in() {
    let system = library(&["Segoe UI", "Liberation Sans"]);
    let mut engine = FontEngine::new();

    let assigned =
        assign_fonts_standing_in(&mut engine, &names(["Segoe UI", "", "", ""]), Some(&system));

    assert_eq!(engine.font_name(0), Some("Segoe UI"));
    assert_eq!(assigned[0].family, "Segoe UI");
    assert!(!engine.holds_stand_in(0));
}

#[test]
fn the_stand_in_draws_for_an_absent_segoe_ui_and_leaves_the_rest_to_the_usual_font() {
    // A Japanese letter and a Greek one, which Selawik lacks, beside Latin, which it has.
    let mut system = FontLibrary::new();
    system.add_font_data(font_covering("Liberation Sans", &['あ', 'Ω', 'e']));
    let mut engine = FontEngine::new();

    let assigned =
        assign_fonts_standing_in(&mut engine, &names(["Segoe UI", "", "", ""]), Some(&system));

    assert_eq!(assigned[0].family, SEGOE_UI_STAND_IN_FAMILY);
    assert_eq!(engine.font_name(0), Some(SEGOE_UI_STAND_IN_FAMILY));
    assert_eq!(
        engine.drawing_font(0, 'e').map(|(_, name)| name),
        engine.drawing_font(0, 'z').map(|(_, name)| name),
        "Latin is the stand-in's, even what the usual font has"
    );
    for c in ['あ', 'Ω'] {
        assert_eq!(
            engine.drawing_font(0, c).map(|(_, name)| name),
            Some("Liberation Sans"),
            "{c}"
        );
    }
}

#[test]
fn the_stand_in_is_only_for_segoe_ui_in_its_one_style() {
    let system = weighted_library(&[("Liberation Sans", &[400, 700])]);
    for name in [
        "Segoe UI Bold",
        "Segoe UI Semibold",
        "Segoe UI Italic",
        "Segoe UI Symbol",
        "Arial",
        "",
    ] {
        let mut engine = FontEngine::new();
        assign_fonts_standing_in(&mut engine, &names([name, "", "", ""]), Some(&system));
        assert!(!engine.holds_stand_in(0), "{name}");
    }
    for name in ["segoe ui", "Segoe UI Regular"] {
        let mut engine = FontEngine::new();
        assign_fonts_standing_in(&mut engine, &names([name, "", "", ""]), Some(&system));
        assert!(engine.holds_stand_in(0), "{name}");
    }
}

#[test]
fn a_font_given_later_goes_beneath_a_bare_stand_in_and_stays_through_a_new_assignment() {
    let asked = names(["Segoe UI", "", "", ""]);
    let mut engine = FontEngine::new();
    assign_fonts_standing_in(&mut engine, &asked, None);
    assert!(engine.stand_in_is_bare(0));

    engine
        .load_given_font(0, &font_covering("Noto Sans JP", &['あ']))
        .unwrap();
    assign_fonts_standing_in(&mut engine, &asked, None);

    assert!(!engine.stand_in_is_bare(0));
    assert_eq!(engine.font_name(0), Some(SEGOE_UI_STAND_IN_FAMILY));
    assert_eq!(
        engine.drawing_font(0, 'あ').map(|(_, name)| name),
        Some("Noto Sans JP")
    );

    engine.unload_font(0);
    assert!(!engine.has_font(0));
    assert_eq!(engine.drawing_font(0, 'あ'), None);
}

#[test]
fn only_linux_macos_and_the_web_have_a_stand_in() {
    assert_eq!(
        segoe_ui_stand_in().is_some(),
        !cfg!(any(windows, target_os = "android"))
    );
}
