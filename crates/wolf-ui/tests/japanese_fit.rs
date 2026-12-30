//! The Japanese words that sit in a place of a fixed width fit it, measured with the menu font at
//! the sizes the `.slint` files give them. A new fixed width, or a new option of a choice, is
//! listed here.

use skrifa::instance::{LocationRef, Size};
use skrifa::{FontRef, MetadataProvider};

const FACE: &[u8] = include_bytes!("../fonts/EasyWolfUI-Japanese-Regular.ttf");

/// The width a choice's options have across a card of a 360 dp wide phone held upright, the
/// narrowest there is.
const CHOICE_ROOM: f32 = 308.0;

fn width(text: &str, size: f32) -> f32 {
    let font = FontRef::new(FACE).expect("the menu font");
    let map = font.charmap();
    let metrics = font.glyph_metrics(Size::new(size), LocationRef::default());
    text.chars()
        .map(|c| {
            map.map(c)
                .and_then(|glyph| metrics.advance_width(glyph))
                .unwrap_or_else(|| panic!("the menu font lacks {c:?}"))
        })
        .sum()
}

fn japanese() -> wolf_text::Table {
    wolf_text::Table::parse(wolf_text::JAPANESE).expect("the Japanese table reads")
}

fn word<'a>(table: &'a wolf_text::Table, key: &'a str) -> &'a str {
    // A name that is not translated stands for itself.
    table.get(key).unwrap_or(key)
}

#[test]
fn buttons_of_a_fixed_width_hold_their_words() {
    // The button's width, less the room beside its words.
    let buttons: [(f32, &str); 16] = [
        (72.0, "settings-open"),
        (112.0, "settings-view-release"),
        (88.0, "settings-check"),
        (88.0, "settings-checking"),
        (88.0, "settings-change"),
        (72.0, "settings-use"),
        (88.0, "settings-export"),
        (96.0, "settings-customize"),
        (72.0, "settings-toggle"),
        (72.0, "settings-hold"),
        (84.0, "settings-cancel"),
        (84.0, "settings-bind"),
        (64.0, "settings-clear"),
        (96.0, "settings-plus-add-key"),
        (72.0, "settings-reset"),
        (56.0, "settings-hide"),
    ];
    let table = japanese();
    let tight: Vec<String> = buttons
        .iter()
        .filter(|&&(button, key)| width(word(&table, key), 13.0) > button - 12.0)
        .map(|&(button, key)| format!("{key}: {} in a button of {button}", word(&table, key)))
        .collect();
    assert!(tight.is_empty(), "{tight:#?}");
}

#[test]
fn the_language_picker_and_the_quick_bar_hold_their_words() {
    let table = japanese();
    // The picker of 128, less its chevron and the room beside it.
    assert!(width(word(&table, "settings-language-automatic"), 13.0) <= 96.0);
    // A button of the quick bar at its usual pitch.
    for key in [
        "common-settings",
        "common-save",
        "common-messages",
        "common-fast",
        "common-skip",
    ] {
        assert!(width(word(&table, key), 11.0) <= 66.0, "{key}");
    }
}

#[test]
fn the_options_of_a_choice_fit_beside_each_other() {
    let choices: [&[&str]; 12] = [
        &["settings-classic", "settings-off"],
        &["settings-right-button-b", "settings-bottom-button-a"],
        &[
            "settings-aspect-fit",
            "settings-integer",
            "settings-stretch",
        ],
        &[
            "settings-nearest",
            "settings-sharp",
            "settings-smooth",
            "CRT",
            "LCD",
        ],
        &["settings-top-handheld", "settings-center"],
        &["settings-off", "settings-subtle", "settings-smooth"],
        &["settings-dark", "settings-light", "settings-system"],
        &["settings-small", "settings-medium", "settings-large"],
        &["settings-auto", "settings-mailbox", "VRR", "settings-off"],
        &[
            "settings-off",
            "settings-minimal",
            "settings-standard",
            "settings-detailed",
        ],
        &[
            "settings-top-left",
            "settings-top-right",
            "settings-bottom-left",
            "settings-bottom-right",
        ],
        &["settings-off", "settings-double-tap", "settings-auto-far"],
    ];
    let table = japanese();
    for options in choices {
        let words: Vec<&str> = options.iter().map(|key| word(&table, key)).collect();
        // Each option keeps 6 beside its words; 2 between them and around them all.
        let needed: f32 = words
            .iter()
            .map(|word| width(word, 12.0) + 12.0)
            .sum::<f32>()
            + 2.0 * options.len() as f32
            + 2.0;
        assert!(needed <= CHOICE_ROOM, "{words:?} need {needed}");
    }
}
