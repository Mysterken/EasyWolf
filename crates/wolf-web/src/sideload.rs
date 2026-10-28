// crates/wolf-web/src/sideload.rs
//! A game dropped on the page: a `.zip` archive or an unpacked folder of any
//! shape. The data root is found in the file list ([`find_data_root`]), the
//! files below it become the `Data` folder, and the fonts and the icon around
//! it are harvested, all in memory ([`ingest`]).
//!
//! The ZIP container is read here with `miniz_oxide`'s inflater: only the
//! entries the game needs are inflated ([`load_zip`]).

use std::fmt;

use wolf_host::MemoryFiles;
use wolf_parsers::extract_pe_icon;

/// A dropped game that cannot be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SideloadError(String);

impl SideloadError {
    pub(crate) fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl fmt::Display for SideloadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SideloadError {}

/// What a dropped game holds, ready for the engine.
#[derive(Debug, Default)]
pub struct Sideloaded {
    /// The files below the data root, named relative to it.
    pub files: MemoryFiles,
    /// The font files beside the game's `Data` folder (`Game.exe` registers
    /// these too; the `Data` folder's own are in `files`).
    pub fonts: Vec<Vec<u8>>,
    /// The game's icon: an `icon.png`, else the one inside `Game.exe` as an
    /// `.ico` stream.
    pub icon: Option<Vec<u8>>,
}

/// How [`find_data_root`] recognised the data root.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RootKind {
    /// `BasicData/Game.dat` of an unpacked `Data` folder.
    Loose,
    /// `Data.wolf`, mounted as the root with its sibling archives.
    Archive,
    /// Neither: every file is taken as it is.
    Unknown,
}

/// Where the `Data` folder is inside a dropped container.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataRoot {
    /// The path of the folder: empty, or `/`-terminated.
    pub prefix: String,
    pub kind: RootKind,
}

const GAME_DAT: &str = "BasicData/Game.dat";
const DATA_ARCHIVE: &str = "Data.wolf";
const ICON_PNG: &str = "icon.png";
const FONT_EXTENSIONS: [&str; 3] = ["ttf", "otf", "ttc"];

/// The data root of the container holding `paths` (normalized: `/`
/// separated, no leading `/`; see [`normalize_path`]). A `BasicData/Game.dat`
/// at any depth names it by the folder around `BasicData`; failing that a
/// `Data.wolf` names it by its own folder; failing that the root is the
/// container's. Names are compared ignoring ASCII case. Of several
/// candidates the shallowest wins (an editor's `AutoBackup` copy is deeper),
/// then a folder named `Data`, then the first in sorted order.
pub fn find_data_root<'a>(paths: impl IntoIterator<Item = &'a str>) -> DataRoot {
    let mut loose: Option<&str> = None;
    let mut archive: Option<&str> = None;
    for path in paths {
        let slot = if let Some(prefix) = prefix_before(path, GAME_DAT) {
            (&mut loose, prefix)
        } else if let Some(prefix) = prefix_before(path, DATA_ARCHIVE) {
            (&mut archive, prefix)
        } else {
            continue;
        };
        let (best, prefix) = slot;
        if best.is_none_or(|best| rank(prefix) < rank(best)) {
            *best = Some(prefix);
        }
    }
    match (loose, archive) {
        (Some(prefix), _) => DataRoot {
            prefix: prefix.to_owned(),
            kind: RootKind::Loose,
        },
        (None, Some(prefix)) => DataRoot {
            prefix: prefix.to_owned(),
            kind: RootKind::Archive,
        },
        (None, None) => DataRoot {
            prefix: String::new(),
            kind: RootKind::Unknown,
        },
    }
}

/// The folder part of `path` before `name` when `path` ends with `name` as
/// whole path components (ignoring ASCII case).
fn prefix_before<'a>(path: &'a str, name: &str) -> Option<&'a str> {
    let split = path.len().checked_sub(name.len())?;
    let (prefix, tail) = (path.get(..split)?, path.get(split..)?);
    (tail.eq_ignore_ascii_case(name) && (prefix.is_empty() || prefix.ends_with('/')))
        .then_some(prefix)
}

/// Orders the candidate folders: the shallowest first, then one named
/// `Data` (where `Game.exe` looks; an editor ships `Data-empty` beside it),
/// then by path.
fn rank(prefix: &str) -> (usize, bool, &str) {
    let named_data = prefix
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .is_some_and(|folder| folder.eq_ignore_ascii_case("Data"));
    (prefix.matches('/').count(), !named_data, prefix)
}

/// `path` without the folder `prefix`, ignoring ASCII case.
fn strip_prefix_ci<'a>(path: &'a str, prefix: &str) -> Option<&'a str> {
    let head = path.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &path[prefix.len()..])
}

/// The folder `prefix` sits in: `Game/Data/` gives `Game/`.
fn parent_dir(prefix: &str) -> &str {
    let trimmed = prefix.trim_end_matches('/');
    trimmed.rfind('/').map_or("", |at| &trimmed[..=at])
}

/// `path` as the container's file list names it: `/` separated, without a
/// leading `./` or `/`. `None` for what is not game data: a folder entry, an
/// empty name, a path stepping out with `..`, macOS's `__MACOSX` shadow
/// files.
pub fn normalize_path(path: &str) -> Option<String> {
    let path = path.replace('\\', "/");
    let path = path.trim_start_matches("./").trim_start_matches('/');
    let skipped = path.is_empty()
        || path.ends_with('/')
        || path
            .split('/')
            .any(|part| part == ".." || part == "__MACOSX");
    (!skipped).then(|| path.to_owned())
}

fn file_name(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(_, name)| name)
}

/// The folder of `path` with its trailing `/`; empty at the top.
fn dir_of(path: &str) -> &str {
    &path[..path.len() - file_name(path).len()]
}

fn extension(name: &str) -> Option<&str> {
    name.rsplit_once('.').map(|(_, extension)| extension)
}

fn has_extension(name: &str, wanted: &[&str]) -> bool {
    extension(name).is_some_and(|extension| {
        wanted
            .iter()
            .any(|known| extension.eq_ignore_ascii_case(known))
    })
}

/// What the game takes a file of the container for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role<'a> {
    /// A file of the `Data` folder, named relative to it.
    Data(&'a str),
    /// A font file beside the `Data` folder.
    Font,
    /// An `icon.png` in game folder `n` of [`Layout::game_dirs`].
    IconPng(usize),
    /// An executable in game folder `n`, which may hold the icon.
    Executable(usize),
}

/// Where the game is in a container: the data root, and the folders the game
/// keeps its own files in.
struct Layout {
    prefix: String,
    /// The folder beside the `Data` folder, when the data root is not the
    /// container's.
    beside: Option<String>,
    /// The folders searched for the icon, in order: beside the `Data`
    /// folder, then the data root.
    game_dirs: Vec<String>,
}

impl Layout {
    fn new(root: DataRoot) -> Self {
        let DataRoot { prefix, .. } = root;
        let parent = parent_dir(&prefix).to_owned();
        let mut game_dirs = vec![parent.clone()];
        if !prefix.is_empty() {
            game_dirs.push(prefix.clone());
        }
        Self {
            beside: (!prefix.is_empty()).then_some(parent),
            prefix,
            game_dirs,
        }
    }

    fn game_dir(&self, dir: &str) -> Option<usize> {
        self.game_dirs.iter().position(|known| known == dir)
    }

    /// The role of the file at the normalized `path`; `None` for a file the
    /// game has no use for.
    fn role<'a>(&self, path: &'a str) -> Option<Role<'a>> {
        let name = file_name(path);
        let dir = self.game_dir(dir_of(path));
        let is_exe = has_extension(name, &["exe"]);
        match strip_prefix_ci(path, &self.prefix).filter(|relative| !relative.is_empty()) {
            Some(_) if is_exe => dir.map(Role::Executable),
            Some(relative) => Some(Role::Data(relative)),
            None if self.beside.as_deref() == Some(dir_of(path))
                && has_extension(name, &FONT_EXTENSIONS) =>
            {
                Some(Role::Font)
            }
            None if name.eq_ignore_ascii_case(ICON_PNG) => dir.map(Role::IconPng),
            None if is_exe => dir.map(Role::Executable),
            None => None,
        }
    }
}

/// The files of a dropped folder worth reading: the indices into `paths` of
/// those the game uses. Empty when no WOLF game (`BasicData/Game.dat` or
/// `Data.wolf`) is among them, so that a page can refuse a drop without
/// reading it, and skip the rest of a large folder (an editor's, say) when it
/// holds one.
pub fn needed_entries(paths: &[String]) -> Vec<usize> {
    let normalized: Vec<Option<String>> = paths.iter().map(|path| normalize_path(path)).collect();
    let root = find_data_root(normalized.iter().flatten().map(String::as_str));
    if root.kind == RootKind::Unknown {
        return Vec::new();
    }
    let layout = Layout::new(root);
    normalized
        .iter()
        .enumerate()
        .filter(|(_, path)| {
            path.as_deref()
                .is_some_and(|path| layout.role(path).is_some())
        })
        .map(|(index, _)| index)
        .collect()
}

/// A container entry: its normalized path and, until read, its content.
struct Entry<T> {
    path: String,
    item: Option<T>,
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
///    folder, then the root): their `icon.png`, else the icon inside their
///    `Game.exe` (any other executable after it).
///
/// # Errors
///
/// A content that `read` cannot read, or a container without files.
pub fn ingest<T>(
    items: impl IntoIterator<Item = (String, T)>,
    mut read: impl FnMut(T) -> Result<Vec<u8>, SideloadError>,
) -> Result<Sideloaded, SideloadError> {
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
    let layout = Layout::new(find_data_root(
        entries.iter().map(|entry| entry.path.as_str()),
    ));

    let mut loaded = Sideloaded::default();
    let mut png_icons: Vec<(usize, Vec<u8>)> = Vec::new();
    let mut executables: Vec<(usize, usize)> = Vec::new();
    for (index, entry) in entries.iter_mut().enumerate() {
        match layout.role(&entry.path) {
            Some(Role::Data(relative)) => {
                let Some(item) = entry.item.take() else {
                    continue;
                };
                let bytes = read(item)?;
                // The folder's own `icon.png` also stands for the game.
                if let Some(dir) = layout.game_dir(dir_of(&entry.path))
                    && file_name(&entry.path).eq_ignore_ascii_case(ICON_PNG)
                {
                    png_icons.push((dir, bytes.clone()));
                }
                loaded.files.insert(relative, bytes);
            }
            Some(Role::Font) => {
                if let Some(item) = entry.item.take() {
                    loaded.fonts.push(read(item)?);
                }
            }
            Some(Role::IconPng(dir)) => {
                if let Some(item) = entry.item.take() {
                    png_icons.push((dir, read(item)?));
                }
            }
            Some(Role::Executable(dir)) => executables.push((dir, index)),
            None => {}
        }
    }

    for dir in 0..layout.game_dirs.len() {
        if let Some((_, png)) = png_icons.iter().find(|(at, _)| *at == dir) {
            loaded.icon = Some(png.clone());
            break;
        }
        // `Game.exe` first, then the other executables in path order.
        let mut here: Vec<usize> = executables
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
        for index in here {
            if let Some(item) = entries[index].item.take() {
                loaded.icon = extract_pe_icon(&read(item)?);
            }
            if loaded.icon.is_some() {
                break;
            }
        }
        if loaded.icon.is_some() {
            break;
        }
    }
    Ok(loaded)
}

/// One entry of a ZIP central directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZipEntry {
    pub name: String,
    flags: u16,
    method: u16,
    compressed_size: u32,
    size: u32,
    header_offset: u32,
}

const EOCD_SIGNATURE: u32 = 0x0605_4b50;
const CENTRAL_SIGNATURE: u32 = 0x0201_4b50;
const LOCAL_SIGNATURE: u32 = 0x0403_4b50;
const EOCD_LEN: usize = 22;
/// The longest comment an end-of-directory record can carry.
const MAX_COMMENT: usize = 0xffff;
const FLAG_ENCRYPTED: u16 = 1;
const FLAG_UTF8: u16 = 1 << 11;
const METHOD_STORED: u16 = 0;
const METHOD_DEFLATED: u16 = 8;

fn le16(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(
        bytes.get(at..at.checked_add(2)?)?.try_into().ok()?,
    ))
}

fn le32(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        bytes.get(at..at.checked_add(4)?)?.try_into().ok()?,
    ))
}

/// A name from the archive: UTF-8 when the archive says so or it is valid
/// UTF-8, else Shift-JIS, which Japanese Windows archivers write.
fn decode_name(raw: &[u8], flags: u16) -> String {
    if flags & FLAG_UTF8 != 0 {
        return String::from_utf8_lossy(raw).into_owned();
    }
    match std::str::from_utf8(raw) {
        Ok(name) => name.to_owned(),
        Err(_) => encoding_rs::SHIFT_JIS.decode(raw).0.into_owned(),
    }
}

/// The entries of the ZIP archive `bytes`, read from its central directory.
///
/// # Errors
///
/// `bytes` is not a ZIP archive, is cut short, or is a ZIP64 archive.
pub fn read_zip_directory(bytes: &[u8]) -> Result<Vec<ZipEntry>, SideloadError> {
    let broken = || SideloadError::new("the ZIP archive is damaged or incomplete");
    let earliest = bytes.len().saturating_sub(EOCD_LEN + MAX_COMMENT);
    let eocd = (earliest..=bytes.len().saturating_sub(EOCD_LEN))
        .rev()
        .find(|&at| le32(bytes, at) == Some(EOCD_SIGNATURE))
        .ok_or_else(|| SideloadError::new("this is not a ZIP archive"))?;
    let count = le16(bytes, eocd + 10).ok_or_else(broken)?;
    let directory = le32(bytes, eocd + 16).ok_or_else(broken)?;
    if count == u16::MAX || directory == u32::MAX {
        return Err(SideloadError::new("ZIP64 archives are not supported"));
    }
    let mut at = usize::try_from(directory).map_err(|_| broken())?;
    let mut entries = Vec::with_capacity(usize::from(count));
    for _ in 0..count {
        if le32(bytes, at) != Some(CENTRAL_SIGNATURE) {
            return Err(broken());
        }
        let field16 = |offset: usize| le16(bytes, at + offset).ok_or_else(broken);
        let field32 = |offset: usize| le32(bytes, at + offset).ok_or_else(broken);
        let flags = field16(8)?;
        let name_len = usize::from(field16(28)?);
        let extra_len = usize::from(field16(30)?);
        let comment_len = usize::from(field16(32)?);
        let raw_name = bytes.get(at + 46..at + 46 + name_len).ok_or_else(broken)?;
        entries.push(ZipEntry {
            name: decode_name(raw_name, flags),
            flags,
            method: field16(10)?,
            compressed_size: field32(20)?,
            size: field32(24)?,
            header_offset: field32(42)?,
        });
        at += 46 + name_len + extra_len + comment_len;
    }
    Ok(entries)
}

/// The content of `entry` of the ZIP archive `bytes`.
///
/// # Errors
///
/// The entry is encrypted, uses a method other than stored or deflate, is
/// cut short, or does not inflate to its declared size.
pub fn read_zip_entry(bytes: &[u8], entry: &ZipEntry) -> Result<Vec<u8>, SideloadError> {
    let failed = |reason: &str| SideloadError::new(format!("{}: {reason}", entry.name));
    if entry.flags & FLAG_ENCRYPTED != 0 {
        return Err(failed("encrypted entries are not supported"));
    }
    let local = usize::try_from(entry.header_offset).map_err(|_| failed("bad offset"))?;
    if le32(bytes, local) != Some(LOCAL_SIGNATURE) {
        return Err(failed("bad local header"));
    }
    let name_len = usize::from(le16(bytes, local + 26).ok_or_else(|| failed("cut short"))?);
    let extra_len = usize::from(le16(bytes, local + 28).ok_or_else(|| failed("cut short"))?);
    let start = local + 30 + name_len + extra_len;
    let packed = usize::try_from(entry.compressed_size).map_err(|_| failed("bad size"))?;
    let data = bytes
        .get(
            start
                ..start
                    .checked_add(packed)
                    .ok_or_else(|| failed("bad size"))?,
        )
        .ok_or_else(|| failed("cut short"))?;
    let size = usize::try_from(entry.size).map_err(|_| failed("bad size"))?;
    let content = match entry.method {
        METHOD_STORED => data.to_vec(),
        METHOD_DEFLATED => miniz_oxide::inflate::decompress_to_vec_with_limit(data, size)
            .map_err(|_| failed("does not inflate"))?,
        _ => return Err(failed("unsupported compression method")),
    };
    if content.len() != size {
        return Err(failed("size differs from the directory's"));
    }
    Ok(content)
}

/// The game in the ZIP archive `bytes`.
///
/// # Errors
///
/// The archive cannot be read ([`read_zip_directory`]), or an entry the game
/// needs cannot ([`read_zip_entry`]).
pub fn load_zip(bytes: &[u8]) -> Result<Sideloaded, SideloadError> {
    let entries = read_zip_directory(bytes)?;
    ingest(
        entries.iter().map(|entry| (entry.name.clone(), entry)),
        |entry| read_zip_entry(bytes, entry),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use wolf_host::GameFiles;

    /// A ZIP archive of `(name bytes, content, deflated)` entries.
    #[allow(clippy::cast_possible_truncation)]
    fn zip(entries: &[(&[u8], &[u8], bool)]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut central = Vec::new();
        for (name, content, deflated) in entries {
            let packed = if *deflated {
                miniz_oxide::deflate::compress_to_vec(content, 6)
            } else {
                content.to_vec()
            };
            let method: u16 = if *deflated { 8 } else { 0 };
            let offset = out.len() as u32;
            out.extend_from_slice(&LOCAL_SIGNATURE.to_le_bytes());
            out.extend_from_slice(&[20, 0, 0, 0]);
            out.extend_from_slice(&method.to_le_bytes());
            out.extend_from_slice(&[0; 8]);
            out.extend_from_slice(&(packed.len() as u32).to_le_bytes());
            out.extend_from_slice(&(content.len() as u32).to_le_bytes());
            out.extend_from_slice(&(name.len() as u16).to_le_bytes());
            out.extend_from_slice(&[0, 0]);
            out.extend_from_slice(name);
            out.extend_from_slice(&packed);

            central.extend_from_slice(&CENTRAL_SIGNATURE.to_le_bytes());
            central.extend_from_slice(&[20, 0, 20, 0, 0, 0]);
            central.extend_from_slice(&method.to_le_bytes());
            central.extend_from_slice(&[0; 8]);
            central.extend_from_slice(&(packed.len() as u32).to_le_bytes());
            central.extend_from_slice(&(content.len() as u32).to_le_bytes());
            central.extend_from_slice(&(name.len() as u16).to_le_bytes());
            central.extend_from_slice(&[0; 12]);
            central.extend_from_slice(&offset.to_le_bytes());
            central.extend_from_slice(name);
        }
        let directory = out.len() as u32;
        out.extend_from_slice(&central);
        out.extend_from_slice(&EOCD_SIGNATURE.to_le_bytes());
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(central.len() as u32).to_le_bytes());
        out.extend_from_slice(&directory.to_le_bytes());
        out.extend_from_slice(&[0, 0]);
        out
    }

    fn deflated<'a>(files: &[(&'a str, &'a [u8])]) -> Vec<u8> {
        let entries: Vec<(&[u8], &[u8], bool)> = files
            .iter()
            .map(|(name, content)| (name.as_bytes(), *content, true))
            .collect();
        zip(&entries)
    }

    fn root_of(paths: &[&str]) -> DataRoot {
        find_data_root(paths.iter().copied())
    }

    fn files_of(sideloaded: &Sideloaded) -> Vec<String> {
        let mut names = sideloaded.files.list("");
        names.sort();
        names
    }

    #[test]
    fn the_five_topologies_find_their_data_root() {
        let cases = [
            (
                vec!["MyGame/Game.exe", "MyGame/Data/BasicData/Game.dat"],
                "MyGame/Data/",
                RootKind::Loose,
            ),
            (
                vec!["Data/BasicData/Game.dat", "Data/MapData/a.mps"],
                "Data/",
                RootKind::Loose,
            ),
            (
                vec!["BasicData/Game.dat", "MapData/a.mps"],
                "",
                RootKind::Loose,
            ),
            (
                vec!["MyGame/Game.exe", "MyGame/Data.wolf"],
                "MyGame/",
                RootKind::Archive,
            ),
            (
                vec!["Release_v1.0/Game/Data/BasicData/Game.dat"],
                "Release_v1.0/Game/Data/",
                RootKind::Loose,
            ),
        ];
        for (paths, prefix, kind) in cases {
            assert_eq!(
                root_of(&paths),
                DataRoot {
                    prefix: prefix.to_owned(),
                    kind
                },
                "{paths:?}"
            );
        }
    }

    #[test]
    fn root_discovery_ignores_case_and_partial_names() {
        assert_eq!(root_of(&["g/DATA/basicdata/GAME.DAT"]).prefix, "g/DATA/");
        assert_eq!(root_of(&["g/data.WOLF"]).prefix, "g/");
        // `MyBasicData/Game.dat` and `NotData.wolf` are other names.
        assert_eq!(root_of(&["a/MyBasicData/Game.dat"]).kind, RootKind::Unknown);
        assert_eq!(root_of(&["a/NotData.wolf"]).kind, RootKind::Unknown);
        assert_eq!(root_of(&[]).prefix, "");
    }

    #[test]
    fn the_shallowest_game_dat_and_loose_data_over_an_archive_win() {
        let paths = [
            "G/Data/AutoBackup1/BasicData/Game.dat",
            "G/Data/BasicData/Game.dat",
            "G/Data.wolf",
        ];
        assert_eq!(root_of(&paths).prefix, "G/Data/");
        assert_eq!(root_of(&paths).kind, RootKind::Loose);
        // Equal depth: the folder named Data, else the first in sorted order.
        assert_eq!(
            root_of(&["b/BasicData/Game.dat", "a/BasicData/Game.dat"]).prefix,
            "a/"
        );
        assert_eq!(
            root_of(&[
                "Editor/Data-empty/BasicData/Game.dat",
                "Editor/Data/BasicData/Game.dat",
            ])
            .prefix,
            "Editor/Data/"
        );
    }

    #[test]
    fn paths_normalize_and_non_data_entries_are_skipped() {
        assert_eq!(normalize_path(r"a\b/c.png").as_deref(), Some("a/b/c.png"));
        assert_eq!(normalize_path("./a.png").as_deref(), Some("a.png"));
        assert_eq!(normalize_path("/a.png").as_deref(), Some("a.png"));
        for skipped in ["", "dir/", "../a.png", "a/../b.png", "__MACOSX/a/._b.png"] {
            assert_eq!(normalize_path(skipped), None, "{skipped:?}");
        }
    }

    #[test]
    fn a_nested_archive_is_stripped_to_its_data_folder() {
        let bytes = deflated(&[
            ("Release/readme.txt", b"hi"),
            ("Release/Game/Game.exe", b"MZ junk"),
            ("Release/Game/Data/BasicData/Game.dat", &[1, 2, 3]),
            ("Release/Game/Data/MapData/Map001.mps", &[4]),
            ("Release/Game/Data/Fonts.ttf", b"in-data"),
            ("Release/Game/Beside.TTF", b"beside"),
            ("Release/Game/notes.txt", b"not data"),
            ("Release/Other.otf", b"elsewhere"),
            ("Release/Game/Data/", b""),
        ]);
        let loaded = load_zip(&bytes).unwrap();
        assert_eq!(
            files_of(&loaded),
            ["BasicData", "Fonts.ttf", "MapData"].map(String::from)
        );
        assert_eq!(loaded.files.read("BasicData/Game.dat"), Some(vec![1, 2, 3]));
        assert_eq!(loaded.files.read("MapData/Map001.mps"), Some(vec![4]));
        // Only the font beside the Data folder is collected; the one in it is
        // already a file of the folder.
        assert_eq!(loaded.fonts, vec![b"beside".to_vec()]);
        assert_eq!(loaded.icon, None);
    }

    #[test]
    fn stored_and_deflated_entries_read_alike() {
        let content: Vec<u8> = (0..=255u8).cycle().take(5000).collect();
        let bytes = zip(&[
            (b"BasicData/Game.dat", &content, true),
            (b"MapData/stored.mps", &content, false),
        ]);
        let loaded = load_zip(&bytes).unwrap();
        assert_eq!(
            loaded.files.read("BasicData/Game.dat"),
            Some(content.clone())
        );
        assert_eq!(loaded.files.read("MapData/stored.mps"), Some(content));
        assert_eq!(loaded.files.len(), 2);
    }

    #[test]
    fn archive_roots_keep_the_wolf_files_for_mounting() {
        let bytes = deflated(&[
            ("Game/Game.exe", b"MZ"),
            ("Game/Data.wolf", b"wolf"),
            ("Game/SE.wolf", b"se"),
            ("Game/Extra/other.bin", b"x"),
        ]);
        let loaded = load_zip(&bytes).unwrap();
        assert_eq!(
            files_of(&loaded),
            ["Data.wolf", "Extra", "SE.wolf"].map(String::from)
        );
    }

    #[test]
    fn a_container_with_no_game_is_taken_whole() {
        let loaded = load_zip(&deflated(&[("a.txt", b"1"), ("dir/b.txt", b"2")])).unwrap();
        assert_eq!(files_of(&loaded), ["a.txt", "dir"].map(String::from));
    }

    #[test]
    fn shift_jis_and_utf8_names_decode() {
        // 画像/a.png in Shift-JIS without the UTF-8 flag, and in UTF-8.
        let sjis = encoding_rs::SHIFT_JIS
            .encode("BasicData/Game.dat")
            .0
            .into_owned();
        let (picture, _, _) = encoding_rs::SHIFT_JIS.encode("Graphic/画像.png");
        let bytes = zip(&[
            (&sjis, b"dat", true),
            (&picture, b"sjis", true),
            ("Graphic/絵.png".as_bytes(), b"utf8", true),
        ]);
        let loaded = load_zip(&bytes).unwrap();
        assert_eq!(
            loaded.files.read("Graphic/画像.png"),
            Some(b"sjis".to_vec())
        );
        assert_eq!(loaded.files.read("Graphic/絵.png"), Some(b"utf8".to_vec()));
    }

    #[test]
    fn icon_png_beside_the_data_folder_beats_the_executable() {
        let bytes = deflated(&[
            ("G/Game.exe", b"MZ not a real image"),
            ("G/icon.png", b"\x89PNG icon"),
            ("G/Data/BasicData/Game.dat", b"dat"),
            ("G/Data/icon.png", b"\x89PNG inner"),
        ]);
        let loaded = load_zip(&bytes).unwrap();
        assert_eq!(loaded.icon, Some(b"\x89PNG icon".to_vec()));
        // The Data folder's own icon.png stays a file of the folder.
        assert_eq!(
            loaded.files.read("icon.png"),
            Some(b"\x89PNG inner".to_vec())
        );
        // Without the outer one the inner is the game's.
        let bytes = deflated(&[
            ("G/Data/BasicData/Game.dat", b"dat"),
            ("G/Data/icon.png", b"\x89PNG inner"),
        ]);
        assert_eq!(
            load_zip(&bytes).unwrap().icon,
            Some(b"\x89PNG inner".to_vec())
        );
    }

    #[test]
    fn executables_are_never_data_files() {
        let bytes = deflated(&[
            ("Data/BasicData/Game.dat", b"dat"),
            ("Data/Tool.exe", b"MZ"),
        ]);
        let loaded = load_zip(&bytes).unwrap();
        assert_eq!(files_of(&loaded), ["BasicData"].map(String::from));
    }

    /// The Sample Game's `Game.exe` holds an icon (`.targets`, not checked in).
    #[test]
    fn the_icon_of_a_real_game_exe_is_harvested() {
        let root =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.targets/wolf_game");
        let (Ok(exe), Ok(dat)) = (
            std::fs::read(root.join("Game.exe")),
            std::fs::read(root.join("Data/BasicData/Game.dat")),
        ) else {
            eprintln!("skipped: {} not found", root.display());
            return;
        };
        let bytes = zip(&[
            (b"Sample/Game.exe", &exe, true),
            (b"Sample/Data/BasicData/Game.dat", &dat, true),
        ]);
        let loaded = load_zip(&bytes).unwrap();
        let ico = loaded.icon.expect("an icon");
        assert_eq!(&ico[..6], &[0, 0, 1, 0, 1, 0]);
        let files = wolf_host::open_memory_files(loaded.files);
        assert_eq!(files.read("BasicData/Game.dat"), Some(dat));
        assert!(wolf_host::game_title(files.as_ref()).is_some());
    }

    /// The Sample Game's `Data` folder (`.targets`, not checked in).
    fn sample_game_files() -> Option<Vec<(String, Vec<u8>)>> {
        let data =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.targets/wolf_game/Data");
        let Ok(dir) = std::fs::read_dir(data.join("BasicData")) else {
            eprintln!("skipped: {} not found", data.display());
            return None;
        };
        Some(
            dir.flatten()
                .filter_map(|entry| {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    Some((
                        format!("Sample/Data/BasicData/{name}"),
                        std::fs::read(entry.path()).ok()?,
                    ))
                })
                .collect(),
        )
    }

    #[test]
    fn a_dropped_zip_boots_the_web_game_with_its_title() {
        let Some(files) = sample_game_files() else {
            return;
        };
        let entries: Vec<(&[u8], &[u8], bool)> = files
            .iter()
            .map(|(name, bytes)| (name.as_bytes(), bytes.as_slice(), true))
            .collect();
        let mut game = crate::WebGame::new();
        assert_eq!(game.title(), None);
        let count = game.take_zip(&zip(&entries)).unwrap();
        assert_eq!(count as usize, files.len());
        assert_eq!(game.file_count(), files.len());
        assert!(game.title().is_some_and(|title| !title.is_empty()));
        // A game dropped replaces the files added one by one.
        game.add_file("Late.bin", vec![1]);
        assert_eq!(game.file_count(), files.len());
        let served = game.game_files().expect("files");
        assert!(served.read("BasicData/Game.dat").is_some());
        assert!(served.read("Late.bin").is_none());
    }

    #[test]
    fn a_dropped_folder_is_the_same_game_as_its_zip() {
        let Some(files) = sample_game_files() else {
            return;
        };
        let (paths, payloads): (Vec<String>, Vec<Vec<u8>>) = files.into_iter().unzip();
        let mut game = crate::WebGame::new();
        let count = game.take_entries(paths, payloads).unwrap();
        assert!(count > 0);
        assert!(game.title().is_some());
        // A game with no Game.dat has no title.
        let mut other = crate::WebGame::new();
        other
            .take_entries(vec!["x/readme.txt".to_owned()], vec![vec![1]])
            .unwrap();
        assert_eq!(other.title(), None);
        assert_eq!(other.file_count(), 1);
    }

    #[test]
    fn dropped_entries_must_pair_up() {
        let mut game = crate::WebGame::new();
        let error = game
            .take_entries(vec!["a".to_owned(), "b".to_owned()], vec![vec![1]])
            .unwrap_err();
        assert_eq!(error.to_string(), "2 paths for 1 files");
        assert!(game.take_entries(Vec::new(), Vec::new()).is_err());
        assert!(game.take_zip(b"nope").is_err());
        assert_eq!(game.title(), None);
        assert_eq!(game.icon(), None);
    }

    #[test]
    fn broken_archives_are_errors_not_panics() {
        assert!(load_zip(b"").is_err());
        assert!(load_zip(b"not a zip at all").is_err());
        let bytes = deflated(&[
            ("BasicData/Game.dat", b"0123456789".repeat(50).as_slice()),
            ("MapData/a.mps", b"abc"),
        ]);
        assert!(load_zip(&bytes).is_ok());
        for len in 0..bytes.len() {
            assert!(load_zip(&bytes[..len]).is_err(), "cut at {len}");
        }
        // A directory pointing outside the file.
        let mut wild = bytes.clone();
        let eocd = wild.len() - EOCD_LEN;
        wild[eocd + 16..eocd + 20].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(load_zip(&wild).is_err());
    }

    #[test]
    fn unsupported_entries_are_named_in_the_error() {
        let mut bytes = zip(&[(b"BasicData/Game.dat", b"dat", false)]);
        // Encrypted: bit 0 of the central directory's flags.
        let central = bytes
            .windows(4)
            .position(|window| window == CENTRAL_SIGNATURE.to_le_bytes())
            .unwrap();
        bytes[central + 8] |= 1;
        let error = load_zip(&bytes).unwrap_err();
        assert!(
            error.to_string().starts_with("BasicData/Game.dat:"),
            "{error}"
        );
        // An unknown method (bzip2).
        let mut bytes = zip(&[(b"BasicData/Game.dat", b"dat", false)]);
        bytes[central + 10] = 12;
        assert!(load_zip(&bytes).unwrap_err().to_string().contains("method"));
    }

    #[test]
    fn a_size_that_lies_is_an_error() {
        let mut bytes = deflated(&[("BasicData/Game.dat", b"0123456789".repeat(10).as_slice())]);
        let central = bytes
            .windows(4)
            .position(|window| window == CENTRAL_SIGNATURE.to_le_bytes())
            .unwrap();
        bytes[central + 24..central + 28].copy_from_slice(&5u32.to_le_bytes());
        assert!(load_zip(&bytes).is_err());
    }

    #[test]
    fn only_what_the_game_uses_of_a_folder_is_needed() {
        let paths: Vec<String> = [
            "Dist/Editor.exe",                   // 0: not the game's
            "Dist/Game/Game.exe",                // 1: may hold the icon
            "Dist/Game/Other.exe",               // 2: may hold it too
            "Dist/Game/Font.ttf",                // 3: beside the Data folder
            "Dist/Game/Extras/big.bin",          // 4: not data
            "Dist/Game/Data/BasicData/Game.dat", // 5
            "Dist/Game/Data/Extra/tool.exe",     // 6: an executable below
            "Dist/Game/Data/MapData/a.mps",      // 7
            "Dist/Game/icon.png",                // 8
            "__MACOSX/x",                        // 9
            "Dist/Game/Data/",                   // 10: a folder
        ]
        .map(String::from)
        .to_vec();
        assert_eq!(needed_entries(&paths), vec![1, 2, 3, 5, 7, 8]);
        // Without a game nothing is worth reading.
        let none: Vec<String> = ["a/b.txt", "a/Game.exe"].map(String::from).to_vec();
        assert_eq!(needed_entries(&none), Vec::<usize>::new());
        assert_eq!(needed_entries(&[]), Vec::<usize>::new());
    }

    #[test]
    fn folder_entries_go_through_the_same_discovery() {
        let items = vec![
            ("Game/Data/BasicData/Game.dat".to_owned(), vec![1u8]),
            (r"Game\Data\MapData\a.mps".to_owned(), vec![2]),
            ("Game/Game.exe".to_owned(), vec![3]),
            ("Game/icon.png".to_owned(), vec![4]),
        ];
        let loaded = ingest(items, Ok).unwrap();
        assert_eq!(
            files_of(&loaded),
            ["BasicData", "MapData"].map(String::from)
        );
        assert_eq!(loaded.icon, Some(vec![4]));
        assert!(ingest(Vec::<(String, Vec<u8>)>::new(), Ok).is_err());
    }
}
