//! How a game started from the library says that its first picture is on the screen, or why it
//! will not come: it makes a file the library named for it, empty or holding the reason, which
//! the library waits for behind the loading screen.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, Instant};

/// The environment variable that names the file.
pub(crate) const READY_FILE: &str = "EASYWOLF_READY_FILE";

/// How long the library waits for a game that says nothing before it goes out of sight anyway.
const PATIENCE: Duration = Duration::from_secs(60);

/// Makes the file, which must not be there yet. A game that cannot is shown all the same.
pub(crate) fn report(path: &Path) {
    UP.store(true, Ordering::Relaxed);
    if let Err(error) = std::fs::File::create_new(path) {
        log::warn!("the library was not told that the game is up: {error}");
    }
}

/// Set once this program has put up its first picture: what fails later is no failed start.
static UP: AtomicBool = AtomicBool::new(false);

/// Tells the library that started this program that the game did not start, and why. `false`
/// when no library waits to be told: the player is then to be told here.
#[must_use]
pub fn report_failed_start(reason: &str) -> bool {
    if UP.load(Ordering::Relaxed) {
        return false;
    }
    std::env::var_os(READY_FILE).is_some_and(|path| write_reason(Path::new(&path), reason))
}

/// Makes the file with `reason` in it. It gets its name once it is whole.
fn write_reason(path: &Path, reason: &str) -> bool {
    let part = path.with_extension("part");
    std::fs::write(&part, reason)
        .and_then(|()| std::fs::rename(&part, path))
        .is_ok()
}

/// How a wait ended.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// The game is up, or has said nothing for too long.
    Over,
    /// The game did not start, for this reason.
    Failed(String),
}

/// The library's wait for one game. Its file goes when the wait is dropped.
#[derive(Debug)]
pub(crate) struct Waiting {
    path: PathBuf,
    since: Instant,
}

impl Waiting {
    /// A wait that begins at `now`, for a file of its own.
    pub(crate) fn new(now: Instant) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = format!(
            "easywolf-ready-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let path = std::env::temp_dir().join(name);
        // One left by an earlier run would end the wait before the game is up.
        let _ = std::fs::remove_file(&path);
        Self { path, since: now }
    }

    /// The file the game is to make.
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// How the wait ended, `None` while it goes on at `now`.
    pub(crate) fn outcome(&self, now: Instant) -> Option<Outcome> {
        match std::fs::read_to_string(&self.path) {
            Ok(reason) if !reason.is_empty() => Some(Outcome::Failed(reason)),
            Ok(_) => Some(Outcome::Over),
            Err(_) => {
                (now.saturating_duration_since(self.since) >= PATIENCE).then_some(Outcome::Over)
            }
        }
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wait_ends_when_the_game_says_it_is_up() {
        let now = Instant::now();
        let waiting = Waiting::new(now);
        assert_eq!(waiting.outcome(now), None);
        report(waiting.path());
        assert_eq!(waiting.outcome(now), Some(Outcome::Over));
        let path = waiting.path().to_path_buf();
        drop(waiting);
        assert!(!path.exists());
    }

    #[test]
    fn a_game_that_cannot_start_says_why() {
        let now = Instant::now();
        let waiting = Waiting::new(now);
        assert!(write_reason(waiting.path(), "not a zip file"));
        let failed = Outcome::Failed("not a zip file".to_owned());
        assert_eq!(waiting.outcome(now), Some(failed));
    }

    #[test]
    fn a_game_that_says_nothing_is_not_waited_for_for_ever() {
        let now = Instant::now();
        let waiting = Waiting::new(now);
        assert_eq!(
            waiting.outcome(now + PATIENCE - Duration::from_millis(1)),
            None
        );
        assert_eq!(waiting.outcome(now + PATIENCE), Some(Outcome::Over));
    }
}
