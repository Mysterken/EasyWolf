//! What the policy lets the modal show: the rows, cards and tabs of the component's `Shown`
//! global, the tab bar, where a ring lands on a flat sheet, and the lists the key rows and
//! the `SoundFont` chips offer.

use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use wolf_host::pack_config::SettingsPolicy;
use wolf_host::settings::PlayerSettings;
use wolf_text::tr;

use super::{SlintOverlay, index};
use crate::accent;
use crate::settings_overlay::pages::{self, Pages};
use crate::settings_overlay::{KEY_CHOICES, Setting, SettingsTab, key_name};
use crate::slint_ui::{Pal, SettingsModal, Shown, TabEntry};

/// The rows of the modal that have a switch of their own in the component's `Shown` global.
const SHOWN_ROWS: [Setting; 42] = [
    Setting::DpadStyle,
    Setting::PadLayout,
    Setting::LeftHanded,
    Setting::ButtonLayout,
    Setting::PadOpacity,
    Setting::PadScale,
    Setting::Haptics,
    Setting::KeyConfirm,
    Setting::KeyCancel,
    Setting::KeySub,
    Setting::GamepadConfirm,
    Setting::TapAssist,
    Setting::TapToWalk,
    Setting::TapDash,
    Setting::TapToInteract,
    Setting::ProbeTaps,
    Setting::MarginTaps,
    Setting::LongPress,
    Setting::SwipeStep,
    Setting::TwoFingerCancel,
    Setting::QuickBar,
    Setting::ExtendMap,
    Setting::ScaleMode,
    Setting::TextureFilter,
    Setting::UiSize,
    Setting::ThemeMode,
    Setting::MenuLanguage,
    Setting::DiagnosticHud,
    Setting::HudCorner,
    Setting::MasterVolume,
    Setting::BgmVolume,
    Setting::SeVolume,
    Setting::UiSounds,
    Setting::SoundFont,
    Setting::AutoCheckUpdates,
    Setting::FastForwardLatch,
    Setting::DeveloperOptions,
    Setting::DiagnosticPanel,
    Setting::NoClip,
    Setting::FastForward,
    Setting::ShowCollision,
    Setting::ShowEventIds,
];

/// Shows (`on`) or hides the row of `setting` through the component's `Shown` global.
// lint-complexity: allow(reason = "flat table: one arm per row of the modal")
fn show_row(shown: &Shown<'_>, setting: Setting, on: bool) {
    match setting {
        Setting::DpadStyle => shown.set_dpad_style(on),
        Setting::PadLayout => shown.set_pad_layout(on),
        Setting::LeftHanded => shown.set_left_handed(on),
        Setting::ButtonLayout => shown.set_button_layout(on),
        Setting::PadOpacity => shown.set_pad_opacity(on),
        Setting::PadScale => shown.set_pad_scale(on),
        Setting::Haptics => shown.set_haptics(on),
        Setting::KeyConfirm => shown.set_key_confirm(on),
        Setting::KeyCancel => shown.set_key_cancel(on),
        Setting::KeySub => shown.set_key_sub(on),
        Setting::GamepadConfirm => shown.set_gamepad_confirm(on),
        Setting::TapAssist => shown.set_tap_assist(on),
        Setting::TapToWalk => shown.set_tap_to_walk(on),
        Setting::TapDash => shown.set_tap_dash(on),
        Setting::TapToInteract => shown.set_tap_to_interact(on),
        Setting::ProbeTaps => shown.set_probe_taps(on),
        Setting::MarginTaps => shown.set_margin_taps(on),
        Setting::LongPress => shown.set_long_press(on),
        Setting::SwipeStep => shown.set_swipe_step(on),
        Setting::TwoFingerCancel => shown.set_two_finger_cancel(on),
        Setting::QuickBar => shown.set_quick_bar(on),
        Setting::ExtendMap => shown.set_extend_map(on),
        Setting::ScaleMode => shown.set_scale_mode(on),
        Setting::TextureFilter => shown.set_texture_filter(on),
        Setting::UiSize => shown.set_ui_size(on),
        Setting::ThemeMode => shown.set_theme_mode(on),
        Setting::MenuLanguage => shown.set_menu_language(on),
        Setting::DiagnosticHud => shown.set_hud_mode(on),
        Setting::HudCorner => shown.set_hud_corner(on),
        Setting::MasterVolume => shown.set_master_volume(on),
        Setting::BgmVolume => shown.set_bgm_volume(on),
        Setting::SeVolume => shown.set_se_volume(on),
        Setting::UiSounds => shown.set_ui_sounds(on),
        Setting::SoundFont => shown.set_soundfont(on),
        Setting::AutoCheckUpdates => shown.set_auto_check_updates(on),
        Setting::FastForwardLatch => shown.set_fast_forward_latch(on),
        Setting::DeveloperOptions => shown.set_developer_options(on),
        Setting::DiagnosticPanel => shown.set_diagnostic_panel(on),
        Setting::NoClip => shown.set_no_clip(on),
        Setting::FastForward => shown.set_fast_forward(on),
        Setting::ShowCollision => shown.set_show_collision(on),
        Setting::ShowEventIds => shown.set_show_event_ids(on),
    }
}

/// The keys the Confirm, Cancel and Sub steppers offer, as `100 + DIK_*` codes: [`KEY_CHOICES`],
/// then each key `settings` binds that the list lacks (a game rebound it), so the binding shows
/// and an edit of another setting leaves it alone.
pub(super) fn key_codes(settings: &PlayerSettings) -> Vec<u32> {
    let mut codes = KEY_CHOICES.to_vec();
    for code in [settings.key_confirm, settings.key_cancel, settings.key_sub] {
        if !codes.contains(&code) {
            codes.push(code);
        }
    }
    codes
}

/// Hands the component the names of the keys of `codes`, in order. A code naming no key reads as
/// its number.
pub(super) fn set_key_model(ui: &SettingsModal, codes: &[u32]) {
    let model: Vec<SharedString> = codes
        .iter()
        .map(|&code| match key_name(code) {
            "" => SharedString::from(tr::settings_key_number(code)),
            name => SharedString::from(name),
        })
        .collect();
    ui.set_key_names(ModelRc::new(VecModel::from(model)));
}

/// Hands the component the names of the `SoundFont` chips.
pub(super) fn set_soundfont_model(ui: &SettingsModal, names: &[String]) {
    let model: Vec<SharedString> = names.iter().map(SharedString::from).collect();
    ui.set_soundfont_names(ModelRc::new(VecModel::from(model)));
}

impl SlintOverlay {
    /// What the modal may show and edit.
    pub fn policy(&self) -> &SettingsPolicy {
        &self.policy
    }

    /// Takes `policy` as what the modal may show and edit: the rows, cards and tabs follow it at
    /// once, and a tab it drops gives way to the first one it keeps.
    pub fn set_policy(&mut self, policy: SettingsPolicy) {
        if policy == self.policy {
            return;
        }
        self.pages = Pages::of(&policy);
        self.policy = policy;
        self.active_slider = None;
        self.push_policy();
        let shown = SettingsTab::from_index(usize::try_from(self.shown.tab).unwrap_or(0));
        let tab = index(self.pages.resolve_tab(shown).index());
        if tab != self.shown.tab {
            self.ui.set_active_tab(tab);
            self.shown.tab = tab;
        }
        self.set_focused_row(self.focused);
        self.window.request_redraw();
        self.fresh = true;
    }

    /// The tabs that hold something under the policy, in header order.
    pub fn visible_tabs(&self) -> &[SettingsTab] {
        self.pages.tabs()
    }

    /// Whether the modal is one flat "Settings" sheet with no tab bar.
    pub fn is_single_page(&self) -> bool {
        self.pages.is_flat()
    }

    /// Hands the component what the policy shows: each row and card, the pages of a flat sheet,
    /// the tabs of the bar.
    pub(super) fn push_policy(&self) {
        let shown = self.ui.global::<Shown>();
        for setting in SHOWN_ROWS {
            show_row(&shown, setting, pages::shows(&self.policy, setting));
        }
        shown.set_key_confirm_label(Setting::KeyConfirm.label_in(&self.policy).as_ref().into());
        shown.set_key_cancel_label(Setting::KeyCancel.label_in(&self.policy).as_ref().into());
        shown.set_key_sub_label(Setting::KeySub.label_in(&self.policy).as_ref().into());
        let visible = |key: &str| self.policy.is_setting_visible(key);
        shown.set_portrait_position(visible("portrait_position"));
        shown.set_send_correction(self.policy.preset() == wolf_host::pack_config::PackPreset::Full);
        shown.set_vsync_mode(visible("vsync_mode"));
        shown.set_frame_interpolation(visible("frame_interpolation"));
        shown.set_subpixel_scrolling(visible("subpixel_scrolling"));
        shown.set_camera_smoothing(visible("camera_smoothing"));
        let has = |tab: SettingsTab| self.pages.tabs().contains(&tab);
        shown.set_controls_page(has(SettingsTab::Controls));
        shown.set_touch_page(has(SettingsTab::Touch));
        shown.set_display_page(has(SettingsTab::Display));
        shown.set_audio_page(has(SettingsTab::Audio));
        shown.set_system_page(has(SettingsTab::System));
        shown.set_update_check(
            self.policy.settings_menu_enabled() && self.policy.show_update_check(),
        );
        shown.set_app_chrome(self.pages.app_chrome());
        shown.set_show_engine_credit(self.policy.show_engine_credit());
        self.push_links();
        self.push_accent();
        // The note names the keys of the HUD and of the app's own menu.
        shown.set_hint_banner(self.pages.app_chrome());
        let entries: Vec<TabEntry> = self
            .pages
            .tab_bar()
            .iter()
            .map(|tab| TabEntry {
                title: tab.name().into(),
                id: index(tab.index()),
            })
            .collect();
        self.ui
            .set_tab_entries(ModelRc::new(VecModel::from(entries)));
        self.ui.set_single_page(self.pages.is_flat());
    }

    /// Hands the component the creator's links: their labels and the addresses the buttons open.
    fn push_links(&self) {
        let links = &self.policy.branding().links;
        let labels: Vec<SharedString> = links
            .iter()
            .map(|link| link.label.as_str().into())
            .collect();
        self.link_spots.borrow_mut().clear();
        self.ui
            .set_creator_links(ModelRc::new(VecModel::from(labels)));
        *self.link_urls.borrow_mut() = links.iter().map(|link| link.url.clone()).collect();
    }

    /// Hands the component's palette the pack's accent colour, with the colour that is drawn on
    /// it. An accent that cannot be seen on the surface of the theme shown (a near-black one on
    /// the obsidian theme) is left out: the palette keeps its own primary.
    pub(super) fn push_accent(&self) {
        let pal = self.ui.global::<Pal>();
        let surface = if pal.get_light() {
            accent::MODAL_LIGHT
        } else {
            accent::MODAL_DARK
        };
        let legible = accent::of(&self.policy).filter(|&color| accent::readable_on(color, surface));
        if let Some(color) = legible {
            let slint_color =
                |c: wolf_host::pack_config::RgbColor| slint::Color::from_rgb_u8(c.r, c.g, c.b);
            pal.set_accent(slint_color(color));
            pal.set_on_accent(slint_color(color.contrast_foreground()));
        }
        pal.set_has_accent(legible.is_some());
    }

    /// Where the ring of the built-in overlay's row `row` of the page showing `tab` goes on the
    /// component: the page that holds it (on a flat sheet) and its place there, `-1`s for none.
    pub(super) fn focus_of(
        &self,
        tab: SettingsTab,
        developer_unlocked: bool,
        row: Option<usize>,
    ) -> (i32, i32) {
        row.and_then(|row| {
            self.pages
                .locate(&self.policy, tab, developer_unlocked, row)
        })
        .map_or((-1, -1), |(owner, place)| {
            (index(owner.index()), index(place))
        })
    }
}
