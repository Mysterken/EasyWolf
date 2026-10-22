// crates/wolf-host/src/target.rs
//! Behaviour that differs by game and that the game's files do not say.
//!
//! Game.exe reads some choices from runtime cells that no `Game.dat` byte
//! gives: a Wolf game's settings byte 35 is 1 in the file and 0 at runtime, and why is not confirmed, so the games measured are listed here.

use wolf_render::PictureOrder;

/// The titles (`Game.dat`) of the games measured to draw pictures in the
/// legacy order: negative IDs inside the scene, positive ones around the
/// windows. The Sample Game, its v3 build and a v2.x Wolf game are not
/// measured, and keep every picture over the scene.
const LEGACY_PICTURE_ORDER: [&str; 1] = ["迷宮郷まよろば"];

/// The picture order of the game titled `title`.
pub fn picture_order_for(title: &str) -> PictureOrder {
    if LEGACY_PICTURE_ORDER.contains(&title) {
        PictureOrder::Legacy
    } else {
        PictureOrder::AfterScene
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mayoroba_draws_pictures_in_the_legacy_order() {
        assert_eq!(picture_order_for("迷宮郷まよろば"), PictureOrder::Legacy);
    }

    #[test]
    fn the_other_games_keep_every_picture_over_the_scene() {
        for title in [
            "Wolfarl's Sample Game",
            "ウルファールのサンプルゲーム",
            "a v2.x Wolf game",
            "New Game",
            "",
        ] {
            assert_eq!(
                picture_order_for(title),
                PictureOrder::AfterScene,
                "{title}"
            );
        }
    }
}
