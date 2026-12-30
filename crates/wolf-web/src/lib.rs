//! `EasyWolf` in the browser: the shared [`EngineHost`] on a `<canvas>`.
//!
//! The page fetches the game's `Data` folder and hands each file to
//! [`WebGame::add_file`] (a browser cannot list a server's folders), then
//! calls [`WebGame::start`]. From then on `requestAnimationFrame` ticks the
//! game at its own rate ([`clock::TickClock`]), each frame is copied to the
//! canvas ([`presenter::Presenter`]: WebGL2, else [`canvas::CanvasPresenter`]), and `keydown` / `keyup` on the
//! window drive the game keys ([`input::KeyMap`]) and the input box. While
//! the input box is open a hidden `<input>` takes the focus, so IME
//! composition works and touch screens raise their on-screen keyboard
//! ([`input::input_event_edit`]). The page's touch gamepad presses buttons through [`WebRunner::touch`], and
//! connected gamepads are polled on every frame that runs ticks
//! ([`input::gamepad_snapshot`]).
//!
//! Audio plays through Web Audio ([`audio::WebAudio`]) once the page gets a
//! key, click or touch; MIDI music waits for the SoundFont the page fetches
//! ([`WebRunner::set_soundfont`]). Text is drawn from TrueType / OpenType
//! fonts: those in the game's files, and the one the page fetches
//! ([`WebRunner::set_font`]) when the game brings none. Saves persist in `localStorage`, one
//! set of keys per game title ([`folder::WebFolder`]); speech commands
//! speak through the Web Speech API ([`speech`]). The engine's warnings go
//! to the console.
//!
//! A game need not be on a server: [`WebGame::load_zip`] and
//! [`WebGame::load_entries`] take a dropped `.zip` archive or folder in any
//! layout ([`sideload`]), and [`WebRunner::stop`] ends a running game so
//! another can start on the same page.
//!
//! Without files the game is the synthetic room.

// The workspace level is `deny`; this crate has no exception and `forbid` keeps it that way.
#![forbid(unsafe_code)]
#![cfg_attr(not(test), deny(missing_docs))]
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

// The frozen reference-game data the tests read (`tools/freeze_fixtures.py`).
#[cfg(test)]
#[path = "../../../test_support/fixtures.rs"]
mod fixtures;

pub mod audio;
pub mod canvas;
pub mod clock;
pub mod diagnostics;
pub mod folder;
pub mod input;
pub mod js_bytes;
pub mod listeners;
pub mod logger;
pub mod moments;
pub mod overlay;
pub mod pack;
pub mod platform;
pub mod preferences;
pub mod presenter;
pub mod sideload;
pub mod speech;
pub mod streaming;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::{Arc, Once};
use std::time::Duration;

use wasm_bindgen::prelude::*;
use web_sys::{
    CompositionEvent, Document, Event, EventTarget, Gamepad, GamepadButton, GamepadMappingType,
    HtmlCanvasElement, HtmlInputElement, InputEvent, KeyboardEvent, MouseEvent, Navigator,
    PointerEvent, WheelEvent, Window,
};
use wolf_core::{InputSnapshot, SeededRandom, StepUnit};
use wolf_host::gamepad::{R3_BIT, SELECT_BIT};
use wolf_host::pack_config::{PACK_CONFIG_FILE, SettingsPolicy};
use wolf_host::{
    ArchiveNames, AssetLoader, ContainerRegistry, EngineHost, EntryKey, GameFiles, HudMode,
    MemoryFiles,
};
use wolf_host_ui::{PlayPanelKind, SettingsSession};
use wolf_parsers::ByteSource;

use crate::audio::WebAudio;
use crate::clock::TickClock;
use crate::folder::{LocalStorage, SaveStore, WebFolder};
use crate::input::{
    KeyMap, NoClipChord, button_bit, composition_end_edit, either, entry_key, gamepad_settings_nav,
    gamepad_snapshot, hud_key, input_event_edit, is_fast_forward_key, mapped_point_extended,
    panel_key,
};
use crate::js_bytes::JsBytesSource;
use crate::listeners::Listeners;
use crate::overlay::OverlayCanvas;
use crate::platform::{TAP_VIBRATION_MS, WakeLock, vibrate};
use crate::preferences::{
    PadLook, is_settings_toggle, load_settings_with, save_settings, settings_nav, wants_buzz,
};
use crate::presenter::{Presenter, extend_aspect};
use crate::runtime::PageRuntime;
use crate::sideload::{SideloadError, Sideloaded};
use crate::streaming::{
    ArchiveSaturator, GuardAction, PersistentCache, PrefetchTrigger, Remote, StreamingSource,
    TransferGuard,
};
use wolf_host::streaming::StreamingVfs;
use wolf_render::{HudKey, StreamProgress, StreamState};

mod game;
mod master_bus;
mod runtime;
pub use self::game::*;
mod runner;
use self::runner::*;
mod frame_loop;
use self::frame_loop::*;

/// Runs as the page loads the module, so that a panic while a dropped game is read is reported
/// too, not only one of the running game.
#[wasm_bindgen(start)]
pub fn on_module_load() {
    install_panic_hook_once();
    let language = web_sys::window().and_then(|window| window.navigator().language());
    wolf_text::set_system_language(&language.unwrap_or_default());
}

/// Installs the panic hook ([`diagnostics::install_panic_hook`]) once: a second one would report
/// every panic twice.
fn install_panic_hook_once() {
    static HOOK: Once = Once::new();
    HOOK.call_once(diagnostics::install_panic_hook);
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn a_game_dat_without_a_title_is_titled_after_the_editor() {
        use wolf_host::MemoryFiles;
        let mut files = MemoryFiles::new();
        files.insert(
            "BasicData/Game.dat",
            wolf_parsers::game_dat::game_dat_with_titles("", ""),
        );
        assert_eq!(game_title_of(&files).as_deref(), Some("WOLF RPG Editor"));

        let mut files = MemoryFiles::new();
        files.insert(
            "BasicData/Game.dat",
            wolf_parsers::game_dat::game_dat_with_titles("", "星降る庭の物語"),
        );
        assert_eq!(game_title_of(&files).as_deref(), Some("星降る庭の物語"));
        assert_eq!(game_title_of(&MemoryFiles::new()), None);
    }

    #[test]
    fn no_files_leave_the_game_synthetic() {
        assert!(WebGame::new().game_files().is_none());
    }

    #[test]
    fn archive_keys_add_to_the_platform_set_and_a_second_call_replaces_the_first() {
        let registry = ContainerRegistry::builtin();
        assert!(!registry.has_custom_archive_keys());

        apply_archive_keys(&registry, "v8_350_salts = [\"000102\"]\n").unwrap();
        assert!(registry.has_custom_archive_keys());

        // A second call replaces the first: the empty text that follows clears both.
        apply_archive_keys(&registry, "v8_350_salts = [\"AABBCC\"]\n").unwrap();
        assert!(registry.has_custom_archive_keys());

        // An empty text is a clear.
        apply_archive_keys(&registry, "").unwrap();
        assert!(!registry.has_custom_archive_keys());
        apply_archive_keys(&registry, "# only a comment\n").unwrap();
        assert!(!registry.has_custom_archive_keys());
    }

    #[test]
    fn an_invalid_archive_keys_text_is_an_error_that_names_the_line_not_the_bytes() {
        let registry = ContainerRegistry::builtin();
        apply_archive_keys(&registry, "v8_350_salts = [\"000102\"]\n").unwrap();
        let text = "# first\nv8_350_salts = [\"ABCDEF12\"]\n";
        let error = apply_archive_keys(&registry, text).unwrap_err();
        assert!(error.contains("line 2"), "{error}");
        assert!(!error.to_ascii_uppercase().contains("ABCDEF12"), "{error}");
        let error = apply_archive_keys(&registry, "v8_350_salts = [\"zz11\"]\n").unwrap_err();
        assert!(!error.contains("zz11"), "{error}");
        // A bad text leaves what was applied before in place.
        assert!(registry.has_custom_archive_keys());
    }

    #[test]
    fn a_dropped_game_with_a_locked_container_plays_once_the_passphrase_is_given() {
        use wolf_host::stub_container::{locked_container, registry};
        let archive = locked_container(&[("BGM/Song.ogg", b"OggS")], b"synthetic");
        let mut game = WebGame::with_registry(registry());
        game.take_entries(
            vec![
                "Game/Data/BasicData/Game.dat".into(),
                "Game/Data/SE.stub".into(),
            ],
            vec![vec![0], archive],
        )
        .unwrap();
        assert_eq!(game.needs_key(), true);
        assert!(game.refusal().is_some());

        // "synthetic" in hexadecimal.
        game.set_game_passphrase("73 79 6e 74 68 65 74 69 63")
            .unwrap();
        assert_eq!(game.refusal(), None);
        assert_eq!(game.needs_key(), false);
        let files = game.game_files().expect("files");
        assert_eq!(files.read("SE/BGM/Song.ogg"), Some(b"OggS".to_vec()));
    }

    #[test]
    fn a_dropped_folder_of_archives_the_registry_reads_is_taken() {
        let paths: Vec<String> = [
            "G/GamePro.exe",
            "G/Data/BasicData.data",
            "G/Data/MapData.data",
        ]
        .map(String::from)
        .to_vec();
        let payloads = vec![b"MZ".to_vec(), b"x".to_vec(), b"x".to_vec()];
        let registry = wolf_host::sideload::test_support::registry_reading("data");
        let mut game = WebGame::with_registry(registry);
        assert_eq!(game.take_entries(paths.clone(), payloads.clone()), Ok(2));
        let mut stock = WebGame::with_registry(ContainerRegistry::builtin());
        assert!(stock.take_entries(paths, payloads).is_err());
    }

    #[test]
    fn a_dropped_folder_of_a_renamed_protected_archive_is_refused() {
        let paths = vec!["G/GamePro.exe".to_owned(), "G/Data.assets".to_owned()];
        assert_eq!(
            WebGame::drop_refusal(paths).as_deref(),
            Some("This game uses WOLF RPG Editor Pro protection, which EasyWolf does not support.")
        );
        assert_eq!(WebGame::drop_refusal(vec!["G/Game.exe".to_owned()]), None);
    }

    #[test]
    fn loose_files_are_served_as_added() {
        let mut game = WebGame::new();
        game.add_file(r"BasicData\Game.dat", vec![1, 2]);
        let files = game.game_files().expect("files");
        assert_eq!(files.read("BasicData/Game.dat"), Some(vec![1, 2]));
    }

    #[test]
    fn a_dropped_container_is_mounted_below_the_loose_files() {
        use wolf_host::stub_container::{container, registry};
        let sound = "SE/Outside.ogg";
        let mut game = WebGame::with_registry(registry());
        game.add_file("BasicData/Game.dat", vec![1]);
        game.add_file("SE.stub", container(&[("Outside.ogg", b"OggS")]));
        let files = game.game_files().expect("files");
        assert!(
            files
                .read(sound)
                .expect("from SE.stub")
                .starts_with(b"OggS")
        );
        assert_eq!(files.read("BasicData/Game.dat"), Some(vec![1]));
        assert_eq!(files.read("SE/NoSuchSound.ogg"), None);
    }

    /// A UTF-8 `Game.dat` whose title is `title` (raw bytes, null-terminated).
    fn game_dat_titled(title: &[u8]) -> Vec<u8> {
        fn wolf_str(bytes: &[u8]) -> Vec<u8> {
            let mut out = u32::try_from(bytes.len()).unwrap().to_le_bytes().to_vec();
            out.extend_from_slice(bytes);
            out
        }
        let mut b = vec![0x00];
        b.extend_from_slice(&[0x57, 0x00, 0x00, 0x4F, 0x4C, 0x00, 0x46, 0x4D]);
        b.push(0x55);
        b.extend(5u32.to_le_bytes());
        b.extend([12, 0, 0, 0, 30]);
        b.extend(4u32.to_le_bytes());
        b.extend(wolf_str(title));
        b.extend(wolf_str(b"\0"));
        b.extend(wolf_str(&[0xFF, 0x80, 0x00]));
        b.extend(wolf_str(b"Font\0"));
        b.extend(1234u32.to_le_bytes());
        b.extend(0u32.to_le_bytes());
        b.extend(18u32.to_le_bytes());
        for i in 0..16u16 {
            b.extend(i.to_le_bytes());
        }
        b.extend(640u16.to_le_bytes());
        b.extend(480u16.to_le_bytes());
        b.extend(11u32.to_le_bytes());
        b.extend(22u32.to_le_bytes());
        b.extend([0xAA, 0xBB, 0xCC]);
        b.push(0xC4);
        b
    }

    #[test]
    fn a_game_with_an_empty_title_is_a_game_named_after_the_editor() {
        let mut game = WebGame::new();
        game.take_entries(
            vec!["Game/Data/BasicData/Game.dat".into()],
            vec![game_dat_titled(b"\0")],
        )
        .unwrap();
        assert_eq!(game.title().as_deref(), Some("WOLF RPG Editor"));
        assert_eq!(game.has_game(), true);
    }

    #[test]
    fn a_game_keeps_its_own_title() {
        let mut game = WebGame::new();
        game.take_entries(
            vec!["Game/Data/BasicData/Game.dat".into()],
            vec![game_dat_titled(b"Mine\0")],
        )
        .unwrap();
        assert_eq!(game.title().as_deref(), Some("Mine"));
        assert_eq!(game.has_game(), true);
    }

    #[test]
    fn a_drop_without_a_game_has_no_title_and_no_game() {
        let mut game = WebGame::new();
        game.take_entries(vec!["Game/Data/BasicData/Game.dat".into()], vec![vec![0]])
            .unwrap();
        assert_eq!(game.title(), None);
        assert_eq!(game.has_game(), false);
    }
}
