// crates/wolf-host/src/slint_launcher.rs
//! The game launcher drawn by Slint: the Matte Obsidian console library screen of `ui/launcher/window.slint`,
//! rendered by Slint's software renderer into a pixel buffer the front end presents.
//!
//! Like [`crate::slint_overlay::SlintOverlay`], it owns no window, event loop or GPU context: the
//! host gives it a size and pointer events, and takes pixels. What the player presses comes out of
//! [`SlintLauncher::take_events`] as [`LauncherUiEvent`]s, which a front end maps to its own
//! events; what the library knows (the games, their saves and patches, the import's progress, the
//! last message) goes in through the setters. Nothing here reads a file, and the only clock is the
//! monotonic one of [`crate::slint_platform`].
//!
//! Text from the player's games may be Japanese, which the glyphs Slint embeds do not cover: such
//! text is rasterized here, in the UI face the front end gave ([`SlintLauncher::set_font`]) or the
//! built-in 8x8 font, and shown as an image.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use slint::platform::software_renderer::{MinimalSoftwareWindow, PremultipliedRgbaColor};
use slint::platform::{PointerEventButton, WindowEvent, update_timers_and_animations};
use slint::{
    ComponentHandle, Image, LogicalPosition, ModelRc, PhysicalSize, Rgba8Pixel, SharedPixelBuffer,
    SharedString, VecModel,
};
use wolf_render::overlay::OverlayCanvas;
use wolf_render::{Color, Texture};

use crate::settings::ThemeMode;
use crate::sideload::GameDescriptor;
use crate::slint_overlay::{PointerPhase, scale_for};
use crate::slint_platform;
use crate::slint_ui::{Env, GameItem, Label, LauncherWindow, OptionItem, Pal, PatchItem, Spot};

/// Something the player did on the launcher that is the host's to carry out. Indices are places in
/// the list [`SlintLauncher::set_games`] was given (and in the patch list for patches).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LauncherUiEvent {
    /// Start game `n`.
    Launch(usize),
    /// "Install Game" of the sheet of the `.7z` / `.rar` card `n`: unpack it into the library.
    InstallGame(usize),
    /// "Keep Archive" on the question [`SlintLauncher::ask_delete_archive`] put, or the question
    /// was dismissed.
    KeepArchive,
    /// "Delete Archive" on that question.
    DeleteArchive,
    /// The gear: open the settings.
    OpenSettings,
    /// "Pick Game Folder".
    AddGameFolder,
    /// "Pick .ZIP Archive / Data.wolf".
    AddGameFile,
    /// "Cancel" on the import.
    CancelImport,
    /// Remove game `n` (confirmed).
    Remove(usize),
    /// "Game Settings" of game `n`: the host opens the settings modal on the game's overrides.
    OpenGameSettings(usize),
    /// "Saves Manager" of game `n`: the host answers with [`SlintLauncher::show_saves`].
    OpenSaves(usize),
    /// "Patch Manager" of game `n`: the host answers with [`SlintLauncher::show_patches`].
    OpenPatches(usize),
    /// "Export saves".
    ExportSaves,
    /// "Import saves" from a folder.
    ImportSavesFolder,
    /// "Import saves" from a `.zip`.
    ImportSavesFile,
    /// "Undo last import".
    UndoSaves,
    /// "Add patch" from a folder.
    AddPatchFolder,
    /// "Add patch" from a `.zip`.
    AddPatchFile,
    /// Turn patch `n` on or off.
    TogglePatch(usize),
    /// Move patch `n` one place up.
    MovePatchUp(usize),
    /// Move patch `n` one place down.
    MovePatchDown(usize),
    /// Remove patch `n` (confirmed).
    RemovePatch(usize),
    /// "Reset to original".
    ResetPatches,
    /// "Replace" on the question [`SlintLauncher::ask_import_saves`] put.
    ConfirmSavesImport,
    /// The question was answered "Cancel" or dismissed.
    DeclineSavesImport,
    /// "Allow" on the question [`SlintLauncher::ask_shared_folder`] put.
    AllowSharedFolder,
    /// "Not now", or the question was dismissed.
    SkipSharedFolder,
    /// Library option `n` of [`SlintLauncher::set_options`].
    Option(usize),
    /// "Favorite" / "Unfavorite" of the sheet of game `n`: the host stars or unstars it and lists
    /// the games again.
    ToggleFavorite(usize),
    /// "Change Icon" of the details sheet: the host opens a picker for an image and answers with
    /// [`SlintLauncher::set_details_icon`].
    ChangeIcon,
    /// "Save Changes" of the details sheet of game `n`: the host reads
    /// [`SlintLauncher::details_form`], keeps it and lists the games again.
    SaveDetails(usize),
    /// The message at the bottom was dismissed.
    DismissMessage,
    /// The details sheet of game `n` came up: the host may tell what controls the game reads
    /// ([`SlintLauncher::set_controls`]).
    OpenDetails(usize),
}

/// A widget of the launcher a front end (or a test) can aim a pointer at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LauncherSpot {
    /// The gear of the app bar.
    Settings,
    /// "Add Game" of the app bar.
    Add,
    /// "Add Game" of the empty library.
    EmptyAdd,
    /// The grid / list switch of the app bar.
    LayoutToggle,
    /// The magnifier of the app bar, which opens and closes the search row.
    SearchToggle,
    /// The library options button of the app bar.
    Options,
    /// The search field.
    Search,
    /// The chip of the sub-header that steps to the next order of the games.
    Sort,
    /// "ALL" of the filter in the sub-header.
    AllChip,
    /// "FAVORITES" of the filter in the sub-header.
    FavoritesChip,
    /// "Favorite" / "Unfavorite" of the action sheet.
    FavoriteRow,
    /// "Edit Details" of the action sheet.
    EditRow,
    /// The title field of the details sheet.
    TitleField,
    /// The version field of the details sheet.
    VersionField,
    /// "Change Icon" of the details sheet.
    ChangeIcon,
    /// "Reset Icon" of the details sheet.
    ResetIcon,
    /// "Save Changes" of the details sheet.
    SaveDetails,
    /// "Cancel" of the details sheet.
    CancelDetails,
    /// Card `n` of the cards shown.
    Card(usize),
    /// The dots of card `n` in the list; on the shelf a tile has none, and this is the tile's
    /// well, which a long press turns into the actions.
    CardMenu(usize),
    /// "Play Game" of the action sheet.
    Play,
    /// "Game Settings" of the action sheet.
    GameSettings,
    /// "Saves Manager" of the action sheet.
    SavesRow,
    /// "Patch Manager" of the action sheet.
    PatchesRow,
    /// "Remove Game" of the action sheet.
    RemoveRow,
    /// "Pick Game Folder" of the add sheet.
    AddFolder,
    /// "Pick .ZIP Archive / Data.wolf" of the add sheet.
    AddFile,
    /// "Remove" of the removal question.
    ConfirmRemove,
    /// "Cancel" of the removal question.
    CancelRemove,
    /// "Keep Archive" of the question about the original archive.
    KeepArchive,
    /// "Delete Archive" of the question about the original archive.
    DeleteArchive,
    /// "Cancel" on the import's progress.
    CancelImport,
    /// "Export saves" of the saves sheet.
    ExportSaves,
    /// "Import saves" of the saves sheet.
    ImportSaves,
    /// "Undo last import" of the saves sheet.
    UndoSaves,
    /// "Folder" of the import sheet.
    ImportFolder,
    /// "Zip file" of the import sheet.
    ImportFile,
    /// "Replace" of the question about replacing saves.
    ReplaceSaves,
    /// "Cancel" of that question.
    KeepSaves,
    /// "Allow" of the shared folder question.
    AllowShared,
    /// "Not now" of the shared folder question.
    SkipShared,
    /// "Add patch" of the patches sheet.
    AddPatch,
    /// "Patch folder" of the add patch sheet.
    AddPatchFolder,
    /// "Zip file" of the add patch sheet.
    AddPatchFile,
    /// "Reset to original" of the patches sheet.
    ResetPatches,
    /// The switch of patch `n`.
    PatchSwitch(usize),
    /// "Move up" of patch `n`.
    PatchUp(usize),
    /// "Move down" of patch `n`.
    PatchDown(usize),
    /// "Remove" of patch `n`.
    PatchRemove(usize),
    /// "Remove" of the patch removal question.
    ConfirmRemovePatch,
    /// Library option `n`.
    Option(usize),
    /// The message at the bottom.
    Message,
}

/// Which controls the player is using, so that the launcher hints at the keys of those and of no
/// others: a touch screen shows no key hints at all.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum InputHintMode {
    /// A finger: no hints.
    #[default]
    Touch = 0,
    /// A keyboard: `[Enter] Launch  [/] Search  [F2] Options`.
    Keyboard = 1,
    /// A game controller: `[A] Launch  [Y] Search  [Start] Options`.
    Controller = 2,
}

impl InputHintMode {
    fn from_index(value: i32) -> Self {
        match value {
            1 => Self::Keyboard,
            2 => Self::Controller,
            _ => Self::Touch,
        }
    }
}

/// The order the library lists its games in; the chip of the sub-header steps through them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LauncherSortMode {
    /// Titles A to Z, ignoring case.
    #[default]
    TitleAsc = 0,
    /// Titles Z to A, ignoring case.
    TitleDesc = 1,
    /// The game with the most saves first.
    MostSaves = 2,
    /// The game with the most patches first.
    MostPatches = 3,
    /// The starred games first, each group by title.
    FavoritesFirst = 4,
}

impl LauncherSortMode {
    fn from_index(value: i32) -> Self {
        match value {
            1 => Self::TitleDesc,
            2 => Self::MostSaves,
            3 => Self::MostPatches,
            4 => Self::FavoritesFirst,
            _ => Self::TitleAsc,
        }
    }
}

/// How the library lays its games out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LayoutMode {
    /// A shelf of covers, two to five to a row.
    #[default]
    Grid,
    /// One compact row to a game.
    List,
}

impl LayoutMode {
    /// The mode the component's `layout-mode` number stands for; anything but 1 is the shelf.
    fn from_index(value: i32) -> Self {
        if value == 1 { Self::List } else { Self::Grid }
    }

    /// The component's `layout-mode` number.
    fn index(self) -> i32 {
        match self {
            Self::Grid => 0,
            Self::List => 1,
        }
    }
}

/// What the details sheet does to the icon of the game.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum IconEdit {
    /// Leaves it as it is.
    #[default]
    Keep,
    /// Shows this image (the bytes of a PNG, JPEG or ICO file) instead.
    Replace(Vec<u8>),
    /// Takes the picked image away: the game's own icon again.
    Reset,
}

/// What the details sheet holds: the title and the version label as typed (empty: the game's own
/// are shown), and what to do to the icon.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DetailsForm {
    pub title: String,
    pub version: String,
    pub icon: IconEdit,
}

/// A patch of the game whose patches show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchData {
    pub name: String,
    pub enabled: bool,
}

/// How far an import is, as the launcher shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct ImportShown {
    /// "Adding Some Game".
    pub title: String,
    /// What the bar shows, from 0 to 1.
    pub fraction: f32,
    /// "12 of 340 files, 54 of 800 MB".
    pub status: String,
}

/// What the launcher keeps of a game to draw it again at another size.
struct Game {
    /// The name the game's files are kept under.
    slug: String,
    title: String,
    source_label: &'static str,
    path: String,
    icon: Option<Image>,
    accent: Color,
    remove_note: String,
    engine: String,
    /// The author's release the player set, if any ([`GameDescriptor::game_version`]).
    version: Option<String>,
    saves: u32,
    patches: u32,
    installable: bool,
    favorite: bool,
}

/// What a state of the text the launcher shows asks: the strings behind its `Label`s.
#[derive(Default)]
struct Texts {
    import_title: String,
    message: String,
    confirm_saves_title: String,
    post_extract_game: String,
}

/// The characters Slint's embedded glyphs draw: printable ASCII.
fn is_embedded_text(text: &str) -> bool {
    text.chars().all(|c| (' '..='~').contains(&c))
}

/// The cell scale that draws text about as big as a Slint font of `logical` pixels at `scale`: a
/// character of the built-in font fills its 8-pixel cell, a face is rasterized at 12 pixels a cell.
fn cell_scale_for(logical: f32, scale: f32, has_face: bool) -> u32 {
    let wanted = logical * scale / if has_face { 12.0 } else { 8.0 };
    // A rounded small positive float.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let cells = wanted.round().max(1.0) as u32;
    cells.min(16)
}

/// The most pixels wide a rasterized text is.
const MAX_ART_WIDTH: u32 = 4096;

/// `text` rasterized on one line in `color`, as a Slint image.
fn text_art(text: &str, font: Option<&fontdue::Font>, cells: u32, color: Color) -> Image {
    let probe = OverlayCanvas::from_slice(0, 0, &mut []).with_font(font);
    let width = probe.text_width(text, cells).clamp(1, MAX_ART_WIDTH);
    let height = 12 * cells;
    let mut pixels = vec![Color::TRANSPARENT; width as usize * height as usize];
    {
        let mut canvas = OverlayCanvas::from_slice(width, height, &mut pixels).with_font(font);
        // The cell is 8 x `cells`, centered in the taller row that also holds a descender.
        let top = i32::try_from(height.saturating_sub(8 * cells) / 2).unwrap_or(0);
        canvas.draw_text(text, 0, top, cells, color);
    }
    let mut buffer = SharedPixelBuffer::<Rgba8Pixel>::new(width, height);
    for (target, pixel) in buffer.make_mut_slice().iter_mut().zip(&pixels) {
        *target = Rgba8Pixel {
            r: pixel.r,
            g: pixel.g,
            b: pixel.b,
            a: pixel.a,
        };
    }
    Image::from_rgba8(buffer)
}

/// A game's icon as a Slint image, `None` for bytes that are no image.
fn icon_image(bytes: &[u8]) -> Option<Image> {
    let texture = Texture::from_image_bytes(bytes).ok()?;
    let mut buffer = SharedPixelBuffer::<Rgba8Pixel>::new(texture.width, texture.height);
    for (target, pixel) in buffer.make_mut_slice().iter_mut().zip(&texture.pixels) {
        *target = Rgba8Pixel {
            r: pixel.r,
            g: pixel.g,
            b: pixel.b,
            a: pixel.a,
        };
    }
    Some(Image::from_rgba8(buffer))
}

/// The color of the emblem of a game with no icon: the same title gives the same hue.
fn accent_for(title: &str) -> Color {
    let mut hash: u32 = 2_166_136_261;
    for byte in title.bytes() {
        hash = (hash ^ u32::from(byte)).wrapping_mul(16_777_619);
    }
    // A hue in degrees; a whole number far below f32's exact range.
    #[allow(clippy::cast_precision_loss)]
    let hue = (hash % 360) as f32;
    let color = slint::Color::from_hsva(hue, 0.55, 0.70, 1.0);
    Color::rgba(color.red(), color.green(), color.blue(), 255)
}

/// A small whole number as the `i32` the component's index properties hold.
fn index(value: usize) -> i32 {
    i32::try_from(value).unwrap_or(i32::MAX)
}

/// How many orders the sub-header's sort chip steps through ([`LauncherSortMode`]).
const SORT_MODES: i32 = 5;

/// A component index as a place in a list, `None` for the "none" of -1.
fn place(value: i32) -> Option<usize> {
    usize::try_from(value).ok()
}

/// See the [module](self).
pub struct SlintLauncher {
    window: Rc<MinimalSoftwareWindow>,
    ui: LauncherWindow,
    events: Rc<RefCell<Vec<LauncherUiEvent>>>,
    games: Vec<Game>,
    /// The search the cards shown follow.
    shown_query: String,
    /// The order of the cards shown (a [`LauncherSortMode`] index).
    shown_sort: i32,
    /// Whether the cards shown are the starred games only.
    shown_favorites_only: bool,
    /// The image the details sheet was given by [`Self::set_details_icon`].
    details_icon: Option<Vec<u8>>,
    /// The card a controller's D-pad stands on, a place among the cards shown; -1 for none.
    focused: i32,
    /// What each game (by slug) was found to read, in words ([`Self::set_controls`]).
    controls: std::collections::HashMap<String, String>,
    /// The details sheet has been up since [`LauncherUiEvent::OpenDetails`] was raised.
    details_announced: bool,
    patches: Vec<PatchData>,
    texts: Texts,
    message_is_notice: bool,
    font: Option<Arc<fontdue::Font>>,
    /// The last frame, premultiplied; empty until the first [`Self::resize`].
    buffer: Vec<PremultipliedRgbaColor>,
    size: (u32, u32),
    scale: f32,
    ui_scale: f32,
    /// The theme the player chose, and whether the system asks for the light one.
    theme: ThemeMode,
    system_light: Option<bool>,
    /// A frame is out there that the front end has not taken yet.
    fresh: bool,
}

impl std::fmt::Debug for SlintLauncher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SlintLauncher")
            .field("size", &self.size)
            .field("scale", &self.scale)
            .field("games", &self.games.len())
            .finish_non_exhaustive()
    }
}

impl Default for SlintLauncher {
    fn default() -> Self {
        Self::new()
    }
}

impl SlintLauncher {
    /// An empty launcher, not yet sized: call [`Self::resize`] before drawing. The first Slint
    /// component of a thread installs Slint's platform for it.
    pub fn new() -> Self {
        slint_platform::install();
        // The launcher's background is opaque and the buffer is kept between draws: only what
        // changed is drawn again.
        slint_platform::next_window_reuses_buffer();
        let ui = LauncherWindow::new().expect("the launcher is instantiated");
        let window = slint_platform::take_new_window();
        window.dispatch_event(WindowEvent::WindowActiveChanged(true));
        let events = Rc::new(RefCell::new(Vec::new()));
        let launcher = Self {
            window,
            ui,
            events,
            games: Vec::new(),
            shown_query: String::new(),
            shown_sort: 0,
            shown_favorites_only: false,
            details_icon: None,
            focused: -1,
            controls: std::collections::HashMap::new(),
            details_announced: false,
            patches: Vec::new(),
            texts: Texts::default(),
            message_is_notice: false,
            font: None,
            buffer: Vec::new(),
            size: (0, 0),
            scale: 1.0,
            ui_scale: 1.0,
            theme: ThemeMode::Dark,
            system_light: None,
            fresh: false,
        };
        launcher.connect();
        launcher
    }

    /// Wires the component's callbacks to the event queue.
    fn connect(&self) {
        let ui = &self.ui;
        let push = |event: LauncherUiEvent| {
            let events = Rc::clone(&self.events);
            move || events.borrow_mut().push(event)
        };
        let with_index = |make: fn(usize) -> LauncherUiEvent| {
            let events = Rc::clone(&self.events);
            move |at: i32| {
                if let Some(at) = place(at) {
                    events.borrow_mut().push(make(at));
                }
            }
        };
        let with_patch = |make: fn(usize) -> LauncherUiEvent| {
            let events = Rc::clone(&self.events);
            move |_game: i32, at: i32| {
                if let Some(at) = place(at) {
                    events.borrow_mut().push(make(at));
                }
            }
        };
        let ignoring_game = |event: LauncherUiEvent| {
            let events = Rc::clone(&self.events);
            move |_game: i32| events.borrow_mut().push(event)
        };
        ui.on_launch_game(with_index(LauncherUiEvent::Launch));
        ui.on_install_game(with_index(LauncherUiEvent::InstallGame));
        ui.on_keep_archive(push(LauncherUiEvent::KeepArchive));
        // The path the sheet shows is for the eye: the host deletes the archive it asked about.
        ui.on_delete_archive_file({
            let events = Rc::clone(&self.events);
            move |_path| events.borrow_mut().push(LauncherUiEvent::DeleteArchive)
        });
        ui.on_open_settings(push(LauncherUiEvent::OpenSettings));
        ui.on_add_game_folder(push(LauncherUiEvent::AddGameFolder));
        ui.on_add_game_file(push(LauncherUiEvent::AddGameFile));
        ui.on_cancel_import(push(LauncherUiEvent::CancelImport));
        ui.on_remove_game(with_index(LauncherUiEvent::Remove));
        ui.on_open_game_settings(with_index(LauncherUiEvent::OpenGameSettings));
        ui.on_open_saves(with_index(LauncherUiEvent::OpenSaves));
        ui.on_open_patches(with_index(LauncherUiEvent::OpenPatches));
        ui.on_export_saves(ignoring_game(LauncherUiEvent::ExportSaves));
        ui.on_import_saves_folder(ignoring_game(LauncherUiEvent::ImportSavesFolder));
        ui.on_import_saves_file(ignoring_game(LauncherUiEvent::ImportSavesFile));
        ui.on_undo_saves(ignoring_game(LauncherUiEvent::UndoSaves));
        ui.on_add_patch_folder(ignoring_game(LauncherUiEvent::AddPatchFolder));
        ui.on_add_patch_file(ignoring_game(LauncherUiEvent::AddPatchFile));
        ui.on_toggle_patch(with_patch(LauncherUiEvent::TogglePatch));
        ui.on_move_patch_up(with_patch(LauncherUiEvent::MovePatchUp));
        ui.on_move_patch_down(with_patch(LauncherUiEvent::MovePatchDown));
        ui.on_remove_patch(with_patch(LauncherUiEvent::RemovePatch));
        ui.on_reset_patches(ignoring_game(LauncherUiEvent::ResetPatches));
        ui.on_confirm_saves_import(push(LauncherUiEvent::ConfirmSavesImport));
        ui.on_decline_saves_import(push(LauncherUiEvent::DeclineSavesImport));
        ui.on_allow_shared_folder(push(LauncherUiEvent::AllowSharedFolder));
        ui.on_skip_shared_folder(push(LauncherUiEvent::SkipSharedFolder));
        ui.on_option_selected(with_index(LauncherUiEvent::Option));
        ui.on_dismiss_message(push(LauncherUiEvent::DismissMessage));
        ui.on_toggle_favorite(with_index(LauncherUiEvent::ToggleFavorite));
        ui.on_save_details(with_index(LauncherUiEvent::SaveDetails));
        ui.on_change_icon(push(LauncherUiEvent::ChangeIcon));
    }

    // ----- what the library shows -----

    /// Draws text in `font`, a face of the device, when it must be rasterized here; `None` is the
    /// built-in 8x8 font.
    pub fn set_font(&mut self, font: Option<Arc<fontdue::Font>>) {
        self.font = font;
        self.rebuild_texts();
    }

    /// Lists `games` (with the note each removal asks, one per game), as the library changed.
    pub fn set_games(&mut self, games: &[GameDescriptor], remove_notes: Vec<String>) {
        let mut notes = remove_notes.into_iter();
        let saves: Vec<u32> = self.games.iter().map(|game| game.saves).collect();
        let patches: Vec<u32> = self.games.iter().map(|game| game.patches).collect();
        self.games = games
            .iter()
            .enumerate()
            .map(|(at, game)| Game {
                slug: game.slug.clone(),
                title: game.title.clone(),
                source_label: if game.is_archive { "Archive" } else { "Folder" },
                path: game.source_path.display().to_string(),
                icon: game.icon.as_deref().and_then(icon_image),
                accent: accent_for(&game.title),
                remove_note: notes.next().unwrap_or_default(),
                engine: game.engine_version.clone(),
                version: game.game_version.clone(),
                saves: saves.get(at).copied().unwrap_or(0),
                patches: patches.get(at).copied().unwrap_or(0),
                installable: game.is_installable,
                favorite: game.is_favorite,
            })
            .collect();
        let before = place(self.ui.get_library_count()).unwrap_or(0);
        self.ui.set_library_count(index(self.games.len()));
        // The search row comes out once the library outgrows four games, and goes with the library.
        if self.games.len() > SEARCHABLE_FROM && before <= SEARCHABLE_FROM {
            self.ui.set_search_open(true);
        } else if self.games.is_empty() {
            self.ui.set_search_open(false);
        }
        self.rebuild_games();
        // A sheet of a game that is gone closes.
        let count = self.games.len();
        if place(self.ui.get_saves_game()).is_some_and(|game| game >= count) {
            self.ui.set_saves_game(-1);
            self.ui.set_import_saves_open(false);
        }
        if place(self.ui.get_patches_game()).is_some_and(|game| game >= count) {
            self.ui.set_patches_game(-1);
            self.ui.set_add_patch_open(false);
            self.ui.set_confirm_remove_patch(-1);
        }
        if place(self.ui.get_action_item().id).is_some_and(|game| game >= count) {
            self.ui.set_action_open(false);
        }
        if place(self.ui.get_confirm_item().id).is_some_and(|game| game >= count) {
            self.ui.set_confirm_remove_open(false);
        }
        self.fresh = true;
    }

    /// Tells how many saves each game has, and how many patches are on: the cards say so.
    pub fn set_counts(&mut self, saves: &[u32], patches: &[u32]) {
        for (at, game) in self.games.iter_mut().enumerate() {
            game.saves = saves.get(at).copied().unwrap_or(0);
            game.patches = patches.get(at).copied().unwrap_or(0);
        }
        self.rebuild_games();
    }

    /// How the library shows: the shelf of covers or the compact list.
    pub fn layout_mode(&self) -> LayoutMode {
        LayoutMode::from_index(self.ui.get_layout_mode())
    }

    /// Shows the library as `mode` (the front end restores the player's last choice with this).
    pub fn set_layout_mode(&mut self, mode: LayoutMode) {
        self.ui.set_layout_mode(mode.index());
        self.fresh = true;
    }

    /// Whether the search row is out.
    pub fn is_search_open(&self) -> bool {
        self.ui.get_search_open()
    }

    /// Whether the library keeps saves: the action sheet offers the Saves Manager.
    pub fn set_saves_available(&mut self, available: bool) {
        self.ui.set_saves_available(available);
    }

    /// Whether the library keeps patches: the action sheet offers the Patch Manager.
    pub fn set_patches_available(&mut self, available: bool) {
        self.ui.set_patches_available(available);
    }

    /// Says where the games are kept, in words, while that is the shared folder (`None` for the
    /// app's own folder): the empty library and the add sheet show it.
    pub fn set_home(&mut self, home: Option<&str>) {
        self.ui
            .set_home(SharedString::from(home.unwrap_or_default()));
    }

    /// The things the library options sheet offers, as `(label, detail)`; none hides its button.
    pub fn set_options(&mut self, options: &[(String, String)]) {
        let items: Vec<OptionItem> = options
            .iter()
            .map(|(label, detail)| OptionItem {
                label: SharedString::from(label.as_str()),
                detail: SharedString::from(detail.as_str()),
            })
            .collect();
        self.ui.set_options(ModelRc::new(VecModel::from(items)));
    }

    /// Shows the progress of work (an import), or takes it off the screen with `None`.
    pub fn set_import(&mut self, shown: Option<&ImportShown>) {
        match shown {
            Some(shown) => {
                if self.texts.import_title != shown.title {
                    self.texts.import_title.clone_from(&shown.title);
                    self.ui
                        .set_import_title(self.label(&shown.title, 15.0, self.text_color()));
                }
                self.ui.set_import_progress(shown.fraction.clamp(0.0, 1.0));
                self.ui
                    .set_import_status(SharedString::from(shown.status.as_str()));
                self.ui.set_is_importing(true);
            }
            None => {
                self.ui.set_is_importing(false);
                self.ui.set_import_cancellable(true);
            }
        }
    }

    /// Which controls the hints of the footer and of the search field are for.
    pub fn input_hint_mode(&self) -> InputHintMode {
        InputHintMode::from_index(self.ui.get_input_hint_mode())
    }

    /// Hints at the keys of `mode`'s controls ([`InputHintMode::Touch`] hints at none).
    pub fn set_input_hint_mode(&mut self, mode: InputHintMode) {
        self.ui.set_input_hint_mode(mode as i32);
        self.fresh = true;
    }

    /// Names the buttons of a controller's hints for the layout the player has: with `swapped` the
    /// right button (B) confirms and the bottom one (A) goes back.
    pub fn set_pad_swap(&mut self, swapped: bool) {
        if self.ui.get_pad_swap() != swapped {
            self.ui.set_pad_swap(swapped);
            self.fresh = true;
        }
    }

    /// The order the games are listed in.
    pub fn sort_mode(&self) -> LauncherSortMode {
        LauncherSortMode::from_index(self.ui.get_sort_mode())
    }

    // ----- what the game reads -----

    /// Says what the game `slug` reads, in words (`None` forgets it): the details sheet lists it.
    pub fn set_controls(&mut self, slug: &str, summary: Option<&str>) {
        match summary {
            Some(summary) => {
                self.controls.insert(slug.to_owned(), summary.to_owned());
            }
            None => {
                self.controls.remove(slug);
            }
        }
        self.rebuild_games();
    }

    // ----- a controller on the shelf -----

    /// The card a controller's D-pad stands on, a place among the cards shown; -1 when there is
    /// no card.
    pub fn focused_index(&self) -> i32 {
        self.focused
    }

    /// How many cards a row of the shelf holds (1 in the list): a controller's up and down step
    /// by this many.
    pub fn columns(&self) -> usize {
        usize::try_from(self.ui.get_columns()).unwrap_or(1).max(1)
    }

    fn shown_count(&self) -> i32 {
        index(slint::Model::row_count(&self.ui.get_games()))
    }

    /// Puts the focus on card `at` (kept among the cards shown) and scrolls it into view.
    pub fn set_focused_index(&mut self, at: i32) {
        let count = self.shown_count();
        let at = if count == 0 {
            -1
        } else {
            at.clamp(0, count - 1)
        };
        if at != self.focused {
            self.focused = at;
            self.ui.set_focused_index(at);
            self.ui.invoke_reveal_card(at);
            self.fresh = true;
        }
    }

    /// The focus moves to the next card.
    pub fn focus_next(&mut self) {
        self.set_focused_index(self.focused.saturating_add(1));
    }

    /// The focus moves to the previous card.
    pub fn focus_prev(&mut self) {
        self.set_focused_index(self.focused.saturating_sub(1));
    }

    /// The focus moves up a row of `cols` cards (to the first card from the first row).
    pub fn focus_up(&mut self, cols: usize) {
        let step = index(cols.max(1));
        self.set_focused_index(self.focused.saturating_sub(step));
    }

    /// The focus moves down a row of `cols` cards; the last row's short end takes it to the last
    /// card.
    pub fn focus_down(&mut self, cols: usize) {
        let step = index(cols.max(1));
        self.set_focused_index(self.focused.saturating_add(step));
    }

    /// The place in the library of the game the focus is on.
    pub fn activate_focused(&self) -> Option<usize> {
        let games = self.ui.get_games();
        let row = usize::try_from(self.focused).ok()?;
        place(slint::Model::row_data(&games, row)?.id)
    }

    /// The controller's confirm button: it answers the sheet or the question that is up with its
    /// main button (play, install, allow, keep), and with none up it starts the game under the
    /// focus, or opens the sheet of an archive to install. A question whose main button deletes
    /// something is not answered: that stays a touch. True when it did something.
    pub fn press_primary(&mut self) -> bool {
        let ui = &self.ui;
        let mut events = self.events.borrow_mut();
        if ui.get_action_open() {
            let item = ui.get_action_item();
            let Some(at) = place(item.id) else {
                return false;
            };
            events.push(if item.is_installable {
                LauncherUiEvent::InstallGame(at)
            } else {
                LauncherUiEvent::Launch(at)
            });
        } else if ui.get_shared_ask_open() {
            ui.set_shared_ask_open(false);
            events.push(LauncherUiEvent::AllowSharedFolder);
        } else if ui.get_post_extract_archive_open() {
            // The archive is kept; deleting it is for a finger.
            ui.set_post_extract_archive_open(false);
            events.push(LauncherUiEvent::KeepArchive);
        } else if self.has_dialog() {
            return false;
        } else {
            drop(events);
            let Some(at) = self.activate_focused() else {
                return false;
            };
            let Some(game) = self.games.get(at) else {
                return false;
            };
            if game.installable {
                self.set_action_game(at);
                self.ui.set_action_open(true);
            } else {
                self.events.borrow_mut().push(LauncherUiEvent::Launch(at));
            }
        }
        self.fresh = true;
        true
    }

    /// The controller's Y button: the sheet of the game under the focus.
    pub fn open_focused_actions(&mut self) -> bool {
        if self.has_dialog() {
            return false;
        }
        let Some(at) = self.activate_focused() else {
            return false;
        };
        self.set_action_game(at);
        self.ui.set_action_open(true);
        self.fresh = true;
        true
    }

    /// The controller's X button: opens the search row, or closes it with its text cleared.
    pub fn toggle_search(&mut self) {
        if self.has_dialog() || self.ui.get_library_count() == 0 {
            return;
        }
        if self.ui.get_search_open() {
            self.ui.set_search_open(false);
            self.ui.set_search_text(SharedString::new());
            self.apply_search();
        } else {
            self.ui.invoke_open_search();
        }
        self.fresh = true;
    }

    /// The controller's Select button: the shelf becomes the list and the list the shelf.
    pub fn toggle_layout(&mut self) {
        let next = match self.layout_mode() {
            LayoutMode::Grid => LayoutMode::List,
            LayoutMode::List => LayoutMode::Grid,
        };
        self.set_layout_mode(next);
        let at = self.focused;
        self.ui.invoke_reveal_card(at);
    }

    /// The controller's shoulder buttons: the order of the games steps on (`forward`) or back.
    pub fn step_sort(&mut self, forward: bool) {
        let modes = SORT_MODES;
        let now = self.ui.get_sort_mode().rem_euclid(modes);
        let next = if forward {
            (now + 1) % modes
        } else {
            (now + modes - 1) % modes
        };
        self.ui.set_sort_mode(next);
        self.apply_search();
        self.fresh = true;
    }

    /// Keeps the focus on a card that is shown: the first when there was none, the last when the
    /// cards got fewer.
    fn keep_focus(&mut self) {
        let count = self.shown_count();
        let at = if count == 0 {
            -1
        } else {
            self.focused.clamp(0, count - 1)
        };
        self.focused = at;
        self.ui.set_focused_index(at);
    }

    /// Says whether the work shown can be cancelled: its cancel button shows only then. Taking
    /// the work off the screen ([`Self::set_import`] with `None`) makes the next work
    /// cancellable again.
    pub fn set_import_cancellable(&mut self, cancellable: bool) {
        self.ui.set_import_cancellable(cancellable);
        self.fresh = true;
    }

    /// Whether the Cancel button of the work shown is up.
    pub fn import_cancellable(&self) -> bool {
        self.ui.get_import_cancellable()
    }

    /// Whether the progress of work shows.
    pub fn is_importing(&self) -> bool {
        self.ui.get_is_importing()
    }

    /// Shows `message` at the bottom (as good news when `notice`), or takes it away with `None`.
    pub fn set_message(&mut self, message: Option<&str>, notice: bool) {
        self.message_is_notice = notice;
        self.ui.set_message_is_notice(notice);
        match message {
            Some(text) => {
                self.texts.message = text.to_owned();
                self.ui.set_message(self.label(text, 13.0, WHITE));
                self.ui.set_has_message(true);
            }
            None => {
                self.texts.message.clear();
                self.ui.set_has_message(false);
            }
        }
    }

    /// Opens the saves section of the game sheet for game `game` (an index of the list) with what it
    /// says of them.
    pub fn show_saves(&mut self, game: usize, summary: &str, can_undo: bool) {
        self.set_action_game(game);
        self.ui.set_import_saves_open(false);
        self.ui.set_saves_summary(SharedString::from(summary));
        self.ui.set_saves_can_undo(can_undo);
        self.ui.set_saves_game(index(game));
    }

    /// Replaces what the saves sheet says, as the saves changed.
    pub fn update_saves(&mut self, summary: &str, can_undo: bool) {
        self.ui.set_saves_summary(SharedString::from(summary));
        self.ui.set_saves_can_undo(can_undo);
    }

    /// The game whose saves sheet is up.
    pub fn saves_game(&self) -> Option<usize> {
        place(self.ui.get_saves_game())
    }

    /// Opens the patches section of the game sheet for game `game` with `patches`, the top one first.
    pub fn show_patches(&mut self, game: usize, patches: &[PatchData]) {
        self.set_action_game(game);
        self.ui.set_add_patch_open(false);
        self.ui.set_confirm_remove_patch(-1);
        self.set_patches(patches);
        self.ui.set_patches_game(index(game));
    }

    /// Replaces the patches the sheet lists, as one changed. A question about a patch that is
    /// gone closes.
    pub fn set_patches(&mut self, patches: &[PatchData]) {
        self.patches = patches.to_vec();
        if place(self.ui.get_confirm_remove_patch()).is_some_and(|at| at >= patches.len()) {
            self.ui.set_confirm_remove_patch(-1);
        }
        self.ui
            .set_patches_any_enabled(patches.iter().any(|patch| patch.enabled));
        self.rebuild_patches();
    }

    /// The game whose patches sheet is up.
    pub fn patches_game(&self) -> Option<usize> {
        place(self.ui.get_patches_game())
    }

    /// The patches the sheet lists.
    pub fn patches(&self) -> &[PatchData] {
        &self.patches
    }

    /// Asks whether to replace the saves of the game with the `files` files of the pick called
    /// `name`: the answer comes as [`LauncherUiEvent::ConfirmSavesImport`] or
    /// [`LauncherUiEvent::DeclineSavesImport`].
    pub fn ask_import_saves(&mut self, files: usize, name: &str) {
        let title = format!(
            "Replace {} {} with the saves from {name}?",
            files,
            if files == 1 { "file" } else { "files" }
        );
        self.ui
            .set_confirm_saves_title(self.label(&title, 17.0, self.text_color()));
        self.texts.confirm_saves_title = title;
        self.ui.set_confirm_saves_open(true);
    }

    /// Asks whether to delete the archive `archive` (shown by its name or path) of the game `title`
    /// that was just unpacked into the library: the answer comes as
    /// [`LauncherUiEvent::DeleteArchive`] or [`LauncherUiEvent::KeepArchive`].
    pub fn ask_delete_archive(&mut self, title: &str, archive: &str) {
        let quoted = format!("'{title}'");
        self.ui
            .set_post_extract_title(self.label(&quoted, 14.0, self.text_color()));
        self.texts.post_extract_game = title.to_owned();
        self.ui
            .set_post_extract_archive_path(SharedString::from(archive));
        self.ui.set_post_extract_archive_open(true);
    }

    /// Asks once whether the games may be kept in `games_dir` (the shared folder): the answer
    /// comes as [`LauncherUiEvent::AllowSharedFolder`] or [`LauncherUiEvent::SkipSharedFolder`].
    /// Nothing is asked over another question.
    pub fn ask_shared_folder(&mut self, games_dir: &str) {
        if self.has_dialog() {
            return;
        }
        self.ui.set_shared_ask_text(SharedString::from(format!(
            "EASYWolf Storage can keep your games in {games_dir} so you can copy and patch them with a file manager. Allow access?"
        )));
        self.ui.set_shared_ask_open(true);
    }

    /// The text of the game sheet's first row ("Play" or "Install Game").
    #[cfg(test)]
    fn play_row_text(&self) -> String {
        self.ui.get_play_row_text().to_string()
    }

    /// Whether the game sheet shows the rows of the settings, the saves and the patches.
    #[cfg(test)]
    fn sheet_rows_shown(&self) -> (bool, bool, bool) {
        (
            self.ui.get_game_settings_row_shown(),
            self.ui.get_saves_row_shown(),
            self.ui.get_patches_row_shown(),
        )
    }

    /// Whether a sheet or a question is up over the library.
    pub fn has_dialog(&self) -> bool {
        let ui = &self.ui;
        ui.get_action_open()
            || ui.get_confirm_remove_open()
            || ui.get_add_open()
            || ui.get_options_open()
            || ui.get_edit_open()
            || ui.get_saves_game() >= 0
            || ui.get_patches_game() >= 0
            || ui.get_confirm_saves_open()
            || ui.get_shared_ask_open()
            || ui.get_post_extract_archive_open()
            || ui.get_is_importing()
    }

    /// The words of the question or sheet that is up, empty when none has any: what the player is
    /// asked, the removal's note, or where the games are kept on the add sheet.
    pub fn dialog_text(&self) -> String {
        let ui = &self.ui;
        if ui.get_confirm_saves_open() {
            self.texts.confirm_saves_title.clone()
        } else if ui.get_post_extract_archive_open() {
            format!(
                "'{}' is installed and ready to play. Delete the original archive file to free storage space?",
                self.texts.post_extract_game
            )
        } else if ui.get_shared_ask_open() {
            ui.get_shared_ask_text().to_string()
        } else if ui.get_confirm_remove_open() {
            ui.get_confirm_item().remove_note.to_string()
        } else if ui.get_add_open() {
            ui.get_home().to_string()
        } else {
            String::new()
        }
    }

    /// The Back key: closes the sheet that is up, or asks to cancel the work that runs. False
    /// when the library shows alone, so that Back leaves the app.
    pub fn back(&mut self) -> bool {
        let ui = &self.ui;
        let mut events = self.events.borrow_mut();
        if ui.get_confirm_saves_open() {
            ui.set_confirm_saves_open(false);
            events.push(LauncherUiEvent::DeclineSavesImport);
        } else if ui.get_post_extract_archive_open() {
            ui.set_post_extract_archive_open(false);
            events.push(LauncherUiEvent::KeepArchive);
        } else if ui.get_shared_ask_open() {
            ui.set_shared_ask_open(false);
            events.push(LauncherUiEvent::SkipSharedFolder);
        } else if ui.get_is_importing() {
            // Work that cannot be cancelled takes the key and does nothing.
            if ui.get_import_cancellable() {
                events.push(LauncherUiEvent::CancelImport);
            }
        } else if ui.get_edit_open() {
            ui.set_edit_open(false);
        } else if ui.get_confirm_remove_patch() >= 0 {
            ui.set_confirm_remove_patch(-1);
        } else if ui.get_confirm_remove_open() {
            ui.set_confirm_remove_open(false);
        } else if ui.get_add_patch_open() && ui.get_patches_game() >= 0 {
            ui.set_add_patch_open(false);
        } else if ui.get_import_saves_open() && ui.get_saves_game() >= 0 {
            ui.set_import_saves_open(false);
        } else if ui.get_saves_game() >= 0 {
            ui.set_saves_game(-1);
        } else if ui.get_patches_game() >= 0 {
            ui.set_patches_game(-1);
        } else if ui.get_add_open() {
            ui.set_add_open(false);
        } else if ui.get_options_open() {
            ui.set_options_open(false);
        } else if ui.get_action_open() {
            ui.set_action_open(false);
        } else {
            return false;
        }
        self.fresh = true;
        true
    }

    /// What the player pressed since the last call.
    pub fn take_events(&mut self) -> Vec<LauncherUiEvent> {
        let mut events = std::mem::take(&mut *self.events.borrow_mut());
        self.apply_search();
        // The details sheet coming up is one event, however long it stays.
        let editing = self.ui.get_edit_open();
        if editing && !self.details_announced {
            self.details_announced = true;
            events.extend(place(self.ui.get_action_item().id).map(LauncherUiEvent::OpenDetails));
        } else if !editing {
            self.details_announced = false;
        }
        events
    }

    // ----- text -----

    /// The text input of the search field, or of a field of the details sheet, has the focus: the
    /// soft keyboard should be up.
    pub fn wants_text_input(&self) -> bool {
        self.ui.get_text_focused()
    }

    /// Types `text` into the field that has the focus.
    pub fn type_text(&mut self, text: &str) {
        for c in text.chars() {
            self.press_key(&c.to_string());
        }
    }

    /// Deletes the character before the cursor of the field that has the focus.
    pub fn backspace(&mut self) {
        self.press_key("\u{8}");
    }

    fn press_key(&mut self, text: &str) {
        let text = SharedString::from(text);
        self.window
            .dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        self.window
            .dispatch_event(WindowEvent::KeyReleased { text });
        self.apply_search();
    }

    /// What the player typed in the search field.
    pub fn search_text(&self) -> String {
        self.ui.get_search_text().to_string()
    }

    /// Whether the filter shows the starred games only.
    pub fn favorites_only(&self) -> bool {
        self.ui.get_favorites_only()
    }

    /// What the details sheet holds now: the typed title and version, and what to do to the icon.
    /// Still the sheet's after "Save Changes" has closed it, until the sheet opens again.
    pub fn details_form(&self) -> DetailsForm {
        let icon = match self.ui.get_edit_icon_state() {
            1 => self
                .details_icon
                .clone()
                .map_or(IconEdit::Keep, IconEdit::Replace),
            2 => IconEdit::Reset,
            _ => IconEdit::Keep,
        };
        DetailsForm {
            title: self.ui.get_edit_title().to_string(),
            version: self.ui.get_edit_version().to_string(),
            icon,
        }
    }

    /// Shows `bytes`, an image the player picked, as the icon the details sheet will save. False
    /// (and nothing changes) when they are no image the library can show.
    pub fn set_details_icon(&mut self, bytes: Vec<u8>) -> bool {
        let Some(image) = icon_image(&bytes) else {
            return false;
        };
        self.ui.set_edit_icon(image);
        self.ui.set_edit_icon_state(1);
        self.details_icon = Some(bytes);
        self.fresh = true;
        true
    }

    /// What the list says when it has no card to show.
    #[cfg(test)]
    fn empty_note(&self) -> String {
        self.ui.get_empty_note().to_string()
    }

    /// The text of the game sheet's favorite row ("Favorite" or "Unfavorite").
    #[cfg(test)]
    fn favorite_row_text(&self) -> String {
        self.ui.get_favorite_row_text().to_string()
    }

    /// Shows the cards the search field's text selects, in the order chosen, when either changed.
    fn apply_search(&mut self) {
        let typed = self.ui.get_search_text().to_string();
        let sort = self.ui.get_sort_mode();
        let favorites_only = self.ui.get_favorites_only();
        if typed != self.shown_query
            || sort != self.shown_sort
            || favorites_only != self.shown_favorites_only
        {
            self.shown_query = typed;
            self.shown_sort = sort;
            self.shown_favorites_only = favorites_only;
            self.rebuild_games();
        }
    }

    /// `text` as the component shows it: itself when Slint's glyphs draw it, else an image of it.
    fn label(&self, text: &str, logical_size: f32, color: Color) -> Label {
        if is_embedded_text(text) {
            return Label {
                text: SharedString::from(text),
                art: Image::default(),
                has_art: false,
            };
        }
        let cells = cell_scale_for(logical_size, self.scale, self.font.is_some());
        Label {
            text: SharedString::from(text),
            art: text_art(text, self.font.as_deref(), cells, color),
            has_art: true,
        }
    }

    /// The component's item for game `at` of the list, its title drawn for `title_size` pixels.
    fn game_item(&self, at: usize, game: &Game, title_size: f32) -> GameItem {
        GameItem {
            id: index(at),
            title: self.label(&game.title, title_size, self.text_color()),
            source_label: SharedString::from(game.source_label),
            path: SharedString::from(game.path.as_str()),
            engine_label: SharedString::from(if game.engine.is_empty() {
                "WOLF RPG"
            } else {
                game.engine.as_str()
            }),
            version_label: SharedString::from(game.version.as_deref().unwrap_or_default()),
            controls_label: SharedString::from(
                self.controls
                    .get(&game.slug)
                    .map(String::as_str)
                    .unwrap_or_default(),
            ),
            saves_count: i32::try_from(game.saves).unwrap_or(i32::MAX),
            patches_count: i32::try_from(game.patches).unwrap_or(i32::MAX),
            has_icon: game.icon.is_some(),
            icon: game.icon.clone().unwrap_or_default(),
            accent: slint::Color::from_rgb_u8(game.accent.r, game.accent.g, game.accent.b),
            remove_note: SharedString::from(game.remove_note.as_str()),
            is_installable: game.installable,
            is_favorite: game.favorite,
        }
    }

    /// Makes `game` the one the game sheet is about, so that its header (icon, title, path) and its
    /// badges are right however the sheet came up: from the card's menu, or straight to its saves
    /// or its patches.
    fn set_action_game(&mut self, game: usize) {
        if let Some(shown) = self.games.get(game) {
            let item = self.game_item(game, shown, 19.0);
            self.ui.set_action_item(item);
        }
    }

    /// Shows the game sheet's game again with the counts it has now, while the sheet is up.
    fn refresh_action_game(&mut self) {
        let ui = &self.ui;
        let up = ui.get_action_open()
            || ui.get_edit_open()
            || ui.get_saves_game() >= 0
            || ui.get_patches_game() >= 0;
        if let Some(game) = place(ui.get_action_item().id).filter(|_| up) {
            self.set_action_game(game);
        }
    }

    /// The cards the search selects, in the order chosen, in the component. Each card keeps the
    /// place of its game in the library as its id, so that a tap on a sorted card reaches that game.
    fn rebuild_games(&mut self) {
        let needle = self.shown_query.to_lowercase();
        let mode = LauncherSortMode::from_index(self.ui.get_sort_mode());
        self.shown_sort = self.ui.get_sort_mode();
        let favorites_only = self.ui.get_favorites_only();
        self.shown_favorites_only = favorites_only;
        let mut shown: Vec<(usize, &Game)> = self
            .games
            .iter()
            .enumerate()
            .filter(|(_, game)| !favorites_only || game.favorite)
            .filter(|(_, game)| needle.is_empty() || game.title.to_lowercase().contains(&needle))
            .collect();
        let by_title = |a: &(usize, &Game), b: &(usize, &Game)| {
            a.1.title
                .to_lowercase()
                .cmp(&b.1.title.to_lowercase())
                .then(a.0.cmp(&b.0))
        };
        match mode {
            LauncherSortMode::TitleAsc => shown.sort_by(by_title),
            LauncherSortMode::TitleDesc => shown.sort_by(|a, b| by_title(b, a)),
            LauncherSortMode::MostSaves => {
                shown.sort_by(|a, b| b.1.saves.cmp(&a.1.saves).then_with(|| by_title(a, b)));
            }
            LauncherSortMode::MostPatches => {
                shown.sort_by(|a, b| b.1.patches.cmp(&a.1.patches).then_with(|| by_title(a, b)));
            }
            LauncherSortMode::FavoritesFirst => {
                shown.sort_by(|a, b| b.1.favorite.cmp(&a.1.favorite).then_with(|| by_title(a, b)));
            }
        }
        let items: Vec<GameItem> = shown
            .into_iter()
            .map(|(at, game)| self.game_item(at, game, 15.0))
            .collect();
        self.ui.set_games(ModelRc::new(VecModel::from(items)));
        self.keep_focus();
        self.refresh_action_game();
        self.fresh = true;
    }

    /// The patch rows of the sheet, in the component.
    fn rebuild_patches(&mut self) {
        let items: Vec<PatchItem> = self
            .patches
            .iter()
            .enumerate()
            .map(|(at, patch)| PatchItem {
                id: index(at),
                name: self.label(&patch.name, 14.0, self.text_color()),
                enabled: patch.enabled,
                order: index(at),
            })
            .collect();
        self.ui.set_patch_items(ModelRc::new(VecModel::from(items)));
        self.fresh = true;
    }

    /// Rasterizes the text that needs it again, after the scale or the face changed.
    fn rebuild_texts(&mut self) {
        self.rebuild_games();
        self.rebuild_patches();
        let import = self.texts.import_title.clone();
        self.ui
            .set_import_title(self.label(&import, 15.0, self.text_color()));
        let message = self.texts.message.clone();
        self.ui.set_message(self.label(&message, 13.0, WHITE));
        let ask = self.texts.confirm_saves_title.clone();
        self.ui
            .set_confirm_saves_title(self.label(&ask, 17.0, self.text_color()));
        // The cards a sheet was opened for keep the title they had; they are shown again.
        let mut action = self.ui.get_action_item();
        if let Some(game) = place(action.id).and_then(|at| self.games.get(at)) {
            action.title = self.label(&game.title, 19.0, self.text_color());
            self.ui.set_action_item(action);
        }
        let mut confirm = self.ui.get_confirm_item();
        if let Some(game) = place(confirm.id).and_then(|at| self.games.get(at)) {
            confirm.title = self.label(&game.title, 19.0, self.text_color());
            self.ui.set_confirm_item(confirm);
        }
    }

    // ----- theme -----

    /// The color of the main text in the theme shown.
    fn text_color(&self) -> Color {
        if self.theme.is_light(self.system_light) {
            LIGHT_TEXT_COLOR
        } else {
            TEXT_COLOR
        }
    }

    /// Takes `mode` as the player's theme and, if the palette it gives differs from the one shown,
    /// applies it and rasterizes the text again in its color.
    pub fn set_theme(&mut self, mode: ThemeMode) {
        self.theme = mode;
        self.apply_theme();
    }

    /// Tells the launcher whether the system asks for the light theme (`None` when the window
    /// cannot say), for a player whose theme is the system's.
    pub fn set_system_light(&mut self, light: Option<bool>) {
        self.system_light = light;
        self.apply_theme();
    }

    fn apply_theme(&mut self) {
        let light = self.theme.is_light(self.system_light);
        let pal = self.ui.global::<Pal>();
        if pal.get_light() != light {
            pal.set_light(light);
            self.rebuild_texts();
            self.fresh = true;
        }
    }

    // ----- window -----

    /// Takes `ui_scale` as the player's interface size and, if the window has a size and the
    /// scale it gives differs, applies it.
    pub fn set_ui_scale(&mut self, ui_scale: f32) {
        self.ui_scale = ui_scale;
        if self.buffer.is_empty() {
            return;
        }
        let scale = scale_for(self.size.0, self.size.1, ui_scale);
        if (scale - self.scale).abs() > f32::EPSILON {
            self.apply_scale(scale);
        }
    }

    /// Makes `scale` the factor the launcher is laid out at, and sizes the window again: a scale
    /// factor alone leaves the root window's logical size and the renderer's as they were.
    fn apply_scale(&mut self, scale: f32) {
        self.scale = scale;
        self.ui.global::<Env>().set_px_scale(scale);
        self.window.dispatch_event(WindowEvent::ScaleFactorChanged {
            scale_factor: scale,
        });
        self.window
            .set_size(PhysicalSize::new(self.size.0, self.size.1));
        self.rebuild_texts();
        self.fresh = true;
    }

    /// Sets the size of the window the launcher is drawn for, in pixels. A size it already has is
    /// left alone; a new one draws the launcher again in full.
    pub fn resize(&mut self, width: u32, height: u32) {
        if (width, height) == self.size && !self.buffer.is_empty() {
            return;
        }
        self.size = (width, height);
        let count = (width as usize).saturating_mul(height as usize);
        self.buffer.clear();
        self.buffer.resize(count, PremultipliedRgbaColor::default());
        let scale = scale_for(width, height, self.ui_scale);
        self.scale = scale;
        self.ui.global::<Env>().set_px_scale(scale);
        // The scale first: the size is turned into logical pixels with the scale the window has.
        self.window.dispatch_event(WindowEvent::ScaleFactorChanged {
            scale_factor: scale,
        });
        self.window.set_size(PhysicalSize::new(width, height));
        self.rebuild_texts();
        // The component is shown once it has a size.
        let _ = self.ui.show();
        self.fresh = true;
    }

    /// The window size the launcher was last given.
    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    /// Lets Slint's animations and timers (a long press, a flick) catch up with the clock.
    /// Natively the clock is the wall clock and `step` is not needed; on wasm, which has none, it
    /// moves the clock by `step`.
    pub fn advance(&mut self, step: Duration) {
        slint_platform::advance_clock(step);
        update_timers_and_animations();
    }

    /// Whether something on the launcher is still moving (a flick, a bar), so the host should
    /// draw again and [`Self::advance`] even without input.
    pub fn is_animating(&self) -> bool {
        self.window.has_active_animations()
    }

    /// Hands a pointer at window pixel `(x, y)` to the launcher. A press, a move and a release
    /// are what a tap, a long press and a flick are made of.
    pub fn dispatch_pointer(&mut self, x: f32, y: f32, phase: PointerPhase) {
        // Slint stamps an event with the time it last sampled: sample it now, so the moves of a
        // drag do not all carry one instant (a velocity over no time).
        update_timers_and_animations();
        let position = LogicalPosition::new(x / self.scale, y / self.scale);
        let button = PointerEventButton::Left;
        let event = match phase {
            PointerPhase::Press => {
                self.window
                    .dispatch_event(WindowEvent::PointerMoved { position });
                WindowEvent::PointerPressed { position, button }
            }
            PointerPhase::Move => WindowEvent::PointerMoved { position },
            PointerPhase::Release => WindowEvent::PointerReleased { position, button },
            PointerPhase::Cancel => WindowEvent::PointerExited,
        };
        self.window.dispatch_event(event);
        self.apply_search();
    }

    /// Whether the patch list of the sheet is at least as high as its viewport (its empty note is
    /// then laid out from the top and not centered on it).
    #[cfg(test)]
    pub(crate) fn patch_list_fills(&self) -> bool {
        self.ui.get_patch_list_fills()
    }

    /// A turn of the mouse wheel or a trackpad scroll over window pixel `(x, y)`, by `delta_x` and
    /// `delta_y` pixels (a turn away from the player is positive): the list under it scrolls.
    /// False when there is nothing to take it.
    pub fn scroll(&mut self, x: i32, y: i32, delta_x: f32, delta_y: f32) -> bool {
        if self.buffer.is_empty() {
            return false;
        }
        update_timers_and_animations();
        // Pixel coordinates are far below what an `f32` holds exactly.
        #[allow(clippy::cast_precision_loss)]
        let position = LogicalPosition::new(x as f32 / self.scale, y as f32 / self.scale);
        // Slint scrolls what is under the pointer: it must know where that is.
        self.window
            .dispatch_event(WindowEvent::PointerMoved { position });
        self.window.dispatch_event(WindowEvent::PointerScrolled {
            position,
            delta_x: delta_x / self.scale,
            delta_y: delta_y / self.scale,
        });
        true
    }

    /// Draws what changed since the last draw into the launcher's own buffer and returns whether
    /// anything was drawn.
    pub fn refresh(&mut self) -> bool {
        if self.buffer.is_empty() {
            return false;
        }
        self.apply_search();
        let stride = self.size.0 as usize;
        let buffer = &mut self.buffer;
        let drew = self.window.draw_if_needed(|renderer| {
            renderer.render(buffer, stride);
        });
        self.fresh |= drew;
        drew
    }

    /// Whether the last frame has not been taken since it was drawn.
    pub fn has_fresh_frame(&self) -> bool {
        self.fresh
    }

    /// Draws the launcher if anything changed and writes the frame to `output`, row-major,
    /// `0x00RRGGBB` per pixel, `width * height` of them (the launcher is opaque). Returns whether
    /// anything was drawn anew; the frame in `output` is complete either way.
    pub fn render(&mut self, output: &mut [u32], width: u32, height: u32) -> bool {
        self.resize(width, height);
        let drew = self.refresh();
        self.fresh = false;
        for (target, pixel) in output.iter_mut().zip(&self.buffer) {
            *target =
                u32::from(pixel.red) << 16 | u32::from(pixel.green) << 8 | u32::from(pixel.blue);
        }
        drew
    }
}

/// The color of the main text, baked into the images of text rasterized here, in the dark theme
/// and in the light one.
const TEXT_COLOR: Color = Color::rgba(0xf8, 0xfa, 0xfc, 255);
const LIGHT_TEXT_COLOR: Color = Color::rgba(0x11, 0x13, 0x18, 255);
/// A library with more games than this has its search row out by itself.
const SEARCHABLE_FROM: usize = 4;
/// White, for the text on the message strip.
const WHITE: Color = Color::rgba(255, 255, 255, 255);

impl SlintLauncher {
    /// The window pixel at the middle of `which`.
    pub fn spot(&self, which: LauncherSpot) -> (i32, i32) {
        let ui = &self.ui;
        let spot: Spot = match which {
            LauncherSpot::Settings => ui.get_settings_spot(),
            LauncherSpot::Add => ui.get_add_spot(),
            LauncherSpot::EmptyAdd => ui.get_empty_add_spot(),
            LauncherSpot::LayoutToggle => ui.get_layout_spot(),
            LauncherSpot::SearchToggle => ui.get_search_toggle_spot(),
            LauncherSpot::Options => ui.get_options_spot(),
            LauncherSpot::Search => ui.get_search_spot(),
            LauncherSpot::Sort => ui.get_sort_spot(),
            LauncherSpot::AllChip => ui.get_all_chip_spot(),
            LauncherSpot::FavoritesChip => ui.get_favorites_chip_spot(),
            LauncherSpot::FavoriteRow => ui.get_favorite_row_spot(),
            LauncherSpot::EditRow => ui.get_edit_row_spot(),
            LauncherSpot::TitleField => ui.get_title_field_spot(),
            LauncherSpot::VersionField => ui.get_version_field_spot(),
            LauncherSpot::ChangeIcon => ui.get_change_icon_spot(),
            LauncherSpot::ResetIcon => ui.get_reset_icon_spot(),
            LauncherSpot::SaveDetails => ui.get_save_details_spot(),
            LauncherSpot::CancelDetails => ui.get_cancel_details_spot(),
            LauncherSpot::Card(at) => ui.invoke_card_spot(index(at)),
            LauncherSpot::CardMenu(at) => ui.invoke_menu_spot(index(at)),
            LauncherSpot::Play => ui.get_play_spot(),
            LauncherSpot::GameSettings => ui.get_game_settings_row_spot(),
            LauncherSpot::SavesRow => ui.get_saves_row_spot(),
            LauncherSpot::PatchesRow => ui.get_patches_row_spot(),
            LauncherSpot::RemoveRow => ui.get_remove_row_spot(),
            LauncherSpot::AddFolder => ui.get_add_folder_spot(),
            LauncherSpot::AddFile => ui.get_add_file_spot(),
            LauncherSpot::ConfirmRemove => ui.get_confirm_remove_spot(),
            LauncherSpot::CancelRemove => ui.get_cancel_remove_spot(),
            LauncherSpot::CancelImport => ui.get_cancel_import_spot(),
            LauncherSpot::ExportSaves => ui.get_export_spot(),
            LauncherSpot::ImportSaves => ui.get_import_spot(),
            LauncherSpot::UndoSaves => ui.get_undo_spot(),
            LauncherSpot::ImportFolder => ui.get_import_folder_spot(),
            LauncherSpot::ImportFile => ui.get_import_file_spot(),
            LauncherSpot::ReplaceSaves => ui.get_replace_saves_spot(),
            LauncherSpot::KeepSaves => ui.get_keep_saves_spot(),
            LauncherSpot::KeepArchive => ui.get_keep_archive_spot(),
            LauncherSpot::DeleteArchive => ui.get_delete_archive_spot(),
            LauncherSpot::AllowShared => ui.get_allow_shared_spot(),
            LauncherSpot::SkipShared => ui.get_skip_shared_spot(),
            LauncherSpot::AddPatch => ui.get_add_patch_spot(),
            LauncherSpot::AddPatchFolder => ui.get_add_patch_folder_spot(),
            LauncherSpot::AddPatchFile => ui.get_add_patch_file_spot(),
            LauncherSpot::ResetPatches => ui.get_reset_patches_spot(),
            LauncherSpot::PatchSwitch(at) => ui.invoke_patch_switch_spot(index(at)),
            LauncherSpot::PatchUp(at) => ui.invoke_patch_up_spot(index(at)),
            LauncherSpot::PatchDown(at) => ui.invoke_patch_down_spot(index(at)),
            LauncherSpot::PatchRemove(at) => ui.invoke_patch_remove_spot(index(at)),
            LauncherSpot::ConfirmRemovePatch => ui.get_confirm_remove_patch_spot(),
            LauncherSpot::Option(at) => ui.invoke_option_spot(index(at)),
            LauncherSpot::Message => ui.get_message_spot(),
        };
        #[allow(clippy::cast_possible_truncation)]
        let at = |logical: f32| (logical * self.scale).round() as i32;
        (at(spot.x), at(spot.y))
    }

    /// The cards the search selects, as the places of their games.
    pub fn shown_games(&self) -> Vec<usize> {
        let games = self.ui.get_games();
        (0..slint::Model::row_count(&games))
            .filter_map(|row| slint::Model::row_data(&games, row))
            .filter_map(|item| place(item.id))
            .collect()
    }

    /// The scale factor the launcher is laid out at.
    pub fn scale(&self) -> f32 {
        self.scale
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    /// The folded and the unfolded screen of the Honor Magic V2, and a landscape window.
    const SIZES: [(u32, u32); 3] = [(1060, 2376), (2156, 2344), (960, 540)];

    fn descriptor(title: &str, archive: bool) -> GameDescriptor {
        GameDescriptor {
            title: title.to_owned(),
            slug: title.to_lowercase().replace(' ', "-"),
            icon: None,
            source_path: std::path::PathBuf::from(format!("/games/{title}")),
            is_archive: archive,
            engine_version: "WOLF RPG v3.31".to_owned(),
            game_version: None,
            is_installable: false,
            is_favorite: false,
        }
    }

    fn games(count: usize) -> Vec<GameDescriptor> {
        (0..count)
            .map(|at| descriptor(&format!("Game {at}"), at % 2 == 1))
            .collect()
    }

    fn launcher(count: usize, size: (u32, u32)) -> SlintLauncher {
        let mut launcher = SlintLauncher::new();
        let list = games(count);
        launcher.set_games(&list, vec![String::new(); count]);
        launcher.set_saves_available(true);
        launcher.set_patches_available(true);
        launcher.resize(size.0, size.1);
        launcher.refresh();
        launcher
    }

    /// Taps `which`. A shelf tile has no dots: its `CardMenu` spot is the tile itself, which is
    /// held past the long press to open the actions, as a finger does.
    fn tap(launcher: &mut SlintLauncher, which: LauncherSpot) {
        launcher.refresh();
        let (x, y) = launcher.spot(which);
        let held = match which {
            LauncherSpot::CardMenu(at) => launcher.spot(LauncherSpot::Card(at)).0 == x,
            _ => false,
        };
        #[allow(clippy::cast_precision_loss)]
        let (x, y) = (x as f32, y as f32);
        launcher.dispatch_pointer(x, y, PointerPhase::Press);
        if held {
            // Slint's long press runs on the wall clock, and the shelf's flick area hands the press
            // on after a moment: tick in steps, as frames do.
            for _ in 0..7 {
                std::thread::sleep(Duration::from_millis(100));
                launcher.advance(Duration::from_millis(100));
            }
        }
        launcher.dispatch_pointer(x, y, PointerPhase::Release);
        launcher.refresh();
    }

    #[test]
    fn a_controller_walks_the_cards_and_stops_at_the_ends() {
        let mut launcher = launcher(5, (960, 540));
        assert_eq!(launcher.focused_index(), 0, "the first card has the focus");
        launcher.focus_prev();
        assert_eq!(launcher.focused_index(), 0, "not before the first");
        launcher.focus_next();
        launcher.focus_next();
        assert_eq!(launcher.focused_index(), 2);
        launcher.focus_down(2);
        assert_eq!(launcher.focused_index(), 4);
        launcher.focus_down(2);
        assert_eq!(launcher.focused_index(), 4, "the last card holds");
        launcher.focus_up(2);
        assert_eq!(launcher.focused_index(), 2);
        launcher.focus_up(9);
        assert_eq!(
            launcher.focused_index(),
            0,
            "a row past the top is the first card"
        );
        launcher.set_focused_index(99);
        assert_eq!(launcher.focused_index(), 4);
        assert!(launcher.columns() >= 1);
    }

    #[test]
    fn a_library_with_no_games_has_nothing_to_focus() {
        let mut launcher = launcher(0, (960, 540));
        assert_eq!(launcher.focused_index(), -1);
        launcher.focus_next();
        launcher.focus_down(3);
        assert_eq!(launcher.focused_index(), -1);
        assert_eq!(launcher.activate_focused(), None);
        assert!(!launcher.press_primary());
        assert!(!launcher.open_focused_actions());
        assert!(launcher.take_events().is_empty());
    }

    #[test]
    fn confirm_starts_the_game_under_the_focus_and_answers_a_sheet_with_its_main_button() {
        let mut launcher = launcher(4, (960, 540));
        launcher.set_focused_index(2);
        assert_eq!(launcher.activate_focused(), Some(2));
        assert!(launcher.press_primary());
        assert_eq!(launcher.take_events(), [LauncherUiEvent::Launch(2)]);
        // The sheet of a game, then confirm on it plays that game.
        launcher.set_focused_index(0);
        assert!(launcher.open_focused_actions());
        assert!(launcher.has_dialog());
        assert!(launcher.press_primary());
        assert_eq!(launcher.take_events(), [LauncherUiEvent::Launch(0)]);
        // While a sheet is up the sheet is answered, not another card started.
        assert!(!launcher.open_focused_actions());
    }

    #[test]
    fn select_swaps_the_layout_and_the_shoulders_step_the_order() {
        let mut launcher = launcher(3, (960, 540));
        let first = launcher.layout_mode();
        launcher.toggle_layout();
        assert_ne!(launcher.layout_mode(), first);
        launcher.toggle_layout();
        assert_eq!(launcher.layout_mode(), first);
        let sort = launcher.sort_mode();
        launcher.step_sort(true);
        let next = launcher.sort_mode();
        assert_ne!(next, sort);
        launcher.step_sort(false);
        assert_eq!(launcher.sort_mode(), sort);
    }

    #[test]
    fn the_search_row_opens_and_closes_with_the_x_button() {
        let mut launcher = launcher(3, (960, 540));
        assert!(!launcher.is_search_open());
        launcher.toggle_search();
        assert!(launcher.is_search_open());
        launcher.toggle_search();
        assert!(!launcher.is_search_open());
    }

    /// Writes the frame as a PNG when `LAUNCHER_DUMP` names a folder (a look at the layout).
    fn dump(name: &str, launcher: &mut SlintLauncher) {
        let Ok(folder) = std::env::var("LAUNCHER_DUMP") else {
            return;
        };
        let (width, height) = launcher.size();
        let mut frame = vec![0u32; width as usize * height as usize];
        launcher.render(&mut frame, width, height);
        let mut rgb = Vec::with_capacity(frame.len() * 3);
        for pixel in frame {
            let [_, red, green, blue] = pixel.to_be_bytes();
            rgb.extend([red, green, blue]);
        }
        let file = std::fs::File::create(format!("{folder}/{name}.png")).unwrap();
        let mut encoder = png::Encoder::new(file, width, height);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        encoder
            .write_header()
            .unwrap()
            .write_image_data(&rgb)
            .unwrap();
    }

    #[test]
    fn it_renders_on_every_screen_without_panicking() {
        for size in SIZES {
            for count in [0, 1, 3, 12] {
                let mut launcher = launcher(count, size);
                let mut frame = vec![0xdead_beef_u32; size.0 as usize * size.1 as usize];
                assert!(launcher.render(&mut frame, size.0, size.1) || !launcher.has_fresh_frame());
                // The background is the slate of the Material 3 dark theme, and opaque.
                assert_eq!(frame[0] & 0xff00_0000, 0, "{size:?} {count}");
                let counted = frame
                    .iter()
                    .filter(|&&pixel| pixel == frame[frame.len() - 1])
                    .count();
                assert!(counted > 0 && counted < frame.len(), "{size:?} {count}");
                dump(
                    &format!("library_{count}_{}x{}", size.0, size.1),
                    &mut launcher,
                );
            }
        }
    }

    #[test]
    fn a_tap_on_a_card_launches_that_game() {
        for size in SIZES {
            let mut launcher = launcher(3, size);
            for at in 0..3 {
                tap(&mut launcher, LauncherSpot::Card(at));
                assert_eq!(
                    launcher.take_events(),
                    [LauncherUiEvent::Launch(at)],
                    "{size:?}"
                );
            }
        }
    }

    #[test]
    fn the_gear_and_add_game_buttons_report_themselves() {
        let mut launcher = launcher(2, SIZES[0]);
        tap(&mut launcher, LauncherSpot::Settings);
        assert_eq!(launcher.take_events(), [LauncherUiEvent::OpenSettings]);
        tap(&mut launcher, LauncherSpot::Add);
        assert!(launcher.has_dialog(), "the add sheet opens");
        assert!(launcher.take_events().is_empty());
        dump("add_sheet", &mut launcher);
        tap(&mut launcher, LauncherSpot::AddFolder);
        assert_eq!(launcher.take_events(), [LauncherUiEvent::AddGameFolder]);
        assert!(!launcher.has_dialog());
        tap(&mut launcher, LauncherSpot::Add);
        tap(&mut launcher, LauncherSpot::AddFile);
        assert_eq!(launcher.take_events(), [LauncherUiEvent::AddGameFile]);
    }

    #[test]
    fn the_empty_library_offers_to_add_a_game() {
        let mut launcher = launcher(0, SIZES[0]);
        tap(&mut launcher, LauncherSpot::EmptyAdd);
        assert!(launcher.has_dialog());
        assert!(launcher.back());
        assert!(!launcher.has_dialog());
        assert!(!launcher.back(), "Back on the bare library leaves");
    }

    #[test]
    fn the_dots_of_a_card_open_its_actions() {
        let mut launcher = launcher(4, SIZES[1]);
        tap(&mut launcher, LauncherSpot::CardMenu(2));
        assert!(launcher.take_events().is_empty());
        assert!(launcher.has_dialog());
        dump("actions", &mut launcher);
        tap(&mut launcher, LauncherSpot::Play);
        assert_eq!(launcher.take_events(), [LauncherUiEvent::Launch(2)]);
        tap(&mut launcher, LauncherSpot::CardMenu(0));
        tap(&mut launcher, LauncherSpot::GameSettings);
        assert_eq!(
            launcher.take_events(),
            [LauncherUiEvent::OpenGameSettings(0)]
        );
        tap(&mut launcher, LauncherSpot::CardMenu(1));
        tap(&mut launcher, LauncherSpot::SavesRow);
        assert_eq!(launcher.take_events(), [LauncherUiEvent::OpenSaves(1)]);
        // The saves open inside the game sheet, which stays up until it is closed.
        assert!(launcher.has_dialog());
        assert!(launcher.back());
        assert!(!launcher.has_dialog());
        tap(&mut launcher, LauncherSpot::CardMenu(3));
        tap(&mut launcher, LauncherSpot::PatchesRow);
        assert_eq!(launcher.take_events(), [LauncherUiEvent::OpenPatches(3)]);
        assert!(launcher.has_dialog());
    }

    #[test]
    fn the_saves_and_patches_open_inside_the_game_sheet_and_name_its_game() {
        let mut launcher = launcher(3, SIZES[0]);
        // Straight to the saves, as a front end (or a test) may: the sheet knows whose they are.
        launcher.show_saves(2, "2 saves", false);
        launcher.refresh();
        assert!(launcher.has_dialog());
        let item = launcher.ui.get_action_item();
        assert_eq!(item.id, 2);
        assert_eq!(item.title.text, "Game 2");
        assert_eq!(item.path, "/games/Game 2");
        launcher.show_patches(1, &[]);
        assert_eq!(launcher.ui.get_action_item().title.text, "Game 1");
        assert_eq!(launcher.saves_game(), Some(2));
        assert_eq!(launcher.patches_game(), Some(1));
        // Back collapses what is open one section at a time, then the sheet itself.
        assert!(launcher.back());
        assert_eq!(launcher.saves_game(), None);
        assert!(launcher.back());
        assert_eq!(launcher.patches_game(), None);
        assert!(!launcher.has_dialog());
        assert!(!launcher.back());
    }

    #[test]
    fn a_section_header_opens_and_closes_its_body_in_place() {
        let mut launcher = launcher(2, SIZES[1]);
        tap(&mut launcher, LauncherSpot::CardMenu(1));
        // The host answers the request for the saves by showing them.
        tap(&mut launcher, LauncherSpot::SavesRow);
        assert_eq!(launcher.take_events(), [LauncherUiEvent::OpenSaves(1)]);
        launcher.show_saves(1, "1 save", true);
        launcher.refresh();
        assert_eq!(launcher.saves_game(), Some(1));
        // The patches ask next: the saves fold up, the patches are requested.
        tap(&mut launcher, LauncherSpot::PatchesRow);
        assert_eq!(launcher.take_events(), [LauncherUiEvent::OpenPatches(1)]);
        assert_eq!(launcher.saves_game(), None);
        launcher.show_patches(1, &[]);
        launcher.refresh();
        assert_eq!(launcher.patches_game(), Some(1));
        // A second tap on the header folds the body up and leaves the sheet.
        tap(&mut launcher, LauncherSpot::PatchesRow);
        assert!(launcher.take_events().is_empty());
        assert_eq!(launcher.patches_game(), None);
        assert!(launcher.has_dialog(), "the sheet itself stays");
        assert!(launcher.back());
        assert!(!launcher.has_dialog());
    }

    #[test]
    fn the_sheet_shows_the_counts_the_game_has_now() {
        let mut launcher = launcher(2, SIZES[0]);
        tap(&mut launcher, LauncherSpot::CardMenu(0));
        assert_eq!(launcher.ui.get_action_item().saves_count, 0);
        launcher.set_counts(&[3, 0], &[1, 0]);
        let item = launcher.ui.get_action_item();
        assert_eq!((item.saves_count, item.patches_count), (3, 1));
    }

    #[test]
    fn escape_clears_the_search_and_closes_its_row() {
        let mut launcher = launcher(3, SIZES[0]);
        tap(&mut launcher, LauncherSpot::SearchToggle);
        launcher.type_text("game 1");
        launcher.refresh();
        assert_eq!(launcher.shown_games(), [1]);
        launcher.press_key("\u{1b}");
        launcher.refresh();
        assert_eq!(launcher.search_text(), "");
        assert!(!launcher.is_search_open());
        assert_eq!(launcher.shown_games(), [0, 1, 2], "every card is back");
    }

    #[test]
    fn removing_a_game_asks_first() {
        let mut launcher = launcher(3, SIZES[0]);
        tap(&mut launcher, LauncherSpot::CardMenu(1));
        tap(&mut launcher, LauncherSpot::RemoveRow);
        assert!(
            launcher.take_events().is_empty(),
            "the question comes first"
        );
        dump("confirm_remove", &mut launcher);
        tap(&mut launcher, LauncherSpot::CancelRemove);
        assert!(launcher.take_events().is_empty());
        assert!(!launcher.has_dialog());
        tap(&mut launcher, LauncherSpot::CardMenu(1));
        tap(&mut launcher, LauncherSpot::RemoveRow);
        tap(&mut launcher, LauncherSpot::ConfirmRemove);
        assert_eq!(launcher.take_events(), [LauncherUiEvent::Remove(1)]);
    }

    #[test]
    fn a_long_press_opens_the_actions_and_does_not_launch() {
        let mut launcher = launcher(3, SIZES[0]);
        launcher.refresh();
        let (x, y) = launcher.spot(LauncherSpot::Card(0));
        #[allow(clippy::cast_precision_loss)]
        let (x, y) = (x as f32, y as f32);
        launcher.dispatch_pointer(x, y, PointerPhase::Press);
        std::thread::sleep(Duration::from_millis(700));
        launcher.advance(Duration::from_millis(700));
        launcher.dispatch_pointer(x, y, PointerPhase::Release);
        launcher.refresh();
        assert!(launcher.has_dialog(), "the actions are up");
        assert!(launcher.take_events().is_empty(), "the release is no tap");
    }

    #[test]
    fn a_drag_scrolls_the_grid_and_launches_nothing() {
        let mut launcher = launcher(12, SIZES[2]);
        launcher.refresh();
        let before = launcher.spot(LauncherSpot::Card(0));
        let (x, mut y) = (before.0 as f32, before.1 as f32);
        launcher.dispatch_pointer(x, y, PointerPhase::Press);
        for _ in 0..12 {
            std::thread::sleep(Duration::from_millis(8));
            y -= 18.0;
            launcher.advance(Duration::from_millis(8));
            launcher.dispatch_pointer(x, y, PointerPhase::Move);
        }
        launcher.dispatch_pointer(x, y, PointerPhase::Release);
        launcher.refresh();
        assert!(launcher.take_events().is_empty(), "a drag is no tap");
        let after = launcher.spot(LauncherSpot::Card(0));
        assert!(after.1 < before.1, "{before:?} -> {after:?}");
    }

    #[test]
    fn the_import_shows_its_progress_and_can_be_cancelled() {
        let mut launcher = launcher(2, SIZES[0]);
        launcher.set_import(Some(&ImportShown {
            title: "Adding Game".to_owned(),
            fraction: 0.4,
            status: "12 of 340 files, 54 of 800 MB".to_owned(),
        }));
        launcher.refresh();
        assert!(launcher.is_importing());
        assert!(launcher.has_dialog());
        dump("importing", &mut launcher);
        // The library behind it takes no touch while it runs.
        let (x, y) = launcher.spot(LauncherSpot::Card(0));
        #[allow(clippy::cast_precision_loss)]
        launcher.dispatch_pointer(x as f32, y as f32, PointerPhase::Press);
        #[allow(clippy::cast_precision_loss)]
        launcher.dispatch_pointer(x as f32, y as f32, PointerPhase::Release);
        assert!(launcher.take_events().is_empty());
        tap(&mut launcher, LauncherSpot::CancelImport);
        assert_eq!(launcher.take_events(), [LauncherUiEvent::CancelImport]);
        assert!(launcher.back());
        assert_eq!(launcher.take_events(), [LauncherUiEvent::CancelImport]);
        launcher.set_import(None);
        assert!(!launcher.is_importing());
    }

    #[test]
    fn a_message_shows_and_is_dismissed() {
        let mut launcher = launcher(2, SIZES[0]);
        launcher.set_message(Some("Game 0: cannot start"), false);
        launcher.refresh();
        dump("message", &mut launcher);
        tap(&mut launcher, LauncherSpot::Message);
        // The "OK" lies at the right end of the strip; the middle is the text.
        assert!(launcher.take_events().is_empty());
        launcher.set_message(Some("Added"), true);
        launcher.set_message(None, false);
    }

    #[test]
    fn the_saves_sheet_exports_imports_and_undoes() {
        let mut launcher = launcher(2, SIZES[0]);
        launcher.show_saves(1, "3 saves, newest 2026-10-31 18:20", true);
        launcher.refresh();
        assert_eq!(launcher.saves_game(), Some(1));
        dump("saves", &mut launcher);
        tap(&mut launcher, LauncherSpot::ExportSaves);
        assert_eq!(launcher.take_events(), [LauncherUiEvent::ExportSaves]);
        tap(&mut launcher, LauncherSpot::UndoSaves);
        assert_eq!(launcher.take_events(), [LauncherUiEvent::UndoSaves]);
        tap(&mut launcher, LauncherSpot::ImportSaves);
        assert!(launcher.take_events().is_empty(), "a choice comes first");
        tap(&mut launcher, LauncherSpot::ImportFolder);
        assert_eq!(launcher.take_events(), [LauncherUiEvent::ImportSavesFolder]);
        tap(&mut launcher, LauncherSpot::ImportSaves);
        tap(&mut launcher, LauncherSpot::ImportFile);
        assert_eq!(launcher.take_events(), [LauncherUiEvent::ImportSavesFile]);
        // With nothing to undo, the row is greyed and does nothing.
        launcher.update_saves("No saves yet", false);
        tap(&mut launcher, LauncherSpot::UndoSaves);
        assert!(launcher.take_events().is_empty());
        assert!(launcher.back());
        assert_eq!(launcher.saves_game(), None);
    }

    #[test]
    fn the_replace_question_answers_both_ways_and_back_declines() {
        let mut launcher = launcher(2, SIZES[0]);
        launcher.show_saves(0, "No saves yet", false);
        launcher.ask_import_saves(3, "backup.zip");
        launcher.refresh();
        dump("ask_saves", &mut launcher);
        tap(&mut launcher, LauncherSpot::ReplaceSaves);
        assert_eq!(
            launcher.take_events(),
            [LauncherUiEvent::ConfirmSavesImport]
        );
        launcher.ask_import_saves(1, "backup.zip");
        tap(&mut launcher, LauncherSpot::KeepSaves);
        assert_eq!(
            launcher.take_events(),
            [LauncherUiEvent::DeclineSavesImport]
        );
        launcher.ask_import_saves(1, "backup.zip");
        assert!(launcher.back());
        assert_eq!(
            launcher.take_events(),
            [LauncherUiEvent::DeclineSavesImport]
        );
    }

    #[test]
    fn the_patches_sheet_lists_and_changes_patches() {
        let mut launcher = launcher(2, SIZES[1]);
        let patches = [
            PatchData {
                name: "Translation".to_owned(),
                enabled: true,
            },
            PatchData {
                name: "Fixes".to_owned(),
                enabled: false,
            },
        ];
        launcher.show_patches(1, &patches);
        launcher.refresh();
        assert_eq!(launcher.patches_game(), Some(1));
        assert_eq!(launcher.patches().len(), 2);
        dump("patches", &mut launcher);
        tap(&mut launcher, LauncherSpot::PatchSwitch(1));
        assert_eq!(launcher.take_events(), [LauncherUiEvent::TogglePatch(1)]);
        tap(&mut launcher, LauncherSpot::PatchDown(0));
        assert_eq!(launcher.take_events(), [LauncherUiEvent::MovePatchDown(0)]);
        tap(&mut launcher, LauncherSpot::PatchUp(1));
        assert_eq!(launcher.take_events(), [LauncherUiEvent::MovePatchUp(1)]);
        // The top patch cannot go up.
        tap(&mut launcher, LauncherSpot::PatchUp(0));
        assert!(launcher.take_events().is_empty());
        tap(&mut launcher, LauncherSpot::ResetPatches);
        assert_eq!(launcher.take_events(), [LauncherUiEvent::ResetPatches]);
        // Removing asks first.
        tap(&mut launcher, LauncherSpot::PatchRemove(1));
        assert!(launcher.take_events().is_empty());
        tap(&mut launcher, LauncherSpot::ConfirmRemovePatch);
        assert_eq!(launcher.take_events(), [LauncherUiEvent::RemovePatch(1)]);
        tap(&mut launcher, LauncherSpot::AddPatch);
        tap(&mut launcher, LauncherSpot::AddPatchFolder);
        assert_eq!(launcher.take_events(), [LauncherUiEvent::AddPatchFolder]);
        tap(&mut launcher, LauncherSpot::AddPatch);
        tap(&mut launcher, LauncherSpot::AddPatchFile);
        assert_eq!(launcher.take_events(), [LauncherUiEvent::AddPatchFile]);
        assert!(launcher.back());
        assert_eq!(launcher.patches_game(), None);
    }

    fn installable(title: &str) -> GameDescriptor {
        GameDescriptor {
            title: title.to_owned(),
            slug: title.to_lowercase().replace(' ', "-"),
            icon: None,
            source_path: std::path::PathBuf::from(format!("/games/{title}.7z")),
            is_archive: true,
            engine_version: "Archive (.7z)".to_owned(),
            game_version: None,
            is_installable: true,
            is_favorite: false,
        }
    }

    #[test]
    fn an_installable_card_opens_its_sheet_and_installs_instead_of_launching() {
        let mut launcher = SlintLauncher::new();
        launcher.set_games(
            &[descriptor("Played", false), installable("Packed")],
            vec![String::new(); 2],
        );
        launcher.set_saves_available(true);
        launcher.set_patches_available(true);
        launcher.resize(SIZES[0].0, SIZES[0].1);
        launcher.refresh();
        // The shelf is sorted by title: "Packed" is card 0 and game 1 of the list.
        tap(&mut launcher, LauncherSpot::Card(0));
        assert!(
            launcher.take_events().is_empty(),
            "a tap does not launch an archive"
        );
        assert!(launcher.has_dialog(), "it opens the sheet");
        assert_eq!(launcher.play_row_text(), "Install Game");
        dump("install_sheet", &mut launcher);
        tap(&mut launcher, LauncherSpot::Play);
        assert_eq!(launcher.take_events(), [LauncherUiEvent::InstallGame(1)]);
        assert!(
            !launcher.has_dialog(),
            "the sheet closes for the progress bar"
        );
        // A game that is installed still plays.
        tap(&mut launcher, LauncherSpot::CardMenu(1));
        assert_eq!(launcher.play_row_text(), "Play");
        tap(&mut launcher, LauncherSpot::Play);
        assert_eq!(launcher.take_events(), [LauncherUiEvent::Launch(0)]);
    }

    #[test]
    fn the_sheet_of_an_installable_card_folds_the_rows_that_need_a_game() {
        let mut launcher = SlintLauncher::new();
        launcher.set_games(&[installable("Packed")], vec![String::new()]);
        launcher.set_saves_available(true);
        launcher.set_patches_available(true);
        launcher.resize(SIZES[0].0, SIZES[0].1);
        launcher.refresh();
        tap(&mut launcher, LauncherSpot::CardMenu(0));
        assert!(launcher.has_dialog());
        assert_eq!(launcher.sheet_rows_shown(), (false, false, false));
    }

    #[test]
    fn the_question_about_the_original_archive_keeps_or_deletes_it() {
        let mut launcher = launcher(1, SIZES[0]);
        launcher.ask_delete_archive("Packed", "Packed.7z");
        launcher.refresh();
        assert!(launcher.has_dialog());
        assert!(
            launcher
                .dialog_text()
                .contains("'Packed' is installed and ready to play")
        );
        assert!(
            launcher
                .dialog_text()
                .contains("Delete the original archive")
        );
        dump("ask_delete_archive", &mut launcher);
        tap(&mut launcher, LauncherSpot::KeepArchive);
        assert_eq!(launcher.take_events(), [LauncherUiEvent::KeepArchive]);
        assert!(!launcher.has_dialog());
        launcher.ask_delete_archive("Packed", "Packed.7z");
        tap(&mut launcher, LauncherSpot::DeleteArchive);
        assert_eq!(launcher.take_events(), [LauncherUiEvent::DeleteArchive]);
        assert!(!launcher.has_dialog());
        // Back keeps the archive.
        launcher.ask_delete_archive("Packed", "Packed.7z");
        assert!(launcher.back());
        assert_eq!(launcher.take_events(), [LauncherUiEvent::KeepArchive]);
    }

    #[test]
    fn the_shared_folder_question_is_asked_once_over_nothing_else() {
        let mut launcher = launcher(1, SIZES[0]);
        launcher.ask_shared_folder("/storage/emulated/0/EASYWolf");
        launcher.refresh();
        dump("ask_shared", &mut launcher);
        tap(&mut launcher, LauncherSpot::AllowShared);
        assert_eq!(launcher.take_events(), [LauncherUiEvent::AllowSharedFolder]);
        launcher.ask_shared_folder("/storage/emulated/0/EASYWolf");
        tap(&mut launcher, LauncherSpot::SkipShared);
        assert_eq!(launcher.take_events(), [LauncherUiEvent::SkipSharedFolder]);
        tap(&mut launcher, LauncherSpot::Add);
        launcher.ask_shared_folder("/x");
        assert!(launcher.take_events().is_empty(), "not asked over a sheet");
    }

    #[test]
    fn library_options_are_listed_and_chosen() {
        let mut launcher = launcher(1, SIZES[0]);
        launcher.set_options(&[
            ("Choose a file".to_owned(), "Soundfont: Built-in".to_owned()),
            ("Shared folder".to_owned(), "Off, tap to allow".to_owned()),
        ]);
        launcher.refresh();
        tap(&mut launcher, LauncherSpot::Options);
        assert!(launcher.has_dialog());
        dump("options", &mut launcher);
        tap(&mut launcher, LauncherSpot::Option(1));
        assert_eq!(launcher.take_events(), [LauncherUiEvent::Option(1)]);
        assert!(!launcher.has_dialog());
    }

    #[test]
    fn a_library_of_more_than_four_games_can_be_searched() {
        let mut launcher = launcher(6, SIZES[0]);
        assert_eq!(launcher.shown_games().len(), 6);
        tap(&mut launcher, LauncherSpot::Search);
        assert!(launcher.wants_text_input(), "the field has the focus");
        launcher.type_text("game 3");
        launcher.refresh();
        assert_eq!(launcher.search_text(), "game 3");
        assert_eq!(launcher.shown_games(), [3]);
        // The card that is left starts the game it names, not the first of the list.
        tap(&mut launcher, LauncherSpot::Card(0));
        assert_eq!(launcher.take_events(), [LauncherUiEvent::Launch(3)]);
        dump("search", &mut launcher);
        for _ in 0..6 {
            launcher.backspace();
        }
        launcher.refresh();
        assert_eq!(launcher.shown_games().len(), 6);
    }

    #[test]
    fn a_small_library_has_no_search() {
        let mut launcher = launcher(4, SIZES[0]);
        launcher.refresh();
        tap(&mut launcher, LauncherSpot::Search);
        assert!(!launcher.wants_text_input());
    }

    #[test]
    fn japanese_titles_are_rasterized_and_ascii_ones_are_left_to_slint() {
        let launcher = launcher(1, SIZES[0]);
        let ascii = launcher.label("Wolf Game 2", 15.0, TEXT_COLOR);
        assert!(!ascii.has_art);
        assert_eq!(ascii.text, "Wolf Game 2");
        let japanese = launcher.label("狼の冒険", 15.0, TEXT_COLOR);
        assert!(japanese.has_art, "Slint's glyphs do not cover it");
        assert!(japanese.art.size().width > 0 && japanese.art.size().height > 0);
    }

    #[test]
    fn a_japanese_game_is_listed_with_its_title_drawn() {
        let mut launcher = SlintLauncher::new();
        launcher.set_games(&[descriptor("狼の冒険", false)], vec![String::new()]);
        launcher.resize(1060, 2376);
        launcher.refresh();
        let items = launcher.ui.get_games();
        let item = slint::Model::row_data(&items, 0).unwrap();
        assert!(item.title.has_art);
        dump("japanese", &mut launcher);
    }

    #[test]
    fn the_card_count_follows_the_width() {
        // A 440 logical pixel phone: 3 columns; an unfolded 680: 4; a 924 landscape window: 5.
        let columns = |size: (u32, u32)| {
            let mut launcher = launcher(12, size);
            launcher.refresh();
            let first = launcher.spot(LauncherSpot::Card(0)).1;
            (0..12)
                .take_while(|&at| launcher.spot(LauncherSpot::Card(at)).1 == first)
                .count()
        };
        assert_eq!(columns(SIZES[0]), 3);
        assert_eq!(columns(SIZES[1]), 4);
        assert_eq!(columns(SIZES[2]), 5);
    }

    #[test]
    fn the_layout_switch_toggles_between_the_shelf_and_the_list() {
        for size in SIZES {
            let mut launcher = launcher(3, size);
            assert_eq!(launcher.layout_mode(), LayoutMode::Grid);
            tap(&mut launcher, LauncherSpot::LayoutToggle);
            assert_eq!(launcher.layout_mode(), LayoutMode::List, "{size:?}");
            assert!(
                launcher.take_events().is_empty(),
                "a switch launches nothing"
            );
            tap(&mut launcher, LauncherSpot::LayoutToggle);
            assert_eq!(launcher.layout_mode(), LayoutMode::Grid, "{size:?}");
        }
        // The front end can restore the player's last choice.
        let mut launcher = launcher(3, SIZES[0]);
        launcher.set_layout_mode(LayoutMode::List);
        assert_eq!(launcher.layout_mode(), LayoutMode::List);
    }

    #[test]
    fn the_cards_and_their_dots_are_hit_in_both_layouts() {
        for size in SIZES {
            for mode in [LayoutMode::Grid, LayoutMode::List] {
                let mut launcher = launcher(7, size);
                launcher.set_layout_mode(mode);
                launcher.refresh();
                for at in 0..3 {
                    tap(&mut launcher, LauncherSpot::Card(at));
                    assert_eq!(
                        launcher.take_events(),
                        [LauncherUiEvent::Launch(at)],
                        "{size:?} {mode:?}"
                    );
                    tap(&mut launcher, LauncherSpot::CardMenu(at));
                    let events = launcher.take_events();
                    assert!(events.is_empty(), "{size:?} {mode:?} {at}: {events:?}");
                    assert!(
                        launcher.has_dialog(),
                        "{size:?} {mode:?} {at}: the actions open"
                    );
                    tap(&mut launcher, LauncherSpot::Play);
                    assert_eq!(
                        launcher.take_events(),
                        [LauncherUiEvent::Launch(at)],
                        "{size:?} {mode:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn the_list_has_one_row_to_a_line_and_the_shelf_several() {
        let mut launcher = launcher(6, SIZES[1]);
        launcher.refresh();
        let shelf_first = launcher.spot(LauncherSpot::Card(0)).1;
        assert_eq!(launcher.spot(LauncherSpot::Card(1)).1, shelf_first);
        launcher.set_layout_mode(LayoutMode::List);
        launcher.refresh();
        let rows: Vec<i32> = (0..3)
            .map(|at| launcher.spot(LauncherSpot::Card(at)).1)
            .collect();
        assert!(rows[0] < rows[1] && rows[1] < rows[2], "{rows:?}");
        // Each row is 68 logical pixels high with 8 between them.
        let step = 76.0 * launcher.scale();
        #[allow(clippy::cast_precision_loss)]
        let measured = (rows[1] - rows[0]) as f32;
        assert!((measured - step).abs() <= 1.0, "{measured} vs {step}");
    }

    #[test]
    fn the_search_row_opens_by_the_button_and_by_the_slash_key() {
        let make_launcher = launcher;
        let mut launcher = launcher(3, SIZES[0]);
        assert!(!launcher.is_search_open(), "a small library starts without");
        tap(&mut launcher, LauncherSpot::SearchToggle);
        assert!(launcher.is_search_open());
        assert!(launcher.wants_text_input(), "the cursor is in the field");
        launcher.type_text("game 1");
        launcher.refresh();
        assert_eq!(launcher.shown_games(), [1]);
        // Closing it clears the search, so no card stays hidden behind a field no one sees.
        tap(&mut launcher, LauncherSpot::SearchToggle);
        assert!(!launcher.is_search_open());
        launcher.refresh();
        assert_eq!(launcher.shown_games().len(), 3);

        let mut second = make_launcher(3, SIZES[0]);
        second.type_text("/");
        second.refresh();
        assert!(second.is_search_open(), "the slash key opens the search");
        assert!(second.wants_text_input());
        assert_eq!(second.search_text(), "", "the slash is not typed into it");
    }

    /// The bottom `rows` pixel rows of a frame of the launcher.
    fn bottom_of(launcher: &mut SlintLauncher, rows: usize) -> Vec<u32> {
        let (width, height) = launcher.size();
        let mut frame = vec![0u32; width as usize * height as usize];
        launcher.render(&mut frame, width, height);
        frame.split_off(frame.len() - rows * width as usize)
    }

    #[test]
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    fn the_footer_hints_follow_the_controls_in_use() {
        let mut launcher = launcher(3, SIZES[1]);
        assert_eq!(launcher.input_hint_mode(), InputHintMode::Touch);
        let footer_rows = (32.0 * launcher.scale()).round() as usize - 4;
        let touch = bottom_of(&mut launcher, footer_rows);
        assert!(
            touch.iter().all(|&pixel| pixel == touch[0]),
            "a touch screen has no hints: the bottom is bare"
        );
        launcher.set_input_hint_mode(InputHintMode::Keyboard);
        launcher.refresh();
        assert_eq!(launcher.input_hint_mode(), InputHintMode::Keyboard);
        let keyboard = bottom_of(&mut launcher, footer_rows);
        assert!(
            keyboard.iter().any(|&pixel| pixel != keyboard[0]),
            "a keyboard sees [Enter] [/] [F2]"
        );
        launcher.set_input_hint_mode(InputHintMode::Controller);
        launcher.refresh();
        let controller = bottom_of(&mut launcher, footer_rows);
        assert!(controller.iter().any(|&pixel| pixel != controller[0]));
        assert_ne!(
            keyboard, controller,
            "[A] [Y] [Start] are not the keyboard's"
        );
        launcher.set_input_hint_mode(InputHintMode::Touch);
        launcher.refresh();
        assert_eq!(bottom_of(&mut launcher, footer_rows), touch);
    }

    #[test]
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    fn the_controller_hints_name_the_confirm_button_the_pad_has() {
        let mut launcher = launcher(3, SIZES[1]);
        let footer_rows = (32.0 * launcher.scale()).round() as usize - 4;
        launcher.set_input_hint_mode(InputHintMode::Controller);
        launcher.refresh();
        let bottom_right = bottom_of(&mut launcher, footer_rows);
        launcher.set_pad_swap(true);
        launcher.refresh();
        let swapped = bottom_of(&mut launcher, footer_rows);
        assert_ne!(
            bottom_right, swapped,
            "Launch is B, not A, when the right button confirms"
        );
        launcher.set_pad_swap(false);
        launcher.refresh();
        assert_eq!(bottom_of(&mut launcher, footer_rows), bottom_right);
    }

    #[test]
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    fn the_escape_keycap_of_the_search_is_a_keyboards() {
        let mut launcher = launcher(3, SIZES[1]);
        tap(&mut launcher, LauncherSpot::SearchToggle);
        assert!(launcher.is_search_open());
        let (width, _) = launcher.size();
        let band = |launcher: &mut SlintLauncher| {
            let (_, height) = launcher.size();
            let mut frame = vec![0u32; width as usize * height as usize];
            launcher.render(&mut frame, width, height);
            // The search row: under the 56 px app bar.
            let scale = launcher.scale();
            let (top, bottom) = (
                (56.0 * scale).round() as usize,
                (108.0 * scale).round() as usize,
            );
            frame[top * width as usize..bottom * width as usize].to_vec()
        };
        let touch = band(&mut launcher);
        launcher.set_input_hint_mode(InputHintMode::Keyboard);
        launcher.refresh();
        assert_ne!(band(&mut launcher), touch, "[ESC] shows for a keyboard");
        launcher.set_input_hint_mode(InputHintMode::Touch);
        launcher.refresh();
        assert_eq!(band(&mut launcher), touch);
    }

    #[test]
    fn a_game_is_worded_by_its_saves_and_patches_and_never_by_its_path() {
        use crate::slint_ui::GameText;
        let launcher = launcher(1, SIZES[0]);
        let text = launcher.ui.global::<GameText>();
        assert_eq!(text.invoke_saves(0), "0 Saves");
        assert_eq!(text.invoke_saves(1), "1 Save");
        assert_eq!(text.invoke_saves(3), "3 Saves");
        assert_eq!(text.invoke_patches(0), "0 Patches");
        assert_eq!(text.invoke_patches(1), "1 Patch");
        assert_eq!(text.invoke_patches(2), "2 Patches");
        // The list row takes its subtitle from these two alone.
        let source = include_str!("../ui/launcher/game_card.slint");
        let row = source.split("component GameListRow").nth(1).unwrap();
        let row = row.split("\n}\n").next().unwrap();
        assert!(
            !row.contains("game.path"),
            "a row never shows where the game is"
        );
    }

    #[test]
    fn the_sheet_names_the_engine_version_of_the_game() {
        let mut launcher = launcher(2, SIZES[1]);
        let mut list = games(2);
        list[1].engine_version = "WOLF RPG v2.10".to_owned();
        list[0].engine_version = String::new();
        launcher.set_games(&list, vec![String::new(); 2]);
        launcher.refresh();
        launcher.show_saves(1, "", false);
        assert_eq!(launcher.ui.get_action_item().engine_label, "WOLF RPG v2.10");
        launcher.show_saves(0, "", false);
        assert_eq!(launcher.ui.get_action_item().engine_label, "WOLF RPG");
    }

    #[test]
    fn the_game_version_is_apart_from_the_engine_version() {
        let mut launcher = launcher(2, SIZES[1]);
        let mut list = games(2);
        list[1].game_version = Some("v1.05".to_owned());
        launcher.set_games(&list, vec![String::new(); 2]);
        launcher.refresh();

        launcher.show_saves(1, "", false);
        let item = launcher.ui.get_action_item();
        assert_eq!(item.version_label, "v1.05");
        assert_eq!(
            item.engine_label, "WOLF RPG v3.31",
            "the engine is detected, not typed"
        );
        launcher.show_saves(0, "", false);
        let item = launcher.ui.get_action_item();
        assert_eq!(item.version_label, "", "a game with no version shows none");
        assert_eq!(item.engine_label, "WOLF RPG v3.31");
    }

    #[test]
    fn the_details_sheet_starts_from_the_game_version_and_leaves_the_engine_alone() {
        let mut launcher = starred_library(&[]);
        let mut list = games(1);
        list[0].game_version = Some("v1.05".to_owned());
        launcher.set_games(&list, vec![String::new()]);
        launcher.refresh();
        tap(&mut launcher, LauncherSpot::CardMenu(0));
        tap(&mut launcher, LauncherSpot::EditRow);
        assert_eq!(launcher.details_form().version, "v1.05");
        assert_eq!(
            launcher.ui.get_action_item().engine_label,
            "WOLF RPG v3.31",
            "the sheet's engine badge reads the detected version"
        );
    }

    /// Games titled `title`, with `saves` and `patches` each.
    fn counted_library() -> SlintLauncher {
        let mut launcher = SlintLauncher::new();
        let mut list = Vec::new();
        for title in ["beta", "Alpha", "delta", "Charlie"] {
            list.push(descriptor(title, false));
        }
        launcher.set_games(&list, vec![String::new(); 4]);
        // beta 2/0, Alpha 0/3, delta 5/1, Charlie 2/3.
        launcher.set_counts(&[2, 0, 5, 2], &[0, 3, 1, 3]);
        launcher.resize(SIZES[1].0, SIZES[1].1);
        launcher.refresh();
        launcher
    }

    #[test]
    fn the_sort_chip_cycles_the_five_orders_and_keeps_each_games_place() {
        let mut launcher = counted_library();
        assert_eq!(launcher.sort_mode(), LauncherSortMode::TitleAsc);
        // Titles A-Z ignoring case: Alpha(1) beta(0) Charlie(3) delta(2).
        assert_eq!(launcher.shown_games(), [1, 0, 3, 2]);
        for (mode, shown) in [
            (LauncherSortMode::TitleDesc, [2, 3, 0, 1]),
            // Most saves first, ties by title: delta 5, beta 2, Charlie 2, Alpha 0.
            (LauncherSortMode::MostSaves, [2, 0, 3, 1]),
            // Most patches first, ties by title: Alpha 3, Charlie 3, delta 1, beta 0.
            (LauncherSortMode::MostPatches, [1, 3, 2, 0]),
            // No game is starred: the favorites-first order is the order by title.
            (LauncherSortMode::FavoritesFirst, [1, 0, 3, 2]),
            (LauncherSortMode::TitleAsc, [1, 0, 3, 2]),
        ] {
            tap(&mut launcher, LauncherSpot::Sort);
            launcher.take_events();
            launcher.refresh();
            assert_eq!(launcher.sort_mode(), mode);
            assert_eq!(launcher.shown_games(), shown, "{mode:?}");
        }
    }

    /// Four games, `beta`, `Alpha`, `delta` and `Charlie` (places 0 to 3), with the places in
    /// `starred` starred.
    fn starred_library(starred: &[usize]) -> SlintLauncher {
        let mut launcher = SlintLauncher::new();
        let mut list = Vec::new();
        for (at, title) in ["beta", "Alpha", "delta", "Charlie"]
            .into_iter()
            .enumerate()
        {
            let mut game = descriptor(title, false);
            game.is_favorite = starred.contains(&at);
            list.push(game);
        }
        launcher.set_games(&list, vec![String::new(); 4]);
        launcher.resize(SIZES[1].0, SIZES[1].1);
        launcher.refresh();
        launcher
    }

    fn frame(launcher: &mut SlintLauncher) -> Vec<u32> {
        let (w, h) = launcher.size();
        let mut pixels = vec![0u32; (w * h) as usize];
        launcher.refresh();
        launcher.render(&mut pixels, w, h);
        pixels
    }

    #[test]
    fn a_starred_game_wears_a_star_on_its_tile_and_its_row() {
        for layout in [LayoutMode::Grid, LayoutMode::List] {
            let mut plain = starred_library(&[]);
            plain.set_layout_mode(layout);
            let mut starred = starred_library(&[1]);
            starred.set_layout_mode(layout);
            assert_ne!(frame(&mut plain), frame(&mut starred), "{layout:?}");
            // The flag reaches the component's own model, and only for the starred game.
            let flags: Vec<bool> = {
                let games = starred.ui.get_games();
                (0..slint::Model::row_count(&games))
                    .filter_map(|row| slint::Model::row_data(&games, row))
                    .map(|item| item.is_favorite)
                    .collect()
            };
            // Shown by title: Alpha (starred), beta, Charlie, delta.
            assert_eq!(flags, [true, false, false, false], "{layout:?}");
        }
    }

    #[test]
    fn the_favorites_chip_lists_the_starred_games_and_all_brings_the_rest_back() {
        let mut launcher = starred_library(&[1, 3]);
        assert!(!launcher.favorites_only());
        assert_eq!(launcher.shown_games(), [1, 0, 3, 2]);
        tap(&mut launcher, LauncherSpot::FavoritesChip);
        launcher.take_events();
        launcher.refresh();
        assert!(launcher.favorites_only());
        // Alpha and Charlie, by title.
        assert_eq!(launcher.shown_games(), [1, 3]);
        tap(&mut launcher, LauncherSpot::AllChip);
        launcher.take_events();
        launcher.refresh();
        assert!(!launcher.favorites_only());
        assert_eq!(launcher.shown_games(), [1, 0, 3, 2]);
    }

    #[test]
    fn the_filter_and_the_search_work_together() {
        let mut launcher = starred_library(&[1, 3]);
        tap(&mut launcher, LauncherSpot::FavoritesChip);
        // A library of four games has no search row until the magnifier opens it.
        tap(&mut launcher, LauncherSpot::SearchToggle);
        tap(&mut launcher, LauncherSpot::Search);
        launcher.type_text("char");
        launcher.take_events();
        launcher.refresh();
        assert_eq!(launcher.shown_games(), [3], "starred and matching");
        launcher.type_text("zzz");
        launcher.take_events();
        assert!(launcher.shown_games().is_empty());
        assert_eq!(launcher.empty_note(), "No game matches the search");
    }

    #[test]
    fn with_no_favorite_the_filter_says_so_and_the_chips_stay_to_go_back() {
        let mut launcher = starred_library(&[]);
        tap(&mut launcher, LauncherSpot::FavoritesChip);
        launcher.take_events();
        launcher.refresh();
        assert!(launcher.shown_games().is_empty());
        assert_eq!(
            launcher.empty_note(),
            "No favorite games yet. Tap the star in a game's sheet to pin it here."
        );
        // The way back is still there.
        tap(&mut launcher, LauncherSpot::AllChip);
        launcher.take_events();
        launcher.refresh();
        assert_eq!(launcher.shown_games().len(), 4);
    }

    #[test]
    fn the_favorites_first_order_puts_the_starred_games_ahead_each_group_by_title() {
        let mut launcher = starred_library(&[0, 2]);
        for _ in 0..4 {
            tap(&mut launcher, LauncherSpot::Sort);
            launcher.take_events();
        }
        launcher.refresh();
        assert_eq!(launcher.sort_mode(), LauncherSortMode::FavoritesFirst);
        // beta and delta are starred, then Alpha and Charlie.
        assert_eq!(launcher.shown_games(), [0, 2, 1, 3]);
    }

    #[test]
    fn the_game_sheet_stars_and_unstars_and_says_which() {
        let mut launcher = starred_library(&[]);
        tap(&mut launcher, LauncherSpot::CardMenu(0));
        assert_eq!(launcher.favorite_row_text(), "Favorite");
        tap(&mut launcher, LauncherSpot::FavoriteRow);
        // `Alpha` is the first card and `beta` is place 1 in A-Z; the sheet is of the first card.
        assert_eq!(launcher.take_events(), [LauncherUiEvent::ToggleFavorite(1)]);
        assert!(launcher.has_dialog(), "the sheet stays up");
        // The host stars the game and lists the games again: the same row now takes the star away.
        let mut list: Vec<GameDescriptor> = ["beta", "Alpha", "delta", "Charlie"]
            .into_iter()
            .map(|title| descriptor(title, false))
            .collect();
        list[1].is_favorite = true;
        launcher.set_games(&list, vec![String::new(); 4]);
        launcher.refresh();
        assert_eq!(launcher.favorite_row_text(), "Unfavorite");
        assert!(launcher.has_dialog());
    }

    #[test]
    fn the_details_sheet_starts_from_the_title_and_version_shown_and_saves_what_was_typed() {
        let mut launcher = starred_library(&[]);
        tap(&mut launcher, LauncherSpot::CardMenu(0));
        tap(&mut launcher, LauncherSpot::EditRow);
        assert!(launcher.has_dialog());
        let form = launcher.details_form();
        assert_eq!(form.title, "Alpha");
        assert_eq!(
            form.version, "",
            "the engine is no version of the game's own"
        );
        assert_eq!(form.icon, IconEdit::Keep);
        assert!(!launcher.wants_text_input(), "no cursor yet");

        tap(&mut launcher, LauncherSpot::TitleField);
        assert!(launcher.wants_text_input());
        launcher.type_text(" Remix");
        tap(&mut launcher, LauncherSpot::VersionField);
        launcher.type_text("v1.05");
        tap(&mut launcher, LauncherSpot::SaveDetails);
        assert_eq!(launcher.take_events(), [LauncherUiEvent::SaveDetails(1)]);
        assert!(!launcher.has_dialog(), "saving closes the sheet");
        let saved = launcher.details_form();
        assert_eq!(
            (saved.title.as_str(), saved.version.as_str()),
            ("Alpha Remix", "v1.05")
        );
    }

    #[test]
    fn cancel_and_back_close_the_details_sheet_without_saving() {
        let mut launcher = starred_library(&[]);
        for close in [0, 1] {
            tap(&mut launcher, LauncherSpot::CardMenu(0));
            tap(&mut launcher, LauncherSpot::EditRow);
            tap(&mut launcher, LauncherSpot::TitleField);
            launcher.type_text("zzz");
            if close == 0 {
                tap(&mut launcher, LauncherSpot::CancelDetails);
            } else {
                assert!(launcher.back());
            }
            assert!(launcher.take_events().is_empty(), "close {close}");
            assert!(!launcher.has_dialog(), "close {close}");
        }
        // The next time the sheet opens it starts from the game again, not from the typing.
        tap(&mut launcher, LauncherSpot::CardMenu(0));
        tap(&mut launcher, LauncherSpot::EditRow);
        assert_eq!(launcher.details_form().title, "Alpha");
    }

    #[test]
    fn the_icon_of_the_details_sheet_is_changed_by_the_host_and_reset_by_the_sheet() {
        let mut launcher = starred_library(&[]);
        tap(&mut launcher, LauncherSpot::CardMenu(0));
        tap(&mut launcher, LauncherSpot::EditRow);
        tap(&mut launcher, LauncherSpot::ChangeIcon);
        // The sheet asked what the game reads when it opened, and the icon was asked for.
        let events = launcher.take_events();
        assert!(events.contains(&LauncherUiEvent::ChangeIcon), "{events:?}");
        assert!(
            events.iter().all(|event| matches!(
                event,
                LauncherUiEvent::ChangeIcon | LauncherUiEvent::OpenDetails(_)
            )),
            "{events:?}"
        );
        assert!(
            launcher.has_dialog(),
            "the sheet waits for the picked image"
        );
        // What the player picked: a real PNG.
        let png = icon_png();
        assert!(launcher.set_details_icon(png.clone()));
        assert_eq!(launcher.details_form().icon, IconEdit::Replace(png));
        // Bytes that are no image change nothing.
        assert!(!launcher.set_details_icon(b"not an image".to_vec()));
        assert!(matches!(launcher.details_form().icon, IconEdit::Replace(_)));
        tap(&mut launcher, LauncherSpot::ResetIcon);
        assert_eq!(launcher.details_form().icon, IconEdit::Reset);
        // A later pick replaces the reset.
        assert!(launcher.set_details_icon(icon_png()));
        assert!(matches!(launcher.details_form().icon, IconEdit::Replace(_)));
    }

    #[test]
    fn a_sorted_card_launches_and_opens_the_game_it_shows() {
        let mut launcher = counted_library();
        // Z-A puts `delta` (library place 2) first.
        tap(&mut launcher, LauncherSpot::Sort);
        launcher.take_events();
        launcher.refresh();
        tap(&mut launcher, LauncherSpot::Card(0));
        assert_eq!(launcher.take_events(), [LauncherUiEvent::Launch(2)]);
        tap(&mut launcher, LauncherSpot::CardMenu(1));
        launcher.take_events();
        assert_eq!(
            launcher.ui.get_action_item().id,
            3,
            "Charlie is second in Z-A"
        );
        // The order holds through a search.
        assert!(launcher.back());
        launcher.type_text("/");
        launcher.type_text("a");
        launcher.take_events();
        launcher.refresh();
        assert_eq!(launcher.shown_games(), [2, 3, 0, 1]);
    }

    #[test]
    fn the_sub_header_shows_over_the_shelf_too() {
        let launcher = counted_library();
        assert_eq!(launcher.layout_mode(), LayoutMode::Grid);
        // The chip is below the app bar (56 px) and inside the 24 px sub-header.
        let (_, y) = launcher.spot(LauncherSpot::Sort);
        let scale = launcher.scale();
        assert!(
            (y as f32) > 56.0 * scale && (y as f32) < 82.0 * scale,
            "{y}"
        );
        // And the cards sit under it.
        let (_, card_y) = launcher.spot(LauncherSpot::Card(0));
        assert!(card_y > y);
    }

    #[test]
    fn work_that_cannot_be_cancelled_shows_no_cancel_and_swallows_back() {
        let mut launcher = launcher(2, SIZES[0]);
        let shown = ImportShown {
            title: "Removing Game 0".to_owned(),
            fraction: 0.5,
            status: "3 of 6 files".to_owned(),
        };
        launcher.set_import(Some(&shown));
        launcher.set_import_cancellable(false);
        launcher.refresh();
        assert!(launcher.is_importing());
        assert!(!launcher.ui.get_import_cancellable());
        // A progress update keeps it so.
        launcher.set_import(Some(&shown));
        assert!(!launcher.ui.get_import_cancellable());
        tap(&mut launcher, LauncherSpot::CancelImport);
        assert!(
            launcher.take_events().is_empty(),
            "the hidden button does nothing"
        );
        assert!(launcher.back(), "Back is taken, not passed on");
        assert!(launcher.take_events().is_empty(), "and cancels nothing");
        launcher.set_import(None);
        assert!(
            launcher.ui.get_import_cancellable(),
            "the next work can be cancelled"
        );
    }

    #[test]
    fn a_library_that_outgrows_four_games_opens_its_search_once() {
        let mut launcher = launcher(5, SIZES[0]);
        assert!(launcher.is_search_open());
        tap(&mut launcher, LauncherSpot::SearchToggle);
        assert!(!launcher.is_search_open());
        let list = games(6);
        launcher.set_games(&list, vec![String::new(); 6]);
        assert!(!launcher.is_search_open(), "a closed search stays closed");
        launcher.set_games(&[], Vec::new());
        assert!(!launcher.is_search_open());
    }

    /// A 32 x 32 icon: a diagonal wash, as a PNG.
    fn icon_png() -> Vec<u8> {
        let mut bytes = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut bytes, 32, 32);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut data = Vec::new();
            for y in 0..32u8 {
                for x in 0..32u8 {
                    data.extend([x * 8, 90 + y * 4, 200u8.saturating_sub(x * 4), 255]);
                }
            }
            encoder
                .write_header()
                .unwrap()
                .write_image_data(&data)
                .unwrap();
        }
        bytes
    }

    /// The views the redesign is judged by, at a phone's and an unfolded foldable's size, written
    /// out when `LAUNCHER_DUMP` names a folder.
    #[test]
    fn the_console_views_are_dumped_for_a_look() {
        if std::env::var("LAUNCHER_DUMP").is_err() {
            return;
        }
        for (tag, size) in [("phone", (1080, 2400)), ("foldable", (2156, 2344))] {
            let mut list = games(6);
            list[0].title = "A Very Long Game Title That Wraps Onto A Second Line".to_owned();
            list[0].icon = Some(icon_png());
            list[2].icon = Some(icon_png());
            let mut launcher = SlintLauncher::new();
            launcher.set_games(&list, vec!["This only forgets the game.".to_owned(); 6]);
            launcher.set_counts(&[3, 0, 1, 0, 0, 0], &[1, 0, 0, 0, 0, 2]);
            launcher.set_saves_available(true);
            launcher.set_patches_available(true);
            launcher.set_options(&[("Choose a file".to_owned(), "Soundfont: Built-in".to_owned())]);
            launcher.resize(size.0, size.1);
            launcher.refresh();
            dump(&format!("console_grid_{tag}"), &mut launcher);
            launcher.set_layout_mode(LayoutMode::List);
            launcher.refresh();
            dump(&format!("console_list_{tag}"), &mut launcher);
            launcher.set_layout_mode(LayoutMode::Grid);
            tap(&mut launcher, LauncherSpot::CardMenu(0));
            dump(&format!("console_actions_{tag}"), &mut launcher);
            launcher.back();
            launcher.show_saves(0, "3 saves, newest 2026-10-31 18:20", true);
            launcher.refresh();
            dump(&format!("console_saves_{tag}"), &mut launcher);
            launcher.back();
            launcher.show_patches(
                5,
                &[
                    PatchData {
                        name: "Translation".to_owned(),
                        enabled: true,
                    },
                    PatchData {
                        name: "Fixes".to_owned(),
                        enabled: false,
                    },
                ],
            );
            launcher.refresh();
            dump(&format!("console_patches_{tag}"), &mut launcher);
            launcher.back();
            launcher.set_message(Some("Added Game 3"), true);
            launcher.refresh();
            dump(&format!("console_notice_{tag}"), &mut launcher);
            launcher.set_message(Some("Game 3: cannot start"), false);
            launcher.refresh();
            dump(&format!("console_error_{tag}"), &mut launcher);
            let mut empty = SlintLauncher::new();
            empty.resize(size.0, size.1);
            empty.refresh();
            dump(&format!("console_empty_{tag}"), &mut empty);
        }
    }

    #[test]
    fn a_second_launcher_and_a_modal_share_a_thread() {
        let first = launcher(1, SIZES[2]);
        let mut second = launcher(2, SIZES[2]);
        assert!(second.refresh() || second.has_fresh_frame());
        drop(first);
    }

    #[test]
    fn the_same_size_is_left_alone_and_a_new_one_draws_again() {
        let mut launcher = launcher(3, SIZES[2]);
        let mut frame = vec![0u32; 960 * 540];
        launcher.render(&mut frame, 960, 540);
        assert!(!launcher.render(&mut frame, 960, 540), "nothing changed");
        let mut tall = vec![0u32; 1060 * 2376];
        assert!(launcher.render(&mut tall, 1060, 2376));
        assert_eq!(launcher.size(), (1060, 2376));
    }

    #[test]
    fn the_cards_stay_where_their_spots_are_while_an_import_runs() {
        let mut launcher = launcher(2, SIZES[0]);
        launcher.set_import(Some(&ImportShown {
            title: "Adding Game".to_owned(),
            fraction: 0.5,
            status: String::new(),
        }));
        let (width, height) = launcher.size();
        let mut frame = vec![0u32; width as usize * height as usize];
        launcher.render(&mut frame, width, height);
        let background = frame[width as usize * 600];
        let (x, y) = launcher.spot(LauncherSpot::CardMenu(0));
        let at = y as usize * width as usize + x as usize;
        // The tile's well is drawn there, not the empty background above a card that sank.
        assert_ne!(frame[at], background);
    }

    #[test]
    fn the_cards_are_square_console_tiles_a_row_apart_below_a_roomy_sub_header() {
        let mut launcher = launcher(4, SIZES[0]);
        let scale = scale_for(SIZES[0].0, SIZES[0].1, 1.0);
        let first = launcher.spot(LauncherSpot::Card(0));
        let second = launcher.spot(LauncherSpot::Card(1));
        let below = launcher.spot(LauncherSpot::Card(3));
        // A tile and the gap beside it, then the same under it: the well is as wide as the tile is
        // and the title strip adds its 46 logical pixels to the height.
        let across = (second.0 - first.0) as f32 / scale;
        let down = (below.1 - first.1) as f32 / scale;
        assert!((down - across - 46.0).abs() < 1.0, "{across} {down}");
        // Three columns on a 440-pixel phone: (408 - 2 * 14) / 3 wide with 14 between them.
        assert!((across - (380.0 / 3.0 + 14.0)).abs() < 1.0, "{across}");
        // Under the 56-pixel bar and the 38-pixel sub-header, a gap, and half of a tile.
        let tile = across - 14.0 + 46.0;
        let top = first.1 as f32 / scale - tile / 2.0;
        assert!((top - (56.0 + 38.0 + 14.0)).abs() < 1.0, "{top}");
        // The tile has no dots: its menu spot is the middle of the well, above the tile's middle
        // by half the title strip.
        let menu = launcher.spot(LauncherSpot::CardMenu(0));
        assert_eq!(menu.0, first.0);
        assert!(((first.1 - menu.1) as f32 / scale - 23.0).abs() < 1.0);
        // The list's rows are still 68 high.
        launcher.set_layout_mode(LayoutMode::List);
        launcher.refresh();
        let rows = launcher.spot(LauncherSpot::Card(1)).1 - launcher.spot(LauncherSpot::Card(0)).1;
        assert!((rows as f32 / scale - 76.0).abs() < 1.0);
    }

    #[test]
    fn the_empty_patch_note_is_laid_out_from_the_top_of_its_list() {
        let mut launcher = launcher(2, SIZES[0]);
        launcher.show_patches(0, &[]);
        launcher.refresh();
        assert!(launcher.patch_list_fills());
        launcher.show_patches(
            0,
            &[
                PatchData {
                    name: "One".to_owned(),
                    enabled: true,
                },
                PatchData {
                    name: "Two".to_owned(),
                    enabled: true,
                },
            ],
        );
        launcher.refresh();
        assert!(launcher.patch_list_fills());
    }

    #[test]
    fn the_wheel_scrolls_the_shelf() {
        let mut launcher = launcher(24, SIZES[2]);
        let (width, height) = launcher.size();
        let mut before = vec![0u32; width as usize * height as usize];
        launcher.render(&mut before, width, height);
        assert!(launcher.scroll(480, 300, 0.0, -400.0));
        let mut after = vec![0u32; width as usize * height as usize];
        assert!(
            launcher.render(&mut after, width, height),
            "the shelf moved"
        );
        assert!(before != after);
        let mut blank = SlintLauncher::new();
        assert!(
            !blank.scroll(1, 1, 0.0, -10.0),
            "no size, nothing to scroll"
        );
    }

    #[test]
    fn the_theme_switches_the_palette_and_the_baked_text() {
        let mut launcher = launcher(3, SIZES[2]);
        let (width, height) = launcher.size();
        let mut dark = vec![0u32; width as usize * height as usize];
        launcher.render(&mut dark, width, height);
        launcher.set_theme(ThemeMode::Light);
        assert!(launcher.ui.global::<Pal>().get_light());
        assert_eq!(launcher.text_color(), LIGHT_TEXT_COLOR);
        let mut light = vec![0u32; width as usize * height as usize];
        assert!(launcher.render(&mut light, width, height));
        assert!(light != dark);
        launcher.set_theme(ThemeMode::System);
        assert!(!launcher.ui.global::<Pal>().get_light(), "unknown is dark");
        launcher.set_system_light(Some(true));
        assert!(launcher.ui.global::<Pal>().get_light());
        assert_eq!(launcher.text_color(), LIGHT_TEXT_COLOR);
        launcher.set_theme(ThemeMode::Dark);
        assert_eq!(launcher.text_color(), TEXT_COLOR);
    }
}
