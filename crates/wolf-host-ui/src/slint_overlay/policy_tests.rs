//! The Slint modal under a pack's [`SettingsPolicy`]: the rows, cards and tabs it shows, the flat
//! sheet of a small set, the ring of a pad on it, and the locks it keeps.

use super::*;
use crate::slint_ui::Shown;
use pretty_assertions::assert_eq;
use wolf_host::pack_config::{PackConfig, PackPreset};

const SIZE: (u32, u32) = (960, 540);

fn policy(manifest: &str, platform: TargetPlatform) -> SettingsPolicy {
    PackConfig::parse(manifest).resolve(platform)
}

fn preset(preset: PackPreset, platform: TargetPlatform) -> SettingsPolicy {
    PackConfig::from_preset(preset).resolve(platform)
}

fn overlay_with(policy: SettingsPolicy, tab: SettingsTab) -> SlintOverlay {
    let mut overlay = SlintOverlay::with_policy(&PlayerSettings::default(), &[], tab, policy);
    overlay.resize(SIZE.0, SIZE.1);
    overlay
}

/// The ids of the tab bar's entries.
fn tab_ids(overlay: &SlintOverlay) -> Vec<i32> {
    let entries = overlay.ui.get_tab_entries();
    (0..entries.row_count())
        .filter_map(|at| entries.row_data(at))
        .map(|entry| entry.id)
        .collect()
}

use slint::Model;

#[test]
fn an_unpackaged_game_shows_every_row_and_all_five_tabs() {
    let overlay = overlay_with(
        preset(PackPreset::Full, TargetPlatform::Desktop),
        SettingsTab::Controls,
    );
    assert!(!overlay.is_single_page());
    assert_eq!(overlay.ui.get_tab_count(), 5);
    assert_eq!(tab_ids(&overlay), vec![0, 1, 2, 3, 4]);
    let shown = overlay.ui.global::<Shown>();
    for on in [
        shown.get_soundfont(),
        shown.get_hud_mode(),
        shown.get_hud_corner(),
        shown.get_developer_options(),
        shown.get_diagnostic_panel(),
        shown.get_auto_check_updates(),
        shown.get_update_check(),
        shown.get_app_chrome(),
        shown.get_hint_banner(),
        shown.get_vsync_mode(),
        shown.get_frame_interpolation(),
        shown.get_subpixel_scrolling(),
        shown.get_camera_smoothing(),
        shown.get_quick_bar(),
    ] {
        assert!(on);
    }
    // `new` is the unpackaged policy.
    let plain = SlintOverlay::new(&PlayerSettings::default(), &[], SettingsTab::Controls);
    assert_eq!(plain.policy().preset(), PackPreset::Full);
}

#[test]
fn a_commercial_desktop_pack_drops_the_tabs_it_empties_and_hides_the_app_chrome() {
    let policy = preset(PackPreset::Commercial, TargetPlatform::Desktop);
    // Opened on a tab it drops, the modal starts on the first it keeps.
    let overlay = overlay_with(policy, SettingsTab::System);
    assert!(!overlay.is_single_page(), "ten settings keep their tabs");
    assert_eq!(
        overlay.visible_tabs(),
        &[
            SettingsTab::Controls,
            SettingsTab::Display,
            SettingsTab::Audio
        ]
    );
    assert_eq!(tab_ids(&overlay), vec![0, 2, 3]);
    assert_eq!(overlay.ui.get_active_tab(), 0);
    let shown = overlay.ui.global::<Shown>();
    // Shown: the keys, the gamepad layout, the scaling, the volumes.
    for on in [
        shown.get_key_confirm(),
        shown.get_key_cancel(),
        shown.get_key_sub(),
        shown.get_gamepad_confirm(),
        shown.get_scale_mode(),
        shown.get_texture_filter(),
        shown.get_vsync_mode(),
        shown.get_master_volume(),
    ] {
        assert!(on);
    }
    // Hidden: the touch pad, the HUD, the SoundFont picker, the developer rows, the app's cards.
    for off in [
        shown.get_pad_layout(),
        shown.get_tap_to_walk(),
        shown.get_hud_mode(),
        shown.get_hud_corner(),
        shown.get_soundfont(),
        shown.get_developer_options(),
        shown.get_diagnostic_panel(),
        shown.get_no_clip(),
        shown.get_auto_check_updates(),
        shown.get_update_check(),
        shown.get_app_chrome(),
        shown.get_hint_banner(),
        shown.get_theme_mode(),
    ] {
        assert!(!off);
    }
}

#[test]
fn a_minimal_pack_is_one_flat_sheet_and_the_ring_finds_its_page() {
    let policy = preset(PackPreset::Minimal, TargetPlatform::Desktop);
    let mut overlay = overlay_with(policy, SettingsTab::Controls);
    assert!(overlay.is_single_page());
    assert!(overlay.ui.get_single_page());
    assert_eq!(
        overlay.visible_tabs(),
        &[SettingsTab::Display, SettingsTab::Audio]
    );
    let shown = overlay.ui.global::<Shown>();
    assert!(shown.get_display_page() && shown.get_audio_page());
    assert!(!shown.get_controls_page() && !shown.get_touch_page() && !shown.get_system_page());
    // The sheet stands on the first page it keeps.
    assert_eq!(overlay.ui.get_active_tab(), 2);

    // The sheet's rows: Scale Mode, Texture Filter, then Master, BGM, SE.
    let settings = PlayerSettings::default();
    // The ring counts in the rows of the full Display tab (Extend Map comes before them).
    overlay.show(&settings, SettingsTab::Display, Some(1));
    assert_eq!(
        (overlay.ui.get_focus_tab(), overlay.ui.get_focused_row()),
        (2, 2)
    );
    overlay.show(&settings, SettingsTab::Display, Some(3));
    assert_eq!(
        (overlay.ui.get_focus_tab(), overlay.ui.get_focused_row()),
        (3, 1)
    );
    overlay.set_focused_row(Some(2));
    assert_eq!(
        (overlay.ui.get_focus_tab(), overlay.ui.get_focused_row()),
        (3, 0)
    );
    overlay.set_focused_row(None);
    assert_eq!(
        (overlay.ui.get_focus_tab(), overlay.ui.get_focused_row()),
        (-1, -1)
    );
}

#[test]
fn a_custom_allowlist_numbers_the_ring_as_the_page_does() {
    let manifest = "[ui]\nvisible_settings = [\"pad_layout\", \"key_confirm\", \"scale_mode\", \
                    \"filter_mode\", \"master_volume\", \"bgm_volume\", \"se_volume\"]\n";
    let policy = policy(manifest, TargetPlatform::Android);
    let mut overlay = overlay_with(policy, SettingsTab::Controls);
    assert!(!overlay.is_single_page(), "seven settings keep their tabs");
    assert_eq!(tab_ids(&overlay), vec![0, 2, 3]);
    let shown = overlay.ui.global::<Shown>();
    assert!(shown.get_pad_layout() && shown.get_key_confirm());
    assert!(!shown.get_pad_opacity() && !shown.get_key_cancel() && !shown.get_dpad_style());
    // Row 1 of the Controls page is Confirm Key, the ninth row of the full tab (the controller's
    // Confirm Button comes before the keyboard's rows).
    overlay.show(&PlayerSettings::default(), SettingsTab::Controls, Some(1));
    assert_eq!(overlay.ui.get_focused_row(), 8);
}

#[test]
fn a_hidden_slider_is_not_grabbed_where_it_used_to_be() {
    // Without the Button layout tiles the opacity slider is in the window.
    let full = "preset = \"full\"\n[ui]\nhidden_settings = [\"button_layout\"]\n";
    let full = policy(full, TargetPlatform::Android);
    let mut overlay = overlay_with(full, SettingsTab::Controls);
    overlay.refresh();
    let track = overlay.ui.get_pad_opacity_track();
    let at = ((track.left + track.right) / 2.0, track.y);
    assert_eq!(overlay.slider_at(at.0, at.1), Some(SliderKind::PadOpacity));

    let manifest =
        "preset = \"full\"\n[ui]\nhidden_settings = [\"button_layout\", \"pad_opacity\"]\n";
    overlay.set_policy(policy(manifest, TargetPlatform::Android));
    overlay.refresh();
    assert_ne!(overlay.slider_at(at.0, at.1), Some(SliderKind::PadOpacity));
}

#[test]
fn the_smoothness_rows_follow_the_policy() {
    let shown_rows = |overlay: &SlintOverlay| {
        let shown = overlay.ui.global::<Shown>();
        [
            shown.get_frame_interpolation(),
            shown.get_subpixel_scrolling(),
            shown.get_camera_smoothing(),
        ]
    };
    let full = preset(PackPreset::Full, TargetPlatform::Desktop);
    let mut overlay = overlay_with(full, SettingsTab::Display);
    assert_eq!(shown_rows(&overlay), [true; 3]);

    for (at, key) in [
        "frame_interpolation",
        "subpixel_scrolling",
        "camera_smoothing",
    ]
    .into_iter()
    .enumerate()
    {
        let manifest = format!("preset = \"full\"\n[ui]\nhidden_settings = [\"{key}\"]\n");
        overlay.set_policy(policy(&manifest, TargetPlatform::Desktop));
        let mut expected = [true; 3];
        expected[at] = false;
        assert_eq!(shown_rows(&overlay), expected, "{key}");
    }
}

#[test]
fn a_stored_edit_never_lifts_a_lock() {
    let policy = preset(PackPreset::Commercial, TargetPlatform::Android);
    let mut overlay = overlay_with(policy, SettingsTab::Controls);
    let mut settings = PlayerSettings::default();
    overlay.ui.set_hud_mode(3);
    overlay.ui.set_developer_options(true);
    overlay.ui.set_master_volume(0.25);
    overlay.store(&mut settings, true);
    assert_eq!(settings.hud_mode, HudMode::Off);
    assert!(!settings.developer_options);
    assert_eq!(settings.master_volume, 25, "an unlocked edit is kept");
}

#[test]
fn a_new_policy_reshapes_the_open_modal() {
    let mut overlay = overlay_with(
        preset(PackPreset::Full, TargetPlatform::Desktop),
        SettingsTab::System,
    );
    assert_eq!(overlay.ui.get_active_tab(), 4);
    overlay.set_policy(preset(PackPreset::Minimal, TargetPlatform::Android));
    assert!(overlay.is_single_page());
    assert_eq!(
        overlay.visible_tabs(),
        &[SettingsTab::Controls, SettingsTab::Audio]
    );
    assert_eq!(
        overlay.ui.get_active_tab(),
        0,
        "System gave way to Controls"
    );
    assert_eq!(
        tab_ids(&overlay),
        Vec::<i32>::new(),
        "a flat sheet has no tab bar"
    );

    overlay.set_policy(preset(PackPreset::Full, TargetPlatform::Desktop));
    assert!(!overlay.is_single_page());
    assert_eq!(tab_ids(&overlay), vec![0, 1, 2, 3, 4]);
}

#[test]
fn the_key_rows_of_the_modal_take_the_action_labels() {
    let named = policy(
        "preset = \"full\"\n[controls.labels]\nconfirm = \"Interact\"\ncancel = \" Menu \"\n",
        TargetPlatform::Desktop,
    );
    let mut overlay = overlay_with(named, SettingsTab::Controls);
    {
        let shown = overlay.ui.global::<Shown>();
        assert_eq!(shown.get_key_confirm_label().as_str(), "Interact Key");
        assert_eq!(shown.get_key_cancel_label().as_str(), "Menu Key");
        // An action with no name keeps the row's own.
        assert_eq!(shown.get_key_sub_label().as_str(), "Sub Key");
    }
    // A new policy renames the rows at once, and without labels they are as before.
    overlay.set_policy(policy(
        "preset = \"full\"\n[controls.labels]\nsub = \"Dash\"\n",
        TargetPlatform::Desktop,
    ));
    {
        let shown = overlay.ui.global::<Shown>();
        assert_eq!(shown.get_key_confirm_label().as_str(), "Confirm Key");
        assert_eq!(shown.get_key_cancel_label().as_str(), "Cancel Key");
        assert_eq!(shown.get_key_sub_label().as_str(), "Dash Key");
    }
    overlay.set_policy(preset(PackPreset::Full, TargetPlatform::Desktop));
    let shown = overlay.ui.global::<Shown>();
    assert_eq!(shown.get_key_sub_label().as_str(), "Sub Key");
}

#[test]
fn a_fresh_modal_and_the_unpackaged_game_have_the_plain_key_labels() {
    let plain = SlintOverlay::new(&PlayerSettings::default(), &[], SettingsTab::Controls);
    let shown = plain.ui.global::<Shown>();
    assert_eq!(
        (
            shown.get_key_confirm_label().as_str(),
            shown.get_key_cancel_label().as_str(),
            shown.get_key_sub_label().as_str(),
        ),
        ("Confirm Key", "Cancel Key", "Sub Key")
    );
}

#[test]
fn the_labels_leave_the_rows_and_tabs_alone() {
    let rows = |manifest: &str| {
        let overlay = overlay_with(
            policy(manifest, TargetPlatform::Desktop),
            SettingsTab::Controls,
        );
        let shown = overlay.ui.global::<Shown>();
        (
            shown.get_key_confirm(),
            shown.get_key_cancel(),
            shown.get_key_sub(),
            overlay.is_single_page(),
            tab_ids(&overlay),
        )
    };
    assert_eq!(
        rows("[controls.labels]\nconfirm = \"Interact\"\n"),
        rows("")
    );
}
