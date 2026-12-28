//! The import plan of a dropped set of files and the ingest that copies the needed
//! entries into the library.

use super::*;
use crate::containers::read_whole;
use std::cell::RefCell;

/// Where the files of a game picked from a device go when they are copied
/// to a folder of their own, and where its icon comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportPlan {
    /// The files to copy: the index into the listing and the destination,
    /// relative to the new game folder, in a layout [`locate_game_dir`]
    /// reads: the `Data` folder's files below `Data/` (a `Data.wolf` and its
    /// siblings at the top), the fonts beside it at the top. No executable.
    pub copies: Vec<(usize, String)>,
    /// Where to look for the icon, best first: an `icon.png` is stored as it
    /// is, an executable only gives the icon inside it.
    pub icons: Vec<IconSource>,
    /// The indices of the files that may name the game's build, best first: each game
    /// folder's `Game.exe`, then its `GamePro.exe`. They are read, not copied.
    pub executables: Vec<usize>,
    /// Where the record of their version goes, relative to the new game folder.
    pub record: String,
}

/// A file that may hold the game's icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IconSource {
    /// The index into the listing.
    pub index: usize,
    /// Whether the file is an executable holding the icon, not an image.
    pub executable: bool,
}

/// What of the game among `paths` to copy and where to ([`ImportPlan`]);
/// `None` when no WOLF game (`BasicData/Game.dat` or `Data.wolf`) is among
/// them. The files are those [`needed_entries`] names, but the executables,
/// which are read only for the icon.
pub fn import_plan(paths: &[String]) -> Option<ImportPlan> {
    import_plan_reading(paths, ArchiveNames::BUILTIN)
}

/// [`import_plan`] for a front end whose registry reads the archive names `names`: their games
/// are found ([`find_data_root_reading`]) and their archives copied.
pub fn import_plan_reading(paths: &[String], names: ArchiveNames<'_>) -> Option<ImportPlan> {
    let normalized: Vec<Option<String>> = paths.iter().map(|path| normalize_path(path)).collect();
    let root = find_data_root_reading(normalized.iter().flatten().map(String::as_str), names);
    let kind = root.kind;
    if kind == RootKind::Unknown {
        return None;
    }
    let layout = Layout::new(root);
    let data_folder = if kind == RootKind::Loose { "Data/" } else { "" };
    let mut copies = Vec::new();
    // Per game folder: the `icon.png`, the loose `.ico` files and the executables there.
    let mut pngs: Vec<Vec<usize>> = vec![Vec::new(); layout.game_dirs.len()];
    let mut icos: Vec<Vec<usize>> = vec![Vec::new(); layout.game_dirs.len()];
    let mut executables: Vec<Vec<usize>> = vec![Vec::new(); layout.game_dirs.len()];
    for (index, path) in normalized.iter().enumerate() {
        let Some(path) = path.as_deref() else {
            continue;
        };
        // The saves the game came with: the player is asked about them when it is first played.
        if layout.role(path).is_none()
            && let Some(saved) = layout.save_beside_data(path)
        {
            copies.push((index, saved));
            continue;
        }
        if layout.role(path).is_none() && layout.is_soundfont_beside_data(path) {
            copies.push((index, file_name(path).to_owned()));
            continue;
        }
        match layout.role(path) {
            Some(Role::Data(relative)) => {
                if let Some(dir) = layout.game_dir(dir_of(path)) {
                    if file_name(path).eq_ignore_ascii_case(ICON_PNG) {
                        pngs[dir].push(index);
                    } else if is_icon_ico(file_name(path)) {
                        icos[dir].push(index);
                    }
                }
                // Beside a `Data.wolf` the files at the top (readmes, an ini) are not the
                // game's: its archives, its SoundFont and the folders of loose files are.
                let stray = kind == RootKind::Archive
                    && !relative.contains('/')
                    && !relative.eq_ignore_ascii_case(EXE_VERSION_RECORD)
                    && !names.reads(relative)
                    && !has_extension(relative, &["sf2"])
                    && !is_font_file_name(relative);
                if !stray {
                    copies.push((index, format!("{data_folder}{relative}")));
                }
            }
            Some(Role::Font) => copies.push((index, file_name(path).to_owned())),
            Some(Role::IconPng(dir)) => pngs[dir].push(index),
            Some(Role::IconIco(dir)) => icos[dir].push(index),
            Some(Role::Executable(dir)) => executables[dir].push(index),
            None => {}
        }
    }
    let version_sources = executables
        .iter()
        .flat_map(|here| {
            GAME_EXECUTABLES.iter().filter_map(|wanted| {
                here.iter().copied().find(|&index| {
                    let path = normalized[index].as_deref().unwrap_or_default();
                    file_name(path).eq_ignore_ascii_case(wanted)
                })
            })
        })
        .collect();
    let mut icons = Vec::new();
    for ((pngs, mut icos), mut executables) in pngs.into_iter().zip(icos).zip(executables) {
        icons.extend(pngs.into_iter().take(1).map(|index| IconSource {
            index,
            executable: false,
        }));
        // The author's own `.ico` beats the icon inside the executable (often the editor's
        // default): `Game.ico` first, then `icon.ico`.
        icos.sort_by_key(|&index| {
            let path = normalized[index].clone().unwrap_or_default();
            (!file_name(&path).eq_ignore_ascii_case(GAME_ICO), path)
        });
        icons.extend(icos.into_iter().map(|index| IconSource {
            index,
            executable: false,
        }));
        // `Game.exe` first, then the other executables in path order.
        let path_of = |index: usize| normalized[index].clone().unwrap_or_default();
        executables.sort_by_key(|&index| {
            let path = path_of(index);
            (!file_name(&path).eq_ignore_ascii_case(GAME_EXE), path)
        });
        icons.extend(executables.into_iter().map(|index| IconSource {
            index,
            executable: true,
        }));
    }
    Some(ImportPlan {
        copies,
        icons,
        executables: version_sources,
        record: format!("{data_folder}{EXE_VERSION_RECORD}"),
    })
}

/// How many games `paths` hold: the folders with a `Game.exe` beside a data
/// root (a `Data` and a `Data-empty` of one game folder are one game), else
/// the data roots at the shallowest depth. A game whose folder holds all the
/// others (samples bundled inside it) is the one game. A listing of a whole
/// storage holds many; the player is to pick the game's own folder.
pub fn game_count(paths: &[String]) -> usize {
    let normalized: Vec<String> = paths
        .iter()
        .filter_map(|path| normalize_path(path))
        .collect();
    let mut candidates: Vec<&str> = Vec::new();
    let mut executables: Vec<&str> = Vec::new();
    for path in &normalized {
        if let Some(prefix) = prefix_before(path, GAME_DAT)
            .or_else(|| prefix_before(path, DATA_ARCHIVE))
            .or_else(|| prefix_before(path, BASIC_DATA_ARCHIVE))
        {
            candidates.push(prefix);
        } else if file_name(path).eq_ignore_ascii_case(GAME_EXE) {
            executables.push(dir_of(path));
        }
    }
    candidates.sort_unstable();
    candidates.dedup();
    let mut owners: Vec<&str> = candidates
        .iter()
        .filter_map(|prefix| {
            executables.iter().copied().find(|dir| {
                dir.eq_ignore_ascii_case(prefix) || dir.eq_ignore_ascii_case(parent_dir(prefix))
            })
        })
        .collect();
    if owners.is_empty() {
        let shallowest = candidates
            .iter()
            .map(|prefix| prefix.matches('/').count())
            .min();
        return candidates
            .iter()
            .filter(|prefix| Some(prefix.matches('/').count()) == shallowest)
            .count();
    }
    owners.sort_unstable_by_key(|dir| dir.to_ascii_lowercase());
    owners.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    // Games bundled inside one game's folder (an editor package's samples) are
    // not more games; siblings, and unrelated folders, are.
    if owners.iter().any(|outer| {
        owners
            .iter()
            .all(|dir| strip_prefix_ci(dir, outer).is_some())
    }) {
        return 1;
    }
    owners.len()
}

/// Why the game among `paths` is not played, when its files say so without
/// being read: a `GamePro.exe` beside a renamed `Data.*` file, with no `Data`
/// folder or `Data.wolf`, is the Pro protection's own packaging, and a
/// per-file protected (`.wolfx`) file that does not wrap a font locks the data
/// of the game. A wrapped font (`.ttf.wolfx`, `.otf.wolfx`, `.ttc.wolfx`) does
/// not refuse the game.
pub fn refusal_for_paths(paths: &[String]) -> Option<Refusal> {
    refusal_for_paths_reading(paths, ArchiveNames::BUILTIN)
}

/// [`refusal_for_paths`] where an archive `names` reads is no renamed one
/// ([`renamed_data_beside_gamepro_reading`]).
pub fn refusal_for_paths_reading(paths: &[String], names: ArchiveNames<'_>) -> Option<Refusal> {
    let normalized: Vec<String> = paths
        .iter()
        .filter_map(|path| normalize_path(path))
        .collect();
    let protected = normalized.iter().any(|path| is_wrapped_non_font(path))
        || renamed_data_beside_gamepro_reading(normalized.iter().map(String::as_str), names);
    protected.then_some(Refusal::Protected)
}

/// The refusal of a protected file read from the container, by its magic:
/// the `WOLFX` head of a file that is not a font.
pub(super) fn refuse_protected_payload(name: &str, bytes: &[u8]) -> Result<(), SideloadError> {
    if is_protected_payload(name, bytes) {
        Err(SideloadError::new(Refusal::Protected.to_string()))
    } else {
        Ok(())
    }
}

/// A container entry: its normalized path and, until read, its content.
pub(super) struct Entry<T> {
    pub(super) path: String,
    pub(super) item: Option<T>,
}

/// Builds the game from the container's `items` (path and a handle on the
/// content), reading a content only when the game needs it through `read`.
///
/// 1. Everything below the data root, but executables, becomes a file of
///    the `Data` folder, named relative to the root. Files outside it are
///    not game data.
/// 2. The font files directly beside the `Data` folder are collected, as
///    `Game.exe` registers those next to it.
/// 3. The icon is the first found in the game's folders (beside the `Data`
///    folder, then the root): their `icon.png`, else their loose `Game.ico` (or `icon.ico`),
///    else the icon inside their `Game.exe` (any other executable after it).
///
/// # Errors
///
/// A content that `read` cannot read, or a container without files.
pub fn ingest<T>(
    items: impl IntoIterator<Item = (String, T)>,
    read: impl FnMut(T) -> Result<Vec<u8>, SideloadError>,
) -> Result<Sideloaded, SideloadError> {
    ingest_reading(items, read, ArchiveNames::BUILTIN)
}

/// [`ingest`] for a front end whose registry reads the archive names `names`: their games are
/// found and not refused ([`refusal_for_paths_reading`]).
///
/// # Errors
///
/// As [`ingest`].
pub fn ingest_reading<T>(
    items: impl IntoIterator<Item = (String, T)>,
    read: impl FnMut(T) -> Result<Vec<u8>, SideloadError>,
    names: ArchiveNames<'_>,
) -> Result<Sideloaded, SideloadError> {
    let mut files = MemoryFiles::new();
    let rest = ingest_with(items, read, names, |relative, item, want, read| {
        let bytes = read(item)?;
        refuse_protected_payload(relative, &bytes)?;
        let kept = want.then(|| bytes.clone());
        files.insert(relative, bytes);
        Ok(kept)
    })?;
    Ok(assemble(files, rest, |bytes| Arc::new(bytes)))
}

/// [`ingest_reading`] for contents that are not to be copied here: `into_source` makes each one a
/// [`ByteSource`], and a file of the `Data` folder is held by its source. Only the head of such a
/// file is read, unless the file also stands for the game (its `icon.png`); the fonts, icons and
/// executables are read whole.
///
/// # Errors
///
/// As [`ingest`], and a source that cannot be read.
pub fn ingest_sources_reading<T>(
    items: impl IntoIterator<Item = (String, T)>,
    into_source: impl FnMut(T) -> Result<Arc<dyn ByteSource>, SideloadError>,
    names: ArchiveNames<'_>,
) -> Result<Sideloaded, SideloadError> {
    // Both readers of `ingest_with` turn an item into a source.
    let into_source = RefCell::new(into_source);
    let source_of = |item: T| (into_source.borrow_mut())(item);
    let read_all = |name: &str, source: &dyn ByteSource| {
        read_whole(source).map_err(|error| SideloadError::new(format!("{name}: {error}")))
    };
    let mut files = MemoryFiles::new();
    let rest = ingest_with(
        items,
        |item| read_all("a file of the game", &*source_of(item)?),
        names,
        |relative, item, want, _| {
            let source = source_of(item)?;
            let head = source_head(&*source)
                .map_err(|error| SideloadError::new(format!("{relative}: {error}")))?;
            refuse_protected_payload(relative, &head)?;
            let kept = want.then(|| read_all(relative, &*source)).transpose()?;
            files.insert_source(relative, source);
            Ok(kept)
        },
    )?;
    Ok(assemble(files, rest, |bytes| Arc::new(bytes)))
}

/// [`ingest_reading`] with each file of the `Data` folder and each executable handed to
/// `store_entry` as soon as it is read, and held by the source it returns.
pub(super) fn ingest_storing<T>(
    items: impl IntoIterator<Item = (String, T)>,
    read: impl FnMut(T) -> Result<Vec<u8>, SideloadError>,
    names: ArchiveNames<'_>,
    mut store_entry: impl FnMut(Vec<u8>) -> Arc<dyn ByteSource>,
) -> Result<Sideloaded, SideloadError> {
    let mut files = MemoryFiles::new();
    let rest = ingest_with(items, read, names, |relative, item, want, read| {
        let bytes = read(item)?;
        refuse_protected_payload(relative, &bytes)?;
        let kept = want.then(|| bytes.clone());
        files.insert_source(relative, store_entry(bytes));
        Ok(kept)
    })?;
    Ok(assemble(files, rest, store_entry))
}

/// How many leading bytes of a source are read to tell what it is.
const HEAD_LEN: usize = 8;

/// The first [`HEAD_LEN`] bytes of `source`, or all of a shorter one.
pub(super) fn source_head(source: &dyn ByteSource) -> io::Result<Vec<u8>> {
    let have = usize::try_from(source.len()).map_or(HEAD_LEN, |len| len.min(HEAD_LEN));
    let mut head = vec![0; have];
    source.read_at(0, &mut head)?;
    Ok(head)
}

/// The game of the `Data` folder's `files` and of what [`ingest_with`] read besides them, each
/// executable held by what `hold` makes of its bytes.
fn assemble(
    mut files: MemoryFiles,
    rest: IngestedRest,
    mut hold: impl FnMut(Vec<u8>) -> Arc<dyn ByteSource>,
) -> Sideloaded {
    // A record the game's files hold already stands.
    if let Some(version) = rest.exe_version
        && files.read(EXE_VERSION_RECORD).is_none()
    {
        files.insert(EXE_VERSION_RECORD, version.to_record().into_bytes());
    }
    for executable in rest.executables {
        if let Some(bytes) = executable.bytes {
            files.insert_executable_source(executable.name, hold(bytes));
        }
    }
    Sideloaded {
        files,
        fonts: rest.fonts,
        icon: rest.icon,
    }
}

/// What [`ingest_with`] reads besides the files of the `Data` folder.
#[derive(Debug, Default)]
pub(crate) struct IngestedRest {
    pub fonts: Vec<Vec<u8>>,
    pub icon: Option<Vec<u8>>,
    /// The version of the game's `Game.exe` or `GamePro.exe` ([`game_exe_version`]).
    pub exe_version: Option<ExeVersion>,
    /// The game's executables ([`FoundIcons::game_executables`]).
    pub executables: Vec<FoundExecutable>,
}

/// A game executable met while ingesting ([`GAME_EXECUTABLES`]).
#[derive(Debug)]
pub(crate) struct FoundExecutable {
    /// The name it is looked up by: `Game.exe` or `GamePro.exe`.
    pub name: &'static str,
    /// Its path in the listing, as [`normalize_path`] gives it.
    #[cfg_attr(
        target_arch = "wasm32",
        expect(
            dead_code,
            reason = "only a ZIP served from a file finds its entry again"
        )
    )]
    pub path: String,
    /// Its bytes, when they could be read.
    pub bytes: Option<Vec<u8>>,
}

/// What a data sink is given to read a content with.
pub(super) type ReadItem<'a, T> = &'a mut dyn FnMut(T) -> Result<Vec<u8>, SideloadError>;

/// [`ingest`] with the files of the `Data` folder left to `store`: it is called with each file's
/// path relative to the data root, its content handle, whether the caller needs its bytes (the
/// folder's own `icon.png` stands for the game) and the reader; it returns the bytes when asked
/// for them. Fonts, icons and executables are read here.
pub(crate) fn ingest_with<T>(
    items: impl IntoIterator<Item = (String, T)>,
    mut read: impl FnMut(T) -> Result<Vec<u8>, SideloadError>,
    names: ArchiveNames<'_>,
    mut store: impl FnMut(&str, T, bool, ReadItem<'_, T>) -> Result<Option<Vec<u8>>, SideloadError>,
) -> Result<IngestedRest, SideloadError> {
    let mut entries: Vec<Entry<T>> = items
        .into_iter()
        .filter_map(|(path, item)| {
            Some(Entry {
                path: normalize_path(&path)?,
                item: Some(item),
            })
        })
        .collect();
    if entries.is_empty() {
        return Err(SideloadError::new("no files were found"));
    }
    // Decided from the names alone: nothing of the game is read.
    if entries.iter().any(|entry| is_wrapped_non_font(&entry.path))
        || renamed_data_beside_gamepro_reading(
            entries.iter().map(|entry| entry.path.as_str()),
            names,
        )
    {
        return Err(SideloadError::new(Refusal::Protected.to_string()));
    }
    let layout = Layout::new(find_data_root_reading(
        entries.iter().map(|entry| entry.path.as_str()),
        names,
    ));

    let mut loaded = IngestedRest::default();
    let mut found = FoundIcons::default();
    for (index, entry) in entries.iter_mut().enumerate() {
        match layout.role(&entry.path) {
            Some(Role::Data(relative)) => {
                let Some(item) = entry.item.take() else {
                    continue;
                };
                // The folder's own `icon.png` also stands for the game.
                let icon = DataIcon::of(&layout, &entry.path);
                let bytes = store(relative, item, icon.is_wanted(), &mut read)?;
                if let Some(bytes) = bytes {
                    found.keep(icon, bytes);
                }
            }
            Some(Role::Font) => {
                if let Some(item) = entry.item.take() {
                    loaded.fonts.push(read(item)?);
                }
            }
            Some(Role::IconPng(dir)) => {
                if let Some(item) = entry.item.take() {
                    let bytes = read(item)?;
                    refuse_protected_payload(&entry.path, &bytes)?;
                    found.png.push((dir, bytes));
                }
            }
            Some(Role::IconIco(dir)) => {
                if let Some(item) = entry.item.take() {
                    let bytes = read(item)?;
                    refuse_protected_payload(&entry.path, &bytes)?;
                    found
                        .ico
                        .push((dir, file_name(&entry.path).to_owned(), bytes));
                }
            }
            Some(Role::Executable(dir)) => found.executables.push((dir, index)),
            None => {}
        }
    }

    loaded.exe_version = found.exe_version(layout.game_dirs.len(), &mut entries, &mut read);
    loaded.executables = found.game_executables(layout.game_dirs.len(), &mut entries, &mut read);
    for dir in 0..layout.game_dirs.len() {
        loaded.icon = found.icon_of(dir, &mut entries, &mut read)?;
        if loaded.icon.is_some() {
            break;
        }
    }
    Ok(loaded)
}

/// The icons met while ingesting, per game folder: the `.png` icons, the loose `.ico` files
/// (by name) and the executables (by entry index).
#[derive(Default)]
struct FoundIcons {
    png: Vec<(usize, Vec<u8>)>,
    ico: Vec<(usize, String, Vec<u8>)>,
    executables: Vec<(usize, usize)>,
    /// The icons of the executables read for their version, by entry index.
    read_icons: BTreeMap<usize, Option<Vec<u8>>>,
    /// The bytes of the executables read for their version, by entry index, until
    /// [`Self::game_executables`] takes them.
    read_executables: BTreeMap<usize, Vec<u8>>,
}

impl FoundIcons {
    /// The version of the game's executable: that of the first `Game.exe`, else
    /// `GamePro.exe`, of the game folders in order that names a v3 build. One that cannot be
    /// read is passed over: the game plays without it.
    fn exe_version<T>(
        &mut self,
        dirs: usize,
        entries: &mut [Entry<T>],
        read: &mut impl FnMut(T) -> Result<Vec<u8>, SideloadError>,
    ) -> Option<ExeVersion> {
        for dir in 0..dirs {
            for name in GAME_EXECUTABLES {
                let named = self.executables.iter().find_map(|&(at, index)| {
                    (at == dir && file_name(&entries[index].path).eq_ignore_ascii_case(name))
                        .then_some(index)
                });
                let Some(index) = named else {
                    continue;
                };
                let Some(bytes) = entries[index].item.take().and_then(|item| read(item).ok())
                else {
                    continue;
                };
                self.read_icons.insert(index, extract_pe_icon(&bytes));
                let version = game_exe_version(&bytes);
                self.read_executables.insert(index, bytes);
                if version.is_some() {
                    return version;
                }
            }
            // A game that ships its executable under another name: the first other
            // executable, in path order, that is not a helper and names a build.
            let mut renamed: Vec<usize> = self
                .executables
                .iter()
                .filter(|&&(at, index)| {
                    let name = file_name(&entries[index].path);
                    at == dir
                        && !GAME_EXECUTABLES
                            .iter()
                            .any(|game| name.eq_ignore_ascii_case(game))
                        && !is_excluded_executable_name(name)
                })
                .map(|&(_, index)| index)
                .collect();
            renamed.sort_by(|&a, &b| entries[a].path.cmp(&entries[b].path));
            for index in renamed {
                let Some(bytes) = entries[index].item.take().and_then(|item| read(item).ok())
                else {
                    continue;
                };
                self.read_icons.insert(index, extract_pe_icon(&bytes));
                if let Some(version) = game_exe_version(&bytes) {
                    return Some(version);
                }
            }
        }
        None
    }

    /// The executables of the first game folder that has one, `Game.exe` first, then
    /// `GamePro.exe`, with their bytes: those read for the version are kept, the others are
    /// read now (and their icons kept for [`Self::icon_of`]).
    fn game_executables<T>(
        &mut self,
        dirs: usize,
        entries: &mut [Entry<T>],
        read: &mut impl FnMut(T) -> Result<Vec<u8>, SideloadError>,
    ) -> Vec<FoundExecutable> {
        for dir in 0..dirs {
            let mut found = Vec::new();
            for name in GAME_EXECUTABLES {
                let named = self.executables.iter().find_map(|&(at, index)| {
                    (at == dir && file_name(&entries[index].path).eq_ignore_ascii_case(name))
                        .then_some(index)
                });
                let Some(index) = named else {
                    continue;
                };
                let bytes = self.read_executables.remove(&index).or_else(|| {
                    let bytes = entries[index]
                        .item
                        .take()
                        .and_then(|item| read(item).ok())?;
                    self.read_icons.insert(index, extract_pe_icon(&bytes));
                    Some(bytes)
                });
                found.push(FoundExecutable {
                    name,
                    path: entries[index].path.clone(),
                    bytes,
                });
            }
            if !found.is_empty() {
                return found;
            }
        }
        Vec::new()
    }

    /// The icon of game folder `dir`: its `.png`; else a loose `.ico` of the author, which
    /// beats the icon inside the executable (`Game.ico` first); else the icon of an
    /// executable, `Game.exe` first, then the others in path order.
    fn icon_of<T>(
        &self,
        dir: usize,
        entries: &mut [Entry<T>],
        read: &mut impl FnMut(T) -> Result<Vec<u8>, SideloadError>,
    ) -> Result<Option<Vec<u8>>, SideloadError> {
        if let Some((_, png)) = self.png.iter().find(|(at, _)| *at == dir) {
            return Ok(Some(png.clone()));
        }
        let ico = self
            .ico
            .iter()
            .filter(|(at, _, _)| *at == dir)
            .min_by_key(|(_, name, _)| !name.eq_ignore_ascii_case(GAME_ICO));
        if let Some((_, _, ico)) = ico {
            return Ok(Some(ico.clone()));
        }
        let mut here: Vec<usize> = self
            .executables
            .iter()
            .filter(|(at, _)| *at == dir)
            .map(|&(_, index)| index)
            .collect();
        here.sort_by_key(|&index| {
            let path = &entries[index].path;
            (
                !file_name(path).eq_ignore_ascii_case("Game.exe"),
                path.clone(),
            )
        });
        let mut icon = None;
        for index in here {
            if let Some(read_already) = self.read_icons.get(&index) {
                icon.clone_from(read_already);
            } else if let Some(item) = entries[index].item.take() {
                icon = extract_pe_icon(&read(item)?);
            }
            if icon.is_some() {
                break;
            }
        }
        Ok(icon)
    }
}

/// What a file of the `Data` folder is as an icon: the folder's own `icon.png`, or a loose
/// `.ico` (with its name), each of game folder `dir`; or neither.
enum DataIcon<'p> {
    Png(usize),
    Ico(usize, &'p str),
    None,
}

impl<'p> DataIcon<'p> {
    fn of(layout: &Layout, path: &'p str) -> Self {
        let name = file_name(path);
        match layout.game_dir(dir_of(path)) {
            Some(dir) if name.eq_ignore_ascii_case(ICON_PNG) => Self::Png(dir),
            Some(dir) if is_icon_ico(name) => Self::Ico(dir, name),
            _ => Self::None,
        }
    }

    /// Whether the caller needs the file's bytes.
    fn is_wanted(&self) -> bool {
        !matches!(self, Self::None)
    }
}

impl FoundIcons {
    /// Keeps the bytes of a `Data` file that is an icon.
    fn keep(&mut self, icon: DataIcon<'_>, bytes: Vec<u8>) {
        match icon {
            DataIcon::Png(dir) => self.png.push((dir, bytes)),
            DataIcon::Ico(dir, name) => self.ico.push((dir, name.to_owned(), bytes)),
            DataIcon::None => {}
        }
    }
}
