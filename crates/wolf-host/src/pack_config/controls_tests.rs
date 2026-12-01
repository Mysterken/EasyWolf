// crates/wolf-host/src/pack_config/controls_tests.rs
//! The `[controls]` tables: reading and writing them, the control modes' effect on the settings,
//! the keyboard rules and the pack-time check. Synthetic manifests only (Tier 1).

use pretty_assertions::assert_eq;
use wolf_core::{InputSnapshot, KeyRequirements, KeyboardKeys, QuickKey, dik_name};

use super::*;
use crate::settings::{PadLayout, PlayerSettings};

const DESKTOP: TargetPlatform = TargetPlatform::Desktop;
const ANDROID: TargetPlatform = TargetPlatform::Android;
const WEB: TargetPlatform = TargetPlatform::Web;

const DIK_Q: u8 = 0x10;
const DIK_W: u8 = 0x11;
const DIK_E: u8 = 0x12;
const DIK_A: u8 = 0x1E;
const DIK_S: u8 = 0x1F;
const DIK_D: u8 = 0x20;
const DIK_M: u8 = 0x32;
const DIK_TAB: u8 = 0x0F;
const DIK_LSHIFT: u8 = 0x2A;
const DIK_LCTRL: u8 = 0x1D;

/// The example of the specification.
const EXAMPLE: &str = r#"
schema = 1
preset = "commercial"

[controls]
mode = "hybrid"
wasd_movement = true
pad_buttons = "three"
quick_bar_keys = ["ctrl", "sub", "Q", "M"]
quick_bar_fast_forward = false

[controls.labels]
confirm = "Interact"
cancel = "Menu"
sub = "Dash"
dash = "Run"

[controls.keys]
E = "confirm"
Q = "cancel"
LShift = "sub"
Tab = "M"

[platform.android.controls]
mode = "touch_only"
pad_buttons = "two"
quick_bar_keys = ["sub", "M"]

[platform.desktop.controls]
wasd_movement = true
"#;

fn policy(manifest: &str, platform: TargetPlatform) -> SettingsPolicy {
    PackConfig::parse(manifest).resolve(platform)
}

fn keys_held(codes: &[u8]) -> InputSnapshot {
    let mut snapshot = InputSnapshot::default();
    for &code in codes {
        snapshot.keys.set(code, true);
    }
    snapshot
}

#[test]
fn key_names_are_read_in_any_letter_case() {
    for (name, dik) in [
        ("A", 0x1E),
        ("z", 0x2C),
        ("1", 0x02),
        ("0", 0x0B),
        ("F1", 0x3B),
        ("f10", 0x44),
        ("F11", 0x57),
        ("F12", 0x58),
        ("Space", 0x39),
        ("Enter", 0x1C),
        ("Escape", 0x01),
        ("Esc", 0x01),
        ("Tab", 0x0F),
        ("Backspace", 0x0E),
        ("LShift", 0x2A),
        ("Shift", 0x2A),
        ("RShift", 0x36),
        ("LControl", 0x1D),
        ("LCtrl", 0x1D),
        ("Ctrl", 0x1D),
        ("RControl", 0x9D),
        ("RCtrl", 0x9D),
        ("LAlt", 0x38),
        ("Alt", 0x38),
        ("RAlt", 0xB8),
        ("ArrowUp", 0xC8),
        ("Up", 0xC8),
        ("arrowdown", 0xD0),
        ("Down", 0xD0),
        ("ArrowLeft", 0xCB),
        ("Left", 0xCB),
        ("ArrowRight", 0xCD),
        ("Right", 0xCD),
        (" q ", 0x10),
        ("KeyQ", 0x10),
        ("0x1E", 0x1E),
    ] {
        assert_eq!(parse_dik_name(name), Some(dik), "{name:?}");
    }
    for name in [
        "", "Nope", "F13x", "P4", "0x00", "0x1G", "0x100", "ctrl alt",
    ] {
        assert_eq!(parse_dik_name(name), None, "{name:?}");
    }
}

#[test]
fn every_letter_and_digit_has_its_own_code() {
    let letters: Vec<u8> = ('A'..='Z')
        .map(|c| parse_dik_name(&c.to_string()).unwrap())
        .collect();
    let digits: Vec<u8> = ('0'..='9')
        .map(|c| parse_dik_name(&c.to_string()).unwrap())
        .collect();
    let mut all = [letters, digits].concat();
    all.sort_unstable();
    all.dedup();
    assert_eq!(all.len(), 36);
}

#[test]
fn the_example_of_the_specification_is_read() {
    let config = PackConfig::parse(EXAMPLE);
    let controls = &config.base.controls;
    assert_eq!(controls.mode, Some(ControlMode::Hybrid));
    assert_eq!(controls.wasd_movement, Some(true));
    assert_eq!(controls.pad_buttons, Some(PadButtonLayout::Three));
    assert_eq!(controls.quick_bar_fast_forward, Some(false));
    assert_eq!(
        controls.quick_bar_keys,
        Some(vec![
            QuickKey::Ctrl,
            QuickKey::Sub,
            QuickKey::Keyboard(DIK_Q),
            QuickKey::Keyboard(DIK_M),
        ])
    );
    assert_eq!(controls.labels.confirm.as_deref(), Some("Interact"));
    assert_eq!(controls.labels.dash.as_deref(), Some("Run"));
    assert_eq!(
        controls.keys,
        [
            (DIK_TAB, KeyTarget::Dik(DIK_M)),
            (DIK_Q, KeyTarget::Cancel),
            (DIK_E, KeyTarget::Confirm),
            (DIK_LSHIFT, KeyTarget::Sub),
        ]
    );
    assert_eq!(config.android.controls.mode, Some(ControlMode::TouchOnly));
    assert_eq!(config.desktop.controls.wasd_movement, Some(true));
    assert!(config.web.controls.is_empty());
}

#[test]
fn a_platform_overrides_the_base_field_by_field() {
    let config = PackConfig::parse(EXAMPLE);
    let desktop = config.resolve(DESKTOP);
    let android = config.resolve(ANDROID);
    let web = config.resolve(WEB);
    assert_eq!(desktop.controls().mode(), Some(ControlMode::Hybrid));
    assert_eq!(android.controls().mode(), Some(ControlMode::TouchOnly));
    assert_eq!(web.controls().mode(), Some(ControlMode::Hybrid));
    assert!(web.controls().wasd_movement() && desktop.controls().wasd_movement());
    assert_eq!(android.controls().pad_buttons(), PadButtonLayout::Two);
    assert_eq!(web.controls().pad_buttons(), PadButtonLayout::Three);
    assert_eq!(
        android.controls().quick_bar_keys(),
        Some(&[QuickKey::Sub, QuickKey::Keyboard(DIK_M)][..])
    );
    // The labels and remaps the platform does not mention stay.
    assert_eq!(android.controls().labels().cancel.as_deref(), Some("Menu"));
    assert_eq!(android.controls().key_remaps().len(), 4);
    assert_eq!(android.controls().quick_bar_fast_forward(), Some(false));
}

#[test]
fn a_manifest_without_controls_changes_nothing() {
    let policy = policy("preset = \"minimal\"\n", DESKTOP);
    let controls = policy.controls();
    assert_eq!(controls.mode(), None);
    assert!(!controls.wasd_movement());
    assert_eq!(controls.pad_buttons(), PadButtonLayout::Auto);
    assert_eq!(controls.quick_bar_keys(), None);
    assert_eq!(controls.quick_bar_fast_forward(), None);
    assert_eq!(controls.labels(), &ActionLabels::default());
    assert!(controls.key_remaps().is_empty());
    assert!(!controls.has_key_rules());
    assert_eq!(*controls, ControlsPolicy::default());
    let unpackaged = SettingsPolicy::unpackaged(ANDROID);
    assert_eq!(*unpackaged.controls(), ControlsPolicy::default());
    // And nothing is written for it.
    let text = PackConfig::parse("[ui]\nquick_bar = true\n").to_toml();
    assert!(!text.contains("controls"), "{text}");
}

#[test]
fn controls_round_trip_through_to_toml() {
    let mut config = PackConfig::parse(EXAMPLE);
    config.web.controls.quick_bar_keys = Some(Vec::new());
    config.web.controls.labels.set("confirm", "Talk \"now\"");
    config.desktop.controls.set_key_remap(DIK_W, KeyTarget::Up);
    config.android.controls.pad_buttons = Some(PadButtonLayout::Auto);
    let text = config.to_toml();
    assert_eq!(PackConfig::parse(&text), config, "{text}");
    assert_eq!(PackConfig::parse(&text).to_toml(), text, "deterministic");
    for table in [
        "[controls]",
        "[controls.labels]",
        "[controls.keys]",
        "[platform.android.controls]",
        "[platform.desktop.controls]",
        "[platform.desktop.controls.keys]",
        "[platform.web.controls.labels]",
    ] {
        assert!(text.contains(table), "{table} in\n{text}");
    }
    assert!(text.contains("quick_bar_keys = []"), "{text}");
}

#[test]
fn every_key_with_a_name_survives_a_round_trip() {
    let mut config = PackConfig::from_preset(PackPreset::Full);
    for dik in 1..=u8::MAX {
        config.base.controls.set_key_remap(dik, KeyTarget::Dik(dik));
    }
    let listed: Vec<QuickKey> = (1..=u8::MAX).map(QuickKey::Keyboard).collect();
    config.base.controls.quick_bar_keys = Some(listed);
    let text = config.to_toml();
    assert_eq!(PackConfig::parse(&text), config);
    // The names the engine shows are the ones written, where they read back.
    assert!(text.contains(&format!("{} = ", dik_name(DIK_A))), "{text}");
}

#[test]
fn the_other_spellings_of_the_manifest_are_read() {
    let text = "[controls]\nmode = \"TOUCH_ONLY\"\nwasd_movement = \"1\"\npad_buttons = \"Four\"\n\
                [controls.labels]\nconfirm = '  Use  '\n[controls.keys]\n\"e\" = \"Cancel\"\n\
                0x10 = \"UP\"\n";
    let controls = PackConfig::parse(text).base.controls;
    assert_eq!(controls.mode, Some(ControlMode::TouchOnly));
    assert_eq!(controls.wasd_movement, Some(true));
    assert_eq!(controls.pad_buttons, Some(PadButtonLayout::Four));
    assert_eq!(controls.labels.confirm.as_deref(), Some("Use"));
    assert_eq!(
        controls.keys,
        [(DIK_Q, KeyTarget::Up), (DIK_E, KeyTarget::Cancel)]
    );
    // Inline tables and dotted keys are the same tables.
    let inline = PackConfig::parse(
        "controls = { labels = { sub = \"Dash\" }, keys = { E = \"confirm\" } }\n\
         controls.mode = \"gamepad\"\n",
    );
    assert_eq!(inline.base.controls.labels.sub.as_deref(), Some("Dash"));
    assert_eq!(inline.base.controls.keys, [(DIK_E, KeyTarget::Confirm)]);
    assert_eq!(inline.base.controls.mode, Some(ControlMode::Gamepad));
}

#[test]
fn what_makes_no_sense_is_dropped_and_what_came_before_stays() {
    let controls = PackConfig::parse(
        "[controls]\nmode = \"hybrid\"\npad_buttons = \"three\"\nwasd_movement = true\n\
         quick_bar_keys = [\"M\"]\nquick_bar_fast_forward = true\n\
         mode = \"auto\"\npad_buttons = \"five\"\nwasd_movement = \"maybe\"\n\
         quick_bar_keys = [\"Nope\", \"P16\", \"P0\"]\nquick_bar_fast_forward = 7\n\
         [controls.labels]\nconfirm = \"Talk\"\nconfirm = \"\"\nbogus = \"x\"\nsub = 5\n\
         sub = [\"a\"]\n[controls.keys]\nNope = \"confirm\"\nE = \"nothing\"\nM = [\"up\"]\n\
         [controls.bogus]\nE = \"confirm\"\n",
    )
    .base
    .controls;
    assert_eq!(controls.mode, Some(ControlMode::Hybrid));
    assert_eq!(controls.pad_buttons, Some(PadButtonLayout::Three));
    assert_eq!(controls.wasd_movement, Some(true));
    assert_eq!(
        controls.quick_bar_keys,
        Some(vec![QuickKey::Keyboard(DIK_M)])
    );
    assert_eq!(controls.quick_bar_fast_forward, Some(true));
    assert_eq!(controls.labels.confirm.as_deref(), Some("Talk"));
    assert_eq!(controls.labels.sub.as_deref(), Some("5"));
    assert!(controls.keys.is_empty(), "{:?}", controls.keys);
}

#[test]
fn the_quick_bar_list_has_pad_buttons_and_may_be_empty() {
    let controls = PackConfig::parse(
        "[controls]\nquick_bar_keys = [\"p4\", \"P15\", \"Ctrl\", \"SUB\", \"LCtrl\", \"Tab\", \"Tab\"]\n",
    )
    .resolve(ANDROID);
    // Repeats go; Ctrl the quick key and LCtrl the key are two entries that hold the same key.
    assert_eq!(
        controls.controls().quick_bar_keys(),
        Some(
            &[
                QuickKey::PadButton(4),
                QuickKey::PadButton(15),
                QuickKey::Ctrl,
                QuickKey::Sub,
                QuickKey::Keyboard(DIK_LCTRL),
                QuickKey::Keyboard(DIK_TAB),
            ][..]
        )
    );
    let none = policy("[controls]\nquick_bar_keys = []\n", ANDROID);
    assert_eq!(none.controls().quick_bar_keys(), Some(&[][..]));
    // Too long a list is cut.
    let many: Vec<String> = (1..=15).map(|n| format!("\"P{n}\"")).collect();
    let long = policy(
        &format!("[controls]\nquick_bar_keys = [{}]\n", many.join(", ")),
        ANDROID,
    );
    assert_eq!(
        long.controls().quick_bar_keys().map(<[_]>::len),
        Some(MAX_QUICK_BAR_KEYS)
    );
}

#[test]
fn labels_are_trimmed_cut_and_cleaned() {
    assert_eq!(
        ActionLabels::sanitize("  Interact  ").as_deref(),
        Some("Interact")
    );
    assert_eq!(
        ActionLabels::sanitize("0123456789ABCDEFGHIJ").as_deref(),
        Some("0123456789ABCDEF")
    );
    assert_eq!(ActionLabels::sanitize("a\u{7}b\nc").as_deref(), Some("abc"));
    // The cut may leave a blank at the end.
    assert_eq!(
        ActionLabels::sanitize("0123456789ABCDE  FG").as_deref(),
        Some("0123456789ABCDE")
    );
    assert_eq!(
        ActionLabels::sanitize("日本語のラベル").as_deref(),
        Some("日本語のラベル")
    );
    assert_eq!(ActionLabels::sanitize("   \t"), None);
    assert_eq!(ActionLabels::sanitize(""), None);
    let mut labels = ActionLabels::default();
    assert!(labels.set("cancel", " Back "));
    assert!(!labels.set("cancel", "  "));
    assert!(!labels.set("jump", "Jump"));
    assert_eq!(labels.get("cancel"), Some("Back"));
    assert_eq!(labels.get("jump"), None);
    // A label put in the struct by hand is cleaned when the policy resolves.
    let mut config = PackConfig::default();
    config.base.controls.labels.confirm = Some("  Too long to be a label at all ".to_owned());
    config.base.controls.labels.sub = Some("   ".to_owned());
    let resolved = config.resolve(DESKTOP);
    let labels = resolved.controls().labels();
    assert_eq!(labels.confirm.as_deref(), Some("Too long to be a"));
    assert_eq!(labels.sub, None);
}

fn settings_of(manifest: &str, platform: TargetPlatform) -> (SettingsPolicy, PlayerSettings) {
    let policy = policy(manifest, platform);
    let settings = policy.resolve_settings(None);
    (policy, settings)
}

#[test]
fn hybrid_starts_with_the_pad_and_every_tap_help() {
    let (policy, settings) = settings_of("[controls]\nmode = \"hybrid\"\n", ANDROID);
    assert_eq!(settings.pad_layout, PadLayout::Classic);
    assert!(settings.tap_to_walk && settings.tap_to_interact && settings.tap_assist);
    // Defaults, not locks: the player may change them.
    assert!(!policy.is_locked("pad_layout") && !policy.is_locked("tap_to_walk"));
    let saved = policy.resolve_settings(Some("pad_layout=off\ntap_to_walk=0\n"));
    assert_eq!(saved.pad_layout, PadLayout::Off);
    assert!(!saved.tap_to_walk);
}

#[test]
fn gamepad_starts_with_the_pad_and_no_tap_walking() {
    let (policy, settings) = settings_of("[controls]\nmode = \"gamepad\"\n", ANDROID);
    assert_eq!(settings.pad_layout, PadLayout::Classic);
    assert!(!settings.tap_to_walk && !settings.tap_to_interact);
    // Tap assist is not the mode's to say: it keeps the engine's own default.
    assert_eq!(settings.tap_assist, PlayerSettings::default().tap_assist);
    assert!(!policy.is_locked("tap_to_walk"));
}

#[test]
fn touch_only_locks_the_pad_off_and_starts_with_tap_navigation() {
    let (policy, settings) = settings_of("[controls]\nmode = \"touch_only\"\n", ANDROID);
    assert_eq!(settings.pad_layout, PadLayout::Off);
    assert!(settings.tap_to_walk && settings.tap_to_interact && settings.tap_assist);
    assert_eq!(policy.locked_value("pad_layout"), Some("off"));
    assert!(!policy.is_locked("tap_to_walk"));
    // A save cannot bring the pad back, and the lock hides its row.
    assert_eq!(
        policy
            .resolve_settings(Some("pad_layout=classic\n"))
            .pad_layout,
        PadLayout::Off
    );
    assert!(!policy.is_setting_visible("pad_layout"));
}

#[test]
fn mouse_direct_locks_the_pad_and_every_tap_heuristic_off() {
    let (policy, settings) = settings_of("[controls]\nmode = \"mouse_direct\"\n", ANDROID);
    assert_eq!(settings.pad_layout, PadLayout::Off);
    assert!(!settings.tap_assist && !settings.tap_to_walk);
    assert!(!settings.tap_to_interact && !settings.probe_taps);
    for key in [
        "pad_layout",
        "tap_assist",
        "tap_to_walk",
        "tap_to_interact",
        "probe_taps",
    ] {
        assert!(policy.is_locked(key), "{key}");
        assert!(!policy.is_setting_visible(key), "{key}");
    }
    let saved = policy.resolve_settings(Some("tap_to_walk=1\ntap_assist=1\nprobe_taps=1\n"));
    assert!(!saved.tap_to_walk && !saved.tap_assist && !saved.probe_taps);
}

#[test]
fn what_the_manifest_says_itself_wins_over_the_mode() {
    // A default of its own lifts the mode's lock, as it lifts a preset's.
    let (policy, settings) = settings_of(
        "[controls]\nmode = \"mouse_direct\"\n[defaults]\ntap_assist = true\n\
         pad_layout = \"classic\"\n",
        ANDROID,
    );
    assert!(settings.tap_assist);
    assert_eq!(settings.pad_layout, PadLayout::Classic);
    assert!(!policy.is_locked("tap_assist") && !policy.is_locked("pad_layout"));
    assert!(policy.is_locked("tap_to_walk"), "the others stay locked");
    // An explicit lock is laid over the mode's.
    let (policy, settings) = settings_of(
        "[controls]\nmode = \"hybrid\"\n[locked]\ntap_to_walk = false\n\
         [platform.android.defaults]\ntap_to_interact = false\n",
        ANDROID,
    );
    assert!(!settings.tap_to_walk && !settings.tap_to_interact && settings.tap_assist);
    assert!(policy.is_locked("tap_to_walk"));
    // The same manifest elsewhere keeps the mode's value for what the platform overrode.
    assert!(
        settings_of(
            "[controls]\nmode = \"hybrid\"\n[platform.android.defaults]\n\
                         tap_to_interact = false\n",
            DESKTOP
        )
        .1
        .tap_to_interact
    );
}

#[test]
fn the_mode_is_per_platform() {
    let manifest = "[controls]\nmode = \"gamepad\"\n[platform.android.controls]\n\
                    mode = \"mouse_direct\"\n";
    assert_eq!(
        settings_of(manifest, DESKTOP).1.pad_layout,
        PadLayout::Classic
    );
    assert_eq!(settings_of(manifest, WEB).1.pad_layout, PadLayout::Classic);
    assert_eq!(settings_of(manifest, ANDROID).1.pad_layout, PadLayout::Off);
    // No mode, no effect on a plain preset.
    let plain = policy("preset = \"commercial\"\n", ANDROID);
    assert_eq!(plain.defaults(), PlayerSettings::default());
    assert_eq!(plain.locked_value("pad_layout"), None);
}

fn reads_confirm() -> Option<KeyRequirements> {
    Some(KeyRequirements {
        confirm: true,
        ..KeyRequirements::NONE
    })
}

#[test]
fn a_creator_who_chose_touch_or_mouse_gets_no_softlock_warning() {
    // Without a mode, a locked-off pad and no tap-to-walk is a softlock.
    let bare = "[defaults]\ntap_to_walk = false\n[platform.android.locked]\npad_layout = \"off\"\n";
    assert_eq!(
        PackConfig::parse(bare).validate(reads_confirm()),
        [PackWarning::TouchSoftlock]
    );
    for mode in ["touch_only", "mouse_direct"] {
        let manifest = format!("[controls]\nmode = \"{mode}\"\n{bare}");
        assert_eq!(
            PackConfig::parse(&manifest).validate(reads_confirm()),
            [],
            "{mode}"
        );
        let on_android = format!("{bare}[platform.android.controls]\nmode = \"{mode}\"\n");
        assert_eq!(PackConfig::parse(&on_android).validate(None), [], "{mode}");
    }
    // The other two modes do not excuse it.
    for mode in ["hybrid", "gamepad"] {
        let manifest = format!("[controls]\nmode = \"{mode}\"\n{bare}");
        assert_eq!(
            PackConfig::parse(&manifest).validate(reads_confirm()),
            [PackWarning::TouchSoftlock],
            "{mode}"
        );
    }
    // The mode's own locks on a game that reads buttons are sound.
    for mode in ControlMode::ALL {
        let manifest = format!("[controls]\nmode = \"{}\"\n", mode.name());
        let found = PackConfig::parse(&manifest).validate(reads_confirm());
        assert_eq!(found, [], "{mode:?}");
    }
    // A desktop-only mode does not cover Android.
    let desktop_mode = format!("{bare}[platform.desktop.controls]\nmode = \"touch_only\"\n");
    assert_eq!(
        PackConfig::parse(&desktop_mode).validate(None),
        [PackWarning::TouchSoftlock]
    );
}

#[test]
fn a_remap_adds_what_the_key_stands_for() {
    let policy = policy(
        "[controls.keys]\nE = \"confirm\"\nQ = \"cancel\"\nLShift = \"sub\"\nTab = \"M\"\n\
         A = \"left\"\n",
        DESKTOP,
    );
    let controls = policy.controls();
    assert!(controls.has_key_rules());
    let mut snapshot = InputSnapshot::default();
    controls.apply_keyboard_remaps(DIK_E, true, &mut snapshot);
    assert!(snapshot.action && !snapshot.cancel);
    controls.apply_keyboard_remaps(DIK_Q, true, &mut snapshot);
    controls.apply_keyboard_remaps(DIK_LSHIFT, true, &mut snapshot);
    controls.apply_keyboard_remaps(DIK_A, true, &mut snapshot);
    controls.apply_keyboard_remaps(DIK_TAB, true, &mut snapshot);
    assert!(snapshot.cancel && snapshot.sub && snapshot.left);
    assert!(snapshot.keys.is_held(DIK_M));
    assert!(
        !snapshot.keys.is_held(DIK_TAB),
        "the physical key is the host's to set"
    );
    // A release lets go of the target.
    controls.apply_keyboard_remaps(DIK_E, false, &mut snapshot);
    controls.apply_keyboard_remaps(DIK_TAB, false, &mut snapshot);
    assert!(!snapshot.action && !snapshot.keys.is_held(DIK_M));
    assert!(snapshot.cancel, "another key's target is not touched");
    // A key with no rule changes nothing.
    let before = snapshot;
    controls.apply_keyboard_remaps(DIK_W, true, &mut snapshot);
    controls.apply_keyboard_remaps(DIK_W, false, &mut snapshot);
    assert_eq!(snapshot, before);
}

#[test]
fn wasd_walks_only_when_the_manifest_says_so() {
    let off = policy("[controls.keys]\nE = \"confirm\"\n", DESKTOP);
    assert!(!off.controls().wasd_movement());
    let mut snapshot = InputSnapshot::default();
    for dik in [DIK_W, DIK_A, DIK_S, DIK_D] {
        off.controls()
            .apply_keyboard_remaps(dik, true, &mut snapshot);
    }
    assert_eq!(snapshot, InputSnapshot::default());

    let on = policy("[controls]\nwasd_movement = true\n", DESKTOP);
    assert!(on.controls().wasd_movement() && on.controls().has_key_rules());
    assert!(on.controls().key_remaps().is_empty(), "WASD is not a remap");
    for (dik, check) in [
        (DIK_W, (true, false, false, false)),
        (DIK_S, (false, true, false, false)),
        (DIK_A, (false, false, true, false)),
        (DIK_D, (false, false, false, true)),
    ] {
        let mut snapshot = InputSnapshot::default();
        on.controls()
            .apply_keyboard_remaps(dik, true, &mut snapshot);
        assert_eq!(
            (snapshot.up, snapshot.down, snapshot.left, snapshot.right),
            check
        );
        on.controls()
            .apply_keyboard_remaps(dik, false, &mut snapshot);
        assert_eq!(snapshot, InputSnapshot::default());
    }
}

#[test]
fn an_explicit_remap_beats_wasd_for_its_key() {
    let policy = policy(
        "[controls]\nwasd_movement = true\n[controls.keys]\nW = \"confirm\"\n",
        WEB,
    );
    let mut snapshot = keys_held(&[DIK_W, DIK_A]);
    policy.controls().apply_wasd_and_remaps(&mut snapshot);
    assert!(snapshot.action && !snapshot.up, "W is confirm now");
    assert!(snapshot.left, "A still walks");
}

#[test]
fn the_snapshot_of_a_tick_gets_every_held_key_remapped_without_chaining() {
    let policy = policy(
        "[controls]\nwasd_movement = true\n[controls.keys]\nTab = \"M\"\nM = \"Tab\"\n\
         E = \"confirm\"\nQ = \"E\"\n",
        DESKTOP,
    );
    let mut snapshot = keys_held(&[DIK_TAB, DIK_W, DIK_Q]);
    policy.controls().apply_wasd_and_remaps(&mut snapshot);
    assert!(snapshot.up);
    assert!(snapshot.keys.is_held(DIK_M), "Tab -> M");
    assert!(
        snapshot.keys.is_held(DIK_TAB),
        "the physical key stays held"
    );
    assert!(snapshot.keys.is_held(DIK_E), "Q -> E");
    assert!(!snapshot.action, "Q -> E does not go on to E -> confirm");
    // Holding both ends of the swap holds both.
    let mut both = keys_held(&[DIK_TAB, DIK_M]);
    policy.controls().apply_wasd_and_remaps(&mut both);
    assert!(both.keys.is_held(DIK_TAB) && both.keys.is_held(DIK_M));
    // Nothing is ever released, and the order of keys does not matter.
    let mut none = InputSnapshot::default();
    policy.controls().apply_wasd_and_remaps(&mut none);
    assert_eq!(none, InputSnapshot::default());
    let mut physical = KeyboardKeys::NONE;
    physical.set(DIK_E, true);
    let mut from_keys = InputSnapshot::default();
    policy
        .controls()
        .apply_wasd_and_remaps_for(&physical, &mut from_keys);
    assert!(from_keys.action && from_keys.keys == KeyboardKeys::NONE);
}

#[test]
fn a_remap_to_a_key_the_game_walks_or_answers_with_holds_that_action_too() {
    let policy = policy(
        "[controls.keys]\nTab = \"Enter\"\nQ = \"Escape\"\nE = \"RShift\"\nM = \"ArrowLeft\"\n\
         A = \"0x11\"\n",
        DESKTOP,
    );
    let mut snapshot = keys_held(&[DIK_TAB, DIK_M]);
    policy.controls().apply_wasd_and_remaps(&mut snapshot);
    assert!(snapshot.action && snapshot.left && !snapshot.cancel);
    assert!(snapshot.keys.is_held(0x1C) && snapshot.keys.is_held(0xCB));
    // W as a key: command 123 sees it, and it walks nothing.
    let mut snapshot = keys_held(&[DIK_A]);
    policy.controls().apply_wasd_and_remaps(&mut snapshot);
    assert!(snapshot.keys.is_held(DIK_W) && !snapshot.up);
    // A release lets go of both.
    let mut snapshot = InputSnapshot::default();
    policy
        .controls()
        .apply_keyboard_remaps(DIK_Q, true, &mut snapshot);
    assert!(snapshot.cancel && snapshot.keys.is_held(0x01));
    policy
        .controls()
        .apply_keyboard_remaps(DIK_Q, false, &mut snapshot);
    assert_eq!(snapshot, InputSnapshot::default());
}

#[test]
fn a_remap_to_a_direction_and_the_arrow_key_agree() {
    let policy = policy("[controls.keys]\nI = \"up\"\nUp = \"up\"\n", DESKTOP);
    let mut snapshot = keys_held(&[0x17]);
    policy.controls().apply_wasd_and_remaps(&mut snapshot);
    assert!(snapshot.up && !snapshot.down);
    assert_eq!(policy.controls().key_remaps().len(), 2);
}

#[test]
fn key_targets_are_named_as_the_manifest_spells_them() {
    for target in [
        KeyTarget::Confirm,
        KeyTarget::Cancel,
        KeyTarget::Sub,
        KeyTarget::Up,
        KeyTarget::Down,
        KeyTarget::Left,
        KeyTarget::Right,
        KeyTarget::Dik(DIK_M),
        KeyTarget::Dik(0xC8),
        KeyTarget::Dik(0xFE),
    ] {
        assert_eq!(
            KeyTarget::from_text(&target.to_text()),
            Some(target),
            "{target:?}"
        );
    }
    assert_eq!(KeyTarget::from_text("Confirm"), Some(KeyTarget::Confirm));
    assert_eq!(KeyTarget::from_text("M"), Some(KeyTarget::Dik(DIK_M)));
    assert_eq!(KeyTarget::from_text("fire"), None);
    for mode in ControlMode::ALL {
        assert_eq!(ControlMode::from_name(mode.name()), Some(mode));
    }
    assert_eq!(ControlMode::from_name("auto"), None);
    for layout in PadButtonLayout::ALL {
        assert_eq!(PadButtonLayout::from_name(layout.name()), Some(layout));
    }
}

#[test]
fn a_phase_one_manifest_is_read_and_written_as_before() {
    const PHASE_ONE: &str = "schema = 1\npreset = \"minimal\"\n\n[ui]\nquick_bar = true\n\n\
        [defaults]\nmaster_volume = 80\n\n[platform.android.locked]\npad_layout = \"off\"\n";
    let config = PackConfig::parse(PHASE_ONE);
    assert_eq!(config.to_toml(), PHASE_ONE);
    for platform in TargetPlatform::ALL {
        assert_eq!(
            *config.resolve(platform).controls(),
            ControlsPolicy::default()
        );
    }
}
