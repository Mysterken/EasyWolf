//! The HUD's geometry: the card and control layout, the scrolled content area, and the
//! button drawing helpers.

use super::*;

/// Draws a rounded button of `fill` with `label` centered in it.
pub(super) fn draw_button(
    canvas: &mut OverlayCanvas<'_>,
    bounds: HudBounds,
    label: &str,
    scale: u32,
    ink: Color,
    fill: Color,
) {
    canvas.fill_rounded_rect(
        bounds.x,
        bounds.y,
        bounds.width,
        bounds.height,
        scale.saturating_mul(PILL_CORNER),
        fill,
    );
    let inset = bounds.width.saturating_sub(canvas.text_width(label, scale)) / 2;
    canvas.draw_text(
        label,
        bounds.x.saturating_add_unsigned(inset),
        centered_y(bounds, scale),
        scale,
        ink,
    );
}

/// The top of an 8-glyph-pixel line of text centered vertically in `bounds`.
pub(super) fn centered_y(bounds: HudBounds, scale: u32) -> i32 {
    let spare = bounds.height.saturating_sub(8u32.saturating_mul(scale));
    bounds.y.saturating_add_unsigned(spare / 2)
}

/// `text` cut to `columns` characters, the first `skip` of them dropped.
pub(super) fn clip_to(text: &str, columns: usize, skip: usize) -> String {
    text.chars().skip(skip).take(columns).collect()
}

/// Whether the window pixel `(x, y)` is inside `bounds`.
pub(super) fn contains(bounds: HudBounds, x: i32, y: i32) -> bool {
    let (x, y) = (i64::from(x), i64::from(y));
    let (left, top) = (i64::from(bounds.x), i64::from(bounds.y));
    x >= left
        && y >= top
        && x < left + i64::from(bounds.width)
        && y < top + i64::from(bounds.height)
}

/// Where everything of the open panel sits in a window; drawing and hit-testing share it, so
/// what is drawn is what is clickable.
#[derive(Debug, Clone, Copy)]
pub(super) struct DiagnosticLayout {
    pub(super) scale: u32,
    pub(super) card: HudBounds,
    pub(super) close: HudBounds,
    pub(super) tabs: [Option<(HudTab, HudBounds)>; 5],
    pub(super) prev_page: HudBounds,
    pub(super) next_page: HudBounds,
    pub(super) body: HudBounds,
}

impl DiagnosticLayout {
    pub(super) fn new(width: u32, height: u32) -> Self {
        Self::with_scale(width, height, ui_scale(width, height))
    }

    pub(super) fn with_scale(width: u32, height: u32, scale: u32) -> Self {
        let scale = scale.max(1);
        let m = |n: u32| scale.saturating_mul(n);
        let inset = m(CORNER)
            .max(width.min(height) / 32)
            .min(width / 4)
            .min(height / 4);
        let signed = |v: u32| i32::try_from(v).unwrap_or(i32::MAX);
        let card = HudBounds {
            x: signed(inset),
            y: signed(inset),
            width: width.saturating_sub(inset.saturating_mul(2)),
            height: height.saturating_sub(inset.saturating_mul(2)),
        };
        let pad = m(PAD);
        let left = card.x.saturating_add_unsigned(pad);
        let right = card
            .x
            .saturating_add_unsigned(card.width.saturating_sub(pad));
        let top = card.y.saturating_add_unsigned(pad);

        let close_w = text_width(CLOSE_LABEL, scale).saturating_add(m(8));
        let close = HudBounds {
            x: right.saturating_sub_unsigned(close_w).max(left),
            y: top,
            width: close_w,
            height: m(CONTROL_H),
        };

        // The pills wrap onto further lines when they do not fit beside the close box.
        let limit = close.x.saturating_sub_unsigned(m(CONTROL_GAP * 2));
        let mut tabs = [None; 5];
        let (mut x, mut y, mut lines) = (left, top, 1u32);
        for (slot, tab) in tabs.iter_mut().zip(HudTab::ALL) {
            let w = text_width(tab.name(), scale).saturating_add(m(8));
            if x > left && i64::from(x) + i64::from(w) > i64::from(limit) {
                x = left;
                y = y.saturating_add_unsigned(m(CONTROL_H + CONTROL_GAP));
                lines += 1;
            }
            *slot = Some((
                tab,
                HudBounds {
                    x,
                    y,
                    width: w,
                    height: m(CONTROL_H),
                },
            ));
            x = x.saturating_add_unsigned(w.saturating_add(m(CONTROL_GAP)));
        }

        let toolbar_y = top.saturating_add_unsigned(m(lines * CONTROL_H
            + (lines - 1) * CONTROL_GAP
            + SECTION_GAP));
        let page_w = text_width(PREV_LABEL, scale).saturating_add(m(8));
        let prev_page = HudBounds {
            x: left,
            y: toolbar_y,
            width: page_w,
            height: m(CONTROL_H),
        };
        let counter_w = text_width(&"0".repeat(PAGE_LABEL_CHARS as usize), scale);
        let next_page = HudBounds {
            x: left.saturating_add_unsigned(
                page_w
                    .saturating_add(counter_w)
                    .saturating_add(m(CONTROL_GAP * 4)),
            ),
            ..prev_page
        };

        let body_y = toolbar_y.saturating_add_unsigned(m(CONTROL_H + SECTION_GAP));
        let card_bottom = card.y.saturating_add_unsigned(card.height);
        let body = HudBounds {
            x: left,
            y: body_y,
            width: u32::try_from(i64::from(right) - i64::from(left)).unwrap_or(0),
            height: u32::try_from(i64::from(card_bottom) - i64::from(pad) - i64::from(body_y))
                .unwrap_or(0),
        };
        Self {
            scale,
            card,
            close,
            tabs,
            prev_page,
            next_page,
            body,
        }
    }

    /// Text rows that fit in the body.
    pub(super) fn rows(&self) -> usize {
        (self.body.height / self.scale.saturating_mul(ROW_H)) as usize
    }

    /// Characters that fit across the body.
    pub(super) fn columns(&self) -> usize {
        (self.body.width / self.scale.saturating_mul(8)) as usize
    }

    pub(super) fn hit_close(&self, x: i32, y: i32) -> bool {
        contains(self.close, x, y)
    }

    pub(super) fn hit_tab(&self, x: i32, y: i32) -> Option<HudTab> {
        self.tabs
            .into_iter()
            .flatten()
            .find(|(_, bounds)| contains(*bounds, x, y))
            .map(|(tab, _)| tab)
    }

    pub(super) fn hit_prev_page(&self, x: i32, y: i32) -> bool {
        contains(self.prev_page, x, y)
    }

    pub(super) fn hit_next_page(&self, x: i32, y: i32) -> bool {
        contains(self.next_page, x, y)
    }

    pub(super) fn hit_card(&self, x: i32, y: i32) -> bool {
        contains(self.card, x, y)
    }

    /// Draws `line` on body row `row`, cut at the right edge.
    pub(super) fn draw_line(&self, canvas: &mut OverlayCanvas<'_>, row: usize, line: &Line) {
        let step = self.scale.saturating_mul(ROW_H);
        let y = self
            .body
            .y
            .saturating_add_unsigned(u32::try_from(row).unwrap_or(u32::MAX).saturating_mul(step));
        // The body is laid out in character columns (the tables pad their cells with spaces), so
        // it keeps the fixed-width built-in font; the chrome around it uses the canvas's face.
        let face = canvas.font.take();
        self.draw_spans(canvas, line, self.body.x, y);
        canvas.font = face;
    }

    pub(super) fn draw_spans(&self, canvas: &mut OverlayCanvas<'_>, line: &Line, x: i32, y: i32) {
        let (mut x, mut room) = (x, self.columns());
        for span in line {
            if room == 0 {
                return;
            }
            let text = clip_to(&span.text, room, 0);
            canvas.draw_text(&text, x, y, self.scale, span.color);
            let used = text.chars().count();
            room -= used;
            x = x.saturating_add_unsigned(text_width(&text, self.scale));
        }
    }
}

/// What a tab lists: lines that stay put above the lines that scroll.
pub(super) struct Content {
    pub(super) pinned: Vec<Line>,
    pub(super) rows: Vec<Line>,
}

impl Content {
    pub(super) fn of(tab: HudTab, page: u32, view: &HudView<'_>, columns: usize) -> Self {
        match tab {
            HudTab::None => Self {
                pinned: Vec::new(),
                rows: Vec::new(),
            },
            HudTab::Engine => Self {
                pinned: Vec::new(),
                rows: engine_lines(view),
            },
            HudTab::Pictures => {
                let mut lines = picture_lines(view);
                // The count, the memory line when there is one, and the column titles.
                let head = 2 + usize::from(view.perf.memory.is_some());
                let rows = lines.split_off(head.min(lines.len()));
                Self {
                    pinned: lines,
                    rows,
                }
            }
            HudTab::Variables => Self {
                pinned: Vec::new(),
                rows: variable_lines(view, page, columns),
            },
            HudTab::Audio => Self {
                pinned: Vec::new(),
                rows: audio_lines(view),
            },
            HudTab::Events => {
                let (pinned, rows) = event_parts(view);
                Self { pinned, rows }
            }
        }
    }
}
