// crates/wolf-render/src/diagnostic_hud.rs
//! The developer diagnostic panel: a window-resolution card of engine, picture, variable, audio
//! and event state drawn with the built-in 8 x 8 font into an [`OverlayCanvas`].
//!
//! The frontends own a [`DiagnosticHud`], toggle its [`HudTab`] from their own keys, clicks or
//! gestures, and have the host call [`DiagnosticHud::render_overlay`] each frame with a
//! [`HudView`] of the state to show. The panel is sized by the window ([`ui_scale`]), not by the
//! game's low-resolution framebuffer, so its text stays crisp on a 4K screen or a phone. With no
//! tab open the render call returns at once: nothing is formatted, allocated or drawn.

use std::collections::HashMap;

use wolf_core::audio::BgmTrack;
use wolf_core::picture::{Anchor, Picture, PictureSource};
use wolf_core::variables::EventScope;
use wolf_core::{EventRunner, Player};

use crate::color::Color;
use crate::framebuffer::FrameBuffer;
use crate::overlay::{HudBounds, OverlayCanvas, text_width, ui_scale};
use crate::texture::Texture;

/// The dimming shroud over the game behind the card.
const BACKDROP: Color = Color::rgba(0, 0, 0, 140);
/// The card's fill (the settings modal's palette).
pub const CARD: Color = Color::rgba(16, 24, 36, 245);
const ACCENT: Color = Color::rgb(0x38, 0xBD, 0xF8);
const ON_ACCENT: Color = Color::rgb(0x0B, 0x12, 0x20);
const PILL: Color = Color::rgba(255, 255, 255, 18);
const BUTTON: Color = Color::rgba(255, 255, 255, 24);
const TITLE: Color = Color::rgb(0xFA, 0xCC, 0x15);
const LABEL: Color = Color::rgb(0x94, 0xA3, 0xB8);
const VALUE: Color = Color::WHITE;
const WARN: Color = Color::rgb(0xF8, 0x71, 0x71);
const GOOD: Color = Color::rgb(0x4A, 0xDE, 0x80);
const CAUTION: Color = Color::rgb(0xFA, 0xCC, 0x15);

// Layout metrics in units of the panel's scale pixels (one glyph pixel).
const PAD: u32 = 6;
/// A tab pill, the close box and a paging button.
const CONTROL_H: u32 = 14;
const CONTROL_GAP: u32 = 2;
const SECTION_GAP: u32 = 4;
/// Pixels per text row.
const ROW_H: u32 = 10;
const CORNER: u32 = 8;
const PILL_CORNER: u32 = 4;
const CLOSE_LABEL: &str = "[X]";
const PREV_LABEL: &str = "[<]";
const NEXT_LABEL: &str = "[>]";
/// The widest page counter, `Page 500/500`, which the paging buttons leave room for.
const PAGE_LABEL_CHARS: u32 = 12;
/// The scroll limit of a key press, which does not know how long the list is.
const SCROLL_KEY_LIMIT: u32 = 1000;
/// A drag shorter than this many pixels is a wobble, not a scroll.
const DRAG_THRESHOLD: i32 = 8;
/// How many characters one step of a sideways drag pans.
const PAN_STEP: u32 = 3;
/// The most lines a single scroll event moves.
const SCROLL_BURST: u32 = 64;

/// `V[n]` and `Sys[n]` shown per page, in [`VARIABLE_COLUMNS`] columns.
const NUMBERS_PER_PAGE: u32 = 20;
/// `S[n]` shown per page.
const STRINGS_PER_PAGE: u32 = 6;
const VARIABLE_COLUMNS: usize = 4;
/// Characters of one cell of the variable grid.
const VARIABLE_CELL: usize = 18;
/// Pages of the variable tab: `V[0..10000)` at [`NUMBERS_PER_PAGE`] each.
pub const VARIABLE_PAGES: u32 = 500;
/// Characters of a string variable or a picture's text shown.
const SNIPPET_CHARS: usize = 40;

/// What the panel shows; one tab at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HudTab {
    /// Closed.
    #[default]
    None,
    /// `F1`, `F3` or `F8`: performance, map, hero, interpreters, faults, memory and pacing.
    Engine,
    /// `F7`: the shown pictures in drawing order.
    Pictures,
    /// `F4` or `F9`: the variable tables, a page at a time.
    Variables,
    /// The audio mixer: tracks, volumes and the `SoundFont`.
    Audio,
    /// The map's event actors, the parallel runners and the interpreter call stack.
    Events,
}

#[allow(non_upper_case_globals)]
impl HudTab {
    /// The name this tab had before the panel grew to five.
    pub const EngineOverview: Self = Self::Engine;
    /// The name this tab had before the panel grew to five.
    pub const PictureStack: Self = Self::Pictures;
    /// The name this tab had before the audio mixer got its own tab.
    pub const VariableAudio: Self = Self::Variables;

    /// The five tabs in header order.
    pub const ALL: [Self; 5] = [
        Self::Engine,
        Self::Pictures,
        Self::Variables,
        Self::Audio,
        Self::Events,
    ];

    /// The tab after this one: `None -> Engine -> Pictures -> Variables -> Audio -> Events ->
    /// None` (the touch gesture and the `Tab` key).
    pub const fn next(self) -> Self {
        match self {
            Self::None => Self::Engine,
            Self::Engine => Self::Pictures,
            Self::Pictures => Self::Variables,
            Self::Variables => Self::Audio,
            Self::Audio => Self::Events,
            Self::Events => Self::None,
        }
    }

    /// The tab before this one, the reverse of [`Self::next`].
    pub const fn prev(self) -> Self {
        match self {
            Self::None => Self::Events,
            Self::Engine => Self::None,
            Self::Pictures => Self::Engine,
            Self::Variables => Self::Pictures,
            Self::Audio => Self::Variables,
            Self::Events => Self::Audio,
        }
    }

    /// The tab's name with its key, empty for `None`.
    pub const fn label(self) -> &'static str {
        match self {
            Self::None => "",
            Self::Engine => "Engine (F1)",
            Self::Pictures => "Pictures (F3)",
            Self::Variables => "Variables (F4)",
            Self::Audio => "Audio",
            Self::Events => "Events",
        }
    }

    /// The tab's name alone, as its pill shows it.
    pub const fn name(self) -> &'static str {
        match self {
            Self::None => "",
            Self::Engine => "Engine",
            Self::Pictures => "Pictures",
            Self::Variables => "Variables",
            Self::Audio => "Audio",
            Self::Events => "Events",
        }
    }
}

/// A panel key, as the frontends name them after their own key mapping.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HudKey {
    /// `F1`, `F3` (the debug window) or `F8` (the debug data).
    Engine,
    /// `F7`, the picture list.
    Pictures,
    /// `F4` or `F9`, the variable list.
    Variables,
    /// The audio tab.
    Audio,
    /// The events tab.
    Events,
    /// `Escape`.
    Close,
    /// `Right`, on the variable tab.
    PageNext,
    /// `Left`, on the variable tab.
    PagePrevious,
    /// `Up`, while the panel is open.
    ScrollUp,
    /// `Down`, while the panel is open.
    ScrollDown,
    /// `Tab`, while the panel is open.
    TabNext,
    /// `Shift+Tab`, while the panel is open.
    TabPrev,
}

/// The panel's state: the open tab, the variable page and the scroll position.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DiagnosticHud {
    tab: HudTab,
    page: u32,
    scroll: u32,
    /// How many characters the external panel's wide rows are panned past, from 0.
    pan: u32,
    /// Another renderer draws the panel (the host's Slint one): a press is kept for it to take
    /// ([`Self::take_press`]) rather than hit-tested against the 8 x 8 console's layout.
    external: bool,
    press: Option<HudPress>,
    /// The external panel's card has little room across, so it lists more rows.
    narrow: bool,
}

/// A press the panel took for the renderer that draws it, in window pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HudPress {
    pub x: i32,
    pub y: i32,
    /// The size of the window it was made in.
    pub width: u32,
    pub height: u32,
}

impl DiagnosticHud {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn tab(&self) -> HudTab {
        self.tab
    }

    pub fn is_open(&self) -> bool {
        self.tab != HudTab::None
    }

    /// The variable tab's page, from 0.
    pub fn page(&self) -> u32 {
        self.page
    }

    /// How many lines the list of the open tab is scrolled past, from 0.
    pub fn scroll(&self) -> u32 {
        self.scroll
    }

    /// How many characters the panel's rows are panned past to the left, from 0: a table wider
    /// than the card is read by dragging it sideways ([`Self::handle_pan`]).
    pub fn pan(&self) -> u32 {
        self.pan
    }

    /// Applies `key`; true when the panel took it, so the game must not see it: the tab keys
    /// always, the rest only while they have something to close, turn or scroll.
    pub fn handle(&mut self, key: HudKey) -> bool {
        match key {
            HudKey::Engine => self.toggle(HudTab::Engine),
            HudKey::Pictures => self.toggle(HudTab::Pictures),
            HudKey::Variables => self.toggle(HudTab::Variables),
            HudKey::Audio => self.toggle(HudTab::Audio),
            HudKey::Events => self.toggle(HudTab::Events),
            HudKey::TabNext if self.is_open() => {
                self.cycle();
                if !self.is_open() {
                    self.tab = HudTab::Engine;
                }
            }
            HudKey::TabPrev if self.is_open() => {
                self.tab = self.tab.prev();
                self.scroll = 0;
                self.pan = 0;
                if !self.is_open() {
                    self.tab = HudTab::Events;
                }
            }
            HudKey::Close if self.is_open() => self.close(),
            HudKey::PageNext if self.tab == HudTab::Variables => self.page_next(),
            HudKey::PagePrevious if self.tab == HudTab::Variables => self.page_previous(),
            HudKey::ScrollUp if self.is_open() => self.scroll_up(),
            HudKey::ScrollDown if self.is_open() => self.scroll_down(SCROLL_KEY_LIMIT),
            _ => return false,
        }
        true
    }

    /// Opens `tab` at the top of its list, or closes the panel when it is the one open.
    pub fn toggle(&mut self, tab: HudTab) {
        if self.tab == tab {
            self.tab = HudTab::None;
        } else {
            self.tab = tab;
        }
        self.scroll = 0;
        self.pan = 0;
    }

    /// Steps to the next tab ([`HudTab::next`]).
    pub fn cycle(&mut self) {
        self.tab = self.tab.next();
        self.scroll = 0;
        self.pan = 0;
    }

    pub fn close(&mut self) {
        self.tab = HudTab::None;
        self.scroll = 0;
        self.pan = 0;
    }

    /// The next page of variables, wrapping after the last; a no-op away from the variable tab.
    pub fn page_next(&mut self) {
        if self.tab == HudTab::Variables {
            self.page = (self.page + 1) % VARIABLE_PAGES;
            self.scroll = 0;
        }
    }

    /// The previous page of variables, wrapping before the first; a no-op away from the variable
    /// tab.
    pub fn page_previous(&mut self) {
        if self.tab == HudTab::Variables {
            self.page = (self.page + VARIABLE_PAGES - 1) % VARIABLE_PAGES;
            self.scroll = 0;
        }
    }

    /// One line toward the top of the list.
    pub fn scroll_up(&mut self) {
        self.scroll = self.scroll.saturating_sub(1);
    }

    /// One line toward the end of a list of `max_rows` lines; the last line stays reachable.
    pub fn scroll_down(&mut self, max_rows: u32) {
        if self.scroll.saturating_add(1) < max_rows {
            self.scroll += 1;
        }
    }

    /// Hands the drawing of the panel to another renderer (or takes it back): while `external`,
    /// [`Self::handle_click`] keeps the press for [`Self::take_press`] and the console's layout
    /// is not consulted.
    pub fn set_external(&mut self, external: bool) {
        self.external = external;
        if !external {
            self.press = None;
        }
    }

    pub fn is_external(&self) -> bool {
        self.external
    }

    /// Notes whether the external panel's card has little room across, which the number of rows
    /// it lists ([`Self::snapshot`]) depends on.
    pub fn set_narrow(&mut self, narrow: bool) {
        self.narrow = narrow;
    }

    pub fn is_narrow(&self) -> bool {
        self.narrow
    }

    /// The press [`Self::handle_click`] kept for the renderer that draws the panel, if any.
    pub fn take_press(&mut self) -> Option<HudPress> {
        self.press.take()
    }

    /// Opens `tab` at the top of its list, or closes the panel when it is the one open: what a
    /// press on a tab pill does. The same as [`Self::toggle`].
    pub fn select(&mut self, tab: HudTab) {
        self.toggle(tab);
    }

    /// Hit-tests a press at window pixel `(x, y)` of a `width` x `height` window. True when the
    /// panel took it: every press while it is open does, so the game never sees one. The close
    /// box and a press on the backdrop close it, a tab pill opens that tab, and `[<]` / `[>]`
    /// turn the variable page. While the panel is [external](Self::set_external) the press is
    /// kept for its renderer instead.
    pub fn handle_click(&mut self, x: i32, y: i32, width: u32, height: u32) -> bool {
        if !self.is_open() {
            return false;
        }
        if self.external {
            self.press = Some(HudPress {
                x,
                y,
                width,
                height,
            });
            return true;
        }
        let layout = DiagnosticLayout::new(width, height);
        if layout.hit_close(x, y) {
            self.close();
            return true;
        }
        if let Some(tab) = layout.hit_tab(x, y) {
            self.toggle(tab);
            return true;
        }
        if self.tab == HudTab::Variables {
            if layout.hit_prev_page(x, y) {
                self.page_previous();
                return true;
            }
            if layout.hit_next_page(x, y) {
                self.page_next();
                return true;
            }
        }
        if !layout.hit_card(x, y) {
            self.close();
        }
        true
    }

    /// A finger or pointer moved `dy` pixels down since the last line it scrolled. Moving down
    /// by more than a few pixels scrolls one line toward the top, moving up toward the end of a
    /// list of `max_rows` lines. True when it scrolled; the caller then restarts the drag from
    /// the current position so a long drag scrolls many lines.
    pub fn handle_drag(&mut self, dy: i32, max_rows: u32) -> bool {
        if !self.is_open() {
            return false;
        }
        if dy > DRAG_THRESHOLD {
            self.scroll_up();
            true
        } else if dy < -DRAG_THRESHOLD {
            self.scroll_down(max_rows);
            true
        } else {
            false
        }
    }

    /// A finger or pointer moved `dx` pixels to the right since the panel last panned. Moving
    /// right by more than a few pixels brings the left of the rows back, moving left toward the
    /// right end of rows `max_pan` characters wider than the card. True when it panned; the
    /// caller then restarts the drag from the current position, as for [`Self::handle_drag`].
    pub fn handle_pan(&mut self, dx: i32, max_pan: u32) -> bool {
        if !self.is_open() {
            return false;
        }
        if dx > DRAG_THRESHOLD && self.pan > 0 {
            self.pan = self.pan.saturating_sub(PAN_STEP);
            true
        } else if dx < -DRAG_THRESHOLD && self.pan < max_pan {
            self.pan = self.pan.saturating_add(PAN_STEP).min(max_pan);
            true
        } else {
            false
        }
    }

    /// A mouse wheel moved `lines` lines, positive toward the end of a list of `max_rows`
    /// lines. True when the panel is open, which keeps the wheel from reaching the game.
    pub fn handle_scroll(&mut self, lines: i32, max_rows: u32) -> bool {
        if !self.is_open() {
            return false;
        }
        for _ in 0..lines.unsigned_abs().min(SCROLL_BURST) {
            if lines > 0 {
                self.scroll_down(max_rows);
            } else {
                self.scroll_up();
            }
        }
        true
    }

    /// How many lines the open tab's list scrolls through, for [`Self::handle_drag`] and
    /// [`Self::handle_scroll`]; 0 while closed.
    pub fn scroll_extent(&self, view: &HudView<'_>) -> u32 {
        if !self.is_open() {
            return 0;
        }
        // The narrowest card has the most lines: an upper bound for every window.
        let content = Content::of(self.tab, self.page, view, 0);
        u32::try_from(content.rows.len()).unwrap_or(u32::MAX)
    }

    /// Draws the open tab over `frame`, a low-resolution game frame, `scale` times larger than
    /// the 8 x 8 font; returns at once when none is open. The window-resolution
    /// [`Self::render_overlay`] is what the frontends use.
    pub fn render(&self, frame: &mut FrameBuffer, view: &HudView<'_>, scale: u32) {
        if !self.is_open() {
            return;
        }
        let mut canvas = OverlayCanvas::from_framebuffer(frame);
        self.draw(&mut canvas, view, scale.max(1));
    }

    /// Draws the open tab as a card over the whole `canvas`, sized by the window; returns at
    /// once, allocating and writing nothing, when none is open.
    pub fn render_overlay(&self, canvas: &mut OverlayCanvas<'_>, view: &HudView<'_>) {
        if !self.is_open() {
            return;
        }
        let scale = ui_scale(canvas.width, canvas.height);
        self.draw(canvas, view, scale);
    }

    fn draw(&self, canvas: &mut OverlayCanvas<'_>, view: &HudView<'_>, scale: u32) {
        let layout = DiagnosticLayout::with_scale(canvas.width, canvas.height, scale);
        let m = |n: u32| scale.saturating_mul(n);
        let card = layout.card;
        canvas.fill_rect(0, 0, canvas.width, canvas.height, BACKDROP);
        canvas.fill_rounded_rect(card.x, card.y, card.width, card.height, m(CORNER), CARD);

        // The close box and the tab pills.
        draw_button(canvas, layout.close, CLOSE_LABEL, scale, LABEL, BUTTON);
        for (tab, bounds) in layout.tabs.into_iter().flatten() {
            let (fill, ink) = if tab == self.tab {
                (ACCENT, ON_ACCENT)
            } else {
                (PILL, LABEL)
            };
            draw_button(canvas, bounds, tab.name(), scale, ink, fill);
        }

        let content = Content::of(self.tab, self.page, view, layout.columns());
        let capacity = layout.rows();
        let pinned = content.pinned.len().min(capacity);
        let room = capacity - pinned;
        let first = (self.scroll as usize).min(content.rows.len().saturating_sub(1));
        let last = (first + room).min(content.rows.len());

        // The toolbar: the page buttons of the variable tab, else the scroll position.
        if self.tab == HudTab::Variables {
            draw_button(canvas, layout.prev_page, PREV_LABEL, scale, ACCENT, BUTTON);
            draw_button(canvas, layout.next_page, NEXT_LABEL, scale, ACCENT, BUTTON);
            let counter = format!("Page {}/{VARIABLE_PAGES}", self.page + 1);
            let at = layout
                .prev_page
                .x
                .saturating_add_unsigned(layout.prev_page.width.saturating_add(m(CONTROL_GAP * 2)));
            let y = centered_y(layout.prev_page, scale);
            canvas.draw_text(&counter, at, y, scale, TITLE);
        } else {
            let hint = if content.rows.len() > room {
                format!(
                    "Lines {}-{} of {}  (wheel or drag to scroll)",
                    first + 1,
                    last,
                    content.rows.len()
                )
            } else {
                "Esc or [X] to close".to_owned()
            };
            let y = centered_y(layout.prev_page, scale);
            canvas.draw_text(
                &clip_to(&hint, layout.columns(), 0),
                layout.body.x,
                y,
                scale,
                LABEL,
            );
        }

        // The body: the pinned head, then the visible part of the list.
        let shown = content
            .pinned
            .iter()
            .take(pinned)
            .chain(content.rows.get(first..last).unwrap_or_default().iter());
        for (row, line) in shown.enumerate() {
            layout.draw_line(canvas, row, line);
        }
    }
}

/// Draws a rounded button of `fill` with `label` centered in it.
fn draw_button(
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
fn centered_y(bounds: HudBounds, scale: u32) -> i32 {
    let spare = bounds.height.saturating_sub(8u32.saturating_mul(scale));
    bounds.y.saturating_add_unsigned(spare / 2)
}

/// `text` cut to `columns` characters, the first `skip` of them dropped.
fn clip_to(text: &str, columns: usize, skip: usize) -> String {
    text.chars().skip(skip).take(columns).collect()
}

/// Whether the window pixel `(x, y)` is inside `bounds`.
fn contains(bounds: HudBounds, x: i32, y: i32) -> bool {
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
struct DiagnosticLayout {
    scale: u32,
    card: HudBounds,
    close: HudBounds,
    tabs: [Option<(HudTab, HudBounds)>; 5],
    prev_page: HudBounds,
    next_page: HudBounds,
    body: HudBounds,
}

impl DiagnosticLayout {
    fn new(width: u32, height: u32) -> Self {
        Self::with_scale(width, height, ui_scale(width, height))
    }

    fn with_scale(width: u32, height: u32, scale: u32) -> Self {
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
    fn rows(&self) -> usize {
        (self.body.height / self.scale.saturating_mul(ROW_H)) as usize
    }

    /// Characters that fit across the body.
    fn columns(&self) -> usize {
        (self.body.width / self.scale.saturating_mul(8)) as usize
    }

    fn hit_close(&self, x: i32, y: i32) -> bool {
        contains(self.close, x, y)
    }

    fn hit_tab(&self, x: i32, y: i32) -> Option<HudTab> {
        self.tabs
            .into_iter()
            .flatten()
            .find(|(_, bounds)| contains(*bounds, x, y))
            .map(|(tab, _)| tab)
    }

    fn hit_prev_page(&self, x: i32, y: i32) -> bool {
        contains(self.prev_page, x, y)
    }

    fn hit_next_page(&self, x: i32, y: i32) -> bool {
        contains(self.next_page, x, y)
    }

    fn hit_card(&self, x: i32, y: i32) -> bool {
        contains(self.card, x, y)
    }

    /// Draws `line` on body row `row`, cut at the right edge.
    fn draw_line(&self, canvas: &mut OverlayCanvas<'_>, row: usize, line: &Line) {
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

    fn draw_spans(&self, canvas: &mut OverlayCanvas<'_>, line: &Line, x: i32, y: i32) {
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
struct Content {
    pinned: Vec<Line>,
    rows: Vec<Line>,
}

impl Content {
    fn of(tab: HudTab, page: u32, view: &HudView<'_>, columns: usize) -> Self {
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

/// How long the last frame took to simulate and draw, measured by the host.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PerfStats {
    /// Simulation ticks per second.
    pub fps: f32,
    /// The last tick's duration in microseconds.
    pub tick_us: u64,
    /// The last frame's draw duration in microseconds.
    pub draw_us: u64,
    /// Ticks run since the game started.
    pub ticks: u64,
    /// The last probe tap's duration in microseconds (an `EASYWolf`
    /// experiment); `None` before one, and where the host has no clock.
    pub probe_us: Option<u64>,
    /// How evenly frames are paced, for hosts that measure it.
    pub pacing: Option<PacingHud>,
    /// What the process and the host's caches hold, for hosts that measure it.
    pub memory: Option<MemoryStats>,
}

/// The figures of the overlay's memory line, read by the host when it builds the view.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct MemoryStats {
    /// The process's resident memory now, in MiB; `None` where the host cannot read it.
    pub vm_rss_mib: Option<f32>,
    /// The process's resident peak, in MiB; `None` where the host cannot read it.
    pub vm_hwm_mib: Option<f32>,
    /// The decoded pictures the host keeps, in MiB.
    pub texture_used_mib: f32,
    /// The byte budget of decoded pictures, in MiB; `None` for no limit.
    pub texture_budget_mib: Option<f32>,
    /// The pictures dropped to fit the budget so far.
    pub texture_evictions: u64,
    /// The rasterised glyphs the font caches hold.
    pub glyph_cache_count: usize,
}

impl MemoryStats {
    /// `Mem: RSS 123M HWM 150M | Textures: 12.3M/64.0M (5 evicted) | Glyphs: 420`; a figure the
    /// host could not read, and a budget that is not set, show as `-`.
    fn line(self) -> Line {
        let whole = |mib: Option<f32>| mib.map_or_else(|| "-".to_owned(), |m| format!("{m:.0}M"));
        let budget = self
            .texture_budget_mib
            .map_or_else(|| "-".to_owned(), |m| format!("{m:.1}M"));
        vec![
            Span::new(LABEL, "Mem: RSS "),
            Span::new(VALUE, whole(self.vm_rss_mib)),
            Span::new(LABEL, " HWM "),
            Span::new(VALUE, whole(self.vm_hwm_mib)),
            Span::new(LABEL, " | Textures: "),
            Span::new(VALUE, format!("{:.1}M/{budget}", self.texture_used_mib)),
            Span::new(LABEL, " ("),
            Span::new(VALUE, self.texture_evictions.to_string()),
            Span::new(LABEL, " evicted) | Glyphs: "),
            Span::new(VALUE, self.glyph_cache_count.to_string()),
        ]
    }
}

/// The figures of the overlay's pacing line, measured by a front end over its
/// recent frames (see `wolf_host::pacing`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PacingHud {
    /// The 95th percentile of the time between presents, in microseconds.
    pub present_p95_us: u64,
    /// Ticks that ran more than 1 ms after their scheduled time, since the start.
    pub late_1ms: u64,
    /// Ticks that ran more than 4 ms after their scheduled time, since the start.
    pub late_4ms: u64,
    /// Wake-ups that ran two ticks or more, since the start.
    pub double_ticks: u64,
}

impl PacingHud {
    /// `Pacing: present p95: 16.9ms late>1ms: 120 late>4ms: 9 double: 3`.
    fn line(self) -> Line {
        #[allow(clippy::cast_precision_loss)]
        let p95_ms = self.present_p95_us as f64 / 1000.0;
        pairs(&[
            ("Pacing: present p95:", format!("{p95_ms:.1}ms")),
            ("late>1ms:", self.late_1ms.to_string()),
            ("late>4ms:", self.late_4ms.to_string()),
            ("double:", self.double_ticks.to_string()),
        ])
    }
}

/// The player's volume sliders, in percent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AudioLevels {
    pub master: u32,
    pub bgm: u32,
    pub se: u32,
}

/// Live output-stream timing and health figures for the developer HUD.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct AudioTelemetry {
    /// Estimated output latency in milliseconds (the hardware presentation latency when the OS
    /// audio stream reports it, otherwise `buffer_ms`).
    pub latency_ms: f32,
    /// Software/device buffer latency (`buffer_frames * 1000 / sample_rate`), in milliseconds.
    pub buffer_ms: f32,
    /// Output stream sample rate in Hz (`48000`, `44100` ...).
    pub sample_rate: u32,
    /// Hardware burst size in frames.
    pub burst_frames: u32,
    /// Active stream buffer size in frames.
    pub buffer_frames: u32,
    /// Whether the stream was granted a low-latency path.
    pub low_latency: bool,
    /// Underruns (`XRun`s) counted on the active stream.
    pub xruns: u32,
    /// Times the output stream has been reopened after a route change.
    pub reopens: u32,
}

impl AudioTelemetry {
    /// The latency up to which the delay of the sound reads as good, in milliseconds.
    pub const GOOD_LATENCY_MS: f32 = 45.0;
    /// The latency up to which it reads as a warning; above it, as bad.
    pub const WARN_LATENCY_MS: f32 = 100.0;

    /// The color the delay is shown in.
    fn latency_color(self) -> Color {
        if self.latency_ms <= Self::GOOD_LATENCY_MS {
            GOOD
        } else if self.latency_ms <= Self::WARN_LATENCY_MS {
            CAUTION
        } else {
            WARN
        }
    }

    /// `Audio Latency: 12.3 ms (buf 4.0 ms, 48000 Hz, xruns 0, reopens 1)`.
    fn performance_line(self) -> Line {
        vec![
            Span::new(LABEL, "Audio Latency: "),
            Span::new(
                self.latency_color(),
                format!(
                    "{:.1} ms (buf {:.1} ms, {} Hz, xruns {}, reopens {})",
                    self.latency_ms, self.buffer_ms, self.sample_rate, self.xruns, self.reopens
                ),
            ),
        ]
    }

    /// The `Stream & Latency` section of the audio tab.
    fn stream_lines(self) -> Vec<Line> {
        let mode = if self.low_latency {
            Span::new(GOOD, "LowLatency")
        } else {
            Span::new(CAUTION, "Standard / Shared")
        };
        vec![
            plain(TITLE, "Stream & Latency"),
            vec![
                Span::new(LABEL, "  Audio Delay: "),
                Span::new(
                    self.latency_color(),
                    format!(
                        "{:.1} ms (buffer {:.1} ms)",
                        self.latency_ms, self.buffer_ms
                    ),
                ),
            ],
            vec![Span::new(LABEL, "  Performance Mode: "), mode],
            pairs(&[(
                "  Stream Format:",
                format!(
                    "{} Hz \u{2022} burst {}f \u{2022} buf {}f",
                    self.sample_rate, self.burst_frames, self.buffer_frames
                ),
            )]),
            pairs(&[(
                "  Stream Health:",
                format!("xruns: {} \u{2022} reopens: {}", self.xruns, self.reopens),
            )]),
            Line::new(),
        ]
    }
}

/// The audio the host is playing.
#[derive(Debug, Clone, Copy, Default)]
pub struct AudioStatus<'a> {
    /// The output stream's timing and health, for a host whose stream reports them.
    pub telemetry: Option<AudioTelemetry>,
    pub bgm: Option<&'a BgmTrack>,
    /// The track of BGS channel 0.
    pub bgs: Option<&'a BgmTrack>,
    /// Sound effect voices allocated.
    pub se_voices: usize,
    /// The volume sliders, for a host that has them; `None` shows as `-`.
    pub levels: Option<AudioLevels>,
    /// The MIDI `SoundFont` in use, for a host that knows it; `None` shows as `-`.
    pub soundfont: Option<&'a str>,
}

/// What a streamed game's background download is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamState {
    /// Files are still being fetched.
    Downloading,
    /// Waiting: the connection is metered or slow, or the page is offline.
    Paused,
    /// The rest of the files could not be fetched; they are left to be
    /// asked for when the game needs them.
    Stalled,
    /// Every file is here: the game plays without the network.
    Complete,
}

impl StreamState {
    fn label(self) -> &'static str {
        match self {
            Self::Downloading => "Downloading...",
            Self::Paused => "Paused",
            Self::Stalled => "Stalled",
            Self::Complete => "Complete - Offline Ready",
        }
    }
}

/// How much of a streamed game's files are stored locally.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamProgress {
    pub cached_bytes: u64,
    pub total_bytes: u64,
    pub state: StreamState,
}

impl StreamProgress {
    /// The share of the bytes stored, in whole percent: 100 for a game with
    /// nothing to download, never past it.
    pub fn percent(&self) -> u64 {
        if self.total_bytes == 0 {
            return 100;
        }
        let share = u128::from(self.cached_bytes) * 100 / u128::from(self.total_bytes);
        u64::try_from(share).unwrap_or(100).min(100)
    }

    /// The line of the engine tab: `Stream: 42/180 MB (23%) [Downloading...]`.
    pub fn summary(&self) -> String {
        const MB: u64 = 1024 * 1024;
        format!(
            "{}/{} MB ({}%) [{}]",
            self.cached_bytes / MB,
            self.total_bytes / MB,
            self.percent(),
            self.state.label()
        )
    }
}

/// A read-only view of the state the HUD shows, built by the host each frame.
#[derive(Clone, Copy)]
pub struct HudView<'a> {
    pub runner: &'a EventRunner,
    pub player: &'a Player,
    pub perf: PerfStats,
    pub audio: AudioStatus<'a>,
    /// The loaded picture images by file name, for the sizes of file pictures;
    /// a host without them leaves it `None` and the size shows as `-`.
    pub textures: Option<&'a HashMap<String, Texture>>,
    /// The background download of a streamed game; `None` for any other.
    pub stream: Option<StreamProgress>,
    /// The engine's faults (missing assets, skipped commands, hangs) so far.
    pub fault_count: usize,
    /// The newest faults, one line each, oldest first.
    pub recent_faults: &'a [String],
}

/// One run of text in one color.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Span {
    color: Color,
    text: String,
}

impl Span {
    fn new(color: Color, text: impl Into<String>) -> Self {
        Self {
            color,
            text: text.into(),
        }
    }
}

type Line = Vec<Span>;

/// A line of a label and its value, the value in white.
fn pair(label: &str, value: impl Into<String>) -> [Span; 2] {
    [
        Span::new(LABEL, format!("{label} ")),
        Span::new(VALUE, value),
    ]
}

/// A line made of `(label, value)` pairs, `gap` spaces apart.
fn pairs(items: &[(&str, String)]) -> Line {
    let mut line = Line::new();
    for (label, value) in items {
        line.extend(pair(label, value.as_str()));
        line.push(Span::new(LABEL, " "));
    }
    line
}

fn plain(color: Color, text: impl Into<String>) -> Line {
    vec![Span::new(color, text)]
}

/// The text of a drawn line, for tests.
#[cfg(test)]
fn text_of(line: &Line) -> String {
    line.iter().map(|span| span.text.as_str()).collect()
}

fn on_off(on: bool) -> &'static str {
    if on { "ON" } else { "OFF" }
}

/// The four groups of the engine tab, each with its lines: performance, the world and the camera
/// (the map, the hero, the stream), the interpreters, and the faults.
struct EngineSections {
    performance: Vec<Line>,
    world: Vec<Line>,
    interpreters: Vec<Line>,
    diagnostics: Vec<Line>,
}

fn engine_sections(view: &HudView<'_>) -> EngineSections {
    let runner = view.runner;
    let player = view.player;
    let perf = view.perf;
    let info = &runner.world.map_info;
    let tile = runner.tile_size.max(1);
    let half = player.position();
    let pixel = (
        half.x
            .saturating_mul(tile / 2)
            .saturating_add(player.pixel.0),
        half.y
            .saturating_mul(tile / 2)
            .saturating_add(player.pixel.1),
    );
    let main = if runner.interpreter.is_running() {
        let scope = runner.interpreter.scope().map(|s| s.event_id);
        let common = runner
            .interpreter
            .call_stack()
            .last()
            .and_then(|(common, _)| *common);
        match (common, scope) {
            (Some(common), _) => format!("Busy (common event {common})"),
            (None, Some(event)) => format!("Busy (map event {event})"),
            (None, None) => "Busy".to_owned(),
        }
    } else {
        "Idle".to_owned()
    };
    let ids = |ids: Vec<u32>| {
        if ids.is_empty() {
            "0 active".to_owned()
        } else {
            let list: Vec<String> = ids.iter().map(u32::to_string).collect();
            format!("{} active ({})", ids.len(), list.join(", "))
        }
    };
    // The frame rate, under it the pacing and the memory for a host that measures them.
    let mut performance = vec![pairs(&[
        ("FPS:", format!("{:.1}", perf.fps)),
        ("tick:", format!("{}us", perf.tick_us)),
        ("draw:", format!("{}us", perf.draw_us)),
        ("Ticks:", perf.ticks.to_string()),
    ])];
    if let Some(pacing) = perf.pacing {
        performance.push(pacing.line());
    }
    if let Some(memory) = perf.memory {
        performance.push(memory.line());
    }
    if let Some(telemetry) = view.audio.telemetry {
        performance.push(telemetry.performance_line());
    }
    let mut world = vec![
        pairs(&[
            ("Map:", format!("ID {}", runner.map_id)),
            ("Size:", format!("{}x{}", info.size.0, info.size.1)),
            ("TileSize:", format!("{tile}px")),
            ("Events:", runner.actors.len().to_string()),
        ]),
        pairs(&[
            (
                "Hero: Tile",
                format!("({}, {})", player.tile_x, player.tile_y),
            ),
            ("Half", format!("({}, {})", half.x, half.y)),
            ("Pixel", format!("({}, {})", pixel.0, pixel.1)),
        ]),
        {
            let mut line = pairs(&[
                ("Facing:", format!("{:?}", player.facing)),
                (
                    "Moving:",
                    if player.is_moving { "yes" } else { "no" }.to_owned(),
                ),
                ("Speed:", format!("{} ticks/step", player.step_duration)),
            ]);
            let on = runner.world.no_clip;
            line.push(Span::new(LABEL, "No-Clip: "));
            line.push(Span::new(if on { WARN } else { VALUE }, on_off(on)));
            line
        },
    ];
    // After the hero's lines; a game that is not streamed has no such line.
    if let Some(stream) = stream_line(view.stream) {
        world.push(stream);
    }
    let interpreters = vec![
        pairs(&[("  Main:", main)]),
        pairs(&[(
            "  Parallel Common Events:",
            ids(runner.parallel.running_ids()),
        )]),
        pairs(&[(
            "  Parallel Map Events:",
            ids(runner.parallel_events.running_ids()),
        )]),
        pairs(&[(
            "  Commands executed:",
            format!(
                "{} (limit {} per tick) [total: {}]",
                runner.world.variables.frame_commands,
                runner.frame_command_limit,
                runner.interpreter.executed()
            ),
        )]),
    ];
    let mut diagnostics = vec![fault_header(view.fault_count)];
    diagnostics.extend(
        view.recent_faults
            .iter()
            .map(|fault| vec![Span::new(WARN, format!("  {fault}"))]),
    );
    EngineSections {
        performance,
        world,
        interpreters,
        diagnostics,
    }
}

/// Tab 1: performance, map, hero and interpreters.
fn engine_lines(view: &HudView<'_>) -> Vec<Line> {
    let sections = engine_sections(view);
    let mut lines = sections.performance;
    lines.extend(sections.world);
    lines.push(Line::new());
    lines.push(plain(TITLE, "Interpreters"));
    lines.extend(sections.interpreters);
    lines.push(Line::new());
    lines.extend(sections.diagnostics);
    lines
}

/// Tab 1 for a renderer that draws it itself: one card to each of the four groups.
fn engine_cards(view: &HudView<'_>, narrow: bool) -> Vec<HudRow> {
    let sections = engine_sections(view);
    let mut rows = Vec::new();
    for (title, lines) in [
        ("Performance", sections.performance),
        ("World & Camera", sections.world),
        ("Interpreters", sections.interpreters),
        ("Diagnostics", sections.diagnostics),
    ] {
        rows.extend(card(title, &lines, narrow));
    }
    rows
}

/// A card: its title, then `lines` as rows with the label of a pair first, and a blank row after.
fn card(title: &str, lines: &[Line], narrow: bool) -> Vec<HudRow> {
    let mut rows = vec![HudRow::of_line(&plain(TITLE, title))];
    for row in rows_of(lines, narrow) {
        // The card keeps its own margin; the indent of a legacy label would double it.
        rows.push(HudRow { indent: 0, ..row });
    }
    let last = rows.len() - 1;
    for (at, row) in rows.iter_mut().enumerate() {
        row.panel = match (at, last) {
            (0, _) => HudPanel::Top,
            (at, last) if at == last => HudPanel::Bottom,
            _ => HudPanel::Middle,
        };
    }
    rows.push(HudRow::default());
    rows
}

/// The `Faults: <count>` line, red once there is one.
fn fault_header(count: usize) -> Line {
    vec![
        Span::new(LABEL, "Faults: "),
        Span::new(if count == 0 { VALUE } else { WARN }, count.to_string()),
    ]
}

/// The streamed game's download progress, when the game is streamed.
fn stream_line(stream: Option<StreamProgress>) -> Option<Line> {
    let stream = stream?;
    let color = if stream.state == StreamState::Stalled {
        WARN
    } else {
        VALUE
    };
    Some(vec![
        Span::new(LABEL, "Stream: "),
        Span::new(color, stream.summary()),
    ])
}

fn picture_type(source: &PictureSource) -> &'static str {
    match source {
        PictureSource::File(_) => "File",
        PictureSource::Text(_) => "Text",
        PictureSource::Window { .. } => "Window",
    }
}

fn anchor_name(anchor: Anchor) -> &'static str {
    match anchor {
        Anchor::TopLeft => "TopLeft",
        Anchor::Center => "Center",
        Anchor::BottomLeft => "BotLeft",
        Anchor::TopRight => "TopRight",
        Anchor::BottomRight => "BotRight",
        Anchor::TopCenter => "TopCtr",
        Anchor::BottomCenter => "BotCtr",
    }
}

fn snippet(text: &str) -> String {
    let flat: String = text
        .chars()
        .map(|c| if c == '\n' { ' ' } else { c })
        .collect();
    if flat.chars().count() <= SNIPPET_CHARS {
        return flat;
    }
    let cut: String = flat.chars().take(SNIPPET_CHARS - 1).collect();
    format!("{cut}~")
}

/// The columns of the picture table: the title and the characters the legacy console gives it
/// (0: the rest of the line).
///
/// Packed to the longest figure each holds (an ID of four digits, a Z of five and a sign, the
/// widest anchor name): a card is wide enough for the position, the size and the anchor, and the
/// source, which is as wide as it is, is panned to.
const PICTURE_COLUMNS: [(&str, u32); 9] = [
    ("ID", 4),
    ("Z", 6),
    ("Type", 6),
    ("Position", 12),
    ("Size", 9),
    ("Scale", 9),
    ("Alpha", 5),
    ("Anchor", 8),
    ("Source/Text", 0),
];

/// The cells of one row of the picture table.
fn picture_cells(
    id: i32,
    picture: &Picture,
    textures: Option<&HashMap<String, Texture>>,
) -> [String; 9] {
    let look = picture.look;
    let size = match &picture.source {
        PictureSource::File(file) => textures
            .and_then(|textures| textures.get(file))
            .map_or_else(|| "-".to_owned(), |t| format!("{}x{}", t.width, t.height)),
        PictureSource::Window { width, height, .. } => format!("{width}x{height}"),
        _ => "-".to_owned(),
    };
    let source = match &picture.source {
        PictureSource::File(file) => file.clone(),
        PictureSource::Text(text) => format!("\"{}\"", snippet(&text.plain())),
        PictureSource::Window { file, .. } => format!("<WINDOW: {file}>"),
    };
    [
        id.to_string(),
        picture.z_order.to_string(),
        picture_type(&picture.source).to_owned(),
        format!("({}, {})", look.x, look.y),
        size,
        format!("{}x{}%", look.zoom_width, look.zoom_height),
        look.opacity.to_string(),
        anchor_name(picture.anchor).to_owned(),
        source,
    ]
}

/// One row of the picture table.
fn picture_row(id: i32, picture: &Picture, textures: Option<&HashMap<String, Texture>>) -> String {
    let cells = picture_cells(id, picture, textures);
    format!(
        "{:<5}{:<5}{:<7}{:<13}{:<9}{:<9}{:<6}{:<9}{}",
        cells[0], cells[1], cells[2], cells[3], cells[4], cells[5], cells[6], cells[7], cells[8]
    )
}

/// The shown pictures by ascending `(z_order, id)`, the order they draw in.
fn shown_pictures<'a>(view: &HudView<'a>) -> Vec<(i32, &'a Picture)> {
    let mut shown: Vec<(i32, &Picture)> = view.runner.world.pictures.iter().collect();
    shown.sort_by_key(|(id, picture)| (picture.z_order, *id));
    shown
}

/// Tab 2: the shown pictures by ascending `(z_order, id)`, the order they draw in.
fn picture_lines(view: &HudView<'_>) -> Vec<Line> {
    let shown = shown_pictures(view);
    let mut lines = vec![pairs(&[("Active Pictures:", shown.len().to_string())])];
    // The pictures are what the texture figures of the memory line count.
    lines.extend(view.perf.memory.map(MemoryStats::line));
    lines.push(plain(
        TITLE,
        format!(
            "{:<5}{:<5}{:<7}{:<13}{:<9}{:<9}{:<6}{:<9}{}",
            "ID", "Z", "Type", "Position", "Size", "Scale", "Alpha", "Anchor", "Source/Text"
        ),
    ));
    lines.extend(
        shown
            .into_iter()
            .map(|(id, picture)| plain(VALUE, picture_row(id, picture, view.textures))),
    );
    lines
}

fn track_line(label: &str, track: Option<&BgmTrack>) -> Line {
    match track {
        Some(track) => pairs(&[
            (label, format!("\"{}\"", track.file)),
            ("Vol:", format!("{:.0}%", track.volume * 100.0)),
            ("Pitch:", format!("{:.0}%", track.pitch * 100.0)),
        ]),
        None => pairs(&[(label, "None".to_owned())]),
    }
}

/// `entries` laid out `columns` across, a row at a time.
fn grid(entries: &[String], columns: usize) -> Vec<Line> {
    entries
        .chunks(columns)
        .map(|row| {
            let cells: Vec<String> = row
                .iter()
                .map(|cell| format!("{cell:<VARIABLE_CELL$}"))
                .collect();
            plain(VALUE, format!("  {}", cells.concat()))
        })
        .collect()
}

/// The common event whose `C[n]` the tab lists: the one the main event is
/// running, else the first parallel one in a run.
fn inspected_common_event(runner: &EventRunner) -> Option<u32> {
    runner
        .interpreter
        .call_stack()
        .iter()
        .rev()
        .find_map(|(common, _)| *common)
        .or_else(|| runner.parallel.running_ids().first().copied())
}

/// One block of the variable tab: a title over entries that lay out in a grid (the numbers) or
/// one to a line (the strings).
struct VariableSection {
    title: String,
    entries: Vec<String>,
    grid: bool,
}

/// The blocks of one page of the variable tables: `V`, `Sys`, `S` and the inspected `C`.
fn variable_sections(view: &HudView<'_>, page: u32) -> Vec<VariableSection> {
    let runner = view.runner;
    let variables = &runner.world.variables;
    let scope = EventScope {
        map_id: runner.map_id,
        event_id: 0,
    };
    let numbers = page * NUMBERS_PER_PAGE;
    let strings = page * STRINGS_PER_PAGE;
    let numeric = |name: &str, base: i32| -> Vec<String> {
        (numbers..numbers + NUMBERS_PER_PAGE)
            .map(|n| {
                let raw = base.saturating_add(i32::try_from(n).unwrap_or(i32::MAX));
                format!("{name}[{n}]={}", variables.get_int(scope, raw))
            })
            .collect()
    };
    let mut sections = vec![
        VariableSection {
            title: "V".to_owned(),
            entries: numeric("V", 2_000_000),
            grid: true,
        },
        VariableSection {
            title: "Sys".to_owned(),
            entries: numeric("Sys", 9_000_000),
            grid: true,
        },
        VariableSection {
            title: "S".to_owned(),
            entries: (strings..strings + STRINGS_PER_PAGE)
                .map(|n| format!("S[{n}]=\"{}\"", snippet(variables.string(n))))
                .collect(),
            grid: false,
        },
    ];
    sections.push(match inspected_common_event(runner) {
        Some(id) => VariableSection {
            title: format!("C (common event {id})"),
            entries: (0..10usize)
                .map(|n| format!("C[{n}]={}", runner.world.common_selves.int(id, n)))
                .collect(),
            grid: true,
        },
        None => VariableSection {
            title: "C (no common event running)".to_owned(),
            entries: Vec::new(),
            grid: true,
        },
    });
    sections
}

/// Tab 3: audio and one page of the variable tables.
fn variable_lines(view: &HudView<'_>, page: u32, columns: usize) -> Vec<Line> {
    // As many of the tables' columns as the card holds, at least one.
    let across = (columns.saturating_sub(2) / VARIABLE_CELL).clamp(1, VARIABLE_COLUMNS);
    let mut lines = vec![plain(
        TITLE,
        format!("Variables (page {}/{VARIABLE_PAGES})", page + 1),
    )];
    for section in variable_sections(view, page) {
        lines.push(plain(LABEL, section.title));
        if section.grid {
            lines.extend(grid(&section.entries, across));
        } else {
            lines.extend(
                section
                    .entries
                    .into_iter()
                    .map(|entry| plain(VALUE, format!("  {entry}"))),
            );
        }
    }
    lines
}

/// Tab 4: the audio mixer.
fn audio_lines(view: &HudView<'_>) -> Vec<Line> {
    let audio = view.audio;
    let percent = |value: Option<u32>| value.map_or_else(|| "-".to_owned(), |v| format!("{v}%"));
    let levels = audio.levels;
    let mut lines = vec![
        plain(TITLE, "Audio Mixer"),
        track_line("  BGM:", audio.bgm),
        track_line("  BGS (ch 0):", audio.bgs),
        pairs(&[("  SE Voices:", audio.se_voices.to_string())]),
        Line::new(),
        plain(TITLE, "Volume"),
        pairs(&[
            ("  Master:", percent(levels.map(|l| l.master))),
            ("BGM:", percent(levels.map(|l| l.bgm))),
            ("SE:", percent(levels.map(|l| l.se))),
        ]),
        Line::new(),
        plain(TITLE, "MIDI"),
        pairs(&[("  SoundFont:", audio.soundfont.unwrap_or("-").to_owned())]),
    ];
    if let Some(telemetry) = audio.telemetry {
        lines.push(Line::new());
        lines.extend(telemetry.stream_lines());
    }
    lines
}

/// The columns of the event table: the title and the characters the legacy console gives it.
const ACTOR_COLUMNS: [(&str, u32); 6] = [
    ("ID", 6),
    ("Tile", 12),
    ("Facing", 8),
    ("Page", 6),
    ("Move", 6),
    ("Run", 0),
];

/// The cells of one row of the event table.
fn actor_cells(runner: &EventRunner, actor: &wolf_core::actor::EventActor) -> [String; 6] {
    let id = actor
        .event_id
        .map_or_else(|| "Hero".to_owned(), |id| id.to_string());
    let running = actor
        .event_id
        .is_some_and(|id| runner.parallel_events.is_running(id));
    [
        id,
        format!("({}, {})", actor.body.tile_x, actor.body.tile_y),
        facing_name(actor.body.facing),
        actor.page.map_or_else(|| "-".to_owned(), |p| p.to_string()),
        if actor.body.is_moving { "yes" } else { "no" }.to_owned(),
        if running { "parallel" } else { "" }.to_owned(),
    ]
}

/// How a facing prints in the event table.
fn facing_name(facing: wolf_core::Direction) -> String {
    format!("{facing:?}")
}

/// Tab 5: the lines that stay on top (the interpreters and the table's titles) and the table of
/// the map's event actors under them, one line each.
fn event_parts(view: &HudView<'_>) -> (Vec<Line>, Vec<Line>) {
    let runner = view.runner;
    let ids = |ids: Vec<u32>| {
        if ids.is_empty() {
            "0 active".to_owned()
        } else {
            let list: Vec<String> = ids.iter().map(u32::to_string).collect();
            format!("{} active ({})", ids.len(), list.join(", "))
        }
    };
    let stack = runner.interpreter.call_stack();
    let mut pinned = vec![
        pairs(&[
            ("Map:", format!("ID {}", runner.map_id)),
            ("Event actors:", runner.actors.len().to_string()),
        ]),
        pairs(&[(
            "Main:",
            if runner.interpreter.is_running() {
                format!("Busy ({} frames)", stack.len())
            } else {
                "Idle".to_owned()
            },
        )]),
    ];
    pinned.extend(stack.iter().enumerate().map(|(depth, (common, pc))| {
        let frame = match common {
            Some(id) => format!("common event {id}"),
            None => "map event".to_owned(),
        };
        plain(VALUE, format!("  #{depth} {frame} at command {pc}"))
    }));
    pinned.push(pairs(&[(
        "Parallel Common Events:",
        ids(runner.parallel.running_ids()),
    )]));
    pinned.push(pairs(&[(
        "Parallel Map Events:",
        ids(runner.parallel_events.running_ids()),
    )]));
    pinned.push(plain(
        TITLE,
        format!(
            "{:<6}{:<12}{:<8}{:<6}{:<6}{}",
            "ID", "Tile", "Facing", "Page", "Move", "Run"
        ),
    ));
    let rows = runner
        .actors
        .iter()
        .map(|actor| {
            let cells = actor_cells(runner, actor);
            plain(
                VALUE,
                format!(
                    "{:<6}{:<12}{:<8}{:<6}{:<6}{}",
                    cells[0], cells[1], cells[2], cells[3], cells[4], cells[5]
                ),
            )
        })
        .collect();
    (pinned, rows)
}

/// How a cell of the panel reads: the color of its text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HudTone {
    /// What a figure is called.
    Label,
    /// The figure.
    Value,
    /// A heading.
    Title,
    /// Something wrong.
    Warn,
}

impl HudTone {
    fn of(color: Color) -> Self {
        if color == TITLE {
            Self::Title
        } else if color == LABEL {
            Self::Label
        } else if color == WARN {
            Self::Warn
        } else {
            Self::Value
        }
    }
}

/// One run of text of a [`HudRow`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HudCell {
    pub text: String,
    pub tone: HudTone,
    /// The room it keeps in a table, in characters; 0 is as wide as its text.
    pub width: u32,
}

impl HudCell {
    fn new(tone: HudTone, text: impl Into<String>, width: u32) -> Self {
        Self {
            text: text.into(),
            tone,
            width,
        }
    }
}

/// Where a row stands in a card of the panel, which the renderer backs with a rounded tile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HudPanel {
    /// The row is on the panel itself.
    #[default]
    None,
    /// The first row of a card: its title.
    Top,
    /// A row inside a card.
    Middle,
    /// The last row of a card.
    Bottom,
}

/// One line of the panel: cells side by side. No cell is a blank line.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HudRow {
    /// How far in the row starts, in spaces.
    pub indent: u32,
    pub cells: Vec<HudCell>,
    /// The card the row belongs to.
    pub panel: HudPanel,
}

impl HudRow {
    /// The text of the row, the cells a space apart.
    pub fn text(&self) -> String {
        let cells: Vec<&str> = self.cells.iter().map(|cell| cell.text.as_str()).collect();
        format!("{}{}", " ".repeat(self.indent as usize), cells.join(" "))
    }

    /// How many characters the row is wide, a cell as wide as its room or its text and the gap
    /// of 8 pixels between cells counted as 2 characters of the panel's 7-pixel ones.
    pub fn columns(&self) -> u32 {
        let cells: usize = self
            .cells
            .iter()
            .map(|cell| {
                if cell.width > 0 {
                    cell.width as usize
                } else {
                    cell.text.chars().count()
                }
            })
            .sum();
        let gaps = self.cells.len().saturating_sub(1) * 2;
        u32::try_from(cells + gaps).map_or(u32::MAX, |width| width.saturating_add(self.indent))
    }

    fn of_line(line: &Line) -> Self {
        let indent = line.first().map_or(0, |span| {
            span.text.chars().take_while(|c| *c == ' ').count()
        });
        let cells = line
            .iter()
            .filter_map(|span| {
                let text = span.text.trim();
                (!text.is_empty()).then(|| HudCell::new(HudTone::of(span.color), text, 0))
            })
            .collect();
        Self {
            indent: u32::try_from(indent).unwrap_or(0),
            cells,
            panel: HudPanel::None,
        }
    }

    fn table(columns: &[(&str, u32)], cells: &[String], tone: HudTone) -> Self {
        Self {
            indent: 0,
            cells: cells
                .iter()
                .zip(columns)
                .map(|(text, (_, width))| HudCell::new(tone, text.as_str(), *width))
                .collect(),
            panel: HudPanel::None,
        }
    }
}

/// `lines` as rows. With `narrow` a line of several `label value` pairs is a row to a pair: the
/// card of a phone held upright has no room for four of them across.
fn rows_of(lines: &[Line], narrow: bool) -> Vec<HudRow> {
    let mut rows = Vec::with_capacity(lines.len());
    for line in lines {
        let row = HudRow::of_line(line);
        if !narrow {
            rows.push(row);
            continue;
        }
        let mut current = HudRow {
            indent: row.indent,
            ..HudRow::default()
        };
        for cell in row.cells {
            let starts_pair = cell.tone == HudTone::Label
                && current
                    .cells
                    .last()
                    .is_some_and(|last| matches!(last.tone, HudTone::Value | HudTone::Warn));
            if starts_pair {
                let next = HudRow {
                    indent: current.indent,
                    ..HudRow::default()
                };
                rows.push(std::mem::replace(&mut current, next));
            }
            current.cells.push(cell);
        }
        rows.push(current);
    }
    rows
}

/// What the open tab of the panel shows, as data for a renderer that lays it out itself.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HudSnapshot {
    pub tab: HudTab,
    /// The variable tab's page, from 0.
    pub page: u32,
    /// The pages the variable tab turns through.
    pub pages: u32,
    /// The rows that stay at the top.
    pub pinned: Vec<HudRow>,
    /// The rows that scroll.
    pub rows: Vec<HudRow>,
}

impl HudSnapshot {
    /// How many characters the widest row is wide ([`HudRow::columns`]): the width the rows need.
    pub fn columns(&self) -> u32 {
        self.pinned
            .iter()
            .chain(&self.rows)
            .map(HudRow::columns)
            .max()
            .unwrap_or(0)
    }

    fn new(tab: HudTab, page: u32) -> Self {
        Self {
            tab,
            page,
            pages: VARIABLE_PAGES,
            pinned: Vec::new(),
            rows: Vec::new(),
        }
    }
}

impl DiagnosticHud {
    /// The open tab as rows (empty while closed). `narrow` puts a pair of a label and its figure
    /// on a row of its own, for a window with little room across.
    pub fn snapshot(&self, view: &HudView<'_>, narrow: bool) -> HudSnapshot {
        let mut snapshot = HudSnapshot::new(self.tab, self.page);
        match self.tab {
            HudTab::None => {}
            HudTab::Engine => snapshot.rows = engine_cards(view, narrow),
            HudTab::Audio => snapshot.rows = rows_of(&audio_lines(view), narrow),
            HudTab::Pictures => {
                let shown = shown_pictures(view);
                snapshot.pinned = rows_of(
                    &[pairs(&[("Active Pictures:", shown.len().to_string())])],
                    narrow,
                );
                if let Some(memory) = view.perf.memory {
                    snapshot.pinned.extend(rows_of(&[memory.line()], narrow));
                }
                let titles: Vec<String> = PICTURE_COLUMNS
                    .iter()
                    .map(|(title, _)| (*title).to_owned())
                    .collect();
                snapshot
                    .pinned
                    .push(HudRow::table(&PICTURE_COLUMNS, &titles, HudTone::Title));
                snapshot.rows = shown
                    .into_iter()
                    .map(|(id, picture)| {
                        HudRow::table(
                            &PICTURE_COLUMNS,
                            &picture_cells(id, picture, view.textures),
                            HudTone::Value,
                        )
                    })
                    .collect();
            }
            HudTab::Variables => {
                snapshot.pinned = vec![HudRow::of_line(&plain(
                    TITLE,
                    format!("Variables (page {}/{VARIABLE_PAGES})", self.page + 1),
                ))];
                let across = if narrow { 2 } else { VARIABLE_COLUMNS };
                for section in variable_sections(view, self.page) {
                    snapshot
                        .rows
                        .push(HudRow::of_line(&plain(LABEL, section.title)));
                    let across = if section.grid { across } else { 1 };
                    snapshot
                        .rows
                        .extend(section.entries.chunks(across).map(|chunk| {
                            HudRow {
                                indent: 2,
                                panel: HudPanel::None,
                                cells: chunk
                                    .iter()
                                    .map(|entry| {
                                        let width = if section.grid { VARIABLE_CELL } else { 0 };
                                        HudCell::new(
                                            HudTone::Value,
                                            entry.as_str(),
                                            u32::try_from(width).unwrap_or(0),
                                        )
                                    })
                                    .collect(),
                            }
                        }));
                }
            }
            HudTab::Events => {
                let (mut pinned, _) = event_parts(view);
                // The legacy console's column titles close the pinned lines; the table has its own.
                pinned.pop();
                snapshot.pinned = rows_of(&pinned, narrow);
                let titles: Vec<String> = ACTOR_COLUMNS
                    .iter()
                    .map(|(title, _)| (*title).to_owned())
                    .collect();
                snapshot
                    .pinned
                    .push(HudRow::table(&ACTOR_COLUMNS, &titles, HudTone::Title));
                snapshot.rows = view
                    .runner
                    .actors
                    .iter()
                    .map(|actor| {
                        HudRow::table(
                            &ACTOR_COLUMNS,
                            &actor_cells(view.runner, actor),
                            HudTone::Value,
                        )
                    })
                    .collect();
            }
        }
        snapshot
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use wolf_core::picture::{PictureAction, PictureChange, PictureCommand};
    use wolf_core::picture_effect::PictureEffect;

    fn view<'a>(runner: &'a EventRunner, player: &'a Player) -> HudView<'a> {
        HudView {
            runner,
            player,
            perf: PerfStats {
                fps: 60.0,
                tick_us: 120,
                draw_us: 340,
                ticks: 14_820,
                probe_us: None,
                pacing: None,
                memory: None,
            },
            audio: AudioStatus::default(),
            textures: None,
            stream: None,
            fault_count: 0,
            recent_faults: &[],
        }
    }

    fn show(runner: &mut EventRunner, id: i32, source: PictureSource) {
        runner.world.pictures.apply(PictureCommand {
            ids: (id, id),
            delay: 0,
            action: PictureAction::Show {
                source,
                change: PictureChange::default(),
            },
        });
    }

    fn texts(lines: &[Line]) -> Vec<String> {
        lines.iter().map(text_of).collect()
    }

    #[test]
    fn tabs_toggle_cycle_and_close() {
        let mut hud = DiagnosticHud::new();
        assert!(!hud.is_open());
        hud.toggle(HudTab::Pictures);
        assert_eq!(hud.tab(), HudTab::Pictures);
        hud.toggle(HudTab::Variables);
        assert_eq!(hud.tab(), HudTab::Variables);
        hud.toggle(HudTab::Variables);
        assert_eq!(hud.tab(), HudTab::None, "the open tab toggles off");
        let seen: Vec<HudTab> = (0..6)
            .map(|_| {
                hud.cycle();
                hud.tab()
            })
            .collect();
        assert_eq!(
            seen,
            [
                HudTab::Engine,
                HudTab::Pictures,
                HudTab::Variables,
                HudTab::Audio,
                HudTab::Events,
                HudTab::None
            ],
            "the touch gesture's sequence"
        );
        hud.toggle(HudTab::Engine);
        hud.close();
        assert!(!hud.is_open());
    }

    #[test]
    fn the_old_tab_names_are_aliases() {
        assert_eq!(HudTab::EngineOverview, HudTab::Engine);
        assert_eq!(HudTab::PictureStack, HudTab::Pictures);
        assert_eq!(HudTab::VariableAudio, HudTab::Variables);
    }

    #[test]
    fn next_and_prev_are_inverses_around_the_ring() {
        let mut tab = HudTab::None;
        for _ in 0..6 {
            assert_eq!(tab.next().prev(), tab);
            tab = tab.next();
        }
        assert_eq!(tab, HudTab::None);
        assert_eq!(HudTab::Engine.label(), "Engine (F1)");
        assert_eq!(HudTab::None.label(), "");
    }

    #[test]
    fn keys_are_taken_only_when_the_hud_has_a_use_for_them() {
        let mut hud = DiagnosticHud::new();
        assert!(!hud.handle(HudKey::Close), "nothing to close");
        assert!(!hud.handle(HudKey::PageNext), "not on the variable tab");
        assert!(!hud.handle(HudKey::TabNext), "closed");
        assert!(!hud.handle(HudKey::ScrollDown), "closed");
        assert!(hud.handle(HudKey::Engine));
        assert_eq!(hud.tab(), HudTab::Engine);
        assert!(!hud.handle(HudKey::PagePrevious));
        assert!(hud.handle(HudKey::Variables));
        assert!(hud.handle(HudKey::PageNext));
        assert_eq!(hud.page(), 1);
        assert!(hud.handle(HudKey::Close));
        assert!(!hud.is_open());
    }

    #[test]
    fn tab_keys_walk_the_five_tabs_and_wrap_without_closing() {
        let mut hud = DiagnosticHud::new();
        assert!(hud.handle(HudKey::Audio));
        assert_eq!(hud.tab(), HudTab::Audio);
        assert!(hud.handle(HudKey::TabNext));
        assert_eq!(hud.tab(), HudTab::Events);
        assert!(hud.handle(HudKey::TabNext));
        assert_eq!(
            hud.tab(),
            HudTab::Engine,
            "past the last tab, back to the first"
        );
        assert!(hud.handle(HudKey::TabPrev));
        assert_eq!(hud.tab(), HudTab::Events);
        assert!(hud.handle(HudKey::Events));
        assert!(!hud.is_open(), "the events key toggles it off");
    }

    #[test]
    fn scrolling_stays_inside_the_list_and_resets_with_the_tab() {
        let mut hud = DiagnosticHud::new();
        assert!(!hud.handle_scroll(3, 10), "closed panel takes no wheel");
        assert!(!hud.handle_drag(-30, 10), "or drag");
        hud.toggle(HudTab::Pictures);
        assert!(hud.handle_scroll(3, 10));
        assert_eq!(hud.scroll(), 3);
        assert!(hud.handle_scroll(100, 10));
        assert_eq!(hud.scroll(), 9, "the last line stays reachable, no further");
        assert!(hud.handle_scroll(-100, 10));
        assert_eq!(hud.scroll(), 0);
        hud.scroll_down(10);
        hud.toggle(HudTab::Events);
        assert_eq!(hud.scroll(), 0, "a new tab starts at the top");
        hud.scroll_down(10);
        hud.cycle();
        assert_eq!(hud.scroll(), 0);
    }

    #[test]
    fn a_drag_scrolls_one_line_past_a_few_pixels_and_ignores_a_wobble() {
        let mut hud = DiagnosticHud::new();
        hud.toggle(HudTab::Events);
        assert!(!hud.handle_drag(8, 10), "a wobble");
        assert!(!hud.handle_drag(-8, 10));
        assert!(hud.handle_drag(-20, 10), "finger up: toward the end");
        assert_eq!(hud.scroll(), 1);
        assert!(hud.handle_drag(20, 10), "finger down: toward the top");
        assert_eq!(hud.scroll(), 0);
    }

    #[test]
    fn the_variable_page_resets_the_scroll() {
        let mut hud = DiagnosticHud::new();
        hud.toggle(HudTab::Variables);
        hud.scroll_down(10);
        hud.page_next();
        assert_eq!((hud.page(), hud.scroll()), (1, 0));
    }

    #[test]
    fn paging_wraps_and_only_moves_on_the_variable_tab() {
        let mut hud = DiagnosticHud::new();
        hud.toggle(HudTab::Engine);
        hud.page_next();
        assert_eq!(hud.page(), 0);
        hud.toggle(HudTab::Variables);
        hud.page_previous();
        assert_eq!(hud.page(), VARIABLE_PAGES - 1);
        hud.page_next();
        assert_eq!(hud.page(), 0);
    }

    #[test]
    fn a_closed_hud_draws_nothing() {
        let runner = EventRunner::new();
        let player = Player::new(0, 0);
        let mut frame = FrameBuffer::new(64, 48);
        let before = frame.clone();
        DiagnosticHud::new().render(&mut frame, &view(&runner, &player), 1);
        assert_eq!(frame, before);
        let mut canvas = OverlayCanvas::from_framebuffer(&mut frame);
        DiagnosticHud::new().render_overlay(&mut canvas, &view(&runner, &player));
        assert_eq!(frame, before, "the overlay path writes nothing either");
    }

    fn window(width: u32, height: u32) -> Vec<Color> {
        vec![Color::TRANSPARENT; width as usize * height as usize]
    }

    #[test]
    fn an_open_panel_dims_the_window_and_draws_a_rounded_card() {
        let runner = EventRunner::new();
        let player = Player::new(0, 0);
        let (w, h) = (640, 480);
        let mut pixels = window(w, h);
        let mut hud = DiagnosticHud::new();
        hud.toggle(HudTab::Engine);
        hud.render_overlay(
            &mut OverlayCanvas::from_slice(w, h, &mut pixels),
            &view(&runner, &player),
        );
        let at = |x: usize, y: usize| pixels[y * w as usize + x];
        assert_eq!(
            at(0, 0),
            BACKDROP.blend_over(Color::TRANSPARENT),
            "the backdrop"
        );
        let layout = DiagnosticLayout::new(w, h);
        let mid = (w as usize / 2, h as usize - 40);
        assert_eq!(
            at(mid.0, mid.1),
            CARD.blend_over(BACKDROP.blend_over(Color::TRANSPARENT)),
            "the card over the backdrop"
        );
        let corner = at(
            usize::try_from(layout.card.x).unwrap(),
            usize::try_from(layout.card.y).unwrap(),
        );
        assert_eq!(
            corner,
            BACKDROP.blend_over(Color::TRANSPARENT),
            "the corner is rounded off"
        );
    }

    #[test]
    fn the_panel_scales_with_the_window_not_the_frame() {
        let small = DiagnosticLayout::new(640, 480);
        let big = DiagnosticLayout::new(2560, 1440);
        assert_eq!(small.scale, 1);
        assert_eq!(big.scale, 3);
        assert!(big.rows() > 0 && big.columns() > small.columns());
        // The row height grows with the glyphs.
        let rows_at = |l: &DiagnosticLayout| l.body.height / (l.scale * ROW_H);
        assert!(rows_at(&big) > 0);
    }

    #[test]
    fn the_layout_stays_inside_the_window_at_every_size() {
        for (w, h) in [
            (0, 0),
            (1, 1),
            (100, 80),
            (320, 240),
            (640, 480),
            (1060, 2376),
            (2344, 2156),
            (1920, 1080),
            (3840, 2160),
        ] {
            let l = DiagnosticLayout::new(w, h);
            let right = |b: HudBounds| i64::from(b.x) + i64::from(b.width);
            let bottom = |b: HudBounds| i64::from(b.y) + i64::from(b.height);
            assert!(right(l.card) <= i64::from(w), "{w}x{h}");
            assert!(bottom(l.card) <= i64::from(h), "{w}x{h}");
            if w >= 320 {
                assert!(right(l.close) <= right(l.card), "{w}x{h} close");
                for (_, tab) in l.tabs.into_iter().flatten() {
                    assert!(right(tab) <= right(l.card), "{w}x{h} tab");
                    assert!(tab.x >= l.card.x, "{w}x{h} tab");
                }
                assert!(bottom(l.body) <= bottom(l.card), "{w}x{h} body");
            }
            // Drawing any tab into any size never panics.
            let runner = EventRunner::new();
            let player = Player::new(0, 0);
            let mut pixels = window(w, h);
            for tab in HudTab::ALL {
                let mut hud = DiagnosticHud::new();
                hud.toggle(tab);
                hud.render_overlay(
                    &mut OverlayCanvas::from_slice(w, h, &mut pixels),
                    &view(&runner, &player),
                );
            }
        }
    }

    #[test]
    fn tabs_wrap_onto_more_lines_on_a_narrow_phone() {
        let wide = DiagnosticLayout::new(1280, 720);
        let narrow = DiagnosticLayout::new(280, 560);
        let lines = |l: &DiagnosticLayout| {
            let mut ys: Vec<i32> = l.tabs.into_iter().flatten().map(|(_, b)| b.y).collect();
            ys.dedup();
            ys.len()
        };
        assert_eq!(lines(&wide), 1);
        assert!(lines(&narrow) > 1, "five pills do not fit one 280 px line");
        for (_, tab) in narrow.tabs.into_iter().flatten() {
            assert!(
                i64::from(tab.x) + i64::from(tab.width)
                    <= i64::from(narrow.close.x) + i64::from(narrow.close.width)
            );
        }
    }

    fn center(bounds: HudBounds) -> (i32, i32) {
        (
            bounds.x + i32::try_from(bounds.width / 2).unwrap(),
            bounds.y + i32::try_from(bounds.height / 2).unwrap(),
        )
    }

    #[test]
    fn a_press_while_closed_is_not_taken() {
        let mut hud = DiagnosticHud::new();
        assert!(!hud.handle_click(10, 10, 640, 480));
    }

    #[test]
    fn clicking_a_tab_pill_opens_that_tab() {
        let layout = DiagnosticLayout::new(1280, 720);
        let mut hud = DiagnosticHud::new();
        hud.toggle(HudTab::Engine);
        for (tab, bounds) in layout.tabs.into_iter().flatten() {
            if tab == HudTab::Engine {
                continue;
            }
            let (x, y) = center(bounds);
            assert!(hud.handle_click(x, y, 1280, 720));
            assert_eq!(hud.tab(), tab);
            hud.toggle(HudTab::Engine);
        }
    }

    #[test]
    fn the_close_box_and_the_backdrop_close_the_panel() {
        let layout = DiagnosticLayout::new(1280, 720);
        let mut hud = DiagnosticHud::new();
        hud.toggle(HudTab::Pictures);
        let (x, y) = center(layout.close);
        assert!(hud.handle_click(x, y, 1280, 720));
        assert!(!hud.is_open());

        hud.toggle(HudTab::Pictures);
        assert!(hud.handle_click(1, 1, 1280, 720), "the backdrop is taken");
        assert!(!hud.is_open(), "and closes it");
    }

    #[test]
    fn a_press_on_the_card_is_taken_and_leaves_it_open() {
        let layout = DiagnosticLayout::new(1280, 720);
        let mut hud = DiagnosticHud::new();
        hud.toggle(HudTab::Engine);
        let (x, y) = center(layout.body);
        assert!(hud.handle_click(x, y, 1280, 720));
        assert_eq!(hud.tab(), HudTab::Engine);
    }

    #[test]
    fn the_page_buttons_turn_the_variable_page_only_on_the_variable_tab() {
        let layout = DiagnosticLayout::new(1280, 720);
        let mut hud = DiagnosticHud::new();
        hud.toggle(HudTab::Engine);
        let (px, py) = center(layout.next_page);
        assert!(
            hud.handle_click(px, py, 1280, 720),
            "taken, but only a card press"
        );
        assert_eq!(hud.page(), 0);
        assert!(hud.is_open());

        hud.toggle(HudTab::Variables);
        assert!(hud.handle_click(px, py, 1280, 720));
        assert_eq!(hud.page(), 1);
        let (bx, by) = center(layout.prev_page);
        assert!(hud.handle_click(bx, by, 1280, 720));
        assert!(hud.handle_click(bx, by, 1280, 720));
        assert_eq!(hud.page(), VARIABLE_PAGES - 1, "wraps before the first");
    }

    #[test]
    fn the_scroll_extent_counts_the_scrolling_lines_of_the_open_tab() {
        let mut runner = EventRunner::new();
        for id in 1..=7 {
            show(&mut runner, id, PictureSource::File(format!("P{id}.png")));
        }
        let player = Player::new(0, 0);
        let mut hud = DiagnosticHud::new();
        assert_eq!(hud.scroll_extent(&view(&runner, &player)), 0, "closed");
        hud.toggle(HudTab::Pictures);
        assert_eq!(
            hud.scroll_extent(&view(&runner, &player)),
            7,
            "the table, not its titles"
        );
    }

    fn painted(hud: &DiagnosticHud, runner: &EventRunner, w: u32, h: u32) -> Vec<Color> {
        let player = Player::new(0, 0);
        let mut pixels = window(w, h);
        hud.render_overlay(
            &mut OverlayCanvas::from_slice(w, h, &mut pixels),
            &view(runner, &player),
        );
        pixels
    }

    #[test]
    fn scrolling_changes_what_the_pictures_tab_draws() {
        let mut runner = EventRunner::new();
        for id in 1..=40 {
            show(&mut runner, id, PictureSource::File(format!("P{id}.png")));
        }
        let mut hud = DiagnosticHud::new();
        hud.toggle(HudTab::Pictures);
        let top = painted(&hud, &runner, 640, 480);
        hud.scroll_down(40);
        hud.scroll_down(40);
        let scrolled = painted(&hud, &runner, 640, 480);
        assert_ne!(top, scrolled, "the rows moved");
    }

    #[test]
    fn the_engine_tab_reports_the_hero_and_no_clip() {
        let mut runner = EventRunner::new();
        runner.tile_size = 32;
        let mut player = Player::new(15, 21);
        player.facing = wolf_core::Direction::Down;
        let lines = texts(&engine_lines(&view(&runner, &player)));
        assert!(lines[0].contains("FPS: 60.0"), "{lines:?}");
        assert!(lines[0].contains("tick: 120us"), "{lines:?}");
        assert!(lines[0].contains("Ticks: 14820"), "{lines:?}");
        assert!(lines[1].contains("TileSize: 32px"), "{lines:?}");
        assert!(lines[2].contains("Tile (15, 21)"), "{lines:?}");
        assert!(lines[2].contains("Pixel (480, 672)"), "{lines:?}");
        assert!(lines[3].contains("Facing: Down"), "{lines:?}");
        assert!(lines[3].trim_end().ends_with("No-Clip: OFF"), "{lines:?}");
        runner.world.no_clip = true;
        let lines = texts(&engine_lines(&view(&runner, &player)));
        assert!(lines[3].trim_end().ends_with("No-Clip: ON"), "{lines:?}");
        assert!(lines.iter().any(|l| l.contains("Main: Idle")), "{lines:?}");
    }

    #[test]
    fn the_engine_tab_shows_the_pacing_line_when_the_host_measures_it() {
        let runner = EventRunner::new();
        let player = Player::new(0, 0);
        let mut shown = view(&runner, &player);
        let without = texts(&engine_lines(&shown));
        assert!(!without.iter().any(|l| l.contains("Pacing")), "{without:?}");
        shown.perf.pacing = Some(PacingHud {
            present_p95_us: 16_900,
            late_1ms: 120,
            late_4ms: 9,
            double_ticks: 3,
        });
        let lines = texts(&engine_lines(&shown));
        assert_eq!(
            lines[1].trim_end(),
            "Pacing: present p95: 16.9ms late>1ms: 120 late>4ms: 9 double: 3"
        );
        assert_eq!(lines.len(), without.len() + 1);
        assert_eq!(lines[0], without[0], "the FPS line stays first");
    }

    #[test]
    fn the_engine_and_picture_tabs_show_the_memory_line_when_the_host_measures_it() {
        let runner = EventRunner::new();
        let player = Player::new(0, 0);
        let mut shown = view(&runner, &player);
        let is_memory = |lines: &[String]| lines.iter().any(|l| l.starts_with("Mem:"));
        assert!(!is_memory(&texts(&engine_lines(&shown))));
        assert!(!is_memory(&texts(&picture_lines(&shown))));

        shown.perf.memory = Some(MemoryStats {
            vm_rss_mib: Some(123.4),
            vm_hwm_mib: Some(150.0),
            texture_used_mib: 12.34,
            texture_budget_mib: Some(64.0),
            texture_evictions: 5,
            glyph_cache_count: 420,
        });
        let expected = "Mem: RSS 123M HWM 150M | Textures: 12.3M/64.0M (5 evicted) | Glyphs: 420";
        for lines in [texts(&engine_lines(&shown)), texts(&picture_lines(&shown))] {
            let memory: Vec<&String> = lines.iter().filter(|l| l.starts_with("Mem:")).collect();
            assert_eq!(memory.len(), 1, "{lines:?}");
            assert_eq!(memory[0].trim_end(), expected);
        }
    }

    #[test]
    fn the_memory_line_dashes_what_the_host_cannot_read() {
        // No process figures off Linux and Android, and no texture budget on a desktop.
        let runner = EventRunner::new();
        let player = Player::new(0, 0);
        let mut shown = view(&runner, &player);
        shown.perf.memory = Some(MemoryStats::default());
        let lines = texts(&engine_lines(&shown));
        assert!(
            lines
                .iter()
                .any(|l| l.trim_end()
                    == "Mem: RSS - HWM - | Textures: 0.0M/- (0 evicted) | Glyphs: 0"),
            "{lines:?}"
        );
    }

    #[test]
    fn the_memory_line_sits_under_the_pacing_line() {
        let runner = EventRunner::new();
        let player = Player::new(0, 0);
        let mut shown = view(&runner, &player);
        shown.perf.pacing = Some(PacingHud::default());
        shown.perf.memory = Some(MemoryStats::default());
        let lines = texts(&engine_lines(&shown));
        assert!(lines[0].starts_with("FPS:"), "{lines:?}");
        assert!(lines[1].starts_with("Pacing:"), "{lines:?}");
        assert!(lines[2].starts_with("Mem:"), "{lines:?}");
    }

    #[test]
    fn the_engine_tab_counts_the_faults_and_lists_the_recent_ones() {
        let runner = EventRunner::new();
        let player = Player::new(0, 0);
        let mut shown = view(&runner, &player);
        let lines = texts(&engine_lines(&shown));
        assert_eq!(lines.last().map(String::as_str), Some("Faults: 0"));
        let recent = [
            "T5 Map 3 (1, 2) MissingPicture: picture \"a.png\" not found".to_owned(),
            "T9 Map 4 (6, 7) Hang: event never ended".to_owned(),
        ];
        shown.fault_count = 12;
        shown.recent_faults = &recent;
        let lines = texts(&engine_lines(&shown));
        let at = lines
            .iter()
            .position(|l| l == "Faults: 12")
            .expect("the count");
        assert_eq!(lines[at + 1], format!("  {}", recent[0]));
        assert_eq!(lines[at + 2], format!("  {}", recent[1]));
        assert_eq!(lines.len(), at + 3);
    }

    #[test]
    fn a_streamed_game_shows_how_much_of_it_is_stored() {
        const MB: u64 = 1024 * 1024;
        let runner = EventRunner::new();
        let player = Player::new(0, 0);
        let mut shown = view(&runner, &player);
        let without = texts(&engine_lines(&shown));
        assert!(!without.iter().any(|l| l.contains("Stream")), "{without:?}");
        shown.stream = Some(StreamProgress {
            cached_bytes: 42 * MB,
            total_bytes: 180 * MB,
            state: StreamState::Downloading,
        });
        let lines = texts(&engine_lines(&shown));
        assert_eq!(lines[4], "Stream: 42/180 MB (23%) [Downloading...]");
        assert_eq!(lines.len(), without.len() + 1);
        shown.stream = Some(StreamProgress {
            cached_bytes: 180 * MB,
            total_bytes: 180 * MB,
            state: StreamState::Complete,
        });
        let lines = texts(&engine_lines(&shown));
        assert_eq!(
            lines[4],
            "Stream: 180/180 MB (100%) [Complete - Offline Ready]"
        );
    }

    #[test]
    fn the_stream_percentage_is_whole_and_never_past_a_hundred() {
        let progress = |cached_bytes, total_bytes| StreamProgress {
            cached_bytes,
            total_bytes,
            state: StreamState::Paused,
        };
        assert_eq!(progress(0, 0).percent(), 100, "nothing to download");
        assert_eq!(progress(1, 3).percent(), 33);
        assert_eq!(progress(5, 3).percent(), 100);
        assert_eq!(progress(u64::MAX, u64::MAX).percent(), 100);
        assert_eq!(progress(0, 10).summary(), "0/0 MB (0%) [Paused]");
    }

    #[test]
    fn the_picture_tab_lists_pictures_by_z_then_id() {
        let mut runner = EventRunner::new();
        for (id, source) in [
            (3, PictureSource::File("Picture/Cloud.png".to_owned())),
            (1, PictureSource::File("Picture/Sky.png".to_owned())),
            (
                2,
                PictureSource::Window {
                    file: "SystemFile/WindowBase.png".to_owned(),
                    width: 240,
                    height: 80,
                },
            ),
        ] {
            show(&mut runner, id, source);
        }
        runner.world.pictures.apply(PictureCommand {
            ids: (3, 3),
            delay: 0,
            action: PictureAction::Effect(PictureEffect::ZOrder(-1)),
        });
        let player = Player::new(0, 0);
        let lines = texts(&picture_lines(&view(&runner, &player)));
        assert!(lines[0].contains("Active Pictures: 3"), "{lines:?}");
        assert!(lines[1].starts_with("ID"), "{lines:?}");
        let ids: Vec<&str> = lines[2..]
            .iter()
            .map(|l| l.split_whitespace().next().unwrap_or(""))
            .collect();
        assert_eq!(ids, ["3", "1", "2"], "z -1 first, then by id");
        assert!(lines[2].contains("File"), "{lines:?}");
        assert!(lines[2].contains("(0, 0)"), "{lines:?}");
        assert!(lines[2].contains("100x100%"), "{lines:?}");
        assert!(lines[2].contains("255"), "{lines:?}");
        assert!(lines[2].contains("TopLeft"), "{lines:?}");
        assert!(lines[2].ends_with("Picture/Cloud.png"), "{lines:?}");
        assert!(lines[4].contains("Window"), "{lines:?}");
        assert!(lines[4].contains("240x80"), "{lines:?}");
    }

    #[test]
    fn a_file_picture_shows_the_size_of_its_loaded_texture() {
        let mut runner = EventRunner::new();
        show(
            &mut runner,
            1,
            PictureSource::File("Picture/Sky.png".to_owned()),
        );
        show(
            &mut runner,
            2,
            PictureSource::File("Picture/Gone.png".to_owned()),
        );
        let sky = Texture::from_rgba(64, 32, vec![Color::rgba(0, 0, 0, 0); 64 * 32]).unwrap();
        let textures = HashMap::from([("Picture/Sky.png".to_owned(), sky)]);
        let player = Player::new(0, 0);
        let mut hud = view(&runner, &player);
        hud.textures = Some(&textures);
        let lines = texts(&picture_lines(&hud));
        assert!(lines[2].contains("64x32"), "{lines:?}");
        assert!(
            !lines[3].contains("64x32"),
            "an unloaded picture has no size: {lines:?}"
        );
    }

    #[test]
    fn the_variable_tab_pages_through_the_tables() {
        let mut runner = EventRunner::new();
        runner.world.variables.globals.insert(3, -5);
        runner.world.variables.globals.insert(25, 42);
        runner
            .world
            .variables
            .strings
            .insert(0, "Wolfarl".to_owned());
        let player = Player::new(0, 0);
        let first = texts(&variable_lines(&view(&runner, &player), 0, 80)).join("\n");
        assert!(first.contains("V[3]=-5"), "{first}");
        assert!(!first.contains("V[25]="), "{first}");
        assert!(first.contains("page 1/500"), "{first}");
        assert!(first.contains("S[0]=\"Wolfarl\""), "{first}");
        assert!(first.contains("C (no common event running)"), "{first}");
        let second = texts(&variable_lines(&view(&runner, &player), 1, 80)).join("\n");
        assert!(second.contains("V[25]=42"), "{second}");
        assert!(!second.contains("V[3]="), "{second}");
    }

    #[test]
    fn the_audio_tab_names_the_playing_tracks_and_levels() {
        let runner = EventRunner::new();
        let player = Player::new(0, 0);
        let bgm = BgmTrack::from_percents("BGM/Town01.mid".to_owned(), 100, 100);
        let mut hud_view = view(&runner, &player);
        hud_view.audio = AudioStatus {
            bgm: Some(&bgm),
            bgs: None,
            se_voices: 2,
            levels: Some(AudioLevels {
                master: 80,
                bgm: 70,
                se: 60,
            }),
            soundfont: Some("Built-in"),
            telemetry: None,
        };
        let lines = texts(&audio_lines(&hud_view));
        assert!(lines[1].contains("\"BGM/Town01.mid\""), "{lines:?}");
        assert!(lines[2].contains("None"), "{lines:?}");
        assert!(lines[3].contains('2'), "{lines:?}");
        let all = lines.join("\n");
        assert!(all.contains("Master: 80% BGM: 70% SE: 60%"), "{all}");
        assert!(all.contains("SoundFont: Built-in"), "{all}");
        let bare = texts(&audio_lines(&view(&runner, &player))).join("\n");
        assert!(bare.contains("Master: - BGM: - SE: -"), "{bare}");
    }

    #[test]
    fn audio_telemetry_renders_in_engine_and_audio_tabs() {
        let runner = EventRunner::new();
        let player = Player::new(0, 0);
        let telemetry = AudioTelemetry {
            latency_ms: 12.34,
            buffer_ms: 4.0,
            sample_rate: 48_000,
            burst_frames: 96,
            buffer_frames: 192,
            low_latency: true,
            xruns: 2,
            reopens: 1,
        };
        let mut hud_view = view(&runner, &player);
        // A host without telemetry shows none of it.
        let bare = texts(&engine_lines(&hud_view)).join("\n");
        assert!(!bare.contains("Audio Latency"), "{bare}");
        let bare = texts(&audio_lines(&hud_view)).join("\n");
        assert!(!bare.contains("Stream & Latency"), "{bare}");

        hud_view.audio.telemetry = Some(telemetry);
        let engine = texts(&engine_lines(&hud_view)).join("\n");
        assert!(
            engine.contains("Audio Latency: 12.3 ms (buf 4.0 ms, 48000 Hz, xruns 2, reopens 1)"),
            "{engine}"
        );
        let audio = texts(&audio_lines(&hud_view)).join("\n");
        assert!(audio.contains("Stream & Latency"), "{audio}");
        assert!(
            audio.contains("Audio Delay: 12.3 ms (buffer 4.0 ms)"),
            "{audio}"
        );
        assert!(audio.contains("Performance Mode: LowLatency"), "{audio}");
        assert!(
            audio.contains("Stream Format: 48000 Hz \u{2022} burst 96f \u{2022} buf 192f"),
            "{audio}"
        );
        assert!(
            audio.contains("Stream Health: xruns: 2 \u{2022} reopens: 1"),
            "{audio}"
        );
        // The panel's cards carry the same rows.
        let cards = engine_cards(&hud_view, false);
        assert!(
            cards.iter().any(|row| row.text().contains("Audio Latency")),
            "the Performance card shows the delay"
        );
    }

    #[test]
    fn the_audio_delay_is_colored_by_how_long_it_is() {
        let at = |latency_ms: f32| AudioTelemetry {
            latency_ms,
            ..AudioTelemetry::default()
        };
        assert_eq!(at(10.0).latency_color(), GOOD);
        assert_eq!(at(45.0).latency_color(), GOOD);
        assert_eq!(at(45.1).latency_color(), CAUTION);
        assert_eq!(at(100.0).latency_color(), CAUTION);
        assert_eq!(at(180.0).latency_color(), WARN);
        let standard = AudioTelemetry::default().stream_lines();
        assert!(texts(&standard).join("\n").contains("Standard / Shared"));
    }

    #[test]
    fn the_variable_grid_uses_as_many_columns_as_the_card_holds() {
        let runner = EventRunner::new();
        let player = Player::new(0, 0);
        let shown = view(&runner, &player);
        let cells_in_a_row = |columns: usize| {
            let lines = texts(&variable_lines(&shown, 0, columns));
            let first = lines.iter().find(|l| l.contains("V[0]=")).expect("a V row");
            first.matches("V[").count()
        };
        assert_eq!(cells_in_a_row(120), 4, "a wide card: the four columns");
        assert_eq!(cells_in_a_row(62), 3, "a phone");
        assert_eq!(cells_in_a_row(30), 1, "a sliver still lists the variables");
        assert_eq!(cells_in_a_row(0), 1);
    }

    #[test]
    fn the_variable_tab_no_longer_carries_the_mixer() {
        let runner = EventRunner::new();
        let player = Player::new(0, 0);
        let lines = texts(&variable_lines(&view(&runner, &player), 0, 80));
        assert!(
            !lines.iter().any(|l| l.contains("Audio Mixer")),
            "{lines:?}"
        );
        assert!(lines[0].starts_with("Variables (page 1/500"), "{lines:?}");
    }

    #[test]
    fn the_events_tab_lists_actors_and_the_parallel_runners() {
        let mut runner = EventRunner::new();
        let event = crate::test_support::test_event(4, 3, 5, Vec::new());
        runner
            .actors
            .push(wolf_core::actor::EventActor::new(&event));
        let player = Player::new(0, 0);
        let (pinned, rows) = event_parts(&view(&runner, &player));
        let pinned = texts(&pinned);
        assert!(pinned[0].contains("Event actors: 1"), "{pinned:?}");
        assert!(pinned[1].contains("Main: Idle"), "{pinned:?}");
        assert!(
            pinned
                .iter()
                .any(|l| l.contains("Parallel Common Events: 0 active"))
        );
        assert!(
            pinned.last().is_some_and(|l| l.starts_with("ID")),
            "{pinned:?}"
        );
        let rows = texts(&rows);
        assert_eq!(rows.len(), 1);
        assert!(rows[0].starts_with('4'), "{rows:?}");
        assert!(rows[0].contains("(3, 5)"), "{rows:?}");
    }

    #[test]
    fn the_snapshot_of_a_closed_panel_is_empty() {
        let (runner, player) = (EventRunner::new(), Player::new(0, 0));
        let snapshot = DiagnosticHud::new().snapshot(&view(&runner, &player), false);
        assert_eq!(snapshot.tab, HudTab::None);
        assert!(snapshot.pinned.is_empty() && snapshot.rows.is_empty());
    }

    #[test]
    fn the_engine_snapshot_carries_the_tones_of_the_console() {
        let (runner, player) = (EventRunner::new(), Player::new(0, 0));
        let mut hud = DiagnosticHud::new();
        hud.toggle(HudTab::Engine);
        let snapshot = hud.snapshot(&view(&runner, &player), false);
        // The first card's title, then its first row.
        assert_eq!(snapshot.rows[0].text(), "Performance");
        let first = &snapshot.rows[1];
        assert_eq!(first.cells[0].text, "FPS:");
        assert_eq!(first.cells[0].tone, HudTone::Label);
        assert_eq!(first.cells[1].text, "60.0");
        assert_eq!(first.cells[1].tone, HudTone::Value);
        assert!(
            snapshot
                .rows
                .iter()
                .any(|row| row.text() == "Interpreters" && row.cells[0].tone == HudTone::Title),
            "a heading keeps its tone"
        );
        let indented = snapshot
            .rows
            .iter()
            .find(|row| row.text().trim_start().starts_with("Main:"))
            .expect("the main interpreter's row");
        assert_eq!(indented.indent, 0, "a card keeps its own margin");
        assert_eq!(indented.cells[0].text, "Main:");
    }

    #[test]
    fn the_engine_tab_is_four_cards_with_a_title_a_body_and_a_blank_row_each() {
        let (runner, player) = (EventRunner::new(), Player::new(0, 0));
        let mut hud = DiagnosticHud::new();
        hud.toggle(HudTab::Engine);
        let snapshot = hud.snapshot(&view(&runner, &player), false);
        let titles: Vec<String> = snapshot
            .rows
            .iter()
            .filter(|row| row.panel == HudPanel::Top)
            .map(HudRow::text)
            .collect();
        assert_eq!(
            titles,
            [
                "Performance",
                "World & Camera",
                "Interpreters",
                "Diagnostics"
            ]
        );
        // Every card closes with a bottom row and a blank row of no card, and has a body between.
        let mut rows = snapshot.rows.iter().peekable();
        let mut cards = 0;
        while let Some(row) = rows.next() {
            assert_eq!(row.panel, HudPanel::Top, "a card starts with its title");
            let mut body = 0;
            loop {
                let next = rows.next().expect("a card ends in a bottom row");
                match next.panel {
                    HudPanel::Middle => body += 1,
                    HudPanel::Bottom => {
                        body += 1;
                        break;
                    }
                    other => panic!("{other:?} inside a card"),
                }
            }
            assert!(body >= 1);
            let blank = rows.next().expect("a blank row after the card");
            assert!(blank.cells.is_empty() && blank.panel == HudPanel::None);
            cards += 1;
        }
        assert_eq!(cards, 4);
    }

    #[test]
    fn the_console_still_lists_the_engine_lines_in_one_run() {
        let (runner, player) = (EventRunner::new(), Player::new(0, 0));
        let lines = engine_lines(&view(&runner, &player));
        let text = texts(&lines);
        let at = |needle: &str| {
            text.iter()
                .position(|line| line.contains(needle))
                .unwrap_or_else(|| panic!("{needle} is listed"))
        };
        assert_eq!(at("FPS:"), 0);
        assert!(at("FPS:") < at("Map:") && at("Map:") < at("Hero: Tile"));
        assert!(at("Hero: Tile") < at("Interpreters") && at("Interpreters") < at("Main:"));
        assert!(at("Main:") < at("Faults:"));
    }

    #[test]
    fn the_columns_of_a_snapshot_are_its_widest_row() {
        let (mut runner, player) = (EventRunner::new(), Player::new(0, 0));
        show(&mut runner, 7, PictureSource::File("sky.png".to_owned()));
        let mut hud = DiagnosticHud::new();
        hud.toggle(HudTab::Pictures);
        let snapshot = hud.snapshot(&view(&runner, &player), false);
        let header = snapshot.pinned.last().expect("the column titles");
        // The eight fixed columns are 59 characters and a gap of 2 follows each of the nine.
        assert_eq!(
            header.columns(),
            59 + 11 + 8 * 2,
            "Source/Text is 11 characters"
        );
        assert_eq!(
            snapshot.columns(),
            snapshot
                .pinned
                .iter()
                .chain(&snapshot.rows)
                .map(HudRow::columns)
                .max()
                .unwrap()
        );
        assert!(snapshot.columns() >= header.columns());
    }

    #[test]
    fn a_sideways_drag_pans_the_rows_within_their_overflow() {
        let mut hud = DiagnosticHud::new();
        assert!(!hud.handle_pan(-30, 10), "closed");
        hud.toggle(HudTab::Pictures);
        assert!(!hud.handle_pan(-4, 10), "a wobble");
        assert!(!hud.handle_pan(30, 10), "already at the left");
        assert!(hud.handle_pan(-30, 10), "finger left: toward the right end");
        assert_eq!(hud.pan(), PAN_STEP);
        for _ in 0..10 {
            hud.handle_pan(-30, 10);
        }
        assert_eq!(hud.pan(), 10, "never past the overflow");
        assert!(!hud.handle_pan(-30, 10));
        assert!(hud.handle_pan(30, 10), "finger right: back");
        assert_eq!(hud.pan(), 10 - PAN_STEP);
        // Another tab starts at the left.
        hud.toggle(HudTab::Variables);
        assert_eq!(hud.pan(), 0);
    }

    #[test]
    fn a_narrow_snapshot_gives_each_pair_a_row() {
        let (runner, player) = (EventRunner::new(), Player::new(0, 0));
        let mut hud = DiagnosticHud::new();
        hud.toggle(HudTab::Engine);
        let wide = hud.snapshot(&view(&runner, &player), false);
        let narrow = hud.snapshot(&view(&runner, &player), true);
        assert_eq!(wide.rows[1].cells.len(), 8, "four pairs across");
        assert_eq!(
            narrow.rows[1..5]
                .iter()
                .map(HudRow::text)
                .collect::<Vec<_>>(),
            ["FPS: 60.0", "tick: 120us", "draw: 340us", "Ticks: 14820"]
        );
        let all = |snapshot: &HudSnapshot| -> Vec<String> {
            snapshot
                .rows
                .iter()
                .flat_map(|row| row.cells.iter().map(|cell| cell.text.clone()))
                .collect()
        };
        assert_eq!(all(&wide), all(&narrow), "the same words, in more rows");
    }

    #[test]
    fn the_picture_snapshot_is_a_table_of_cells() {
        let (mut runner, player) = (EventRunner::new(), Player::new(0, 0));
        show(&mut runner, 7, PictureSource::File("sky.png".to_owned()));
        let mut hud = DiagnosticHud::new();
        hud.toggle(HudTab::Pictures);
        let snapshot = hud.snapshot(&view(&runner, &player), false);
        let header = snapshot.pinned.last().expect("the column titles");
        assert_eq!(
            header
                .cells
                .iter()
                .map(|c| c.text.as_str())
                .collect::<Vec<_>>(),
            [
                "ID",
                "Z",
                "Type",
                "Position",
                "Size",
                "Scale",
                "Alpha",
                "Anchor",
                "Source/Text"
            ]
        );
        assert!(header.cells.iter().all(|cell| cell.tone == HudTone::Title));
        assert_eq!(snapshot.rows.len(), 1);
        let row = &snapshot.rows[0];
        assert_eq!(row.cells[0].text, "7");
        assert_eq!(row.cells[2].text, "File");
        assert_eq!(row.cells[8].text, "sky.png");
        assert_eq!(row.cells[8].width, 0, "the last column takes the rest");
        assert_eq!(snapshot.pinned[0].text(), "Active Pictures: 1");
    }

    #[test]
    fn the_variable_snapshot_has_a_section_for_each_table() {
        let (runner, player) = (EventRunner::new(), Player::new(0, 0));
        let mut hud = DiagnosticHud::new();
        hud.toggle(HudTab::Variables);
        let snapshot = hud.snapshot(&view(&runner, &player), false);
        assert_eq!(snapshot.pinned[0].text(), "Variables (page 1/500)");
        let titles: Vec<String> = snapshot
            .rows
            .iter()
            .filter(|row| row.cells.len() == 1 && row.cells[0].tone == HudTone::Label)
            .map(HudRow::text)
            .collect();
        assert_eq!(titles, ["V", "Sys", "S", "C (no common event running)"]);
        // Twenty numbers four across: five rows, each of four fixed-width cells.
        let first = &snapshot.rows[1];
        assert_eq!(first.cells.len(), 4);
        assert_eq!(first.cells[0].text, "V[0]=0");
        assert_eq!(first.cells[0].width, 18);
        let narrow = hud.snapshot(&view(&runner, &player), true);
        assert_eq!(narrow.rows[1].cells.len(), 2, "two across on a narrow card");
        assert_eq!(snapshot.page, 0);
        assert_eq!(snapshot.pages, VARIABLE_PAGES);
    }

    #[test]
    fn the_event_snapshot_lists_the_actors_under_their_column_titles() {
        let (runner, player) = (EventRunner::new(), Player::new(0, 0));
        let mut hud = DiagnosticHud::new();
        hud.toggle(HudTab::Events);
        let snapshot = hud.snapshot(&view(&runner, &player), false);
        let header = snapshot.pinned.last().expect("the column titles");
        assert_eq!(header.cells[0].text, "ID");
        assert_eq!(header.cells.len(), 6);
        assert_eq!(snapshot.rows.len(), runner.actors.len());
    }

    #[test]
    fn an_external_panel_keeps_the_press_for_its_renderer() {
        let mut hud = DiagnosticHud::new();
        assert!(!hud.handle_click(5, 5, 100, 100), "closed: the game's");
        hud.toggle(HudTab::Engine);
        hud.set_external(true);
        assert!(hud.handle_click(5, 6, 100, 200), "open: taken");
        assert!(hud.is_open(), "the layout of the console did not close it");
        assert_eq!(
            hud.take_press(),
            Some(HudPress {
                x: 5,
                y: 6,
                width: 100,
                height: 200
            })
        );
        assert_eq!(hud.take_press(), None, "taken once");
        hud.set_external(false);
        assert!(hud.handle_click(0, 0, 640, 480));
        assert_eq!(hud.take_press(), None, "the console took it itself");
    }
}
