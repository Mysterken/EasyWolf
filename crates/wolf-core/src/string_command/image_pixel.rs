//! `<<GET_IMAGE_ARGB_X=x/Y=y>>file`: the color of one pixel of an image file.

use super::StringServices;
use crate::interpreter::parse_leading_int;

/// How the command starts; its coordinates come before the `>>`.
pub(super) const PREFIX: &str = "<<GET_IMAGE_ARGB_X=";

/// What a host finds at a pixel of an image it can decode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImagePixel {
    /// The pixel's red, green, blue and alpha, not premultiplied.
    Color([u8; 4]),
    /// The point is outside the image, which is `width` by `height` pixels.
    OutOfBounds {
        /// The image's width in pixels.
        width: u32,
        /// The image's height in pixels.
        height: u32,
    },
}

/// The answer to the command, `rest` being its text after [`PREFIX`]: the pixel's
/// alpha, red, green and blue on four lines, or an error text.
pub(super) fn answer(host: &StringServices, rest: &str) -> String {
    const Y: &str = "/Y=";
    let x = parse_leading_int(rest);
    let Some((_, after_x)) = rest.split_once(Y) else {
        return "<<ERROR>> Missing \"/Y=\"".to_owned();
    };
    let y = parse_leading_int(after_x);
    // The `>>` is looked for past the first character of the Y coordinate.
    let mut chars = after_x.chars();
    chars.next();
    let Some((_, file)) = chars.as_str().split_once(super::COMMAND_END) else {
        return "<<ERROR>> Missing \">>\"".to_owned();
    };
    if !is_game_relative(file) {
        return "<<InvalidFileName>>".to_owned();
    }
    match host.image_pixel(file, x, y) {
        Some(ImagePixel::Color([r, g, b, a])) => format!("{a}\n{r}\n{g}\n{b}"),
        Some(ImagePixel::OutOfBounds { width, height }) => {
            format!("<<X_Y_Over>> maxX={width}/maxY={height}")
        }
        None => super::NOT_FOUND.to_owned(),
    }
}

/// Whether `file` names something inside the game folder: not empty, not rooted,
/// without a drive letter or a `..` part.
fn is_game_relative(file: &str) -> bool {
    !file.is_empty()
        && !file.starts_with(['/', '\\'])
        && file.as_bytes().get(1) != Some(&b':')
        && !file.split(['/', '\\']).any(|part| part == "..")
}
