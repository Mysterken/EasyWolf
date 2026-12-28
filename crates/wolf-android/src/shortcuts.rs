//! Home screen shortcuts to games: which game of the library a shortcut means, and what one
//! shows. What a shortcut sends arrives in an intent, which any app can send, so it names a
//! game of the library by its slug or it names nothing: it is never a path, a file or an option.

use wolf_host::picker::HomeShortcut;
use wolf_host::sideload::GameDescriptor;
use wolf_render::Texture;

/// The longest slug looked for: a file name's length.
const MAX_SLUG: usize = 255;

/// The widest and tallest picture given to a shortcut.
const MAX_PICTURE: u32 = 1024;

/// Why a shortcut opens no game.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// Not the name of a game.
    Invalid,
    /// No game of the library has this name.
    Missing,
    /// Several games have it, and the shortcut cannot say which.
    Shared,
}

impl Refusal {
    /// What the player is told.
    #[must_use]
    pub fn message(self) -> &'static str {
        match self {
            Self::Invalid => "That shortcut does not name a game.",
            Self::Missing => {
                "This game is no longer in the library. It was removed, moved or renamed."
            }
            Self::Shared => {
                "Several games have the same library name. Open the one you want from the library."
            }
        }
    }
}

/// Whether `text` has the form of a slug: lower-case ASCII letters, digits and `-`.
fn is_slug(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= MAX_SLUG
        && text
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

/// The index in `games` of the one game called `slug`.
///
/// # Errors
///
/// `slug` is no slug, or not exactly one game has it.
pub fn find(slug: &str, games: &[GameDescriptor]) -> Result<usize, Refusal> {
    if !is_slug(slug) {
        return Err(Refusal::Invalid);
    }
    let mut matches = games
        .iter()
        .enumerate()
        .filter(|(_, game)| game.slug == slug);
    match (matches.next(), matches.next()) {
        (Some((index, _)), None) => Ok(index),
        (Some(_), Some(_)) => Err(Refusal::Shared),
        (None, _) => Err(Refusal::Missing),
    }
}

/// The shortcut of `game`, with its picture as the library shows it now.
#[must_use]
pub fn shortcut_of(game: &GameDescriptor) -> HomeShortcut {
    HomeShortcut {
        slug: game.slug.clone(),
        title: game.title.clone(),
        picture: game.icon.as_deref().and_then(picture),
    }
}

/// The pixels of an encoded image; `None` when it is no image or too large.
fn picture(bytes: &[u8]) -> Option<(u32, u32, Vec<i32>)> {
    let texture = Texture::from_image_bytes(bytes).ok()?;
    let fits = |side: u32| (1..=MAX_PICTURE).contains(&side);
    if !fits(texture.width) || !fits(texture.height) {
        return None;
    }
    let pixels = texture
        .pixels
        .iter()
        .map(|pixel| i32::from_be_bytes([pixel.a, pixel.r, pixel.g, pixel.b]))
        .collect();
    Some((texture.width, texture.height, pixels))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(slug: &str) -> GameDescriptor {
        GameDescriptor {
            title: "洞窟の物語".repeat(40),
            slug: slug.to_owned(),
            icon: None,
            source_path: std::path::PathBuf::from("/games").join(slug),
            is_archive: false,
            engine_version: "WOLF RPG".to_owned(),
            game_version: None,
            is_installable: false,
            is_favorite: false,
            is_new: false,
            last_played: None,
        }
    }

    #[test]
    fn a_slug_finds_its_game_and_only_that() {
        let games = [game("first"), game("game"), game("game"), game("last-2")];
        assert_eq!(find("first", &games), Ok(0));
        assert_eq!(find("last-2", &games), Ok(3));
        assert_eq!(find("gone", &games), Err(Refusal::Missing));
        assert_eq!(find("game", &games), Err(Refusal::Shared));
        assert_eq!(find("firs", &games), Err(Refusal::Missing));
    }

    #[test]
    fn paths_options_and_other_text_name_no_game() {
        let games = [game("first")];
        let long = "a".repeat(MAX_SLUG + 1);
        for text in [
            "",
            "First",
            "../first",
            "/games/first",
            "first/",
            "first.zip",
            "--load-state",
            "first game",
            "first\0",
            "ゲーム",
            long.as_str(),
        ] {
            let found = find(text, &games);
            assert!(
                matches!(found, Err(Refusal::Invalid | Refusal::Missing)),
                "{text:?}: {found:?}"
            );
        }
    }

    #[test]
    fn a_shortcut_keeps_the_whole_title_and_shows_no_picture_for_bad_bytes() {
        let mut game = game("first");
        assert_eq!(shortcut_of(&game).picture, None);
        game.icon = Some(b"no image".to_vec());
        let shortcut = shortcut_of(&game);
        assert_eq!(shortcut.picture, None);
        assert_eq!(shortcut.title, game.title);
    }

    #[test]
    fn a_picture_is_given_as_argb_pixels() {
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(2, 1, image::Rgba([0x11, 0x22, 0x33, 0x80]))
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        let mut game = game("first");
        game.icon = Some(bytes.into_inner());
        let argb = i32::from_be_bytes([0x80, 0x11, 0x22, 0x33]);
        assert_eq!(shortcut_of(&game).picture, Some((2, 1, vec![argb; 2])));
    }
}
