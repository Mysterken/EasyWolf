//! The overlay's geometry: the tab flow, the card and row layout, and the gear button's
//! corner.

use super::*;
use wolf_text::tr;

/// Whether the window pixel `(x, y)` is inside `bounds`.
pub(super) fn contains(bounds: HudBounds, x: i32, y: i32) -> bool {
    let (x, y) = (i64::from(x), i64::from(y));
    let (left, top) = (i64::from(bounds.x), i64::from(bounds.y));
    x >= left
        && y >= top
        && x < left + i64::from(bounds.width)
        && y < top + i64::from(bounds.height)
}

/// What of the modal's frame a policy decides.
#[derive(Debug, Clone, Copy)]
pub(super) struct Chrome<'a> {
    /// The tabs of the tab bar; empty for a flat page, which has none.
    pub(super) tabs: &'a [SettingsTab],
    /// The footer has "Return to Launcher".
    pub(super) launcher: bool,
}

impl Chrome<'static> {
    /// Every tab and button, as an unpackaged game has them.
    pub(super) const ALL: Self = Self {
        tabs: &SettingsTab::ORDER,
        launcher: true,
    };
}

/// Places the header pills of `tabs` from `left`, starting a new line whenever the next pill
/// would end past `right`. Returns the pills and how many lines they take (0 for no tab).
pub(super) fn flow_tabs(
    scale: u32,
    left: i32,
    right: i32,
    top: i32,
    tabs: &[SettingsTab],
) -> ([Option<(SettingsTab, HudBounds)>; TAB_COUNT], u32) {
    let m = |n: u32| scale.saturating_mul(n);
    let mut rects = [None; TAB_COUNT];
    let (mut x, mut y, mut lines) = (left, top, u32::from(!tabs.is_empty()));
    for (slot, &tab) in rects.iter_mut().zip(tabs) {
        let width = text_width(tab.name(), scale).saturating_add(m(8));
        if x > left && i64::from(x) + i64::from(width) > i64::from(right) {
            x = left;
            y = y.saturating_add_unsigned(m(TABS_H + LINE_GAP));
            lines += 1;
        }
        *slot = Some((
            tab,
            HudBounds {
                x,
                y,
                width,
                height: m(TABS_H),
            },
        ));
        x = x.saturating_add_unsigned(width.saturating_add(m(2)));
    }
    (rects, lines)
}

/// Where everything of the open modal sits in a window.
#[derive(Debug, Clone, Copy)]
pub(super) struct Layout {
    pub(super) scale: u32,
    /// Rows hold the label above the control: the card is too narrow for one line.
    pub(super) stacked: bool,
    /// Height of one row in units.
    pub(super) row_h: u32,
    pub(super) card: HudBounds,
    pub(super) close_x: HudBounds,
    pub(super) tabs_left: i32,
    pub(super) tabs_right: i32,
    pub(super) tabs_y: i32,
    pub(super) rows_top: i32,
    pub(super) reset: HudBounds,
    /// "Return to Launcher": between Reset and Close, or on its own line when stacked.
    pub(super) launcher: HudBounds,
    pub(super) close: HudBounds,
}

impl Layout {
    /// The layout of an unpackaged game's modal, with every tab and button.
    pub(super) fn new(canvas_width: u32, canvas_height: u32) -> Self {
        Self::fitted(canvas_width, canvas_height, Chrome::ALL)
    }

    /// The layout for a window: the largest scale (at most [`modal_scale`]) at which the card is
    /// no taller than the window and holds its rows, on one line each when the card is wide
    /// enough and stacked when it is not. A window too small for either gets the smallest scale.
    pub(super) fn fitted(canvas_width: u32, canvas_height: u32, chrome: Chrome<'_>) -> Self {
        let top_scale = modal_scale(canvas_width, canvas_height);
        for scale in (1..=top_scale).rev() {
            for stacked in [false, true] {
                let layout = Self::at(canvas_width, canvas_height, scale, stacked, chrome);
                if layout.fits(canvas_height) {
                    return layout;
                }
            }
        }
        Self::at(canvas_width, canvas_height, 1, false, chrome)
    }

    /// Whether the card is wide enough for its rows and no taller than the window.
    pub(super) fn fits(&self, canvas_height: u32) -> bool {
        let least = if self.stacked { STACKED_MIN } else { WIDE_MIN };
        self.card.width >= self.m(least) && self.card.height <= canvas_height
    }

    pub(super) fn at(
        canvas_width: u32,
        canvas_height: u32,
        scale: u32,
        stacked: bool,
        chrome: Chrome<'_>,
    ) -> Self {
        let m = |n: u32| scale.saturating_mul(n);

        let width = (canvas_width.saturating_mul(80) / 100)
            .clamp(m(WIDE_MIN), m(560))
            .min(canvas_width.saturating_sub(m(24)));
        let left = i32::try_from(canvas_width.saturating_sub(width) / 2).unwrap_or(0);
        let inner_left = left.saturating_add_unsigned(m(PAD));
        let inner_right = left.saturating_add_unsigned(width.saturating_sub(m(PAD)));

        // The tab pills wrap by width alone.
        let (_, tab_lines) = flow_tabs(scale, inner_left, inner_right, 0, chrome.tabs);
        let row_h = if stacked { STACKED_ROW_H } else { ROW_H };
        let footer_lines = match (stacked, chrome.launcher) {
            (false, _) => 1,
            (true, true) => 3,
            (true, false) => 2,
        };
        let height = m(card_units(tab_lines, row_h, footer_lines));
        let top = ((i64::from(canvas_height) - i64::from(height)) / 2).max(0);
        let top = i32::try_from(top).unwrap_or(0);
        let card = HudBounds {
            x: left,
            y: top,
            width,
            height,
        };

        let header_top = top.saturating_add_unsigned(m(PAD));
        let close_w = m(32);
        let close_x = HudBounds {
            x: inner_right.saturating_sub_unsigned(close_w),
            y: header_top,
            width: close_w,
            height: m(HEADER_H),
        };
        let tabs_y = header_top.saturating_add_unsigned(m(HEADER_H + HEADER_GAP));
        let rows_top =
            tabs_y.saturating_add_unsigned(m(stacked_lines(tab_lines, TABS_H) + SECTION_GAP));
        let footer_top = rows_top.saturating_add_unsigned(m(MAX_ROWS * row_h + SECTION_GAP));

        let (reset, launcher, close) = if stacked {
            let inner_w =
                u32::try_from(i64::from(inner_right) - i64::from(inner_left)).unwrap_or(0);
            let button = |line: u32| HudBounds {
                x: inner_left,
                y: footer_top.saturating_add_unsigned(m(line * (FOOTER_H + LINE_GAP))),
                width: inner_w,
                height: m(FOOTER_H),
            };
            (button(0), button(1), button(footer_lines - 1))
        } else {
            wide_footer(scale, inner_left, inner_right, footer_top)
        };
        // A button the modal has not covers no pixel, so nothing draws or presses it.
        let launcher = if chrome.launcher {
            launcher
        } else {
            HudBounds {
                width: 0,
                height: 0,
                ..launcher
            }
        };
        Self {
            scale,
            stacked,
            row_h,
            card,
            close_x,
            tabs_left: inner_left,
            tabs_right: inner_right,
            tabs_y,
            rows_top,
            reset,
            launcher,
            close,
        }
    }

    pub(super) fn m(&self, n: u32) -> u32 {
        self.scale.saturating_mul(n)
    }
}

/// The footer of a wide card, one line from `inner_left` to `inner_right` at `footer_top`: the
/// reset, launcher and close buttons, in that order.
fn wide_footer(
    scale: u32,
    inner_left: i32,
    inner_right: i32,
    footer_top: i32,
) -> (HudBounds, HudBounds, HudBounds) {
    let m = |n: u32| scale.saturating_mul(n);
    let inner_w = i64::from(inner_right) - i64::from(inner_left);
    // A window too small for the icons beside the labels gets the labels alone.
    let widths = |slot: u32| {
        let button_w =
            |label: &str| text_width(label, scale).saturating_add(m(8).saturating_add(slot));
        (
            button_w(tr::settings_reset_tab()),
            button_w(tr::settings_return_to_launcher()),
            button_w(tr::settings_close()),
        )
    };
    let with_icons = widths(m(FOOTER_ICON_SLOT));
    let total = i64::from(with_icons.0) + i64::from(with_icons.1) + i64::from(with_icons.2);
    let (reset_w, launcher_w, close_w) = if total <= inner_w {
        with_icons
    } else {
        widths(0)
    };
    let reset_end = i64::from(inner_left) + i64::from(reset_w);
    let close_start = i64::from(inner_right) - i64::from(close_w);
    // Centered in the gap between the two, and never closer to Reset than to Close's side of the
    // gap when the gap is too narrow for it.
    let centered = (reset_end + close_start - i64::from(launcher_w)) / 2;
    let launcher_x = centered.max(reset_end);
    let at = |x: i64, width: u32| HudBounds {
        x: i32::try_from(x).unwrap_or(0),
        y: footer_top,
        width,
        height: m(FOOTER_H),
    };
    (
        at(i64::from(inner_left), reset_w),
        at(launcher_x, launcher_w),
        at(close_start, close_w),
    )
}

impl Layout {
    /// The header pills of `tabs`, left to right, wrapping onto a second line on a card too
    /// narrow for them. `tabs` is the one the layout was made for.
    pub(super) fn tab_rects(
        &self,
        tabs: &[SettingsTab],
    ) -> [Option<(SettingsTab, HudBounds)>; TAB_COUNT] {
        flow_tabs(
            self.scale,
            self.tabs_left,
            self.tabs_right,
            self.tabs_y,
            tabs,
        )
        .0
    }

    pub(super) fn row_rect(&self, index: usize) -> HudBounds {
        let index = u32::try_from(index).unwrap_or(u32::MAX);
        HudBounds {
            x: self.card.x.saturating_add_unsigned(self.m(PAD)),
            y: self.rows_top.saturating_add_unsigned(
                self.m(self.row_h)
                    .saturating_mul(index)
                    .saturating_add(self.m(1)),
            ),
            width: self.card.width.saturating_sub(self.m(2 * PAD)),
            height: self.m(self.row_h - 2),
        }
    }

    /// The part of `row` that holds its label: the whole row, or its upper line when stacked.
    pub(super) fn label(&self, row: HudBounds) -> HudBounds {
        if self.stacked {
            HudBounds {
                height: self.m(LINE_H),
                ..row
            }
        } else {
            row
        }
    }

    /// The part of `row` that holds its control: the right-hand column, or the lower line when
    /// stacked.
    pub(super) fn control(&self, row: HudBounds) -> HudBounds {
        if self.stacked {
            let inset = self.m(4);
            return HudBounds {
                x: row.x.saturating_add_unsigned(inset),
                y: row.y.saturating_add_unsigned(self.m(LINE_H)),
                width: row.width.saturating_sub(inset.saturating_mul(2)),
                height: self.m(LINE_H),
            };
        }
        let width = self.m(CTRL_W).min(row.width);
        HudBounds {
            x: row
                .x
                .saturating_add_unsigned(row.width - width)
                .saturating_sub_unsigned(self.m(4).min(row.width - width)),
            y: row.y,
            width,
            height: row.height,
        }
    }

    /// The slider track in `control`: a fixed length, or the line less the value text when
    /// stacked.
    pub(super) fn track(&self, control: HudBounds) -> HudBounds {
        let width = if self.stacked {
            control.width.saturating_sub(self.m(STACK_VALUE_W))
        } else {
            self.m(TRACK_W).min(control.width)
        };
        HudBounds { width, ..control }
    }

    pub(super) fn gear(canvas_width: u32, canvas_height: u32, corner: GearCorner) -> HudBounds {
        let scale = ui_scale(canvas_width, canvas_height);
        let m = |n: u32| scale.saturating_mul(n);
        let width = m(GEAR_W);
        let margin = i64::from(m(GEAR_MARGIN));
        let x = match corner {
            GearCorner::TopLeft => margin,
            GearCorner::TopRight => i64::from(canvas_width) - i64::from(width) - margin,
        };
        HudBounds {
            x: i32::try_from(x.max(0)).unwrap_or(0),
            y: i32::try_from(m(GEAR_MARGIN)).unwrap_or(i32::MAX),
            width,
            height: m(GEAR_H),
        }
    }
}

/// The top corner the gear badge sits in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum GearCorner {
    TopLeft,
    TopRight,
}

/// Where the gear goes so the diagnostic HUD never covers it: the top-left corner while an active
/// HUD sits in the top-right one, the top-right corner otherwise.
pub(super) fn gear_corner(hud_corner: HudCorner, hud_active: bool) -> GearCorner {
    if hud_active && hud_corner == HudCorner::TopRight {
        GearCorner::TopLeft
    } else {
        GearCorner::TopRight
    }
}

/// The top of text `scale` glyph pixels tall that is centered in `bounds`.
pub(super) fn centered_y(bounds: HudBounds, scale: u32) -> i32 {
    let spare = bounds.height.saturating_sub(GLYPH.saturating_mul(scale));
    bounds.y.saturating_add_unsigned(spare / 2)
}
