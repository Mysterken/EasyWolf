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

mod layout;
use self::layout::*;
mod telemetry;
pub use self::telemetry::*;
mod content;
use self::content::*;
mod snapshot;
pub use self::snapshot::*;
mod report;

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
/// Pages of the variable tab: `V[0..10000)` at `NUMBERS_PER_PAGE` each.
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
    /// Window x of the press, in pixels.
    pub x: i32,
    /// Window y of the press, in pixels.
    pub y: i32,
    /// The size of the window it was made in.
    pub width: u32,
    /// Height of the window, in pixels.
    pub height: u32,
}

impl DiagnosticHud {
    /// Creates a closed HUD.
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the open tab, or [`HudTab::None`] while the panel is closed.
    pub fn tab(&self) -> HudTab {
        self.tab
    }

    /// Returns whether any tab is open.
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

    /// Closes the panel and resets its scroll position.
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

    /// Returns whether another renderer draws the panel ([`Self::set_external`]).
    pub fn is_external(&self) -> bool {
        self.external
    }

    /// Notes whether the external panel's card has little room across, which the number of rows
    /// it lists ([`Self::snapshot`]) depends on.
    pub fn set_narrow(&mut self, narrow: bool) {
        self.narrow = narrow;
    }

    /// Returns whether the external panel's card has little room across ([`Self::set_narrow`]).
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

#[cfg(test)]
mod tests;
