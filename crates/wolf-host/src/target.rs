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
    /// the scene (the v2.0 game's map scene coordinator calls its picture
    /// buckets -2 and -1 between the panorama and the last tile layer, and
    /// the fog after them: the title's dust shows over picture -1 in the
    /// native golden). The window branch is not implied: that game's stays
    /// the screen branch.
    pub negative_pictures_in_scene: bool,
}

/// The screen branch: the Sample Game, its v3 build, the v2 game and v2.24
/// (measured or not, nothing shows them in the legacy one).
const SCREEN: Target = Target {
    legacy_windows: false,
    negative_pictures_in_scene: false,
};

/// The measured UTF-8 3.x game.
const V300_TARGET: Target = Target {
    legacy_windows: true,
    negative_pictures_in_scene: true,
};

/// The games measured to run the legacy branch, or to draw their negative
/// pictures inside the scene, by `Game.dat` title.
const TARGETS: &[(u64, Target)] = &[
    (V300_TITLE_KEY, V300_TARGET),
    (
        V200_TITLE_KEY,
        Target {
            legacy_windows: false,
            negative_pictures_in_scene: true,
        },
    ),
    #[cfg(test)]
    (title_key(STAND_IN_TITLE), V300_TARGET),
];

/// An invented title the tests of the crate give a game so that it is
/// looked up as the measured UTF-8 3.x game.
#[cfg(test)]
pub(crate) const STAND_IN_TITLE: &str = "架空迷宮の試作";

// The measured games are named by the digest of their title, not the title.

/// The [`title_key`] of the measured UTF-8 3.x game.
const V300_TITLE_KEY: u64 = 0xaad5_ff90_43a3_2548;

/// The [`title_key`] of the measured v2.0 game.
const V200_TITLE_KEY: u64 = 0x7741_7502_20a3_4c8d;

/// The 64-bit FNV-1a digest of a `Game.dat` title.
const fn title_key(title: &str) -> u64 {
    let bytes = title.as_bytes();
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    let mut index = 0;
    while index < bytes.len() {
        hash = (hash ^ bytes[index] as u64).wrapping_mul(0x0100_0000_01b3);
        index += 1;
    }
    hash
}

/// The target of the game titled `title`.
pub fn target_for(title: &str) -> Target {
    target_of_key(title_key(title))
}

fn target_of_key(key: u64) -> Target {
    TARGETS
        .iter()
        .find(|(known, _)| *known == key)
        .map_or(SCREEN, |&(_, target)| target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v300_utf8_runs_the_legacy_branch() {
        let target = target_of_key(V300_TITLE_KEY);
        assert!(target.legacy_windows);
        assert!(target.negative_pictures_in_scene);
    }

    #[test]
    fn a_title_is_keyed_by_its_fnv_1a_digest() {
        assert_eq!(title_key(""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(title_key("a"), 0xaf63_dc4c_8601_ec8c);
    }

    #[test]
    fn v200_draws_negative_pictures_in_the_scene_on_the_screen_branch() {
        let target = target_of_key(V200_TITLE_KEY);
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
