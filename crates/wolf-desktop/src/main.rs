//! The `wolf-desktop` binary: the desktop player with the built-in container
//! formats. See [`wolf_desktop::run`].

// Release builds are a pure GUI program: no console window opens beside the
// game. Debug builds keep the console for logging.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::process::ExitCode;

fn main() -> ExitCode {
    match wolf_desktop::run(std::env::args_os(), wolf_host::ContainerRegistry::builtin()) {
        Ok(()) => ExitCode::SUCCESS,
        // Display, not Debug: a bad option is a sentence, not a quoted string.
        Err(error) => {
            eprintln!("Error: {error}");
            ExitCode::FAILURE
        }
    }
}
