//! The list of games as it was last shown, kept in one file so that the library appears at once,
//! however many games it holds, and the check that lists the games again away from the app's
//! thread. A list that cannot be read, or was made for other games folders, is no list: the
//! library is then listed the ordinary way.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError};

use super::{DiskLibrary, GameLibrary, Sources, tell_games_apart};
use crate::game_metadata::{GameMetadata, MetadataStore};
use crate::sideload::GameDescriptor;

/// The file of the list, in the folder of the library's state.
pub(super) const FILE: &str = "library_list.bin";

/// The start of the file; another one is another layout, and no list.
const MAGIC: &[u8] = b"EasyWolfLibrary1";

/// What a card says of the saves and patches of its game.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CardCounts {
    /// How many saves the game has.
    pub saves: u32,
    /// How many of its patches are on.
    pub patches: u32,
}

/// A list of games with what each card counts, `counts[i]` for `games[i]`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Shelved {
    /// The games, in the order the library lists them.
    pub games: Vec<GameDescriptor>,
    /// What the card of each game counts.
    pub counts: Vec<CardCounts>,
}

/// What a check read, to be given to [`super::GameLibrary::finish_check`].
pub struct Checked {
    /// The games as their folders describe them.
    games: Vec<GameDescriptor>,
    /// What was read of what the app keeps of each, under the name it was expected to get.
    kept: Vec<Kept>,
}

/// The player's details of one game and what its card counts.
struct Kept {
    slug: String,
    details: GameMetadata,
    counts: CardCounts,
}

impl std::fmt::Debug for Checked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Checked")
            .field("games", &self.games.len())
            .finish_non_exhaustive()
    }
}

/// A check of the library running on a worker thread.
#[derive(Debug)]
pub struct CheckJob {
    receiver: Receiver<Checked>,
}

/// Where a [`CheckJob`] stands.
#[derive(Debug)]
pub enum CheckState {
    /// Still reading.
    Running,
    /// Done.
    Done(Checked),
    /// The worker stopped without a result.
    Lost,
}

impl CheckJob {
    /// The job that answers on `receiver`.
    pub fn new(receiver: Receiver<Checked>) -> Self {
        Self { receiver }
    }

    /// Where the job stands now; never waits.
    pub fn poll(&self) -> CheckState {
        match self.receiver.try_recv() {
            Ok(checked) => CheckState::Done(checked),
            Err(TryRecvError::Empty) => CheckState::Running,
            Err(TryRecvError::Disconnected) => CheckState::Lost,
        }
    }
}

fn checksum(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

fn put_bytes(out: &mut Vec<u8>, bytes: &[u8]) -> Option<()> {
    out.extend_from_slice(&u32::try_from(bytes.len()).ok()?.to_le_bytes());
    out.extend_from_slice(bytes);
    Some(())
}

fn put_optional(out: &mut Vec<u8>, bytes: Option<&[u8]>) -> Option<()> {
    out.push(u8::from(bytes.is_some()));
    bytes.map_or(Some(()), |bytes| put_bytes(out, bytes))
}

/// The file's bytes for `list`, made for the games folders `roots`; `None` for a list that cannot
/// be kept (a path that is not Unicode).
pub(super) fn encode(roots: &[PathBuf], list: &Shelved) -> Option<Vec<u8>> {
    let mut out = MAGIC.to_vec();
    out.extend_from_slice(&u32::try_from(roots.len()).ok()?.to_le_bytes());
    for root in roots {
        put_bytes(&mut out, root.to_str()?.as_bytes())?;
    }
    out.extend_from_slice(&u32::try_from(list.games.len()).ok()?.to_le_bytes());
    for (game, counts) in list.games.iter().zip(&list.counts) {
        put_bytes(&mut out, game.source_path.to_str()?.as_bytes())?;
        for text in [&game.title, &game.slug, &game.engine_version] {
            put_bytes(&mut out, text.as_bytes())?;
        }
        put_optional(&mut out, game.game_version.as_deref().map(str::as_bytes))?;
        out.push(u8::from(game.is_archive));
        out.push(u8::from(game.is_installable));
        put_optional(&mut out, game.icon.as_deref())?;
        out.extend_from_slice(&counts.saves.to_le_bytes());
        out.extend_from_slice(&counts.patches.to_le_bytes());
    }
    let sum = checksum(&out);
    out.extend_from_slice(&sum.to_le_bytes());
    Some(out)
}

/// A reader over the bytes of the file that gives `None` instead of running past them.
struct Cursor<'a>(&'a [u8]);

impl<'a> Cursor<'a> {
    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        let (head, rest) = self.0.split_at_checked(len)?;
        self.0 = rest;
        Some(head)
    }

    fn number(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }

    fn flag(&mut self) -> Option<bool> {
        match self.take(1)? {
            [0] => Some(false),
            [1] => Some(true),
            _ => None,
        }
    }

    fn bytes(&mut self) -> Option<&'a [u8]> {
        let len = usize::try_from(self.number()?).ok()?;
        self.take(len)
    }

    fn text(&mut self) -> Option<String> {
        String::from_utf8(self.bytes()?.to_vec()).ok()
    }
}

/// The list in `bytes`, if it is whole and was made for the games folders `roots`.
pub(super) fn decode(roots: &[PathBuf], bytes: &[u8]) -> Option<Shelved> {
    let (body, sum) = bytes.split_at_checked(bytes.len().checked_sub(8)?)?;
    if checksum(body) != u64::from_le_bytes(sum.try_into().ok()?) {
        return None;
    }
    let mut from = Cursor(body);
    if from.take(MAGIC.len())? != MAGIC {
        return None;
    }
    let count = from.number()?;
    let made_for: Vec<String> = (0..count).map(|_| from.text()).collect::<Option<_>>()?;
    if !made_for
        .iter()
        .map(Path::new)
        .eq(roots.iter().map(PathBuf::as_path))
    {
        return None;
    }
    let mut list = Shelved::default();
    for _ in 0..from.number()? {
        let source_path = PathBuf::from(from.text()?);
        let (title, slug, engine_version) = (from.text()?, from.text()?, from.text()?);
        let game_version = if from.flag()? {
            Some(from.text()?)
        } else {
            None
        };
        let (is_archive, is_installable) = (from.flag()?, from.flag()?);
        let icon = if from.flag()? {
            Some(from.bytes()?.to_vec())
        } else {
            None
        };
        list.counts.push(CardCounts {
            saves: from.number()?,
            patches: from.number()?,
        });
        list.games.push(GameDescriptor {
            title,
            slug,
            icon,
            source_path,
            is_archive,
            engine_version,
            game_version,
            is_installable,
            is_favorite: false,
            is_new: false,
            last_played: None,
        });
    }
    from.0.is_empty().then_some(list)
}

/// Takes out of `list` each game that is not there any more: one directly in one of `dirs` whose
/// name its folder no longer lists (one listing per folder, however many games), and one from
/// elsewhere that `elsewhere` does not know.
pub(super) fn drop_gone(list: &mut Shelved, dirs: &[PathBuf], elsewhere: impl Fn(&Path) -> bool) {
    let present: Vec<(&Path, HashSet<std::ffi::OsString>)> = dirs
        .iter()
        .map(|dir| {
            let names = std::fs::read_dir(dir)
                .into_iter()
                .flatten()
                .flatten()
                .map(|entry| entry.file_name())
                .collect();
            (dir.as_path(), names)
        })
        .collect();
    let keep: Vec<bool> = list
        .games
        .iter()
        .map(|game| {
            let path = game.source_path.as_path();
            let held = present.iter().find(|(dir, _)| path.parent() == Some(*dir));
            match (held, path.file_name()) {
                (Some((_, names)), Some(name)) => names.contains(name),
                _ => elsewhere(path),
            }
        })
        .collect();
    let mut at = keep.iter();
    list.games.retain(|_| at.next() == Some(&true));
    let mut at = keep.iter();
    list.counts.retain(|_| at.next() == Some(&true));
}

/// What reads the details and counts of a game.
struct Reader {
    details: Option<MetadataStore>,
    saves: Option<crate::saves::SaveStore>,
    patches: Option<crate::PatchStore>,
}

impl Reader {
    fn read(&self, game: &GameDescriptor) -> Kept {
        let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
        Kept {
            slug: game.slug.clone(),
            details: self
                .details
                .as_ref()
                .filter(|_| !game.is_installable)
                .map(|store| store.load(&game.slug))
                .unwrap_or_default(),
            counts: CardCounts {
                saves: self
                    .saves
                    .as_ref()
                    .map_or(0, |saves| count(saves.summary(&game.slug).files)),
                patches: self
                    .patches
                    .as_ref()
                    .map_or(0, |store| count(store.enabled_count(&game.slug))),
            },
        }
    }
}

impl DiskLibrary {
    /// The file of the remembered list, and the games folders it is made for.
    fn list_file(&self, sources: &Sources) -> Option<(PathBuf, Vec<PathBuf>)> {
        let file = self.paths.as_ref()?.state_dir.join(FILE);
        let mut roots = sources.dirs.clone();
        roots.extend(sources.legacy.clone());
        Some((file, roots))
    }

    fn reader(&self) -> Reader {
        Reader {
            details: self.metadata_store(),
            saves: self.saves(),
            patches: self.patches.clone(),
        }
    }

    pub(super) fn remembered_list(&mut self) -> Option<Shelved> {
        let sources = self.sources();
        let (file, roots) = self.list_file(&sources)?;
        let mut list = decode(&roots, &std::fs::read(file).ok()?)?;
        self.update_list(&mut list);
        Some(list)
    }

    pub(super) fn remember_list(&mut self, list: &Shelved) {
        let Some((file, roots)) = self.list_file(&self.sources()) else {
            return;
        };
        let Some(bytes) = encode(&roots, list) else {
            return;
        };
        if std::fs::read(&file).is_ok_and(|kept| kept == bytes) {
            return;
        }
        if let Err(error) = crate::settings::write_atomically(&file, &bytes) {
            log::warn!("The list of games could not be kept: {error}");
        }
    }

    pub(super) fn update_list(&mut self, list: &mut Shelved) {
        let sources = self.sources();
        drop_gone(list, &sources.dirs, |path| {
            let listed = sources.legacy.as_deref() == Some(path)
                || sources.links.iter().any(|link| link.path == path);
            listed && path.exists()
        });
        if let Some(state) = self.state() {
            state.apply(&mut list.games);
        }
    }

    pub(super) fn start_check(&mut self) -> Option<CheckJob> {
        let sources = self.sources();
        let seed = self.registry.seed();
        let identities = self.identities();
        let reader = self.reader();
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("library-check".to_owned())
            .spawn(move || {
                let registry = seed.registry();
                let games = sources.read(crate::ArchiveNames::of(&registry));
                let mut named = games.clone();
                if let Some(identities) = &identities {
                    tell_games_apart(identities, &mut named, &sources.links, false);
                }
                let kept = named.iter().map(|game| reader.read(game)).collect();
                // The library that asked may be gone.
                let _ = sender.send(Checked { games, kept });
            })
            .inspect_err(|error| log::warn!("The games cannot be checked apart: {error}"))
            .ok()?;
        Some(CheckJob::new(receiver))
    }

    pub(super) fn finish_list(&mut self, checked: Checked) -> Shelved {
        let Checked { mut games, kept } = checked;
        if let Some(identities) = self.identities() {
            tell_games_apart(&identities, &mut games, &self.sources().links, true);
        }
        let reader = self.reader();
        let mut counts = Vec::with_capacity(games.len());
        for (game, mut kept) in games.iter_mut().zip(kept) {
            // Named otherwise than expected: its files are read under the name it has.
            if kept.slug != game.slug {
                kept = reader.read(game);
            }
            if !game.is_installable {
                kept.details.apply(game);
            }
            counts.push(kept.counts);
        }
        if let Some(state) = self.state() {
            state.apply(&mut games);
        }
        Shelved { games, counts }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn game(path: &str, icon: Option<Vec<u8>>) -> GameDescriptor {
        GameDescriptor {
            title: "A Title".to_owned(),
            slug: "a".to_owned(),
            icon,
            source_path: PathBuf::from(path),
            is_archive: false,
            engine_version: "WOLF RPG".to_owned(),
            game_version: Some("v1.0".to_owned()),
            is_installable: false,
            is_favorite: false,
            is_new: false,
            last_played: None,
        }
    }

    fn list() -> Shelved {
        Shelved {
            games: vec![game("/g/a", Some(vec![1, 2, 3])), game("/g/b", None)],
            counts: vec![
                CardCounts {
                    saves: 2,
                    patches: 1,
                },
                CardCounts::default(),
            ],
        }
    }

    #[test]
    fn a_list_comes_back_as_it_was() {
        let roots = [PathBuf::from("/g")];
        let bytes = encode(&roots, &list()).unwrap();
        assert_eq!(decode(&roots, &bytes), Some(list()));
    }

    #[test]
    fn a_damaged_list_or_one_of_other_folders_is_no_list() {
        let roots = [PathBuf::from("/g")];
        let bytes = encode(&roots, &list()).unwrap();
        assert_eq!(decode(&[PathBuf::from("/other")], &bytes), None);
        assert_eq!(decode(&[], &bytes), None);
        for len in 0..bytes.len() {
            assert_eq!(decode(&roots, &bytes[..len]), None, "cut at {len}");
        }
        for at in 0..bytes.len() {
            let mut damaged = bytes.clone();
            damaged[at] ^= 0x40;
            assert_eq!(decode(&roots, &damaged), None, "changed at {at}");
        }
    }
}
