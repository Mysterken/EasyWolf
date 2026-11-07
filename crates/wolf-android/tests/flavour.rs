// crates/wolf-android/tests/flavour.rs
//! The two flavours of the app, as the committed `Cargo.toml` declares them: the default build
//! is the restricted one, and the `all-files` feature (the storage flavour's) is off unless asked for.

const MANIFEST: &str = include_str!("../Cargo.toml");

/// The lines of the `[name]` table, up to the next table header.
fn table(name: &str) -> Vec<&str> {
    let header = format!("[{name}]");
    MANIFEST
        .lines()
        .map(str::trim)
        .skip_while(|line| *line != header)
        .skip(1)
        .take_while(|line| !line.starts_with('['))
        .collect()
}

#[test]
fn the_all_files_feature_is_off_by_default() {
    let features = table("features");
    assert!(
        features.iter().any(|line| line.starts_with("all-files")),
        "the all-files feature is declared"
    );
    let default = features
        .iter()
        .find(|line| line.starts_with("default"))
        .expect("a default feature list");
    assert!(!default.contains("all-files"), "{default}");
    assert!(default.contains("entry"), "{default}");
}

#[test]
fn the_committed_manifest_permissions_match_expected() {
    let names: Vec<&str> = MANIFEST
        .lines()
        .map(str::trim)
        .filter_map(|line| line.strip_prefix("name = \"android.permission."))
        .collect();
    assert_eq!(
        names,
        [
            "VIBRATE\"",
            "INTERNET\"",
            "POST_NOTIFICATIONS\"",
            "WAKE_LOCK\""
        ]
    );
}
