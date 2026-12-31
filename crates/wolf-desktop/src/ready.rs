//! How a game started from the library says that its first picture is on the screen: it makes
//! an empty file the library named for it, which the library waits for behind the loading screen.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

/// The environment variable that names the file.
pub(crate) const READY_FILE: &str = "EASYWOLF_READY_FILE";

/// How long the library waits for a game that says nothing before it goes out of sight anyway.
const PATIENCE: Duration = Duration::from_secs(60);

/// Makes the file, which must not be there yet. A game that cannot is shown all the same.
pub(crate) fn report(path: &Path) {
    if let Err(error) = std::fs::File::create_new(path) {
        log::warn!("the library was not told that the game is up: {error}");
    }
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

    /// Whether the wait is over at `now`: the game is up, or it has said nothing for too long.
    pub(crate) fn is_over(&self, now: Instant) -> bool {
        self.path.exists() || now.saturating_duration_since(self.since) >= PATIENCE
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
        assert!(!waiting.is_over(now));
        report(waiting.path());
        assert!(waiting.is_over(now));
        let path = waiting.path().to_path_buf();
        drop(waiting);
        assert!(!path.exists());
    }

    #[test]
    fn a_game_that_says_nothing_is_not_waited_for_for_ever() {
        let now = Instant::now();
        let waiting = Waiting::new(now);
        assert!(!waiting.is_over(now + PATIENCE - Duration::from_millis(1)));
        assert!(waiting.is_over(now + PATIENCE));
    }
}
