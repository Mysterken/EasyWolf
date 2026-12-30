//! The developer's savestate and bug bundle tools: `Shift+F6` saves `quicksave.ewstate`,
//! `Shift+F7` loads it back, `F10` (or the HUD's Bundle chip) saves a `.ewbug.zip` bug bundle,
//! and the launch options `--load-state` and `--paused`. The files go to the folder the HUD's
//! report is saved in ([`crate::diagnostics`]); the window title flashes what happened.

use std::path::PathBuf;

use wolf_render::FrameBuffer;

use super::*;
use crate::input_map::{DebugToolKey, debug_tool_key};
use crate::options::DebugLaunch;

/// The file `Shift+F6` writes and `Shift+F7` reads.
pub const QUICKSAVE_FILE: &str = "quicksave.ewstate";
/// How long a note stays in the window title.
const TITLE_FLASH: Duration = Duration::from_secs(2);

/// Where the developer's savestates and bug bundles go: the disk and the clipboard, or what a
/// test puts in their place.
#[derive(Clone, Copy)]
pub(super) struct DebugIo {
    /// Writes a file beside the logs; returns where it went.
    pub write: fn(&str, &[u8]) -> Result<PathBuf, String>,
    /// Reads a file from beside the logs.
    pub read: fn(&str) -> Result<Vec<u8>, String>,
    /// Puts text on the clipboard.
    pub clip: fn(&str) -> Result<(), String>,
}

impl DebugIo {
    /// The folders of [`crate::diagnostics`] and the system clipboard.
    pub const DISK: Self = Self {
        write: crate::diagnostics::save_debug_file,
        read: crate::diagnostics::read_debug_file,
        clip: crate::diagnostics::clip_text,
    };
}

/// `title` as a part of a file name: ASCII letters, digits, `-` and `_`, runs of anything else
/// one `_`, at most 40 characters; `game` when nothing is left.
pub fn sanitize_file_part(title: &str) -> String {
    let mut out = String::new();
    for c in title.chars() {
        if c.is_ascii_alphanumeric() || c == '-' {
            out.push(c);
        } else if !out.ends_with('_') {
            out.push('_');
        }
    }
    let trimmed: String = out.trim_matches('_').chars().take(40).collect();
    if trimmed.is_empty() {
        "game".to_owned()
    } else {
        trimmed
    }
}

/// The name a bug bundle of `title` taken at `unix_seconds` (UTC) is saved under:
/// `easywolf-bug-<game>-<YYYYMMDD-HHMMSS>.ewbug.zip`.
pub fn bundle_file_name(title: &str, unix_seconds: i64) -> String {
    let at = wolf_host::calendar::Civil::from_unix(unix_seconds, 0);
    format!(
        "easywolf-bug-{}-{}-{:02}{:02}{:02}.ewbug.zip",
        sanitize_file_part(title),
        at.compact_date(),
        at.hour,
        at.minute,
        at.second
    )
}

/// `frame` as a PNG file, opaque.
pub fn frame_png(frame: &FrameBuffer) -> Result<Vec<u8>, String> {
    use image::ImageEncoder as _;
    let mut rgba = Vec::with_capacity(frame.pixels.len().saturating_mul(4));
    for pixel in &frame.pixels {
        rgba.extend_from_slice(&[pixel.r, pixel.g, pixel.b, 255]);
    }
    let mut out = Vec::new();
    image::codecs::png::PngEncoder::new(&mut out)
        .write_image(
            &rgba,
            frame.width,
            frame.height,
            image::ExtendedColorType::Rgba8,
        )
        .map_err(|error| error.to_string())?;
    Ok(out)
}

/// The seconds since 1970 now.
fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|elapsed| i64::try_from(elapsed.as_secs()).ok())
        .unwrap_or(0)
}

impl DesktopApp {
    /// Whether the developer keys work: Developer Mode is on, or the command line asked for a
    /// debugging session (`--load-state`, `--paused`).
    pub(super) fn debug_keys_unlocked(&self) -> bool {
        self.session.settings().developer_options || self.launch_debug
    }

    /// The developer's savestate and bundle keys (`Shift+F6`, `Shift+F7`, `F10`); true when the
    /// key was one of them, so neither the pause, the panel nor the game sees it. Each acts
    /// once per press.
    pub(super) fn debug_tool_input(&mut self, code: KeyCode, pressed: bool, repeat: bool) -> bool {
        if !self.debug_keys_unlocked() {
            return false;
        }
        let Some(tool) = debug_tool_key(code, self.shift_held) else {
            return false;
        };
        if pressed && !repeat {
            match tool {
                DebugToolKey::QuickSave => self.quick_save(),
                DebugToolKey::QuickLoad => self.quick_load(),
                DebugToolKey::TestStart => self.start_test_here(),
                DebugToolKey::BugBundle => {
                    // The outcome is logged and flashed in the title.
                    let _ = self.save_bug_bundle();
                }
            }
            self.request_redraw();
        }
        true
    }

    /// `Shift+F6`: the game as it is now to [`QUICKSAVE_FILE`].
    pub(super) fn quick_save(&mut self) {
        let bytes = self.host.capture_state_bytes();
        match (self.debug_io.write)(QUICKSAVE_FILE, &bytes) {
            Ok(path) => {
                log::info!("savestate saved to {}", path.display());
                self.flash_title("[STATE SAVED]");
            }
            Err(error) => {
                log::warn!("savestate not saved: {error}");
                self.flash_title("[STATE SAVE FAILED]");
            }
        }
    }

    /// `Shift+F7`: the game put back as [`QUICKSAVE_FILE`] holds it.
    pub(super) fn quick_load(&mut self) {
        let restored = (self.debug_io.read)(QUICKSAVE_FILE).and_then(|bytes| {
            self.host
                .restore_state_bytes(&bytes)
                .map_err(|error| error.to_string())
        });
        match restored {
            Ok(report) => {
                log::info!("savestate of tick {} loaded", report.meta.tick_count);
                self.after_state_restored();
                self.flash_title("[STATE LOADED]");
            }
            Err(error) => {
                log::warn!("savestate not loaded: {error}");
                self.flash_title("[STATE LOAD FAILED]");
            }
        }
    }

    /// `Shift+F9`: saves here in memory and loads it, so the bundle's recording starts now.
    pub(super) fn start_test_here(&mut self) {
        match self.host.start_test_here() {
            Ok(start) => {
                for lost in &start.lost {
                    log::warn!("test start: the save does not hold {lost}");
                }
                log::info!("test start: the game was saved in memory and loaded again");
                self.after_state_restored();
                self.flash_title(if start.lost.is_empty() {
                    "[TEST STARTED]"
                } else {
                    "[TEST STARTED, see the log]"
                });
            }
            Err(why) => {
                log::warn!("test start refused: {why}");
                self.flash_title(format!("[TEST REFUSED: {why}]"));
            }
        }
    }

    /// What follows a restored state: it is a frame after a tick, and is drawn.
    fn after_state_restored(&mut self) {
        self.has_stepped = true;
        self.frozen_at = None;
    }

    /// `F10` or the HUD's Bundle chip: a bug bundle of the game now, saved beside the logs with
    /// its path put on the clipboard. Returns where it went.
    pub(super) fn save_bug_bundle(&mut self) -> Result<PathBuf, String> {
        let saved = self.write_bug_bundle();
        match &saved {
            Ok(path) => {
                let shown = path.display().to_string();
                log::info!("bug bundle saved to {shown}");
                if let Err(error) = (self.debug_io.clip)(&shown) {
                    log::warn!("the bundle's path is not on the clipboard: {error}");
                }
                self.flash_title("[BUG BUNDLE SAVED]");
            }
            Err(error) => {
                log::warn!("bug bundle not saved: {error}");
                self.flash_title("[BUG BUNDLE FAILED]");
            }
        }
        saved
    }

    fn write_bug_bundle(&mut self) -> Result<PathBuf, String> {
        // The GPU draws without touching the CPU frame: the screenshot needs it read back.
        self.host.sync_cpu_frame();
        let screenshot = frame_png(&self.host.framebuffer)?;
        let report = self.host.hud_copy_text(true).unwrap_or_default();
        let bundle = self
            .host
            .build_bug_bundle(&report, &screenshot, env!("CARGO_PKG_VERSION"))
            .map_err(|error| error.to_string())?;
        (self.debug_io.write)(&bundle_file_name(&self.title, unix_now()), &bundle)
    }

    /// Shows `note` after the title for [`TITLE_FLASH`].
    pub(super) fn flash_title(&mut self, note: impl Into<Cow<'static, str>>) {
        self.flash_title_for(note, TITLE_FLASH);
    }

    /// Shows `note` after the title for `duration`.
    pub(super) fn flash_title_for(
        &mut self,
        note: impl Into<Cow<'static, str>>,
        duration: Duration,
    ) {
        self.title_flash = Some((note.into(), Instant::now() + duration));
        self.update_title();
    }

    /// Takes the title's note down once its time is up.
    pub(super) fn expire_title_flash(&mut self) {
        if self
            .title_flash
            .as_ref()
            .is_some_and(|&(_, until)| Instant::now() >= until)
        {
            self.title_flash = None;
            self.update_title();
        }
    }

    /// The command line's `--load-state` and `--paused`: the state (a `.ewstate` file or a
    /// `.ewbug.zip` bundle's `state.ewstate`) restored now, and the game paused on its frame.
    /// Either unlocks the developer keys for the session.
    ///
    /// # Errors
    ///
    /// The file cannot be read, or its state does not restore.
    pub fn apply_debug_launch(&mut self, launch: &DebugLaunch) -> Result<(), String> {
        if let Some(path) = &launch.load_state {
            let fail = |error: &dyn std::fmt::Display| format!("{}: {error}", path.display());
            let bytes = std::fs::read(path).map_err(|error| fail(&error))?;
            let extract = wolf_host::extract_state_from_bundle(&bytes, false)
                .map_err(|error| fail(&error))?;
            let report = self
                .host
                .restore_state_bytes(&extract.state)
                .map_err(|error| fail(&error))?;
            println!(
                "  Savestate:   tick {} of map {}",
                report.meta.tick_count, report.meta.map_id
            );
            self.after_state_restored();
        }
        if launch.paused {
            self.debug_paused = true;
            self.update_title();
        }
        self.launch_debug |= launch.load_state.is_some() || launch.paused;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
