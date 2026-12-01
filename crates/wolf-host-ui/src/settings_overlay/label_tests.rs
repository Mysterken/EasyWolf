//! The keybinding rows under a pack's action labels (`[controls.labels]`): `"Interact Key"` for
//! `confirm = "Interact"`, on the built-in modal.

use super::*;
use pretty_assertions::assert_eq;
use wolf_host::pack_config::PackConfig;

const SIZE: (u32, u32) = (1280, 720);

fn policy(manifest: &str) -> SettingsPolicy {
    PackConfig::parse(manifest).resolve(TargetPlatform::Desktop)
}

/// A full pack: every row shows, with `labels` as the manifest's `[controls.labels]` lines.
fn labelled(labels: &str) -> SettingsPolicy {
    policy(&format!("preset = \"full\"\n[controls.labels]\n{labels}"))
}

/// The Controls page drawn with the ring on `row`, which scrolls the row into view.
fn rendered(policy: SettingsPolicy, row: Setting) -> Vec<Color> {
    let mut overlay = SettingsOverlay::with_policy(policy);
    overlay.open(SettingsTab::Controls);
    let selected_row = overlay
        .page_rows(SettingsTab::Controls, false)
        .iter()
        .position(|&setting| setting == row)
        .expect("the row is on the page");
    overlay.state = SettingsOverlayState::Open {
        tab: SettingsTab::Controls,
        selected_row,
    };
    let mut pixels = vec![Color::BLACK; SIZE.0 as usize * SIZE.1 as usize];
    overlay.render(
        &mut OverlayCanvas::from_slice(SIZE.0, SIZE.1, &mut pixels),
        &PlayerSettings::default(),
        &[],
    );
    pixels
}

#[test]
fn a_named_action_names_its_key_row() {
    let policy = labelled("confirm = \"Interact\"\ncancel = \" Menu \"\nsub = \"Dash\"\n");
    assert_eq!(Setting::KeyConfirm.label_in(&policy), "Interact Key");
    assert_eq!(Setting::KeyCancel.label_in(&policy), "Menu Key");
    assert_eq!(Setting::KeySub.label_in(&policy), "Dash Key");
}

#[test]
fn an_action_with_no_name_keeps_its_own_label() {
    let policy = labelled("confirm = \"Interact\"\n");
    assert_eq!(Setting::KeyConfirm.label_in(&policy), "Interact Key");
    assert_eq!(Setting::KeyCancel.label_in(&policy), "Cancel Key");
    assert_eq!(Setting::KeySub.label_in(&policy), "Sub Key");
    // No labels at all, and the unpackaged game.
    for plain in [
        labelled(""),
        SettingsPolicy::unpackaged(TargetPlatform::Desktop),
    ] {
        for setting in [Setting::KeyConfirm, Setting::KeyCancel, Setting::KeySub] {
            assert_eq!(setting.label_in(&plain), setting.label());
        }
    }
}

#[test]
fn no_other_row_takes_a_label() {
    let policy = labelled("confirm = \"A\"\ncancel = \"B\"\nsub = \"C\"\ndash = \"D\"\n");
    for tab in SettingsTab::ORDER {
        for setting in tab.rows(true) {
            if !matches!(
                setting,
                Setting::KeyConfirm | Setting::KeyCancel | Setting::KeySub
            ) {
                assert_eq!(setting.label_in(&policy), setting.label(), "{setting:?}");
            }
        }
    }
}

#[test]
fn the_longest_label_fits_where_the_longest_row_does() {
    // `"<16 characters> Key"`: no wider than the widest label a row has of its own.
    let policy = labelled("confirm = \"0123456789ABCDEFGHIJKL\"\n");
    let label = Setting::KeyConfirm.label_in(&policy);
    assert_eq!(label, "0123456789ABCDEF Key");
    let widest = SettingsTab::ORDER
        .into_iter()
        .flat_map(|tab| tab.rows(true))
        .map(|setting| text_width(setting.label(), 1))
        .max()
        .unwrap();
    assert!(text_width(&label, 1) <= widest);
}

#[test]
fn the_modal_draws_the_name() {
    for (row, line) in [
        (Setting::KeyConfirm, "confirm = \"Interact\"\n"),
        (Setting::KeyCancel, "cancel = \"Menu\"\n"),
        (Setting::KeySub, "sub = \"Dash\"\n"),
    ] {
        let plain = rendered(labelled(""), row);
        let named = rendered(labelled(line), row);
        // `assert!`, not `assert_ne!`: a failure would print two screens of pixels.
        assert!(plain != named, "{row:?}: the row's text changed");
        assert!(
            rendered(labelled(line), row) == named,
            "{row:?}: drawn alike"
        );
        // A name for dashing has no row in the modal: nothing changes.
        assert!(
            rendered(labelled("dash = \"Run\"\n"), row) == plain,
            "{row:?}"
        );
    }
}

#[test]
fn the_labels_do_not_change_which_rows_show() {
    let rows = |policy: SettingsPolicy| {
        let mut overlay = SettingsOverlay::with_policy(policy);
        overlay.open(SettingsTab::Controls);
        overlay.page_rows(SettingsTab::Controls, false)
    };
    assert_eq!(
        rows(labelled("confirm = \"Interact\"\ncancel = \"Menu\"\n")),
        rows(labelled(""))
    );
}
