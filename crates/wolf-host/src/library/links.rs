//! Games used where they are: the player's own folders and archives the library lists without
//! copying them. All the library keeps is a short list of where each is, so that removing one
//! only takes its line out of the list. Nothing of the player's is ever deleted, moved or changed
//! from here.

use std::path::{Path, PathBuf};
use wolf_text::tr;

use crate::sideload::{ArchiveKind, GameDescriptor, ZipIcons};

/// What the card of a game that cannot be found says in place of its engine version.
pub fn not_found_label() -> &'static str {
    tr::messages_not_found()
}

/// One game used where it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkedGame {
    /// The name its settings, details and launch time are kept under.
    pub slug: String,
    /// The title it had when added, shown while it cannot be found.
    pub title: String,
    /// The game folder or archive, in the player's own place.
    pub path: PathBuf,
}

impl LinkedGame {
    /// The card of this game as it is now: what the folder holds, or a card that says it cannot
    /// be found (moved, renamed, or on a drive that is not plugged in).
    pub(crate) fn describe(
        &self,
        names: crate::ArchiveNames<'_>,
        icons: Option<&ZipIcons>,
    ) -> GameDescriptor {
        let found = describe_keeping(&self.path, names, icons);
        let mut game = found.unwrap_or_else(|| self.missing_card());
        game.slug.clone_from(&self.slug);
        // An archive of the player's is played as it is: nothing is unpacked into the library.
        game.is_installable = false;
        game
    }

    fn missing_card(&self) -> GameDescriptor {
        GameDescriptor {
            title: self.title.clone(),
            slug: self.slug.clone(),
            icon: None,
            source_path: self.path.clone(),
            is_archive: false,
            engine_version: not_found_label().to_owned(),
            game_version: None,
            is_installable: false,
            is_favorite: false,
            is_new: false,
            last_played: None,
        }
    }
}

/// The game at `path`: a folder, a `.zip`, `.7z` or `.rar`. `None` when there is none there.
pub fn describe_source(path: &Path, names: crate::ArchiveNames<'_>) -> Option<GameDescriptor> {
    describe_keeping(path, names, None)
}

/// [`describe_source`] with the record of the pictures of zipped games.
fn describe_keeping(
    path: &Path,
    names: crate::ArchiveNames<'_>,
    icons: Option<&ZipIcons>,
) -> Option<GameDescriptor> {
    if path.is_dir() {
        return GameDescriptor::from_dir_reading(path, names);
    }
    if !path.is_file() {
        return None;
    }
    match ArchiveKind::from_name(&path.to_string_lossy())? {
        ArchiveKind::Zip => GameDescriptor::from_zip_keeping(path, names, icons),
        _ => GameDescriptor::from_unextracted_archive(path),
    }
}

/// The list of the games used where they are, kept in one file of the library's own folder:
/// a line a game, `slug TAB title TAB path`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkedGames {
    file: PathBuf,
}

impl LinkedGames {
    /// The list kept in `file` (made when a game is first added).
    pub fn new(file: PathBuf) -> Self {
        Self { file }
    }

    /// The games of the list; a line that does not parse is left out.
    pub fn list(&self) -> Vec<LinkedGame> {
        std::fs::read_to_string(&self.file)
            .unwrap_or_default()
            .lines()
            .filter_map(|line| {
                let mut parts = line.splitn(3, '\t');
                let (slug, title, path) = (parts.next()?, parts.next()?, parts.next()?);
                (!slug.is_empty() && !path.is_empty()).then(|| LinkedGame {
                    slug: slug.to_owned(),
                    title: title.to_owned(),
                    path: PathBuf::from(path),
                })
            })
            .collect()
    }

    /// Adds `game` to the list.
    ///
    /// # Errors
    ///
    /// A message for the player: the path cannot be written down, or the list cannot be saved.
    pub fn add(&self, game: LinkedGame) -> Result<(), String> {
        let Some(path) = game.path.to_str().filter(|path| is_one_field(path)) else {
            return Err(tr::messages_the_path_of_this_game().to_owned());
        };
        let title: String = game
            .title
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect();
        let line = format!("{}\t{title}\t{path}", game.slug);
        let mut lines = self.lines();
        lines.push(line);
        self.write(&lines)
    }

    /// Takes the game at `path` out of the list, and nothing else: whether it was in it.
    ///
    /// # Errors
    ///
    /// A message for the player: the list cannot be saved.
    pub fn forget(&self, path: &Path) -> Result<bool, String> {
        let wanted = path.to_string_lossy();
        let mut lines = self.lines();
        let before = lines.len();
        lines.retain(|line| line.splitn(3, '\t').nth(2) != Some(&*wanted));
        if lines.len() == before {
            return Ok(false);
        }
        self.write(&lines).map(|()| true)
    }

    fn lines(&self) -> Vec<String> {
        std::fs::read_to_string(&self.file)
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    /// Replaces the file in one rename, so that a crash leaves the old list.
    fn write(&self, lines: &[String]) -> Result<(), String> {
        let text: String = lines.iter().map(|line| format!("{line}\n")).collect();
        let temporary = self.file.with_extension("tmp");
        self.file
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&temporary, text))
            .and_then(|()| std::fs::rename(&temporary, &self.file))
            .map_err(tr::messages_list_not_saved)
    }
}

fn is_one_field(text: &str) -> bool {
    !text.contains(['\t', '\n', '\r'])
}
