// crates/wolf-host/src/custom_controls/catalog_tests.rs
//! Tier 1 tests of the categorized target catalog: the group order, the deduplication, the pad
//! buttons at the bottom and the live filter.

use pretty_assertions::assert_eq;

use super::*;

fn categories(groups: &[CatalogGroup]) -> Vec<TargetCategory> {
    groups.iter().map(|group| group.category).collect()
}

fn group(groups: &[CatalogGroup], category: TargetCategory) -> Vec<ControlTarget> {
    groups
        .iter()
        .find(|group| group.category == category)
        .map(|group| group.targets.clone())
        .unwrap_or_default()
}

#[test]
fn the_catalog_lists_its_groups_in_the_picker_order() {
    let game = [ControlTarget::Dik(0x1E)];
    assert_eq!(
        categories(&ControlTarget::catalog(&game)),
        vec![
            TargetCategory::Game,
            TargetCategory::Core,
            TargetCategory::Common,
            TargetCategory::Letters,
            TargetCategory::Numbers,
            TargetCategory::Function,
            TargetCategory::Pad,
        ]
    );
}

#[test]
fn the_game_group_is_left_out_without_game_keys() {
    let groups = ControlTarget::catalog(&[]);
    assert_eq!(
        groups.first().map(|g| g.category),
        Some(TargetCategory::Core)
    );
}

#[test]
fn the_fixed_groups_hold_their_targets_in_order() {
    let groups = ControlTarget::catalog(&[]);
    assert_eq!(
        group(&groups, TargetCategory::Core),
        ControlTarget::CORE.to_vec()
    );
    assert_eq!(
        group(&groups, TargetCategory::Common),
        vec![
            ControlTarget::Dik(0x39),
            ControlTarget::Dik(0x1C),
            ControlTarget::Dik(0x01),
            ControlTarget::Dik(0x0F),
            ControlTarget::Dik(0x1D),
            ControlTarget::Dik(0x2A),
            ControlTarget::Dik(0x38),
        ]
    );
    let letters: Vec<String> = group(&groups, TargetCategory::Letters)
        .iter()
        .map(ControlTarget::short_label)
        .collect();
    assert_eq!(letters.join(""), "ABCDEFGHIJKLMNOPQRSTUVWXYZ");
    let numbers: Vec<String> = group(&groups, TargetCategory::Numbers)
        .iter()
        .map(ControlTarget::short_label)
        .collect();
    assert_eq!(numbers.join(""), "0123456789");
    let function: Vec<String> = group(&groups, TargetCategory::Function)
        .iter()
        .map(ControlTarget::short_label)
        .collect();
    assert_eq!(function.len(), 12);
    assert_eq!((function[0].as_str(), function[11].as_str()), ("F1", "F12"));
}

#[test]
fn the_pad_buttons_come_last_as_p1_to_p15() {
    let groups = ControlTarget::catalog(&[]);
    let last = groups.last().expect("the catalog has groups");
    assert_eq!(last.category, TargetCategory::Pad);
    assert_eq!(
        last.targets,
        (1..=15).map(ControlTarget::Pad).collect::<Vec<_>>()
    );
}

#[test]
fn a_target_already_shown_is_not_listed_again() {
    let game = [
        ControlTarget::Sub,
        ControlTarget::Dik(0x1D),
        ControlTarget::Pad(7),
        ControlTarget::Dik(0x1E),
    ];
    let groups = ControlTarget::catalog(&game);
    let all: Vec<ControlTarget> = groups.iter().flat_map(|g| g.targets.clone()).collect();
    for target in game {
        assert_eq!(
            all.iter().filter(|&&t| t == target).count(),
            1,
            "{target:?} appears once"
        );
    }
    assert_eq!(group(&groups, TargetCategory::Game), game.to_vec());
    assert!(!group(&groups, TargetCategory::Core).contains(&ControlTarget::Sub));
    assert!(!group(&groups, TargetCategory::Common).contains(&ControlTarget::Dik(0x1D)));
    assert_eq!(group(&groups, TargetCategory::Pad).len(), 14);
}

#[test]
fn an_invalid_game_target_is_dropped() {
    let groups = ControlTarget::catalog(&[ControlTarget::Pad(99), ControlTarget::Dik(0)]);
    assert_eq!(
        groups.first().map(|g| g.category),
        Some(TargetCategory::Core)
    );
}

#[test]
fn a_query_matches_names_labels_and_key_strings_in_any_case() {
    assert!(ControlTarget::Dik(0x1D).matches_query("ctrl"));
    assert!(ControlTarget::Dik(0x1D).matches_query("CTRL"));
    assert!(ControlTarget::Dik(0x39).matches_query("space"));
    assert!(ControlTarget::Dik(0x3F).matches_query("f5"));
    assert!(ControlTarget::Pad(7).matches_query("p7"));
    assert!(ControlTarget::Dash.matches_query("dash"));
    assert!(ControlTarget::Dik(0x32).matches_query("m"));
    assert!(ControlTarget::Settings.matches_query("menu"));
    assert!(ControlTarget::Confirm.matches_query("  "));
    assert!(!ControlTarget::Dik(0x1E).matches_query("space"));
}

#[test]
fn filtering_keeps_the_group_order_and_drops_the_empty_groups() {
    let groups = ControlTarget::filter_catalog(&[], "p1");
    assert_eq!(categories(&groups), vec![TargetCategory::Pad]);
    assert_eq!(group(&groups, TargetCategory::Pad).len(), 7);
    let groups = ControlTarget::filter_catalog(&[], "f1");
    assert_eq!(categories(&groups), vec![TargetCategory::Function]);
    assert_eq!(group(&groups, TargetCategory::Function).len(), 4);
    assert!(ControlTarget::filter_catalog(&[], "zzzz").is_empty());
    assert_eq!(
        ControlTarget::filter_catalog(&[], ""),
        ControlTarget::catalog(&[])
    );
}

#[test]
fn the_first_match_is_what_enter_picks() {
    assert_eq!(
        ControlTarget::first_match(&[], "space"),
        Some(ControlTarget::Dik(0x39))
    );
    assert_eq!(ControlTarget::first_match(&[], "zzzz"), None);
}

#[test]
fn the_categories_have_short_tab_labels() {
    let labels: Vec<&str> = TargetCategory::ALL
        .iter()
        .map(|c| c.short_label())
        .collect();
    assert_eq!(
        labels,
        vec!["Game", "Core", "Common", "A–Z", "0–9", "F1–F12", "Pad"]
    );
}

#[test]
fn a_picker_opens_on_its_first_tab() {
    let picker = KeyPicker::default();
    let game = [ControlTarget::Dik(0x10)];
    assert_eq!(
        picker.tabs(&game),
        vec![
            TargetCategory::Game,
            TargetCategory::Core,
            TargetCategory::Common,
            TargetCategory::Letters,
            TargetCategory::Numbers,
            TargetCategory::Function,
            TargetCategory::Pad,
        ]
    );
    assert_eq!(picker.chips(&game), vec![ControlTarget::Dik(0x10)]);
    assert_eq!(picker.chips(&[]), ControlTarget::CORE.to_vec());
}

#[test]
fn a_picker_tab_lists_its_group_and_a_tab_past_the_end_holds_the_last() {
    let mut picker = KeyPicker::default();
    picker.select_tab(6);
    assert_eq!(
        picker.chips(&[]).len(),
        15,
        "the pad is the last of six tabs"
    );
    picker.select_tab(99);
    assert_eq!(picker.open_tab(&[]), 5);
    assert_eq!(picker.chips(&[]).len(), 15);
}

#[test]
fn a_picker_query_lists_the_matches_of_every_tab_and_shows_none() {
    let mut picker = KeyPicker::default();
    picker.type_text("f1");
    assert!(picker.tabs(&[]).is_empty());
    assert_eq!(picker.chips(&[]).len(), 4, "F1, F10, F11, F12");
    assert_eq!(picker.query(), "f1");
    assert!(picker.backspace());
    assert_eq!(picker.query(), "f");
    picker.type_text("5\n");
    assert_eq!(picker.chips(&[]), vec![ControlTarget::Dik(0x3F)]);
    assert_eq!(picker.first_chip(&[]), Some(ControlTarget::Dik(0x3F)));
}

#[test]
fn a_picker_query_is_short_and_has_no_control_characters() {
    let mut picker = KeyPicker::default();
    picker.type_text(&"a".repeat(40));
    assert_eq!(picker.query().chars().count(), KeyPicker::MAX_QUERY_CHARS);
    for _ in 0..40 {
        picker.backspace();
    }
    assert!(!picker.backspace(), "nothing left to take away");
    assert!(!picker.has_query());
}

#[test]
fn typing_starts_the_picker_over_on_its_first_tab() {
    let mut picker = KeyPicker::default();
    picker.select_tab(3);
    picker.type_text("a");
    picker.backspace();
    assert_eq!(picker.open_tab(&[]), 0);
}

#[test]
fn a_query_with_no_match_has_no_first_chip() {
    let mut picker = KeyPicker::default();
    picker.type_text("zzzz");
    assert_eq!(picker.first_chip(&[]), None);
    assert!(picker.has_query());
}
