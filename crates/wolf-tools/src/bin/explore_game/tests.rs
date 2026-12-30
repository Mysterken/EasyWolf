//! Unit tests of the tool.

use std::path::PathBuf;
use wolf_core::Direction;

use super::*;
use crate::bot::*;

fn parse(args: &[&str]) -> Result<Options, String> {
    let args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
    parse_options(&args)
}

#[test]
fn the_new_flags_default_to_off() {
    let options = parse(&["--data-dir", "x"]).unwrap();
    assert!(!options.fast_sim);
    assert_eq!(options.branch_snapshots, 0);
    assert_eq!(options.json, None);
}

#[test]
fn branch_snapshots_take_an_optional_count() {
    let count = |args: &[&str]| parse(args).unwrap().branch_snapshots;
    assert_eq!(
        count(&["--data-dir", "x", "--branch-snapshots"]),
        DEFAULT_BRANCH_SNAPSHOTS
    );
    // A following flag is not the count.
    assert_eq!(
        count(&["--data-dir", "x", "--branch-snapshots", "--fast-sim"]),
        DEFAULT_BRANCH_SNAPSHOTS
    );
    assert_eq!(count(&["--data-dir", "x", "--branch-snapshots", "8"]), 8);
    assert!(parse(&["--data-dir", "x", "--branch-snapshots", "many"]).is_err());
    let options = parse(&["--data-dir", "x", "--fast-sim", "--json", "out.json"]).unwrap();
    assert!(options.fast_sim);
    assert_eq!(options.json, Some(PathBuf::from("out.json")));
    assert!(parse(&["--data-dir", "x", "--json"]).is_err());
}

#[test]
fn lenient_is_off_unless_asked() {
    assert!(!parse(&["--data-dir", "x"]).unwrap().lenient);
    assert!(parse(&["--data-dir", "x", "--lenient"]).unwrap().lenient);
}

#[test]
fn a_custom_menu_is_confirmed_moved_through_and_backed_out_of() {
    let plan: Vec<(Vec<Direction>, bool)> = (1..=KEY_WAIT_CYCLE)
        .map(|wait| {
            let (moves, cancels) = key_wait_presses(wait);
            (moves.to_vec(), cancels)
        })
        .collect();
    assert_eq!(
        plan,
        [
            (vec![], false),
            (vec![], false),
            (vec![Direction::Down], false),
            (vec![Direction::Right], false),
            (vec![Direction::Down, Direction::Down], false),
            (vec![], true),
        ]
    );
}

#[test]
fn raw_text_codes_are_found_by_their_prefix() {
    let leaks = |text: &str| RAW_ESCAPE_PREFIXES.iter().any(|code| text.contains(code));
    for text in ["HP \\cself[3]", "\\udb[0:1:2]", "\\v[10]", "\\sys[4]"] {
        assert!(leaks(text), "{text}");
    }
    assert!(!leaks("HP 120/150"));
    assert!(!leaks("\\c[2]red\\c[0]"));
}
