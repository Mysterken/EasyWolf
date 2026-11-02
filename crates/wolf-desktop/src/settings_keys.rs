// crates/wolf-desktop/src/settings_keys.rs
//! The keyboard side of the in-game settings modal.
//!
//! | Keys                      | Does                     |
//! | ------------------------- | ------------------------ |
//! | `F2`                      | opens and closes it      |
//! | Arrow keys                | move between rows, adjust |
//! | Enter / Space / Z         | confirm                  |
//! | Escape / X                | back (close)             |
//! | Tab / Page Down           | next tab                 |
//! | Page Up                   | previous tab             |
//! | Delete / R                | reset the tab to defaults |

use winit::keyboard::KeyCode;
use wolf_host::SettingsNav;

/// Whether `code` opens and closes the settings modal.
pub fn is_toggle_key(code: KeyCode) -> bool {
    code == KeyCode::F2
}

/// The modal input `code` is while the modal is open.
pub fn nav_key(code: KeyCode) -> Option<SettingsNav> {
    Some(match code {
        KeyCode::ArrowUp => SettingsNav::Up,
        KeyCode::ArrowDown => SettingsNav::Down,
        KeyCode::ArrowLeft => SettingsNav::Left,
        KeyCode::ArrowRight => SettingsNav::Right,
        KeyCode::Enter | KeyCode::NumpadEnter | KeyCode::Space | KeyCode::KeyZ => {
            SettingsNav::Confirm
        }
        KeyCode::Escape | KeyCode::KeyX => SettingsNav::Back,
        KeyCode::Tab | KeyCode::PageDown => SettingsNav::NextTab,
        KeyCode::PageUp => SettingsNav::PrevTab,
        KeyCode::Delete | KeyCode::KeyR => SettingsNav::ResetDefaults,
        _ => return None,
    })
}

/// Whether holding the key for `nav` repeats it: the arrows do (a slider is held to its end),
/// the rest act once per press.
pub fn repeats(nav: SettingsNav) -> bool {
    matches!(
        nav,
        SettingsNav::Up | SettingsNav::Down | SettingsNav::Left | SettingsNav::Right
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn f2_alone_toggles() {
        assert!(is_toggle_key(KeyCode::F2));
        for code in [KeyCode::F1, KeyCode::F3, KeyCode::Escape, KeyCode::KeyZ] {
            assert!(!is_toggle_key(code));
        }
    }

    #[test]
    fn keys_map_to_the_modal_inputs() {
        let table = [
            (KeyCode::ArrowUp, SettingsNav::Up),
            (KeyCode::ArrowDown, SettingsNav::Down),
            (KeyCode::ArrowLeft, SettingsNav::Left),
            (KeyCode::ArrowRight, SettingsNav::Right),
            (KeyCode::Enter, SettingsNav::Confirm),
            (KeyCode::NumpadEnter, SettingsNav::Confirm),
            (KeyCode::Space, SettingsNav::Confirm),
            (KeyCode::KeyZ, SettingsNav::Confirm),
            (KeyCode::Escape, SettingsNav::Back),
            (KeyCode::KeyX, SettingsNav::Back),
            (KeyCode::Tab, SettingsNav::NextTab),
            (KeyCode::PageDown, SettingsNav::NextTab),
            (KeyCode::PageUp, SettingsNav::PrevTab),
            (KeyCode::Delete, SettingsNav::ResetDefaults),
            (KeyCode::KeyR, SettingsNav::ResetDefaults),
        ];
        for (code, nav) in table {
            assert_eq!(nav_key(code), Some(nav), "{code:?}");
        }
        for code in [
            KeyCode::KeyW,
            KeyCode::KeyC,
            KeyCode::F1,
            KeyCode::ShiftLeft,
        ] {
            assert_eq!(nav_key(code), None, "{code:?}");
        }
    }

    #[test]
    fn only_the_arrows_repeat() {
        for nav in [
            SettingsNav::Up,
            SettingsNav::Down,
            SettingsNav::Left,
            SettingsNav::Right,
        ] {
            assert!(repeats(nav));
        }
        for nav in [
            SettingsNav::Confirm,
            SettingsNav::Back,
            SettingsNav::NextTab,
            SettingsNav::PrevTab,
            SettingsNav::ResetDefaults,
        ] {
            assert!(!repeats(nav));
        }
    }
}
