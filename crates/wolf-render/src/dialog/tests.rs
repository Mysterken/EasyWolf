use super::*;
use crate::test_support::{bitmap_fonts as bitmap, vector_fonts};
use pretty_assertions::assert_eq;
use wolf_core::system_info::LineSpacing;
use wolf_core::text_codes::expand;

#[test]
fn the_calibrated_origin_moves_by_the_offset_times_the_scale() {
    assert_eq!(shifted_origin((10, 20), (2, -1), 1), (12, 19));
    assert_eq!(shifted_origin((10, 20), (2, -1), 3), (16, 17));
    // A scale of 0 is read as 1, as the padding's is.
    assert_eq!(shifted_origin((10, 20), (2, -1), 0), (12, 19));
    assert_eq!(shifted_origin((i32::MAX, 0), (5, 0), 2), (i32::MAX, 0));
}

#[test]
fn the_shipped_calibration_leaves_the_traced_origin() {
    // Until a fit against authentic captures says otherwise.
    assert_eq!(calibrated_text_origin((14, 9), 2), (14, 9));
}

const GREEN: Color = Color::rgb(0, 200, 0);
const NO_SKIN: WindowSkin = WindowSkin {
    window: None,
    window_unnamed: false,
    cursor: None,
    cursor_frames: 1,
    pause: None,
    pause_frames: 1,
    text_colors: Vec::new(),
};
/// [`NO_SKIN`], borrowed for any lifetime.
static PLAIN_SKIN: WindowSkin = NO_SKIN;
/// The Sample Game's defaults: Sys 2 -1, Sys 5 160, Sys 6 68.
const WAITING: ContinueLook = ContinueLook {
    placement: ContinueIconPlacement {
        window_y: -1,
        x: 160,
        y: 68,
    },
    frame: 0,
};

fn text(raw: &str) -> ExpandedText {
    expand(raw, |_, _| None)
}

/// The 8-pixel bitmap fonts, for the life of the test.
fn fonts() -> &'static FontEngine {
    Box::leak(Box::new(bitmap()))
}

fn plain_style(images: &InlineImages) -> WindowStyle<'_> {
    WindowStyle {
        skin: &PLAIN_SKIN,
        images,
        fonts: fonts(),
        scale: 1,
    }
}

fn no_images() -> InlineImages {
    InlineImages::new()
}

fn solid(width: u32, height: u32, color: Color) -> Texture {
    Texture::from_rgba(width, height, vec![color; (width * height) as usize]).unwrap()
}

#[test]
fn wraps_before_the_overflowing_character_and_at_newlines() {
    // Game.exe breaks before the character that overflows, never at an
    // earlier space: a leading space stays.
    assert_eq!(
        wrap_text("Hey there, I am Yuichi!", 10),
        vec!["Hey there,", " I am Yuic", "hi!"]
    );
    assert_eq!(wrap_text("a\n\n  b", 10), vec!["a", "", "  b"]);
    assert_eq!(wrap_text("abcdefghij", 4), vec!["abcd", "efgh", "ij"]);
    assert_eq!(wrap_text("abcd efg", 4), vec!["abcd", " efg"]);
    assert_eq!(wrap_text("", 4), vec![""]);
    assert_eq!(wrap_text("ab", 0), vec!["a", "b"]);
    // Columns count characters, not bytes.
    assert_eq!(wrap_text("→→→ é", 3), vec!["→→→", " é"]);
}

#[test]
fn lays_out_at_the_bottom_of_the_screen() {
    let layout = DialogLayout::plain(&bitmap(), 320, 240, "Welcome!").unwrap();
    // The text is 292 px wide, centered, and starts 62 px above the
    // bottom edge (system variables 1 and 2 at -1): the box is
    // the text and a padding of 6, 3 lines minimum (30 + 12 px tall).
    assert_eq!(
        (layout.x, layout.y, layout.width, layout.height),
        (8, 171, 304, 42)
    );
    assert_eq!(layout.lines, vec!["Welcome!"]);
    // The message window never wraps on its own: only a newline breaks a line.
    let long = "x".repeat(80);
    let layout = DialogLayout::plain(&bitmap(), 320, 240, &long).unwrap();
    assert_eq!(layout.lines, [long]);
    // Taller text grows the box, down to the screen's bottom: 6 lines.
    let layout = DialogLayout::plain(&bitmap(), 320, 240, &"x\n".repeat(50)).unwrap();
    assert_eq!((layout.y, layout.height, layout.lines.len()), (171, 72, 6));
}

#[test]
fn skips_screens_too_small_for_text() {
    // The text starts a padding in: 13 - 6 pixels fit no character.
    assert_eq!(DialogLayout::plain(&bitmap(), 13, 240, "x"), None);
    assert_eq!(DialogLayout::plain(&bitmap(), 320, 7, "x"), None);
    // One column, one line: "xy" does not wrap, and the box is the screen's width.
    let tiny = DialogLayout::plain(&bitmap(), 21, 20, "xy").unwrap();
    assert_eq!((tiny.width, tiny.height), (27, 22));
    assert_eq!(tiny.lines, vec!["xy"]);
    let mut fb = FrameBuffer::new(10, 10);
    render_dialog(
        &mut fb,
        &text("x"),
        Some(WAITING),
        plain_style(&no_images()),
    );
    assert!(fb.pixels.iter().all(|&p| p == Color::BLACK));
}

#[test]
fn draws_box_text_and_indicator() {
    let mut fb = FrameBuffer::new(320, 240);
    fb.clear(GREEN);
    render_dialog(
        &mut fb,
        &text("I"),
        Some(WAITING),
        plain_style(&no_images()),
    );
    // The message draws no window of its own (the Base System's picture
    // does): the green scene shows through where a frame was,
    // the box being (8, 171) to (311, 212).
    let fill = GREEN;
    for (x, y) in [(8, 171), (311, 212), (9, 172), (310, 200), (200, 190)] {
        assert_eq!(fb.get_pixel(x, y), Some(fill), "({x}, {y})");
    }
    // 'I' row 0 is 0x1E (columns 1..=4) at (14, 178).
    let text_row: Vec<bool> = (14..22)
        .map(|x| fb.get_pixel(x, 178) == Some(DIALOG_TEXT))
        .collect();
    assert_eq!(
        text_row,
        [false, true, true, true, true, false, false, false]
    );
    // Without Text_Pause: the triangle's tip, 1 px, above the bottom
    // padding.
    let tip = (311 - 6 - 2, 212 - 6);
    assert_eq!(fb.get_pixel(tip.0, tip.1), Some(DIALOG_TEXT));
    assert_eq!(fb.get_pixel(tip.0 + 1, tip.1), Some(fill));

    let mut hidden = FrameBuffer::new(320, 240);
    hidden.clear(GREEN);
    render_dialog(&mut hidden, &text("I"), None, plain_style(&no_images()));
    assert_eq!(hidden.get_pixel(tip.0, tip.1), Some(fill));
    // Outside the box nothing changes.
    assert_eq!(hidden.get_pixel(160, 100), Some(GREEN));
}

/// An 18 x 18 window image: each 6 x 6 cell one color, `(row, column)`
/// in the red and green channels.
fn window_image() -> Texture {
    let cell = |x: u32, y: u32| {
        Color::rgb(
            u8::try_from(y / 6 * 10 + 1).unwrap(),
            u8::try_from(x / 6 * 10 + 1).unwrap(),
            0,
        )
    };
    let pixels = (0..18 * 18).map(|i| cell(i % 18, i / 18)).collect();
    Texture::from_rgba(18, 18, pixels).unwrap()
}

#[test]
fn the_window_image_is_cut_into_nine_and_stretched() {
    let skin = WindowSkin {
        window: Some(window_image()),
        ..NO_SKIN
    };
    let mut fb = FrameBuffer::new(320, 240);
    draw_window(&mut fb, &skin, (4, 194), (312, 42), 1);
    // The box is (4, 194) to (315, 235): 6-pixel corners as drawn, the
    // edges and middle stretched.
    let at = |x, y| fb.get_pixel(x, y).unwrap();
    let cell = |row: u8, column: u8| Color::rgb(row * 10 + 1, column * 10 + 1, 0);
    assert_eq!(at(4, 194), cell(0, 0));
    assert_eq!(at(9, 199), cell(0, 0));
    assert_eq!(at(10, 194), cell(0, 1));
    assert_eq!(at(309, 199), cell(0, 1));
    assert_eq!(at(310, 194), cell(0, 2));
    assert_eq!(at(4, 200), cell(1, 0));
    assert_eq!(at(160, 215), cell(1, 1));
    assert_eq!(at(315, 229), cell(1, 2));
    assert_eq!(at(4, 230), cell(2, 0));
    assert_eq!(at(315, 235), cell(2, 2));
    assert_eq!(fb.get_pixel(160, 193), Some(Color::BLACK));

    // At presentation scale 2 the corners are 12 pixels.
    let mut fb = FrameBuffer::new(320, 240);
    draw_window(&mut fb, &skin, (4, 194), (312, 42), 2);
    let at = |x, y| fb.get_pixel(x, y).unwrap();
    assert_eq!(at(15, 205), cell(0, 0));
    assert_eq!(at(16, 194), cell(0, 1));
    assert_eq!(at(4, 206), cell(1, 0));
    assert_eq!(at(315, 235), cell(2, 2));
}

#[test]
fn rubies_draw_over_their_base_in_their_text_color() {
    // Row 13 (the default) red, row 2 green: "a" at (10, 201), its ruby
    // a line's glyph above it, drawn once "a" shows.
    let red = Color::rgb(255, 0, 0);
    let skin = WindowSkin {
        text_colors: [vec![DIALOG_TEXT; 13], vec![red]].concat(),
        ..NO_SKIN
    };
    assert_eq!(skin.text_color(2), DIALOG_TEXT);
    assert_eq!(skin.text_color(13), red);
    assert_eq!(skin.text_color(-1), Color::BLACK, "no such row");
    let images = no_images();
    let style = WindowStyle {
        skin: &skin,
        images: &images,
        fonts: fonts(),
        scale: 1,
    };
    let ruby_pixels = |fb: &FrameBuffer, color: Color| {
        (18..26)
            .flat_map(|x| (170..178).map(move |y| (x, y)))
            .filter(|&(x, y)| fb.get_pixel(x, y) == Some(color))
            .count()
    };
    let draw = |raw: &str, chars: usize| {
        let mut fb = FrameBuffer::new(320, 240);
        let shown = Reveal { chars, images: 0 };
        render_message(
            &mut fb,
            &text(raw),
            (Some(shown), MessageOrigin::default()),
            None,
            style,
        );
        fb
    };
    assert_eq!(ruby_pixels(&draw("\\r[a,b]", 0), red), 0, "not yet");
    assert!(ruby_pixels(&draw("\\r[a,b]", 1), red) > 0);
    let mut green = skin.clone();
    green.text_colors[2] = GREEN;
    let mut fb = FrameBuffer::new(320, 240);
    let style = WindowStyle {
        skin: &green,
        images: &images,
        fonts: fonts(),
        scale: 1,
    };
    render_dialog(&mut fb, &text("\\cR[2]\\r[a,b]"), None, style);
    assert!(ruby_pixels(&fb, GREEN) > 0);
    assert_eq!(ruby_pixels(&fb, red), 0);
}

#[test]
fn a_text_color_row_outside_the_table_is_black() {
    let red = Color::rgb(255, 0, 0);
    let skin = WindowSkin {
        text_colors: [vec![red], vec![DIALOG_TEXT; 14]].concat(),
        ..NO_SKIN
    };
    assert_eq!(skin.text_color(15), Color::BLACK);
    assert_eq!(skin.text_color(-1), Color::BLACK);
    assert_eq!(skin.text_color(0), red);
    // With no table there is nothing to be outside of.
    assert_eq!(NO_SKIN.text_color(15), DIALOG_TEXT);
}

#[test]
fn color_codes_paint_the_glyphs_after_them() {
    // `\c[1]` is row 1 of the text colors, `\c[0]` the first.
    let red = Color::rgb(255, 0, 0);
    let blue = Color::rgb(0, 0, 255);
    let skin = WindowSkin {
        text_colors: vec![DIALOG_TEXT, red],
        ..NO_SKIN
    };
    let images = no_images();
    let style = WindowStyle {
        skin: &skin,
        images: &images,
        fonts: fonts(),
        scale: 1,
    };
    let count = |raw: &str, color: Color| {
        let mut fb = FrameBuffer::new(320, 240);
        render_dialog(&mut fb, &text(raw), None, style);
        fb.pixels.iter().filter(|&&p| p == color).count()
    };
    assert!(count("I", DIALOG_TEXT) > 0);
    assert_eq!(count("I", red), 0);
    assert!(count("\\c[1]I", red) > 0);
    assert_eq!(count("\\c[1]I", DIALOG_TEXT), 0);
    assert_eq!(count("\\c[1]I\\c[0]I", red), count("\\c[1]I", red));
    assert_eq!(count("\\c[1]I", blue), 0);
}

#[test]
fn rubies_wrap_as_one_piece_as_wide_as_the_wider_part() {
    // 8 columns: "abcde" then a ruby 4 wide over "f" goes to the next
    // row whole.
    let lines = wrap_lines(&bitmap(), &text("abcde\\r[f,wxyz]g"), 64, &|_| None, 1);
    let rows: Vec<&str> = lines.iter().map(|line| line.text.as_str()).collect();
    assert_eq!(rows, ["abcde", "fg"]);
    assert_eq!(
        lines[1].spans,
        [
            TextSpan::Ruby {
                base: "f".to_owned(),
                ruby: "wxyz".to_owned()
            },
            TextSpan::Text("g".to_owned())
        ]
    );
    // `\fR` is kept for the layout and widens the rubies after
    // it: "wx" at 16 pixels a character is 32 wide.
    let lines = wrap_lines(
        &bitmap(),
        &text("abcde\\fR[16]\\r[f,wx]g"),
        64,
        &|_| None,
        1,
    );
    let rows: Vec<&str> = lines.iter().map(|line| line.text.as_str()).collect();
    assert_eq!(rows, ["abcde", "fg"]);
    assert_eq!(
        lines[0].spans.last(),
        Some(&TextSpan::Format(FormatCode::RubyFontSize(16)))
    );
}

#[test]
fn icons_sit_in_the_message_line() {
    // Icon 2 a 12 x 12 red square; icon 7 has no image.
    let red = Color::rgb(255, 0, 0);
    let icons = InlineImages::from([(InlineImage::Icon(2), solid(12, 12, red))]);
    let mut fb = FrameBuffer::new(320, 240);
    render_dialog(&mut fb, &text("A\\i[2]B\\i[7]C"), None, plain_style(&icons));
    // The text starts at (14, 178): 'A', the icon at x 22..34 (the line
    // now 12 tall), then 'B' on the line's bottom and 'C' right after
    // it, the missing icon taking no room.
    assert_eq!(fb.get_pixel(22, 178), Some(red));
    assert_eq!(fb.get_pixel(33, 189), Some(red));
    assert_ne!(fb.get_pixel(34, 178), Some(red));
    let size = |image: &InlineImage| image_size(&icons, image);
    let layout = DialogLayout::new(&bitmap(), 320, 240, &text("A\\i[2]B\\i[7]C"), size).unwrap();
    let glyphs: Vec<(char, i32, i32)> =
        layout.text.glyphs.iter().map(|g| (g.c, g.x, g.y)).collect();
    assert_eq!(glyphs, [('A', 0, 0), ('B', 20, 4), ('C', 28, 4)]);
    assert_eq!(layout.lines, ["ABC"]);
    // An icon never forces a wrap: the line stays whole.
    let raw = format!("{}\\i[2]x", "y".repeat(36));
    let layout = DialogLayout::new(&bitmap(), 320, 240, &text(&raw), size).unwrap();
    assert_eq!(layout.lines, ["y".repeat(36) + "x"]);
    assert_eq!(layout.text.images[0].y, 0);
    // A line raised by an icon pushes the next one down: 12 + 2.
    let layout = DialogLayout::new(&bitmap(), 320, 240, &text("\\i[2]\nz"), size).unwrap();
    assert_eq!(layout.text.glyphs[0].y, 14);
}

/// The distinct line rows of `raw` laid out by the message window on the 8-pixel font.
fn message_rows(raw: &str) -> Vec<i32> {
    let layout = DialogLayout::new(&bitmap(), 320, 240, &text(raw), |_| None).unwrap();
    let mut rows: Vec<i32> = layout.text.glyphs.iter().map(|g| g.y).collect();
    rows.dedup();
    rows
}

#[test]
fn a_space_override_in_a_message_sets_the_pitch_below_its_line() {
    // The default gap is 2 under an 8 pixel line: a pitch of 10.
    assert_eq!(message_rows("a\nb\nc\nd"), [0, 10, 20, 30]);
    // Calibration card C: the override opens the line whose break it changes, and a
    // later one replaces it: 1 -> 2 default, 2 -> 3 by `\space[4]`, 3 -> 4 by `\space[8]`.
    assert_eq!(
        message_rows("a\n\\space[4]b\n\\space[8]c\nd"),
        [0, 10, 22, 38]
    );
}

#[test]
fn a_space_override_survives_the_wrapping_of_its_line() {
    let long = "y".repeat(40);
    let plain = DialogLayout::new(&bitmap(), 320, 240, &text(&long), |_| None).unwrap();
    let raw = format!("\\space[6]{long}\nz");
    let spaced = DialogLayout::new(&bitmap(), 320, 240, &text(&raw), |_| None).unwrap();
    // The line is not wrapped, and the code takes no width.
    assert_eq!(plain.lines, ["y".repeat(40)]);
    assert_eq!(spaced.lines, ["y".repeat(40), "z".to_owned()]);
    let rows = |layout: &DialogLayout| {
        let mut rows: Vec<i32> = layout.text.glyphs.iter().map(|g| g.y).collect();
        rows.dedup();
        rows
    };
    // The break after the code adds its 6.
    assert_eq!(rows(&plain), [0]);
    assert_eq!(rows(&spaced), [0, 14]);
}

#[test]
fn a_pen_move_in_a_message_reaches_the_layout_without_changing_the_wrap() {
    let layout = DialogLayout::new(&bitmap(), 320, 240, &text("a\\mx[5]b"), |_| None).unwrap();
    let glyphs: Vec<(char, i32)> = layout.text.glyphs.iter().map(|g| (g.c, g.x)).collect();
    assert_eq!(glyphs, [('a', 0), ('b', 13)]);
    assert_eq!(layout.lines, ["ab"]);
    // The pen never changes where a line breaks: there is no automatic break.
    let raw = format!("{}\\mx[50]{}", "y".repeat(35), "zz");
    let moved = DialogLayout::new(&bitmap(), 320, 240, &text(&raw), |_| None).unwrap();
    assert_eq!(moved.lines, ["y".repeat(35) + "zz"]);
}

#[test]
fn images_sit_in_the_message_line_like_icons() {
    // `\img` at `\isize[50]`: a 20 x 30 green image drawn 10 x 15 on
    // the line's bottom, after 'A'; it wraps with its width.
    let images = InlineImages::from([(
        InlineImage::File("Picture/face.png".to_owned()),
        solid(20, 30, GREEN),
    )]);
    let raw = "A\\isize[50]\\img[Picture/face.png]B\\img[none.png]";
    let mut fb = FrameBuffer::new(320, 240);
    render_dialog(&mut fb, &text(raw), None, plain_style(&images));
    let size = |image: &InlineImage| image_size(&images, image);
    let layout = DialogLayout::new(&bitmap(), 320, 240, &text(raw), size).unwrap();
    assert_eq!(
        layout.text.images,
        [crate::PlacedImage {
            image: InlineImage::File("Picture/face.png".to_owned()),
            x: 8,
            y: 0,
            width: 10,
            height: 15,
        }]
    );
    // The text starts at (14, 178).
    assert_eq!(fb.get_pixel(22, 178), Some(GREEN));
    assert_eq!(fb.get_pixel(31, 192), Some(GREEN));
    assert_ne!(fb.get_pixel(32, 178), Some(GREEN));
    assert_eq!(layout.text.glyphs[1].x, 18);
}

#[test]
fn the_continue_icon_animates_every_five_frames() {
    let mut icon = ContinueIconState::default();
    assert_eq!(icon.frame(6), 0);
    let frames: Vec<u32> = (0..30)
        .map(|_| {
            icon.step(6);
            icon.frame(6)
        })
        .collect();
    // Counter 1..=29 then 0: frames 0 x 4, 1..=5 x 5 each, then 0.
    let mut expected = vec![0; 4];
    for frame in 1..6 {
        expected.extend([frame; 5]);
    }
    expected.push(0);
    assert_eq!(frames, expected);
    assert_eq!(icon, ContinueIconState::default(), "30-frame period");
    // A single-frame (or zero) icon stays on frame 0.
    icon.step(0);
    assert_eq!(icon.frame(0), 0);
}

#[test]
fn the_continue_icon_is_placed_from_system_variables_2_5_and_6() {
    let at = |window_y: i32, x: i32, y: i32| {
        let placement = ContinueIconPlacement { window_y, x, y };
        continue_icon_position((320, 240), (17, 15), placement)
    };
    // Sys 2 = -1: centered on Sys 5 (160 - 17 / 2), on the bottom.
    assert_eq!(at(-1, 160, 68), (152, 225));
    assert_eq!(at(-1, 40, 0), (32, 225));
    // Sys 2 + Sys 6, within 0..=240 - 15 / 2.
    assert_eq!(at(100, 160, 68), (152, 168));
    assert_eq!(at(200, 160, 68), (152, 233));
    assert_eq!(at(-50, 160, 10), (152, 0));
    // Only -1 is automatic.
    assert_eq!(at(-2, 160, 68), (152, 66));
    // A screen shorter than half the frame: 0.
    let placement = ContinueIconPlacement {
        window_y: 5,
        x: 0,
        y: 0,
    };
    assert_eq!(continue_icon_position((8, 4), (17, 15), placement), (-8, 0));
}

/// A 17 x 90 `Text_Pause` of six 15-pixel frames, frame `n` colored
/// `(n * 40 + 1, 0, 0)`.
fn pause_image() -> Texture {
    let pixels = (0..17 * 90)
        .map(|i: u32| Color::rgb(u8::try_from(i / 17 / 15 * 40 + 1).unwrap(), 0, 0))
        .collect();
    Texture::from_rgba(17, 90, pixels).unwrap()
}

#[test]
fn the_text_pause_frame_is_drawn_while_waiting() {
    let skin = WindowSkin {
        pause: Some(pause_image()),
        pause_frames: 6,
        ..NO_SKIN
    };
    let images = no_images();
    let style = WindowStyle {
        skin: &skin,
        images: &images,
        fonts: fonts(),
        scale: 1,
    };
    let draw = |waiting: Option<ContinueLook>| {
        let mut fb = FrameBuffer::new(320, 240);
        render_dialog(&mut fb, &text("I"), waiting, style);
        fb
    };
    let frame_2 = Color::rgb(81, 0, 0);
    let fb = draw(Some(ContinueLook {
        frame: 2,
        ..WAITING
    }));
    // 17 x 15 at (152, 225), over the window's bottom edge.
    assert_eq!(fb.get_pixel(152, 225), Some(frame_2));
    assert_eq!(fb.get_pixel(168, 239), Some(frame_2));
    assert_ne!(fb.get_pixel(151, 225), Some(frame_2));
    assert_ne!(fb.get_pixel(152, 224), Some(frame_2));
    // No triangle with the image.
    assert_ne!(fb.get_pixel(315 - 6 - 2, 235 - 6), Some(DIALOG_TEXT));
    // Not waiting: no icon.
    assert_ne!(draw(None).get_pixel(152, 225), Some(frame_2));
}

#[test]
fn the_text_pause_frame_scales_with_the_presentation() {
    // at 2 x the 17 x 15 frame is drawn 34 x 30.
    let skin = WindowSkin {
        pause: Some(pause_image()),
        pause_frames: 6,
        ..NO_SKIN
    };
    let images = no_images();
    let style = WindowStyle {
        skin: &skin,
        images: &images,
        fonts: fonts(),
        scale: 2,
    };
    let waiting = ContinueLook {
        placement: ContinueIconPlacement {
            window_y: -1,
            x: 320,
            y: 136,
        },
        frame: 2,
    };
    let mut fb = FrameBuffer::new(640, 480);
    render_dialog(&mut fb, &text("I"), Some(waiting), style);
    let frame_2 = Color::rgb(81, 0, 0);
    // Centered on x 320 by its scaled width, standing on the bottom.
    let painted = |x, y| fb.get_pixel(x, y) == Some(frame_2);
    assert!(painted(303, 450) && painted(336, 479));
    assert!(painted(320, 465));
    assert!(!painted(302, 450) && !painted(337, 450));
    assert!(!painted(303, 449));
}

#[test]
fn the_fallback_indicator_scales_with_the_presentation() {
    let indicator_width = |scale: u32| {
        let size = (320 * scale, 240 * scale);
        let images = no_images();
        let style = WindowStyle {
            scale,
            ..plain_style(&images)
        };
        let draw = |waiting| {
            let mut fb = FrameBuffer::new(size.0, size.1);
            render_dialog(&mut fb, &text("I"), waiting, style);
            fb
        };
        let (with, without) = (draw(Some(WAITING)), draw(None));
        let xs: Vec<u32> = (0..size.1)
            .flat_map(|y| (0..size.0).map(move |x| (x, y)))
            .filter(|&(x, y)| with.get_pixel(x, y) != without.get_pixel(x, y))
            .map(|(x, _)| x)
            .collect();
        xs.iter().max().unwrap() - xs.iter().min().unwrap() + 1
    };
    assert_eq!(indicator_width(1), INDICATOR_SIZE);
    assert_eq!(indicator_width(2), INDICATOR_SIZE * 2);
}

fn options(names: &[&str]) -> Vec<String> {
    names.iter().map(|n| (*n).to_owned()).collect()
}

/// The Sample Game's: automatic, centered on (160, 48), margins 8. Its
/// rows are 2 apart so the layouts below stay small; the Sample Game's
/// own separation of 5 has its own test.
const SAMPLE_PLACEMENT: ChoicePlacement = ChoicePlacement {
    x: -1,
    y: -1,
    center: (160, 48),
    margin: (8, 8),
    separation: 2,
    legacy_tile: None,
};

#[test]
fn the_choice_window_reaches_past_its_text_by_the_margins() {
    let innkeeper = options(&["Full recovery", "Do nothing"]);
    let layout = ChoiceLayout::new(&bitmap(), (320, 240), &innkeeper, 0, SAMPLE_PLACEMENT).unwrap();
    // Text 13 x 8 = 104 by 2 rows (18): left 160 - 52, top 48 - 9.
    assert_eq!((layout.text, layout.text_width), ((108, 47), 104));
    // (X - Sys 26, Y, W + 2 Sys 26, H + 2 Sys 27).
    assert_eq!(layout.window, (100, 39, 120, 34));
    assert_eq!((layout.first, &layout.rows), (0, &innkeeper));
    // The cursor: min(Sys 26, 4) past the text, 3 px above and below.
    assert_eq!(layout.cursor_box(0), ((104, 44), (112, 14)));
    assert_eq!(layout.cursor_box(1), ((104, 54), (112, 14)));
    // Sys 3 centers the text, Sys 4 is its window's top.
    let placed = ChoicePlacement {
        x: 200,
        y: 10,
        margin: (3, 5),
        ..SAMPLE_PLACEMENT
    };
    let layout = ChoiceLayout::new(&bitmap(), (320, 240), &innkeeper, 0, placed).unwrap();
    assert_eq!(layout.window, (145, 10, 110, 28));
    assert_eq!(layout.text, (148, 15));
    assert_eq!(layout.cursor_box(1), ((145, 22), (110, 14)));
    // No margins: the window is the text, the cursor no wider.
    let tight = ChoicePlacement {
        margin: (0, 0),
        ..SAMPLE_PLACEMENT
    };
    let layout = ChoiceLayout::new(&bitmap(), (320, 240), &innkeeper, 0, tight).unwrap();
    assert_eq!(layout.window, (108, 39, 104, 18));
    assert_eq!(layout.cursor_box(0), ((108, 36), (104, 14)));
}

/// The v2 game's placement (data version 2.08): text centered on 310,
/// window top 360, rows 29 apart; the 8-pixel test font stands in for
/// its 20-pixel one.
const LEGACY_PLACEMENT: ChoicePlacement = ChoicePlacement {
    x: 310,
    y: 360,
    center: (320, 170),
    margin: (-999, -999),
    separation: 21,
    legacy_tile: Some(32),
};

#[test]
fn legacy_choice_windows_are_sized_and_placed_from_the_tile_size() {
    // Two rows of 15 characters: 120 px of text. W = 120 + 26,
    // H = 29 + 8 + 26; X = Sys 3 - W / 2, Y = Sys 4, the
    // text at (X + 14, Y + 14) for tile 32.
    let rows = options(&["View the prolog", "Skip the prolog"]);
    let layout = ChoiceLayout::new(&bitmap(), (640, 480), &rows, 0, LEGACY_PLACEMENT).unwrap();
    assert_eq!(layout.window, (237, 360, 146, 63));
    assert_eq!(layout.text, (251, 374));
    assert_eq!(layout.row_pitch, 29, "the second row's text is at y 403");
    // The same window ignores the margin system variables.
    let margins = ChoicePlacement {
        margin: (8, 8),
        ..LEGACY_PLACEMENT
    };
    let same = ChoiceLayout::new(&bitmap(), (640, 480), &rows, 0, margins).unwrap();
    assert_eq!(same.window, layout.window);
    // Sys 3 and 4 at -1 center its text on x = 10 T and put its top at the
    // center's height: X = 10 T - W / 2, Y = 170.
    let centered = ChoicePlacement {
        x: -1,
        y: -1,
        ..LEGACY_PLACEMENT
    };
    let layout = ChoiceLayout::new(&bitmap(), (640, 480), &rows, 0, centered).unwrap();
    assert_eq!(layout.window, (247, 170, 146, 63));
    // At tile 32 the frame is 3 wider and 2 taller than the window.
    assert_eq!(layout.frame, (247, 170, 149, 65));
}

/// The legacy frame of the window (100, 200, 196, 80) at `tile` and `scale`.
fn legacy_frame_of(tile: i32, scale: u32) -> (i32, i32, u32, u32) {
    legacy_frame_rect((100, 200, 196, 80), tile, scale)
}

#[test]
fn legacy_frame_at_tile_32() {
    assert_eq!(legacy_frame_of(32, 1), (100, 200, 199, 82));
    assert_eq!(legacy_frame_of(32, 2), (100, 200, 202, 84));
}

#[test]
fn legacy_frame_at_tile_40() {
    assert_eq!(legacy_frame_of(40, 1), (100, 200, 209, 82));
}

#[test]
fn legacy_frame_at_tile_16() {
    assert_eq!(legacy_frame_of(16, 1), (99, 200, 189, 70));
}

#[test]
fn a_latest_choice_window_is_framed_as_it_is() {
    let rows = options(&["One", "Two"]);
    let placement = ChoicePlacement {
        legacy_tile: None,
        ..LEGACY_PLACEMENT
    };
    let layout = ChoiceLayout::new(&bitmap(), (640, 480), &rows, 0, placement).unwrap();
    assert_eq!(layout.frame, layout.window);
}

/// A 320 x 240 game's placement (tile 16, drawn at 2x): the text centered on
/// 160, its top at 85, rows separated by 9 units that the tile halves.
const SMALL_LEGACY_PLACEMENT: ChoicePlacement = ChoicePlacement {
    x: -1,
    y: -1,
    center: (160, 85),
    margin: (7, 7),
    separation: 9,
    legacy_tile: Some(16),
};

#[test]
fn a_tile_16_legacy_window_is_framed_and_barred_as_game_exe_draws_it() {
    // Drawn at 2x: W = text + 26 * 2, H = rows + 26 * 2, the rows the cell
    // plus 8 apart (9 units -> 4 at tile 16, times the scale); X = 160 *
    // 2 - W / 2 and Y = 85 * 2.
    let rows = options(&[
        "From the start proper",
        "From the opening",
        "From the manual",
    ]);
    let placement = SMALL_LEGACY_PLACEMENT.scaled(2);
    let layout = ChoiceLayout::scaled(&bitmap(), (640, 480), &rows, 0, placement, 2).unwrap();
    let cell = to_i32(layout.text_height);
    assert_eq!(layout.row_pitch, cell + 8);
    let (left, top, width, height) = layout.window;
    assert_eq!(top, 170);
    assert_eq!(left, 320 - to_i32(width) / 2);
    assert_eq!(to_i32(height), 3 * (cell + 8) - 8 + 52);
    // The text sits 2 + 4 T / 10 = 8 logical pixels inside the window.
    assert_eq!(layout.text, (left + 16, top + 16));
    // The frame is 1 pixel (2 drawn) left of it, 7 (14) narrower and 10
    // (20) shorter.
    assert_eq!(
        layout.frame,
        (left - 2, top, width - 14, height - 20),
        "confirmed at tile 16"
    );
    // The bar: left X + 6, right X + W - 15, top Y + 7 (T / 10 * 4 + 1)
    // and the row's height + 9 under it, all doubled.
    let ((bar_left, bar_top), (bar_width, bar_height)) = layout.cursor_box(1);
    let row_top = layout.row_pitch;
    assert_eq!(bar_left, left + 12);
    assert_eq!(to_i32(bar_width), to_i32(width) - 30 - 12);
    assert_eq!(bar_top, top + row_top + 14);
    assert_eq!(to_i32(bar_height), cell + 12 + 6 - 14);
    // The mouse hit rows are the same window's.
    assert_eq!(layout.hit_layout(2).y, 85);
}

#[test]
fn legacy_choice_cursor_bar_follows_the_tile_size() {
    let rows = options(&["View the prolog", "Skip the prolog"]);
    let bar = |tile, row| {
        let placement = ChoicePlacement {
            legacy_tile: Some(tile),
            ..LEGACY_PLACEMENT
        };
        ChoiceLayout::new(&bitmap(), (640, 480), &rows, 0, placement)
            .unwrap()
            .cursor_box(row)
    };
    // Tile 32, window (237, 360, 146, 63): left X + 10, right X + W - 9,
    // top Y + rowTop + 12, bottom Y + rowTop + rowH + 15.
    assert_eq!(bar(32, 0), ((247, 372), (127, 11)));
    assert_eq!(bar(32, 1), ((247, 401), (127, 11)));
    // Tile 40 shifts the top by 16 and the left by 16 instead.
    let wide = ChoicePlacement {
        legacy_tile: Some(40),
        ..LEGACY_PLACEMENT
    };
    let layout = ChoiceLayout::new(&bitmap(), (640, 480), &rows, 0, wide).unwrap();
    assert_eq!(layout.text, (237 + 18, 360 + 18));
    let ((left, top), (_, height)) = layout.cursor_box(0);
    assert_eq!((left - layout.window.0, top - layout.window.1), (16, 16));
    assert_eq!(height, 8 + 16 + 3 - 16);
    // Tile 16 is the one size whose top takes one pixel more.
    let small = ChoicePlacement {
        legacy_tile: Some(16),
        ..LEGACY_PLACEMENT
    };
    let layout = ChoiceLayout::new(&bitmap(), (640, 480), &rows, 0, small).unwrap();
    let ((_, top), (_, height)) = layout.cursor_box(0);
    assert_eq!(top - layout.window.1, 64 / 10 + 1);
    assert_eq!(
        height,
        u32::try_from(8 + 64 / 10 + 3 - (64 / 10 + 1)).unwrap()
    );
}

/// Asserts that `hit` holds exactly the inside of `layout`'s cursor box
/// over shown row `row`, edges excluded (a neighbouring row's box may
/// still hold an edge).
fn assert_hit_matches_cursor_box(
    layout: &ChoiceLayout,
    hit: &wolf_core::ChoiceHitLayout,
    settings: wolf_core::ChoiceHitSettings,
    row: usize,
) {
    let ((left, top), (width, height)) = layout.cursor_box(row);
    let (right, bottom) = (left + to_i32(width), top + to_i32(height));
    let at = |x, y| hit.option_at((x, y), settings);
    let option = layout.first + row;
    // The bottom corners: the row above's box reaches into the top.
    assert_eq!(at(left + 1, bottom - 1), Some(option), "row {row}, inside");
    assert_eq!(at(right - 1, bottom - 1), Some(option), "row {row}, inside");
    assert_ne!(at(left, top + 1), Some(option), "row {row}, left edge");
    assert_ne!(at(right, top + 1), Some(option), "row {row}, right edge");
    assert_ne!(at(left + 1, top), Some(option), "row {row}, top edge");
    assert_ne!(at(left + 1, bottom), Some(option), "row {row}, bottom edge");
}

#[test]
fn the_hit_rows_of_a_modern_window_are_the_cursor_boxes() {
    let innkeeper = options(&["Full recovery", "Do nothing"]);
    let layout = ChoiceLayout::new(&bitmap(), (320, 240), &innkeeper, 0, SAMPLE_PLACEMENT).unwrap();
    let hit = layout.hit_layout(1);
    assert_eq!(hit.form, wolf_core::ChoiceHitForm::Modern);
    assert_eq!((hit.x, hit.y, hit.width), (108, 39, 104));
    let settings = wolf_core::ChoiceHitSettings {
        margin: SAMPLE_PLACEMENT.margin,
        multiplier: 1,
    };
    for row in 0..2 {
        assert_hit_matches_cursor_box(&layout, &hit, settings, row);
    }
}

#[test]
fn the_hit_rows_name_the_options_of_a_scrolled_list() {
    let many: Vec<String> = (0..40).map(|n| format!("Option {n}")).collect();
    let layout = ChoiceLayout::new(&bitmap(), (320, 240), &many, 39, SAMPLE_PLACEMENT).unwrap();
    assert!(layout.first > 0);
    let hit = layout.hit_layout(1);
    assert_eq!(hit.rows.len(), layout.rows.len());
    assert_eq!(hit.rows[0].option, layout.first);
    assert_eq!(hit.rows.last().map(|row| row.option), Some(39));
}

#[test]
fn the_hit_rows_are_in_pixels_of_the_game_screen() {
    // Drawn twice as large, the rows divide back by the scale.
    let innkeeper = options(&["Full recovery", "Do nothing"]);
    let drawn = ChoiceLayout::scaled(
        &bitmap(),
        (640, 480),
        &innkeeper,
        0,
        SAMPLE_PLACEMENT.scaled(2),
        2,
    )
    .unwrap();
    let hit = drawn.hit_layout(2);
    assert_eq!((hit.x, hit.y), (drawn.text.0 / 2, drawn.window.1 / 2));
    assert_eq!(hit.width, to_i32(drawn.text_width) / 2);
    assert_eq!(hit.rows[0].height, to_i32(drawn.text_height) / 2);
    assert_eq!(hit.rows[1].offset, drawn.row_pitch / 2);
}

#[test]
fn the_hit_rows_of_a_legacy_window_follow_its_tile_size() {
    let rows = options(&["View the prolog", "Skip the prolog"]);
    // Tile 32 is the size whose cursor bar the hit box agrees with.
    let layout = ChoiceLayout::new(&bitmap(), (640, 480), &rows, 0, LEGACY_PLACEMENT).unwrap();
    let hit = layout.hit_layout(1);
    assert_eq!(hit.form, wolf_core::ChoiceHitForm::Legacy { tile: 32 });
    assert_eq!(
        (hit.x, hit.y, hit.width),
        (layout.window.0, layout.window.1, to_i32(layout.window.2))
    );
    let settings = wolf_core::ChoiceHitSettings {
        margin: (-999, -999),
        multiplier: 1,
    };
    for row in 0..2 {
        assert_hit_matches_cursor_box(&layout, &hit, settings, row);
    }
}

#[test]
fn the_message_window_rect_holds_everything_the_message_draws() {
    let images = no_images();
    let message = text("A line of the message,\nand a second one.");
    for scale in [1, 2] {
        let style = WindowStyle {
            scale,
            ..plain_style(&images)
        };
        let screen = (320 * scale, 240 * scale);
        let (left, top, width, height) =
            message_window_rect(screen, &message, MessageOrigin::default(), style).unwrap();
        assert!(width > 0 && height > 0);
        let blank = FrameBuffer::new(screen.0, screen.1);
        let mut fb = blank.clone();
        render_message(
            &mut fb,
            &message,
            (None, MessageOrigin::default()),
            None,
            style,
        );
        let mut painted = 0;
        for y in 0..screen.1 {
            for x in 0..screen.0 {
                if fb.get_pixel(x, y) != blank.get_pixel(x, y) {
                    painted += 1;
                    let (x, y) = (to_i32(x), to_i32(y));
                    assert!(
                        (left..left + to_i32(width)).contains(&x)
                            && (top..top + to_i32(height)).contains(&y),
                        "({x}, {y}) is outside {left},{top} {width}x{height} at {scale}x"
                    );
                }
            }
        }
        assert!(painted > 0, "the message draws something");
    }
    // Moving the text moves the box.
    let style = plain_style(&images);
    let at =
        |x, y| message_window_rect((320, 240), &message, MessageOrigin { x, y }, style).unwrap();
    assert!(at(0, 0).1 < at(-1, -1).1);
}

#[test]
fn choices_draw_no_frame_when_the_game_names_no_window_image() {
    let rows = options(&["View the prolog", "Skip the prolog"]);
    let images = no_images();
    let draw = |unnamed: bool| {
        let mut fb = FrameBuffer::new(640, 480);
        let skin = WindowSkin {
            window_unnamed: unnamed,
            ..WindowSkin::default()
        };
        let style = WindowStyle {
            skin: &skin,
            ..plain_style(&images)
        };
        render_choices(
            &mut fb,
            &rows,
            1,
            LEGACY_PLACEMENT,
            style,
            ChoiceLook::default(),
        );
        fb
    };
    // The window starts at (237, 360): its corner and fill are drawn from the
    // fallback frame, unless the game's Choice Window row is empty.
    assert_eq!(draw(false).get_pixel(237, 360), Some(WINDOW_OUTER));
    let bare = draw(true);
    assert_eq!(bare.get_pixel(237, 360), Some(Color::BLACK));
    assert_eq!(bare.get_pixel(238, 361), Some(Color::BLACK));
    assert_eq!(bare.get_pixel(240, 365), Some(Color::BLACK));
}

#[test]
fn legacy_choices_draw_the_cursor_over_the_bar() {
    let mut fb = FrameBuffer::new(640, 480);
    let rows = options(&["View the prolog", "Skip the prolog"]);
    let images = no_images();
    let style = plain_style(&images);
    render_choices(
        &mut fb,
        &rows,
        1,
        LEGACY_PLACEMENT,
        style,
        ChoiceLook::default(),
    );
    // The window starts at (237, 360); row 1's bar is (247, 401) to
    // (373, 411) inclusive and the row above has none.
    let fill = WINDOW_FILL.blend_over(Color::BLACK);
    let highlight = CHOICE_HIGHLIGHT.blend_over(fill);
    assert_eq!(fb.get_pixel(237, 360), Some(WINDOW_OUTER));
    assert_eq!(fb.get_pixel(247, 401), Some(highlight));
    assert_eq!(fb.get_pixel(373, 411), Some(highlight));
    assert_eq!(fb.get_pixel(246, 401), Some(fill));
    assert_eq!(fb.get_pixel(374, 401), Some(fill));
    assert_eq!(fb.get_pixel(247, 372), Some(fill), "row 0 is not marked");
}

#[test]
fn choices_scroll_and_truncate() {
    let seven = options(&["a", "b", "c", "d", "e", "f", "g"]);
    // 50 - 16 px: room for 3 rows (28 px); the cursor's row is the last
    // one shown.
    let layout = ChoiceLayout::new(&bitmap(), (320, 50), &seven, 5, SAMPLE_PLACEMENT).unwrap();
    assert_eq!((layout.first, layout.rows), (3, options(&["d", "e", "f"])));
    let first = |cursor| {
        ChoiceLayout::new(&bitmap(), (320, 50), &seven, cursor, SAMPLE_PLACEMENT)
            .unwrap()
            .first
    };
    assert_eq!(first(0), 0);
    // (320 - 16) / 8 = 38 columns.
    let long = vec!["x".repeat(100)];
    let layout = ChoiceLayout::new(&bitmap(), (320, 240), &long, 0, SAMPLE_PLACEMENT).unwrap();
    assert_eq!((layout.window.0, layout.window.2), (0, 320));
    assert_eq!(layout.rows[0].len(), 38);
    let none = |screen, options: &[String]| {
        ChoiceLayout::new(&bitmap(), screen, options, 0, SAMPLE_PLACEMENT).is_none()
    };
    assert!(none((320, 10), &seven));
    assert!(none((320, 240), &[]));
    assert!(none((20, 240), &seven));
}

/// Count of `color` pixels in `fb` between rows `top..bottom`.
fn pixels_of(fb: &FrameBuffer, color: Color, (top, bottom): (u32, u32)) -> usize {
    (top..bottom)
        .flat_map(|y| (0..fb.width).map(move |x| (x, y)))
        .filter(|&(x, y)| fb.get_pixel(x, y) == Some(color))
        .count()
}

#[test]
fn a_choice_option_without_a_color_code_takes_row_zero_of_the_text_colors() {
    let ink = Color::rgb(40, 40, 60);
    let skin = WindowSkin {
        text_colors: vec![ink],
        ..NO_SKIN
    };
    let images = no_images();
    let rows = options(&["Aaaa"]);
    let draw = |skin: &WindowSkin| {
        let style = WindowStyle {
            skin,
            images: &images,
            fonts: fonts(),
            scale: 1,
        };
        let mut fb = FrameBuffer::new(320, 240);
        let look = ChoiceLook {
            cursor_shown: false,
            ..ChoiceLook::default()
        };
        render_choices(&mut fb, &rows, 0, SAMPLE_PLACEMENT, style, look);
        fb
    };
    let layout = ChoiceLayout::new(&bitmap(), (320, 240), &rows, 0, SAMPLE_PLACEMENT).unwrap();
    let band = (
        layout.text.1 as u32,
        layout.text.1 as u32 + layout.text_height,
    );
    let dark = draw(&skin);
    assert!(pixels_of(&dark, ink, band) > 0, "drawn in row 0");
    assert_eq!(pixels_of(&dark, DIALOG_TEXT, band), 0, "not in white");
    // A game without the table keeps white.
    let plain = draw(&NO_SKIN);
    assert!(pixels_of(&plain, DIALOG_TEXT, band) > 0);
}

#[test]
fn a_choice_row_with_an_image_makes_room_for_it_and_draws_it_after_its_text() {
    let marker = Color::rgb(255, 128, 0);
    let image = InlineImage::File("Marker.png".to_owned());
    let mut images = no_images();
    images.insert(image.clone(), solid(10, 8, marker));
    let skin = NO_SKIN;
    let style = WindowStyle {
        skin: &skin,
        images: &images,
        fonts: fonts(),
        scale: 1,
    };
    let rows = options(&["Home", "Shop"]);
    let on_first = vec![vec![ChoiceImage {
        at: 4,
        image: image.clone(),
    }]];
    let plain = ChoiceLayout::new(&bitmap(), (320, 240), &rows, 0, SAMPLE_PLACEMENT).unwrap();
    let widths = choice_image_widths(&on_first, style);
    assert_eq!(widths, [10]);
    let layout = ChoiceLayout::scaled_with_images(
        &bitmap(),
        (320, 240),
        &rows,
        (&widths, &[]),
        0,
        SAMPLE_PLACEMENT,
        1,
    )
    .unwrap();
    assert_eq!(
        layout.text_width,
        plain.text_width + 10,
        "the window holds the image"
    );
    let mut fb = FrameBuffer::new(320, 240);
    let look = ChoiceLook {
        cursor_shown: false,
        ..ChoiceLook::default()
    };
    render_choices_with_images(
        &mut fb,
        (&rows, &[], &on_first),
        0,
        SAMPLE_PLACEMENT,
        style,
        look,
    );
    let first = (
        layout.text.1 as u32,
        layout.text.1 as u32 + layout.text_height,
    );
    let second = (
        first.0 + layout.row_pitch as u32,
        first.1 + layout.row_pitch as u32,
    );
    assert_eq!(
        pixels_of(&fb, marker, first),
        10 * 8,
        "the image, whole, on its row"
    );
    assert_eq!(pixels_of(&fb, marker, second), 0, "and on no other");
    // It starts where the text ends.
    let text_end = layout.text.0 + bitmap().text_width(0, "Home", layout.text_height as i32);
    let leftmost = (first.0..first.1)
        .flat_map(|y| (0..fb.width).map(move |x| (x, y)))
        .filter(|&(x, y)| fb.pixels[(y * fb.width + x) as usize] == marker)
        .map(|(x, _)| x as i32)
        .min();
    assert_eq!(leftmost, Some(text_end));
}

#[test]
fn a_choice_row_with_a_color_draws_its_glyphs_in_it_and_the_next_row_in_the_default() {
    let red = Color::rgb(255, 0, 0);
    let green = Color::rgb(0, 200, 0);
    let skin = WindowSkin {
        text_colors: vec![DIALOG_TEXT, green, red],
        ..NO_SKIN
    };
    let images = no_images();
    let style = WindowStyle {
        skin: &skin,
        images: &images,
        fonts: fonts(),
        scale: 1,
    };
    let rows = options(&["Aaaa", "Bbbb"]);
    let layout = ChoiceLayout::new(&bitmap(), (320, 240), &rows, 0, SAMPLE_PLACEMENT).unwrap();
    let (first, second) = (
        (
            layout.text.1 as u32,
            layout.text.1 as u32 + layout.text_height,
        ),
        (
            layout.text.1 as u32 + layout.row_pitch as u32,
            layout.text.1 as u32 + layout.row_pitch as u32 + layout.text_height,
        ),
    );
    let draw = |colors: &[Vec<ChoiceColor>]| {
        let mut fb = FrameBuffer::new(320, 240);
        let look = ChoiceLook {
            cursor_shown: false,
            ..ChoiceLook::default()
        };
        render_choices_colored(&mut fb, (&rows, colors), 0, SAMPLE_PLACEMENT, style, look);
        fb
    };
    let plain = draw(&[]);
    let drawn = pixels_of(&plain, DIALOG_TEXT, first);
    assert!(drawn > 0);
    assert_eq!(pixels_of(&plain, red, first), 0);
    // `\c[2]Aaaa` and a plain second row.
    let painted = draw(&[vec![ChoiceColor { from: 0, row: 2 }]]);
    assert_eq!(pixels_of(&painted, red, first), drawn, "all glyph pixels");
    assert_eq!(pixels_of(&painted, DIALOG_TEXT, first), 0);
    assert_eq!(pixels_of(&painted, red, second), 0, "the next row");
    assert_eq!(
        pixels_of(&painted, DIALOG_TEXT, second),
        pixels_of(&plain, DIALOG_TEXT, second)
    );
    // A color holds up to the next code: `A\c[1]aa\c[0]a`.
    let runs = vec![
        ChoiceColor { from: 1, row: 1 },
        ChoiceColor { from: 3, row: 0 },
    ];
    let mixed = draw(&[runs]);
    let (white, others) = (
        pixels_of(&mixed, DIALOG_TEXT, first),
        pixels_of(&mixed, green, first),
    );
    assert!(white > 0 && others > 0);
    assert_eq!(white + others, drawn, "no glyph pixel moved or was lost");
    // Colors change no pixel but the glyphs': the layout and the plain frame agree elsewhere.
    let no_text = |fb: &FrameBuffer| {
        fb.pixels
            .iter()
            .filter(|&&p| p != DIALOG_TEXT && p != red && p != green)
            .count()
    };
    assert_eq!(no_text(&plain), no_text(&painted));
}

#[test]
fn draws_choices_with_the_cursor_row_marked() {
    let mut fb = FrameBuffer::new(320, 240);
    let innkeeper = options(&["Full recovery", "Do nothing"]);
    let images = no_images();
    let style = plain_style(&images);
    let look = ChoiceLook::default();
    render_choices(&mut fb, &innkeeper, 0, SAMPLE_PLACEMENT, style, look);
    let fill = WINDOW_FILL.blend_over(Color::BLACK);
    let highlight = CHOICE_HIGHLIGHT.blend_over(fill);
    assert_eq!(fb.get_pixel(100, 39), Some(WINDOW_OUTER));
    assert_eq!(fb.get_pixel(219, 72), Some(WINDOW_OUTER));
    assert_eq!(fb.get_pixel(101, 40), Some(WINDOW_INNER));
    // Row 0's cursor box (104..216, 44..58) is highlighted, row 1 not.
    assert_eq!(fb.get_pixel(104, 44), Some(highlight));
    assert_eq!(fb.get_pixel(215, 57), Some(highlight));
    assert_eq!(fb.get_pixel(103, 44), Some(fill));
    assert_eq!(fb.get_pixel(104, 58), Some(fill));
    // 'F' row 0 is 0x7F: columns 0..=6 from the text's left at y 47.
    assert_eq!(fb.get_pixel(108, 47), Some(DIALOG_TEXT));
    // Nothing to show: nothing drawn.
    let mut fb = FrameBuffer::new(320, 240);
    render_choices(&mut fb, &[], 0, SAMPLE_PLACEMENT, style, look);
    assert!(fb.pixels.iter().all(|&p| p == Color::BLACK));
}

#[test]
fn choices_fade_in_before_the_cursor_shows() {
    let innkeeper = options(&["Full recovery", "Do nothing"]);
    let images = no_images();
    let mut fb = FrameBuffer::new(320, 240);
    let look = ChoiceLook {
        opacity: 128,
        cursor_shown: false,
        ..ChoiceLook::default()
    };
    render_choices(
        &mut fb,
        &innkeeper,
        0,
        SAMPLE_PLACEMENT,
        plain_style(&images),
        look,
    );
    let faded = |color: Color, alpha: u8| Color { a: alpha, ..color }.blend_over(Color::BLACK);
    assert_eq!(fb.get_pixel(100, 39), Some(faded(WINDOW_OUTER, 128)));
    // 204 x 128 / 255 = 102; no highlight under the hidden cursor.
    assert_eq!(fb.get_pixel(104, 44), Some(faded(WINDOW_FILL, 102)));
    // The text does not fade with the window.
    assert_eq!(fb.get_pixel(108, 47), Some(DIALOG_TEXT));
    // Opacity 0 (windowless choices, system variable 14 = 0): no
    // window, but the text stays at full opacity and a cursor still
    // shows.
    let mut fb = FrameBuffer::new(320, 240);
    let look = ChoiceLook {
        opacity: 0,
        ..ChoiceLook::default()
    };
    render_choices(
        &mut fb,
        &innkeeper,
        1,
        SAMPLE_PLACEMENT,
        plain_style(&images),
        look,
    );
    assert_eq!(fb.get_pixel(100, 39), Some(Color::BLACK));
    // Left of the glyphs, which are now drawn over the highlight.
    assert_eq!(
        fb.get_pixel(104, 57),
        Some(CHOICE_HIGHLIGHT.blend_over(Color::BLACK))
    );
    // Row 0's 'F' (0x7F at columns 0..=6) is drawn without a window.
    assert_eq!(
        fb.get_pixel(108, 47),
        Some(DIALOG_TEXT),
        "choice text ignores the window's opacity"
    );
}

#[test]
fn the_choice_fade_rises_by_64_and_falls_by_60() {
    let mut fade = ChoiceFade::default();
    let steps = |fade: &mut ChoiceFade, open: bool, n: usize| -> Vec<(u8, bool)> {
        (0..n)
            .map(|_| {
                fade.step(open, 1);
                (fade.opacity(), fade.cursor_shown())
            })
            .collect()
    };
    assert_eq!(
        steps(&mut fade, true, 5),
        [
            (64, false),
            (128, false),
            (192, false),
            (255, true),
            (255, true)
        ]
    );
    let falling: Vec<u8> = steps(&mut fade, false, 6).iter().map(|s| s.0).collect();
    assert_eq!(falling, [195, 135, 75, 15, 0, 0]);
    // Choices opening again within the fall start where it got to.
    steps(&mut fade, true, 4);
    steps(&mut fade, false, 2);
    assert_eq!(steps(&mut fade, true, 1), [(199, false)]);
    // System variable 14 at 0 when they open: no window, no fade, and
    // the cursor at once; a change while they are open waits for the
    // next opening, and values other than 0 and 1 keep the setting.
    let mut hidden = ChoiceFade::default();
    hidden.step(true, 1);
    hidden.step(false, 1);
    hidden.step(true, 0);
    assert_eq!((hidden.opacity(), hidden.cursor_shown()), (0, true));
    hidden.step(true, 1);
    assert_eq!((hidden.opacity(), hidden.cursor_shown()), (0, true));
    hidden.step(false, 1);
    hidden.step(true, 2);
    assert_eq!((hidden.opacity(), hidden.cursor_shown()), (0, true));
    hidden.step(false, 1);
    hidden.step(true, 1);
    assert_eq!((hidden.opacity(), hidden.cursor_shown()), (64, false));
}

#[test]
fn the_cursor_image_covers_the_selected_row() {
    // Two 12 x 12 frames: red over blue.
    let (red, blue) = (Color::rgb(200, 0, 0), Color::rgb(0, 0, 200));
    let mut pixels = vec![red; 144];
    pixels.extend(vec![blue; 144]);
    let skin = WindowSkin {
        cursor: Some(Texture::from_rgba(12, 24, pixels).unwrap()),
        cursor_frames: 2,
        ..NO_SKIN
    };
    let images = no_images();
    let style = WindowStyle {
        skin: &skin,
        images: &images,
        fonts: fonts(),
        scale: 1,
    };
    let innkeeper = options(&["Full recovery", "Do nothing"]);
    let draw = |cursor: CursorLook| {
        let mut fb = FrameBuffer::new(320, 240);
        let look = ChoiceLook {
            cursor,
            ..ChoiceLook::default()
        };
        render_choices(&mut fb, &innkeeper, 0, SAMPLE_PLACEMENT, style, look);
        fb
    };
    // Row 0's cursor box spans x 104..216, y 44..58.
    let fill = WINDOW_FILL.blend_over(Color::BLACK);
    let fb = draw(CursorLook::default());
    assert_eq!(fb.get_pixel(104, 44), Some(red));
    assert_eq!(fb.get_pixel(215, 57), Some(red));
    assert_eq!(fb.get_pixel(103, 44), Some(fill));
    assert_eq!(fb.get_pixel(104, 58), Some(fill));
    // The second frame, at the pulse's opacity, added.
    let fb = draw(CursorLook {
        frame: 1,
        ..CursorLook::default()
    });
    assert_eq!(fb.get_pixel(105, 45), Some(blue));
    let fb = draw(CursorLook {
        opacity: 185,
        frame: 1,
        additive: false,
    });
    assert_eq!(
        fb.get_pixel(105, 45),
        Some(Color::rgba(0, 0, 200, 185).blend_over(fill))
    );
    let fb = draw(CursorLook {
        opacity: 255,
        frame: 1,
        additive: true,
    });
    assert_eq!(
        fb.get_pixel(105, 45).map(|c| (c.r, c.b)),
        Some((0, 200 + fill.b))
    );
}

#[test]
fn the_cursor_pulses_and_steps_its_frames() {
    let mut pulse = CursorPulse::default();
    assert_eq!((pulse.opacity(), pulse.frame(2)), (255, 0));
    pulse.step(2);
    assert_eq!(pulse.opacity(), 252);
    // Phase 69 after 23 frames: the faintest but one; then back up.
    for _ in 1..23 {
        pulse.step(2);
    }
    assert_eq!(pulse.opacity(), 186);
    pulse.step(2);
    assert_eq!(pulse.opacity(), 187);
    // 24 frames: counter 24 % 10 = 4, frame 0; frame 1 from counter 5.
    assert_eq!(pulse.frame(2), 0);
    pulse.step(2);
    assert_eq!(pulse.frame(2), 1);
    // One frame: always 0.
    assert_eq!(CursorPulse::default().frame(0), 0);
}

#[test]
fn text_entry_box_shows_the_text_and_scrolls_to_the_cursor() {
    let mut fb = FrameBuffer::new(120, 80);
    render_text_entry(
        &mut fb,
        &bitmap(),
        "Enter: OK",
        "abc",
        3,
        Preedit::default(),
        true,
        &NO_SKIN,
        1,
    );
    let height = 2 * line_height_px(&bitmap(), 1) + 2 * DIALOG_PADDING;
    let top = 80 - DIALOG_MARGIN - height;
    // The box sits at the bottom, over the margin's width.
    assert_eq!(fb.get_pixel(DIALOG_MARGIN, top), Some(WINDOW_OUTER));
    assert_eq!(fb.get_pixel(DIALOG_MARGIN, top - 1), Some(Color::BLACK));
    // The cursor bar after the third character.
    let cursor_x = DIALOG_MARGIN + DIALOG_PADDING + 3 * GLYPH_SIZE;
    let line_y = top + DIALOG_PADDING + line_height_px(&bitmap(), 1) + 1;
    assert_eq!(fb.get_pixel(cursor_x, line_y + 2), Some(DIALOG_TEXT));
    // A long text scrolls: the cursor stays inside the box.
    let mut long = FrameBuffer::new(120, 80);
    let text = "x".repeat(40);
    render_text_entry(
        &mut long,
        &bitmap(),
        "",
        &text,
        40,
        Preedit::default(),
        true,
        &NO_SKIN,
        1,
    );
    let columns = (120 - 2 * (DIALOG_MARGIN + DIALOG_PADDING)) / GLYPH_SIZE;
    let last_x = DIALOG_MARGIN + DIALOG_PADDING + (columns - 1) * GLYPH_SIZE;
    assert_eq!(long.get_pixel(last_x, line_y + 2), Some(DIALOG_TEXT));
}

#[test]
fn text_entry_underlines_the_composition_at_the_cursor() {
    let mut fb = FrameBuffer::new(160, 80);
    // "ab" typed, "かな" being composed after it; the second kana is the selected clause.
    let preedit = Preedit {
        text: "かな",
        selected: Some((3, 6)),
    };
    render_text_entry(&mut fb, &bitmap(), "", "ab", 2, preedit, true, &NO_SKIN, 1);
    let height = 2 * line_height_px(&bitmap(), 1) + 2 * DIALOG_PADDING;
    let top = 80 - DIALOG_MARGIN - height;
    let line_y = top + DIALOG_PADDING + line_height_px(&bitmap(), 1) + 1;
    let left = DIALOG_MARGIN + DIALOG_PADDING;
    let (under, below) = (line_y + GLYPH_SIZE, line_y + GLYPH_SIZE + 1);
    let at = |column: u32, y: u32| fb.get_pixel(left + column * GLYPH_SIZE + 1, y);
    // Nothing under the typed text.
    assert_ne!(at(0, under), Some(DIALOG_TEXT));
    assert_ne!(at(1, under), Some(DIALOG_TEXT));
    // One line under the first kana, two under the selected one.
    assert_eq!(at(2, under), Some(DIALOG_TEXT));
    assert_ne!(at(2, below), Some(DIALOG_TEXT));
    assert_eq!(at(3, under), Some(DIALOG_TEXT));
    assert_eq!(at(3, below), Some(DIALOG_TEXT));
    // None past the composition.
    assert_ne!(at(4, under), Some(DIALOG_TEXT));
    // The bar stands at the selection, not at the end of the text.
    assert_eq!(
        fb.get_pixel(left + 3 * GLYPH_SIZE, line_y + 2),
        Some(DIALOG_TEXT)
    );
    // A composition wider than the box stays inside it.
    let mut narrow = FrameBuffer::new(60, 80);
    let long = "かな".repeat(20);
    let preedit = Preedit {
        text: &long,
        selected: None,
    };
    render_text_entry(
        &mut narrow,
        &bitmap(),
        "",
        "",
        0,
        preedit,
        false,
        &NO_SKIN,
        1,
    );
    let right = 60 - DIALOG_MARGIN - DIALOG_PADDING;
    assert_ne!(narrow.get_pixel(right + 1, under), Some(DIALOG_TEXT));
}

#[test]
fn windows_scale_with_the_base_font_size() {
    // Sample Game defaults: 16-pixel text, 18 pixels a line; the box is
    // at least three lines and a padding on each side tall.
    let fonts = FontEngine::new();
    assert_eq!(line_height(&fonts), 18);
    let layout = DialogLayout::plain(&fonts, 320, 240, "Welcome!").unwrap();
    assert_eq!(layout.height, 3 * 18 + 2 * DIALOG_PADDING);
    // No automatic wrap, whatever the glyph width.
    let long = "x".repeat(40);
    let layout = DialogLayout::plain(&fonts, 320, 240, &long).unwrap();
    let lengths: Vec<usize> = layout.lines.iter().map(String::len).collect();
    assert_eq!(lengths, [40]);
}

#[test]
fn proportional_fonts_do_not_wrap() {
    let fonts = vector_fonts();
    // Wide or narrow glyphs, the line stays whole.
    let wide = DialogLayout::plain(&fonts, 320, 240, &"m".repeat(30)).unwrap();
    assert_eq!(wide.lines, ["m".repeat(30)]);
    let narrow = DialogLayout::plain(&fonts, 320, 240, &"i".repeat(50)).unwrap();
    assert_eq!(narrow.lines, ["i".repeat(50)]);
}

#[test]
fn font_size_codes_never_make_the_message_wrap() {
    let fonts = vector_fonts();
    let wrapped = |raw: &str| {
        // From the screen's top, where tall lines fit.
        let top = MessageOrigin { x: -1, y: 0 };
        let layout =
            DialogLayout::anchored(&fonts, (320, 240), &text(raw), |_| None, (1, top)).unwrap();
        let sizes: Vec<i32> = layout.text.glyphs.iter().map(|g| g.size).collect();
        (layout.lines, sizes)
    };
    let (lines, sizes) = wrapped(&format!("\\f[32]{}", "i".repeat(40)));
    assert_eq!(lines, ["i".repeat(40)]);
    assert!(sizes.iter().all(|&size| size == 32), "{sizes:?}");
    // Relative: 16 + 16, from the point it is written.
    let (lines, sizes) = wrapped(&format!("{}\\f+[16]{}", "i".repeat(10), "i".repeat(30)));
    assert_eq!(lines, ["i".repeat(40)]);
    assert_eq!((sizes[9], sizes[10]), (16, 32));
    // The size is the same in a row wrapped under it, and clamps at 4.
    let (_, sizes) = wrapped(&format!("\\f+[-99]{}", "i".repeat(3)));
    assert_eq!(sizes, [4, 4, 4]);
}

#[test]
fn style_codes_survive_wrapping_and_reach_the_drawn_glyphs() {
    let fonts = vector_fonts();
    let raw = format!("\\wE[2]\\cS[1]\\A-{}", "m".repeat(30));
    let layout = DialogLayout::new(&fonts, 320, 240, &text(&raw), |_| None).unwrap();
    assert_eq!(layout.lines.len(), 1);
    let last = layout.text.glyphs.last().unwrap().style;
    assert_eq!(
        (last.border_width, last.shadow_color, last.smooth),
        (2, 1, false)
    );

    let images = no_images();
    let style = WindowStyle {
        skin: &PLAIN_SKIN,
        images: &images,
        fonts: &fonts,
        scale: 1,
    };
    let draw = |raw: &str| {
        let mut fb = FrameBuffer::new(320, 240);
        fb.clear(GREEN);
        render_dialog(&mut fb, &text(raw), None, style);
        fb
    };
    let (plain, bordered) = (draw("m"), draw("\\wE[3]m"));
    let layout = DialogLayout::plain(&fonts, 320, 240, "m").unwrap();
    let (left, top) = (layout.x + DIALOG_PADDING, layout.y + DIALOG_PADDING + 1);
    // 'm' at 16 puts ink from about x = 1.6 into its cell, which three
    // pixels of border push in by three; the border darkens the scene's
    // green just left of the ink.
    let at = |fb: &FrameBuffer| fb.get_pixel(left + 3, top + 8).unwrap();
    assert!(
        at(&bordered).g < at(&plain).g,
        "{:?} {:?}",
        at(&bordered),
        at(&plain)
    );
}

#[test]
fn a_scaled_window_scales_margins_padding_and_the_font() {
    let fonts = vector_fonts();
    // 'a' is 8 pixels at 16 and 16 at 32: 36 of them fit the 584
    // pixels of text.
    let line = "a".repeat(36);
    let wide = DialogLayout::scaled(&fonts, 640, 480, &text(&line), |_| None, 2).unwrap();
    assert_eq!(wide.lines, [line]);
    let over = "a".repeat(37);
    let wrapped = DialogLayout::scaled(&fonts, 640, 480, &text(&over), |_| None, 2).unwrap();
    assert_eq!(wrapped.lines, [over]);
    // Lines are the 32-pixel font and a spacing of 4 apart: three of
    // them and the padding, the text starting 124 pixels above the
    // bottom.
    assert_eq!(
        (wide.x, wide.y, wide.width, wide.height),
        (16, 480 - 124 - 13, 608, 3 * 36 + 24)
    );
    assert!(wide.text.glyphs.iter().all(|glyph| glyph.size == 32));
    assert_eq!(wrapped.text.glyphs[36].y, 0, "still the first line");
    // At scale 1 it is the layout it always was.
    let one = DialogLayout::scaled(&fonts, 320, 240, &text("a"), |_| None, 1).unwrap();
    assert_eq!(
        one,
        DialogLayout::new(&fonts, 320, 240, &text("a"), |_| None).unwrap()
    );
    assert!(one.text.glyphs.iter().all(|glyph| glyph.size == 16));
}

#[test]
fn message_text_starts_at_system_variables_1_and_2() {
    // CE 63 of the Sample Game: Sys 1 = 20, Sys 2 = 172 at 2x already
    // are the exact text origin, so the text starts at (40, 344), 584
    // wide.
    let fonts = vector_fonts();
    let anchored = |raw: &str, x, y| {
        let origin = MessageOrigin { x, y };
        DialogLayout::anchored(&fonts, (640, 480), &text(raw), |_| None, (2, origin)).unwrap()
    };
    let set = anchored("a", 20, 172);
    let (text_x, text_y) = (set.x + 12, set.y + 12 + 1);
    assert_eq!((text_x, text_y, set.width - 24), (40, 344, 584));
    // -1 centers the text and puts it 124 pixels above the bottom.
    let unset = anchored("a", -1, -1);
    assert_eq!((unset.x + 12, unset.y + 13), (28, 356));
    // The number of lines does not move the text.
    assert_eq!(anchored("a\nb\nc", 20, 172).y, set.y);
}

#[test]
fn positioned_message_origin_has_zero_inset_at_scale_1_and_scale_2() {
    let fonts = vector_fonts();
    let origin_of = |screen, scale, x, y| {
        let origin = MessageOrigin { x, y };
        let layout =
            DialogLayout::anchored(&fonts, screen, &text("a"), |_| None, (scale, origin)).unwrap();
        (layout.x + 6 * scale, layout.y + 6 * scale + 1)
    };
    assert_eq!(origin_of((640, 480), 1, 200, 335), (200, 335));
    assert_eq!(origin_of((960, 720), 1, 45, 48), (45, 48));
    assert_eq!(origin_of((640, 480), 2, 20, 172), (40, 344));
    assert_eq!(origin_of((640, 480), 2, -1, -1).1, 480 - 62 * 2);
}

#[test]
fn message_text_never_wraps_at_any_screen_width() {
    // Game.exe's message window has its wrap flag at 0: 60 characters stay on one line on a
    // 320 wide screen and on a 640 wide one alike.
    let fonts = vector_fonts();
    let top = MessageOrigin { x: -1, y: 0 };
    let first_line = |screen: (u32, u32), scale| {
        let layout = DialogLayout::anchored(
            &fonts,
            screen,
            &text(&"m".repeat(60)),
            |_| None,
            (scale, top),
        )
        .unwrap();
        (layout.lines.len(), layout.lines[0].chars().count())
    };
    assert_eq!(first_line((320, 240), 1), (1, 60));
    assert_eq!(first_line((640, 480), 1), (1, 60));
}

#[test]
fn an_800_by_600_intro_line_is_not_broken_mid_word() {
    // The 800 x 600 intro line of a game that once broke as "th" / "at..." and "sneak" / " in.":
    // only the explicit newline breaks it.
    let fonts = FontEngine::new();
    let line = "Even if the government permits it...no, because of that...";
    let anchored = |raw: &str| {
        DialogLayout::anchored(
            &fonts,
            (800, 600),
            &text(raw),
            |_| None,
            (1, MessageOrigin::default()),
        )
        .unwrap()
    };
    assert_eq!(anchored(line).lines, [line]);
    let two = format!("{line}\nsneak in.");
    assert_eq!(anchored(&two).lines, [line, "sneak in."]);
}

#[test]
fn size_codes_and_images_scale_with_the_window() {
    let fonts = vector_fonts();
    let size = |image: &InlineImage| match image {
        InlineImage::Icon(_) => Some((12, 12)),
        _ => None,
    };
    let layout =
        |raw: &str, scale| DialogLayout::scaled(&fonts, 640, 480, &text(raw), size, scale).unwrap();
    // `\f[24]` is 24 logical pixels: 48 at scale 2; `\f+` adds
    // logical pixels to the logical size.
    let sizes = |raw: &str, scale| -> Vec<i32> {
        layout(raw, scale)
            .text
            .glyphs
            .iter()
            .map(|g| g.size)
            .collect()
    };
    assert_eq!(sizes("a\\f[24]b\\f+[4]c", 2), [32, 48, 56]);
    assert_eq!(sizes("a\\f[24]b\\f+[4]c", 1), [16, 24, 28]);
    // The clamp is on the logical size.
    assert_eq!(sizes("\\f[200]a\\f[1]b", 2), [256, 8]);
    // Icons are drawn as much larger as the text around them.
    let icon = layout("\\i[2]", 2).text.images[0].clone();
    assert_eq!((icon.width, icon.height), (24, 24));
    // Letter spacing and line spacing are logical pixels, too.
    // (The dialog drops these codes when it wraps; the layout keeps them.)
    let spaced = layout_with_images_scaled(&fonts, &text("\\-[3]ab\\space[5]\nc"), |_| None, 2);
    assert_eq!(spaced.glyphs[1].x, 16 - 2 * 3);
    assert_eq!(spaced.glyphs[2].y, 32 + 2 * 5);
}

#[test]
fn placements_scale_their_positions_but_keep_the_automatic_markers() {
    let choice = ChoicePlacement {
        x: -1,
        y: 70,
        center: (160, 120),
        margin: (8, 6),
        separation: 5,
        legacy_tile: Some(32),
    }
    .scaled(2);
    assert_eq!(
        choice,
        ChoicePlacement {
            x: -1,
            y: 140,
            center: (320, 240),
            margin: (16, 12),
            // The separation is in units, not pixels: the layout turns
            // it into pixels with the draw multiplier.
            separation: 5,
            legacy_tile: Some(32),
        }
    );
    let icon = ContinueIconPlacement {
        window_y: -1,
        x: 160,
        y: 68,
    }
    .scaled(2);
    assert_eq!(
        icon,
        ContinueIconPlacement {
            window_y: -1,
            x: 320,
            y: 136,
        }
    );
    assert_eq!(ChoicePlacement { x: 5, ..choice }.scaled(1).x, 5);
}

#[test]
fn each_choice_row_is_as_tall_as_its_own_largest_size() {
    // The options are one text with a height per row: only the row with `\f[24]` is taller.
    let fonts = vector_fonts();
    let names = options(&["a", "b", "c"]);
    let big = [ChoiceStyle {
        from: 0,
        font: None,
        size: Some(24),
    }];
    let styles = [Vec::new(), big.to_vec(), Vec::new()];
    let layout = ChoiceLayout::scaled_with_images(
        &fonts,
        (320, 240),
        &names,
        (&[], &styles),
        0,
        SAMPLE_PLACEMENT,
        1,
    )
    .unwrap();
    let gap = layout.row_pitch - to_i32(layout.text_height);
    assert_eq!(
        layout.row_boxes,
        [(0, 16), (16 + gap, 24), (16 + gap + 24 + gap, 16)]
    );
    assert_eq!(layout.text_height, 24, "the tallest row");
    let ((_, y), (_, h)) = layout.cursor_box(2);
    assert_eq!((y, h), (layout.text.1 - 3 + 16 + gap + 24 + gap, 16 + 6));
}

#[test]
fn scaled_choices_use_the_scaled_font_pitch_and_center() {
    let fonts = vector_fonts();
    let names = options(&["mm", "iiii"]);
    let placement = SAMPLE_PLACEMENT.scaled(2);
    let layout = ChoiceLayout::scaled(&fonts, (640, 480), &names, 0, placement, 2).unwrap();
    // 32-pixel text, 36 apart (32 + 2 x 2); the widest option at 32.
    let widest = u32::try_from(fonts.text_width(0, "mm", 32)).unwrap();
    assert_eq!((layout.text_height, layout.row_pitch), (32, 36));
    assert_eq!(layout.text_width, widest);
    // Two rows: 2 pitches less the gap, centered on y = 96.
    let height = 2 * 36 - 4;
    assert_eq!(layout.text.0, 320 - to_i32(widest) / 2);
    assert_eq!(layout.text.1, 96 - height / 2 + placement.margin.1);
    // The cursor's overhang and margin cap are fixed presentation pixels.
    let ((_, y), (w, h)) = layout.cursor_box(0);
    assert_eq!((y, h), (layout.text.1 - 3, 32 + 6));
    assert_eq!(w, widest + 2 * 4);
    // Scale 1 is the layout it always was.
    let one = ChoiceLayout::scaled(&fonts, (320, 240), &names, 0, SAMPLE_PLACEMENT, 1);
    assert_eq!(
        one,
        ChoiceLayout::new(&fonts, (320, 240), &names, 0, SAMPLE_PLACEMENT)
    );
    assert_eq!(one.unwrap().text_height, 16);
}

#[test]
fn choice_rows_are_a_separation_apart_and_the_cursor_keeps_fixed_pixels() {
    // The Sample Game at 2x: separation 5 -> 10, margins 8 -> 16. Three
    // rows are three pitches less the last gap, and the window adds two
    // margins (spec 2.15: 92 + 32 = 124 for 24-pixel text).
    let fonts = vector_fonts();
    let names = options(&["Start", "Continue", "Quit"]);
    let placement = ChoicePlacement {
        separation: 5,
        ..SAMPLE_PLACEMENT
    }
    .scaled(2);
    let layout = ChoiceLayout::scaled(&fonts, (640, 480), &names, 0, placement, 2).unwrap();
    let cell = layout.text_height;
    let pitch = cell + 10;
    assert_eq!(layout.row_pitch, to_i32(pitch));
    assert_eq!(layout.window.3, 3 * pitch - 10 + 32);
    // The cursor: 3 px above and below the row, 4 px past the text, at
    // any scale.
    let ((x, y), (w, h)) = layout.cursor_box(1);
    assert_eq!(x, layout.text.0 - 4);
    assert_eq!(y, layout.text.1 + to_i32(pitch) - 3);
    assert_eq!((w, h), (layout.text_width + 8, cell + 6));
    // A margin under 4 caps the cursor's reach.
    let tight = ChoicePlacement {
        margin: (2, 2),
        ..placement
    };
    let layout = ChoiceLayout::scaled(&fonts, (640, 480), &names, 0, tight, 2).unwrap();
    assert_eq!(layout.cursor_box(0).0.0, layout.text.0 - 2);
}

#[test]
fn choice_rows_are_the_separation_times_half_the_draw_multiplier_apart() {
    // Section 10.1: byte 12 (system variable 159) in choice mode. Screen
    // branch `trunc(e0 * separation / 2)`; legacy branch the separation
    // scaled by the tile first: the UTF-8 3.x game's 9 at tile 16 is 4 logical
    // pixels, so rows 16 apart where `12 + 9` was 21.
    let names = options(&["Start", "Continue", "Quit"]);
    let pitch = |rule: LineSpacing, separation, scale: u32| {
        let mut fonts = vector_fonts();
        fonts.set_line_spacing(rule);
        let placement = ChoicePlacement {
            separation,
            ..SAMPLE_PLACEMENT
        }
        .scaled(scale);
        let layout = ChoiceLayout::scaled(&fonts, (640, 480), &names, 0, placement, scale).unwrap();
        layout.row_pitch - to_i32(layout.text_height)
    };
    let screen = LineSpacing::GameDat {
        tile: 16,
        legacy: false,
    };
    let legacy = LineSpacing::GameDat {
        tile: 16,
        legacy: true,
    };
    // The Sample Game at 2x: 5 -> 10, as before.
    assert_eq!(pitch(screen, 5, 2), 10);
    assert_eq!(pitch(screen, 9, 1), 9);
    assert_eq!(pitch(legacy, 9, 1), 4, "The UTF-8 3.x game");
    // The v2 game, v2.24: the constant.
    assert_eq!(pitch(LineSpacing::Fixed, 9, 1), 9);
}

#[test]
fn message_lines_are_a_font_and_the_spacing_apart() {
    let mut fonts = vector_fonts().with_base_size(12);
    assert_eq!(line_height_scaled(&fonts, 2), 24 + 2 * 2, "the constant");
    fonts.set_line_spacing(LineSpacing::GameDat {
        tile: 16,
        legacy: false,
    });
    fonts.set_message_spacing(3);
    assert_eq!(line_height_scaled(&fonts, 2), 24 + 6, "Sample: pitch 30");
}

#[test]
fn aligned_options_lose_their_tag_and_sit_within_the_text_block() {
    // `<C>`, `<R>` and `<L>` before an option place its row within the
    // block as wide as the widest option; the tag is neither measured nor
    // drawn.
    let fonts = vector_fonts();
    let names = options(&["<C>ii", "mmmm", "<R>ii", "<L>ii"]);
    let layout = ChoiceLayout::new(&fonts, (320, 240), &names, 0, SAMPLE_PLACEMENT).unwrap();
    assert_eq!(layout.rows, ["ii", "mmmm", "ii", "ii"]);
    let wide = u32::try_from(fonts.text_width(0, "mmmm", 16)).unwrap();
    let narrow = u32::try_from(fonts.text_width(0, "ii", 16)).unwrap();
    assert_eq!(layout.text_width, wide);
    assert!(narrow < wide);
    let left = layout.text.0;
    assert_eq!(layout.row_x(0), left + to_i32(wide - narrow) / 2);
    assert_eq!(layout.row_x(1), left);
    assert_eq!(layout.row_x(2), left + to_i32(wide - narrow));
    assert_eq!(layout.row_x(3), left);
}

#[test]
fn an_alignment_tag_holds_for_the_options_after_it_until_another_one() {
    // The options are one text: `<C>` on the first row centers the untagged rows after it,
    // and `<L>` ends it.
    let fonts = vector_fonts();
    let names = options(&["<C>mmmm", "bb", "<L>cc", "d"]);
    let layout = ChoiceLayout::new(&fonts, (320, 240), &names, 0, SAMPLE_PLACEMENT).unwrap();
    assert_eq!(layout.rows, ["mmmm", "bb", "cc", "d"]);
    let left = layout.text.0;
    let spare = |text: &str| to_i32(layout.text_width) - fonts.text_width(0, text, 16);
    assert_eq!(layout.row_x(0), left + spare("mmmm") / 2);
    assert_eq!(layout.row_x(1), left + spare("bb") / 2);
    assert_eq!(layout.row_x(2), left);
    assert_eq!(layout.row_x(3), left);
}

#[test]
fn a_centered_option_is_drawn_centered() {
    let fonts = vector_fonts();
    let images = no_images();
    let ink_left = |names: &[&str]| {
        let style = WindowStyle {
            skin: &PLAIN_SKIN,
            images: &images,
            fonts: &fonts,
            scale: 1,
        };
        let mut fb = FrameBuffer::new(320, 240);
        let look = ChoiceLook {
            opacity: 255,
            cursor_shown: false,
            ..ChoiceLook::default()
        };
        render_choices(&mut fb, &options(names), 0, SAMPLE_PLACEMENT, style, look);
        // The first row's leftmost text pixel.
        let layout =
            ChoiceLayout::new(&fonts, (320, 240), &options(names), 0, SAMPLE_PLACEMENT).unwrap();
        let (top, height) = (layout.text.1, to_i32(layout.text_height));
        (0..fb.width).find(|&x| {
            (top..top + height).any(|y| fb.get_pixel(x, y.unsigned_abs()) == Some(DIALOG_TEXT))
        })
    };
    let left = ink_left(&["ii", "mmmm"]).unwrap();
    let centered = ink_left(&["<C>ii", "mmmm"]).unwrap();
    assert!(centered > left + 4, "{left} {centered}");
    // The tag itself is never drawn: a lone tagged option is the same
    // as an untagged one.
    assert_eq!(ink_left(&["<C>ii"]), ink_left(&["ii"]));
}

#[test]
fn scaled_choices_are_drawn_at_the_scaled_font_size() {
    let fonts = vector_fonts();
    let images = no_images();
    let draw = |scale: u32| {
        let style = WindowStyle {
            skin: &PLAIN_SKIN,
            images: &images,
            fonts: &fonts,
            scale,
        };
        let mut fb = FrameBuffer::new(320 * scale, 240 * scale);
        let look = ChoiceLook {
            opacity: 255,
            cursor_shown: false,
            ..ChoiceLook::default()
        };
        let names = options(&["mm"]);
        render_choices(
            &mut fb,
            &names,
            0,
            SAMPLE_PLACEMENT.scaled(scale),
            style,
            look,
        );
        fb
    };
    let ink = |fb: &FrameBuffer| {
        let rows: Vec<u32> = (0..fb.height)
            .filter(|&y| (0..fb.width).any(|x| fb.get_pixel(x, y) == Some(DIALOG_TEXT)))
            .collect();
        (
            rows.first().copied().unwrap(),
            rows.last().copied().unwrap(),
        )
    };
    let (small, large) = (ink(&draw(1)), ink(&draw(2)));
    // 'm' at 32 is about twice as tall as at 16.
    let (small_h, large_h) = (small.1 - small.0, large.1 - large.0);
    assert!(large_h >= 2 * small_h - 1, "{small_h} {large_h}");
}

#[test]
fn a_scaled_message_window_is_drawn_at_presentation_size() {
    let fonts = vector_fonts();
    let images = no_images();
    let style = WindowStyle {
        skin: &PLAIN_SKIN,
        images: &images,
        fonts: &fonts,
        scale: 2,
    };
    let mut fb = FrameBuffer::new(640, 480);
    render_dialog(&mut fb, &text("m"), None, style);
    let layout = DialogLayout::scaled(&fonts, 640, 480, &text("m"), |_| None, 2).unwrap();
    // No frame: only the text is drawn, inside the layout.
    assert_eq!(fb.get_pixel(layout.x, layout.y), Some(Color::BLACK));
    assert_eq!(fb.get_pixel(layout.x + 1, layout.y + 1), Some(Color::BLACK));
    let inside = |x: u32, y: u32| {
        (layout.x..layout.x + layout.width).contains(&x)
            && (layout.y..layout.y + layout.height).contains(&y)
    };
    let ink: Vec<(u32, u32)> = (0..fb.height)
        .flat_map(|y| (0..fb.width).map(move |x| (x, y)))
        .filter(|&(x, y)| fb.get_pixel(x, y) == Some(DIALOG_TEXT))
        .collect();
    assert!(!ink.is_empty());
    assert!(ink.iter().all(|&(x, y)| inside(x, y)));
}

#[test]
fn sub_font_markers_survive_wrapping() {
    let fonts = vector_fonts();
    let expanded = text("\\font[1]abc");
    let layout = DialogLayout::new(&fonts, 320, 240, &expanded, |_| None).unwrap();
    assert_eq!(layout.lines, ["abc"]);
    let slots: Vec<usize> = layout.text.glyphs.iter().map(|g| g.font).collect();
    assert_eq!(slots, [1, 1, 1]);
}

#[test]
fn vector_text_is_antialiased_into_the_window() {
    let fonts = vector_fonts();
    let images = no_images();
    let style = WindowStyle {
        skin: &PLAIN_SKIN,
        images: &images,
        fonts: &fonts,
        scale: 1,
    };
    let mut fb = FrameBuffer::new(320, 240);
    render_dialog(&mut fb, &text("m"), None, style);
    let layout = DialogLayout::plain(&fonts, 320, 240, "m").unwrap();
    let (left, top) = (
        to_i32(layout.x + DIALOG_PADDING),
        to_i32(layout.y + DIALOG_PADDING) + 1,
    );
    let colors: Vec<Color> = (0..16)
        .flat_map(|dy| (0..16).map(move |dx| (dx, dy)))
        .filter_map(|(dx, dy)| fb.get_pixel((left + dx).unsigned_abs(), (top + dy).unsigned_abs()))
        .collect();
    assert!(colors.contains(&DIALOG_TEXT), "fully covered pixels");
    let partial = colors
        .iter()
        .filter(|&&c| c != DIALOG_TEXT && c != WINDOW_FILL && c.r > 20)
        .count();
    assert!(partial > 0, "edge pixels blend the glyph into the window");
}

#[test]
fn choices_are_as_wide_as_their_longest_option_in_pixels() {
    let fonts = vector_fonts();
    let placement = ChoicePlacement {
        x: 160,
        y: 100,
        center: (160, 120),
        margin: (0, 0),
        separation: 2,
        legacy_tile: None,
    };
    let layout =
        ChoiceLayout::new(&fonts, (320, 240), &options(&["mm", "iiii"]), 0, placement).unwrap();
    // 'mm' is 26 pixels, 'iiii' 20; two rows 18 apart less the 2 gap.
    assert_eq!((layout.text_width, layout.window.3), (26, 34));
    assert_eq!(layout.text, (160 - 13, 100));
    // The cursor box is a font size and two overhangs tall.
    assert_eq!(layout.cursor_box(1).1, (26, 16 + 6));
    assert_eq!(layout.cursor_box(1).0.1, 100 - 3 + 18);
}

#[test]
fn the_text_entry_cursor_follows_proportional_widths() {
    let fonts = vector_fonts();
    let mut fb = FrameBuffer::new(320, 240);
    render_text_entry(
        &mut fb,
        &fonts,
        "",
        "mi",
        2,
        Preedit::default(),
        true,
        &NO_SKIN,
        1,
    );
    // Cursor after 'm' (13) and 'i' (5) in the second line of a box at
    // the screen's bottom.
    let height = 2 * line_height_px(&fonts, 1) + 2 * DIALOG_PADDING;
    let top = 240 - DIALOG_MARGIN - height;
    let line_y = top + DIALOG_PADDING + line_height_px(&fonts, 1) + 1;
    let x = DIALOG_MARGIN + DIALOG_PADDING + 18;
    assert_eq!(fb.get_pixel(x, line_y), Some(DIALOG_TEXT));
    assert_eq!(fb.get_pixel(x, line_y + 15), Some(DIALOG_TEXT));
}

#[test]
fn the_key_input_line_is_measured_in_the_default_font_not_slot_zero() {
    use crate::test_font::{TestGlyph, synthetic_font_with};
    const CURSOR: Color = Color::rgb(10, 200, 30);
    let face = |name: &str, advance| {
        let glyphs = ['a', 'b'].map(|c| TestGlyph {
            c,
            advance,
            bottom: 0,
        });
        synthetic_font_with(name, &glyphs, 800)
    };
    let colors = EntryColors {
        text: DIALOG_TEXT,
        ime_bg: None,
        underline: DIALOG_TEXT,
        cursor: CURSOR,
    };
    // The x of the caret's left edge after "ab" in a 160 x 64 frame.
    let caret_x = |fonts: &FontEngine| {
        let draw = |show| {
            let mut fb = FrameBuffer::new(160, 64);
            render_key_input_at(
                &mut fb,
                fonts,
                (4, 8),
                "ab",
                2,
                Preedit::default(),
                show,
                colors,
                1,
            );
            fb
        };
        let (with, without) = (draw(true), draw(false));
        (0..160)
            .find(|&x| (0..64).any(|y| with.get_pixel(x, y) != without.get_pixel(x, y)))
            .unwrap()
    };
    let mut fonts = FontEngine::new().with_base_size(16);
    fonts.load_font_bytes(0, &face("Mono", 1000)).unwrap();
    let mono = caret_x(&fonts);
    assert_eq!(fonts.default_ui_slot(), 0, "no default font: slot 0");
    fonts
        .load_default_ui_font_face(&face("Prop", 500), 0)
        .unwrap();
    assert_ne!(fonts.default_ui_slot(), 0);
    let proportional = caret_x(&fonts);
    let size = i32::try_from(base_text_size_px(&fonts, 1)).unwrap();
    assert_eq!(mono, 4 + 2 * size as u32);
    assert_eq!(proportional, 4 + 2 * (size as u32) / 2);
}

#[test]
fn the_key_input_caret_is_a_two_pixel_rectangle_in_the_cursor_color_one_cell_tall() {
    const CURSOR: Color = Color::rgb(10, 200, 30);
    let fonts = bitmap();
    let colors = EntryColors {
        text: DIALOG_TEXT,
        ime_bg: None,
        underline: Color::rgb(200, 10, 30),
        cursor: CURSOR,
    };
    let draw = |show_cursor| {
        let mut fb = FrameBuffer::new(160, 64);
        let at = (4, 8);
        render_key_input_at(
            &mut fb,
            &fonts,
            at,
            "ab",
            2,
            Preedit::default(),
            show_cursor,
            colors,
            1,
        );
        fb
    };
    let (with, without) = (draw(true), draw(false));
    let changed: Vec<(u32, u32)> = (0..64)
        .flat_map(|y| (0..160).map(move |x| (x, y)))
        .filter(|&(x, y)| with.get_pixel(x, y) != without.get_pixel(x, y))
        .collect();
    let size = i32::try_from(base_text_size_px(&fonts, 1)).unwrap();
    let left = 4 + fonts.advance(0, 'a', size) + fonts.advance(0, 'b', size);
    let expected: Vec<(u32, u32)> = (8..8 + size)
        .flat_map(|y| [(left, y), (left + 1, y)])
        .map(|(x, y)| (u32::try_from(x).unwrap(), u32::try_from(y).unwrap()))
        .collect();
    assert_eq!(changed, expected);
    assert!(
        changed
            .iter()
            .all(|&(x, y)| with.get_pixel(x, y) == Some(CURSOR))
    );
}

#[test]
fn choice_box_measures_and_draws_per_option_font_and_size() {
    let rows = options(&["Start", "Load"]);
    let plain = ChoiceLayout::new(&bitmap(), (320, 240), &rows, 0, SAMPLE_PLACEMENT).unwrap();
    let style = |size| {
        vec![
            vec![ChoiceStyle {
                from: 0,
                font: Some(2),
                size,
            }],
            vec![],
        ]
    };
    // A larger size on the first row widens the block and makes every row that tall.
    let styles = style(Some(16));
    let big = ChoiceLayout::scaled_with_images(
        &bitmap(),
        (320, 240),
        &rows,
        (&[], &styles),
        0,
        SAMPLE_PLACEMENT,
        1,
    )
    .unwrap();
    assert_eq!(plain.text_width, 5 * 8);
    assert_eq!(big.text_width, 5 * 16);
    assert_eq!(big.text_height, 16);
    assert!(big.window.2 > plain.window.2 && big.window.3 > plain.window.3);
    // Only a font slot: the base size is kept.
    let slot_only = style(None);
    let same = ChoiceLayout::scaled_with_images(
        &bitmap(),
        (320, 240),
        &rows,
        (&[], &slot_only),
        0,
        SAMPLE_PLACEMENT,
        1,
    )
    .unwrap();
    assert_eq!(same.window, plain.window);
    // No styles at all leaves the layout as it was.
    assert_eq!(style_at(&[], 3, (8, 1)), (0, 8));
    assert_eq!(style_at(&styles[0], 3, (8, 2)), (2, 32));
}

#[test]
fn a_choice_row_sized_smaller_from_its_start_is_that_small() {
    // A size named at the row's first character leaves no base-size text on the row; one named
    // later does.
    let fonts = vector_fonts();
    let names = options(&["ab", "ab"]);
    let small = |from| {
        vec![ChoiceStyle {
            from,
            font: None,
            size: Some(12),
        }]
    };
    let layout = ChoiceLayout::scaled_with_images(
        &fonts,
        (320, 240),
        &names,
        (&[], &[small(0), small(1)]),
        0,
        SAMPLE_PLACEMENT,
        1,
    )
    .unwrap();
    let heights: Vec<u32> = layout.row_boxes.iter().map(|&(_, height)| height).collect();
    assert_eq!(heights, [12, 16]);
}
