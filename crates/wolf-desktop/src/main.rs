//! The `wolf-desktop` binary: the desktop player with the built-in container
//! formats. See [`wolf_desktop::run`].

// Release builds are a pure GUI program: no console window opens beside the
// game. Debug builds keep the console for logging.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
// Complexity gates (thresholds in the root clippy.toml). A flat table that
// cannot be split takes `#[allow(clippy::lint, reason = "...")]` on the function itself.
#![cfg_attr(
    not(test),
    deny(
        clippy::cognitive_complexity,
        clippy::too_many_lines,
        clippy::excessive_nesting,
        clippy::large_types_passed_by_value,
        clippy::large_stack_arrays
    )
)]
// Test code is outside the complexity gates, as it is outside the strict lints: the loops of a
// test over its cases read better nested than split into helpers.
#![cfg_attr(
    test,
    allow(
        clippy::excessive_nesting,
        reason = "test code is outside the complexity gates"
    )
)]

use std::ffi::OsString;
use std::process::ExitCode;

fn main() -> ExitCode {
    install_panic_hook();
    // `--pack` prints where its builds went: a release build on Windows has no console of its
    // own, so it borrows the one of the shell that started it. A game started from the Explorer
    // has no `--pack` and keeps opening no console.
    #[cfg(all(target_os = "windows", not(debug_assertions)))]
    if is_pack_invocation(std::env::args_os()) {
        console::attach_to_parent();
    }
    match wolf_desktop::run(std::env::args_os(), wolf_plugin::container_registry()) {
        Ok(()) => ExitCode::SUCCESS,
        // Display, not Debug: a bad option is a sentence, not a quoted string.
        Err(error) => {
            eprintln!("Error: {error}");
            // A library that waits for this game shows the reason itself.
            if !wolf_desktop::report_failed_start(&error.to_string()) {
                #[cfg(all(target_os = "windows", not(debug_assertions)))]
                error_dialog::show(&format!("Error: {error}"));
            }
            ExitCode::FAILURE
        }
    }
}

/// Whether the command line `args` (the program name first) is a `--pack` run.
#[cfg_attr(
    not(all(target_os = "windows", not(debug_assertions))),
    allow(dead_code)
)]
fn is_pack_invocation(args: impl IntoIterator<Item = OsString>) -> bool {
    args.into_iter().skip(1).any(|arg| {
        let text = arg.to_string_lossy();
        text == "--pack" || text.starts_with("--pack=")
    })
}

/// Logs any panic with its backtrace to stderr, whichever thread it comes from, so a crash in the
/// window or GPU code leaves a trace even when `RUST_BACKTRACE` is not set.
fn install_panic_hook() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        default(info);
        eprintln!("backtrace:\n{}", std::backtrace::Backtrace::force_capture());
    }));
}

/// A release build on Windows has no console, so stderr goes nowhere when the
/// player starts the game from the Explorer: the error is shown in a dialog.
#[cfg(all(target_os = "windows", not(debug_assertions)))]
#[allow(unsafe_code)]
mod error_dialog {
    use std::ffi::c_void;

    // `MB_OK | MB_ICONERROR`.
    const STYLE: u32 = 0x10;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn MessageBoxW(hwnd: *mut c_void, text: *const u16, caption: *const u16, style: u32)
        -> i32;
    }

    /// UTF-16 with the terminating NUL that `MessageBoxW` reads up to.
    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// Shows `text` in a modal error box titled "EasyWolf" and waits for it to close.
    pub fn show(text: &str) {
        let text = wide(text);
        let caption = wide("EasyWolf");
        // SAFETY: `text` and `caption` are NUL-terminated UTF-16 buffers that
        // outlive the call, and a null owner window is allowed (the box is
        // then not owned). The call reads the buffers and keeps no pointer.
        unsafe {
            MessageBoxW(std::ptr::null_mut(), text.as_ptr(), caption.as_ptr(), STYLE);
        }
    }
}

/// A release build on Windows is a GUI program with no console. For `--pack` the console of the
/// invoking CMD or PowerShell is attached, so that what `--pack` prints appears there.
#[cfg(all(target_os = "windows", not(debug_assertions)))]
#[allow(unsafe_code)]
mod console {
    /// `ATTACH_PARENT_PROCESS`: the console of the parent process.
    const ATTACH_PARENT_PROCESS: u32 = u32::MAX;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn AttachConsole(process_id: u32) -> i32;
    }

    /// Attaches to the console of the parent process. Nothing happens when the parent has none
    /// (the Explorer, a script without a console), or when the output is redirected to a file: the
    /// call then fails and the program goes on, as a GUI program.
    pub fn attach_to_parent() {
        // SAFETY: `AttachConsole` takes a process id (here the documented constant for the parent
        // process) and no pointer. A failure is a zero result, which is ignored on purpose.
        unsafe {
            AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<OsString> {
        list.iter().map(OsString::from).collect()
    }

    #[test]
    fn only_a_pack_run_asks_for_the_console() {
        assert!(is_pack_invocation(args(&["wolf-desktop", "--pack", "G"])));
        assert!(is_pack_invocation(args(&["wolf-desktop", "G", "--pack=G"])));
        assert!(!is_pack_invocation(args(&["wolf-desktop", "G"])));
        assert!(!is_pack_invocation(args(&["wolf-desktop"])));
        // The program's own name is not an argument.
        assert!(!is_pack_invocation(args(&["--pack"])));
        assert!(!is_pack_invocation(args(&["wolf-desktop", "--packed"])));
    }
}
