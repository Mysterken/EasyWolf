// crates/wolf-host/examples/game_title.rs
//! Prints the title of the game in a `Data` folder, for the web build's page metadata
//! (`crates/wolf-web/build.sh`) and the name of an Android app packaged with the game
//! (`tools/package_apk.py`).
//!
//! ```text
//! game_title DATA_DIR
//! ```
//!
//! `DATA_DIR` is the `Data` folder (or the folder holding `Data.wolf`). The title is the first word of
//! `BasicData/Game.dat`, decoded to UTF-8, on one line. Exits 1, printing nothing, when the folder
//! holds no readable `Game.dat` or the title is empty.

use std::path::Path;
use std::process::ExitCode;

fn main() -> ExitCode {
    let Some(folder) = std::env::args().nth(1) else {
        eprintln!("usage: game_title DATA_DIR");
        return ExitCode::from(2);
    };
    let files = wolf_host::open_dir_files(Path::new(&folder));
    match wolf_host::game_title(files.as_ref()) {
        Some(title) => {
            // One line: the title goes into HTML attributes.
            println!("{}", title.split_whitespace().collect::<Vec<_>>().join(" "));
            ExitCode::SUCCESS
        }
        None => {
            eprintln!("{folder}: no readable BasicData/Game.dat with a title");
            ExitCode::FAILURE
        }
    }
}
