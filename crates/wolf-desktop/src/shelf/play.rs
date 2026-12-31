//! Running the chosen game: a program of its own, started beside the shelf, so that closing the
//! game leaves the player in the library and nothing of one game is left over for the next.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use wolf_text::tr;

/// What the shelf starts when a game is chosen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Play {
    /// Where the game is.
    pub path: PathBuf,
    /// The library it was chosen from, and the name its settings and patches are kept under.
    pub library: PathBuf,
    /// That name.
    pub slug: String,
}

impl Play {
    /// The command that plays it: this program again, with the options the shelf was started
    /// with (`options`, as [`crate::options::game_arguments`] leaves them).
    pub(super) fn command(&self, program: &Path, options: &[OsString]) -> Command {
        let mut command = Command::new(program);
        command
            .args(options)
            .arg("--library-root")
            .arg(&self.library)
            .arg("--library-game")
            .arg(&self.slug)
            .arg(&self.path);
        command
    }

    /// Starts it.
    ///
    /// # Errors
    ///
    /// A message for the player: the program cannot be started.
    pub(super) fn start(&self, options: &[OsString], ready: &Path) -> Result<Child, String> {
        let program =
            std::env::current_exe().map_err(|error| tr::messages_the_game_could_not_be(&error))?;
        self.command(&program, options)
            .env(crate::ready::READY_FILE, ready)
            .spawn()
            .map_err(|error| tr::messages_the_game_could_not_be(&error))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn a_game_from_the_shelf_gets_its_options_its_library_and_its_path() {
        let play = Play {
            path: PathBuf::from("/mine/Game"),
            library: PathBuf::from("/lib"),
            slug: "game".to_owned(),
        };
        let command = play.command(Path::new("/bin/easywolf"), &["--renderer=software".into()]);
        let args: Vec<_> = command
            .get_args()
            .map(|arg| arg.to_string_lossy())
            .collect();
        assert_eq!(
            args,
            [
                "--renderer=software",
                "--library-root",
                "/lib",
                "--library-game",
                "game",
                "/mine/Game"
            ]
        );
    }
}
