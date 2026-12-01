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
        [QuickButton::Settings, QuickButton::FastForward]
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
        [QuickButton::Settings]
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
        Some(QuickButton::FastForward)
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
