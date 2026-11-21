//! The game launcher drawn by Slint: the Matte Obsidian console library screen of `ui/launcher/window.slint`,
//! rendered by Slint's software renderer into a pixel buffer the front end presents.
//!
//! Like [`crate::slint_overlay::SlintOverlay`], it owns no window, event loop or GPU context: the
//! host gives it a size and pointer events, and takes pixels. What the player presses comes out of
//! [`SlintLauncher::take_events`] as [`LauncherUiEvent`]s, which a front end maps to its own
//! events; what the library knows (the games, their saves and patches, the import's progress, the
//! last message) goes in through the setters. Nothing here reads a file, and the only clock is the
//! monotonic one of `crate::slint_platform`.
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
    /// "Extract Game" of the sheet of the `.zip` game `n`: unpack it in place, into a folder of the
    /// library that keeps its slug. Only a front end that called
    /// [`SlintLauncher::set_extract_available`] sees it.
    ExtractGame(usize),
    /// "Cancel" on the question [`SlintLauncher::ask_duplicate`] put, or the question was dismissed.
    DuplicateCancel,
    /// "Import Copy Anyway" or "Install Separately" on that question: keep both games.
    DuplicateKeepBoth,
    /// "Update / Replace Existing" on that question.
    DuplicateReplace,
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
    /// "Export / Package..." of the game sheet, or "Package for Platforms..." of the offer after a
    /// drop, for game `n`: the host answers with [`SlintLauncher::show_package`]. Only a front end
    /// that called [`SlintLauncher::set_package_available`] sees it.
    OpenPackage(usize),
    /// "Package" of the export sheet of game `n`: the host reads [`SlintLauncher::package_form`],
    /// starts the work and reports it with [`SlintLauncher::set_package_status`].
    RunPackage(usize),
    /// "Open Output Folder" of the export sheet: the host opens the folder the builds went to.
    OpenPackageFolder,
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
    /// "Export / Package..." of the action sheet.
    PackageRow,
    /// The title field of the export sheet.
    ExportTitle,
    /// The output folder field of the export sheet.
    ExportOut,
    /// The signing key field of the export sheet.
    ExportKey,
    /// The Windows switch of the export sheet.
    ExportWindows,
    /// The Linux switch of the export sheet.
    ExportLinux,
    /// The macOS switch of the export sheet.
    ExportMacos,
    /// The Android switch of the export sheet.
    ExportAndroid,
    /// The Web switch of the export sheet.
    ExportWeb,
    /// "Package" of the export sheet.
    ExportRun,
    /// "Cancel" / "Close" of the export sheet.
    ExportCancel,
    /// "Open Output Folder" of the export sheet.
    ExportFolder,
    /// "Play Game" of the offer after a drop.
    DropPlay,
    /// "Package for Platforms..." of the offer after a drop.
    DropPackage,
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
    /// The game started last first; the games never started follow, by title.
    RecentlyPlayed = 5,
}

impl LauncherSortMode {
    fn from_index(value: i32) -> Self {
        match value {
            1 => Self::TitleDesc,
            2 => Self::MostSaves,
            3 => Self::MostPatches,
            4 => Self::FavoritesFirst,
            5 => Self::RecentlyPlayed,
            _ => Self::TitleAsc,
        }
    }

    /// The order the sort chip steps through, from the one the player sees first.
    const CYCLE: [Self; 6] = [
        Self::RecentlyPlayed,
        Self::TitleAsc,
        Self::TitleDesc,
        Self::FavoritesFirst,
        Self::MostSaves,
        Self::MostPatches,
    ];

    /// The mode `steps` places on (back with a negative number) in the chip's order.
    fn stepped(self, steps: isize) -> Self {
        let at = Self::CYCLE
            .iter()
            .position(|mode| *mode == self)
            .unwrap_or(0);
        let len = Self::CYCLE.len() as isize;
        #[allow(clippy::cast_possible_wrap, clippy::cast_sign_loss)]
        let next = (at as isize + steps).rem_euclid(len) as usize;
        Self::CYCLE[next]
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
    /// The title as typed; empty for the game's own.
    pub title: String,
    /// The version label as typed; empty for the game's own.
    pub version: String,
    /// What to do to the icon.
    pub icon: IconEdit,
}

/// What the export sheet holds.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PackageForm {
    /// The game's place in the list.
    pub game: usize,
    /// The title as it stands in the field.
    pub title: String,
    /// The title the sheet opened with, to tell whether it was edited.
    pub opened_title: String,
    /// Build for Windows.
    pub windows: bool,
    /// Build for Linux.
    pub linux: bool,
    /// Build for macOS.
    pub macos: bool,
    /// Build for Android.
    pub android: bool,
    /// Build for the Web.
    pub web: bool,
    /// Where the builds go, as typed.
    pub out_dir: String,
    /// The signing key file, as typed; empty for the automatic creator key.
    pub android_key: String,
}

/// How the export work stands, as the sheet shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackageState {
    /// Not started.
    Idle,
    /// Running: the sheet cannot be closed.
    Running,
    /// Done: the sheet offers the output folder.
    Done,
    /// Failed.
    Failed,
}

impl PackageState {
    fn index(self) -> i32 {
        match self {
            Self::Idle => 0,
            Self::Running => 1,
            Self::Done => 2,
            Self::Failed => 3,
        }
    }
}

/// A patch of the game whose patches show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchData {
    /// The patch's name.
    pub name: String,
    /// Whether the patch is applied.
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
    /// The work knows no total yet (it is being read or prepared): the bar sweeps instead of
    /// filling, and there is no percentage.
    pub indeterminate: bool,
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
    /// Added by an import and not played since.
    is_new: bool,
    /// When it was last started, in seconds since the Unix epoch.
    last_played: Option<u64>,
}

/// What a state of the text the launcher shows asks: the strings behind its `Label`s.
#[derive(Default)]
struct Texts {
    import_title: String,
    message: String,
    confirm_saves_title: String,
    post_extract_game: String,
    duplicate_message: String,
}

/// The characters Slint's embedded glyphs draw: printable ASCII.
pub(crate) fn is_embedded_text(text: &str) -> bool {
    text.chars().all(|c| (' '..='~').contains(&c))
}

/// The cell scale that draws text about as big as a Slint font of `logical` pixels at `scale`: a
/// character of the built-in font fills its 8-pixel cell, a face is rasterized at 12 pixels a cell.
pub(crate) fn cell_scale_for(logical: f32, scale: f32, has_face: bool) -> u32 {
    let wanted = logical * scale / if has_face { 12.0 } else { 8.0 };
    // A rounded small positive float.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let cells = wanted.round().max(1.0) as u32;
    cells.min(16)
}

/// The most pixels wide a rasterized text is.
const MAX_ART_WIDTH: u32 = 4096;

/// `text` rasterized on one line in `color`, as a Slint image.
pub(crate) fn text_art(
    text: &str,
    font: Option<&fontdue::Font>,
    cells: u32,
    color: Color,
) -> Image {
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
    /// The title the export sheet opened with.
    package_opened_title: String,
    /// The card a controller's D-pad stands on, a place among the cards shown; -1 for none.
    focused: i32,
    /// What each game (by slug) was found to read, in words ([`Self::set_controls`]).
    controls: std::collections::HashMap<String, String>,
    /// The details sheet has been up since [`LauncherUiEvent::OpenDetails`] was raised.
    details_announced: bool,
    patches: Vec<PatchData>,
    texts: Texts,
    message_is_notice: bool,
    /// When the notice shown goes by itself, on the clock of [`slint_platform::now`]; `None` for
    /// no message and for an error, which stays until it is dismissed.
    notice_expires_at: Option<Duration>,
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
            package_opened_title: String::new(),
            focused: -1,
            controls: std::collections::HashMap::new(),
            details_announced: false,
            patches: Vec::new(),
            texts: Texts::default(),
            message_is_notice: false,
            notice_expires_at: None,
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
        ui.on_extract_game(with_index(LauncherUiEvent::ExtractGame));
        ui.on_duplicate_cancel(push(LauncherUiEvent::DuplicateCancel));
        ui.on_duplicate_keep_both(push(LauncherUiEvent::DuplicateKeepBoth));
        ui.on_duplicate_replace(push(LauncherUiEvent::DuplicateReplace));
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
        ui.on_open_package(with_index(LauncherUiEvent::OpenPackage));
        ui.on_run_export(with_index(LauncherUiEvent::RunPackage));
        ui.on_open_export_folder(push(LauncherUiEvent::OpenPackageFolder));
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
                is_new: game.is_new,
                last_played: game.last_played,
            })
            .collect();
        self.ui.set_library_count(index(self.games.len()));
        // The search row stays shut (a phone shows more cards) until the player opens it; it goes
        // with the library.
        if self.games.is_empty() {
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

    /// Whether the front end unpacks a `.zip` game in place: the sheet of such a game then offers
    /// "Extract Game" ([`LauncherUiEvent::ExtractGame`]).
    pub fn set_extract_available(&mut self, available: bool) {
        self.ui.set_extract_available(available);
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
                self.ui.set_import_indeterminate(shown.indeterminate);
                self.ui
                    .set_import_status(SharedString::from(shown.status.as_str()));
                self.ui.set_is_importing(true);
            }
            None => {
                self.ui.set_is_importing(false);
                self.ui.set_import_indeterminate(false);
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
        let now = LauncherSortMode::from_index(self.ui.get_sort_mode());
        let next = now.stepped(if forward { 1 } else { -1 });
        self.ui.set_sort_mode(next as i32);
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

    /// Whether a message (an error or a notice) shows at the bottom.
    pub fn has_message(&self) -> bool {
        self.ui.get_has_message()
    }

    /// Whether the progress of work shows.
    pub fn is_importing(&self) -> bool {
        self.ui.get_is_importing()
    }

    /// Whether the progress shown has no total (a bar that sweeps, no percentage).
    pub fn is_import_indeterminate(&self) -> bool {
        self.ui.get_import_indeterminate()
    }

    /// How long a notice (good news) shows before it goes by itself.
    pub const NOTICE_SECONDS: u64 = 4;

    /// Shows `message` at the bottom (as good news when `notice`), or takes it away with `None`.
    pub fn set_message(&mut self, message: Option<&str>, notice: bool) {
        self.message_is_notice = notice;
        self.ui.set_message_is_notice(notice);
        self.notice_expires_at = (message.is_some() && notice)
            .then(|| slint_platform::now() + Duration::from_secs(Self::NOTICE_SECONDS));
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
        self.ui
            .set_post_extract_heading(SharedString::from("Game Installed!"));
        self.ask_delete_archive_sheet(title, archive);
    }

    /// [`Self::ask_delete_archive`] for a `.zip` that was unpacked in place ("Game Extracted!").
    pub fn ask_delete_zip(&mut self, title: &str, archive: &str) {
        self.ui
            .set_post_extract_heading(SharedString::from("Game Extracted!"));
        self.ask_delete_archive_sheet(title, archive);
    }

    /// Asks about a game being added that is in the library already (`message` words it, with the
    /// title of the game the library has): the answer comes as [`LauncherUiEvent::DuplicateCancel`],
    /// [`LauncherUiEvent::DuplicateKeepBoth`] or, when `can_replace` and not `exact`,
    /// [`LauncherUiEvent::DuplicateReplace`].
    pub fn ask_duplicate(&mut self, message: &str, exact: bool, can_replace: bool) {
        self.texts.duplicate_message = message.to_owned();
        self.ui
            .set_duplicate_message(self.label(message, 13.0, self.text_color()));
        self.ui.set_duplicate_exact(exact);
        self.ui.set_duplicate_can_replace(can_replace);
        self.ui.set_duplicate_open(true);
        self.fresh = true;
    }

    fn ask_delete_archive_sheet(&mut self, title: &str, archive: &str) {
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

    /// Closes the question [`SlintLauncher::ask_duplicate`] put, when the answer came by another
    /// way than a tap on one of its buttons.
    pub fn close_duplicate(&mut self) {
        self.ui.set_duplicate_open(false);
    }

    /// Whether a sheet or a question is up over the library.
    pub fn has_dialog(&self) -> bool {
        let ui = &self.ui;
        ui.get_action_open()
            || ui.get_confirm_remove_open()
            || ui.get_add_open()
            || ui.get_options_open()
            || ui.get_edit_open()
            || ui.get_export_open()
            || ui.get_drop_open()
            || ui.get_saves_game() >= 0
            || ui.get_patches_game() >= 0
            || ui.get_confirm_saves_open()
            || ui.get_shared_ask_open()
            || ui.get_post_extract_archive_open()
            || ui.get_duplicate_open()
    }

    /// The words of the question or sheet that is up, empty when none has any: what the player is
    /// asked, the removal's note, or where the games are kept on the add sheet.
    pub fn dialog_text(&self) -> String {
        let ui = &self.ui;
        if ui.get_duplicate_open() {
            self.texts.duplicate_message.clone()
        } else if ui.get_confirm_saves_open() {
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
        if ui.get_duplicate_open() {
            ui.set_duplicate_open(false);
            events.push(LauncherUiEvent::DuplicateCancel);
        } else if ui.get_confirm_saves_open() {
            ui.set_confirm_saves_open(false);
            events.push(LauncherUiEvent::DeclineSavesImport);
        } else if ui.get_post_extract_archive_open() {
            ui.set_post_extract_archive_open(false);
            events.push(LauncherUiEvent::KeepArchive);
        } else if ui.get_shared_ask_open() {
            ui.set_shared_ask_open(false);
            events.push(LauncherUiEvent::SkipSharedFolder);
        } else if ui.get_export_open() {
            // The work that runs cannot be closed over: the key is taken and does nothing.
            if ui.get_export_state() != PackageState::Running.index() {
                ui.set_export_open(false);
            }
        } else if ui.get_drop_open() {
            ui.set_drop_open(false);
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
        } else if ui.get_is_importing() {
            // Browsing goes on while work runs; with nothing else up, Back asks to cancel it. Work
            // that cannot be cancelled takes the key and does nothing.
            if ui.get_import_cancellable() {
                events.push(LauncherUiEvent::CancelImport);
            }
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

    // ----- exporting -----

    /// Tells whether this front end packages games: the game sheet then offers "Export /
    /// Package...".
    pub fn set_package_available(&mut self, available: bool) {
        self.ui.set_package_available(available);
    }

    /// Opens the export sheet for game `game` with its `title`, a line about what it holds
    /// (`summary`), its `icon` (the bytes of an image) and the folder the builds go to. What the
    /// player chose of the platforms stays from the last time.
    pub fn show_package(
        &mut self,
        game: usize,
        title: &str,
        summary: &str,
        icon: Option<&[u8]>,
        out_dir: &str,
    ) {
        self.package_opened_title = title.to_owned();
        let ui = &self.ui;
        ui.set_export_game(index(game));
        ui.set_export_title(SharedString::from(title));
        ui.set_export_summary(SharedString::from(summary));
        match icon.and_then(icon_image) {
            Some(image) => {
                ui.set_export_icon(image);
                ui.set_export_has_icon(true);
            }
            None => ui.set_export_has_icon(false),
        }
        ui.set_export_out(SharedString::from(out_dir));
        ui.set_export_status(SharedString::default());
        ui.set_export_state(PackageState::Idle.index());
        ui.set_drop_open(false);
        ui.set_action_open(false);
        ui.set_export_open(true);
        self.fresh = true;
    }

    /// Switches the platforms of the export sheet on or off (`--targets` of the command line).
    pub fn set_package_targets(
        &mut self,
        windows: bool,
        linux: bool,
        macos: bool,
        android: bool,
        web: bool,
    ) {
        let ui = &self.ui;
        ui.set_export_windows(windows);
        ui.set_export_linux(linux);
        ui.set_export_macos(macos);
        ui.set_export_android(android);
        ui.set_export_web(web);
    }

    /// What the export sheet holds now.
    pub fn package_form(&self) -> PackageForm {
        let ui = &self.ui;
        PackageForm {
            game: place(ui.get_export_game()).unwrap_or(0),
            title: ui.get_export_title().to_string(),
            opened_title: self.package_opened_title.clone(),
            windows: ui.get_export_windows(),
            linux: ui.get_export_linux(),
            macos: ui.get_export_macos(),
            android: ui.get_export_android(),
            web: ui.get_export_web(),
            out_dir: ui.get_export_out().to_string(),
            android_key: ui.get_export_key().to_string(),
        }
    }

    /// Says how the export work stands: `status` fills the banner of the sheet.
    pub fn set_package_status(&mut self, status: &str, state: PackageState) {
        self.ui.set_export_status(SharedString::from(status));
        self.ui.set_export_state(state.index());
    }

    /// How the export work stands, and what the banner says of it.
    pub fn package_status(&self) -> (PackageState, String) {
        let state = match self.ui.get_export_state() {
            1 => PackageState::Running,
            2 => PackageState::Done,
            3 => PackageState::Failed,
            _ => PackageState::Idle,
        };
        (state, self.ui.get_export_status().to_string())
    }

    /// Whether the export sheet is up.
    pub fn package_is_open(&self) -> bool {
        self.ui.get_export_open()
    }

    /// Offers to play or package game `game`, which was just dropped onto the window, saying
    /// `text` of it.
    pub fn show_drop_offer(&mut self, game: usize, text: &str) {
        self.ui.set_drop_game(index(game));
        self.ui.set_drop_title(SharedString::from(text));
        self.ui.set_drop_open(true);
        self.fresh = true;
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
            is_new: game.is_new,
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
            // The last started first; a game never started has none, which sorts below any.
            LauncherSortMode::RecentlyPlayed => {
                shown.sort_by(|a, b| {
                    b.1.last_played
                        .cmp(&a.1.last_played)
                        .then_with(|| by_title(a, b))
                });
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
        let duplicate = self.texts.duplicate_message.clone();
        self.ui
            .set_duplicate_message(self.label(&duplicate, 13.0, self.text_color()));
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
        self.expire_notice(slint_platform::now());
    }

    /// Takes a notice away once its time is up at `now` (an error is never taken away).
    fn expire_notice(&mut self, now: Duration) {
        if self
            .notice_expires_at
            .is_some_and(|deadline| now >= deadline)
        {
            self.notice_expires_at = None;
            if self.message_is_notice {
                self.set_message(None, true);
                self.fresh = true;
            }
        }
    }

    /// When the notice shown goes away, on the clock [`Self::expire_notice`] reads.
    #[cfg(test)]
    fn notice_deadline(&self) -> Option<Duration> {
        self.notice_expires_at
    }

    /// Whether something on the launcher is still moving (a flick, a bar), so the host should
    /// draw again and [`Self::advance`] even without input.
    pub fn is_animating(&self) -> bool {
        self.window.has_active_animations()
            || self.notice_expires_at.is_some()
            || self.is_importing()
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
            LauncherSpot::PackageRow => ui.get_package_row_spot(),
            LauncherSpot::ExportTitle => ui.get_export_title_spot(),
            LauncherSpot::ExportOut => ui.get_export_out_spot(),
            LauncherSpot::ExportKey => ui.get_export_key_spot(),
            LauncherSpot::ExportWindows => ui.get_export_windows_spot(),
            LauncherSpot::ExportLinux => ui.get_export_linux_spot(),
            LauncherSpot::ExportMacos => ui.get_export_macos_spot(),
            LauncherSpot::ExportAndroid => ui.get_export_android_spot(),
            LauncherSpot::ExportWeb => ui.get_export_web_spot(),
            LauncherSpot::ExportRun => ui.get_export_run_spot(),
            LauncherSpot::ExportCancel => ui.get_export_cancel_spot(),
            LauncherSpot::ExportFolder => ui.get_export_folder_spot(),
            LauncherSpot::DropPlay => ui.get_drop_play_spot(),
            LauncherSpot::DropPackage => ui.get_drop_package_spot(),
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
mod tests;
