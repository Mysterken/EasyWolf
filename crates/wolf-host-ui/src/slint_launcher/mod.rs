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
use wolf_text::tr;

use slint::platform::software_renderer::{MinimalSoftwareWindow, PremultipliedRgbaColor};
use slint::platform::{PointerEventButton, WindowEvent, update_timers_and_animations};
use slint::{
    ComponentHandle, Image, LogicalPosition, ModelRc, PhysicalSize, Rgba8Pixel, SharedPixelBuffer,
    SharedString, VecModel,
};
use wolf_render::overlay::OverlayCanvas;
use wolf_render::{Color, Texture};

use crate::slint_overlay::{PointerPhase, scale_for};
use crate::slint_platform;
use crate::slint_ui::{
    Env, GameItem, Glide, Label, LauncherWindow, OptionItem, Pal, PatchItem, SaveCopy, Spot,
};
#[cfg(not(target_arch = "wasm32"))]
pub use wolf_host::library::{DetailsForm, IconEdit};
use wolf_host::pack_config::PackPreset;
use wolf_host::settings::ThemeMode;
use wolf_host::sideload::GameDescriptor;
use wolf_host::ui_feedback::{CueQueue, UiCue};

mod art;
#[cfg(not(target_arch = "wasm32"))]
mod copies;
mod desktop;
mod dialogs;
mod distribution;
pub use self::distribution::{ExportProfile, ShownSettings};
mod forms;
mod library;
#[cfg(not(target_arch = "wasm32"))]
mod progress;
mod sheet;

#[cfg(not(target_arch = "wasm32"))]
pub use copies::{restore_text, saves_shown, when_text};
pub use desktop::{CARD_SIZE, CARD_SIZES, SortColumn};
mod frame;
use frame::next_generation;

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
    /// "View" on the line that names a newer version.
    ViewUpdate,
    /// "Dismiss" on that line.
    DismissUpdate,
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
    /// Put back earlier copy `n` of the saves sheet's list (confirmed).
    RestoreSaveCopy(usize),
    /// The sheet asks for a shortcut to the game on the home screen.
    AddHomeShortcut(usize),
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
    /// A preset was picked in the distribution profile of the export sheet: the host answers with
    /// [`SlintLauncher::set_export_profile`], the switches of that preset.
    PackagePreset(PackPreset),
    /// "Open Game Folder" of a computer's menu, for game `n` of the list.
    OpenGameFolder(usize),
    /// "Open Saves Folder" of a computer's menu, for game `n` of the list.
    OpenSavesFolder(usize),
    /// "Save easywolf.toml" of the export sheet: the host reads
    /// [`SlintLauncher::export_profile`], writes the file and says how that went with
    /// [`SlintLauncher::set_export_profile_status`].
    SavePackageProfile,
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
    /// The sheet's "Add to Home Screen" row.
    HomeShortcutRow,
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
    /// The "Distribution Profile" row of the export sheet, which folds the profile open or shut.
    ExportProfile,
    /// "Save easywolf.toml" of the export sheet's distribution profile.
    ExportSaveProfile,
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
    /// "Play" of the menu of a right click.
    MenuPlay,
    /// "Favorite" of that menu.
    MenuFavorite,
    /// "Edit Details..." of that menu.
    MenuEdit,
    /// "Game Settings..." of that menu.
    MenuSettings,
    /// "Export / Package..." of that menu.
    MenuExport,
    /// "Remove..." of that menu.
    MenuRemove,
    /// "Open Game Folder" of a computer's menu.
    MenuGameFolder,
    /// "Open Saves Folder" of that menu.
    MenuSavesFolder,
    /// "Saves Manager..." of that menu.
    MenuSavesManager,
    /// "Patch Manager..." of that menu.
    MenuPatchManager,
    /// "All" of a computer's sidebar.
    SectionAll,
    /// "Recent" of the sidebar.
    SectionRecent,
    /// "Favorites" of the sidebar.
    SectionFavorites,
    /// "Play" of the bar of the selected game.
    SelectionPlay,
    /// The narrow end of the card size slider.
    SizeStart,
    /// The wide end of the card size slider.
    SizeEnd,
    /// "Play Game" of the action sheet.
    Play,
    /// "Game Settings" of the action sheet.
    GameSettings,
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
    /// "Restore" of earlier copy `n` of the sheet's saves.
    RestoreCopy(usize),
    /// "Restore" on the question that follows it.
    ConfirmRestoreCopy,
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
    /// The three dots of patch `n`.
    PatchMenu(usize),
    /// "Move up" of the menu of patch `n`.
    MoveUp(usize),
    /// "Move down" of that menu.
    MoveDown(usize),
    /// "Remove" of that menu.
    RemovePatch(usize),
    /// The row of save `n`, which opens and closes its copies.
    SaveRow(usize),
    /// Tab `n` of the sheet: 0 Saves, 1 Patches, 2 Details.
    Tab(usize),
    /// The cross of the sheet.
    Close,
    /// "Extract" of a `.zip` game's sheet.
    Extract,
    /// "Remove" of the patch removal question.
    ConfirmRemovePatch,
    /// Library option `n`.
    Option(usize),
    /// The message at the bottom.
    Message,
    /// "View" on the line about a newer version.
    UpdateView,
    /// "Dismiss" on that line.
    UpdateDismiss,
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

/// An earlier copy of a save, as the game sheet lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveCopyData {
    /// When it was saved.
    pub when: String,
    /// Its place in the flat list of copies the front end keeps, which a restore names.
    pub at: usize,
}

/// One save of a game, as the game sheet lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveRowData {
    /// "Save 1", "Autosave", "System data" or the file's name.
    pub name: String,
    /// When the save the game reads now was made.
    pub when: String,
    /// It is the game's newest save.
    pub newest: bool,
    /// The earlier copies of it, the newest first.
    pub copies: Vec<SaveCopyData>,
}

/// The saves of a game, as the game sheet lists them ([`saves_shown`]).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SavesShown {
    /// One row a save.
    pub rows: Vec<SaveRowData>,
    /// There is a save file to export.
    pub can_export: bool,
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

use art::blank_art;
pub(crate) use art::text_art;

/// Whether [`text_art`] has a glyph for every letter of `text`: the face's, else the built-in
/// font's (ASCII and Japanese). A text with another letter is left to Slint and the system's fonts.
pub(crate) fn art_draws(text: &str, font: Option<&wolf_render::FontFace>) -> bool {
    text.chars()
        .all(|c| font.is_some_and(|face| face.has_glyph(c)) || wolf_render::font::has_glyph(c))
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
    /// Where the keys stand on the line about a newer version: 0 not on it, 1 "View", 2
    /// "Dismiss". The card keeps its place in `focused` meanwhile.
    update_focus: i32,
    /// What each game (by slug) was found to read, in words ([`Self::set_controls`]).
    controls: std::collections::HashMap<String, String>,
    /// The details sheet has been up since [`LauncherUiEvent::OpenDetails`] was raised.
    details_announced: bool,
    patches: Vec<PatchData>,
    saves: SavesShown,
    sheet: sheet::SheetState,
    texts: Texts,
    message_is_notice: bool,
    /// When the notice shown goes by itself, on the clock of [`slint_platform::now`]; `None` for
    /// no message and for an error, which stays until it is dismissed.
    notice_expires_at: Option<Duration>,
    font: Option<Arc<wolf_render::FontFace>>,
    /// The same face, for the labels that are fitted when the component asks.
    art_font: Rc<RefCell<Option<Arc<wolf_render::FontFace>>>>,
    /// Laid out for a computer ([`Self::set_desktop`]).
    desktop: bool,
    /// What the view showed when the cards were last built.
    shown_view: desktop::View,
    /// The scale a desktop draws at, whatever the window's size ([`Self::set_pixel_scale`]).
    pixel_scale: Option<f32>,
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
    /// Which drawing the buffer holds ([`Self::frame_generation`]).
    generation: u64,
    /// The sounds and touches the player's moves asked for ([`Self::take_ui_cues`]).
    cues: CueQueue,
    /// Which sheets and questions were up when the cues were last taken ([`Self::sheet_mask`]).
    sheets_seen: u32,
    /// Whether the pills and the card press glide: from the first frame drawn on.
    glide: Glide,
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
        slint_platform::use_system_fonts_where_needed(&ui.global::<wolf_ui::Typeface<'_>>());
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
            update_focus: 0,
            controls: std::collections::HashMap::new(),
            details_announced: false,
            patches: Vec::new(),
            saves: SavesShown::default(),
            sheet: sheet::SheetState::default(),
            texts: Texts::default(),
            message_is_notice: false,
            notice_expires_at: None,
            font: None,
            art_font: Rc::default(),
            desktop: false,
            shown_view: desktop::View::default(),
            pixel_scale: None,
            buffer: Vec::new(),
            size: (0, 0),
            scale: 1.0,
            ui_scale: 1.0,
            theme: ThemeMode::Dark,
            system_light: None,
            fresh: false,
            generation: next_generation(),
            cues: CueQueue::new(),
            sheets_seen: 0,
            glide: Glide::Off,
        };
        launcher.connect();
        launcher
    }

    /// Wires the component's callbacks to the event queue.
    fn connect(&self) {
        let ui = &self.ui;
        art::connect(
            &ui.global::<wolf_ui::Typeface<'_>>(),
            Rc::clone(&self.art_font),
        );
        // A press on the sheet comes back to the sheet, which knows what it does.
        ui.global::<crate::slint_ui::SheetKeys<'_>>().on_activate({
            let weak = ui.as_weak();
            move |control, at| {
                if let Some(ui) = weak.upgrade() {
                    ui.invoke_sheet_activate(control, at);
                }
            }
        });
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
        ui.on_view_update(push(LauncherUiEvent::ViewUpdate));
        ui.on_dismiss_update(push(LauncherUiEvent::DismissUpdate));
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
        ui.on_restore_save_copy(with_index(LauncherUiEvent::RestoreSaveCopy));
        ui.on_add_home_shortcut(with_index(LauncherUiEvent::AddHomeShortcut));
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
        ui.on_open_game_folder(with_index(LauncherUiEvent::OpenGameFolder));
        ui.on_open_saves_folder(with_index(LauncherUiEvent::OpenSavesFolder));
        ui.on_open_package(with_index(LauncherUiEvent::OpenPackage));
        ui.on_run_export(with_index(LauncherUiEvent::RunPackage));
        ui.on_open_export_folder(push(LauncherUiEvent::OpenPackageFolder));
        ui.on_export_preset_picked({
            let events = Rc::clone(&self.events);
            move |at: i32| {
                if let Some(preset) = place(at).and_then(|at| PackPreset::ALL.get(at)) {
                    events
                        .borrow_mut()
                        .push(LauncherUiEvent::PackagePreset(*preset));
                }
            }
        });
        ui.on_save_export_profile(push(LauncherUiEvent::SavePackageProfile));
    }

    // ----- what the library shows -----

    /// Says that `release` is out on a line below the shelf, or takes the line away.
    pub fn set_update(&mut self, release: Option<&wolf_host::update_check::Release>) {
        let text = release.map_or_else(String::new, |release| {
            tr::library_update_available(release.version())
        });
        if self.ui.get_update_text() != text.as_str() {
            self.ui.set_update_text(text.into());
            if release.is_none() {
                self.leave_update();
            }
            self.fresh = true;
        }
    }

    /// The words of that line while it shows.
    pub fn update_line(&self) -> Option<String> {
        let text = self.ui.get_update_text();
        (!text.is_empty()).then(|| text.to_string())
    }

    /// Moves the keys onto the line (`at` 1 or 2) or along it.
    fn focus_update(&mut self, at: i32) {
        if at != self.update_focus {
            self.update_focus = at;
            self.ui.set_update_focus(at);
            // The ring leaves the card; the card keeps its place.
            self.ui.set_focused_index(-1);
            self.cues.push(UiCue::FocusTick);
            self.fresh = true;
        }
    }

    /// The keys go back to the cards.
    pub(super) fn leave_update(&mut self) -> bool {
        if self.update_focus == 0 {
            return false;
        }
        self.update_focus = 0;
        self.ui.set_update_focus(0);
        self.ui.set_focused_index(self.focused);
        self.fresh = true;
        true
    }

    /// Draws text in `font`, a face of the device, when it must be rasterized here; `None` is the
    /// built-in 8x8 font.
    pub fn set_font(&mut self, font: Option<Arc<wolf_render::FontFace>>) {
        self.art_font.replace(font.clone());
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
        let recent = self
            .games
            .iter()
            .filter(|g| g.last_played.is_some())
            .count();
        self.ui.set_recent_count(index(recent));
        let favorites = self.games.iter().filter(|g| g.favorite).count();
        self.ui.set_favorite_count(index(favorites));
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

    /// How many saves each card says its game has, in the order of the list.
    pub fn save_counts(&self) -> Vec<u32> {
        self.games.iter().map(|game| game.saves).collect()
    }

    /// How the library shows: the shelf of covers or the compact list.
    pub fn layout_mode(&self) -> LayoutMode {
        LayoutMode::from_index(self.ui.get_layout_mode())
    }

    /// Shows the library as `mode` (the front end restores the player's last choice with this).
    pub fn set_layout_mode(&mut self, mode: LayoutMode) {
        self.ui.set_layout_mode(mode.index());
        self.apply_search();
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
                    self.ui.set_import_title(self.label(&shown.title, 15.0));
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

    /// Hides all of the library, for a game started from a home screen icon. The sheets and
    /// menus are drawn over what hides it, so those left open are closed; a question stays up.
    pub fn set_veiled(&mut self, veiled: bool) {
        self.ui.set_veiled(veiled);
        if veiled {
            self.ui.set_menu_open(false);
            self.ui.set_action_open(false);
            self.ui.set_saves_game(-1);
            self.ui.set_patches_game(-1);
            self.ui.set_options_open(false);
            self.ui.set_add_open(false);
            self.ui.set_edit_open(false);
            self.ui.set_drop_open(false);
        }
        self.fresh = true;
    }

    /// Puts up the loading screen of game `starting`, or takes it down with `None`. It comes
    /// into sight only once the start has run for a moment.
    pub fn set_loading(&mut self, starting: Option<usize>) {
        let shown = starting.and_then(|at| Some((at, self.games.get(at)?)));
        match shown {
            Some((at, game)) => {
                let spoken = tr::messages_starting_title(&game.title);
                self.ui.set_loading_game(self.game_item(at, game, 20.0));
                self.ui.set_loading_spoken(spoken.into());
                self.ui.set_loading(true);
            }
            None => self.ui.set_loading(false),
        }
        self.fresh = true;
    }

    /// Whether a game's loading screen is up, in sight or not yet ([`Self::set_loading`]).
    pub fn is_loading(&self) -> bool {
        self.ui.get_loading()
    }

    /// Whether the library is hidden ([`Self::set_veiled`]).
    pub fn is_veiled(&self) -> bool {
        self.ui.get_veiled()
    }

    /// How many cards a row of the shelf holds (1 in the list): a controller's up and down step
    /// by this many.
    pub fn columns(&self) -> usize {
        usize::try_from(self.ui.get_columns()).unwrap_or(1).max(1)
    }

    /// A tile's width and its icon's, in logical pixels.
    #[cfg(test)]
    fn tile_and_icon(&self) -> (f32, f32) {
        (self.ui.get_tile_width(), self.ui.get_icon_size())
    }

    fn shown_count(&self) -> i32 {
        index(slint::Model::row_count(&self.ui.get_games()))
    }

    /// Puts the focus on card `at` (kept among the cards shown) and scrolls it into view.
    pub fn set_focused_index(&mut self, at: i32) {
        self.leave_update();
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
            self.cues.push(UiCue::FocusTick);
            self.fresh = true;
        }
    }

    /// Puts the focus back on the card of game `at` of the library after the list changed,
    /// without a cue and without scrolling.
    pub fn keep_focus_on(&mut self, at: usize) {
        let games = self.ui.get_games();
        let row = (0..slint::Model::row_count(&games)).find(|row| {
            slint::Model::row_data(&games, *row).and_then(|game| place(game.id)) == Some(at)
        });
        if let Some(row) = row {
            self.focused = index(row);
            self.ui.set_focused_index(self.focused);
            self.fresh = true;
        }
    }

    /// The focus moves to the next card.
    pub fn focus_next(&mut self) {
        if self.sheet_up() {
            if self.sheet_has_keys() {
                self.sheet_sideways(1);
            }
            return;
        }
        let past_the_cards = self.shown_count() == 0 || self.focused + 1 >= self.shown_count();
        if self.update_focus > 0 || (past_the_cards && self.update_line().is_some()) {
            self.focus_update((self.update_focus + 1).min(2));
            return;
        }
        self.set_focused_index(self.focused.saturating_add(1));
    }

    /// The focus moves to the previous card.
    pub fn focus_prev(&mut self) {
        if self.sheet_up() {
            if self.sheet_has_keys() {
                self.sheet_sideways(-1);
            }
            return;
        }
        match self.update_focus {
            0 => {}
            1 => {
                self.leave_update();
                return;
            }
            _ => {
                self.focus_update(1);
                return;
            }
        }
        self.set_focused_index(self.focused.saturating_sub(1));
    }

    /// The focus moves up a row of `cols` cards (to the first card from the first row).
    pub fn focus_up(&mut self, cols: usize) {
        if self.sheet_up() {
            if self.sheet_has_keys() {
                self.step_sheet(-1);
            }
            return;
        }
        if self.leave_update() {
            return;
        }
        let step = index(cols.max(1));
        self.set_focused_index(self.focused.saturating_sub(step));
    }

    /// The focus moves down a row of `cols` cards; the last row's short end takes it to the last
    /// card.
    pub fn focus_down(&mut self, cols: usize) {
        if self.sheet_up() {
            if self.sheet_has_keys() {
                self.step_sheet(1);
            }
            return;
        }
        if self.update_focus > 0 {
            return;
        }
        let step = index(cols.max(1));
        let count = self.shown_count();
        // Below the last row is the line about a newer version.
        let last_row =
            count == 0 || (self.focused >= 0 && self.focused / step == (count - 1) / step);
        if last_row && self.update_line().is_some() {
            self.focus_update(1);
            return;
        }
        self.set_focused_index(self.focused.saturating_add(step));
    }

    /// The Tab key: the next control of the sheet, or the next card.
    pub fn focus_tab(&mut self) {
        if self.sheet_has_keys() {
            self.step_sheet(1);
        } else {
            self.focus_next();
        }
    }

    /// The place in the library of the game the focus is on.
    pub fn activate_focused(&self) -> Option<usize> {
        if self.update_focus > 0 {
            return None;
        }
        let games = self.ui.get_games();
        let row = usize::try_from(self.focused).ok()?;
        place(slint::Model::row_data(&games, row)?.id)
    }
}

#[cfg(test)]
mod cue_tests;
#[cfg(test)]
mod desktop_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod update_tests;
