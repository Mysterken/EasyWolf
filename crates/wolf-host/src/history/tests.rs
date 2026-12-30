use pretty_assertions::assert_eq;

use super::*;

fn said(history: &mut MessageHistory, text: &str) {
    history.record(Said::Message(text.to_owned()));
}

fn speaker_of(text: &str) -> Option<String> {
    let mut history = MessageHistory::default();
    said(&mut history, text);
    match history.entries().next() {
        Some(HistoryEntry::Message { speaker, .. }) => speaker.clone(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_first_line_is_a_name_only_over_spoken_lines() {
    assert_eq!(speaker_of("Mira\n「Hello.」"), Some("Mira".to_owned()));
    assert_eq!(
        speaker_of("Old Tam\n Sit down.\n There."),
        Some("Old Tam".to_owned())
    );
    for narration in [
        "Mira",
        "The door is shut.\n It will not move.",
        "You found a key\nand a map.",
        "A very long line that is no name at all\n「Well.」",
    ] {
        assert_eq!(speaker_of(narration), None, "{narration}");
    }
}

#[test]
fn a_repeated_entry_is_kept_once_and_blank_ones_not_at_all() {
    let mut history = MessageHistory::default();
    for text in ["One", "One", "  \n", "Two", "One"] {
        said(&mut history, text);
    }
    history.record(Said::Choice("Yes".to_owned()));
    let lines: Vec<String> = history.entries().map(HistoryEntry::line).collect();
    assert_eq!(lines, ["One", "Two", "One", "You chose: Yes"]);
}

#[test]
fn the_oldest_entries_go_past_the_limits() {
    let mut history = MessageHistory::default();
    for n in 0..HISTORY_ENTRIES + 3 {
        said(&mut history, &n.to_string());
    }
    assert_eq!(history.entries().len(), HISTORY_ENTRIES);
    assert_eq!(
        history.entries().next().map(HistoryEntry::line),
        Some("3".to_owned())
    );
    for n in 0..4 {
        said(
            &mut history,
            &format!("{n}{}", "x".repeat(HISTORY_BYTES / 3)),
        );
    }
    assert_eq!(history.entries().len(), 2);
}

#[test]
fn a_picked_option_is_listed_without_its_alignment_tag() {
    let mut history = MessageHistory::default();
    for option in ["<C>Start", "<R> Back ", "<L>Stay", "Go <C>on"] {
        history.record(Said::Choice(option.to_owned()));
    }
    let lines: Vec<String> = history.entries().map(HistoryEntry::line).collect();
    assert_eq!(
        lines,
        [
            "You chose: Start",
            "You chose: Back",
            "You chose: Stay",
            "You chose: Go <C>on"
        ]
    );
}
