//! The tools' exit codes, on the built binaries.

use std::process::Command;

#[test]
fn explore_game_fails_on_an_empty_data_folder() {
    let game = std::env::temp_dir().join(format!("explore_empty_{}", std::process::id()));
    let data = game.join("Data");
    std::fs::create_dir_all(&data).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_explore_game"))
        .arg("--data-dir")
        .arg(&data)
        .args(["--max-ticks", "30"])
        .output()
        .unwrap();
    std::fs::remove_dir_all(&game).unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "{stderr}");
    assert!(stderr.contains("game settings"), "{stderr}");
    assert!(!String::from_utf8_lossy(&output.stdout).contains("SUCCESS"));
}
