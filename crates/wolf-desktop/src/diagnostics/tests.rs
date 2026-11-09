use super::*;

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "easywolf-desktop-log-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn the_games_folder_comes_first_and_repeats_are_dropped() {
    let temp = Path::new("/tmp");
    let folders = log_folders(
        Some(Path::new("/games/a")),
        Some(Path::new("/opt/easywolf")),
        Some(Path::new("/opt/easywolf")),
        temp,
    );
    assert_eq!(
        folders,
        [
            PathBuf::from("/games/a"),
            PathBuf::from("/opt/easywolf"),
            PathBuf::from("/tmp")
        ]
    );
    assert_eq!(log_folders(None, None, None, temp), [PathBuf::from("/tmp")]);
}

#[test]
fn a_file_goes_to_the_first_folder_that_takes_it() {
    let dir = scratch("first");
    let missing = dir.join("no-such-folder");
    let folders = vec![missing, dir.clone()];
    let path = write_first(&folders, "easywolf.log", "text").expect("the second folder works");
    assert_eq!(path, dir.join("easywolf.log"));
    assert_eq!(std::fs::read_to_string(path).unwrap(), "text");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn no_writable_folder_is_an_error_that_names_the_last_one() {
    let dir = scratch("none");
    let missing = dir.join("gone");
    let error = write_first(std::slice::from_ref(&missing), "easywolf.log", "x").unwrap_err();
    assert!(error.contains("gone"), "{error}");
    assert!(write_first(&[], "easywolf.log", "x").is_err());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn an_export_writes_the_log_to_the_game_folder_and_says_where() {
    let dir = scratch("export");
    set_game_folder(Some(dir.clone()));
    let line = export_logs(Some("Sample Game".into()));
    assert!(line.starts_with("Saved to "), "{line}");
    let text = std::fs::read_to_string(dir.join(LOG_FILE)).expect("the log is in the game folder");
    assert!(text.starts_with("# EASYWolf log\napp: EASYWolf "), "{text}");
    assert!(text.contains("game: Sample Game"));
    set_game_folder(None);
    std::fs::remove_dir_all(dir).unwrap();
}
