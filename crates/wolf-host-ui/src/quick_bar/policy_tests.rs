//! The Quick Actions pill under a pack's [`SettingsPolicy`]: the buttons it keeps, and a pill the
//! policy takes away.

use super::*;
use pretty_assertions::assert_eq;
use wolf_host::pack_config::{PackConfig, TargetPlatform};

const WINDOW: (u32, u32) = (1280, 720);

fn policy(manifest: &str, platform: TargetPlatform) -> SettingsPolicy {
    PackConfig::parse(manifest).resolve(platform)
}

fn preset(preset: PackPreset, platform: TargetPlatform) -> SettingsPolicy {
    PackConfig::from_preset(preset).resolve(platform)
}

const OWN_KEYS: [QuickButton; 2] = [
    QuickButton::Key(QuickKey::Ctrl),
    QuickButton::Key(QuickKey::Sub),
];

#[test]
fn an_unpackaged_game_has_every_button() {
    let bar = QuickBar::with_policy(&preset(PackPreset::Full, TargetPlatform::Android));
    assert_eq!(bar.policy(), QuickBarPolicy::default());
    assert!(bar.is_enabled());
    assert_eq!(
        bar.buttons(),
        [
            QuickButton::Settings,
            QuickButton::Save,
            QuickButton::Messages,
            QuickButton::FastForward,
        ]
        .into_iter()
        .chain(OWN_KEYS)
        .collect::<Vec<_>>()
    );
}

#[test]
fn a_commercial_touch_pack_keeps_settings_and_fast_forward() {
    let bar = QuickBar::with_policy(&preset(PackPreset::Commercial, TargetPlatform::Android));
    assert!(bar.is_enabled());
    assert_eq!(
        bar.policy(),
        QuickBarPolicy {
            enabled: true,
            settings: true,
            save: false,
            messages: true,
            fast_forward: true,
        }
    );
    // The commercial and minimal desktop packs have no pill.
    for preset_name in [PackPreset::Commercial, PackPreset::Minimal] {
        let bar = QuickBar::with_policy(&preset(preset_name, TargetPlatform::Desktop));
        assert!(!bar.is_enabled(), "{preset_name:?}");
    }
}

#[test]
fn fast_forward_goes_when_developer_mode_and_the_speed_are_locked() {
    // Commercial locks Developer Mode off; the speed is locked too.
    let manifest = "[locked]\nfast_forward_speed = 1\n";
    let bar = QuickBar::with_policy(&policy(manifest, TargetPlatform::Android));
    assert_eq!(
        bar.buttons(),
        [QuickButton::Settings, QuickButton::Messages]
            .into_iter()
            .chain(OWN_KEYS)
            .collect::<Vec<_>>()
    );
    // A full pack that locks the speed alone keeps it: Developer Mode can still be turned on.
    let manifest = "preset = \"full\"\n[locked]\nfast_forward_speed = 1\n";
    let bar = QuickBar::with_policy(&policy(manifest, TargetPlatform::Android));
    assert!(bar.buttons().contains(&QuickButton::FastForward));
}

#[test]
fn without_a_settings_menu_the_strip_has_no_settings_button() {
    let manifest = "preset = \"minimal\"\n[ui]\nsettings_menu = false\n";
    let mut bar = QuickBar::with_policy(&policy(manifest, TargetPlatform::Web));
    assert!(bar.is_enabled());
    assert!(!bar.buttons().contains(&QuickButton::Settings));
    bar.set_expanded(true);
    let layout = bar.layout(WINDOW.0, WINDOW.1, 1.0, false);
    assert!(
        layout
            .buttons
            .iter()
            .all(|&(button, _)| button != QuickButton::Settings)
    );
    assert_eq!(
        layout.buttons.first().map(|&(b, _)| b),
        Some(QuickButton::Messages)
    );
}

#[test]
fn a_kiosk_pill_is_neither_drawn_nor_pressed() {
    let mut bar = QuickBar::new();
    bar.set_expanded(true);
    let revision = bar.revision();
    bar.set_policy(&preset(PackPreset::Kiosk, TargetPlatform::Android));
    assert!(!bar.is_enabled());
    assert!(!bar.is_expanded(), "the strip closes with the pill");
    assert_ne!(bar.revision(), revision, "the picture is made again");
    assert!(!bar.policy().settings && !bar.policy().fast_forward);

    let layout = bar.layout(WINDOW.0, WINDOW.1, 1.0, false);
    assert_eq!((layout.handle.width, layout.handle.height), (0, 0));
    assert!(layout.strip.is_none() && layout.buttons.is_empty());
    // Where the handle would be, and everywhere else, a press is the game's.
    let open = QuickBar::new().layout(WINDOW.0, WINDOW.1, 1.0, false);
    let (x, y) = (
        open.handle.x + i32::try_from(open.handle.width / 2).unwrap(),
        open.handle.y + i32::try_from(open.handle.height / 2).unwrap(),
    );
    assert_eq!(bar.press(1, x, y, &open), None);
    assert_eq!(bar.press(1, x, y, &layout), None);
    assert!(!bar.is_touched());

    // Nothing is blended onto the layer.
    let mut pixels = vec![Color::TRANSPARENT; (WINDOW.0 * WINDOW.1) as usize];
    let stamp = QuickBarStamp {
        window: WINDOW,
        scale: 1.0f32.to_bits(),
        left_handed: false,
        fast_forward: false,
        revision: bar.revision(),
        font: 0,
    };
    bar.blend_onto(&mut pixels, WINDOW.0, &open, stamp, None);
    assert!(pixels.iter().all(|&pixel| pixel == Color::TRANSPARENT));
}

#[test]
fn a_pill_taken_away_lets_go_of_its_keys() {
    let mut bar = QuickBar::new();
    bar.set_expanded(true);
    let layout = bar.layout(WINDOW.0, WINDOW.1, 1.0, false);
    let &(_, ctrl) = layout
        .buttons
        .iter()
        .find(|&&(button, _)| button == QuickButton::Key(QuickKey::Ctrl))
        .unwrap();
    let (x, y) = (ctrl.x + 2, ctrl.y + 2);
    assert!(bar.press(7, x, y, &layout).is_some());
    assert!(bar.holds(QuickKey::Ctrl));
    bar.set_policy(&preset(PackPreset::Kiosk, TargetPlatform::Android));
    assert!(!bar.holds(QuickKey::Ctrl));
    assert!(!bar.is_touched());
    // The same policy again changes nothing.
    let revision = bar.revision();
    bar.set_policy(&preset(PackPreset::Kiosk, TargetPlatform::Android));
    assert_eq!(bar.revision(), revision);
}

const KEY_Q: QuickKey = QuickKey::Keyboard(0x10);
const KEY_M: QuickKey = QuickKey::Keyboard(0x32);

#[test]
fn listed_keys_replace_ctrl_sub_and_the_games_own() {
    let manifest = "[controls]\nquick_bar_keys = [\"Q\", \"P5\", \"M\"]\n";
    let mut bar = QuickBar::with_policy(&policy(manifest, TargetPlatform::Android));
    bar.set_game_keys(vec![QuickKey::Keyboard(0x1E), QuickKey::PadButton(4)]);
    assert_eq!(
        bar.listed_keys(),
        Some(&[KEY_Q, QuickKey::PadButton(5), KEY_M][..])
    );
    assert_eq!(
        bar.buttons(),
        [
            QuickButton::Settings,
            QuickButton::Messages,
            QuickButton::FastForward,
            QuickButton::Key(KEY_Q),
            QuickButton::Key(QuickKey::PadButton(5)),
            QuickButton::Key(KEY_M),
        ]
    );
    // Ctrl and Sub come back when the list has them, where the list puts them.
    let manifest = "[controls]\nquick_bar_keys = [\"M\", \"sub\", \"ctrl\"]\n";
    let bar = QuickBar::with_policy(&policy(manifest, TargetPlatform::Android));
    assert_eq!(
        bar.buttons(),
        [
            QuickButton::Settings,
            QuickButton::Messages,
            QuickButton::FastForward,
            QuickButton::Key(KEY_M),
            QuickButton::Key(QuickKey::Sub),
            QuickButton::Key(QuickKey::Ctrl),
        ]
    );
    // The strip is laid out with exactly those buttons.
    let mut bar = QuickBar::with_policy(&policy(manifest, TargetPlatform::Android));
    bar.set_expanded(true);
    let layout = bar.layout(WINDOW.0, WINDOW.1, 1.0, false);
    assert_eq!(layout.buttons.len(), 6);
}

#[test]
fn an_empty_list_leaves_settings_and_fast_forward() {
    let manifest = "[controls]\nquick_bar_keys = []\n";
    let mut bar = QuickBar::with_policy(&policy(manifest, TargetPlatform::Android));
    bar.set_game_keys(vec![KEY_Q]);
    assert_eq!(bar.listed_keys(), Some(&[][..]));
    assert_eq!(
        bar.buttons(),
        [
            QuickButton::Settings,
            QuickButton::Messages,
            QuickButton::FastForward,
        ]
    );
    let without = "[controls]\nquick_bar_keys = []\nquick_bar_fast_forward = false\n";
    let bar = QuickBar::with_policy(&policy(without, TargetPlatform::Android));
    assert_eq!(
        bar.buttons(),
        [QuickButton::Settings, QuickButton::Messages]
    );
    // Still a pill, with its handle.
    assert!(bar.is_enabled());
    let none = "[controls]\nquick_bar_keys = []\nquick_bar_fast_forward = false\n\
                [ui]\nsettings_menu = false\nmessage_history = false\n";
    let mut bar = QuickBar::with_policy(&policy(none, TargetPlatform::Android));
    assert_eq!(bar.buttons(), []);
    bar.set_expanded(true);
    assert!(
        bar.layout(WINDOW.0, WINDOW.1, 1.0, false)
            .buttons
            .is_empty()
    );
}

#[test]
fn fast_forward_follows_the_manifest_when_it_says() {
    // Locked away by the rule: Developer Mode off and the speed locked.
    let locked = "[locked]\nfast_forward_speed = 1\n";
    let ff = |manifest: &str, platform| {
        QuickBar::with_policy(&policy(manifest, platform))
            .buttons()
            .contains(&QuickButton::FastForward)
    };
    assert!(!ff(locked, TargetPlatform::Android));
    let on = format!("{locked}[controls]\nquick_bar_fast_forward = true\n");
    assert!(ff(&on, TargetPlatform::Android));
    // Taken away where the rule gives it.
    assert!(ff("", TargetPlatform::Android));
    let off = "[controls]\nquick_bar_fast_forward = false\n";
    assert!(!ff(off, TargetPlatform::Android));
    // The platform's word beats the base's.
    let split = "[controls]\nquick_bar_fast_forward = false\n\
                 [platform.web.controls]\nquick_bar_fast_forward = true\n";
    assert!(!ff(split, TargetPlatform::Android));
    assert!(ff(split, TargetPlatform::Web));
    // A pack that says nothing keeps the rule: the policy flag is the rule's, not the manifest's.
    let bar = QuickBar::with_policy(&policy(off, TargetPlatform::Android));
    assert!(!bar.policy().fast_forward && bar.policy().settings && bar.policy().enabled);
}

#[test]
fn a_new_list_redraws_and_drops_the_keys_it_took_away() {
    let mut bar = QuickBar::with_policy(&policy(
        "[controls]\nquick_bar_keys = [\"Q\", \"M\"]\n",
        TargetPlatform::Android,
    ));
    bar.set_expanded(true);
    let layout = bar.layout(WINDOW.0, WINDOW.1, 1.0, false);
    let &(_, q) = layout
        .buttons
        .iter()
        .find(|&&(button, _)| button == QuickButton::Key(KEY_Q))
        .unwrap();
    assert!(bar.press(3, q.x + 2, q.y + 2, &layout).is_some());
    assert!(bar.holds(KEY_Q));
    assert!(bar.input().keys.is_held(0x10));

    // The same list again changes nothing.
    let revision = bar.revision();
    bar.set_policy(&policy(
        "[controls]\nquick_bar_keys = [\"Q\", \"M\"]\n",
        TargetPlatform::Android,
    ));
    assert_eq!(bar.revision(), revision);

    // A list without Q lets go of it, the finger stays on the pill.
    bar.set_policy(&policy(
        "[controls]\nquick_bar_keys = [\"M\"]\n",
        TargetPlatform::Android,
    ));
    assert_ne!(bar.revision(), revision);
    assert!(!bar.holds(KEY_Q));
    assert_eq!(bar.input(), InputSnapshot::default());
    assert!(bar.is_touched());
    assert!(bar.release(3));

    // No list: the scan's keys and Ctrl and Sub are back.
    bar.set_game_keys(vec![KEY_Q]);
    bar.set_policy(&policy("", TargetPlatform::Android));
    assert_eq!(bar.listed_keys(), None);
    assert_eq!(
        bar.buttons(),
        [
            QuickButton::Settings,
            QuickButton::Messages,
            QuickButton::FastForward,
            QuickButton::Key(QuickKey::Ctrl),
            QuickButton::Key(QuickKey::Sub),
            QuickButton::Key(KEY_Q),
        ]
    );
}

#[test]
fn a_listed_pad_button_is_held_for_the_game() {
    let mut bar = QuickBar::with_policy(&policy(
        "[controls]\nquick_bar_keys = [\"P7\"]\n",
        TargetPlatform::Android,
    ));
    bar.set_expanded(true);
    let layout = bar.layout(WINDOW.0, WINDOW.1, 1.0, false);
    let &(_, at) = layout.buttons.last().unwrap();
    assert!(bar.press(1, at.x + 2, at.y + 2, &layout).is_some());
    assert_eq!(bar.input().pad_buttons, 1 << 6);
    assert_eq!(
        QuickButton::Key(QuickKey::PadButton(7)).label().as_ref(),
        "P7"
    );
}
