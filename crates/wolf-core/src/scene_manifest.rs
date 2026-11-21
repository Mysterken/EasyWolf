//! The files a map's events refer to, read from the map alone: where its
//! transfers lead and which character sheets, pictures and sounds its events
//! use. A host that streams a game fetches these before the player gets
//! there.
//!
//! The scan is static: it takes only what the commands spell out. A
//! destination, file or sound named through a variable, a database row or a
//! value code (`\cself[7]`) is not known until the event runs, and is left
//! out.

use std::collections::HashSet;

use wolf_parsers::{EventCommand, WolfMap};

use crate::audio::parse_audio_spec;
use crate::interpreter::{
    OPCODE_PICTURE, OPCODE_SOUND, OPCODE_TRANSFER, SOUND_PLAY, TRANSFER_TARGET_POSITION_LIST,
};
use crate::variables::VarRef;

/// Command 150 header bits 0..4: show.
const PICTURE_SHOW: i32 = 0;
/// Command 150 header bits 4..8 of a show: the file is `str_args[0]` (0), or
/// a window skin file is (3).
const PICTURE_FILE: i32 = 0;
const PICTURE_WINDOW_FILE: i32 = 3;
/// Command 140 header bits 0..4: preload the sound (play is [`SOUND_PLAY`]).
const SOUND_PRELOAD: i32 = 1;
/// Command 140 header bits 24..28: the sound is the file `str_args[0]`.
const SOUND_SOURCE_FILE: i32 = 2;

/// The files a map refers to, each once, in order of appearance.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SceneDependencies {
    /// Destination map IDs from Event Command 130 (Map Transfer).
    pub transfer_map_ids: Vec<u32>,
    /// Character sprite sheets referenced in event pages.
    pub character_sheets: Vec<String>,
    /// Picture filenames referenced in Command 150.
    pub pictures: Vec<String>,
    /// Audio files (BGM/SE) referenced in Command 140.
    pub audio_files: Vec<String>,
}

/// Keeps the first of each value pushed.
struct Distinct<T> {
    seen: HashSet<T>,
    values: Vec<T>,
}

impl<T: std::hash::Hash + Eq + Clone> Distinct<T> {
    fn new() -> Self {
        Self {
            seen: HashSet::new(),
            values: Vec::new(),
        }
    }

    fn push(&mut self, value: T) {
        if self.seen.insert(value.clone()) {
            self.values.push(value);
        }
    }
}

/// Whether `name` is spelled out: a name holding a value code reads
/// `\name[arg]`, so a `[` stands for one.
fn is_spelled_out(name: &str) -> bool {
    !name.is_empty() && !name.contains('[')
}

/// The map a command 130 transfers to, when its arguments spell it out: the
/// map is `int_args[3]` as a literal (not the current map, `-1`), and the
/// target is not a row of the system database's position list, which holds
/// the map instead.
fn transfer_destination(command: &EventCommand) -> Option<u32> {
    let [target, _, _, map, ..] = command.int_args[..] else {
        return None;
    };
    if target == TRANSFER_TARGET_POSITION_LIST {
        return None;
    }
    match VarRef::decode(map) {
        VarRef::Literal(id) => u32::try_from(id).ok(),
        _ => None,
    }
}

/// The picture file a command 150 shows, when it names one in `str_args[0]`.
fn shown_picture(command: &EventCommand) -> Option<&str> {
    let header = *command.int_args.first()?;
    let shows_file = header & 0x0F == PICTURE_SHOW
        && matches!((header >> 4) & 0x0F, PICTURE_FILE | PICTURE_WINDOW_FILE);
    let name = command.str_args.first()?.as_str();
    (shows_file && is_spelled_out(name)).then_some(name)
}

/// The file a command 140 plays or preloads, when it names one in
/// `str_args[0]` (the string's first line, as [`parse_audio_spec`] reads
/// it).
fn used_audio_file(command: &EventCommand) -> Option<String> {
    let header = *command.int_args.first()?;
    let uses_file = (header >> 24) & 0x0F == SOUND_SOURCE_FILE
        && matches!(header & 0x0F, SOUND_PLAY | SOUND_PRELOAD);
    let spec = command.str_args.first()?.as_str();
    if !uses_file || !is_spelled_out(spec) {
        return None;
    }
    let file = parse_audio_spec(spec)?.file;
    is_spelled_out(&file).then_some(file)
}

/// The dependencies found so far, each once.
struct Scan {
    maps: Distinct<u32>,
    sheets: Distinct<String>,
    pictures: Distinct<String>,
    audio: Distinct<String>,
}

impl Scan {
    fn new() -> Self {
        Self {
            maps: Distinct::new(),
            sheets: Distinct::new(),
            pictures: Distinct::new(),
            audio: Distinct::new(),
        }
    }

    fn command(&mut self, command: &EventCommand) {
        match command.command_type {
            OPCODE_TRANSFER => {
                if let Some(id) = transfer_destination(command) {
                    self.maps.push(id);
                }
            }
            OPCODE_PICTURE => {
                if let Some(file) = shown_picture(command) {
                    self.pictures.push(file.to_owned());
                }
            }
            OPCODE_SOUND => {
                if let Some(file) = used_audio_file(command) {
                    self.audio.push(file);
                }
            }
            _ => {}
        }
    }

    fn finish(self) -> SceneDependencies {
        SceneDependencies {
            transfer_map_ids: self.maps.values,
            character_sheets: self.sheets.values,
            pictures: self.pictures.values,
            audio_files: self.audio.values,
        }
    }
}

/// Statically scans a map's events and bytecode to extract all asset
/// dependencies.
pub fn extract_scene_dependencies(map: &WolfMap) -> SceneDependencies {
    let mut scan = Scan::new();
    for page in map.events.iter().flat_map(|event| &event.pages) {
        let sheet = page.graphic_name.as_str();
        // A page with a base tile id draws that tile, not the sheet.
        if page.graphic_tile_id < 0 && !sheet.is_empty() {
            scan.sheets.push(sheet.to_owned());
        }
        for command in &page.commands {
            scan.command(command);
        }
    }
    scan.finish()
}

/// The files one command list refers to (an event page about to run, a common event), found as
/// [`extract_scene_dependencies`] finds those of a map's pages; no character sheet, which is a
/// page's and not a command's.
pub fn extract_command_dependencies<'a>(
    commands: impl IntoIterator<Item = &'a EventCommand>,
) -> SceneDependencies {
    let mut scan = Scan::new();
    for command in commands {
        scan.command(command);
    }
    scan.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{command, map, test_event};
    use pretty_assertions::assert_eq;
    use wolf_parsers::{EventCommand, WolfString};

    fn with_str(opcode: u32, int_args: &[i32], text: &str) -> EventCommand {
        EventCommand {
            str_args: vec![WolfString::new(text)],
            ..command(opcode, int_args)
        }
    }

    #[test]
    fn a_command_list_is_scanned_as_a_page_of_a_map_is() {
        let commands = vec![
            with_str(150, &[0x0000, 1], "Picture/Fog.png"),
            with_str(140, &[0x0200_0010, 20], "BGS/rain.ogg"),
            with_str(150, &[0x0000, 2], "Picture/Fog.png"),
            with_str(150, &[0x0000, 6], "Picture/\\cself[7].png"),
        ];
        let listed = extract_command_dependencies(&commands);
        assert_eq!(
            listed,
            extract_scene_dependencies(&map_of(commands.clone()))
        );
        assert_eq!(listed.pictures, ["Picture/Fog.png"]);
        assert_eq!(listed.audio_files, ["BGS/rain.ogg"]);
    }

    fn map_of(commands: Vec<EventCommand>) -> wolf_parsers::WolfMap {
        let mut map = map(1, 1, &[&[0]]);
        map.events.push(test_event(1, 0, 0, 0, commands));
        map
    }

    #[test]
    fn a_map_without_events_depends_on_nothing() {
        assert_eq!(
            extract_scene_dependencies(&map(1, 1, &[&[0]])),
            SceneDependencies::default()
        );
    }

    #[test]
    fn transfers_name_their_literal_destination_maps_once() {
        let deps = extract_scene_dependencies(&map_of(vec![
            command(130, &[-1, 12, 24, 2, 16]),
            command(130, &[-1, 1, 1, 5, 0]),
            command(130, &[-1, 3, 3, 2, 0]),
            // The current map, a variable, a position-list row (its map is
            // in the system database), and a command cut short.
            command(130, &[-1, 1, 1, -1, 0]),
            command(130, &[-1, 1, 1, 2_000_000, 0]),
            command(130, &[-10001, 4, 0, 0, 1]),
            command(130, &[-1, 1, 1]),
        ]));
        assert_eq!(deps.transfer_map_ids, [2, 5]);
    }

    #[test]
    fn page_graphics_are_character_sheets_without_repeats() {
        let mut map = map(1, 1, &[&[0]]);
        let mut first = test_event(1, 0, 0, 0, Vec::new());
        first.pages[0].graphic_name = WolfString::new("CharaChip/Hero.png");
        let mut second_page = first.pages[0].clone();
        second_page.graphic_name = WolfString::new("CharaChip/Chicken.png");
        let mut tile_page = first.pages[0].clone();
        tile_page.graphic_name = WolfString::default();
        first.pages.extend([second_page, tile_page]);
        let mut other = test_event(2, 1, 0, 0, Vec::new());
        other.pages[0].graphic_name = WolfString::new("CharaChip/Hero.png");
        map.events.extend([first, other]);
        assert_eq!(
            extract_scene_dependencies(&map).character_sheets,
            ["CharaChip/Hero.png", "CharaChip/Chicken.png"]
        );
    }

    #[test]
    fn base_tile_pages_name_no_character_sheet() {
        let mut map = map(1, 1, &[&[0]]);
        let mut event = test_event(1, 0, 0, 0, Vec::new());
        event.pages[0].graphic_name = WolfString::new("MapChip/Base_Tileset.png");
        event.pages[0].graphic_tile_id = 366;
        let mut sheet_page = event.pages[0].clone();
        sheet_page.graphic_name = WolfString::new("CharaChip/Hero.png");
        sheet_page.graphic_tile_id = -1;
        event.pages.push(sheet_page);
        map.events.push(event);
        assert_eq!(
            extract_scene_dependencies(&map).character_sheets,
            ["CharaChip/Hero.png"]
        );
    }

    #[test]
    fn shown_picture_files_are_pictures() {
        let deps = extract_scene_dependencies(&map_of(vec![
            // Show a file (type 0) and a window skin (type 3).
            with_str(150, &[0x0000, 1], "Picture/Fog.png"),
            with_str(150, &[0x0030, 2], "Picture/Frame.png"),
            with_str(150, &[0x0000, 3], "Picture/Fog.png"),
            // Not shown from a literal file: a move, an erase, a file named
            // by a string variable, text, and a name with a value code.
            with_str(150, &[0x0001, 1], "Picture/Moved.png"),
            with_str(150, &[0x0002, 1], "Picture/Erased.png"),
            with_str(150, &[0x0010, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2_000_000], ""),
            with_str(150, &[0x0020, 5], "Picture/Text.png"),
            with_str(150, &[0x0000, 6], "Picture/\\cself[7].png"),
        ]));
        assert_eq!(deps.pictures, ["Picture/Fog.png", "Picture/Frame.png"]);
    }

    #[test]
    fn music_and_sound_files_are_audio_files() {
        let deps = extract_scene_dependencies(&map_of(vec![
            // BGS file, SE file with the file's own settings lines, and the
            // same file preloaded.
            with_str(140, &[0x0200_0010, 20], "BGS/rain.ogg"),
            with_str(140, &[0x0200_0020], "SE/Hit.ogg\r\n80\r\n100"),
            with_str(140, &[0x0200_0021], "SE/Hit.ogg"),
            // Freeing, a list row, a file with a value code, and no file.
            with_str(140, &[0x0200_0022], "SE/Freed.ogg"),
            with_str(140, &[0x0100_0020, 1, 3], ""),
            with_str(140, &[0x0200_0000], "BGM/\\cself[1].ogg"),
            with_str(140, &[0x0200_0000], ""),
        ]));
        assert_eq!(deps.audio_files, ["BGS/rain.ogg", "SE/Hit.ogg"]);
    }

    /// A map of the Sample Game's frozen `Data` folder (`fixtures`).
    fn sample_map(file: &str) -> Option<wolf_parsers::WolfMap> {
        let bytes = crate::fixtures::read(&format!("sample_ja/Data/MapData/{file}"))?;
        Some(wolf_parsers::WolfMap::from_bytes(&bytes).unwrap())
    }

    #[test]
    fn the_sample_games_town_leads_to_its_neighbours() {
        let Some(map) = sample_map("SampleMapA.mps") else {
            return;
        };
        let deps = extract_scene_dependencies(&map);
        // The way to `SampleMapB` (2) and to the dungeon (3).
        let mut maps = deps.transfer_map_ids.clone();
        maps.sort_unstable();
        assert_eq!(maps, [2, 3], "{deps:?}");
        assert!(!deps.character_sheets.is_empty());
        assert!(
            deps.character_sheets
                .iter()
                .all(|sheet| sheet.starts_with("CharaChip/")),
            "{deps:?}"
        );
    }
}
