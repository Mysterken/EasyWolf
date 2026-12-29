//! A text that Slint's glyphs cannot draw is shown as an image of it: on one line at its own
//! width, or fitted into the room a label has, on as many lines as it may take and ending in "…".

use super::*;
use std::collections::HashMap;

/// The most pixels wide a rasterized text is.
const MAX_ART_WIDTH: u32 = 4096;

/// The cell is 8 x `cells`; a row of 12 also holds a descender, and lines follow 10 apart.
const ROW: u32 = 12;
const PITCH: u32 = 10;
/// Japanese letters drawn by a face fill the 12 rows it is rasterized at, so their lines follow
/// further apart.
const JAPANESE_PITCH: u32 = 13;

/// The most images [`Painted`] holds: a list's tiles are built anew each time they come into
/// view, and a title already painted is handed out again.
const KEPT: usize = 512;

/// What an image was asked for with: the text, the width and row height in pixels, the color,
/// the lines it may take and whether they are centred.
type Asked = (String, u32, u32, [u8; 4], u32, bool);

/// The images painted in one face.
#[derive(Default)]
struct Painted {
    font: Option<Arc<wolf_render::FontFace>>,
    images: HashMap<Asked, Image>,
}

impl Painted {
    /// The image for `asked` in `font`, painted if it is not held.
    fn image(
        &mut self,
        font: Option<&Arc<wolf_render::FontFace>>,
        asked: Asked,
        paint: impl FnOnce(&Asked) -> Image,
    ) -> Image {
        let same = match (&self.font, font) {
            (Some(held), Some(font)) => Arc::ptr_eq(held, font),
            (held, font) => held.is_none() && font.is_none(),
        };
        if !same || (self.images.len() >= KEPT && !self.images.contains_key(&asked)) {
            self.images.clear();
            self.font = font.cloned();
        }
        if let Some(image) = self.images.get(&asked) {
            return image.clone();
        }
        let image = paint(&asked);
        self.images.insert(asked, image.clone());
        image
    }
}

/// Draws the images the component's labels ask for, in the face `font` holds.
pub(super) fn connect(
    typeface: &wolf_ui::Typeface<'_>,
    font: Rc<RefCell<Option<Arc<wolf_render::FontFace>>>>,
) {
    let painted = RefCell::new(Painted::default());
    typeface.on_art_for(move |text, width, row, color, lines, centered| {
        let font = font.borrow();
        // Both are whole positive numbers of pixels.
        let (width, row) = (width.unsigned_abs(), row.unsigned_abs());
        let rgba = [color.red(), color.green(), color.blue(), color.alpha()];
        let lines = lines.unsigned_abs().max(1);
        let asked = (text.to_string(), width, row, rgba, lines, centered);
        painted.borrow_mut().image(font.as_ref(), asked, |asked| {
            let (text, width, row, [r, g, b, a], lines, centered) = asked;
            let color = Color {
                r: *r,
                g: *g,
                b: *b,
                a: *a,
            };
            fitted_art(
                text,
                font.as_deref(),
                cells_of(*row),
                color,
                (*width, *lines),
                *centered,
            )
        })
    });
}

/// The cell scale of an image [`text_art`] drew, from its height: a fitted image keeps the size
/// the text was given.
fn cells_of(height: u32) -> u32 {
    (height / ROW).max(1)
}

/// An empty image of the size [`text_art`] would give `text`. A label shows its text fitted to its
/// room (the `art-for` it asks for) and reads only the size of this one, so a list of titles that
/// are never on the screen is not drawn.
pub(crate) fn blank_art(text: &str, font: Option<&wolf_render::FontFace>, cells: u32) -> Image {
    let probe = OverlayCanvas::from_slice(0, 0, &mut []).with_font(font);
    let width = probe.text_width(text, cells).clamp(1, MAX_ART_WIDTH);
    Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::new(width, ROW * cells))
}

/// `text` rasterized on one line in `color`, as a Slint image.
pub(crate) fn text_art(
    text: &str,
    font: Option<&wolf_render::FontFace>,
    cells: u32,
    color: Color,
) -> Image {
    let lines = [text.to_owned()];
    paint(&lines, font, cells, color, false)
}

/// `text` rasterized into `width` pixels: broken into at most `most` lines, the last of them
/// cut short with "…", the lines centred on each other if `centered`.
fn fitted_art(
    text: &str,
    font: Option<&wolf_render::FontFace>,
    cells: u32,
    color: Color,
    (width, most): (u32, u32),
    centered: bool,
) -> Image {
    let probe = OverlayCanvas::from_slice(0, 0, &mut []).with_font(font);
    let ellipsis = if art_draws("\u{2026}", font) {
        "\u{2026}"
    } else {
        "..."
    };
    let lines = fitted_lines(text, width, most, ellipsis, |line| {
        probe.text_width(line, cells)
    });
    paint(&lines, font, cells, color, centered)
}

/// The lines of `text` in `width`, as `measure` sizes them. A line breaks between any two
/// characters, as Japanese does, but not inside a word of Latin letters and digits that a space
/// could move down whole.
fn fitted_lines(
    text: &str,
    width: u32,
    most: u32,
    ellipsis: &str,
    measure: impl Fn(&str) -> u32,
) -> Vec<String> {
    let mut lines = Vec::new();
    let mut rest = text;
    while !rest.is_empty() && measure(rest) > width && lines.len() + 1 < most as usize {
        let mut end = longest(rest, width, "", &measure);
        let inside_word = rest[..end].ends_with(|c: char| c.is_ascii_alphanumeric())
            && rest[end..].starts_with(|c: char| c.is_ascii_alphanumeric());
        if inside_word && let Some(space) = rest[..end].rfind(' ').filter(|&at| at > 0) {
            end = space;
        }
        lines.push(rest[..end].trim_end().to_owned());
        rest = rest[end..].trim_start();
    }
    if measure(rest) > width {
        let end = longest(rest, width, ellipsis, &measure);
        lines.push(format!("{}{ellipsis}", rest[..end].trim_end()));
    } else if !rest.is_empty() {
        lines.push(rest.to_owned());
    }
    lines
}

/// The end of the longest start of `text` that fits `width` with `tail` after it: one character
/// at least, so that a line always moves on.
fn longest(text: &str, width: u32, tail: &str, measure: &impl Fn(&str) -> u32) -> usize {
    let ends: Vec<usize> = text
        .char_indices()
        .map(|(at, c)| at + c.len_utf8())
        .collect();
    // A longer start is never narrower, so the ones that fit come first. They are halved rather
    // than walked, as this runs for every title of a library.
    let fitting = ends.partition_point(|&end| measure(&format!("{}{tail}", &text[..end])) <= width);
    ends.get(fitting.saturating_sub(1)).copied().unwrap_or(0)
}

/// `lines` one under the other, as one image as wide as the longest.
fn paint(
    lines: &[String],
    font: Option<&wolf_render::FontFace>,
    cells: u32,
    color: Color,
    centered: bool,
) -> Image {
    let probe = OverlayCanvas::from_slice(0, 0, &mut []).with_font(font);
    let widths: Vec<u32> = lines
        .iter()
        .map(|line| probe.text_width(line, cells))
        .collect();
    let width = widths
        .iter()
        .copied()
        .max()
        .unwrap_or(0)
        .clamp(1, MAX_ART_WIDTH);
    let under = u32::try_from(lines.len().saturating_sub(1)).unwrap_or(0);
    let japanese =
        font.is_some_and(|face| lines.iter().any(|l| l.chars().any(|c| face.borrows(c))));
    let pitch = if japanese { JAPANESE_PITCH } else { PITCH };
    let height = (ROW + pitch * under) * cells;
    let mut pixels = vec![Color::TRANSPARENT; width as usize * height as usize];
    {
        let mut canvas = OverlayCanvas::from_slice(width, height, &mut pixels).with_font(font);
        // The cell is centred in the taller row.
        let mut top = i32::try_from((ROW - 8) * cells / 2).unwrap_or(0);
        for (line, wide) in lines.iter().zip(widths) {
            let spare = if centered {
                width.saturating_sub(wide)
            } else {
                0
            };
            let left = i32::try_from(spare / 2).unwrap_or(0);
            canvas.draw_text(line, left, top, cells, color);
            top += i32::try_from(pitch * cells).unwrap_or(0);
        }
    }
    let mut buffer = SharedPixelBuffer::<Rgba8Pixel>::new(width, height);
    for (target, pixel) in buffer.make_mut_slice().iter_mut().zip(&pixels) {
        *target = Rgba8Pixel {
            r: pixel.r,
            g: pixel.g,
            b: pixel.b,
            a: pixel.a,
        };
    }
    Image::from_rgba8(buffer)
}

#[cfg(test)]
mod tests {
    use super::{Painted, fitted_lines, paint};
    use pretty_assertions::assert_eq;
    use slint::Image;
    use std::sync::Arc;
    use wolf_render::test_font::{TestGlyph, synthetic_font_with};
    use wolf_render::{Color, FontFace};

    /// Ten pixels a character.
    fn measure(line: &str) -> u32 {
        u32::try_from(line.chars().count()).unwrap() * 10
    }

    #[test]
    fn a_long_title_takes_its_lines_and_ends_in_an_ellipsis() {
        let cut = |text, most| fitted_lines(text, 60, most, "\u{2026}", measure);
        assert_eq!(cut("short", 2), ["short"]);
        assert_eq!(cut("abcdefghij", 2), ["abcdef", "ghij"]);
        assert_eq!(cut("abcdefghijklmn", 2), ["abcdef", "ghijk\u{2026}"]);
        assert_eq!(cut("abcdefghij", 1), ["abcde\u{2026}"]);
        assert_eq!(cut("the lantern", 2), ["the", "lante\u{2026}"]);
        assert_eq!(fitted_lines("ab", 5, 1, "\u{2026}", measure), ["a\u{2026}"]);
    }

    #[test]
    fn a_title_is_painted_once_until_the_face_changes() {
        let asked = |text: &str| (text.to_owned(), 100, 12, [255; 4], 1, false);
        let mut painted = Painted::default();
        let mut times = 0;
        let mut ask = |painted: &mut Painted, font: Option<&Arc<FontFace>>, text| {
            painted.image(font, asked(text), |_| {
                times += 1;
                Image::default()
            });
            times
        };
        assert_eq!(ask(&mut painted, None, "a"), 1);
        assert_eq!(ask(&mut painted, None, "a"), 1);
        assert_eq!(ask(&mut painted, None, "b"), 2);
        let glyph = TestGlyph {
            c: 'a',
            advance: 600,
            bottom: 0,
        };
        let bytes = synthetic_font_with("Test", &[glyph], 800);
        let font = Arc::new(FontFace::from_vec(bytes, 0).unwrap());
        assert_eq!(ask(&mut painted, Some(&font), "a"), 3);
        assert_eq!(ask(&mut painted, Some(&font), "a"), 3);
        assert_eq!(ask(&mut painted, None, "a"), 4);
    }

    #[test]
    fn lines_of_a_japanese_face_follow_further_apart() {
        let face = |c| {
            let glyph = TestGlyph {
                c,
                advance: 600,
                bottom: 0,
            };
            let bytes = synthetic_font_with("Test", &[glyph], 800);
            FontFace::from_vec(bytes, 0).unwrap()
        };
        let font = face('a').with_japanese_fallback(move || Some(face('\u{3042}')));
        let height = |line: &str| {
            let lines = [line.to_owned(), line.to_owned()];
            paint(&lines, Some(&font), 2, Color::WHITE, false)
                .size()
                .height
        };
        assert_eq!(height("aa"), (12 + 10) * 2);
        assert_eq!(height("\u{3042}"), (12 + 13) * 2);
    }
}
