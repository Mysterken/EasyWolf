// crates/wolf-host/src/custom_controls/tests.rs
//! Tier 1 tests of the custom controls model: no game data, only values built here.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use pretty_assertions::assert_eq;
use wolf_core::QuickKey;

use super::*;

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "wolf-host-custom-controls-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn button(id: u32, target: ControlTarget, nx: f32, ny: f32) -> TouchControlSpec {
    TouchControlSpec::new(
        id,
        TouchControlKind::button(target),
        AnchorCorner::BottomRight,
        nx,
        ny,
    )
}

fn rich_profile() -> CustomControlsProfile {
    let mut dash = button(3, ControlTarget::Dash, 0.25, 0.5);
    dash.kind = TouchControlKind::Button {
        target: ControlTarget::Dash,
        behavior: ButtonBehavior::Toggle,
        label: "Run".to_owned(),
        shape: ButtonShape::Pill,
    };
    dash.scale = 1.5;
    dash.opacity = Some(0.6);
    let landscape = vec![
        TouchControlSpec::new(
            1,
            TouchControlKind::Dpad,
            AnchorCorner::BottomLeft,
            0.04,
            0.06,
        ),
        button(2, ControlTarget::Confirm, 0.05, 0.1),
        dash,
        button(4, ControlTarget::Dik(0x10), 0.3, 0.3),
        button(5, ControlTarget::Pad(7), 0.4, 0.2),
    ];
    let portrait = vec![TouchControlSpec::new(
        1,
        TouchControlKind::Dpad,
        AnchorCorner::Center,
        -0.2,
        0.25,
    )];
    let mut profile = CustomControlsProfile::new();
    profile.touch = Some(OrientationLayout {
        portrait,
        landscape,
    });
    assert!(profile.bind(99, ControlTarget::Dik(0x10), ButtonBehavior::Momentary));
    assert!(profile.bind(102, ControlTarget::Dash, ButtonBehavior::Toggle));
    assert!(profile.bind(105, ControlTarget::FastForward, ButtonBehavior::Momentary));
    profile
}

#[test]
fn a_profile_survives_the_file_round_trip() {
    let profile = rich_profile();
    let text = profile.to_toml();
    assert_eq!(CustomControlsProfile::from_toml(&text), profile);
    // Writing what was read changes nothing.
    assert_eq!(CustomControlsProfile::from_toml(&text).to_toml(), text);
}

#[test]
fn an_empty_layout_is_not_the_same_as_none() {
    let mut profile = CustomControlsProfile::new();
    profile.touch = Some(OrientationLayout::default());
    let back = CustomControlsProfile::from_toml(&profile.to_toml());
    assert_eq!(back.touch, Some(OrientationLayout::default()));
    assert_eq!(
        CustomControlsProfile::from_toml(""),
        CustomControlsProfile::new()
    );
}

#[test]
fn a_preset_file_carries_its_name_and_a_profile_does_not() {
    let profile = rich_profile();
    let named = format::to_toml(&profile, Some("  My \"night\" layout  "));
    let parsed = format::from_toml(&named);
    assert_eq!(parsed.name.as_deref(), Some("My \"night\" layout"));
    assert_eq!(parsed.profile, profile);
    assert_eq!(format::from_toml(&profile.to_toml()).name, None);
}

#[test]
fn values_are_clamped_and_entries_that_mean_nothing_are_dropped() {
    let text = r#"
version = 99
[touch]
[[touch.landscape]]
id = 7
kind = "button"
target = "confirm"
label = "  waytoolong  "
anchor = "bottom-right"
nx = 5.0
ny = -3
scale = 9
opacity = 0.0
[[touch.landscape]]
id = 7
kind = "button"
target = "P16"
[[touch.landscape]]
id = 7
kind = "joystick"
[[touch.landscape]]
kind = "button"
target = "up"
label = "   "
scale = "nan"
[[gamepad]]
code = 96
target = "no such thing"
[[gamepad]]
code = 108
target = "confirm"
[[gamepad]]
code = 99
target = "q"
behavior = "toggle"
[[gamepad]]
code = 99
target = "confirm"
"#;
    let profile = CustomControlsProfile::from_toml(text);
    assert_eq!(profile.version, PROFILE_VERSION);
    let landscape = profile.touch.unwrap().landscape;
    assert_eq!(landscape.len(), 2, "only the two readable buttons stay");
    let first = &landscape[0];
    assert_eq!((first.id, first.anchor), (7, AnchorCorner::BottomRight));
    assert_eq!((first.nx, first.ny), (1.0, 0.0), "held inside the screen");
    assert_eq!((first.scale, first.opacity), (2.0, Some(0.1)));
    match &first.kind {
        TouchControlKind::Button { label, .. } => assert_eq!(label, "waytoo"),
        other => panic!("{other:?}"),
    }
    let second = &landscape[1];
    assert_eq!(second.id, 1, "a missing id gets the next free one");
    assert_eq!(second.scale, 1.0, "no number is the default scale");
    match &second.kind {
        TouchControlKind::Button { label, target, .. } => {
            assert_eq!((label.as_str(), *target), ("Up", ControlTarget::Up));
        }
        other => panic!("{other:?}"),
    }
    // Start is the app's, an unknown target means nothing, and a button binds once.
    assert_eq!(
        profile.gamepad,
        [GamepadBinding {
            code: 99,
            target: ControlTarget::Dik(0x10),
            behavior: ButtonBehavior::Toggle,
        }]
    );
}

#[test]
fn a_file_of_garbage_reads_as_no_changes() {
    for text in [
        "\u{0}\u{1}[[[",
        "= = =\n[x\n]]\n[[touch.landscape]\nkind",
        "version",
    ] {
        let profile = CustomControlsProfile::from_toml(text);
        assert!(profile.gamepad.is_empty(), "{text:?}");
        assert!(
            profile.touch.iter().all(|t| t.landscape.is_empty()),
            "{text:?}"
        );
    }
    // Keys under a header that makes no sense are not another table's.
    let text = "[gamepad.bad key]\ncode = 99\ntarget = \"q\"\n";
    assert!(CustomControlsProfile::from_toml(text).gamepad.is_empty());
}

#[test]
fn comments_and_hashes_in_strings_are_told_apart() {
    let text = "[[gamepad]] # first\ncode = 99 # X\ntarget = \"confirm\"\n";
    assert_eq!(CustomControlsProfile::from_toml(text).gamepad.len(), 1);
    let named = "name = \"a # b\" # c\n";
    assert_eq!(format::from_toml(named).name.as_deref(), Some("a # b"));
}

#[test]
fn scale_opacity_and_offsets_are_held_in_their_ranges() {
    let mut spec = button(1, ControlTarget::Confirm, f32::NAN, 7.0);
    assert_eq!((spec.nx, spec.ny), (0.0, 1.0));
    spec.scale = f32::INFINITY;
    spec.opacity = Some(f32::NAN);
    let spec = spec.sanitized();
    assert_eq!((spec.scale, spec.opacity), (1.0, None));
    let mut low = button(1, ControlTarget::Confirm, 0.0, 0.0);
    low.scale = 0.0;
    low.opacity = Some(5.0);
    let low = low.sanitized();
    assert_eq!((low.scale, low.opacity), (0.5, Some(1.0)));
    let centred = TouchControlSpec::new(1, TouchControlKind::Dpad, AnchorCorner::Center, -3.0, 0.9);
    assert_eq!((centred.nx, centred.ny), (-0.5, 0.5));
}

#[test]
fn labels_are_trimmed_cut_and_default_to_the_target() {
    assert_eq!(clean_label("  Hello\u{7} World  "), "Hello");
    assert_eq!(clean_label("  Hi\u{7}ya World  "), "Hiya W");
    let kind = TouchControlKind::button(ControlTarget::Cancel);
    match kind {
        TouchControlKind::Button { label, .. } => assert_eq!(label, "Back"),
        TouchControlKind::Dpad => unreachable!(),
    }
    let blank = TouchControlSpec {
        kind: TouchControlKind::Button {
            target: ControlTarget::Sub,
            behavior: ButtonBehavior::Momentary,
            label: "  ".to_owned(),
            shape: ButtonShape::Pill,
        },
        ..button(1, ControlTarget::Sub, 0.0, 0.0)
    }
    .sanitized();
    match blank.kind {
        TouchControlKind::Button { label, .. } => assert_eq!(label, "Sub"),
        TouchControlKind::Dpad => unreachable!(),
    }
}

#[test]
fn a_layout_has_unique_ids_and_a_limit() {
    let layout = OrientationLayout {
        portrait: Vec::new(),
        landscape: (0..40)
            .map(|_| button(2, ControlTarget::Confirm, 0.1, 0.1))
            .collect(),
    }
    .sanitized();
    assert_eq!(layout.landscape.len(), MAX_CONTROLS_PER_LAYOUT);
    let mut ids: Vec<u32> = layout.landscape.iter().map(|c| c.id).collect();
    assert_eq!(ids[0], 2);
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), MAX_CONTROLS_PER_LAYOUT);
}

#[test]
fn the_screen_shape_picks_the_layout() {
    let layout = OrientationLayout {
        portrait: vec![button(1, ControlTarget::Confirm, 0.0, 0.0)],
        landscape: Vec::new(),
    };
    assert_eq!(layout.for_screen(1080, 2400).len(), 1);
    assert!(layout.for_screen(2400, 1080).is_empty());
    assert!(
        layout.for_screen(1000, 1000).is_empty(),
        "a square is landscape"
    );
}

#[test]
fn targets_are_named_for_the_player_and_for_the_file() {
    let cases = [
        (ControlTarget::Confirm, "OK", "Confirm", "confirm"),
        (ControlTarget::Dash, "Dash", "Dash (Shift)", "dash"),
        (ControlTarget::Pad(5), "P5", "Pad Button 5", "p5"),
        (ControlTarget::Dik(0x10), "Q", "Key Q", "Q"),
        (
            ControlTarget::FastForward,
            "FF",
            "Fast-Forward",
            "fast_forward",
        ),
        (ControlTarget::Settings, "Menu", "Settings", "settings"),
    ];
    for (target, short, display, key) in cases {
        assert_eq!(target.short_label(), short, "{target:?}");
        assert_eq!(target.display_name(), display, "{target:?}");
        assert_eq!(target.to_key_str(), key, "{target:?}");
        assert_eq!(ControlTarget::from_key_str(key), Some(target), "{key}");
    }
    assert_eq!(ControlTarget::Dik(0x39).short_label().chars().count(), 5);
    assert!(ControlTarget::Dik(0xEE).short_label().chars().count() <= MAX_BUTTON_LABEL_CHARS);
}

#[test]
fn every_target_reads_back_from_its_file_spelling() {
    let mut targets = vec![
        ControlTarget::Confirm,
        ControlTarget::Cancel,
        ControlTarget::Sub,
        ControlTarget::Dash,
        ControlTarget::Up,
        ControlTarget::Down,
        ControlTarget::Left,
        ControlTarget::Right,
        ControlTarget::FastForward,
        ControlTarget::Settings,
    ];
    targets.extend((1..=15).map(ControlTarget::Pad));
    // The arrows spelled as keys must not read back as the actions.
    targets.extend((1..=0xDDu8).map(ControlTarget::Dik));
    for target in targets {
        // A key the name tables do not know is written in hex and still reads back.
        let key = target.to_key_str();
        let back = ControlTarget::from_key_str(&key);
        assert_eq!(back, Some(target), "{target:?} written as {key:?}");
    }
}

#[test]
fn bad_target_names_are_none() {
    for text in ["", "p0", "p16", "p", "0x00", "nonsense", "P-1", "p5x"] {
        let target = ControlTarget::from_key_str(text);
        // A bare `p` is the letter P; the rest name nothing.
        if text == "p" {
            assert_eq!(target, Some(ControlTarget::Dik(0x19)));
        } else {
            assert_eq!(target, None, "{text:?}");
        }
    }
    assert_eq!(
        ControlTarget::from_key_str(" Fast-Forward "),
        Some(ControlTarget::FastForward)
    );
    assert_eq!(ControlTarget::pad(0), None);
    assert_eq!(ControlTarget::pad(15), Some(ControlTarget::Pad(15)));
    assert!(!ControlTarget::Dik(0).is_valid());
}

#[test]
fn scanned_game_keys_become_targets() {
    assert_eq!(
        ControlTarget::from_quick_key(QuickKey::Sub),
        Some(ControlTarget::Sub)
    );
    assert_eq!(
        ControlTarget::from_quick_key(QuickKey::Ctrl),
        Some(ControlTarget::Dik(0x1D))
    );
    assert_eq!(
        ControlTarget::from_quick_key(QuickKey::Keyboard(0x32)),
        Some(ControlTarget::Dik(0x32))
    );
    assert_eq!(
        ControlTarget::from_quick_key(QuickKey::PadButton(9)),
        Some(ControlTarget::Pad(9))
    );
    assert_eq!(ControlTarget::from_quick_key(QuickKey::PadButton(16)), None);
}

#[test]
fn controller_buttons_have_their_names() {
    let names: Vec<&str> = GAMEPAD_CODES
        .iter()
        .map(|&c| android_button_name(c))
        .collect();
    assert_eq!(
        names,
        [
            "A", "B", "C", "X", "Y", "Z", "L1", "R1", "L2", "R2", "L3", "R3", "Select"
        ]
    );
    assert_eq!(android_button_name(108), "Start");
    assert_eq!(android_button_name(4), "");
    assert!(GamepadBinding::is_remappable(99));
    assert!(
        !GamepadBinding::is_remappable(108),
        "Start opens the settings"
    );
    assert!(!GamepadBinding::is_remappable(19), "the D-pad");
}

#[test]
fn binding_takes_a_button_from_its_old_job_and_a_target_from_its_old_button() {
    let mut profile = CustomControlsProfile::new();
    assert!(profile.bind(99, ControlTarget::Confirm, ButtonBehavior::Momentary));
    assert!(profile.bind(99, ControlTarget::Cancel, ButtonBehavior::Toggle));
    assert_eq!(profile.gamepad.len(), 1, "X has one job");
    assert!(profile.bind(100, ControlTarget::Cancel, ButtonBehavior::Momentary));
    assert_eq!(profile.gamepad.len(), 1, "Cancel has one button");
    assert_eq!(
        profile.binding(100).map(|b| b.target),
        Some(ControlTarget::Cancel)
    );
    assert!(profile.binding(99).is_none());
    assert!(!profile.bind(108, ControlTarget::Confirm, ButtonBehavior::Momentary));
    assert!(!profile.bind(96, ControlTarget::Dik(0), ButtonBehavior::Momentary));
    assert!(profile.flip_behavior(ControlTarget::Cancel));
    assert_eq!(
        profile.binding_for(ControlTarget::Cancel).unwrap().behavior,
        ButtonBehavior::Toggle
    );
    assert!(!profile.flip_behavior(ControlTarget::Sub));
    assert!(profile.unbind_target(ControlTarget::Cancel));
    assert!(!profile.unbind_target(ControlTarget::Cancel));
    assert!(profile.is_empty());
}

#[test]
fn a_toggle_latches_on_each_fresh_press() {
    let mut latch = ButtonLatch::default();
    let toggle = ButtonBehavior::Toggle;
    assert!(!latch.is_active(toggle));
    assert!(latch.press(toggle), "the first press latches");
    assert!(latch.is_active(toggle));
    assert!(
        !latch.press(toggle),
        "an OS repeat of the held button is not a press"
    );
    assert!(latch.is_active(toggle));
    assert!(latch.release());
    assert!(latch.is_active(toggle), "a toggle outlives the release");
    assert!(latch.press(toggle));
    assert!(!latch.is_active(toggle), "the second press lets go");
    latch.release();
    latch.press(toggle);
    latch.clear();
    assert!(!latch.is_active(toggle) && !latch.latched());
    assert!(!latch.release(), "nothing was down");
}

#[test]
fn a_momentary_button_is_held_only_while_down() {
    let mut latch = ButtonLatch::default();
    let hold = ButtonBehavior::Momentary;
    assert!(latch.press(hold));
    assert!(latch.is_active(hold));
    assert!(!latch.latched());
    latch.release();
    assert!(!latch.is_active(hold));
}

#[test]
fn the_built_in_presets_have_the_buttons_they_promise() {
    let targets = |controls: &[TouchControlSpec]| -> Vec<ControlTarget> {
        controls
            .iter()
            .filter_map(|c| match &c.kind {
                TouchControlKind::Button { target, .. } => Some(*target),
                TouchControlKind::Dpad => None,
            })
            .collect()
    };
    let has_dpad =
        |controls: &[TouchControlSpec]| controls.iter().any(|c| c.kind == TouchControlKind::Dpad);
    assert_eq!(BuiltInPreset::Auto.touch_layout(false), None);
    let classic = BuiltInPreset::ClassicRpg.touch_layout(false).unwrap();
    for controls in [&classic.portrait, &classic.landscape] {
        assert!(has_dpad(controls));
        assert_eq!(
            targets(controls),
            [
                ControlTarget::Confirm,
                ControlTarget::Cancel,
                ControlTarget::Sub
            ]
        );
    }
    let action = BuiltInPreset::ActionHorror.touch_layout(false).unwrap();
    let dash = action
        .landscape
        .iter()
        .find_map(|c| match &c.kind {
            TouchControlKind::Button {
                target: ControlTarget::Dash,
                behavior,
                ..
            } => Some(*behavior),
            _ => None,
        })
        .expect("a Dash button");
    assert_eq!(dash, ButtonBehavior::Toggle);
    let touch = BuiltInPreset::TouchFirst.touch_layout(false).unwrap();
    assert!(!has_dpad(&touch.landscape) && !has_dpad(&touch.portrait));
    assert_eq!(
        targets(&touch.landscape),
        [ControlTarget::Confirm, ControlTarget::Cancel]
    );
    assert_eq!(
        BuiltInPreset::from_name(" classic rpg "),
        Some(BuiltInPreset::ClassicRpg)
    );
    assert_eq!(BuiltInPreset::from_name("nope"), None);
    for preset in BuiltInPreset::ALL {
        assert!(!preset.description().is_empty());
        let profile = preset.profile(false);
        assert_eq!(
            CustomControlsProfile::from_toml(&profile.to_toml()),
            profile
        );
    }
}

#[test]
fn applying_a_preset_keeps_the_controller_bindings() {
    let mut profile = rich_profile();
    let bindings = profile.gamepad.clone();
    BuiltInPreset::TouchFirst.apply_to(&mut profile, false);
    assert_eq!(profile.gamepad, bindings);
    assert_eq!(profile.touch.as_ref().map(|t| t.landscape.len()), Some(2));
    BuiltInPreset::Auto.apply_to(&mut profile, false);
    assert_eq!(profile.touch, None);
    assert_eq!(profile.gamepad, bindings);
}

#[test]
fn the_baseline_layout_follows_the_handedness_and_the_button_count() {
    let right = default_orientation_layout(false, 4);
    let left = default_orientation_layout(true, 4);
    let anchor_of = |layout: &OrientationLayout, dpad: bool| {
        layout
            .landscape
            .iter()
            .find(|c| (c.kind == TouchControlKind::Dpad) == dpad)
            .unwrap()
            .anchor
    };
    assert_eq!(anchor_of(&right, true), AnchorCorner::BottomLeft);
    assert_eq!(anchor_of(&right, false), AnchorCorner::BottomRight);
    assert_eq!(anchor_of(&left, true), AnchorCorner::BottomRight);
    assert_eq!(anchor_of(&left, false), AnchorCorner::BottomLeft);
    assert_eq!(right.landscape.len(), 5, "the D-pad and four buttons");
    // The fourth button is pad button 4.
    let fourth = right.landscape.last().unwrap();
    assert!(matches!(
        fourth.kind,
        TouchControlKind::Button {
            target: ControlTarget::Pad(4),
            ..
        }
    ));
    assert_eq!(default_orientation_layout(false, 0).landscape.len(), 1);
    assert_eq!(
        default_orientation_layout(false, 99).landscape.len(),
        1 + 12
    );
    // No two controls of a layout share a spot.
    for layout in [&right, &left] {
        for list in [&layout.portrait, &layout.landscape] {
            for (i, a) in list.iter().enumerate() {
                for b in &list[i + 1..] {
                    assert!(
                        a.anchor != b.anchor || (a.nx, a.ny) != (b.nx, b.ny),
                        "{a:?} overlaps {b:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn a_game_file_is_saved_loaded_and_removed_when_there_is_nothing_to_keep() {
    let dir = TempDir::new();
    let path = dir.0.join("game").join("controls.toml");
    assert_eq!(load_profile(&path), None);
    let profile = rich_profile();
    save_profile(&path, &profile).unwrap();
    assert_eq!(load_profile(&path), Some(profile));
    assert!(
        !path.with_extension("toml.part").exists(),
        "no temporary file is left"
    );
    save_profile(&path, &CustomControlsProfile::new()).unwrap();
    assert!(!path.exists());
    // Nothing to remove is not an error.
    save_profile(&path, &CustomControlsProfile::new()).unwrap();
}

#[test]
fn presets_are_saved_listed_replaced_and_deleted() {
    let dir = TempDir::new();
    let folder = dir.0.join("control_presets");
    assert!(
        list_user_presets(&folder).is_empty(),
        "no folder, no presets"
    );
    let profile = rich_profile();
    let slug = save_user_preset(&folder, "Zed's Layout!", &profile).unwrap();
    assert_eq!(slug, "zed-s-layout");
    let other = BuiltInPreset::TouchFirst.profile(false);
    save_user_preset(&folder, "alpha", &other).unwrap();
    let listed = list_user_presets(&folder);
    assert_eq!(
        listed
            .iter()
            .map(|p| (p.name.as_str(), p.slug.as_str()))
            .collect::<Vec<_>>(),
        [("alpha", "alpha"), ("Zed's Layout!", "zed-s-layout")]
    );
    assert_eq!(listed[1].profile, profile);
    // The same slug replaces.
    save_user_preset(&folder, "ZED'S  layout", &other).unwrap();
    let listed = list_user_presets(&folder);
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[1].profile, other);
    // A stray file is not a preset.
    std::fs::write(folder.join("notes.txt"), "x").unwrap();
    std::fs::write(folder.join("Not A Slug.toml"), "x").unwrap();
    assert_eq!(list_user_presets(&folder).len(), 2);
    assert!(delete_user_preset(&folder, "alpha").unwrap());
    assert!(!delete_user_preset(&folder, "alpha").unwrap());
    assert_eq!(list_user_presets(&folder).len(), 1);
}

#[test]
fn preset_names_cannot_escape_the_folder() {
    let dir = TempDir::new();
    let profile = CustomControlsProfile::new();
    assert_eq!(slugify("../../etc/passwd"), "etc-passwd");
    assert_eq!(slugify("  --  "), "");
    assert_eq!(slugify("日本語"), "");
    assert_eq!(slugify(&"a".repeat(100)).len(), 40);
    for name in ["", "   ", "!!!", "日本語"] {
        let error = save_user_preset(&dir.0, name, &profile).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput, "{name:?}");
    }
    for slug in ["", "../x", "a/b", "A", "x.toml", "a\\b"] {
        let error = delete_user_preset(&dir.0, slug).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput, "{slug:?}");
    }
    let slug = save_user_preset(&dir.0, "../../escape", &profile).unwrap();
    assert!(dir.0.join(format!("{slug}.toml")).exists());
}
