// crates/wolf-host/src/target.rs
//! Behaviour that differs by game and that the game's files do not say.
//!
//! Game.exe reads some choices from runtime cells that no `Game.dat` byte
//! gives: the UTF-8 3.x game's settings byte 35 is 1 in the file and 0 at runtime
//! And what writes the cell is not confirmed, so the games measured
//! are listed here, one flag each.

/// What a game's executable does that its `Game.dat` does not say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Target {
    /// The executable runs its legacy window branch (runtime settings cell
    /// 35 is 0): the line spacing scaled by the tile size, the window
    /// defaults from the tile size, and the pictures drawn in the legacy
    /// order (negative IDs inside the scene, positive ones around the
    /// windows). Else the screen branch, with every picture over
    /// the scene.
    pub legacy_windows: bool,
    /// The executable draws the pictures with a negative ID inside the
    /// map scene, before the characters and the fog, and the others over
    /// the scene (a v2.x Wolf game's map scene coordinator calls its picture
    /// buckets -2 and -1 between the panorama and the last tile layer, and
    /// the fog after them: the title's dust shows over picture -1 in the
    /// native golden). The window branch is not implied: a v2.x Wolf game's stays
    /// the screen branch.
    pub negative_pictures_in_scene: bool,
}

/// The screen branch: the Sample Game, its v3 build, the v2 game and v2.24
/// (measured or not, nothing shows them in the legacy one).
const SCREEN: Target = Target {
    legacy_windows: false,
    negative_pictures_in_scene: false,
};

/// The games measured to run the legacy branch, or to draw their negative
/// pictures inside the scene, by `Game.dat` title.
const TARGETS: [(&str, Target); 2] = [
    (
        "迷宮郷まよろば",
        Target {
            legacy_windows: true,
            negative_pictures_in_scene: true,
        },
    ),
    (
        "a v2.x Wolf game",
        Target {
            legacy_windows: false,
            negative_pictures_in_scene: true,
        },
    ),
];

/// The target of the game titled `title`.
pub fn target_for(title: &str) -> Target {
    TARGETS
        .iter()
        .find(|(known, _)| *known == title)
        .map_or(SCREEN, |&(_, target)| target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v300_utf8_runs_the_legacy_branch() {
        assert!(target_for("迷宮郷まよろば").legacy_windows);
    }

    #[test]
    fn mad_father_draws_negative_pictures_in_the_scene_on_the_screen_branch() {
        let target = target_for("a v2.x Wolf game");
        assert!(target.negative_pictures_in_scene);
        assert!(!target.legacy_windows);
    }

    #[test]
    fn the_other_games_run_the_screen_branch() {
        for title in [
            "Wolfarl's Sample Game",
            "ウルファールのサンプルゲーム",
            "Fixture Game",
            "New Game",
            "",
        ] {
            assert!(!target_for(title).legacy_windows, "{title}");
            assert!(!target_for(title).negative_pictures_in_scene, "{title}");
        }
    }
}
