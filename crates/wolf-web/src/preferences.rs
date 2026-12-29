//! The player's settings in the browser: where they are kept (`localStorage`, one entry), the keys
//! that drive the in-game settings modal, and how the settings dress the page's touch gamepad.
//! Everything here is plain data in and out, so it runs under `cargo test` like the rest.

use wolf_host::pack_config::{PadButtonLayout, SettingsPolicy, TouchLayoutConfig};
use wolf_host::{ButtonLayout, DpadStyle, PadLayout, PlayerSettings, SettingsNav};

use crate::folder::SaveStore;

/// The `localStorage` entry that holds the settings, in the text format of
/// [`PlayerSettings::to_text`].
pub const SETTINGS_KEY: &str = "easywolf:settings";

/// The settings kept in `store`; the defaults when there is no store, no entry, or an entry that
/// is no use. A value out of range is clamped by [`PlayerSettings::parse`], never an error.
pub fn load_settings(store: Option<&dyn SaveStore>) -> PlayerSettings {
    store
        .and_then(|store| store.get(SETTINGS_KEY))
        .map_or_else(PlayerSettings::default, |text| PlayerSettings::parse(&text))
}

/// [`load_settings`] for a game with a pack manifest: the manifest's defaults, the stored entry
/// over them, the manifest's locks over all ([`SettingsPolicy::resolve_settings`]). An unpackaged
/// policy reads the entry as [`load_settings`] does.
pub fn load_settings_with(
    store: Option<&dyn SaveStore>,
    policy: &SettingsPolicy,
) -> PlayerSettings {
    let text = store.and_then(|store| store.get(SETTINGS_KEY));
    policy.resolve_settings(text.as_deref())
}

/// Keeps `settings` in `store`; false when the store refuses (full, or private browsing).
pub fn save_settings(store: &dyn SaveStore, settings: &PlayerSettings) -> bool {
    store.set(SETTINGS_KEY, &settings.to_text())
}

/// Whether the key at DOM `code` opens and closes the settings modal.
pub fn is_settings_toggle(code: &str) -> bool {
    code == "F2"
}

/// What the open modal does for the key at DOM `code`.
pub fn settings_nav(code: &str) -> Option<SettingsNav> {
    Some(match code {
        "ArrowUp" => SettingsNav::Up,
        "ArrowDown" => SettingsNav::Down,
        "ArrowLeft" => SettingsNav::Left,
        "ArrowRight" => SettingsNav::Right,
        "Enter" | "NumpadEnter" | "Space" | "KeyZ" => SettingsNav::Confirm,
        "Escape" | "KeyX" => SettingsNav::Back,
        "Tab" | "PageDown" => SettingsNav::NextTab,
        "PageUp" => SettingsNav::PrevTab,
        "Delete" | "KeyR" => SettingsNav::ResetDefaults,
        _ => return None,
    })
}

/// Whether the buzz is made for `ticks` ticks of the touch selection: some were made and the
/// player has haptics on.
pub const fn wants_buzz(ticks: u32, enabled: bool) -> bool {
    ticks > 0 && enabled
}

/// The opacity at which the page's gamepad has always been drawn.
const DEFAULT_OPACITY: f32 = 0.5;

/// How the settings dress the touch gamepad: the page's style sheet reads these as custom
/// properties and attributes of the root element.
#[derive(Debug, Clone, PartialEq)]
pub struct PadLook {
    /// What the style sheet's translucent fills are multiplied by: 1 at the default opacity.
    pub alpha: f32,
    /// What the gamepad's size is multiplied by.
    pub scale: f32,
    /// Whether the pad is mirrored for left-handed play.
    pub left_handed: bool,
    /// Whether Confirm and Cancel stand in each other's place ("Confirm on the right").
    pub confirm_right: bool,
    /// Where the pad's controls sit on screen.
    pub layout: PadLayout,
    /// The directional control the D-pad takes the shape of, or none.
    pub style: DpadStyle,
    /// The action buttons the pack names (`pad_buttons`); [`PadButtonLayout::Auto`] draws all four,
    /// as the page always has (the browser has no controls scan to narrow them).
    pub buttons: PadButtonLayout,
    /// The pack's offsets for the D-pad and the buttons, and the buttons' shape
    /// ([`SettingsPolicy::controls`]); none, and a diamond, for a game with no pack.
    pub touch_layout: TouchLayoutConfig,
}

impl PadLook {
    /// The look of the player's settings while no game runs.
    pub fn from_settings(settings: &PlayerSettings) -> Self {
        Self::for_game(settings, 4)
    }

    /// Reads the look from the player's settings, for a game whose hero moves in
    /// `hero_directions` directions, replacing non-finite numbers with defaults.
    pub fn for_game(settings: &PlayerSettings, hero_directions: u8) -> Self {
        let finite = |value: f32, fallback: f32| if value.is_finite() { value } else { fallback };
        Self {
            alpha: finite(settings.pad_opacity, DEFAULT_OPACITY).clamp(0.0, 1.0) / DEFAULT_OPACITY,
            scale: finite(settings.pad_scale, 1.0).clamp(0.1, 3.0),
            left_handed: settings.left_handed,
            confirm_right: settings.button_layout == ButtonLayout::ConfirmRight,
            layout: settings.pad_layout,
            style: settings.dpad_style.for_hero_directions(hero_directions),
            buttons: PadButtonLayout::Auto,
            touch_layout: TouchLayoutConfig::default(),
        }
    }

    /// This look with the action buttons of `buttons` ([`SettingsPolicy::controls`]).
    #[must_use]
    pub fn with_buttons(self, buttons: PadButtonLayout) -> Self {
        Self { buttons, ..self }
    }

    /// This look with the pack's touch layout (`SettingsPolicy::controls().touch_layout()`), its
    /// offsets held within range.
    #[must_use]
    pub fn with_touch_layout(self, touch_layout: TouchLayoutConfig) -> Self {
        Self {
            touch_layout: touch_layout.sanitized(),
            ..self
        }
    }

    /// Whether the D-pad and the buttons show: the off layout leaves every finger to the game.
    pub fn shows_controls(&self) -> bool {
        self.layout == PadLayout::Classic
    }

    /// Whether the directional control shows: the gamepad does, and the style is not drag to walk.
    pub fn shows_dpad(&self) -> bool {
        self.shows_controls() && self.style.shows_dpad()
    }

    /// The attribute `data-dpad-style` of the root element.
    pub fn style_name(&self) -> &'static str {
        self.style.as_text()
    }

    /// The custom properties for the root element, as `(name, value)`. The four offsets are
    /// fractions of the style sheet's `--pad-unit`: `x` inward from the control's own edge, `y`
    /// upward from the bottom edge, so the left-handed mirror is the style sheet's.
    pub fn properties(&self) -> [(&'static str, String); 6] {
        let [dpad_x, dpad_y] = self.touch_layout.dpad_offset;
        let [buttons_x, buttons_y] = self.touch_layout.buttons_offset;
        [
            ("--pad-alpha", format!("{:.3}", self.alpha)),
            ("--pad-scale", format!("{:.3}", self.scale)),
            ("--pad-dpad-dx", format!("{dpad_x:.4}")),
            ("--pad-dpad-dy", format!("{dpad_y:.4}")),
            ("--pad-buttons-dx", format!("{buttons_x:.4}")),
            ("--pad-buttons-dy", format!("{buttons_y:.4}")),
        ]
    }

    /// The attribute `data-pad-arrangement` of the root element: the shape of the buttons
    /// (`diamond`, `arc`, `row`), which the style sheet lays them out by.
    pub fn arrangement_name(&self) -> &'static str {
        self.touch_layout.button_arrangement.name()
    }

    /// The attribute `data-pad-buttons` of the root element: the manifest's spelling of the
    /// layout, which the style sheet hides the buttons by.
    pub fn buttons_name(&self) -> &'static str {
        self.buttons.name()
    }

    /// Whether the pad draws the touch `button` (`confirm`, `cancel`, `sub`, `dash`; the
    /// directions always show). Auto and the classic cluster draw all four; two buttons are
    /// Confirm and Cancel, three add Sub, four add the fourth. The style sheet hides the same
    /// ones by [`Self::buttons_name`].
    pub fn shows_button(&self, button: &str) -> bool {
        match button {
            "sub" => self.buttons != PadButtonLayout::Two,
            "dash" => !matches!(self.buttons, PadButtonLayout::Two | PadButtonLayout::Three),
            _ => true,
        }
    }

    /// The attribute `data-pad-layout` of the root element.
    pub fn layout_name(&self) -> &'static str {
        match self.layout {
            PadLayout::Classic => "classic",
            PadLayout::Off => "off",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use std::cell::RefCell;
    use std::collections::HashMap;

    #[derive(Debug, Default)]
    struct Memory {
        values: RefCell<HashMap<String, String>>,
        full: bool,
    }

    impl SaveStore for Memory {
        fn get(&self, key: &str) -> Option<String> {
            self.values.borrow().get(key).cloned()
        }

        fn set(&self, key: &str, value: &str) -> bool {
            if self.full {
                return false;
            }
            self.values
                .borrow_mut()
                .insert(key.to_owned(), value.to_owned());
            true
        }

        fn keys(&self) -> Vec<String> {
            self.values.borrow().keys().cloned().collect()
        }
    }

    #[test]
    fn settings_saved_in_the_store_are_read_back() {
        let store = Memory::default();
        let settings = PlayerSettings {
            master_volume: 40,
            left_handed: true,
            haptics: false,
            pad_layout: PadLayout::Off,
            ..PlayerSettings::default()
        };
        assert!(save_settings(&store, &settings));
        assert!(store.get(SETTINGS_KEY).is_some());
        assert_eq!(load_settings(Some(&store)), settings);
    }

    #[test]
    fn no_store_no_entry_or_a_corrupt_entry_gives_the_defaults() {
        assert_eq!(load_settings(None), PlayerSettings::default());
        let store = Memory::default();
        assert_eq!(load_settings(Some(&store)), PlayerSettings::default());
        store.set(SETTINGS_KEY, "\u{0}\u{1}not a settings file");
        assert_eq!(load_settings(Some(&store)), PlayerSettings::default());
        // A number out of range is clamped, a nonsense one is the default.
        store.set(SETTINGS_KEY, "master_volume=900\nbgm_volume=loud\n");
        let loaded = load_settings(Some(&store));
        assert_eq!(loaded.master_volume, 100);
        assert_eq!(loaded.bgm_volume, PlayerSettings::default().bgm_volume);
    }

    #[test]
    fn a_packaged_game_reads_the_entry_between_the_manifests_defaults_and_locks() {
        use wolf_host::pack_config::{PackConfig, TargetPlatform};
        let manifest = "preset = \"full\"\n[defaults]\nmaster_volume = 40\nse_volume = 30\n\
                        [platform.web.locked]\nbgm_volume = 10\n";
        let policy = PackConfig::parse(manifest).resolve(TargetPlatform::Web);
        let fresh = load_settings_with(None, &policy);
        assert_eq!(
            (fresh.master_volume, fresh.se_volume, fresh.bgm_volume),
            (40, 30, 10)
        );
        let store = Memory::default();
        store.set(SETTINGS_KEY, "se_volume=55\nbgm_volume=90\n");
        let saved = load_settings_with(Some(&store), &policy);
        assert_eq!(
            (saved.master_volume, saved.se_volume, saved.bgm_volume),
            (40, 55, 10),
            "the player's choice over a default, never over a lock"
        );
        let unpackaged = SettingsPolicy::unpackaged(TargetPlatform::Web);
        assert_eq!(
            load_settings_with(Some(&store), &unpackaged),
            load_settings(Some(&store))
        );
    }

    #[test]
    fn a_full_store_refuses_the_save_and_the_settings_stay_in_use() {
        let store = Memory {
            full: true,
            ..Memory::default()
        };
        assert!(!save_settings(&store, &PlayerSettings::default()));
        assert_eq!(load_settings(Some(&store)), PlayerSettings::default());
    }

    #[test]
    fn unknown_lines_of_a_newer_version_survive_a_round_trip() {
        let store = Memory::default();
        store.set(SETTINGS_KEY, "future_option=7\nhaptics=false\n");
        let loaded = load_settings(Some(&store));
        assert!(!loaded.haptics);
        assert!(save_settings(&store, &loaded));
        assert!(store.get(SETTINGS_KEY).unwrap().contains("future_option=7"));
    }

    #[test]
    fn the_modal_keys() {
        assert!(is_settings_toggle("F2"));
        assert!(!is_settings_toggle("F1"));
        assert_eq!(settings_nav("ArrowUp"), Some(SettingsNav::Up));
        assert_eq!(settings_nav("Enter"), Some(SettingsNav::Confirm));
        assert_eq!(settings_nav("Escape"), Some(SettingsNav::Back));
        assert_eq!(settings_nav("Tab"), Some(SettingsNav::NextTab));
        assert_eq!(settings_nav("PageUp"), Some(SettingsNav::PrevTab));
        assert_eq!(settings_nav("Delete"), Some(SettingsNav::ResetDefaults));
        assert_eq!(settings_nav("KeyQ"), None);
    }

    #[test]
    fn haptics_buzz_only_when_on_and_a_tick_was_made() {
        assert!(wants_buzz(1, true));
        assert!(!wants_buzz(0, true));
        assert!(!wants_buzz(3, false));
    }

    #[test]
    fn the_default_pad_look_is_the_look_the_page_always_had() {
        let look = PadLook::from_settings(&PlayerSettings::default());
        assert_eq!(look.alpha, 1.0);
        assert_eq!(look.scale, 1.0);
        assert!(!look.left_handed);
        assert!(look.shows_controls());
        assert_eq!(look.layout_name(), "classic");
        assert_eq!(look.style_name(), "automatic");
        assert!(look.shows_dpad());
    }

    #[test]
    fn the_automatic_pad_looks_like_the_way_the_game_moves() {
        let settings = PlayerSettings::default();
        assert_eq!(PadLook::for_game(&settings, 8).style_name(), "octagon_8way");
        assert_eq!(PadLook::for_game(&settings, 4).style_name(), "automatic");
        let chosen = PlayerSettings {
            dpad_style: DpadStyle::Cross4Way,
            ..PlayerSettings::default()
        };
        assert_eq!(PadLook::for_game(&chosen, 8).style_name(), "cross_4way");
    }

    #[test]
    fn each_dpad_style_names_itself_for_the_style_sheet() {
        for (style, name, shows) in [
            (DpadStyle::Cross4Way, "cross_4way", true),
            (DpadStyle::Octagon8Way, "octagon_8way", true),
            (DpadStyle::Joystick, "joystick", true),
            (DpadStyle::DynamicJoystick, "dynamic_joystick", false),
        ] {
            let look = PadLook::from_settings(&PlayerSettings {
                dpad_style: style,
                ..PlayerSettings::default()
            });
            assert_eq!(look.style_name(), name);
            assert_eq!(look.shows_dpad(), shows, "{name}");
            // The buttons stay whatever the style says.
            assert!(look.shows_controls(), "{name}");
        }
    }

    #[test]
    fn the_dpad_goes_with_the_gamepad_when_it_is_off() {
        let look = PadLook::from_settings(&PlayerSettings {
            pad_layout: PadLayout::Off,
            dpad_style: DpadStyle::Joystick,
            ..PlayerSettings::default()
        });
        assert!(!look.shows_dpad());
        assert_eq!(look.style_name(), "joystick");
    }

    #[test]
    fn a_changed_style_is_a_changed_look() {
        let cross = PadLook::from_settings(&PlayerSettings::default());
        let stick = PadLook::from_settings(&PlayerSettings {
            dpad_style: DpadStyle::Joystick,
            ..PlayerSettings::default()
        });
        assert_ne!(cross, stick, "dress_pad redresses on a different look");
    }

    #[test]
    fn opacity_scale_side_and_layout_dress_the_pad() {
        let settings = PlayerSettings {
            pad_opacity: 1.0,
            pad_scale: 1.5,
            left_handed: true,
            button_layout: ButtonLayout::ConfirmRight,
            pad_layout: PadLayout::Off,
            ..PlayerSettings::default()
        };
        let look = PadLook::from_settings(&settings);
        assert_eq!(look.alpha, 2.0);
        assert_eq!(look.scale, 1.5);
        assert!(look.left_handed);
        assert!(look.confirm_right);
        assert!(!look.shows_controls());
        assert_eq!(look.layout_name(), "off");
        assert_eq!(
            look.properties(),
            [
                ("--pad-alpha", "2.000".to_owned()),
                ("--pad-scale", "1.500".to_owned()),
                ("--pad-dpad-dx", "0.0000".to_owned()),
                ("--pad-dpad-dy", "0.0000".to_owned()),
                ("--pad-buttons-dx", "0.0000".to_owned()),
                ("--pad-buttons-dy", "0.0000".to_owned()),
            ]
        );
        assert_eq!(look.arrangement_name(), "diamond");
    }

    #[test]
    fn a_pad_value_that_is_no_number_falls_back() {
        let settings = PlayerSettings {
            pad_opacity: f32::NAN,
            pad_scale: f32::INFINITY,
            ..PlayerSettings::default()
        };
        let look = PadLook::from_settings(&settings);
        assert_eq!(look.alpha, 1.0);
        assert_eq!(look.scale, 1.0);
    }

    fn pack_look(manifest: &str) -> PadLook {
        use wolf_host::pack_config::{PackConfig, TargetPlatform};
        let policy = PackConfig::parse(manifest).resolve(TargetPlatform::Web);
        PadLook::from_settings(&load_settings_with(None, &policy))
            .with_buttons(policy.controls().pad_buttons())
    }

    #[test]
    fn an_unpackaged_pad_draws_all_four_buttons() {
        let look = PadLook::from_settings(&PlayerSettings::default());
        assert_eq!(look.buttons_name(), "auto");
        for button in ["confirm", "cancel", "sub", "dash", "up", "left"] {
            assert!(look.shows_button(button), "{button}");
        }
    }

    #[test]
    fn a_packs_button_layout_narrows_the_pad() {
        let shown = |layout: &str| {
            let look = pack_look(&format!("[controls]\npad_buttons = \"{layout}\"\n"));
            let names = ["confirm", "cancel", "sub", "dash"];
            (
                look.buttons_name(),
                names.map(|button| look.shows_button(button)),
            )
        };
        assert_eq!(shown("two"), ("two", [true, true, false, false]));
        assert_eq!(shown("three"), ("three", [true, true, true, false]));
        assert_eq!(shown("four"), ("four", [true; 4]));
        assert_eq!(shown("classic"), ("classic", [true; 4]));
        assert_eq!(shown("auto"), ("auto", [true; 4]));
        // The directions never go.
        assert!(pack_look("[controls]\npad_buttons = \"two\"\n").shows_button("up"));
    }

    #[test]
    fn the_web_table_names_the_web_buttons() {
        let look = pack_look(
            "[controls]\npad_buttons = \"four\"\n[platform.web.controls]\npad_buttons = \"two\"\n",
        );
        assert_eq!(look.buttons_name(), "two");
        let look = pack_look("[platform.android.controls]\npad_buttons = \"two\"\n");
        assert_eq!(
            look.buttons_name(),
            "auto",
            "the phone's table is not the page's"
        );
    }

    #[test]
    fn touch_only_and_mouse_direct_take_the_pad_off_the_page() {
        for mode in ["touch_only", "mouse_direct"] {
            let look = pack_look(&format!("[controls]\nmode = \"{mode}\"\n"));
            assert_eq!(look.layout_name(), "off", "{mode}");
            assert!(!look.shows_controls() && !look.shows_dpad(), "{mode}");
        }
        let hybrid = pack_look("[controls]\nmode = \"hybrid\"\n");
        assert_eq!(hybrid.layout_name(), "classic");
    }

    #[test]
    fn mouse_direct_turns_the_tap_heuristics_off_on_the_web() {
        use wolf_host::pack_config::{PackConfig, TargetPlatform};
        let policy =
            PackConfig::parse("[controls]\nmode = \"mouse_direct\"\n").resolve(TargetPlatform::Web);
        let settings = load_settings_with(None, &policy);
        assert!(
            !settings.tap_assist
                && !settings.tap_to_walk
                && !settings.tap_to_interact
                && !settings.probe_taps
        );
    }

    fn touch_look(manifest: &str) -> PadLook {
        use wolf_host::pack_config::{PackConfig, TargetPlatform};
        let policy = PackConfig::parse(manifest).resolve(TargetPlatform::Web);
        PadLook::from_settings(&load_settings_with(None, &policy))
            .with_touch_layout(*policy.controls().touch_layout())
    }

    fn property(look: &PadLook, name: &str) -> String {
        look.properties()
            .into_iter()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| value)
            .unwrap_or_default()
    }

    #[test]
    fn a_pack_touch_layout_reaches_the_page_as_offsets_and_a_shape() {
        let look = touch_look(
            "[controls.touch_layout]\ndpad_offset = [0.05, 0.02]\nbuttons_offset = [-0.04, 0.1]\n\
             button_arrangement = \"arc\"\n",
        );
        assert_eq!(property(&look, "--pad-dpad-dx"), "0.0500");
        assert_eq!(property(&look, "--pad-dpad-dy"), "0.0200");
        assert_eq!(property(&look, "--pad-buttons-dx"), "-0.0400");
        assert_eq!(property(&look, "--pad-buttons-dy"), "0.1000");
        assert_eq!(look.arrangement_name(), "arc");
    }

    #[test]
    fn the_web_table_wins_over_the_base_for_the_touch_layout() {
        let look = touch_look(
            "[controls.touch_layout]\nbutton_arrangement = \"row\"\n\
             [platform.web.controls.touch_layout]\nbutton_arrangement = \"arc\"\n",
        );
        assert_eq!(look.arrangement_name(), "arc");
        let look = touch_look(
            "[controls.touch_layout]\nbutton_arrangement = \"row\"\n\
             [platform.android.controls.touch_layout]\nbutton_arrangement = \"arc\"\n",
        );
        assert_eq!(
            look.arrangement_name(),
            "row",
            "the phone's table is not the page's"
        );
    }

    #[test]
    fn an_unpackaged_page_has_no_offset_and_a_diamond() {
        let look = PadLook::from_settings(&PlayerSettings::default());
        assert_eq!(look.arrangement_name(), "diamond");
        for name in [
            "--pad-dpad-dx",
            "--pad-dpad-dy",
            "--pad-buttons-dx",
            "--pad-buttons-dy",
        ] {
            assert_eq!(property(&look, name), "0.0000", "{name}");
        }
    }

    #[test]
    fn an_offset_out_of_range_is_held_to_the_manifest_limit_and_never_written_negative_zero() {
        let wild = PadLook::from_settings(&PlayerSettings::default()).with_touch_layout(
            TouchLayoutConfig {
                dpad_offset: [9.0, -0.0],
                buttons_offset: [f32::NAN, -9.0],
                ..TouchLayoutConfig::default()
            },
        );
        assert_eq!(property(&wild, "--pad-dpad-dx"), "0.2000");
        assert_eq!(property(&wild, "--pad-dpad-dy"), "0.0000");
        assert_eq!(property(&wild, "--pad-buttons-dx"), "0.0000");
        assert_eq!(property(&wild, "--pad-buttons-dy"), "-0.2000");
    }

    #[test]
    fn a_new_touch_layout_makes_a_different_look_so_the_page_is_dressed_again() {
        let plain = PadLook::from_settings(&PlayerSettings::default());
        let moved = plain.clone().with_touch_layout(TouchLayoutConfig {
            buttons_offset: [0.0, 0.05],
            ..TouchLayoutConfig::default()
        });
        assert_ne!(plain, moved);
    }
}
