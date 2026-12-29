//! What a [`SettingsPolicy`] leaves of the modal: the rows that show, the tabs that still hold
//! something, and whether what is left is one flat page.
//!
//! The built-in overlay (which a pad and a keyboard drive) and the Slint modal (which draws) both
//! read it, so the two agree on the tabs and on the numbering of the rows.

use wolf_host::pack_config::{PackPreset, SettingsPolicy};

use super::{Kind, Setting, SettingsTab};

/// The most settings a flat page takes however many tabs they come from.
const FLAT_SETTINGS_MAX: usize = 6;

/// The settings of the Display tab that only the Slint modal has a row for.
pub(crate) const DISPLAY_EXTRA_KEYS: [&str; 6] = [
    "portrait_position",
    "theme_mode",
    "vsync_mode",
    "frame_interpolation",
    "subpixel_scrolling",
    "camera_smoothing",
];

/// Whether `policy` shows the row of `setting`.
pub(crate) fn shows(policy: &SettingsPolicy, setting: Setting) -> bool {
    match setting {
        // An action, not a setting: it goes with the HUD it opens.
        Setting::DiagnosticPanel => policy.settings_menu_enabled() && hud_allowed(policy),
        // The latch is the speed's touch switch and goes with the speed.
        Setting::FastForwardLatch => policy.is_setting_visible("fast_forward_speed"),
        _ => setting
            .key()
            .is_some_and(|key| policy.is_setting_visible(key)),
    }
}

/// Whether the player may open the diagnostic panel and change the HUD: the HUD exists and its
/// mode is not forced.
pub(crate) fn hud_allowed(policy: &SettingsPolicy) -> bool {
    policy.dev_hud_enabled() && !policy.is_locked("hud_mode")
}

/// Whether the developer rows can ever show: Developer Mode is not forced off.
fn developer_reachable(policy: &SettingsPolicy) -> bool {
    policy.locked_value("developer_options") != Some("0")
}

/// The rows of `tab` that `policy` shows, in the tab's order, with the developer rows when
/// `developer_unlocked`.
pub(crate) fn tab_rows(
    policy: &SettingsPolicy,
    tab: SettingsTab,
    developer_unlocked: bool,
) -> impl Iterator<Item = Setting> + '_ {
    tab.rows(developer_unlocked)
        .iter()
        .copied()
        .filter(|&setting| shows(policy, setting))
}

/// How many settings `tab` can show under `policy`, the Slint-only rows included and the actions
/// left out. It does not follow the Developer Mode switch, so that flipping it never changes the
/// shape of the modal.
fn setting_count(policy: &SettingsPolicy, tab: SettingsTab) -> usize {
    let developer = developer_reachable(policy);
    let rows = tab_rows(policy, tab, developer)
        .filter(|setting| setting.kind() != Kind::Button)
        .count();
    let visible = |key: &&str| policy.is_setting_visible(key);
    let extra = match tab {
        SettingsTab::Display => DISPLAY_EXTRA_KEYS.iter().filter(|k| visible(k)).count(),
        SettingsTab::System => {
            // Without the developer rows the speed still has its latch.
            let latch = !developer && shows(policy, Setting::FastForwardLatch);
            usize::from(visible(&"auto_check_updates"))
                + usize::from(visible(&"menu_language"))
                + usize::from(latch)
        }
        SettingsTab::Controls | SettingsTab::Touch | SettingsTab::Audio => 0,
    };
    rows + extra
}

/// Whether `tab` offers an action, which keeps it even with no setting of its own. The creator's
/// links are the System tab's.
fn has_action(policy: &SettingsPolicy, tab: SettingsTab) -> bool {
    tab == SettingsTab::System
        && (policy.show_update_check()
            || !policy.branding().links.is_empty()
            || (developer_reachable(policy) && shows(policy, Setting::DiagnosticPanel)))
}

/// The shape of the modal under a policy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Pages {
    /// The tabs that hold something, in header order. A flat page lays their rows out one tab
    /// after the other.
    tabs: Vec<SettingsTab>,
    flat: bool,
    app_chrome: bool,
}

impl Pages {
    /// The shape `policy` gives the modal: the tabs with nothing to show are dropped, and what
    /// is left is one flat page when it is a single tab or no more than `FLAT_SETTINGS_MAX`
    /// settings.
    pub(crate) fn of(policy: &SettingsPolicy) -> Self {
        // The app's own cards (about, credits, storage, log export) are the unpackaged app's.
        let full = policy.preset() == PackPreset::Full;
        let holds = |tab: SettingsTab| setting_count(policy, tab) > 0 || has_action(policy, tab);
        let tabs: Vec<SettingsTab> = SettingsTab::ORDER
            .into_iter()
            .filter(|&tab| holds(tab) || (full && tab == SettingsTab::System))
            .collect();
        let total: usize = SettingsTab::ORDER
            .into_iter()
            .map(|tab| setting_count(policy, tab))
            .sum();
        let flat = tabs.len() <= 1 || total <= FLAT_SETTINGS_MAX;
        let tabs = if flat {
            // The flat page has none of the app's cards: a tab kept for them alone goes.
            tabs.into_iter().filter(|&tab| holds(tab)).collect()
        } else {
            tabs
        };
        Self {
            tabs,
            flat,
            app_chrome: full && !flat,
        }
    }

    /// The tabs that hold something.
    pub(crate) fn tabs(&self) -> &[SettingsTab] {
        &self.tabs
    }

    /// The tabs of the tab bar: none on a flat page.
    pub(crate) fn tab_bar(&self) -> &[SettingsTab] {
        if self.flat { &[] } else { &self.tabs }
    }

    /// Whether the modal is one flat page with no tab bar.
    pub(crate) fn is_flat(&self) -> bool {
        self.flat
    }

    /// Whether the System tab has the app's own cards.
    pub(crate) fn app_chrome(&self) -> bool {
        self.app_chrome
    }

    /// `wanted` when the modal has that tab, else the first it has.
    pub(crate) fn resolve_tab(&self, wanted: SettingsTab) -> SettingsTab {
        if self.tabs.contains(&wanted) {
            wanted
        } else {
            self.tabs.first().copied().unwrap_or(wanted)
        }
    }

    /// The tab after (or before) `current` among the shown ones, wrapping around.
    pub(crate) fn step(&self, current: SettingsTab, forward: bool) -> SettingsTab {
        super::cycle(current, &self.tabs, forward)
    }

    /// The rows of the page that shows `tab`: on a flat page, those of every tab.
    pub(crate) fn rows(
        &self,
        policy: &SettingsPolicy,
        tab: SettingsTab,
        developer_unlocked: bool,
    ) -> Vec<Setting> {
        if self.flat {
            self.tabs
                .iter()
                .flat_map(|&tab| tab_rows(policy, tab, developer_unlocked))
                .collect()
        } else {
            tab_rows(policy, tab, developer_unlocked).collect()
        }
    }

    /// The tab that holds row `row` of the page showing `tab`, and the row's place among all the
    /// rows of that tab (shown or not), which is how the Slint pages number them.
    pub(crate) fn locate(
        &self,
        policy: &SettingsPolicy,
        tab: SettingsTab,
        developer_unlocked: bool,
        row: usize,
    ) -> Option<(SettingsTab, usize)> {
        let setting = *self.rows(policy, tab, developer_unlocked).get(row)?;
        SettingsTab::ORDER.into_iter().find_map(|owner| {
            owner
                .rows(developer_unlocked)
                .iter()
                .position(|&candidate| candidate == setting)
                .map(|place| (owner, place))
        })
    }
}
