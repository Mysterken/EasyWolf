// crates/wolf-android/src/launcher_scene.rs
//! The game library screen: a header with the Add game button, a vertically scrolling list of game
//! cards (icon, title, source) drawn straight into softbuffer's `0x00RRGGBB` pixels, and the touch
//! handling that scrolls it and picks a game. A dialog on top of it takes the choices of adding a
//! game, the progress of the import and the confirmation of removing one; what the player chose
//! there comes out as [`LauncherEvent`]s.
//!
//! The Settings button of the header opens a second screen of the same style: a Back button, and
//! rows of a label and a value ([`SettingsRow`]). The rows are data the app hands over, each with
//! the choices a tap on it offers in a dialog, so a new setting is a new row.
//!
//! Text is the 8x8 bitmap font of `wolf_render::font`, which covers Latin and
//! Japanese, so a game's own title shows as it is written.

use std::collections::VecDeque;
use std::time::Duration;

use winit::event::TouchPhase;
use wolf_host::LONG_PRESS;
use wolf_host::import::Progress;
use wolf_host::sideload::GameDescriptor;
use wolf_render::Texture;

use crate::hud::Canvas;

/// The screen's heading.
pub const HEADING: &str = "EasyWolf Game Library";
/// The header button that starts adding a game.
pub const ADD_LABEL: &str = "Add game";
/// The header button that opens the settings.
pub const SETTINGS_LABEL: &str = "Settings";
/// The settings screen's button back to the library.
pub const BACK_LABEL: &str = "Back";
/// Shown when the library holds no game.
pub const EMPTY_MESSAGE: &str =
    "No games yet. Tap Add game and pick a game's own folder, or a .zip or Data.wolf file.";
/// What removing a game does, said in its confirmation.
pub const REMOVE_NOTE: &str = "This deletes the game's files from the app. Its saves are kept: adding the game again finds them.";
/// The least height of a card, in pixels: a thumb-sized target.
pub const MIN_CARD_HEIGHT: f64 = 72.0;
/// The most, on a tablet or an unfolded foldable.
const MAX_CARD_HEIGHT: f64 = 144.0;
/// A card's height as a share of the screen's shorter side.
const CARD_SHARE: f64 = 0.13;
/// The edge of the icon a game ships, which is drawn a whole number of times
/// larger.
const ICON_EDGE: u32 = 32;

const BACKDROP: [u8; 4] = [16, 24, 32, 255];
const HEADER_FILL: [u8; 4] = [24, 36, 56, 255];
const HEADER_RULE: [u8; 4] = [90, 120, 170, 255];
const CARD_FILL: [u8; 4] = [34, 46, 66, 255];
const CARD_PRESSED: [u8; 4] = [58, 78, 110, 255];
const CARD_BORDER: [u8; 4] = [70, 92, 128, 255];
const TITLE_TEXT: [u8; 4] = [240, 244, 250, 255];
const SUBTITLE_TEXT: [u8; 4] = [150, 166, 190, 255];
const ERROR_FILL: [u8; 4] = [120, 36, 36, 255];
const SCROLLBAR: [u8; 4] = [200, 210, 230, 110];
const NOTICE_FILL: [u8; 4] = [30, 100, 60, 255];
const DIM: [u8; 4] = [0, 0, 0, 160];
const BUTTON_FILL: [u8; 4] = [58, 78, 110, 255];
const BUTTON_DANGER: [u8; 4] = [140, 44, 44, 255];
const BAR_TRACK: [u8; 4] = [16, 24, 32, 255];
const BAR_FILL: [u8; 4] = [90, 160, 120, 255];

/// `v` rounded to a whole pixel; screen coordinates fit an `i32` many times over.
#[allow(clippy::cast_possible_truncation)]
fn px(v: f64) -> i32 {
    v.round() as i32
}

/// A rectangle `(x0, y0, x1, y1)` in pixels, `x1` and `y1` outside it.
type Bounds = (f64, f64, f64, f64);

/// Where the parts of the screen are for a window size.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LauncherLayout {
    pub width: f64,
    pub height: f64,
    /// The heading's height; the list scrolls below it.
    pub header_height: f64,
    /// A card's height, at least [`MIN_CARD_HEIGHT`].
    pub card_height: f64,
    /// Between cards, and above the first.
    pub gap: f64,
    /// Beside the cards.
    pub margin: f64,
    /// The scale of the 8x8 font for titles and the heading.
    pub title_scale: i32,
    /// The scale of the font for sources and the game count.
    pub subtitle_scale: i32,
    /// The icon is drawn `32 * icon_scale` pixels wide.
    pub icon_scale: i32,
    /// A finger moving further than this scrolls instead of tapping.
    pub slop: f64,
}

impl LauncherLayout {
    /// The layout for a `width` x `height` window, sized by its shorter side
    /// so that it fits a phone held either way.
    pub fn new(width: u32, height: u32) -> Self {
        let (w, h) = (f64::from(width), f64::from(height));
        let card_height = (w.min(h) * CARD_SHARE).clamp(MIN_CARD_HEIGHT, MAX_CARD_HEIGHT);
        let title_scale = px(card_height / 36.0).max(1);
        Self {
            width: w,
            height: h,
            header_height: card_height,
            card_height,
            gap: card_height * 0.12,
            margin: card_height * 0.2,
            title_scale,
            subtitle_scale: (title_scale / 2).max(1),
            icon_scale: px((card_height * 0.65 / f64::from(ICON_EDGE)).floor()).max(1),
            slop: (card_height * 0.15).max(8.0),
        }
    }

    /// The scale of `text` at most the title's: the largest that fits in `room` pixels (1 where
    /// none does).
    fn fit_scale(&self, text: &str, room: f64) -> i32 {
        #[allow(clippy::cast_precision_loss)]
        let chars = text.chars().count() as f64;
        (1..=self.title_scale)
            .rev()
            .find(|&scale| f64::from(8 * scale) * chars <= room)
            .unwrap_or(1)
    }

    /// The scale of the heading: the title's, or smaller where the heading would run into the
    /// Settings button (a portrait screen is narrow).
    pub fn heading_scale(&self) -> i32 {
        self.fit_scale(HEADING, self.settings_button().0 - 2.0 * self.margin)
    }

    /// The scale of the settings screen's heading, beside the Back button.
    pub fn settings_heading_scale(&self) -> i32 {
        self.fit_scale(
            SETTINGS_LABEL,
            self.width - self.back_button().2 - 2.0 * self.margin,
        )
    }

    /// A header button labelled `label`, as wide as its text and the margins.
    fn button_width(&self, label: &str) -> f64 {
        let text = f64::from(8 * self.title_scale) * label.chars().count() as f64;
        text + 2.0 * self.margin
    }

    /// The Settings button, left of the Add game button.
    pub fn settings_button(&self) -> Bounds {
        let add = self.add_button();
        let right = add.0 - self.gap;
        (
            right - self.button_width(SETTINGS_LABEL),
            add.1,
            right,
            add.3,
        )
    }

    /// The Back button of the settings screen, at the left of its header.
    pub fn back_button(&self) -> Bounds {
        let add = self.add_button();
        (
            self.margin,
            add.1,
            self.margin + self.button_width(BACK_LABEL),
            add.3,
        )
    }

    /// The Add game button, at the right of the header.
    pub fn add_button(&self) -> Bounds {
        let width = self.button_width(ADD_LABEL);
        let height = self.header_height * 0.6;
        let top = (self.header_height - height) / 2.0;
        (
            self.width - self.margin - width,
            top,
            self.width - self.margin,
            top + height,
        )
    }

    /// The height of the area the list shows in.
    pub fn viewport_height(&self) -> f64 {
        (self.height - self.header_height).max(0.0)
    }

    /// The height of `count` cards with their gaps.
    pub fn content_height(&self, count: usize) -> f64 {
        #[allow(clippy::cast_precision_loss)]
        let count = count as f64;
        self.gap + count * (self.card_height + self.gap)
    }

    /// How far the list scrolls: 0 when the cards fit.
    pub fn max_scroll(&self, count: usize) -> f64 {
        (self.content_height(count) - self.viewport_height()).max(0.0)
    }

    /// Card `index` when the list is scrolled `scroll` pixels.
    pub fn card_bounds(&self, index: usize, scroll: f64) -> Bounds {
        #[allow(clippy::cast_precision_loss)]
        let top = self.header_height + self.gap + index as f64 * (self.card_height + self.gap);
        (
            self.margin,
            top - scroll,
            self.width - self.margin,
            top - scroll + self.card_height,
        )
    }

    /// The card under `(x, y)` when the list is scrolled `scroll` pixels;
    /// `None` on the header, a gap, a margin or past the last card.
    pub fn card_at(&self, x: f64, y: f64, scroll: f64, count: usize) -> Option<usize> {
        if y < self.header_height || x < self.margin || x >= self.width - self.margin {
            return None;
        }
        let below_gap = y - self.header_height + scroll - self.gap;
        if below_gap < 0.0 {
            return None;
        }
        let pitch = self.card_height + self.gap;
        let index = (below_gap / pitch).floor();
        let inside_card = below_gap - index * pitch < self.card_height;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let index = index as usize;
        (inside_card && index < count).then_some(index)
    }
}

/// The finger that is down.
#[derive(Debug, Clone, Copy)]
struct Finger {
    id: u64,
    start: (f64, f64),
    start_scroll: f64,
    dragging: bool,
    /// How long it has been down.
    held: Duration,
}

/// What the player chose in a dialog of the screen, for the app to carry out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LauncherEvent {
    /// Open the system's picker on a game folder.
    PickFolder,
    /// Open it on a `.zip` or `Data.wolf`.
    PickFile,
    /// Stop the import that is running.
    CancelImport,
    /// Remove game `n` of the list (confirmed).
    Remove(usize),
    /// The Settings button was tapped: show the settings screen with its rows
    /// ([`LauncherScene::show_settings`]).
    OpenSettings,
    /// Open the picker on a SoundFont file.
    ChooseSoundFont,
    /// Go back to the SoundFont the app carries.
    UseBuiltinSoundFont,
}

/// The screen shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Screen {
    Library,
    Settings,
}

/// One answer a setting's dialog offers, and what it asks of the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RowChoice {
    pub label: &'static str,
    pub event: LauncherEvent,
}

/// A row of the settings screen: the setting's name, its value now and the choices a tap on it
/// offers. A row with no choice shows a value that cannot be changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsRow {
    pub label: &'static str,
    pub value: String,
    pub choices: Vec<RowChoice>,
}

/// The import the screen shows.
#[derive(Debug, Clone)]
struct ImportView {
    name: String,
    progress: Progress,
}

/// The dialog on top of the list, if any.
#[derive(Debug, Clone)]
enum Overlay {
    None,
    /// The choice of what to add.
    AddMenu,
    /// Game `n` is to be removed, if the player confirms.
    ConfirmRemove(usize),
    /// The choices of settings row `n`.
    RowMenu(usize),
    Importing(ImportView),
}

/// A button of a dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Choice {
    PickFolder,
    PickFile,
    CloseMenu,
    Remove,
    Keep,
    CancelImport,
    /// Choice `n` of the open settings row.
    Row(usize),
}

/// What is under a point.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Hit {
    Card(usize),
    Add,
    Settings,
    Back,
    Row(usize),
    Choice(Choice),
    /// A dialog is up and the point is on it, but on no button.
    Dialog,
    /// A dialog is up and the point is outside it.
    Outside,
    Nothing,
}

/// A row of text of a dialog: the top-left, the text, the scale and the color.
type Row = ((i32, i32), String, i32, [u8; 4]);

/// A dialog laid out for the window: what to draw and where its buttons are.
struct Dialog {
    bounds: Bounds,
    rows: Vec<Row>,
    /// The progress bar and how full it is.
    bar: Option<(Bounds, f64)>,
    buttons: Vec<(Bounds, &'static str, Choice)>,
}

/// The library screen for a list of games.
pub struct LauncherScene {
    games: Vec<GameDescriptor>,
    /// Each game's icon decoded; `None` draws the placeholder.
    icons: Vec<Option<Texture>>,
    layout: LauncherLayout,
    scroll: f64,
    screen: Screen,
    rows: Vec<SettingsRow>,
    /// Where the list was scrolled to while the settings screen shows.
    library_scroll: f64,
    finger: Option<Finger>,
    /// A line shown at the bottom: why the last game did not start, or that one was added.
    message: Option<String>,
    /// The message is good news, not an error.
    notice: bool,
    overlay: Overlay,
    events: VecDeque<LauncherEvent>,
    dirty: bool,
}

impl LauncherScene {
    /// The screen listing `games` in a `width` x `height` window.
    pub fn new(games: Vec<GameDescriptor>, width: u32, height: u32) -> Self {
        let icons = games
            .iter()
            .map(|game| {
                game.icon
                    .as_deref()
                    .and_then(|bytes| Texture::from_image_bytes(bytes).ok())
            })
            .collect();
        Self {
            games,
            icons,
            layout: LauncherLayout::new(width, height),
            scroll: 0.0,
            screen: Screen::Library,
            rows: Vec::new(),
            library_scroll: 0.0,
            finger: None,
            message: None,
            notice: false,
            overlay: Overlay::None,
            events: VecDeque::new(),
            dirty: true,
        }
    }

    /// Lists `games` instead, as the library changed. The scroll stays where it can.
    pub fn set_games(&mut self, games: Vec<GameDescriptor>) {
        self.icons = games
            .iter()
            .map(|game| {
                game.icon
                    .as_deref()
                    .and_then(|bytes| Texture::from_image_bytes(bytes).ok())
            })
            .collect();
        self.games = games;
        self.finger = None;
        let limit = self.layout.max_scroll(self.games.len());
        match self.screen {
            Screen::Library => self.scroll = self.scroll.clamp(0.0, limit),
            Screen::Settings => self.library_scroll = self.library_scroll.clamp(0.0, limit),
        }
        if let Overlay::ConfirmRemove(index) = self.overlay
            && index >= self.games.len()
        {
            self.overlay = Overlay::None;
        }
        self.dirty = true;
    }

    pub fn games(&self) -> &[GameDescriptor] {
        &self.games
    }

    /// How many things the list shows: the games, or the settings rows.
    fn item_count(&self) -> usize {
        match self.screen {
            Screen::Library => self.games.len(),
            Screen::Settings => self.rows.len(),
        }
    }

    /// Shows the settings screen with `rows`, in place of the library. The list starts at the top;
    /// the library's scroll comes back with it.
    pub fn show_settings(&mut self, rows: Vec<SettingsRow>) {
        if self.screen == Screen::Library {
            self.library_scroll = self.scroll;
            self.scroll = 0.0;
        }
        self.screen = Screen::Settings;
        self.finger = None;
        self.set_settings_rows(rows);
    }

    /// Replaces the rows, as a setting changed. A dialog of a row that is gone closes.
    pub fn set_settings_rows(&mut self, rows: Vec<SettingsRow>) {
        self.rows = rows;
        if self.screen == Screen::Settings {
            self.scroll = self
                .scroll
                .clamp(0.0, self.layout.max_scroll(self.rows.len()));
        }
        if let Overlay::RowMenu(index) = self.overlay
            && index >= self.rows.len()
        {
            self.overlay = Overlay::None;
        }
        self.dirty = true;
    }

    pub fn settings_rows(&self) -> &[SettingsRow] {
        &self.rows
    }

    /// Whether the settings screen shows instead of the library.
    pub fn is_settings_open(&self) -> bool {
        self.screen == Screen::Settings
    }

    /// Back to the library, scrolled where it was.
    fn leave_settings(&mut self) {
        self.screen = Screen::Library;
        self.finger = None;
        self.scroll = self
            .library_scroll
            .clamp(0.0, self.layout.max_scroll(self.games.len()));
        self.dirty = true;
    }

    pub fn layout(&self) -> &LauncherLayout {
        &self.layout
    }

    /// How far the list is scrolled, in pixels.
    pub fn scroll(&self) -> f64 {
        self.scroll
    }

    /// The line shown at the bottom, if any.
    pub fn message(&self) -> Option<&str> {
        self.message.as_deref()
    }

    /// Shows `message` at the bottom as an error, or clears it.
    pub fn set_message(&mut self, message: Option<String>) {
        self.message = message;
        self.notice = false;
        self.dirty = true;
    }

    /// Shows `message` at the bottom as good news.
    pub fn set_notice(&mut self, message: String) {
        self.message = Some(message);
        self.notice = true;
        self.dirty = true;
    }

    /// What the player chose in a dialog since the last call, oldest first.
    pub fn take_event(&mut self) -> Option<LauncherEvent> {
        self.events.pop_front()
    }

    /// Shows the progress of the import of `name`; the Cancel button asks to stop it.
    pub fn show_import(&mut self, name: &str) {
        self.overlay = Overlay::Importing(ImportView {
            name: name.to_owned(),
            progress: Progress::default(),
        });
        self.message = None;
        self.dirty = true;
    }

    /// Moves the progress bar of the import shown.
    pub fn set_import_progress(&mut self, progress: Progress) {
        if let Overlay::Importing(view) = &mut self.overlay
            && view.progress != progress
        {
            view.progress = progress;
            self.dirty = true;
        }
    }

    /// Takes the import off the screen.
    pub fn end_import(&mut self) {
        if matches!(self.overlay, Overlay::Importing(_)) {
            self.overlay = Overlay::None;
            self.dirty = true;
        }
    }

    pub fn is_importing(&self) -> bool {
        matches!(self.overlay, Overlay::Importing(_))
    }

    /// Whether a dialog is up.
    pub fn has_dialog(&self) -> bool {
        !matches!(self.overlay, Overlay::None)
    }

    /// The Back key: closes the dialog that is up, or asks to cancel the import, or leaves the
    /// settings screen. False when the screen shows only the library's list, so that Back leaves
    /// the app.
    pub fn back(&mut self) -> bool {
        match self.overlay {
            Overlay::None if self.screen == Screen::Settings => self.leave_settings(),
            Overlay::None => return false,
            Overlay::Importing(_) => self.events.push_back(LauncherEvent::CancelImport),
            Overlay::AddMenu | Overlay::ConfirmRemove(_) | Overlay::RowMenu(_) => {
                self.overlay = Overlay::None;
            }
        }
        self.dirty = true;
        true
    }

    /// Time passes: a finger that rests on a card long enough asks to remove that game.
    pub fn advance(&mut self, elapsed: Duration) {
        let dialog = self.has_dialog();
        let library = self.screen == Screen::Library;
        let Some(finger) = self.finger.as_mut().filter(|finger| !finger.dragging) else {
            return;
        };
        finger.held += elapsed;
        if finger.held < LONG_PRESS || dialog || !library {
            return;
        }
        let at = (finger.start, finger.start_scroll);
        if let Some(index) = self.layout.card_at(at.0.0, at.0.1, at.1, self.games.len()) {
            self.finger = None;
            self.overlay = Overlay::ConfirmRemove(index);
            self.dirty = true;
        }
    }

    /// True once after something changed that the screen must redraw.
    pub fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }

    /// The window changed size: the cards are laid out again. The same size changes nothing, and
    /// the finger, the scroll and the dialog stay as they are.
    pub fn resize(&mut self, width: u32, height: u32) {
        if self.layout.width == f64::from(width) && self.layout.height == f64::from(height) {
            return;
        }
        self.layout = LauncherLayout::new(width, height);
        self.finger = None;
        self.scroll = self
            .scroll
            .clamp(0.0, self.layout.max_scroll(self.item_count()));
        self.library_scroll = self
            .library_scroll
            .clamp(0.0, self.layout.max_scroll(self.games.len()));
        self.dirty = true;
    }

    /// Lets go of the finger that is down (the activity went to the background).
    pub fn release(&mut self) {
        if self.finger.take().is_some() {
            self.dirty = true;
        }
    }

    /// A touch: sliding the first finger scrolls the list, and lifting it
    /// where it landed, without sliding, taps the card there. Returns the
    /// index of the game tapped.
    pub fn on_touch(&mut self, id: u64, phase: TouchPhase, x: f64, y: f64) -> Option<usize> {
        match phase {
            TouchPhase::Started if self.finger.is_none() => {
                self.finger = Some(Finger {
                    id,
                    start: (x, y),
                    start_scroll: self.scroll,
                    dragging: false,
                    held: Duration::ZERO,
                });
                self.dirty = true;
            }
            TouchPhase::Moved => {
                let dialog = self.has_dialog();
                let count = self.item_count();
                let finger = self.finger.as_mut().filter(|finger| finger.id == id)?;
                let dy = y - finger.start.1;
                finger.dragging |= (x - finger.start.0).hypot(dy) > self.layout.slop;
                if finger.dragging && !dialog {
                    let limit = self.layout.max_scroll(count);
                    self.scroll = (finger.start_scroll - dy).clamp(0.0, limit);
                    self.dirty = true;
                }
            }
            TouchPhase::Ended => {
                let finger = self.finger.filter(|finger| finger.id == id)?;
                self.finger = None;
                self.dirty = true;
                if !finger.dragging {
                    return self.tapped(finger.start, finger.start_scroll);
                }
            }
            TouchPhase::Cancelled => {
                if self.finger.is_some_and(|finger| finger.id == id) {
                    self.finger = None;
                    self.dirty = true;
                }
            }
            TouchPhase::Started => {}
        }
        None
    }

    /// What is under `(x, y)` when the list is scrolled `scroll` pixels.
    fn hit(&self, (x, y): (f64, f64), scroll: f64) -> Hit {
        let inside = |b: Bounds| x >= b.0 && x < b.2 && y >= b.1 && y < b.3;
        if let Some(dialog) = self.dialog() {
            return dialog
                .buttons
                .iter()
                .find(|(bounds, ..)| inside(*bounds))
                .map(|&(_, _, choice)| Hit::Choice(choice))
                .or_else(|| inside(dialog.bounds).then_some(Hit::Dialog))
                .unwrap_or(Hit::Outside);
        }
        match self.screen {
            Screen::Library => {
                if inside(self.layout.add_button()) {
                    return Hit::Add;
                }
                if inside(self.layout.settings_button()) {
                    return Hit::Settings;
                }
                self.layout
                    .card_at(x, y, scroll, self.games.len())
                    .map_or(Hit::Nothing, Hit::Card)
            }
            Screen::Settings => {
                if inside(self.layout.back_button()) {
                    return Hit::Back;
                }
                self.layout
                    .card_at(x, y, scroll, self.rows.len())
                    .map_or(Hit::Nothing, Hit::Row)
            }
        }
    }

    /// A tap at `at`: opens or answers a dialog, or picks the card there (returned).
    fn tapped(&mut self, at: (f64, f64), scroll: f64) -> Option<usize> {
        let hit = self.hit(at, scroll);
        match hit {
            Hit::Card(index) => return Some(index),
            Hit::Add => self.overlay = Overlay::AddMenu,
            Hit::Settings => self.events.push_back(LauncherEvent::OpenSettings),
            Hit::Back => self.leave_settings(),
            Hit::Row(index) => {
                if self
                    .rows
                    .get(index)
                    .is_some_and(|row| !row.choices.is_empty())
                {
                    self.overlay = Overlay::RowMenu(index);
                }
            }
            Hit::Choice(choice) => self.answer(choice),
            // Outside a question, the question is dropped; an import goes on.
            Hit::Outside if !self.is_importing() => self.overlay = Overlay::None,
            Hit::Outside | Hit::Dialog | Hit::Nothing => {}
        }
        self.dirty = true;
        None
    }

    fn answer(&mut self, choice: Choice) {
        let removing = match self.overlay {
            Overlay::ConfirmRemove(index) => Some(index),
            _ => None,
        };
        let row_choice = |scene: &Self, at: usize| match scene.overlay {
            Overlay::RowMenu(row) => scene.rows.get(row)?.choices.get(at).map(|c| c.event),
            _ => None,
        };
        match choice {
            Choice::PickFolder => self.events.push_back(LauncherEvent::PickFolder),
            Choice::PickFile => self.events.push_back(LauncherEvent::PickFile),
            Choice::Remove => {
                if let Some(index) = removing {
                    self.events.push_back(LauncherEvent::Remove(index));
                }
            }
            Choice::CancelImport => self.events.push_back(LauncherEvent::CancelImport),
            Choice::Row(at) => {
                if let Some(event) = row_choice(self, at) {
                    self.events.push_back(event);
                }
            }
            Choice::CloseMenu | Choice::Keep => {}
        }
        // The import's dialog stays until the app takes it down; the others close.
        if choice != Choice::CancelImport {
            self.overlay = Overlay::None;
        }
    }

    /// The dialog on top of the list, laid out for the window.
    fn dialog(&self) -> Option<Dialog> {
        let (title, body, fraction, buttons): (String, String, Option<f64>, Vec<_>) =
            match &self.overlay {
                Overlay::None => return None,
                Overlay::AddMenu => (
                    "Add a game".to_owned(),
                    String::new(),
                    None,
                    vec![
                        ("Game folder", Choice::PickFolder),
                        ("Zip or Data.wolf file", Choice::PickFile),
                        ("Cancel", Choice::CloseMenu),
                    ],
                ),
                Overlay::ConfirmRemove(index) => (
                    format!(
                        "Remove {}?",
                        self.games.get(*index).map_or("the game", |g| &g.title)
                    ),
                    REMOVE_NOTE.to_owned(),
                    None,
                    vec![("Remove", Choice::Remove), ("Cancel", Choice::Keep)],
                ),
                Overlay::RowMenu(index) => {
                    let row = self.rows.get(*index)?;
                    let mut buttons: Vec<(&'static str, Choice)> = row
                        .choices
                        .iter()
                        .enumerate()
                        .map(|(at, choice)| (choice.label, Choice::Row(at)))
                        .collect();
                    buttons.push(("Cancel", Choice::CloseMenu));
                    (row.label.to_owned(), row.value.clone(), None, buttons)
                }
                Overlay::Importing(view) => (
                    format!("Adding {}", view.name),
                    progress_text(&view.progress),
                    Some(progress_fraction(&view.progress)),
                    vec![("Cancel", Choice::CancelImport)],
                ),
            };
        let layout = &self.layout;
        let width = (layout.card_height * 11.0)
            .min(layout.width - 2.0 * layout.margin)
            .max(1.0);
        let pad = layout.card_height * 0.25;
        let (title_scale, body_scale) = (layout.title_scale, layout.subtitle_scale);
        let columns = |scale: i32| {
            let cell = f64::from(8 * scale);
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let fit = ((width - 2.0 * pad) / cell).floor().max(1.0) as usize;
            fit
        };
        let title_lines = wrap(&title, columns(title_scale));
        let body_lines = wrap(&body, columns(body_scale));
        let row = |scale: i32| f64::from(8 * scale + scale * 2);
        let button_height = layout.card_height * 0.7;
        let gap = layout.gap;
        let side_by_side = buttons.len() == 2;
        let button_rows = if side_by_side { 1 } else { buttons.len() };
        let bar_height = if fraction.is_some() { pad } else { 0.0 };
        let height = pad
            + title_lines.len() as f64 * row(title_scale)
            + if body_lines.is_empty() {
                0.0
            } else {
                pad * 0.5
            }
            + body_lines.len() as f64 * row(body_scale)
            + if fraction.is_some() {
                pad * 0.5 + bar_height
            } else {
                0.0
            }
            + pad * 0.75
            + button_rows as f64 * (button_height + gap)
            - gap
            + pad;
        let left = (layout.width - width) / 2.0;
        let top = ((layout.height - height) / 2.0).max(0.0);
        let bounds = (left, top, left + width, top + height);

        let mut rows = Vec::new();
        let mut y = top + pad;
        for line in title_lines {
            rows.push(((px(left + pad), px(y)), line, title_scale, TITLE_TEXT));
            y += row(title_scale);
        }
        if !body_lines.is_empty() {
            y += pad * 0.5;
        }
        for line in body_lines {
            rows.push(((px(left + pad), px(y)), line, body_scale, SUBTITLE_TEXT));
            y += row(body_scale);
        }
        let bar = fraction.map(|fraction| {
            y += pad * 0.5;
            let bar = (left + pad, y, left + width - pad, y + bar_height);
            y += bar_height;
            (bar, fraction)
        });
        y += pad * 0.75;
        let inner = width - 2.0 * pad;
        let count = buttons.len() as f64;
        let buttons = buttons
            .into_iter()
            .enumerate()
            .map(|(at, (label, choice))| {
                let at = at as f64;
                let bounds = if side_by_side {
                    let each = (inner - gap) / count;
                    let x = left + pad + at * (each + gap);
                    (x, y, x + each, y + button_height)
                } else {
                    let row_top = y + at * (button_height + gap);
                    (
                        left + pad,
                        row_top,
                        left + pad + inner,
                        row_top + button_height,
                    )
                };
                (bounds, label, choice)
            })
            .collect();
        Some(Dialog {
            bounds,
            rows,
            bar,
            buttons,
        })
    }

    /// The middle of the dialog's button called `label`.
    #[cfg(test)]
    pub(crate) fn button_center(&self, label: &str) -> Option<(f64, f64)> {
        let dialog = self.dialog()?;
        let (b, ..) = dialog.buttons.into_iter().find(|(_, l, _)| *l == label)?;
        Some(((b.0 + b.2) / 2.0, (b.1 + b.3) / 2.0))
    }

    /// The card the finger is on, while it has not started sliding.
    fn pressed(&self) -> Option<usize> {
        let finger = self.finger.filter(|finger| !finger.dragging)?;
        self.layout.card_at(
            finger.start.0,
            finger.start.1,
            finger.start_scroll,
            self.item_count(),
        )
    }

    /// Draws the screen into the `width` x `height` pixels of `pixels`
    /// (drawing nothing if they are too few).
    pub fn draw(&self, pixels: &mut [u32], width: u32, height: u32) {
        let Some(mut canvas) = Canvas::new(pixels, width, height) else {
            return;
        };
        let layout = &self.layout;
        canvas.fill_rect(
            (0, 0, px(f64::from(width)), px(f64::from(height))),
            BACKDROP,
        );
        if self.screen == Screen::Library && self.games.is_empty() {
            self.draw_empty(&mut canvas);
        } else {
            let pressed = self.pressed();
            for index in 0..self.item_count() {
                let bounds = layout.card_bounds(index, self.scroll);
                if bounds.3 > layout.header_height && bounds.1 < layout.height {
                    let pressed = pressed == Some(index);
                    match self.screen {
                        Screen::Library => self.draw_card(&mut canvas, index, bounds, pressed),
                        Screen::Settings => self.draw_row(&mut canvas, index, bounds, pressed),
                    }
                }
            }
            self.draw_scrollbar(&mut canvas);
        }
        match self.screen {
            Screen::Library => self.draw_header(&mut canvas),
            Screen::Settings => self.draw_settings_header(&mut canvas),
        }
        self.draw_message(&mut canvas);
        if let Some(dialog) = self.dialog() {
            self.draw_dialog(&mut canvas, &dialog);
        }
    }

    /// The header's band and its rule.
    fn draw_header_band(&self, canvas: &mut Canvas) {
        let layout = &self.layout;
        let bottom = px(layout.header_height);
        canvas.fill_rect((0, 0, px(layout.width), bottom), HEADER_FILL);
        canvas.fill_rect((0, bottom - 2, px(layout.width), bottom), HEADER_RULE);
    }

    /// A header button: a filled box with `label` in it.
    fn draw_button(&self, canvas: &mut Canvas, bounds: Bounds, label: &str) {
        let layout = &self.layout;
        let edges = (px(bounds.0), px(bounds.1), px(bounds.2), px(bounds.3));
        canvas.fill_rect(edges, BUTTON_FILL);
        canvas.stroke_rect(edges, HEADER_RULE);
        let cell = 8 * layout.title_scale;
        canvas.text(
            (px(bounds.0 + layout.margin), (edges.1 + edges.3 - cell) / 2),
            label,
            layout.title_scale,
            edges.2,
            TITLE_TEXT,
        );
    }

    fn draw_header(&self, canvas: &mut Canvas) {
        let layout = &self.layout;
        let (margin, bottom) = (px(layout.margin), px(layout.header_height));
        self.draw_header_band(canvas);
        let heading_scale = layout.heading_scale();
        let heading_height = 8 * heading_scale;
        let count_height = 8 * layout.subtitle_scale;
        let top = (bottom - heading_height - count_height - layout.subtitle_scale * 2) / 2;
        let settings = layout.settings_button();
        let right = px(settings.0 - layout.margin);
        canvas.text((margin, top), HEADING, heading_scale, right, TITLE_TEXT);
        canvas.text(
            (margin, top + heading_height + layout.subtitle_scale * 2),
            &game_count(self.games.len()),
            layout.subtitle_scale,
            right,
            SUBTITLE_TEXT,
        );
        self.draw_button(canvas, settings, SETTINGS_LABEL);
        self.draw_button(canvas, layout.add_button(), ADD_LABEL);
    }

    /// The header of the settings screen: Back at the left, then the heading.
    fn draw_settings_header(&self, canvas: &mut Canvas) {
        let layout = &self.layout;
        self.draw_header_band(canvas);
        let back = layout.back_button();
        self.draw_button(canvas, back, BACK_LABEL);
        let scale = layout.settings_heading_scale();
        let top = (px(layout.header_height) - 8 * scale) / 2;
        canvas.text(
            (px(back.2 + layout.margin), top),
            SETTINGS_LABEL,
            scale,
            px(layout.width - layout.margin),
            TITLE_TEXT,
        );
    }

    /// A settings row: a card with the setting's name over its value.
    fn draw_row(&self, canvas: &mut Canvas, index: usize, bounds: Bounds, pressed: bool) {
        let layout = &self.layout;
        let Some(row) = self.rows.get(index) else {
            return;
        };
        let edges = (px(bounds.0), px(bounds.1), px(bounds.2), px(bounds.3));
        canvas.fill_rect(edges, if pressed { CARD_PRESSED } else { CARD_FILL });
        canvas.stroke_rect(edges, CARD_BORDER);
        let pad = px(layout.card_height * 0.25);
        let right = edges.2 - pad;
        let label_height = 8 * layout.title_scale;
        let value_height = 8 * layout.subtitle_scale;
        let spacing = layout.subtitle_scale * 2;
        let top = edges.1 + (edges.3 - edges.1 - label_height - spacing - value_height) / 2;
        canvas.text(
            (edges.0 + pad, top),
            row.label,
            layout.title_scale,
            right,
            TITLE_TEXT,
        );
        canvas.text(
            (edges.0 + pad, top + label_height + spacing),
            &row.value,
            layout.subtitle_scale,
            right,
            SUBTITLE_TEXT,
        );
    }

    fn draw_card(&self, canvas: &mut Canvas, index: usize, bounds: Bounds, pressed: bool) {
        let layout = &self.layout;
        let Some(game) = self.games.get(index) else {
            return;
        };
        let edges = (px(bounds.0), px(bounds.1), px(bounds.2), px(bounds.3));
        canvas.fill_rect(edges, if pressed { CARD_PRESSED } else { CARD_FILL });
        canvas.stroke_rect(edges, CARD_BORDER);

        let icon_edge = px(f64::from(ICON_EDGE) * f64::from(layout.icon_scale));
        let pad = px(layout.card_height * 0.14);
        let icon_at = (edges.0 + pad, edges.1 + (edges.3 - edges.1 - icon_edge) / 2);
        match self.icons.get(index).and_then(Option::as_ref) {
            Some(texture) => draw_texture(canvas, icon_at, icon_edge, texture),
            None => draw_placeholder(canvas, icon_at, icon_edge, game),
        }

        let text_x = icon_at.0 + icon_edge + pad;
        let right = edges.2 - pad;
        let title_height = 8 * layout.title_scale;
        let source_height = 8 * layout.subtitle_scale;
        let spacing = layout.subtitle_scale * 2;
        let top = edges.1 + (edges.3 - edges.1 - title_height - spacing - source_height) / 2;
        canvas.text(
            (text_x, top),
            &game.title,
            layout.title_scale,
            right,
            TITLE_TEXT,
        );
        canvas.text(
            (text_x, top + title_height + spacing),
            &game.source_path.display().to_string(),
            layout.subtitle_scale,
            right,
            SUBTITLE_TEXT,
        );
    }

    /// The instruction card shown when there is no game: its bounds, the lines of the text and
    /// their scale.
    fn empty_card(&self) -> (Bounds, Vec<String>, i32) {
        let layout = &self.layout;
        let scale = layout.title_scale;
        let cell = 8 * scale;
        // A small screen can leave no room: keep margin and padding positive
        // and the card wider than its padding.
        let pad = px(layout.card_height * 0.25).max(1);
        let left = px(layout.margin).max(0);
        let right = px(layout.width - layout.margin).max(left + 2 * pad + cell);
        let columns = usize::try_from(((right - left - 2 * pad) / cell).max(1)).unwrap_or(1);
        let lines = wrap(EMPTY_MESSAGE, columns);
        let lines_height = i32::try_from(lines.len()).unwrap_or(0) * (cell + scale * 2);
        let top = px(layout.header_height + layout.gap);
        let edges = (
            f64::from(left),
            f64::from(top),
            f64::from(right),
            f64::from(top + lines_height + 2 * pad),
        );
        (edges, lines, scale)
    }

    fn draw_empty(&self, canvas: &mut Canvas) {
        let layout = &self.layout;
        let (card, lines, scale) = self.empty_card();
        let cell = 8 * scale;
        let pad = px(layout.card_height * 0.25).max(1);
        let edges = (px(card.0), px(card.1), px(card.2), px(card.3));
        canvas.fill_rect(edges, CARD_FILL);
        canvas.stroke_rect(edges, CARD_BORDER);
        for (row, line) in (0i32..).zip(&lines) {
            canvas.text(
                (edges.0 + pad, edges.1 + pad + row * (cell + scale * 2)),
                line,
                scale,
                edges.2 - pad,
                TITLE_TEXT,
            );
        }
    }

    /// A thin bar at the right edge showing where the list is scrolled to.
    fn draw_scrollbar(&self, canvas: &mut Canvas) {
        let layout = &self.layout;
        let limit = layout.max_scroll(self.item_count());
        if limit <= 0.0 {
            return;
        }
        let track = layout.viewport_height();
        let content = layout.content_height(self.item_count());
        let length = (track * track / content).max(layout.gap * 2.0);
        let top = layout.header_height + (track - length) * (self.scroll / limit);
        let x = px(layout.width) - px(layout.margin * 0.4).max(3);
        canvas.fill_rect(
            (
                x,
                px(top),
                x + px(layout.margin * 0.2).max(2),
                px(top + length),
            ),
            SCROLLBAR,
        );
    }

    fn draw_dialog(&self, canvas: &mut Canvas, dialog: &Dialog) {
        let layout = &self.layout;
        canvas.fill_rect((0, 0, px(layout.width), px(layout.height)), DIM);
        let edges = |b: Bounds| (px(b.0), px(b.1), px(b.2), px(b.3));
        canvas.fill_rect(edges(dialog.bounds), CARD_FILL);
        canvas.stroke_rect(edges(dialog.bounds), HEADER_RULE);
        let right = px(dialog.bounds.2 - layout.card_height * 0.25);
        for ((x, y), text, scale, color) in &dialog.rows {
            canvas.text((*x, *y), text, *scale, right, *color);
        }
        if let Some((bar, fraction)) = dialog.bar {
            canvas.fill_rect(edges(bar), BAR_TRACK);
            canvas.stroke_rect(edges(bar), CARD_BORDER);
            let filled = bar.0 + (bar.2 - bar.0) * fraction.clamp(0.0, 1.0);
            canvas.fill_rect(edges((bar.0, bar.1, filled, bar.3)), BAR_FILL);
        }
        let cell = 8 * layout.title_scale;
        for &(bounds, label, choice) in &dialog.buttons {
            let fill = if choice == Choice::Remove {
                BUTTON_DANGER
            } else {
                BUTTON_FILL
            };
            let (x0, y0, x1, y1) = edges(bounds);
            canvas.fill_rect((x0, y0, x1, y1), fill);
            canvas.stroke_rect((x0, y0, x1, y1), CARD_BORDER);
            let used = cell * i32::try_from(label.chars().count()).unwrap_or(0);
            canvas.text(
                (x0 + ((x1 - x0 - used) / 2).max(0), (y0 + y1 - cell) / 2),
                label,
                layout.title_scale,
                x1,
                TITLE_TEXT,
            );
        }
    }

    /// The bar at the bottom that shows the message: its bounds, the message wrapped to the width
    /// and the scale of its text.
    fn message_lines(&self) -> Option<(Bounds, Vec<String>, i32)> {
        let message = self.message.as_deref()?;
        let layout = &self.layout;
        let scale = layout.subtitle_scale;
        let cell = f64::from(8 * scale);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let columns = ((layout.width - 2.0 * layout.margin) / cell)
            .floor()
            .max(1.0) as usize;
        let lines = wrap(message, columns);
        #[allow(clippy::cast_precision_loss)]
        let text_height =
            lines.len().max(1) as f64 * (cell + f64::from(scale * 2)) - f64::from(scale * 2);
        let height = text_height + layout.gap * 2.0;
        let bar = (0.0, layout.height - height, layout.width, layout.height);
        Some((bar, lines, scale))
    }

    fn draw_message(&self, canvas: &mut Canvas) {
        let Some((bar, lines, scale)) = self.message_lines() else {
            return;
        };
        let layout = &self.layout;
        let fill = if self.notice { NOTICE_FILL } else { ERROR_FILL };
        canvas.fill_rect((px(bar.0), px(bar.1), px(bar.2), px(bar.3)), fill);
        for (row, line) in (0i32..).zip(&lines) {
            canvas.text(
                (
                    px(layout.margin),
                    px(bar.1 + layout.gap) + row * (8 * scale + scale * 2),
                ),
                line,
                scale,
                px(layout.width - layout.margin),
                TITLE_TEXT,
            );
        }
    }
}

/// "12 of 340 files, 54 of 800 MB"; what the first moments say before the files are counted.
fn progress_text(progress: &Progress) -> String {
    if progress.files_total == 0 {
        return "Reading the game's files...".to_owned();
    }
    format!(
        "{} of {} files, {} of {} MB",
        progress.files_done,
        progress.files_total,
        progress.bytes_done / 1_000_000,
        progress.bytes_total.div_ceil(1_000_000),
    )
}

/// How far the copy is, from 0 to 1: by bytes, else by files.
#[allow(clippy::cast_precision_loss)]
fn progress_fraction(progress: &Progress) -> f64 {
    if progress.bytes_total > 0 {
        progress.bytes_done as f64 / progress.bytes_total as f64
    } else if progress.files_total > 0 {
        progress.files_done as f64 / progress.files_total as f64
    } else {
        0.0
    }
}

/// "3 games installed".
fn game_count(count: usize) -> String {
    match count {
        0 => "No games installed".to_owned(),
        1 => "1 game installed".to_owned(),
        count => format!("{count} games installed"),
    }
}

/// `text` broken into lines of at most `columns` characters, at spaces where
/// it can be and inside a word where it must be.
pub fn wrap(text: &str, columns: usize) -> Vec<String> {
    let columns = columns.max(1);
    let mut lines: Vec<String> = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        let mut word: Vec<char> = word.chars().collect();
        loop {
            let used = line.chars().count();
            let separator = usize::from(used > 0);
            if used + separator + word.len() <= columns {
                if separator == 1 {
                    line.push(' ');
                }
                line.extend(&word);
                break;
            }
            if used > 0 {
                lines.push(std::mem::take(&mut line));
            } else {
                line.extend(word.drain(..columns));
                lines.push(std::mem::take(&mut line));
            }
        }
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

/// `texture` scaled to `edge` x `edge` pixels (nearest neighbour) at `(x, y)`.
fn draw_texture(canvas: &mut Canvas, (x, y): (i32, i32), edge: i32, texture: &Texture) {
    let Ok(edge_px) = u32::try_from(edge) else {
        return;
    };
    for ty in 0..edge_px {
        for tx in 0..edge_px {
            let color = texture.get_pixel(
                tx * texture.width / edge_px.max(1),
                ty * texture.height / edge_px.max(1),
            );
            if color.a > 0 {
                let at = (
                    x + i32::try_from(tx).unwrap_or(0),
                    y + i32::try_from(ty).unwrap_or(0),
                );
                canvas.blend(at.0, at.1, [color.r, color.g, color.b, color.a]);
            }
        }
    }
}

/// The icon of a game that ships none: a square tinted by its slug with the
/// first letter of its title.
fn draw_placeholder(canvas: &mut Canvas, (x, y): (i32, i32), edge: i32, game: &GameDescriptor) {
    let hash = game.slug.bytes().fold(7u32, |hash, byte| {
        hash.wrapping_mul(31).wrapping_add(u32::from(byte))
    });
    let [r, g, b, _] = hash.to_le_bytes();
    let tint = [r / 2 + 40, g / 2 + 40, b / 2 + 40, 255];
    canvas.fill_rect((x, y, x + edge, y + edge), tint);
    let initial = game
        .title
        .chars()
        .next()
        .map_or('W', |c| c.to_ascii_uppercase());
    canvas.glyph(
        x + edge / 2,
        y + edge / 2,
        initial,
        (edge / 16).max(1),
        [255, 255, 255, 230],
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hud::blend_pixel;
    use pretty_assertions::assert_eq;
    use std::path::PathBuf;

    const W: u32 = 2400;
    const H: u32 = 1080;

    fn game(title: &str, slug: &str) -> GameDescriptor {
        GameDescriptor {
            title: title.to_owned(),
            slug: slug.to_owned(),
            icon: None,
            source_path: PathBuf::from(format!("/sdcard/EasyWolf/Games/{slug}")),
            is_archive: false,
        }
    }

    fn games(count: usize) -> Vec<GameDescriptor> {
        (0..count)
            .map(|index| game(&format!("Game {index}"), &format!("game-{index}")))
            .collect()
    }

    fn scene(count: usize) -> LauncherScene {
        LauncherScene::new(games(count), W, H)
    }

    fn center(bounds: Bounds) -> (f64, f64) {
        ((bounds.0 + bounds.2) / 2.0, (bounds.1 + bounds.3) / 2.0)
    }

    fn tap(scene: &mut LauncherScene, (x, y): (f64, f64)) -> Option<usize> {
        scene.on_touch(1, TouchPhase::Started, x, y);
        scene.on_touch(1, TouchPhase::Ended, x, y)
    }

    #[test]
    fn the_empty_library_message_draws_on_a_tiny_screen() {
        for (w, h) in [(1, 1), (16, 16), (40, 30), (120, 60)] {
            let scene = LauncherScene::new(Vec::new(), w, h);
            let mut pixels = vec![0; (w * h) as usize];
            scene.draw(&mut pixels, w, h);
        }
    }

    #[test]
    fn cards_are_thumb_sized_on_every_screen() {
        for (w, h) in [
            (480, 320),
            (800, 480),
            (1080, 2400),
            (2400, 1080),
            (3000, 2000),
        ] {
            let layout = LauncherLayout::new(w, h);
            assert!(layout.card_height >= MIN_CARD_HEIGHT, "{w}x{h}");
            assert!(layout.card_height <= 144.0, "{w}x{h}");
            // The icon fits its card with room around it.
            assert!(f64::from(ICON_EDGE) * f64::from(layout.icon_scale) < layout.card_height);
        }
        assert_eq!(LauncherLayout::new(480, 320).card_height, MIN_CARD_HEIGHT);
        let tall = LauncherLayout::new(W, H);
        assert!(
            (tall.card_height - 140.4).abs() < 0.01,
            "{}",
            tall.card_height
        );
        assert_eq!(
            (tall.title_scale, tall.subtitle_scale, tall.icon_scale),
            (4, 2, 2)
        );
    }

    #[test]
    fn cards_stack_below_the_header_and_scroll_with_the_list() {
        let layout = LauncherLayout::new(W, H);
        let first = layout.card_bounds(0, 0.0);
        assert_eq!(first.1, layout.header_height + layout.gap);
        let second = layout.card_bounds(1, 0.0);
        assert!((second.1 - (first.3 + layout.gap)).abs() < 1e-9);
        assert!((layout.card_bounds(1, 50.0).1 - (second.1 - 50.0)).abs() < 1e-9);
        assert_eq!(
            (first.0, first.2),
            (layout.margin, f64::from(W) - layout.margin)
        );
    }

    #[test]
    fn the_list_scrolls_only_when_the_cards_overflow() {
        let layout = LauncherLayout::new(W, H);
        assert_eq!(layout.max_scroll(0), 0.0);
        assert_eq!(layout.max_scroll(3), 0.0);
        let many = layout.max_scroll(20);
        assert!(many > 0.0);
        assert!((layout.content_height(20) - layout.viewport_height() - many).abs() < 1e-9);
    }

    #[test]
    fn a_point_picks_the_card_it_is_on() {
        let layout = LauncherLayout::new(W, H);
        for index in [0, 1, 4] {
            let at = center(layout.card_bounds(index, 0.0));
            assert_eq!(layout.card_at(at.0, at.1, 0.0, 5), Some(index));
        }
        // Scrolled, the same point is another card.
        let at = center(layout.card_bounds(2, 0.0));
        let pitch = layout.card_height + layout.gap;
        assert_eq!(layout.card_at(at.0, at.1, pitch, 5), Some(3));
        // Not a card: the header, a gap, a margin, past the last card.
        let first = layout.card_bounds(0, 0.0);
        assert_eq!(
            layout.card_at(at.0, layout.header_height - 1.0, 0.0, 5),
            None
        );
        assert_eq!(
            layout.card_at(at.0, first.3 + layout.gap / 2.0, 0.0, 5),
            None
        );
        assert_eq!(
            layout.card_at(layout.margin - 1.0, first.1 + 5.0, 0.0, 5),
            None
        );
        assert_eq!(
            layout.card_at(at.0, center(layout.card_bounds(5, 0.0)).1, 0.0, 5),
            None
        );
        // The header covers cards scrolled under it.
        assert_eq!(
            layout.card_at(at.0, layout.header_height - 1.0, 400.0, 20),
            None
        );
    }

    #[test]
    fn a_tap_picks_a_game_and_a_slide_does_not() {
        let mut scene = scene(10);
        let layout = *scene.layout();
        let second = center(layout.card_bounds(1, 0.0));
        assert_eq!(tap(&mut scene, second), Some(1));

        // A slide scrolls and lifts without picking anything.
        scene.on_touch(1, TouchPhase::Started, second.0, second.1);
        scene.on_touch(1, TouchPhase::Moved, second.0, second.1 - 300.0);
        assert_eq!(scene.scroll(), 300.0);
        assert_eq!(
            scene.on_touch(1, TouchPhase::Ended, second.0, second.1 - 300.0),
            None
        );

        // A tap on the scrolled list picks the card now under the finger.
        let under = center(layout.card_bounds(4, 300.0));
        assert_eq!(tap(&mut scene, under), Some(4));
    }

    #[test]
    fn a_wobbling_finger_still_taps() {
        let mut scene = scene(3);
        let card = center(scene.layout().card_bounds(0, 0.0));
        scene.on_touch(1, TouchPhase::Started, card.0, card.1);
        scene.on_touch(1, TouchPhase::Moved, card.0 + 3.0, card.1 + 4.0);
        assert_eq!(scene.scroll(), 0.0);
        assert_eq!(
            scene.on_touch(1, TouchPhase::Ended, card.0 + 3.0, card.1 + 4.0),
            Some(0)
        );
    }

    #[test]
    fn scrolling_stops_at_the_ends_of_the_list() {
        let mut scene = scene(10);
        let limit = scene.layout().max_scroll(10);
        scene.on_touch(1, TouchPhase::Started, 500.0, 600.0);
        scene.on_touch(1, TouchPhase::Moved, 500.0, 600.0 - 9000.0);
        assert_eq!(scene.scroll(), limit);
        scene.on_touch(1, TouchPhase::Moved, 500.0, 600.0 + 9000.0);
        assert_eq!(scene.scroll(), 0.0);
        scene.on_touch(1, TouchPhase::Ended, 500.0, 600.0);
        // A list that fits does not move.
        let mut short = LauncherScene::new(games(2), W, H);
        short.on_touch(1, TouchPhase::Started, 500.0, 600.0);
        short.on_touch(1, TouchPhase::Moved, 500.0, 100.0);
        assert_eq!(short.scroll(), 0.0);
    }

    #[test]
    fn only_the_first_finger_counts_and_a_cancel_picks_nothing() {
        let mut scene = scene(3);
        let layout = *scene.layout();
        let (a, b) = (
            center(layout.card_bounds(0, 0.0)),
            center(layout.card_bounds(1, 0.0)),
        );
        scene.on_touch(1, TouchPhase::Started, a.0, a.1);
        scene.on_touch(2, TouchPhase::Started, b.0, b.1);
        assert_eq!(scene.on_touch(2, TouchPhase::Ended, b.0, b.1), None);
        assert_eq!(scene.on_touch(1, TouchPhase::Ended, a.0, a.1), Some(0));
        scene.on_touch(3, TouchPhase::Started, a.0, a.1);
        scene.on_touch(3, TouchPhase::Cancelled, a.0, a.1);
        assert_eq!(scene.on_touch(3, TouchPhase::Ended, a.0, a.1), None);
    }

    #[test]
    fn a_resize_keeps_the_scroll_inside_the_list() {
        let mut scene = scene(10);
        scene.on_touch(1, TouchPhase::Started, 500.0, 900.0);
        scene.on_touch(1, TouchPhase::Moved, 500.0, 0.0);
        scene.on_touch(1, TouchPhase::Ended, 500.0, 0.0);
        assert!(scene.scroll() > 0.0);
        scene.resize(H, W);
        assert!(scene.scroll() <= scene.layout().max_scroll(10));
        assert_eq!(scene.layout().width, f64::from(H));
    }

    #[test]
    fn a_resize_to_the_same_size_keeps_the_finger_the_scroll_and_the_dialog() {
        let mut scene = scene(10);
        scene.on_touch(1, TouchPhase::Started, 500.0, 900.0);
        scene.on_touch(1, TouchPhase::Moved, 500.0, 0.0);
        let scroll = scene.scroll();
        assert!(scroll > 0.0);
        scene.resize(W, H);
        scene.on_touch(1, TouchPhase::Ended, 500.0, 0.0);
        assert_eq!(scene.scroll(), scroll);

        let add = scene.layout().add_button();
        scene.on_touch(1, TouchPhase::Started, center(add).0, center(add).1);
        scene.resize(W, H);
        scene.on_touch(1, TouchPhase::Ended, center(add).0, center(add).1);
        assert!(
            scene.has_dialog(),
            "the tap straddling a resize still opens the menu"
        );
        scene.resize(W, H);
        assert!(scene.has_dialog());
    }

    #[test]
    fn a_resize_to_another_size_lets_go_of_the_finger() {
        let mut scene = scene(10);
        let add = scene.layout().add_button();
        scene.on_touch(1, TouchPhase::Started, center(add).0, center(add).1);
        scene.resize(H, W);
        scene.on_touch(1, TouchPhase::Ended, center(add).0, center(add).1);
        assert!(!scene.has_dialog());
    }

    #[test]
    fn text_wraps_at_spaces_and_inside_long_words() {
        assert_eq!(wrap("one two three", 7), ["one two", "three"]);
        assert_eq!(wrap("one two three", 100), ["one two three"]);
        assert_eq!(wrap("abcdefghij", 4), ["abcd", "efgh", "ij"]);
        assert_eq!(wrap("ab abcdefgh", 4), ["ab", "abcd", "efgh"]);
        assert_eq!(wrap("", 4), Vec::<String>::new());
        assert_eq!(wrap("a b", 0), ["a", "b"]);
        let lines = wrap(EMPTY_MESSAGE, 40);
        assert!(lines.iter().all(|line| line.chars().count() <= 40));
        assert_eq!(lines.join(" "), EMPTY_MESSAGE);
    }

    #[test]
    fn the_count_reads_naturally() {
        assert_eq!(game_count(0), "No games installed");
        assert_eq!(game_count(1), "1 game installed");
        assert_eq!(game_count(3), "3 games installed");
    }

    fn drawn(scene: &LauncherScene) -> Vec<u32> {
        let mut pixels = vec![0u32; (W * H) as usize];
        scene.draw(&mut pixels, W, H);
        pixels
    }

    fn at(pixels: &[u32], x: i32, y: i32) -> u32 {
        pixels[usize::try_from(y).unwrap() * W as usize + usize::try_from(x).unwrap()]
    }

    fn rgb([r, g, b, _]: [u8; 4]) -> u32 {
        blend_pixel(0, [r, g, b, 255])
    }

    #[test]
    fn the_screen_draws_a_header_and_cards() {
        let scene = scene(3);
        let layout = *scene.layout();
        let pixels = drawn(&scene);
        // The header is its own color, the list's backdrop shows between cards.
        assert_eq!(at(&pixels, 5, 5), rgb(HEADER_FILL));
        let card = scene.layout().card_bounds(0, 0.0);
        assert_eq!(at(&pixels, px(card.0) + 2, px(card.1) + 2), rgb(CARD_FILL));
        assert_eq!(
            at(&pixels, px(card.0) + 20, px(card.3 + layout.gap / 2.0)),
            rgb(BACKDROP)
        );
        let below = scene.layout().card_bounds(3, 0.0);
        assert_eq!(
            at(&pixels, px(below.0) + 20, px(below.1) + 20),
            rgb(BACKDROP)
        );
        // The heading's text is drawn in the header.
        let lit = (0..px(layout.header_height))
            .flat_map(|y| (0..px(layout.width / 2.0)).map(move |x| (x, y)))
            .filter(|&(x, y)| at(&pixels, x, y) == rgb(TITLE_TEXT))
            .count();
        assert!(lit > 100, "{lit} heading pixels");
    }

    #[test]
    fn a_pressed_card_lights_up() {
        let mut scene = scene(3);
        let card = scene.layout().card_bounds(1, 0.0);
        let probe = (px(card.0) + 2, px(card.1) + 2);
        assert_eq!(at(&drawn(&scene), probe.0, probe.1), rgb(CARD_FILL));
        let finger = center(card);
        scene.on_touch(1, TouchPhase::Started, finger.0, finger.1);
        assert_eq!(at(&drawn(&scene), probe.0, probe.1), rgb(CARD_PRESSED));
        // Sliding away from the card lets it go dark again.
        scene.on_touch(1, TouchPhase::Moved, finger.0, finger.1 - 200.0);
        assert_eq!(at(&drawn(&scene), probe.0, probe.1), rgb(CARD_FILL));
    }

    #[test]
    fn the_header_stays_over_cards_scrolled_beneath_it() {
        let mut scene = scene(20);
        scene.on_touch(1, TouchPhase::Started, 500.0, 900.0);
        scene.on_touch(1, TouchPhase::Moved, 500.0, 900.0 - 500.0);
        let pixels = drawn(&scene);
        for y in [5, 40, px(scene.layout().header_height) - 4] {
            assert_eq!(
                at(&pixels, px(scene.layout().margin) + 3, y),
                rgb(HEADER_FILL),
                "y {y}"
            );
        }
    }

    #[test]
    fn no_games_shows_the_instructions() {
        let scene = LauncherScene::new(Vec::new(), W, H);
        let layout = *scene.layout();
        let pixels = drawn(&scene);
        let top = px(layout.header_height + layout.gap);
        assert_eq!(at(&pixels, px(layout.margin) + 2, top + 2), rgb(CARD_FILL));
        let lit = (top..top + 400)
            .flat_map(|y| (0..W as i32).map(move |x| (x, y)))
            .filter(|&(x, y)| at(&pixels, x, y) == rgb(TITLE_TEXT))
            .count();
        assert!(lit > 200, "{lit} text pixels");
        assert_eq!(
            tap(
                &mut { LauncherScene::new(Vec::new(), W, H) },
                (500.0, 400.0)
            ),
            None
        );
    }

    #[test]
    fn an_icon_is_drawn_and_a_game_without_one_gets_a_placeholder() {
        let mut with_icon = game("Iconic", "iconic");
        let mut png = Vec::new();
        image::RgbaImage::from_pixel(4, 4, image::Rgba([200, 20, 30, 255]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        with_icon.icon = Some(png);
        let scene = LauncherScene::new(vec![with_icon, game("Plain", "plain")], W, H);
        let layout = *scene.layout();
        let pixels = drawn(&scene);
        let icon_edge = 32 * layout.icon_scale;
        for (index, drawn_icon) in [(0usize, true), (1, false)] {
            let card = layout.card_bounds(index, 0.0);
            let pad = px(layout.card_height * 0.14);
            let x = px(card.0) + pad + 3;
            let y = px(card.1) + (px(layout.card_height) - icon_edge) / 2 + 3;
            let pixel = at(&pixels, x, y);
            if drawn_icon {
                assert_eq!(pixel, rgb([200, 20, 30, 255]));
            } else {
                assert_ne!(pixel, rgb(CARD_FILL));
            }
        }
    }

    #[test]
    fn a_message_is_shown_at_the_bottom() {
        let mut scene = scene(2);
        assert!(scene.take_dirty());
        assert!(!scene.take_dirty());
        let probe = (px(scene.layout().margin) - 3, H as i32 - 3);
        assert_eq!(at(&drawn(&scene), probe.0, probe.1), rgb(BACKDROP));
        scene.set_message(Some("cannot read game".to_owned()));
        assert!(scene.take_dirty());
        assert_eq!(at(&drawn(&scene), probe.0, probe.1), rgb(ERROR_FILL));
    }

    #[test]
    fn a_buffer_too_short_is_left_alone() {
        let scene = scene(2);
        let mut short = vec![7u32; 100];
        scene.draw(&mut short, W, H);
        assert_eq!(short, vec![7u32; 100]);
    }

    // --- the Add game button, the dialogs and the long press ---------------------------------

    fn tap_bounds(scene: &mut LauncherScene, bounds: Bounds) -> Option<usize> {
        tap(scene, center(bounds))
    }

    fn tap_add(scene: &mut LauncherScene) -> Option<usize> {
        let add = scene.layout().add_button();
        tap_bounds(scene, add)
    }

    fn tap_button(scene: &mut LauncherScene, label: &str) -> Option<usize> {
        let bounds = button(scene, label);
        tap_bounds(scene, bounds)
    }

    fn button(scene: &LauncherScene, label: &str) -> Bounds {
        scene
            .dialog()
            .and_then(|dialog| dialog.buttons.into_iter().find(|(_, l, _)| *l == label))
            .map(|(bounds, ..)| bounds)
            .unwrap_or_else(|| panic!("no {label} button"))
    }

    #[test]
    fn the_add_button_is_in_the_header_even_with_no_game() {
        for count in [0, 3] {
            let mut scene = scene(count);
            let add = scene.layout().add_button();
            assert!(add.1 >= 0.0 && add.3 <= scene.layout().header_height);
            assert!(add.2 <= f64::from(W) - scene.layout().margin + 0.001);
            assert!(!scene.has_dialog());
            assert_eq!(tap_add(&mut scene), None);
            assert!(scene.has_dialog(), "{count} games");
            assert_eq!(
                scene.take_event(),
                None,
                "opening the menu asks for nothing"
            );
        }
    }

    #[test]
    fn the_add_button_is_on_screen_on_a_small_phone() {
        let layout = LauncherLayout::new(480, 320);
        let add = layout.add_button();
        assert!(add.0 > 0.0 && add.2 <= 480.0);
    }

    #[test]
    fn the_menu_offers_a_folder_a_zip_or_data_wolf_and_cancel() {
        let mut scene = scene(2);
        tap_add(&mut scene);
        let labels: Vec<&str> = scene
            .dialog()
            .unwrap()
            .buttons
            .iter()
            .map(|(_, label, _)| *label)
            .collect();
        assert_eq!(labels, ["Game folder", "Zip or Data.wolf file", "Cancel"]);
        // Every button is on screen and none overlaps another.
        let buttons = scene.dialog().unwrap().buttons;
        for (bounds, ..) in &buttons {
            assert!(bounds.0 >= 0.0 && bounds.2 <= f64::from(W));
            assert!(bounds.1 >= 0.0 && bounds.3 <= f64::from(H));
        }
        assert!(buttons.windows(2).all(|pair| pair[0].0.3 <= pair[1].0.1));
    }

    #[test]
    fn choosing_a_folder_or_a_file_closes_the_menu_and_asks_for_the_picker() {
        for (label, event) in [
            ("Game folder", LauncherEvent::PickFolder),
            ("Zip or Data.wolf file", LauncherEvent::PickFile),
        ] {
            let mut scene = scene(1);
            tap_add(&mut scene);
            tap_button(&mut scene, label);
            assert_eq!(scene.take_event(), Some(event));
            assert_eq!(scene.take_event(), None);
            assert!(!scene.has_dialog());
        }
    }

    #[test]
    fn cancel_or_a_tap_outside_or_back_closes_the_menu_without_a_choice() {
        let mut scene = scene(1);
        tap_add(&mut scene);
        tap_button(&mut scene, "Cancel");
        assert!(!scene.has_dialog());

        tap_add(&mut scene);
        tap(&mut scene, (5.0, f64::from(H) - 5.0));
        assert!(!scene.has_dialog());

        tap_add(&mut scene);
        assert!(scene.back());
        assert!(!scene.has_dialog());
        assert!(!scene.back(), "Back on the bare list is left to the app");
        assert_eq!(scene.take_event(), None);
    }

    #[test]
    fn a_dialog_takes_the_touches_the_list_would_have() {
        let mut scene = scene(10);
        let card = center(scene.layout().card_bounds(1, 0.0));
        tap_add(&mut scene);
        // A slide under the dialog does not scroll the list.
        scene.on_touch(1, TouchPhase::Started, card.0, card.1);
        scene.on_touch(1, TouchPhase::Moved, card.0, card.1 - 300.0);
        assert_eq!(scene.scroll(), 0.0);
        scene.on_touch(1, TouchPhase::Ended, card.0, card.1 - 300.0);
    }

    #[test]
    fn the_import_dialog_names_the_game_and_shows_the_counts() {
        let mut scene = scene(1);
        scene.show_import("My Game");
        assert!(scene.is_importing());
        let rows = |scene: &LauncherScene| -> String {
            scene
                .dialog()
                .unwrap()
                .rows
                .iter()
                .map(|(_, text, ..)| text.clone())
                .collect::<Vec<_>>()
                .join(" | ")
        };
        assert!(rows(&scene).contains("Adding My Game"), "{}", rows(&scene));
        assert!(rows(&scene).contains("Reading"));
        scene.set_import_progress(Progress {
            files_done: 12,
            files_total: 340,
            bytes_done: 54_000_000,
            bytes_total: 800_000_000,
        });
        assert!(
            rows(&scene).contains("12 of 340 files, 54 of 800 MB"),
            "{}",
            rows(&scene)
        );
        let (_, fraction) = scene.dialog().unwrap().bar.unwrap();
        assert!((fraction - 0.0675).abs() < 1e-9);
        scene.end_import();
        assert!(!scene.has_dialog());
    }

    #[test]
    fn the_progress_bar_is_drawn_in_proportion() {
        let mut scene = scene(1);
        scene.show_import("My Game");
        scene.set_import_progress(Progress {
            files_done: 1,
            files_total: 2,
            bytes_done: 50,
            bytes_total: 100,
        });
        let (bar, _) = scene.dialog().unwrap().bar.unwrap();
        let pixels = drawn(&scene);
        let y = px((bar.1 + bar.3) / 2.0);
        assert_eq!(at(&pixels, px(bar.0) + 3, y), rgb(BAR_FILL));
        assert_eq!(at(&pixels, px(bar.2) - 3, y), rgb(BAR_TRACK));
    }

    #[test]
    fn cancel_during_an_import_and_back_both_ask_to_stop_it() {
        let mut scene = scene(1);
        scene.show_import("My Game");
        tap_button(&mut scene, "Cancel");
        assert_eq!(scene.take_event(), Some(LauncherEvent::CancelImport));
        assert!(
            scene.is_importing(),
            "the app ends the dialog when the copy has stopped"
        );

        assert!(scene.back());
        assert_eq!(scene.take_event(), Some(LauncherEvent::CancelImport));
        // A tap beside the dialog does not drop the import.
        tap(&mut scene, (5.0, f64::from(H) - 5.0));
        assert!(scene.is_importing());
    }

    #[test]
    fn a_long_press_on_a_card_asks_whether_to_remove_that_game() {
        let mut scene = scene(3);
        let card = center(scene.layout().card_bounds(1, 0.0));
        scene.on_touch(1, TouchPhase::Started, card.0, card.1);
        scene.advance(LONG_PRESS - Duration::from_millis(1));
        assert!(!scene.has_dialog());
        scene.advance(Duration::from_millis(1));
        let dialog = scene.dialog().unwrap();
        let text: String = dialog
            .rows
            .iter()
            .map(|(_, t, ..)| t.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        assert!(text.contains("Remove Game 1?"), "{text}");
        // It says what happens to the files and to the saves.
        for word in ["deletes", "saves are kept"] {
            assert!(REMOVE_NOTE.contains(word));
        }
        let lines = wrap(REMOVE_NOTE, 40).join(" ");
        assert!(
            text.replace("  ", " ")
                .contains(&lines.split(' ').next().unwrap().to_owned())
        );
        // Lifting the finger afterwards starts no game.
        assert_eq!(scene.on_touch(1, TouchPhase::Ended, card.0, card.1), None);
        assert_eq!(scene.take_event(), None);
    }

    #[test]
    fn confirming_the_removal_asks_for_it_and_keeping_does_not() {
        let mut scene = scene(3);
        let card = center(scene.layout().card_bounds(2, 0.0));
        scene.on_touch(1, TouchPhase::Started, card.0, card.1);
        scene.advance(LONG_PRESS);
        tap_button(&mut scene, "Cancel");
        assert_eq!(scene.take_event(), None);
        assert!(!scene.has_dialog());

        scene.on_touch(1, TouchPhase::Started, card.0, card.1);
        scene.advance(LONG_PRESS);
        scene.on_touch(1, TouchPhase::Ended, card.0, card.1);
        tap_button(&mut scene, "Remove");
        assert_eq!(scene.take_event(), Some(LauncherEvent::Remove(2)));
        assert!(!scene.has_dialog());
    }

    #[test]
    fn a_short_press_a_slide_and_a_press_off_the_cards_remove_nothing() {
        let mut scene = scene(10);
        let card = center(scene.layout().card_bounds(1, 0.0));
        // A slide, however long it rests afterwards, is scrolling.
        scene.on_touch(1, TouchPhase::Started, card.0, card.1);
        scene.on_touch(1, TouchPhase::Moved, card.0, card.1 - 300.0);
        scene.advance(LONG_PRESS * 4);
        assert!(!scene.has_dialog());
        scene.on_touch(1, TouchPhase::Ended, card.0, card.1 - 300.0);
        // The header is no card.
        scene.on_touch(2, TouchPhase::Started, 20.0, 20.0);
        scene.advance(LONG_PRESS * 4);
        assert!(!scene.has_dialog());
        // A press that ends in time is a tap, not a removal.
        scene.on_touch(2, TouchPhase::Ended, 20.0, 20.0);
        let card = center(scene.layout().card_bounds(4, 300.0));
        scene.on_touch(3, TouchPhase::Started, card.0, card.1);
        scene.advance(LONG_PRESS / 2);
        assert!(
            scene
                .on_touch(3, TouchPhase::Ended, card.0, card.1)
                .is_some()
        );
    }

    #[test]
    fn a_message_is_an_error_and_a_notice_is_good_news() {
        let mut scene = scene(2);
        let probe = (px(scene.layout().margin) - 3, H as i32 - 3);
        scene.set_notice("Added New Game".to_owned());
        assert_eq!(scene.message(), Some("Added New Game"));
        assert_eq!(at(&drawn(&scene), probe.0, probe.1), rgb(NOTICE_FILL));
        scene.set_message(Some("cannot".to_owned()));
        assert_eq!(at(&drawn(&scene), probe.0, probe.1), rgb(ERROR_FILL));
    }

    #[test]
    fn the_list_is_replaced_without_losing_the_screen() {
        let mut scene = scene(10);
        scene.on_touch(1, TouchPhase::Started, 500.0, 900.0);
        scene.on_touch(1, TouchPhase::Moved, 500.0, 0.0);
        scene.on_touch(1, TouchPhase::Ended, 500.0, 0.0);
        assert!(scene.scroll() > 0.0);
        scene.set_games(games(2));
        assert_eq!(scene.games().len(), 2);
        assert_eq!(scene.scroll(), 0.0);
        scene.set_games(games(0));
        assert!(scene.games().is_empty());
    }

    #[test]
    fn every_dialog_draws_on_a_small_screen() {
        for (w, h) in [(480, 320), (800, 480), (1080, 2400)] {
            let mut scene = LauncherScene::new(games(2), w, h);
            let mut pixels = vec![0; (w * h) as usize];
            tap_add(&mut scene);
            scene.draw(&mut pixels, w, h);
            scene.back();
            scene.show_import("A very long game name that has to wrap around the dialog");
            scene.draw(&mut pixels, w, h);
            scene.end_import();
            let card = center(scene.layout().card_bounds(0, 0.0));
            scene.on_touch(1, TouchPhase::Started, card.0, card.1);
            scene.advance(LONG_PRESS);
            scene.draw(&mut pixels, w, h);
            assert!(scene.has_dialog());
        }
    }

    /// The phone's portrait sizes, a big unfolded one and a small one; each is tried both ways.
    const SCREENS: [(u32, u32); 4] = [(1060, 2376), (1080, 2400), (1344, 2992), (720, 1280)];

    fn both_orientations() -> Vec<(u32, u32)> {
        SCREENS
            .iter()
            .flat_map(|&(w, h)| [(w, h), (h, w)])
            .collect()
    }

    /// `b` is a non-empty rectangle inside `outer`, to half a pixel.
    fn within(b: Bounds, outer: Bounds) -> bool {
        b.0 >= outer.0 - 0.5
            && b.1 >= outer.1 - 0.5
            && b.2 <= outer.2 + 0.5
            && b.3 <= outer.3 + 0.5
            && b.0 < b.2
            && b.1 < b.3
    }

    fn screen_bounds(w: u32, h: u32) -> Bounds {
        (0.0, 0.0, f64::from(w), f64::from(h))
    }

    #[test]
    fn the_header_and_the_add_button_fit_both_ways_up() {
        for (w, h) in both_orientations() {
            let layout = LauncherLayout::new(w, h);
            let add = layout.add_button();
            let header = (0.0, 0.0, f64::from(w), layout.header_height);
            assert!(within(add, header), "{w}x{h}: Add game {add:?}");
            assert!(
                add.3 - add.1 >= MIN_CARD_HEIGHT * 0.5,
                "{w}x{h}: a thumb-sized button"
            );
            // The heading and the count stop where the Settings button starts.
            let room = layout.settings_button().0 - 2.0 * layout.margin;
            let heading = f64::from(8 * layout.heading_scale()) * HEADING.chars().count() as f64;
            assert!(
                heading <= room + 0.5,
                "{w}x{h}: heading {heading} in {room}"
            );
            let count =
                f64::from(8 * layout.subtitle_scale) * game_count(888).chars().count() as f64;
            assert!(count <= room + 0.5, "{w}x{h}: count {count} in {room}");
            let stack = f64::from(8 * layout.heading_scale() + 8 * layout.subtitle_scale)
                + f64::from(layout.subtitle_scale * 2);
            assert!(
                stack <= layout.header_height,
                "{w}x{h}: two rows in the header"
            );
        }
        // A wide screen keeps the full-size heading.
        let wide = LauncherLayout::new(W, H);
        assert_eq!(wide.heading_scale(), wide.title_scale);
    }

    #[test]
    fn the_cards_fit_the_width_and_the_last_one_can_be_scrolled_to() {
        for (w, h) in both_orientations() {
            let mut scene = LauncherScene::new(games(30), w, h);
            let layout = *scene.layout();
            for index in [0, 29] {
                let card = layout.card_bounds(index, 0.0);
                assert!(
                    card.0 > 0.0 && card.2 < f64::from(w),
                    "{w}x{h}: card {index}"
                );
            }
            // Slide the list to its end.
            for _ in 0..10 {
                scene.on_touch(1, TouchPhase::Started, 100.0, f64::from(h) - 10.0);
                scene.on_touch(1, TouchPhase::Moved, 100.0, 0.0);
                scene.on_touch(1, TouchPhase::Ended, 100.0, 0.0);
            }
            assert_eq!(scene.scroll(), layout.max_scroll(30), "{w}x{h}");
            let last = layout.card_bounds(29, scene.scroll());
            assert!(
                last.3 <= f64::from(h) + 0.5 && last.1 >= layout.header_height,
                "{w}x{h}"
            );
            assert_eq!(tap_bounds(&mut scene, last), Some(29), "{w}x{h}");
        }
    }

    #[test]
    fn the_empty_library_text_fits_the_screen_both_ways_up() {
        for (w, h) in both_orientations() {
            let scene = LauncherScene::new(Vec::new(), w, h);
            let (card, lines, scale) = scene.empty_card();
            assert!(within(card, screen_bounds(w, h)), "{w}x{h}: {card:?}");
            assert!(
                card.1 >= scene.layout().header_height,
                "{w}x{h}: below the header"
            );
            let pad = scene.layout().card_height * 0.25;
            for line in &lines {
                let used = f64::from(8 * scale) * line.chars().count() as f64;
                assert!(used <= card.2 - card.0 - 2.0 * pad + 0.5, "{w}x{h}: {line}");
            }
            assert_eq!(lines.join(" "), EMPTY_MESSAGE, "{w}x{h}: the whole text");
        }
    }

    /// Every part of `dialog` is on the screen, and the text and the buttons are in the dialog.
    fn assert_dialog_fits(scene: &LauncherScene, (w, h): (u32, u32), what: &str) {
        let dialog = scene
            .dialog()
            .unwrap_or_else(|| panic!("{what}: no dialog"));
        let layout = scene.layout();
        let pad = layout.card_height * 0.25;
        let tag = format!("{w}x{h} {what}");
        assert!(
            within(dialog.bounds, screen_bounds(w, h)),
            "{tag}: {:?}",
            dialog.bounds
        );
        for ((x, y), text, scale, _) in &dialog.rows {
            let used = f64::from(8 * scale) * text.chars().count() as f64;
            let row = (
                f64::from(*x),
                f64::from(*y),
                f64::from(*x) + used,
                f64::from(*y + 8 * scale),
            );
            assert!(within(row, dialog.bounds), "{tag}: row {text:?} {row:?}");
            assert!(
                row.2 <= dialog.bounds.2 - pad + 0.5,
                "{tag}: row {text:?} past the padding"
            );
        }
        if let Some((bar, fraction)) = dialog.bar {
            assert!((0.0..=1.0).contains(&fraction));
            assert!(within(bar, dialog.bounds), "{tag}: bar {bar:?}");
        }
        assert!(!dialog.buttons.is_empty(), "{tag}");
        for (bounds, label, _) in &dialog.buttons {
            assert!(within(*bounds, dialog.bounds), "{tag}: {label} {bounds:?}");
            assert!(
                within(*bounds, screen_bounds(w, h)),
                "{tag}: {label} on screen"
            );
            let used = f64::from(8 * layout.title_scale) * label.chars().count() as f64;
            assert!(
                used <= bounds.2 - bounds.0 + 0.5,
                "{tag}: {label} fits its button"
            );
            assert!(
                bounds.3 - bounds.1 >= MIN_CARD_HEIGHT * 0.5,
                "{tag}: {label} is thumb-sized"
            );
        }
        // No two buttons overlap.
        for (at, (a, ..)) in dialog.buttons.iter().enumerate() {
            for (b, ..) in &dialog.buttons[at + 1..] {
                assert!(
                    a.2 <= b.0 + 0.5 || b.2 <= a.0 + 0.5 || a.3 <= b.1 + 0.5 || b.3 <= a.1 + 0.5
                );
            }
        }
    }

    #[test]
    fn every_dialog_fits_the_screen_both_ways_up() {
        let long = "A very long game name that has to wrap around the dialog and then some more";
        let unbroken = "W".repeat(90);
        for (w, h) in both_orientations() {
            let mut scene = LauncherScene::new(games(3), w, h);
            tap_add(&mut scene);
            assert_dialog_fits(&scene, (w, h), "the Add menu");
            scene.back();

            for title in [long, unbroken.as_str()] {
                let mut named = vec![game(title, "long")];
                named.extend(games(2));
                scene.set_games(named);
                let card = center(scene.layout().card_bounds(0, 0.0));
                scene.on_touch(1, TouchPhase::Started, card.0, card.1);
                scene.advance(LONG_PRESS);
                assert_dialog_fits(&scene, (w, h), "the remove question");
                scene.on_touch(1, TouchPhase::Ended, card.0, card.1);
                scene.back();
            }

            for name in [long, unbroken.as_str(), "Short"] {
                scene.show_import(name);
                assert_dialog_fits(&scene, (w, h), "the import, before it counts");
                scene.set_import_progress(Progress {
                    files_done: 12_345,
                    files_total: 23_456,
                    bytes_done: 123_456_000_000,
                    bytes_total: 234_567_000_000,
                });
                assert_dialog_fits(&scene, (w, h), "the import, counting");
                scene.end_import();
            }
        }
    }

    #[test]
    fn a_long_message_wraps_at_the_bottom_instead_of_running_off_the_screen() {
        let message = "Fixture Game: the folder holds no game's own files, only Game.exe; pick the \
                       game's own folder or its Data.wolf and try again with the same game.";
        for (w, h) in both_orientations() {
            let mut scene = LauncherScene::new(games(2), w, h);
            scene.set_message(Some(message.to_owned()));
            let (bar, lines, scale) = scene.message_lines().unwrap();
            assert!(within(bar, screen_bounds(w, h)), "{w}x{h}: {bar:?}");
            assert_eq!(bar.3, f64::from(h), "{w}x{h}: at the bottom");
            let room = f64::from(w) - 2.0 * scene.layout().margin;
            for line in &lines {
                let used = f64::from(8 * scale) * line.chars().count() as f64;
                assert!(used <= room + 0.5, "{w}x{h}: {line}");
            }
            assert_eq!(lines.join(" "), message, "{w}x{h}: all of it");
            assert!(
                bar.3 - bar.1 < f64::from(h) / 3.0,
                "{w}x{h}: a bar, not a page"
            );
        }
        assert!(
            LauncherScene::new(Vec::new(), W, H)
                .message_lines()
                .is_none()
        );
    }

    #[test]
    fn the_empty_library_text_names_the_add_button_and_no_storage_path() {
        assert!(EMPTY_MESSAGE.contains("Add game"));
        assert!(!EMPTY_MESSAGE.contains("/sdcard"));
        assert!(ADD_LABEL.eq("Add game"));
    }

    // --- the Settings screen -----------------------------------------------------------------

    const ROW_SOUNDFONT: &str = "Soundfont";

    fn soundfont_row(value: &str, with_builtin: bool) -> SettingsRow {
        let mut choices = vec![RowChoice {
            label: "Choose a file",
            event: LauncherEvent::ChooseSoundFont,
        }];
        if with_builtin {
            choices.push(RowChoice {
                label: "Use the built-in one",
                event: LauncherEvent::UseBuiltinSoundFont,
            });
        }
        SettingsRow {
            label: ROW_SOUNDFONT,
            value: value.to_owned(),
            choices,
        }
    }

    fn tap_settings(scene: &mut LauncherScene) {
        let button = scene.layout().settings_button();
        tap_bounds(scene, button);
    }

    /// A scene with `count` games, the Settings button tapped and its screen shown.
    fn settings_scene(count: usize, rows: Vec<SettingsRow>) -> LauncherScene {
        let mut scene = scene(count);
        tap_settings(&mut scene);
        assert_eq!(scene.take_event(), Some(LauncherEvent::OpenSettings));
        scene.show_settings(rows);
        scene
    }

    #[test]
    fn the_settings_button_is_left_of_add_game_and_asks_the_app_to_open_the_screen() {
        for count in [0, 3] {
            let mut scene = scene(count);
            let layout = *scene.layout();
            let (settings, add) = (layout.settings_button(), layout.add_button());
            assert!(settings.2 < add.0, "left of Add game, with a gap");
            assert_eq!((settings.1, settings.3), (add.1, add.3), "as tall as it");
            assert!(!scene.is_settings_open());
            tap_settings(&mut scene);
            assert_eq!(scene.take_event(), Some(LauncherEvent::OpenSettings));
            assert_eq!(scene.take_event(), None);
            // The app answers with the rows.
            assert!(
                !scene.is_settings_open(),
                "{count} games: not before the rows come"
            );
            assert!(!scene.has_dialog(), "{count} games");
        }
    }

    #[test]
    fn the_header_buttons_and_the_heading_do_not_overlap_both_ways_up() {
        for (w, h) in both_orientations() {
            let layout = LauncherLayout::new(w, h);
            let (settings, add) = (layout.settings_button(), layout.add_button());
            let header = (0.0, 0.0, f64::from(w), layout.header_height);
            assert!(within(settings, header), "{w}x{h}: Settings {settings:?}");
            assert!(within(add, header), "{w}x{h}: Add game {add:?}");
            assert!(
                settings.3 - settings.1 >= MIN_CARD_HEIGHT * 0.5,
                "{w}x{h}: a thumb-sized button"
            );
            assert!(settings.2 <= add.0 - 1.0, "{w}x{h}: the buttons are apart");
            let heading = f64::from(8 * layout.heading_scale()) * HEADING.chars().count() as f64;
            assert!(
                layout.margin + heading <= settings.0 + 0.5,
                "{w}x{h}: heading {heading} runs into Settings at {}",
                settings.0
            );
            let count =
                f64::from(8 * layout.subtitle_scale) * game_count(888).chars().count() as f64;
            assert!(
                layout.margin + count <= settings.0 + 0.5,
                "{w}x{h}: the count runs into Settings"
            );
            let label = f64::from(8 * layout.title_scale) * SETTINGS_LABEL.chars().count() as f64;
            assert!(
                label <= settings.2 - settings.0 + 0.5,
                "{w}x{h}: label fits its button"
            );
        }
    }

    #[test]
    fn the_buttons_are_found_where_they_are_drawn() {
        for (w, h) in both_orientations() {
            let mut scene = LauncherScene::new(games(3), w, h);
            tap_settings(&mut scene);
            assert_eq!(
                scene.take_event(),
                Some(LauncherEvent::OpenSettings),
                "{w}x{h}"
            );
            assert!(!scene.has_dialog(), "{w}x{h}: Settings is not the Add menu");
            tap_add(&mut scene);
            assert!(scene.has_dialog(), "{w}x{h}");
            assert_eq!(scene.take_event(), None, "{w}x{h}");
        }
    }

    #[test]
    fn the_settings_screen_lists_the_rows_below_a_header_with_back_at_the_left() {
        for (w, h) in both_orientations() {
            let mut scene = LauncherScene::new(games(3), w, h);
            tap_settings(&mut scene);
            scene.take_event();
            scene.show_settings(vec![
                soundfont_row("Built-in (microGM)", false),
                soundfont_row("Piano.sf2 (3 MB)", true),
            ]);
            assert!(scene.is_settings_open(), "{w}x{h}");
            let layout = *scene.layout();
            let back = layout.back_button();
            let header = (0.0, 0.0, f64::from(w), layout.header_height);
            assert!(within(back, header), "{w}x{h}: Back {back:?}");
            assert!(back.0 <= layout.margin + 0.5, "{w}x{h}: at the left");
            assert!(
                back.3 - back.1 >= MIN_CARD_HEIGHT * 0.5,
                "{w}x{h}: thumb-sized"
            );
            let heading = f64::from(8 * layout.settings_heading_scale())
                * SETTINGS_LABEL.chars().count() as f64;
            assert!(
                back.2 + layout.margin + heading <= f64::from(w) - layout.margin + 0.5,
                "{w}x{h}: the heading fits beside Back"
            );
            for index in 0..2 {
                let row = layout.card_bounds(index, 0.0);
                assert!(within(row, screen_bounds(w, h)), "{w}x{h}: row {index}");
                assert!(row.1 >= layout.header_height, "{w}x{h}: below the header");
            }
            assert_eq!(scene.settings_rows().len(), 2);
            // The games are not listed here: a tap on the first row is no tap on a game.
            let first = layout.card_bounds(0, 0.0);
            assert_eq!(tap_bounds(&mut scene, first), None, "{w}x{h}");
        }
    }

    #[test]
    fn back_the_button_and_the_key_return_to_the_library_and_then_leave_the_app() {
        let mut scene = settings_scene(3, vec![soundfont_row("Built-in (microGM)", false)]);
        let back = scene.layout().back_button();
        tap_bounds(&mut scene, back);
        assert!(!scene.is_settings_open());
        assert_eq!(
            scene.take_event(),
            None,
            "going back asks the app for nothing"
        );
        // The key does the same, and on the library it is not taken.
        scene.show_settings(vec![soundfont_row("Built-in (microGM)", false)]);
        assert!(scene.back());
        assert!(!scene.is_settings_open());
        assert!(!scene.back(), "on the library Back leaves the app");
    }

    #[test]
    fn the_librarys_scroll_is_kept_across_a_visit_to_the_settings() {
        let mut scene = scene(30);
        scene.on_touch(1, TouchPhase::Started, 100.0, 900.0);
        scene.on_touch(1, TouchPhase::Moved, 100.0, 300.0);
        scene.on_touch(1, TouchPhase::Ended, 100.0, 300.0);
        let scroll = scene.scroll();
        assert!(scroll > 0.0);
        tap_settings(&mut scene);
        scene.take_event();
        scene.show_settings(vec![soundfont_row("Built-in (microGM)", false)]);
        assert_eq!(scene.scroll(), 0.0, "the rows start at the top");
        scene.back();
        assert_eq!(scene.scroll(), scroll);
    }

    #[test]
    fn tapping_a_row_opens_a_dialog_with_its_choices_and_cancel() {
        let mut scene = settings_scene(
            1,
            vec![
                soundfont_row("Built-in (microGM)", false),
                soundfont_row("Piano.sf2 (3 MB)", true),
            ],
        );
        let labels = |scene: &LauncherScene| -> Vec<&'static str> {
            scene
                .dialog()
                .unwrap()
                .buttons
                .iter()
                .map(|(_, label, _)| *label)
                .collect()
        };
        let row = scene.layout().card_bounds(0, 0.0);
        tap_bounds(&mut scene, row);
        assert!(scene.has_dialog());
        assert_eq!(labels(&scene), ["Choose a file", "Cancel"]);
        assert_eq!(scene.take_event(), None, "opening it asks for nothing");
        scene.back();
        assert!(!scene.has_dialog());
        assert!(scene.is_settings_open(), "Back closed the dialog only");

        let row = scene.layout().card_bounds(1, 0.0);
        tap_bounds(&mut scene, row);
        assert_eq!(
            labels(&scene),
            ["Choose a file", "Use the built-in one", "Cancel"]
        );
        let rows: Vec<String> = scene
            .dialog()
            .unwrap()
            .rows
            .iter()
            .map(|(_, text, ..)| text.clone())
            .collect();
        assert!(rows.contains(&ROW_SOUNDFONT.to_owned()), "{rows:?}");
        assert!(rows.iter().any(|row| row.contains("Piano.sf2")), "{rows:?}");
    }

    #[test]
    fn a_choice_asks_the_app_and_closes_the_dialog_and_cancel_asks_for_nothing() {
        let mut scene = settings_scene(0, vec![soundfont_row("Piano.sf2 (3 MB)", true)]);
        let row = scene.layout().card_bounds(0, 0.0);
        for (label, event) in [
            ("Choose a file", Some(LauncherEvent::ChooseSoundFont)),
            (
                "Use the built-in one",
                Some(LauncherEvent::UseBuiltinSoundFont),
            ),
            ("Cancel", None),
        ] {
            tap_bounds(&mut scene, row);
            tap_button(&mut scene, label);
            assert_eq!(scene.take_event(), event, "{label}");
            assert_eq!(scene.take_event(), None, "{label}");
            assert!(!scene.has_dialog(), "{label}");
            assert!(scene.is_settings_open(), "{label}");
        }
        // A tap outside the dialog drops the question too.
        tap_bounds(&mut scene, row);
        tap(&mut scene, (2.0, f64::from(H) - 2.0));
        assert!(!scene.has_dialog());
        assert_eq!(scene.take_event(), None);
    }

    #[test]
    fn a_row_with_no_choices_opens_nothing() {
        let mut scene = settings_scene(
            0,
            vec![SettingsRow {
                label: "About",
                value: "EasyWolf".into(),
                choices: Vec::new(),
            }],
        );
        let row = scene.layout().card_bounds(0, 0.0);
        tap_bounds(&mut scene, row);
        assert!(!scene.has_dialog());
        assert_eq!(scene.take_event(), None);
    }

    #[test]
    fn rows_are_replaced_while_the_screen_is_open_and_a_dialog_of_a_row_that_went_closes() {
        let mut scene = settings_scene(0, vec![soundfont_row("Built-in (microGM)", false)]);
        scene.set_settings_rows(vec![soundfont_row("Piano.sf2 (3 MB)", true)]);
        assert_eq!(scene.settings_rows()[0].value, "Piano.sf2 (3 MB)");
        let row = scene.layout().card_bounds(0, 0.0);
        tap_bounds(&mut scene, row);
        assert!(scene.has_dialog());
        scene.set_settings_rows(Vec::new());
        assert!(!scene.has_dialog());
        assert!(scene.is_settings_open());
        assert!(scene.take_dirty());
    }

    #[test]
    fn a_long_press_on_a_row_removes_nothing() {
        let mut scene = settings_scene(2, vec![soundfont_row("Built-in (microGM)", false)]);
        let row = center(scene.layout().card_bounds(0, 0.0));
        scene.on_touch(1, TouchPhase::Started, row.0, row.1);
        scene.advance(LONG_PRESS);
        assert!(!scene.has_dialog(), "no question about removing anything");
        // Lifting the finger is a tap on the row, which opens the row's own choices.
        scene.on_touch(1, TouchPhase::Ended, row.0, row.1);
        let labels: Vec<&str> = scene
            .dialog()
            .unwrap()
            .buttons
            .iter()
            .map(|(_, label, _)| *label)
            .collect();
        assert_eq!(labels, ["Choose a file", "Cancel"]);
        assert_eq!(scene.take_event(), None);
    }

    #[test]
    fn the_copy_progress_dialog_shows_on_the_settings_screen_and_back_cancels_it() {
        let mut scene = settings_scene(0, vec![soundfont_row("Built-in (microGM)", false)]);
        scene.show_import("Piano.sf2");
        assert!(scene.is_importing());
        assert!(scene.back());
        assert_eq!(scene.take_event(), Some(LauncherEvent::CancelImport));
        assert!(scene.is_settings_open(), "the screen stays up behind it");
        tap_button(&mut scene, "Cancel");
        assert_eq!(scene.take_event(), Some(LauncherEvent::CancelImport));
        scene.end_import();
        assert!(!scene.has_dialog());
        assert!(scene.is_settings_open());
    }

    #[test]
    fn a_rotation_keeps_the_settings_screen_and_its_dialog_and_lays_it_out_again() {
        let mut scene = settings_scene(0, vec![soundfont_row("Piano.sf2 (3 MB)", true)]);
        let row = scene.layout().card_bounds(0, 0.0);
        tap_bounds(&mut scene, row);
        scene.resize(W, H);
        assert!(scene.has_dialog(), "the same size changes nothing");
        scene.resize(H, W);
        assert!(scene.is_settings_open());
        assert!(scene.has_dialog());
        assert_eq!(scene.layout().width, f64::from(H));
        // The buttons are where the new layout puts them.
        assert_dialog_fits(&scene, (H, W), "the row dialog after a rotation");
        scene.back();
        let back = scene.layout().back_button();
        tap_bounds(&mut scene, back);
        assert!(!scene.is_settings_open());
    }

    #[test]
    fn the_settings_screen_draws_its_header_rows_and_dialog_on_every_screen() {
        let long = "A_very_long_SoundFont_file_name_that_has_to_be_clipped_or_wrapped_somewhere.sf2 (148 MB)";
        for (w, h) in both_orientations()
            .into_iter()
            .chain([(1, 1), (40, 30), (480, 320)])
        {
            let mut scene = LauncherScene::new(games(2), w, h);
            scene.show_settings(vec![soundfont_row(long, true), soundfont_row("x", false)]);
            let mut pixels = vec![0; (w * h) as usize];
            scene.draw(&mut pixels, w, h);
            let row = center(scene.layout().card_bounds(0, 0.0));
            tap(&mut scene, row);
            scene.draw(&mut pixels, w, h);
            scene.set_message(Some("That file is not a SoundFont (.sf2).".to_owned()));
            scene.draw(&mut pixels, w, h);
        }
        // A row is a card: its middle is not the backdrop, and the header is the header's.
        let scene = settings_scene(2, vec![soundfont_row("Built-in (microGM)", false)]);
        let pixels = drawn(&scene);
        let corner = at(&pixels, 2, i32::try_from(H).unwrap() - 2);
        assert_eq!(corner, rgb(BACKDROP), "below the rows is the backdrop");
        let row = scene.layout().card_bounds(0, 0.0);
        assert_eq!(
            at(&pixels, px(row.0) + 2, px(row.1) + 2),
            rgb(CARD_FILL),
            "the first row is a card"
        );
        // Two games are listed on the library; the settings screen has one row and no game.
        let second = scene.layout().card_bounds(1, 0.0);
        assert_eq!(
            at(&pixels, px(second.0) + 2, px(second.1) + 2),
            rgb(BACKDROP),
            "no card for the second game"
        );
        assert_eq!(
            at(&pixels, 2, 2),
            rgb(HEADER_FILL),
            "the header is as in the library"
        );
    }

    #[test]
    fn the_settings_dialogs_fit_the_screen_both_ways_up() {
        let long = "A very long SoundFont file name that has to wrap around the dialog and then some.sf2 (148 MB)";
        let unbroken = format!("{}.sf2 (1 MB)", "W".repeat(90));
        for (w, h) in both_orientations() {
            for value in [long, unbroken.as_str(), "Built-in (microGM)"] {
                let mut scene = LauncherScene::new(games(2), w, h);
                scene.show_settings(vec![soundfont_row(value, true)]);
                let row = center(scene.layout().card_bounds(0, 0.0));
                tap(&mut scene, row);
                assert_dialog_fits(&scene, (w, h), "the soundfont dialog");
                scene.back();
                scene.show_import(value);
                assert_dialog_fits(&scene, (w, h), "the copy dialog");
            }
        }
    }
}
