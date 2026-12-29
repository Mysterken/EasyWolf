//! Drawing the overlay: the card, tabs, rows and footer, the controls of each row, and
//! the gear button.

use wolf_text::tr;
use super::*;
use crate::accent;
use wolf_host::pack_config::RgbColor;

/// The colours the pack's accent changes in the overlay: the active tab, the fills of a switch
/// and a slider, and the chevrons and "Open" labels. Without an accent, the built-in ones.
#[derive(Debug, Clone, Copy)]
pub(super) struct Ink {
    pub(super) tab_top: Color,
    pub(super) tab_bottom: Color,
    pub(super) on_tab: Color,
    pub(super) toggle_on: Color,
    pub(super) slider_fill: Color,
    pub(super) text: Color,
}

impl Ink {
    /// The colours `policy` gives. A thin mark in the accent (a fill, a chevron, a label) is kept
    /// to an accent that can be seen on the card; the active tab's pill carries its own label
    /// colour and takes any accent.
    pub(super) fn of(policy: &SettingsPolicy) -> Self {
        let plain = Self {
            tab_top: ACCENT_TOP,
            tab_bottom: ACCENT_BOTTOM,
            on_tab: ON_ACCENT,
            toggle_on: TOGGLE_ON_TRACK,
            slider_fill: SLIDER_FILL,
            text: ACCENT,
        };
        let Some(color) = accent::of(policy) else {
            return plain;
        };
        let tab = Self {
            tab_top: accent::canvas(color),
            tab_bottom: accent::canvas(accent::shade(color, 85)),
            on_tab: accent::canvas(color.contrast_foreground()),
            ..plain
        };
        let card = RgbColor::new(0x0F, 0x17, 0x2A);
        if !accent::readable_on(color, card) {
            return tab;
        }
        let mark = accent::canvas(color);
        Self {
            toggle_on: mark,
            slider_fill: mark,
            text: mark,
            ..tab
        }
    }
}

impl SettingsOverlay {
    /// Renders the modal overlay. Zero writes and zero allocations when closed.
    pub fn render(
        &self,
        canvas: &mut OverlayCanvas<'_>,
        settings: &PlayerSettings,
        soundfonts: &[String],
    ) {
        let SettingsOverlayState::Open { tab, selected_row } = self.state else {
            return;
        };
        let _ = soundfonts; // The names show only once chosen, through `settings.soundfont`.
        let layout = self.layout(canvas.width, canvas.height);
        let rows = self.page_rows(tab, settings.developer_options);
        canvas.fill_rect(0, 0, canvas.width, canvas.height, BACKDROP);
        draw_card(canvas, &layout);
        draw_header(canvas, &layout);
        let ink = Ink::of(&self.policy);
        draw_tabs(canvas, &layout, self.pages.tab_bar(), (tab, &ink));
        draw_rows(
            canvas,
            &layout,
            (&rows, selected_row),
            (settings, &self.policy, &ink),
        );
        draw_footer(canvas, &layout, self.reset_label());
    }
}

/// The card the modal stands on: a shadow, a gradient and a border.
fn draw_card(canvas: &mut OverlayCanvas<'_>, layout: &Layout) {
    let m = |n: u32| layout.scale.saturating_mul(n);
    let card = layout.card;
    let radius = m(12);
    canvas.draw_shadow_rounded_rect(
        card.x,
        card.y,
        card.width,
        card.height,
        radius,
        to_i32(m(6)),
        m(16),
        CARD_SHADOW,
    );
    canvas.fill_rounded_gradient_v(
        card.x,
        card.y,
        card.width,
        card.height,
        radius,
        CARD_TOP,
        CARD_BOTTOM,
    );
    canvas.stroke_rounded_rect(card.x, card.y, card.width, card.height, radius, CARD_BORDER);
}

/// The header: the title and the close cross.
fn draw_header(canvas: &mut OverlayCanvas<'_>, layout: &Layout) {
    let scale = layout.scale;
    let m = |n: u32| scale.saturating_mul(n);
    let title_x = layout.card.x.saturating_add_unsigned(m(PAD));
    let header_y = centered_y(layout.close_x, scale);
    canvas.draw_text("SETTINGS", title_x, header_y, scale, TEXT);
    let close_size = m(10);
    let close_cx = layout
        .close_x
        .x
        .saturating_add_unsigned(layout.close_x.width.saturating_sub(close_size / 2 + m(2)));
    let close_cy = layout
        .close_x
        .y
        .saturating_add_unsigned(layout.close_x.height / 2);
    canvas.draw_vector_icon(VectorIcon::Close, close_cx, close_cy, close_size, TEXT_DIM);
}

/// The tab bar of `tabs` (empty on a flat page), the open tab `tab` lit.
fn draw_tabs(
    canvas: &mut OverlayCanvas<'_>,
    layout: &Layout,
    tabs: &[SettingsTab],
    (tab, ink): (SettingsTab, &Ink),
) {
    let scale = layout.scale;
    let m = |n: u32| scale.saturating_mul(n);
    for (header, bounds) in layout.tab_rects(tabs).into_iter().flatten() {
        let ink = if header == tab {
            canvas.fill_rounded_gradient_v(
                bounds.x,
                bounds.y,
                bounds.width,
                bounds.height,
                m(4),
                ink.tab_top,
                ink.tab_bottom,
            );
            ink.on_tab
        } else {
            canvas.fill_rounded_rect(bounds.x, bounds.y, bounds.width, bounds.height, m(4), PILL);
            TEXT_DIM
        };
        canvas.draw_text(
            header.name(),
            bounds.x.saturating_add_unsigned(m(4)),
            centered_y(bounds, scale),
            scale,
            ink,
        );
    }
}

/// The rows of the page that fit, scrolled to keep `selected_row` in view and highlighted.
fn draw_rows(
    canvas: &mut OverlayCanvas<'_>,
    layout: &Layout,
    (rows, selected_row): (&[Setting], usize),
    (settings, policy, ink): (&PlayerSettings, &SettingsPolicy, &Ink),
) {
    let scale = layout.scale;
    let m = |n: u32| scale.saturating_mul(n);
    let selected = selected_row.min(rows.len().saturating_sub(1));
    let first = first_visible_row(selected, rows.len());
    for (index, setting) in rows
        .iter()
        .copied()
        .enumerate()
        .skip(first)
        .take(MAX_ROWS as usize)
    {
        let row = layout.row_rect(index - first);
        if index == selected {
            canvas.fill_rounded_rect(row.x, row.y, row.width, row.height, m(3), ROW_HIGHLIGHT);
        }
        let text_y = centered_y(layout.label(row), scale);
        canvas.draw_text(
            &setting.label_in(policy),
            row.x.saturating_add_unsigned(m(4)),
            text_y,
            scale,
            TEXT,
        );
        draw_control(canvas, layout, row, setting, (settings, ink));
    }
}

/// The footer's buttons: reset, return to the launcher (when the layout has it), close.
fn draw_footer(canvas: &mut OverlayCanvas<'_>, layout: &Layout, reset_label: &str) {
    let scale = layout.scale;
    let m = |n: u32| scale.saturating_mul(n);
    for (bounds, label, icon) in [
        (layout.reset, reset_label, VectorIcon::Reset),
        (
            layout.launcher,
            tr::settings_return_to_launcher(),
            VectorIcon::LauncherHome,
        ),
        (layout.close, tr::settings_close(), VectorIcon::Close),
    ] {
        if bounds.width == 0 {
            continue;
        }
        draw_button(canvas, bounds, m(6));
        // The icon and the label are centered together on the button, or the label alone on a
        // button too narrow for both.
        let label_w = canvas.text_width(label, scale);
        let room = bounds.width.saturating_sub(m(8));
        let slot = if room >= label_w.saturating_add(m(FOOTER_ICON_SLOT)) {
            m(FOOTER_ICON_SLOT)
        } else {
            0
        };
        let inset = bounds.width.saturating_sub(label_w.saturating_add(slot)) / 2;
        let icon_x = bounds.x.saturating_add_unsigned(inset);
        let icon_size = m(FOOTER_ICON);
        if slot > 0 {
            canvas.draw_vector_icon(
                icon,
                icon_x.saturating_add_unsigned(icon_size / 2),
                bounds.y.saturating_add_unsigned(bounds.height / 2),
                icon_size,
                TEXT,
            );
        }
        canvas.draw_text(
            label,
            icon_x.saturating_add_unsigned(slot),
            centered_y(bounds, scale),
            scale,
            TEXT,
        );
    }
}

impl SettingsOverlay {
    /// Draws the persistent gear button where [`Self::gear_bounds_avoiding`] puts it; nothing
    /// while the modal is open.
    pub fn render_gear(
        &self,
        canvas: &mut OverlayCanvas<'_>,
        hud_corner: HudCorner,
        hud_active: bool,
    ) {
        if self.is_open() {
            return;
        }
        let bounds =
            Self::gear_bounds_avoiding(canvas.width, canvas.height, hud_corner, hud_active);
        let scale = ui_scale(canvas.width, canvas.height);
        let radius = scale.saturating_mul(6);
        canvas.fill_rounded_gradient_v(
            bounds.x,
            bounds.y,
            bounds.width,
            bounds.height,
            radius,
            GEAR_BACKGROUND_TOP,
            GEAR_BACKGROUND_BOTTOM,
        );
        canvas.stroke_rounded_rect(
            bounds.x,
            bounds.y,
            bounds.width,
            bounds.height,
            radius,
            CARD_BORDER,
        );
        let size = bounds.height.saturating_mul(7) / 10;
        canvas.draw_vector_icon(
            VectorIcon::Gear,
            bounds.x.saturating_add_unsigned(bounds.width / 2),
            bounds.y.saturating_add_unsigned(bounds.height / 2),
            size,
            TEXT,
        );
    }
}

/// Draws the frosted surface of a button at `bounds`: a gradient, brighter at the top, inside a
/// hairline border.
pub(super) fn draw_button(canvas: &mut OverlayCanvas<'_>, bounds: HudBounds, radius: u32) {
    canvas.fill_rounded_gradient_v(
        bounds.x,
        bounds.y,
        bounds.width,
        bounds.height,
        radius,
        BUTTON_TOP,
        BUTTON_BOTTOM,
    );
    canvas.stroke_rounded_rect(
        bounds.x,
        bounds.y,
        bounds.width,
        bounds.height,
        radius,
        BUTTON_BORDER,
    );
}

/// `value` as an `i32`, saturating.
pub(super) fn to_i32(value: u32) -> i32 {
    i32::try_from(value).unwrap_or(i32::MAX)
}

/// Draws the right-hand control of one row.
pub(super) fn draw_control(
    canvas: &mut OverlayCanvas<'_>,
    layout: &Layout,
    row: HudBounds,
    setting: Setting,
    (settings, ink): (&PlayerSettings, &Ink),
) {
    let control = layout.control(row);
    match setting.kind() {
        Kind::Toggle => draw_toggle(canvas, layout, control, setting.flag_value(settings), ink),
        Kind::Choice => draw_choice(canvas, layout, control, &setting.choice_text(settings), ink),
        Kind::Button => draw_open_button(canvas, layout, control, ink),
        Kind::Slider => draw_slider(canvas, layout, control, setting, (settings, ink)),
    }
}

/// A toggle's track and knob: the knob rides the left end when off and the right end when
/// on.
fn draw_toggle(
    canvas: &mut OverlayCanvas<'_>,
    layout: &Layout,
    control: HudBounds,
    on: bool,
    ink: &Ink,
) {
    let m = |n: u32| layout.scale.saturating_mul(n);
    let (track_w, track_h) = (m(TOGGLE_W), m(TOGGLE_H));
    let track_x = control
        .x
        .saturating_add_unsigned(control.width.saturating_sub(track_w));
    let track_y = control
        .y
        .saturating_add_unsigned(control.height.saturating_sub(track_h) / 2);
    let color = if on { ink.toggle_on } else { TOGGLE_OFF_TRACK };
    canvas.fill_rounded_rect(track_x, track_y, track_w, track_h, track_h / 2, color);
    let knob_r = m(TOGGLE_KNOB_R);
    let knob_cx = if on {
        track_x.saturating_add_unsigned(track_w.saturating_sub(m(8)))
    } else {
        track_x.saturating_add_unsigned(m(8))
    };
    let knob_cy = track_y.saturating_add_unsigned(track_h / 2);
    canvas.fill_rounded_rect(
        knob_cx.saturating_sub_unsigned(knob_r),
        knob_cy.saturating_sub_unsigned(knob_r),
        knob_r * 2,
        knob_r * 2,
        knob_r,
        TOGGLE_KNOB,
    );
}

/// A choice: an island with an arrow at each end and `text` centered between them.
fn draw_choice(
    canvas: &mut OverlayCanvas<'_>,
    layout: &Layout,
    control: HudBounds,
    text: &str,
    ink: &Ink,
) {
    let scale = layout.scale;
    let m = |n: u32| scale.saturating_mul(n);
    let arrow = m(ARROW_W);
    let pill_y = control.y.saturating_add_unsigned(m(1));
    canvas.fill_rounded_rect(
        control.x,
        pill_y,
        control.width,
        control.height.saturating_sub(m(2)),
        m(4),
        CHOICE_BG,
    );
    let arrow_size = m(10);
    let arrow_cy = control.y.saturating_add_unsigned(control.height / 2);
    canvas.draw_vector_icon(
        VectorIcon::ChevronLeft,
        control.x.saturating_add_unsigned(arrow / 2),
        arrow_cy,
        arrow_size,
        ink.text,
    );
    canvas.draw_vector_icon(
        VectorIcon::ChevronRight,
        control
            .x
            .saturating_add_unsigned(control.width.saturating_sub(arrow / 2)),
        arrow_cy,
        arrow_size,
        ink.text,
    );
    let middle = control.width.saturating_sub(arrow.saturating_mul(2));
    let left = control.x.saturating_add_unsigned(
        arrow.saturating_add(middle.saturating_sub(canvas.text_width(text, scale)) / 2),
    );
    canvas.draw_text(text, left, centered_y(control, scale), scale, TEXT);
}

/// A button row's "open" button, right-aligned.
fn draw_open_button(
    canvas: &mut OverlayCanvas<'_>,
    layout: &Layout,
    control: HudBounds,
    ink: &Ink,
) {
    let scale = layout.scale;
    let m = |n: u32| scale.saturating_mul(n);
    let label_w = canvas.text_width(tr::settings_open(), scale);
    let pill_w = label_w.saturating_add(m(12)).min(control.width);
    let pill_x = control
        .x
        .saturating_add_unsigned(control.width.saturating_sub(pill_w));
    let pill_y = control.y.saturating_add_unsigned(m(1));
    let pill_h = control.height.saturating_sub(m(2));
    draw_button(
        canvas,
        HudBounds {
            x: pill_x,
            y: pill_y,
            width: pill_w,
            height: pill_h,
        },
        m(6),
    );
    let left = pill_x.saturating_add_unsigned(pill_w.saturating_sub(label_w) / 2);
    canvas.draw_text(
        tr::settings_open(),
        left,
        centered_y(control, scale),
        scale,
        ink.text,
    );
}

/// A slider: the track, the fill to the setting's step, the grab handle on the end of the
/// fill, and the value beside it.
fn draw_slider(
    canvas: &mut OverlayCanvas<'_>,
    layout: &Layout,
    control: HudBounds,
    setting: Setting,
    (settings, ink): (&PlayerSettings, &Ink),
) {
    let Some(spec) = setting.slider() else { return };
    let scale = layout.scale;
    let m = |n: u32| scale.saturating_mul(n);
    let track = layout.track(control);
    let bar_h = m(4);
    let bar_y = control
        .y
        .saturating_add_unsigned(control.height.saturating_sub(bar_h) / 2);
    canvas.fill_rounded_rect(track.x, bar_y, track.width, bar_h, m(2), SLIDER_TRACK);
    let filled = track
        .width
        .saturating_mul(u32::from(setting.slider_index(settings)))
        / u32::from(spec.steps.max(1));
    canvas.fill_rounded_rect(track.x, bar_y, filled, bar_h, m(2), ink.slider_fill);
    let thumb_r = m(SLIDER_THUMB_R);
    let thumb_x = track
        .x
        .saturating_add_unsigned(filled)
        .saturating_sub_unsigned(thumb_r);
    let thumb_y = bar_y
        .saturating_add_unsigned(bar_h / 2)
        .saturating_sub_unsigned(thumb_r);
    canvas.fill_rounded_rect(
        thumb_x,
        thumb_y,
        thumb_r * 2,
        thumb_r * 2,
        thumb_r,
        SLIDER_THUMB,
    );
    canvas.stroke_rounded_rect(
        thumb_x,
        thumb_y,
        thumb_r * 2,
        thumb_r * 2,
        thumb_r,
        SLIDER_THUMB_BORDER,
    );
    let text = setting.slider_text(settings);
    let left = track
        .x
        .saturating_add_unsigned(track.width.saturating_add(m(SLIDER_THUMB_R + 4)));
    canvas.draw_text(&text, left, centered_y(control, scale), scale, TEXT);
}
