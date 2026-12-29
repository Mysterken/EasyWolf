//! The overlay's input: navigation keys, clicks, drags, the tab reset, and the hit tests
//! of the rows, the launcher button and the gear.

use super::*;

impl SettingsOverlay {
    /// Handles keyboard / gamepad input. Returns true if consumed: every input is while the modal
    /// is open, none is while it is closed.
    pub fn handle_nav(
        &mut self,
        nav: SettingsNav,
        settings: &mut PlayerSettings,
        soundfonts: &[String],
    ) -> bool {
        let SettingsOverlayState::Open { tab, selected_row } = self.state else {
            return false;
        };
        let rows = self.page_rows(tab, settings.developer_options);
        let row = selected_row.min(rows.len().saturating_sub(1));
        let current = rows.get(row).copied();
        match nav {
            SettingsNav::Back => {
                self.close();
                return true;
            }
            SettingsNav::NextTab | SettingsNav::PrevTab if self.pages.is_flat() => {}
            SettingsNav::NextTab => self.switch_tab(self.pages.step(tab, true)),
            SettingsNav::PrevTab => self.switch_tab(self.pages.step(tab, false)),
            // A page with no row for a pad (only the Slint modal's own) keeps row 0.
            SettingsNav::Up | SettingsNav::Down if rows.is_empty() => {}
            SettingsNav::Up => self.select_row((row + rows.len() - 1) % rows.len()),
            SettingsNav::Down => self.select_row((row + 1) % rows.len()),
            SettingsNav::Left => {
                if let Some(setting) = current {
                    self.adjust_row(setting, settings, soundfonts, false);
                }
            }
            SettingsNav::Right => {
                if let Some(setting) = current {
                    self.adjust_row(setting, settings, soundfonts, true);
                }
            }
            SettingsNav::Confirm => {
                if let Some(setting) = current {
                    if matches!(setting.kind(), Kind::Toggle | Kind::Choice) {
                        self.adjust_row(setting, settings, soundfonts, true);
                    }
                    self.open_diagnostic |= setting == Setting::DiagnosticPanel;
                }
            }
            SettingsNav::ResetDefaults => self.reset_current_tab(settings),
        }
        self.policy.apply_locks(settings);
        self.clamp_row(settings);
        true
    }

    /// Left / Right on a row ([`Setting::adjust`]); a key row passes over the keys the policy
    /// locks on the other ones.
    fn adjust_row(
        &self,
        setting: Setting,
        settings: &mut PlayerSettings,
        soundfonts: &[String],
        forward: bool,
    ) {
        if matches!(
            setting,
            Setting::KeyConfirm | Setting::KeyCancel | Setting::KeySub
        ) {
            setting.cycle_key_avoiding(settings, forward, &locked_keys(&self.policy));
        } else {
            setting.adjust(settings, soundfonts, forward);
        }
    }

    /// Hit-tests and handles a discrete mouse / touch press at window pixel `(x, y)` on a canvas
    /// of `canvas_width` x `canvas_height`: a button, a tab, a toggle, a choice arrow, or the
    /// first position of a slider. Call it once per press; the movement that follows goes to
    /// [`Self::handle_drag`], which never flips a toggle or cycles a choice. Returns true if
    /// consumed: any press inside the canvas is while the modal is open, since the backdrop
    /// covers it all (a press on the backdrop outside the card closes the modal).
    pub fn handle_click(
        &mut self,
        x: i32,
        y: i32,
        settings: &mut PlayerSettings,
        canvas_width: u32,
        canvas_height: u32,
        soundfonts: &[String],
    ) -> bool {
        let SettingsOverlayState::Open { tab, selected_row } = self.state else {
            return false;
        };
        self.drag_row = None;
        let inside = |v: i32, limit: u32| v >= 0 && i64::from(v) < i64::from(limit);
        if !inside(x, canvas_width) || !inside(y, canvas_height) {
            return false;
        }
        let layout = self.layout(canvas_width, canvas_height);
        if !contains(layout.card, x, y) {
            self.close();
            return true;
        }

        if contains(layout.close_x, x, y) || contains(layout.close, x, y) {
            self.close();
            return true;
        }
        if contains(layout.launcher, x, y) {
            self.return_to_launcher = true;
            self.close();
            return true;
        }
        if contains(layout.reset, x, y) {
            self.reset_current_tab(settings);
            self.clamp_row(settings);
            return true;
        }
        for (header, bounds) in layout.tab_rects(self.pages.tab_bar()).into_iter().flatten() {
            if contains(bounds, x, y) {
                self.switch_tab(header);
                return true;
            }
        }
        let rows = self.page_rows(tab, settings.developer_options);
        let first = first_visible_row(selected_row, rows.len());
        for (index, setting) in rows
            .iter()
            .copied()
            .enumerate()
            .skip(first)
            .take(MAX_ROWS as usize)
        {
            let row = layout.row_rect(index - first);
            if !contains(row, x, y) {
                continue;
            }
            self.select_row(index);
            if setting.kind() == Kind::Slider {
                self.drag_row = Some(index);
            }
            match setting.kind() {
                Kind::Choice => {
                    if let Some(forward) = choice_arrow(&layout, row, x, y) {
                        self.adjust_row(setting, settings, soundfonts, forward);
                    }
                }
                _ => click_row(&layout, row, setting, x, y, settings, soundfonts),
            }
            self.policy.apply_locks(settings);
            self.open_diagnostic |= setting == Setting::DiagnosticPanel;
            self.clamp_row(settings);
            return true;
        }
        true
    }

    /// Handles a mouse / touch pointer that moved while held, to window pixel `(x, y)` on a canvas
    /// of `canvas_width` x `canvas_height`. Only a slider follows it: one the press began on
    /// (wherever the pointer has gone since, the ends holding), else the one under the pointer.
    /// A toggle, a choice, a tab, a button or the blank card does nothing, so a finger that
    /// wobbles or slides across them edits nothing. Returns true if a slider was set.
    pub fn handle_drag(
        &mut self,
        x: i32,
        y: i32,
        settings: &mut PlayerSettings,
        canvas_width: u32,
        canvas_height: u32,
    ) -> bool {
        let SettingsOverlayState::Open { tab, selected_row } = self.state else {
            return false;
        };
        let layout = self.layout(canvas_width, canvas_height);
        let rows = self.page_rows(tab, settings.developer_options);
        let first = first_visible_row(selected_row, rows.len());
        let shown = first..rows.len().min(first + MAX_ROWS as usize);
        let under_pointer = || {
            shown
                .clone()
                .find(|&i| contains(layout.row_rect(i - first), x, y))
        };
        let Some(index) = self.drag_row.or_else(under_pointer) else {
            return false;
        };
        let Some(setting) = rows.get(index).copied() else {
            return false;
        };
        let (Kind::Slider, Some(spec)) = (setting.kind(), setting.slider()) else {
            return false;
        };
        let track = layout.track(layout.control(layout.row_rect(index.saturating_sub(first))));
        setting.set_slider_index(settings, step_at(track, spec, x));
        self.policy.apply_locks(settings);
        true
    }

    /// Resets the settings the page shows to the policy's defaults (an unpackaged game's are
    /// the engine's) and applies the locks again. A setting that is hidden or locked is not
    /// the page's to reset.
    pub fn reset_current_tab(&self, settings: &mut PlayerSettings) {
        let Some(tab) = self.active_tab() else {
            return;
        };
        let defaults = self.policy.defaults();
        // The developer rows of `System` reset while they show; the gate that shows them stays
        // as the player set it, or the rows would vanish under the finger that reset them.
        for setting in self.page_rows(tab, settings.developer_options) {
            if setting != Setting::DeveloperOptions {
                setting.reset(settings, &defaults);
            }
        }
        self.reset_slint_only_rows(tab, settings, &defaults);
        self.policy.apply_locks(settings);
    }

    /// The part of [`Self::reset_current_tab`] for the rows only the Slint modal shows.
    fn reset_slint_only_rows(
        &self,
        tab: SettingsTab,
        settings: &mut PlayerSettings,
        defaults: &PlayerSettings,
    ) {
        let flat = self.pages.is_flat();
        if (flat || tab == SettingsTab::System)
            && pages::shows(&self.policy, Setting::FastForwardLatch)
        {
            Setting::FastForwardLatch.reset(settings, defaults);
        }
        // An unpackaged game's "Reset Tab" leaves the Display tab's extra choices alone.
        if self.policy.preset() == PackPreset::Full {
            return;
        }
        let visible = |key: &str| self.policy.is_setting_visible(key);
        if flat || tab == SettingsTab::Display {
            if visible("theme_mode") {
                settings.theme_mode = defaults.theme_mode;
            }
            if visible("portrait_position") {
                settings.portrait_position = defaults.portrait_position;
            }
            if visible("vsync_mode") {
                settings.vsync_mode = defaults.vsync_mode;
            }
            if visible("frame_interpolation") {
                settings.frame_interpolation = defaults.frame_interpolation;
            }
            if visible("subpixel_scrolling") {
                settings.subpixel_scrolling = defaults.subpixel_scrolling;
            }
            if visible("camera_smoothing") {
                settings.camera_smoothing = defaults.camera_smoothing;
            }
        }
        if (flat || tab == SettingsTab::System) && visible("menu_language") {
            settings.menu_language = defaults.menu_language;
        }
        if (flat || tab == SettingsTab::System) && visible("auto_check_updates") {
            Setting::AutoCheckUpdates.reset(settings, defaults);
        }
    }
}

impl SettingsOverlay {
    /// Bounds of settings row `index` of the open card in a `canvas_width` x `canvas_height`
    /// window, for a front end that aims a press at a row.
    pub fn row_bounds(canvas_width: u32, canvas_height: u32, index: usize) -> HudBounds {
        Layout::new(canvas_width, canvas_height).row_rect(index)
    }

    /// Bounds of the "Return to Launcher" button of the open card in a `canvas_width` x
    /// `canvas_height` window, for a front end that aims a press at it.
    pub fn launcher_bounds(canvas_width: u32, canvas_height: u32) -> HudBounds {
        Layout::new(canvas_width, canvas_height).launcher
    }

    /// Bounds of the persistent menu gear button shown when closed, in its default top-right
    /// corner.
    pub fn gear_bounds(canvas_width: u32, canvas_height: u32) -> HudBounds {
        Layout::gear(canvas_width, canvas_height, GearCorner::TopRight)
    }

    /// Bounds of the gear button given where the diagnostic HUD sits: the top-left corner when an
    /// active HUD is in the top-right one, so the two never overlap, the top-right corner
    /// otherwise.
    pub fn gear_bounds_avoiding(
        canvas_width: u32,
        canvas_height: u32,
        hud_corner: HudCorner,
        hud_active: bool,
    ) -> HudBounds {
        Layout::gear(
            canvas_width,
            canvas_height,
            gear_corner(hud_corner, hud_active),
        )
    }

    /// Hit-tests the persistent gear button in its default corner.
    pub fn hit_test_gear(x: i32, y: i32, canvas_width: u32, canvas_height: u32) -> bool {
        contains(Self::gear_bounds(canvas_width, canvas_height), x, y)
    }

    /// Hit-tests the gear button where [`Self::gear_bounds_avoiding`] puts it.
    pub fn hit_test_gear_avoiding(
        x: i32,
        y: i32,
        canvas_width: u32,
        canvas_height: u32,
        hud_corner: HudCorner,
        hud_active: bool,
    ) -> bool {
        contains(
            Self::gear_bounds_avoiding(canvas_width, canvas_height, hud_corner, hud_active),
            x,
            y,
        )
    }
}

/// The slider step nearest column `x` of `track`, the ends holding for a column past them.
pub(super) fn step_at(track: HudBounds, spec: SliderSpec, x: i32) -> u16 {
    let along = u64::try_from(i64::from(x) - i64::from(track.x))
        .unwrap_or(0)
        .min(u64::from(track.width));
    let width = u64::from(track.width.max(1));
    let steps = u64::from(spec.steps);
    // Round to the nearest step.
    let index = (along * steps * 2 + width) / (2 * width);
    u16::try_from(index).unwrap_or(spec.steps)
}

/// The way a press at `(x, y)` inside the choice row `row` cycles it: back on the left arrow,
/// on past it; `None` on the label, where selecting the row is all a press does.
fn choice_arrow(layout: &Layout, row: HudBounds, x: i32, y: i32) -> Option<bool> {
    let control = layout.control(row);
    if y < control.y || x < control.x {
        return None;
    }
    Some(x >= control.x.saturating_add_unsigned(layout.m(ARROW_W)))
}

/// The keys (`100 + DIK_*`) the policy locks on a key row.
pub(crate) fn locked_keys(policy: &SettingsPolicy) -> Vec<u32> {
    ["key_confirm", "key_cancel", "key_sub"]
        .into_iter()
        .filter_map(|key| policy.locked_value(key)?.parse().ok())
        .collect()
}

/// Applies a press at `(x, y)` inside the row `setting` occupies.
pub(super) fn click_row(
    layout: &Layout,
    row: HudBounds,
    setting: Setting,
    x: i32,
    y: i32,
    settings: &mut PlayerSettings,
    soundfonts: &[String],
) {
    let control = layout.control(row);
    // The upper line of a stacked row is its label.
    let on_label = y < control.y;
    match setting.kind() {
        Kind::Toggle => setting.adjust(settings, soundfonts, true),
        Kind::Choice => {
            if let Some(forward) = choice_arrow(layout, row, x, y) {
                setting.adjust(settings, soundfonts, forward);
            }
        }
        // The whole row is the button.
        Kind::Button => {}
        Kind::Slider => {
            let track = layout.track(control);
            let slack = layout.m(2);
            let left = track.x.saturating_sub_unsigned(slack);
            let right = track
                .x
                .saturating_add_unsigned(track.width.saturating_add(slack));
            let (Some(spec), true) = (setting.slider(), !on_label && x >= left && x < right) else {
                return;
            };
            setting.set_slider_index(settings, step_at(track, spec, x));
        }
    }
}
