//! The descriptor of an imported game: its title, slug and version deduced from the
//! file names and `Game.dat`, and the engine era detection.

use super::*;

/// A game found on a device, described without loading it: what a library
/// lists as a card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameDescriptor {
    /// The title in `BasicData/Game.dat`, else the name of the source
    /// (a game packed in `Data.wolf` keeps its title inside the archive,
    /// which a listing does not open).
    pub title: String,
    /// A file-system-safe name for the game's saves: `fixture-game` for a source
    /// named `Fixture Game`. From the source's name, which stays put when a
    /// new version changes the title; from the title when that has no
    /// letters or digits of the Latin script, else `game`.
    pub slug: String,
    /// The icon as an encoded image of any size: the game's `icon.png`, else
    /// the `.ico` stream inside its `Game.exe`.
    pub icon: Option<Vec<u8>>,
    /// The folder or `.zip` file the game was found as.
    pub source_path: PathBuf,
    /// Whether the game is packed in a `.zip` archive.
    pub is_archive: bool,
    /// The editor generation that made the game, as a label (`WOLF RPG v3.31`);
    /// `WOLF RPG` when it cannot be told ([`detect_engine_version`]).
    pub engine_version: String,
    /// The author's release of the game (`v1.05`), as the player set it in the details sheet
    /// ([`crate::game_metadata::GameMetadata::version`]); `None` until then. Never the engine
    /// version, which the user cannot change.
    pub game_version: Option<String>,
    /// Whether the source is a `.7z` or `.rar` archive not yet unpacked: a card
    /// the player installs (unpacks into the library) before playing it.
    pub is_installable: bool,
    /// Whether the player starred the game. The game does not know: the library sets it from the
    /// player's settings after a scan ([`crate::settings::PlayerSettings::favorites`]).
    pub is_favorite: bool,
    /// Whether the game was added by an import and has not been played since: the card shows a
    /// "New" dot. The library sets it from its state after a scan; a game found on disk is never
    /// new by itself.
    pub is_new: bool,
    /// When the game was last started, in seconds since the Unix epoch; `None` for a game never
    /// played here. Set by the library from its state after a scan.
    pub last_played: Option<u64>,
}

impl GameDescriptor {
    /// The game in the folder `path`, which holds it at the top or up to
    /// [`MAX_SEARCH_DEPTH`] folders down ([`locate_game_dir`]). `None` when it
    /// holds no WOLF game.
    pub fn from_dir(path: &Path) -> Option<Self> {
        Self::from_dir_reading(path, ArchiveNames::BUILTIN)
    }

    /// [`Self::from_dir`] where the archives `names` reads name a game too
    /// ([`locate_game_dir_reading`]).
    pub fn from_dir_reading(path: &Path, names: ArchiveNames<'_>) -> Option<Self> {
        let game = locate_game_dir_reading(path, names)?;
        let game_dat = (game.kind == RootKind::Loose)
            .then(|| read_ignoring_case(&game.data_dir, GAME_DAT))
            .flatten();
        let title = game_dat.as_deref().and_then(game_dat_title);
        let archive_head = (game.kind == RootKind::Archive)
            .then(|| {
                [DATA_ARCHIVE, BASIC_DATA_ARCHIVE]
                    .into_iter()
                    .find_map(|name| {
                        read_head_ignoring_case(&game.data_dir, name, ARCHIVE_HEAD_LEN)
                    })
            })
            .flatten();
        let icon = game
            .game_dirs
            .iter()
            .find_map(|dir| dir_icon(dir.as_path()));
        let engine = detect_engine_version(game_dat.as_deref(), archive_head.as_deref());
        Some(Self::new(path, title, icon, false, engine))
    }

    /// The game in the `.zip` archive `path`: its central directory is read,
    /// then only the entries naming the game (`BasicData/Game.dat`,
    /// `icon.png`, `Game.exe`) are inflated. `None` when the archive holds no
    /// WOLF game or cannot be read.
    pub fn from_zip(path: &Path) -> Option<Self> {
        Self::from_zip_reading(path, ArchiveNames::BUILTIN)
    }

    /// [`Self::from_zip`] where the archives `names` reads name a game too
    /// ([`find_data_root_reading`]).
    pub fn from_zip_reading(path: &Path, names: ArchiveNames<'_>) -> Option<Self> {
        let mut file = std::fs::File::open(path).ok()?;
        let entries = read_zip_directory_from(&mut file).ok()?;
        let paths: Vec<Option<String>> = entries
            .iter()
            .map(|entry| normalize_path(&entry.name))
            .collect();
        let root = find_data_root_reading(paths.iter().flatten().map(String::as_str), names);
        if root.kind == RootKind::Unknown {
            return None;
        }
        let layout = Layout::new(root);
        let mut read = |entry: Option<&ZipEntry>| read_zip_entry_from(&mut file, entry?).ok();

        let game_dat = paths.iter().zip(&entries).find_map(|(name, entry)| {
            let Some(Role::Data(relative)) = layout.role(name.as_deref()?) else {
                return None;
            };
            relative.eq_ignore_ascii_case(GAME_DAT).then_some(entry)
        });
        let game_dat = read(game_dat);
        let title = game_dat.as_deref().and_then(game_dat_title);
        let engine = detect_engine_version(game_dat.as_deref(), None);
        // In each game folder the `icon.png`, else the loose `Game.ico`, else `Game.exe`.
        let icon = (0..layout.game_dirs.len()).find_map(|dir| {
            let named = |wanted: &str| {
                paths.iter().zip(&entries).find_map(|(name, entry)| {
                    let name = name.as_deref()?;
                    (layout.game_dirs.get(dir).map(String::as_str) == Some(dir_of(name))
                        && file_name(name).eq_ignore_ascii_case(wanted))
                    .then_some(entry)
                })
            };
            read(named(ICON_PNG))
                .or_else(|| read(named(GAME_ICO)))
                .or_else(|| read(named(GAME_EXE)).and_then(|exe| extract_pe_icon(&exe)))
        });
        Some(Self::new(path, title, icon, true, engine))
    }

    pub(super) fn new(
        source: &Path,
        title: Option<String>,
        icon: Option<Vec<u8>>,
        is_archive: bool,
        engine_version: String,
    ) -> Self {
        Self {
            engine_version,
            game_version: deduce_game_version(&source_stem(source, is_archive)),
            slug: Self::slug_for(source, is_archive, title.as_deref()),
            title: title.unwrap_or_else(|| humanize_slug(&source_stem(source, is_archive))),
            icon,
            source_path: source.to_path_buf(),
            is_archive,
            is_installable: false,
            is_favorite: false,
            is_new: false,
            last_played: None,
        }
    }

    /// The card of the `.7z` or `.rar` file `path` that has not been unpacked: it
    /// cannot be read in place (its files share compressed streams), so it
    /// is titled by its name and offered for installing. `None` for any other
    /// file.
    pub fn from_unextracted_archive(path: &Path) -> Option<Self> {
        let extension = path.extension()?.to_string_lossy().to_ascii_lowercase();
        let engine_version = match extension.as_str() {
            "7z" => "Archive (.7z)",
            "rar" => "Archive (.rar)",
            _ => return None,
        };
        if !path.is_file() {
            return None;
        }
        Some(Self {
            title: humanize_slug(&source_stem(path, true)),
            slug: Self::slug_for(path, true, None),
            icon: None,
            source_path: path.to_path_buf(),
            is_archive: true,
            engine_version: engine_version.to_owned(),
            game_version: deduce_game_version(&source_stem(path, true)),
            is_installable: true,
            is_favorite: false,
            is_new: false,
            last_played: None,
        })
    }

    /// The slug of the game at `source` (a `.zip` file when `is_archive`) with
    /// the given `title`, as [`GameDescriptor::slug`] names it.
    pub fn slug_for(source: &Path, is_archive: bool, title: Option<&str>) -> String {
        let stem = source_stem(source, is_archive);
        [Some(stem.as_str()), title]
            .into_iter()
            .flatten()
            .map(slugify)
            .find(|slug| !slug.is_empty())
            .unwrap_or_else(|| "game".to_owned())
    }
}

/// The name of `source` without a `.zip` extension.
pub(super) fn source_stem(source: &Path, is_archive: bool) -> String {
    if is_archive {
        source.file_stem()
    } else {
        source.file_name()
    }
    .map(|name| name.to_string_lossy().into_owned())
    .unwrap_or_default()
}

/// Lower-case words that stay lower-case inside a humanized title.
pub(super) const MINOR_WORDS: [&str; 12] = [
    "a", "an", "and", "at", "by", "for", "in", "of", "on", "or", "the", "to",
];

/// A readable title from a folder or file name such as
/// `brave-alchemist-colette-v1-05`: words split on `-`, `_`, `.` and spaces,
/// all-lower-case words capitalized (minor words after the first stay lower
/// case), and a version run (`v1-05`, `ver1-4-002`, `Ver.1.05`) written as
/// `(v1.05)`. Words with a capital, CJK text and names that already carry
/// brackets are kept as written. Build numbers (`002`) after the version's
/// first two parts are dropped.
pub fn humanize_slug(raw: &str) -> String {
    let raw = raw.trim();
    if raw.contains(['(', ')', '[', ']', '{', '}']) {
        return raw.to_owned();
    }
    let tokens: Vec<&str> = raw
        .split(|c: char| matches!(c, '-' | '_' | '.') || c.is_whitespace())
        .filter(|token| !token.is_empty())
        .collect();
    if tokens.is_empty() {
        return raw.to_owned();
    }
    let mut words: Vec<String> = Vec::new();
    let mut index = 0;
    while index < tokens.len() {
        if let Some((version, used)) = version_run(&tokens[index..]) {
            words.push(format!("({version})"));
            index += used;
            continue;
        }
        let word = tokens[index];
        let minor = !words.is_empty() && MINOR_WORDS.contains(&word);
        words.push(if minor {
            word.to_owned()
        } else {
            capitalize(word)
        });
        index += 1;
    }
    words.join(" ")
}

/// The author's release named in a folder or archive `stem`, as `v1.05`; `None` when the name
/// carries none. A version run (`version_run`: `v1-05`, `Ver.1.05`) is taken first; a bare
/// dotted number between separators (`Game_1.01_JP`) is taken as well. A name that already
/// carries brackets is read the same way, its brackets ignored. The player's own version in the
/// details sheet replaces this one ([`crate::game_metadata::GameMetadata::apply`]).
pub fn deduce_game_version(stem: &str) -> Option<String> {
    let tokens: Vec<&str> = stem
        .split(|c: char| {
            matches!(c, '-' | '_' | '.' | '(' | ')' | '[' | ']' | '{' | '}') || c.is_whitespace()
        })
        .filter(|token| !token.is_empty())
        .collect();
    (0..tokens.len())
        .find_map(|index| version_run(&tokens[index..]).map(|(version, _)| version))
        .or_else(|| {
            stem.split(|c: char| {
                matches!(c, '-' | '_' | '(' | ')' | '[' | ']' | '{' | '}') || c.is_whitespace()
            })
            .find_map(bare_dotted_version)
        })
}

/// `1.01` or `2.3.4` as `v1.01`: two or three dotted numbers, the first of one or two digits (so
/// a date such as `2024.11` is not a release).
pub(super) fn bare_dotted_version(token: &str) -> Option<String> {
    let parts: Vec<&str> = token.split('.').collect();
    let widths = [(1, 2), (1, 3), (1, 2)];
    let fits = (2..=3).contains(&parts.len())
        && parts.iter().zip(widths).all(|(part, (least, most))| {
            (least..=most).contains(&part.len()) && part.chars().all(|c| c.is_ascii_digit())
        });
    fits.then(|| format!("v{token}"))
}

/// Upper-cases the first letter of an all-lower-case `word`; any other word
/// is returned as written.
pub(super) fn capitalize(word: &str) -> String {
    if word.chars().any(char::is_uppercase) {
        return word.to_owned();
    }
    let mut chars = word.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// The version at the start of `tokens` as `v1.05` and how many tokens it
/// spans: `v`, `ver` or `version` joined to a number (`v1`, `ver1`) or standing
/// before one (`ver`, `1`), then the number's further parts (`05`, `85t`, ...).
pub(super) fn version_run(tokens: &[&str]) -> Option<(String, usize)> {
    let head = tokens[0].to_ascii_lowercase();
    let prefix = ["version", "ver", "v"]
        .into_iter()
        .find(|prefix| head.starts_with(prefix))?;
    let rest = &head[prefix.len()..];
    let (first, mut used) = if rest.is_empty() {
        (tokens.get(1)?.to_ascii_lowercase(), 2)
    } else {
        (rest.to_owned(), 1)
    };
    if !first.starts_with(|c: char| c.is_ascii_digit()) || !is_version_part(&first) {
        return None;
    }
    let mut parts = vec![first];
    while !parts.last().is_some_and(|part| has_suffix(part)) {
        let Some(next) = tokens.get(used).map(|token| token.to_ascii_lowercase()) else {
            break;
        };
        if !next.starts_with(|c: char| c.is_ascii_digit()) || !is_version_part(&next) {
            break;
        }
        parts.push(next);
        used += 1;
    }
    // Major and minor are always kept; later parts only while they read as a
    // patch number (`3`), not as a zero-padded or long build number (`002`).
    let keep = 2 + parts[2.min(parts.len())..]
        .iter()
        .take_while(|part| part.len() < 3 && !part.starts_with('0') && !has_suffix(part))
        .count();
    parts.truncate(keep.min(parts.len()));
    Some((format!("v{}", parts.join(".")), used))
}

/// A run of digits with an optional letters tail (`05`, `85t`).
pub(super) fn is_version_part(part: &str) -> bool {
    let digits = part.chars().take_while(char::is_ascii_digit).count();
    part[digits..].chars().all(|c| c.is_ascii_alphabetic())
}

/// Whether a version part ends in letters (`85t`), which ends the version.
pub(super) fn has_suffix(part: &str) -> bool {
    part.ends_with(|c: char| c.is_ascii_alphabetic())
}

pub(super) const GAME_EXE: &str = "Game.exe";

/// The label of a game whose engine generation cannot be told.
pub(super) const GENERIC_ENGINE: &str = "WOLF RPG";

/// How much of a `.wolf` archive tells its generation: a v8 header.
pub(super) const ARCHIVE_HEAD_LEN: usize = 64;

/// The editor generation of a game as a label (`WOLF RPG v3.31`), from the
/// bytes of its `BasicData/Game.dat` when it has one loose, else from the
/// first bytes of its `Data.wolf` / `BasicData.wolf`. `WOLF RPG` when neither
/// says.
///
/// The length of the settings in `Game.dat` is what the generations differ by
/// ([`wolf_core::save::NATIVE_MAGICS`] lists them): the lengths of the v3 era
/// are decided first, so a Shift-JIS v3 game is not taken for a v2.2x one by
/// its encoding. Of the older files the footer byte (`0xC2` v2.0x, `0xC3`
/// v2.1x) and the length agree.
pub fn detect_engine_version(game_dat: Option<&[u8]>, archive_head: Option<&[u8]>) -> String {
    game_dat
        .and_then(game_dat_era)
        .or_else(|| archive_head.and_then(wolf_parsers::probe_archive_version_label))
        .unwrap_or(GENERIC_ENGINE)
        .to_owned()
}

pub(super) fn game_dat_era(bytes: &[u8]) -> Option<&'static str> {
    let game = wolf_parsers::WolfGameDat::from_bytes(bytes).ok()?;
    let len = game.settings_bytes.len();
    Some(match len {
        0x2B.. => "WOLF RPG v3.70",
        0x29 => "WOLF RPG v3.50",
        0x23 => "WOLF RPG v3.31",
        0x20 | 0x26 => "WOLF RPG v3.00",
        _ if game.footer_byte == 0xC2 || len <= 0x14 => "WOLF RPG v2.00",
        _ if game.footer_byte == 0xC3 || len == 0x15 => "WOLF RPG v2.10",
        _ if !game.is_utf8 => "WOLF RPG v2.24",
        _ => "WOLF RPG v3.00",
    })
}

/// The title in the bytes of a `Game.dat`; `None` when they do not parse or
/// both title fields are empty.
pub(super) fn game_dat_title(bytes: &[u8]) -> Option<String> {
    let game = wolf_parsers::WolfGameDat::from_bytes(bytes).ok()?;
    crate::assets::title_from_game_dat(&game)
}

/// `name` as a file-system-safe slug: lower-case ASCII letters and digits,
/// the runs between them (and anything else) one `-`; empty when `name` has
/// none.
pub(crate) fn slugify(name: &str) -> String {
    let mut slug = String::new();
    for character in name.chars() {
        if character.is_ascii_alphanumeric() {
            slug.push(character.to_ascii_lowercase());
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    slug.truncate(slug.trim_end_matches('-').len());
    slug
}
