//! The text-code expander on every message (101), choice (102) and text
//! picture (150) string of the WOLF RPG Editor Sample Game
//! (`.targets/wolf_game`, not checked in; skipped when absent).

use std::path::PathBuf;

use wolf_core::text_codes::expand;
use wolf_parsers::{EventCommand, WolfCommonEventData, WolfMap};

/// Codes that must never reach the screen.
const LEFTOVERS: [&str; 16] = [
    "\\f[", "\\c[", "\\E", "\\N", "\\cself[", "\\self[", "\\s[", "\\v[", "\\sys[", "\\cdb[",
    "\\space[", "\\ax[", "\\-[", "\\i[", "<C>", "<R>",
];

fn data_dir() -> Option<PathBuf> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.targets/wolf_game/Data");
    dir.is_dir().then_some(dir)
}

/// The display strings of `commands`: message and choice texts, and the
/// text of text pictures (show, type 2).
fn display_strings(commands: &[EventCommand]) -> Vec<String> {
    commands
        .iter()
        .filter(|c| match c.command_type {
            101 | 102 => true,
            150 => c
                .int_args
                .first()
                .is_some_and(|header| header & 0x0F == 0 && (header >> 4) & 0x0F == 2),
            _ => false,
        })
        .flat_map(|c| c.str_args.iter().map(|s| s.as_str().to_owned()))
        .collect()
}

#[test]
fn sample_game_strings_expand_without_leftover_codes() {
    let Some(dir) = data_dir() else {
        eprintln!("skipped: Sample Game not found");
        return;
    };
    let bytes = std::fs::read(dir.join("BasicData/CommonEvent.dat")).unwrap();
    let common = WolfCommonEventData::from_bytes(&bytes).unwrap();
    let mut strings: Vec<String> = common
        .events
        .iter()
        .flat_map(|e| display_strings(&e.commands))
        .collect();
    for map in ["TitleMap", "SampleMapA", "SampleMapB", "Dungeon"] {
        let bytes = std::fs::read(dir.join(format!("MapData/{map}.mps"))).unwrap();
        let map = WolfMap::from_bytes(&bytes).unwrap();
        for page in map.events.iter().flat_map(|e| &e.pages) {
            strings.extend(display_strings(&page.commands));
        }
    }
    assert!(strings.len() > 300, "{} strings", strings.len());
    // Every value resolves to "7"; real values come from the interpreter.
    let value = |_: &str, _: &str| Some("7".to_owned());
    for raw in &strings {
        // An escaped backslash (`\\i[31]` in "inserting \\i[31]Book") is
        // shown as written, on purpose.
        let unescaped = raw.replace("\\\\", "");
        let text = expand(&unescaped, value).plain();
        for code in LEFTOVERS {
            assert!(!text.contains(code), "{code} left in {text:?} from {raw:?}");
        }
    }
    // Spot checks: the credits, a nested font size, a battle label.
    let credits = strings.iter().find(|s| s.contains("THE END")).unwrap();
    assert!(expand(credits, value).plain().ends_with("THE END"));
    assert_eq!(
        expand("\\f[\\cself[18]]\\space[0]<C>\\cself[5]", value).plain(),
        "7"
    );
}
