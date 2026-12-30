//! What a library remembers of how its games were used, apart from the games and their saves:
//! which were added by an import and not played since (the "New" dot of a card), and when each
//! was last started (the "Recent" order). Two tiny text files of the library's private folder,
//! keyed by the game's slug, so that unpacking a `.zip` in place (the slug does not change)
//! keeps both.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use crate::sideload::GameDescriptor;

/// The file listing the slugs of the games that are new, one a line.
const NEW_FILE: &str = "new_games.txt";
/// The file holding when each game was last started: `<slug>\t<seconds since the Unix epoch>`.
const PLAYED_FILE: &str = "recent_games.txt";
const DECLINED_FILE: &str = "own_saves_declined.txt";

/// The "new" marks and the launch times of a library, kept in one folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryState {
    dir: PathBuf,
}

impl LibraryState {
    /// The state kept in `dir` (made when something is first written).
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    /// The slugs of the games that were added and not played since.
    pub fn new_slugs(&self) -> HashSet<String> {
        std::fs::read_to_string(self.dir.join(NEW_FILE))
            .unwrap_or_default()
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
            .collect()
    }

    /// Marks the game `slug` as new.
    pub fn mark_new(&self, slug: &str) {
        let mut slugs = self.new_slugs();
        if slugs.insert(slug.to_owned()) {
            self.write_new(&slugs);
        }
    }

    /// Takes the "new" mark off the game `slug`; whether it had one.
    pub fn clear_new(&self, slug: &str) -> bool {
        let mut slugs = self.new_slugs();
        let had = slugs.remove(slug);
        if had {
            self.write_new(&slugs);
        }
        had
    }

    /// When each game was last started, in seconds since the Unix epoch.
    pub fn last_played(&self) -> HashMap<String, u64> {
        std::fs::read_to_string(self.dir.join(PLAYED_FILE))
            .unwrap_or_default()
            .lines()
            .filter_map(|line| {
                let (slug, seconds) = line.split_once('\t')?;
                Some((slug.to_owned(), seconds.trim().parse().ok()?))
            })
            .collect()
    }

    /// Notes that the game `slug` was started at `seconds`.
    pub fn record_played(&self, slug: &str, seconds: u64) {
        let mut played = self.last_played();
        played.insert(slug.to_owned(), seconds);
        self.write_played(&played);
    }

    /// Notes that the game `slug` was started now.
    pub fn record_played_now(&self, slug: &str) {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs());
        self.record_played(slug, now);
    }

    /// Forgets the game `slug`: it is removed from the library.
    pub fn forget(&self, slug: &str) {
        self.clear_new(slug);
        let mut played = self.last_played();
        if played.remove(slug).is_some() {
            self.write_played(&played);
        }
    }

    /// Sets what the state knows (`is_new`, `last_played`) on each of `games`.
    pub fn apply(&self, games: &mut [GameDescriptor]) {
        let new = self.new_slugs();
        let played = self.last_played();
        for game in games {
            game.is_new = !game.is_installable && new.contains(&game.slug);
            game.last_played = played.get(&game.slug).copied();
        }
    }

    /// The games whose own saves the player declined to import.
    pub fn declined_own_saves(&self) -> HashSet<String> {
        std::fs::read_to_string(self.dir.join(DECLINED_FILE))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    /// Notes that the player declined the saves the game `slug` came with.
    pub fn decline_own_saves(&self, slug: &str) {
        let mut slugs = self.declined_own_saves();
        if slugs.insert(slug.to_owned()) {
            let mut sorted: Vec<&String> = slugs.iter().collect();
            sorted.sort();
            let text: String = sorted.iter().map(|slug| format!("{slug}\n")).collect();
            self.write(DECLINED_FILE, &text);
        }
    }

    fn write_new(&self, slugs: &HashSet<String>) {
        let mut sorted: Vec<&String> = slugs.iter().collect();
        sorted.sort();
        let text: String = sorted.iter().map(|slug| format!("{slug}\n")).collect();
        self.write(NEW_FILE, &text);
    }

    fn write_played(&self, played: &HashMap<String, u64>) {
        let mut sorted: Vec<(&String, &u64)> = played.iter().collect();
        sorted.sort();
        let text: String = sorted
            .iter()
            .map(|(slug, seconds)| format!("{slug}\t{seconds}\n"))
            .collect();
        self.write(PLAYED_FILE, &text);
    }

    /// Writes `text` as `name` in one rename, so that a crash leaves the old file. A failure is
    /// logged and dropped: a lost mark is a dot that does not show, not a lost game.
    fn write(&self, name: &str, text: &str) {
        let result = std::fs::create_dir_all(&self.dir).and_then(|()| {
            let temporary = self.dir.join(format!("{name}.tmp"));
            std::fs::write(&temporary, text)?;
            std::fs::rename(&temporary, self.dir.join(name))
        });
        if let Err(error) = result {
            log::warn!("The library state {name} could not be saved: {error}");
        }
    }
}
