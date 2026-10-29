// crates/wolf-android/src/launcher_scene.rs
//! The game library screen: a header, a vertically scrolling list of game
//! cards (icon, title, source) drawn straight into softbuffer's `0x00RRGGBB`
//! pixels, and the touch handling that scrolls it and picks a game.
//!
//! Text is the 8x8 bitmap font of `wolf_render::font`, which covers Latin and
//! Japanese, so a game's own title shows as it is written.

use winit::event::TouchPhase;
use wolf_host::sideload::GameDescriptor;
use wolf_render::Texture;

use crate::hud::Canvas;

/// The screen's heading.
pub const HEADING: &str = "EasyWolf Game Library";
/// Shown when the library holds no game.
pub const EMPTY_MESSAGE: &str =
    "No games found. Copy WOLF RPG game folders or .zip files to /sdcard/EasyWolf/Games/";
/// The least height of a card, in pixels: a thumb-sized target.
pub const MIN_CARD_HEIGHT: f64 = 72.0;
/// The most, on a tablet or an unfolded foldable.
const MAX_CARD_HEIGHT: f64 = 144.0;
/// A card's height as a share of the screen's shorter side.
const CARD_SHARE: f64 = 0.13;
/// The edge of the icon a game ships, which is drawn a whole number of times
/// larger.
const ICON_EDGE: u32 = 32;

const BACKDROP: [u8; 4] = [16, 24, 32, 255];
const HEADER_FILL: [u8; 4] = [24, 36, 56, 255];
const HEADER_RULE: [u8; 4] = [90, 120, 170, 255];
const CARD_FILL: [u8; 4] = [34, 46, 66, 255];
const CARD_PRESSED: [u8; 4] = [58, 78, 110, 255];
const CARD_BORDER: [u8; 4] = [70, 92, 128, 255];
const TITLE_TEXT: [u8; 4] = [240, 244, 250, 255];
const SUBTITLE_TEXT: [u8; 4] = [150, 166, 190, 255];
const ERROR_FILL: [u8; 4] = [120, 36, 36, 255];
const SCROLLBAR: [u8; 4] = [200, 210, 230, 110];

/// `v` rounded to a whole pixel; screen coordinates fit an `i32` many times over.
#[allow(clippy::cast_possible_truncation)]
fn px(v: f64) -> i32 {
    v.round() as i32
}

/// A rectangle `(x0, y0, x1, y1)` in pixels, `x1` and `y1` outside it.
type Bounds = (f64, f64, f64, f64);

/// Where the parts of the screen are for a window size.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LauncherLayout {
    pub width: f64,
    pub height: f64,
    /// The heading's height; the list scrolls below it.
    pub header_height: f64,
    /// A card's height, at least [`MIN_CARD_HEIGHT`].
    pub card_height: f64,
    /// Between cards, and above the first.
    pub gap: f64,
    /// Beside the cards.
    pub margin: f64,
    /// The scale of the 8x8 font for titles and the heading.
    pub title_scale: i32,
    /// The scale of the font for sources and the game count.
    pub subtitle_scale: i32,
    /// The icon is drawn `32 * icon_scale` pixels wide.
    pub icon_scale: i32,
    /// A finger moving further than this scrolls instead of tapping.
    pub slop: f64,
}

impl LauncherLayout {
    /// The layout for a `width` x `height` window, sized by its shorter side
    /// so that it fits a phone held either way.
    pub fn new(width: u32, height: u32) -> Self {
        let (w, h) = (f64::from(width), f64::from(height));
        let card_height = (w.min(h) * CARD_SHARE).clamp(MIN_CARD_HEIGHT, MAX_CARD_HEIGHT);
        let title_scale = px(card_height / 36.0).max(1);
        Self {
            width: w,
            height: h,
            header_height: card_height,
            card_height,
            gap: card_height * 0.12,
            margin: card_height * 0.2,
            title_scale,
            subtitle_scale: (title_scale / 2).max(1),
            icon_scale: px((card_height * 0.65 / f64::from(ICON_EDGE)).floor()).max(1),
            slop: (card_height * 0.15).max(8.0),
        }
    }

    /// The height of the area the list shows in.
    pub fn viewport_height(&self) -> f64 {
        (self.height - self.header_height).max(0.0)
    }

    /// The height of `count` cards with their gaps.
    pub fn content_height(&self, count: usize) -> f64 {
        #[allow(clippy::cast_precision_loss)]
        let count = count as f64;
        self.gap + count * (self.card_height + self.gap)
    }

    /// How far the list scrolls: 0 when the cards fit.
    pub fn max_scroll(&self, count: usize) -> f64 {
        (self.content_height(count) - self.viewport_height()).max(0.0)
    }

    /// Card `index` when the list is scrolled `scroll` pixels.
    pub fn card_bounds(&self, index: usize, scroll: f64) -> Bounds {
        #[allow(clippy::cast_precision_loss)]
        let top = self.header_height + self.gap + index as f64 * (self.card_height + self.gap);
        (
            self.margin,
            top - scroll,
            self.width - self.margin,
            top - scroll + self.card_height,
        )
    }

    /// The card under `(x, y)` when the list is scrolled `scroll` pixels;
    /// `None` on the header, a gap, a margin or past the last card.
    pub fn card_at(&self, x: f64, y: f64, scroll: f64, count: usize) -> Option<usize> {
        if y < self.header_height || x < self.margin || x >= self.width - self.margin {
            return None;
        }
        let below_gap = y - self.header_height + scroll - self.gap;
        if below_gap < 0.0 {
            return None;
        }
        let pitch = self.card_height + self.gap;
        let index = (below_gap / pitch).floor();
        let inside_card = below_gap - index * pitch < self.card_height;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let index = index as usize;
        (inside_card && index < count).then_some(index)
    }
}

/// The finger that is down.
#[derive(Debug, Clone, Copy)]
struct Finger {
    id: u64,
    start: (f64, f64),
    start_scroll: f64,
    dragging: bool,
}

/// The library screen for a list of games.
pub struct LauncherScene {
    games: Vec<GameDescriptor>,
    /// Each game's icon decoded; `None` draws the placeholder.
    icons: Vec<Option<Texture>>,
    layout: LauncherLayout,
    scroll: f64,
    finger: Option<Finger>,
    /// A line shown at the bottom: why the last game did not start.
    message: Option<String>,
    dirty: bool,
}

impl LauncherScene {
    /// The screen listing `games` in a `width` x `height` window.
    pub fn new(games: Vec<GameDescriptor>, width: u32, height: u32) -> Self {
        let icons = games
            .iter()
            .map(|game| {
                game.icon
                    .as_deref()
                    .and_then(|bytes| Texture::from_image_bytes(bytes).ok())
            })
            .collect();
        Self {
            games,
            icons,
            layout: LauncherLayout::new(width, height),
            scroll: 0.0,
            finger: None,
            message: None,
            dirty: true,
        }
    }

    pub fn games(&self) -> &[GameDescriptor] {
        &self.games
    }

    pub fn layout(&self) -> &LauncherLayout {
        &self.layout
    }

    /// How far the list is scrolled, in pixels.
    pub fn scroll(&self) -> f64 {
        self.scroll
    }

    /// The line shown at the bottom, if any.
    pub fn message(&self) -> Option<&str> {
        self.message.as_deref()
    }

    /// Shows `message` at the bottom, or clears it.
    pub fn set_message(&mut self, message: Option<String>) {
        self.message = message;
        self.dirty = true;
    }

    /// True once after something changed that the screen must redraw.
    pub fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }

    /// The window changed size: the cards are laid out again.
    pub fn resize(&mut self, width: u32, height: u32) {
        self.layout = LauncherLayout::new(width, height);
        self.finger = None;
        self.scroll = self
            .scroll
            .clamp(0.0, self.layout.max_scroll(self.games.len()));
        self.dirty = true;
    }

    /// Lets go of the finger that is down (the activity went to the background).
    pub fn release(&mut self) {
        if self.finger.take().is_some() {
            self.dirty = true;
        }
    }

    /// A touch: sliding the first finger scrolls the list, and lifting it
    /// where it landed, without sliding, taps the card there. Returns the
    /// index of the game tapped.
    pub fn on_touch(&mut self, id: u64, phase: TouchPhase, x: f64, y: f64) -> Option<usize> {
        match phase {
            TouchPhase::Started if self.finger.is_none() => {
                self.finger = Some(Finger {
                    id,
                    start: (x, y),
                    start_scroll: self.scroll,
                    dragging: false,
                });
                self.dirty = true;
            }
            TouchPhase::Moved => {
                let finger = self.finger.as_mut().filter(|finger| finger.id == id)?;
                let dy = y - finger.start.1;
                finger.dragging |= (x - finger.start.0).hypot(dy) > self.layout.slop;
                if finger.dragging {
                    let limit = self.layout.max_scroll(self.games.len());
                    self.scroll = (finger.start_scroll - dy).clamp(0.0, limit);
                    self.dirty = true;
                }
            }
            TouchPhase::Ended => {
                let finger = self.finger.filter(|finger| finger.id == id)?;
                self.finger = None;
                self.dirty = true;
                if !finger.dragging {
                    return self.layout.card_at(
                        finger.start.0,
                        finger.start.1,
                        finger.start_scroll,
                        self.games.len(),
                    );
                }
            }
            TouchPhase::Cancelled => {
                if self.finger.is_some_and(|finger| finger.id == id) {
                    self.finger = None;
                    self.dirty = true;
                }
            }
            TouchPhase::Started => {}
        }
        None
    }

    /// The card the finger is on, while it has not started sliding.
    fn pressed(&self) -> Option<usize> {
        let finger = self.finger.filter(|finger| !finger.dragging)?;
        self.layout.card_at(
            finger.start.0,
            finger.start.1,
            finger.start_scroll,
            self.games.len(),
        )
    }

    /// Draws the screen into the `width` x `height` pixels of `pixels`
    /// (drawing nothing if they are too few).
    pub fn draw(&self, pixels: &mut [u32], width: u32, height: u32) {
        let Some(mut canvas) = Canvas::new(pixels, width, height) else {
            return;
        };
        let layout = &self.layout;
        canvas.fill_rect(
            (0, 0, px(f64::from(width)), px(f64::from(height))),
            BACKDROP,
        );
        if self.games.is_empty() {
            self.draw_empty(&mut canvas);
        } else {
            let pressed = self.pressed();
            for index in 0..self.games.len() {
                let bounds = layout.card_bounds(index, self.scroll);
                if bounds.3 > layout.header_height && bounds.1 < layout.height {
                    self.draw_card(&mut canvas, index, bounds, pressed == Some(index));
                }
            }
            self.draw_scrollbar(&mut canvas);
        }
        self.draw_header(&mut canvas);
        if let Some(message) = &self.message {
            self.draw_message(&mut canvas, message);
        }
    }

    fn draw_header(&self, canvas: &mut Canvas) {
        let layout = &self.layout;
        let (margin, bottom) = (px(layout.margin), px(layout.header_height));
        canvas.fill_rect((0, 0, px(layout.width), bottom), HEADER_FILL);
        canvas.fill_rect((0, bottom - 2, px(layout.width), bottom), HEADER_RULE);
        let heading_height = 8 * layout.title_scale;
        let count_height = 8 * layout.subtitle_scale;
        let top = (bottom - heading_height - count_height - layout.subtitle_scale * 2) / 2;
        let right = px(layout.width - layout.margin);
        canvas.text(
            (margin, top),
            HEADING,
            layout.title_scale,
            right,
            TITLE_TEXT,
        );
        canvas.text(
            (margin, top + heading_height + layout.subtitle_scale * 2),
            &game_count(self.games.len()),
            layout.subtitle_scale,
            right,
            SUBTITLE_TEXT,
        );
    }

    fn draw_card(&self, canvas: &mut Canvas, index: usize, bounds: Bounds, pressed: bool) {
        let layout = &self.layout;
        let Some(game) = self.games.get(index) else {
            return;
        };
        let edges = (px(bounds.0), px(bounds.1), px(bounds.2), px(bounds.3));
        canvas.fill_rect(edges, if pressed { CARD_PRESSED } else { CARD_FILL });
        canvas.stroke_rect(edges, CARD_BORDER);

        let icon_edge = px(f64::from(ICON_EDGE) * f64::from(layout.icon_scale));
        let pad = px(layout.card_height * 0.14);
        let icon_at = (edges.0 + pad, edges.1 + (edges.3 - edges.1 - icon_edge) / 2);
        match self.icons.get(index).and_then(Option::as_ref) {
            Some(texture) => draw_texture(canvas, icon_at, icon_edge, texture),
            None => draw_placeholder(canvas, icon_at, icon_edge, game),
        }

        let text_x = icon_at.0 + icon_edge + pad;
        let right = edges.2 - pad;
        let title_height = 8 * layout.title_scale;
        let source_height = 8 * layout.subtitle_scale;
        let spacing = layout.subtitle_scale * 2;
        let top = edges.1 + (edges.3 - edges.1 - title_height - spacing - source_height) / 2;
        canvas.text(
            (text_x, top),
            &game.title,
            layout.title_scale,
            right,
            TITLE_TEXT,
        );
        canvas.text(
            (text_x, top + title_height + spacing),
            &game.source_path.display().to_string(),
            layout.subtitle_scale,
            right,
            SUBTITLE_TEXT,
        );
    }

    /// The instruction card shown when there is no game.
    fn draw_empty(&self, canvas: &mut Canvas) {
        let layout = &self.layout;
        let scale = layout.title_scale;
        let cell = 8 * scale;
        // A small screen can leave no room: keep margin and padding positive
        // and the card wider than its padding.
        let pad = px(layout.card_height * 0.25).max(1);
        let left = px(layout.margin).max(0);
        let right = px(layout.width - layout.margin).max(left + 2 * pad + cell);
        let columns = usize::try_from(((right - left - 2 * pad) / cell).max(1)).unwrap_or(1);
        let lines = wrap(EMPTY_MESSAGE, columns);
        let lines_height = i32::try_from(lines.len()).unwrap_or(0) * (cell + scale * 2);
        let top = px(layout.header_height + layout.gap);
        let edges = (left, top, right, top + lines_height + 2 * pad);
        canvas.fill_rect(edges, CARD_FILL);
        canvas.stroke_rect(edges, CARD_BORDER);
        for (row, line) in (0i32..).zip(&lines) {
            canvas.text(
                (left + pad, top + pad + row * (cell + scale * 2)),
                line,
                scale,
                right - pad,
                TITLE_TEXT,
            );
        }
    }

    /// A thin bar at the right edge showing where the list is scrolled to.
    fn draw_scrollbar(&self, canvas: &mut Canvas) {
        let layout = &self.layout;
        let limit = layout.max_scroll(self.games.len());
        if limit <= 0.0 {
            return;
        }
        let track = layout.viewport_height();
        let content = layout.content_height(self.games.len());
        let length = (track * track / content).max(layout.gap * 2.0);
        let top = layout.header_height + (track - length) * (self.scroll / limit);
        let x = px(layout.width) - px(layout.margin * 0.4).max(3);
        canvas.fill_rect(
            (
                x,
                px(top),
                x + px(layout.margin * 0.2).max(2),
                px(top + length),
            ),
            SCROLLBAR,
        );
    }

    fn draw_message(&self, canvas: &mut Canvas, message: &str) {
        let layout = &self.layout;
        let scale = layout.subtitle_scale;
        let height = 8 * scale + px(layout.gap) * 2;
        let top = px(layout.height) - height;
        canvas.fill_rect((0, top, px(layout.width), px(layout.height)), ERROR_FILL);
        canvas.text(
            (px(layout.margin), top + px(layout.gap)),
            message,
            scale,
            px(layout.width - layout.margin),
            TITLE_TEXT,
        );
    }
}

/// "3 games installed".
fn game_count(count: usize) -> String {
    match count {
        0 => "No games installed".to_owned(),
        1 => "1 game installed".to_owned(),
        count => format!("{count} games installed"),
    }
}

/// `text` broken into lines of at most `columns` characters, at spaces where
/// it can be and inside a word where it must be.
pub fn wrap(text: &str, columns: usize) -> Vec<String> {
    let columns = columns.max(1);
    let mut lines: Vec<String> = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        let mut word: Vec<char> = word.chars().collect();
        loop {
            let used = line.chars().count();
            let separator = usize::from(used > 0);
            if used + separator + word.len() <= columns {
                if separator == 1 {
                    line.push(' ');
                }
                line.extend(&word);
                break;
            }
            if used > 0 {
                lines.push(std::mem::take(&mut line));
            } else {
                line.extend(word.drain(..columns));
                lines.push(std::mem::take(&mut line));
            }
        }
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

/// `texture` scaled to `edge` x `edge` pixels (nearest neighbour) at `(x, y)`.
fn draw_texture(canvas: &mut Canvas, (x, y): (i32, i32), edge: i32, texture: &Texture) {
    let Ok(edge_px) = u32::try_from(edge) else {
        return;
    };
    for ty in 0..edge_px {
        for tx in 0..edge_px {
            let color = texture.get_pixel(
                tx * texture.width / edge_px.max(1),
                ty * texture.height / edge_px.max(1),
            );
            if color.a > 0 {
                let at = (
                    x + i32::try_from(tx).unwrap_or(0),
                    y + i32::try_from(ty).unwrap_or(0),
                );
                canvas.blend(at.0, at.1, [color.r, color.g, color.b, color.a]);
            }
        }
    }
}

/// The icon of a game that ships none: a square tinted by its slug with the
/// first letter of its title.
fn draw_placeholder(canvas: &mut Canvas, (x, y): (i32, i32), edge: i32, game: &GameDescriptor) {
    let hash = game.slug.bytes().fold(7u32, |hash, byte| {
        hash.wrapping_mul(31).wrapping_add(u32::from(byte))
    });
    let [r, g, b, _] = hash.to_le_bytes();
    let tint = [r / 2 + 40, g / 2 + 40, b / 2 + 40, 255];
    canvas.fill_rect((x, y, x + edge, y + edge), tint);
    let initial = game
        .title
        .chars()
        .next()
        .map_or('W', |c| c.to_ascii_uppercase());
    canvas.glyph(
        x + edge / 2,
        y + edge / 2,
        initial,
        (edge / 16).max(1),
        [255, 255, 255, 230],
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hud::blend_pixel;
    use pretty_assertions::assert_eq;
    use std::path::PathBuf;

    const W: u32 = 2400;
    const H: u32 = 1080;

    fn game(title: &str, slug: &str) -> GameDescriptor {
        GameDescriptor {
            title: title.to_owned(),
            slug: slug.to_owned(),
            icon: None,
            source_path: PathBuf::from(format!("/sdcard/EasyWolf/Games/{slug}")),
            is_archive: false,
        }
    }

    fn games(count: usize) -> Vec<GameDescriptor> {
        (0..count)
            .map(|index| game(&format!("Game {index}"), &format!("game-{index}")))
            .collect()
    }

    fn scene(count: usize) -> LauncherScene {
        LauncherScene::new(games(count), W, H)
    }

    fn center(bounds: Bounds) -> (f64, f64) {
        ((bounds.0 + bounds.2) / 2.0, (bounds.1 + bounds.3) / 2.0)
    }

    fn tap(scene: &mut LauncherScene, (x, y): (f64, f64)) -> Option<usize> {
        scene.on_touch(1, TouchPhase::Started, x, y);
        scene.on_touch(1, TouchPhase::Ended, x, y)
    }

    #[test]
    fn the_empty_library_message_draws_on_a_tiny_screen() {
        for (w, h) in [(1, 1), (16, 16), (40, 30), (120, 60)] {
            let scene = LauncherScene::new(Vec::new(), w, h);
            let mut pixels = vec![0; (w * h) as usize];
            scene.draw(&mut pixels, w, h);
        }
    }

    #[test]
    fn cards_are_thumb_sized_on_every_screen() {
        for (w, h) in [
            (480, 320),
            (800, 480),
            (1080, 2400),
            (2400, 1080),
            (3000, 2000),
        ] {
            let layout = LauncherLayout::new(w, h);
            assert!(layout.card_height >= MIN_CARD_HEIGHT, "{w}x{h}");
            assert!(layout.card_height <= 144.0, "{w}x{h}");
            // The icon fits its card with room around it.
            assert!(f64::from(ICON_EDGE) * f64::from(layout.icon_scale) < layout.card_height);
        }
        assert_eq!(LauncherLayout::new(480, 320).card_height, MIN_CARD_HEIGHT);
        let tall = LauncherLayout::new(W, H);
        assert!(
            (tall.card_height - 140.4).abs() < 0.01,
            "{}",
            tall.card_height
        );
        assert_eq!(
            (tall.title_scale, tall.subtitle_scale, tall.icon_scale),
            (4, 2, 2)
        );
    }

    #[test]
    fn cards_stack_below_the_header_and_scroll_with_the_list() {
        let layout = LauncherLayout::new(W, H);
        let first = layout.card_bounds(0, 0.0);
        assert_eq!(first.1, layout.header_height + layout.gap);
        let second = layout.card_bounds(1, 0.0);
        assert!((second.1 - (first.3 + layout.gap)).abs() < 1e-9);
        assert!((layout.card_bounds(1, 50.0).1 - (second.1 - 50.0)).abs() < 1e-9);
        assert_eq!(
            (first.0, first.2),
            (layout.margin, f64::from(W) - layout.margin)
        );
    }

    #[test]
    fn the_list_scrolls_only_when_the_cards_overflow() {
        let layout = LauncherLayout::new(W, H);
        assert_eq!(layout.max_scroll(0), 0.0);
        assert_eq!(layout.max_scroll(3), 0.0);
        let many = layout.max_scroll(20);
        assert!(many > 0.0);
        assert!((layout.content_height(20) - layout.viewport_height() - many).abs() < 1e-9);
    }

    #[test]
    fn a_point_picks_the_card_it_is_on() {
        let layout = LauncherLayout::new(W, H);
        for index in [0, 1, 4] {
            let at = center(layout.card_bounds(index, 0.0));
            assert_eq!(layout.card_at(at.0, at.1, 0.0, 5), Some(index));
        }
        // Scrolled, the same point is another card.
        let at = center(layout.card_bounds(2, 0.0));
        let pitch = layout.card_height + layout.gap;
        assert_eq!(layout.card_at(at.0, at.1, pitch, 5), Some(3));
        // Not a card: the header, a gap, a margin, past the last card.
        let first = layout.card_bounds(0, 0.0);
        assert_eq!(
            layout.card_at(at.0, layout.header_height - 1.0, 0.0, 5),
            None
        );
        assert_eq!(
            layout.card_at(at.0, first.3 + layout.gap / 2.0, 0.0, 5),
            None
        );
        assert_eq!(
            layout.card_at(layout.margin - 1.0, first.1 + 5.0, 0.0, 5),
            None
        );
        assert_eq!(
            layout.card_at(at.0, center(layout.card_bounds(5, 0.0)).1, 0.0, 5),
            None
        );
        // The header covers cards scrolled under it.
        assert_eq!(
            layout.card_at(at.0, layout.header_height - 1.0, 400.0, 20),
            None
        );
    }

    #[test]
    fn a_tap_picks_a_game_and_a_slide_does_not() {
        let mut scene = scene(10);
        let layout = *scene.layout();
        let second = center(layout.card_bounds(1, 0.0));
        assert_eq!(tap(&mut scene, second), Some(1));

        // A slide scrolls and lifts without picking anything.
        scene.on_touch(1, TouchPhase::Started, second.0, second.1);
        scene.on_touch(1, TouchPhase::Moved, second.0, second.1 - 300.0);
        assert_eq!(scene.scroll(), 300.0);
        assert_eq!(
            scene.on_touch(1, TouchPhase::Ended, second.0, second.1 - 300.0),
            None
        );

        // A tap on the scrolled list picks the card now under the finger.
        let under = center(layout.card_bounds(4, 300.0));
        assert_eq!(tap(&mut scene, under), Some(4));
    }

    #[test]
    fn a_wobbling_finger_still_taps() {
        let mut scene = scene(3);
        let card = center(scene.layout().card_bounds(0, 0.0));
        scene.on_touch(1, TouchPhase::Started, card.0, card.1);
        scene.on_touch(1, TouchPhase::Moved, card.0 + 3.0, card.1 + 4.0);
        assert_eq!(scene.scroll(), 0.0);
        assert_eq!(
            scene.on_touch(1, TouchPhase::Ended, card.0 + 3.0, card.1 + 4.0),
            Some(0)
        );
    }

    #[test]
    fn scrolling_stops_at_the_ends_of_the_list() {
        let mut scene = scene(10);
        let limit = scene.layout().max_scroll(10);
        scene.on_touch(1, TouchPhase::Started, 500.0, 600.0);
        scene.on_touch(1, TouchPhase::Moved, 500.0, 600.0 - 9000.0);
        assert_eq!(scene.scroll(), limit);
        scene.on_touch(1, TouchPhase::Moved, 500.0, 600.0 + 9000.0);
        assert_eq!(scene.scroll(), 0.0);
        scene.on_touch(1, TouchPhase::Ended, 500.0, 600.0);
        // A list that fits does not move.
        let mut short = LauncherScene::new(games(2), W, H);
        short.on_touch(1, TouchPhase::Started, 500.0, 600.0);
        short.on_touch(1, TouchPhase::Moved, 500.0, 100.0);
        assert_eq!(short.scroll(), 0.0);
    }

    #[test]
    fn only_the_first_finger_counts_and_a_cancel_picks_nothing() {
        let mut scene = scene(3);
        let layout = *scene.layout();
        let (a, b) = (
            center(layout.card_bounds(0, 0.0)),
            center(layout.card_bounds(1, 0.0)),
        );
        scene.on_touch(1, TouchPhase::Started, a.0, a.1);
        scene.on_touch(2, TouchPhase::Started, b.0, b.1);
        assert_eq!(scene.on_touch(2, TouchPhase::Ended, b.0, b.1), None);
        assert_eq!(scene.on_touch(1, TouchPhase::Ended, a.0, a.1), Some(0));
        scene.on_touch(3, TouchPhase::Started, a.0, a.1);
        scene.on_touch(3, TouchPhase::Cancelled, a.0, a.1);
        assert_eq!(scene.on_touch(3, TouchPhase::Ended, a.0, a.1), None);
    }

    #[test]
    fn a_resize_keeps_the_scroll_inside_the_list() {
        let mut scene = scene(10);
        scene.on_touch(1, TouchPhase::Started, 500.0, 900.0);
        scene.on_touch(1, TouchPhase::Moved, 500.0, 0.0);
        scene.on_touch(1, TouchPhase::Ended, 500.0, 0.0);
        assert!(scene.scroll() > 0.0);
        scene.resize(H, W);
        assert!(scene.scroll() <= scene.layout().max_scroll(10));
        assert_eq!(scene.layout().width, f64::from(H));
    }

    #[test]
    fn text_wraps_at_spaces_and_inside_long_words() {
        assert_eq!(wrap("one two three", 7), ["one two", "three"]);
        assert_eq!(wrap("one two three", 100), ["one two three"]);
        assert_eq!(wrap("abcdefghij", 4), ["abcd", "efgh", "ij"]);
        assert_eq!(wrap("ab abcdefgh", 4), ["ab", "abcd", "efgh"]);
        assert_eq!(wrap("", 4), Vec::<String>::new());
        assert_eq!(wrap("a b", 0), ["a", "b"]);
        let lines = wrap(EMPTY_MESSAGE, 40);
        assert!(lines.iter().all(|line| line.chars().count() <= 40));
        assert_eq!(lines.join(" "), EMPTY_MESSAGE);
    }

    #[test]
    fn the_count_reads_naturally() {
        assert_eq!(game_count(0), "No games installed");
        assert_eq!(game_count(1), "1 game installed");
        assert_eq!(game_count(3), "3 games installed");
    }

    fn drawn(scene: &LauncherScene) -> Vec<u32> {
        let mut pixels = vec![0u32; (W * H) as usize];
        scene.draw(&mut pixels, W, H);
        pixels
    }

    fn at(pixels: &[u32], x: i32, y: i32) -> u32 {
        pixels[usize::try_from(y).unwrap() * W as usize + usize::try_from(x).unwrap()]
    }

    fn rgb([r, g, b, _]: [u8; 4]) -> u32 {
        blend_pixel(0, [r, g, b, 255])
    }

    #[test]
    fn the_screen_draws_a_header_and_cards() {
        let scene = scene(3);
        let layout = *scene.layout();
        let pixels = drawn(&scene);
        // The header is its own color, the list's backdrop shows between cards.
        assert_eq!(at(&pixels, 5, 5), rgb(HEADER_FILL));
        let card = scene.layout().card_bounds(0, 0.0);
        assert_eq!(at(&pixels, px(card.0) + 2, px(card.1) + 2), rgb(CARD_FILL));
        assert_eq!(
            at(&pixels, px(card.0) + 20, px(card.3 + layout.gap / 2.0)),
            rgb(BACKDROP)
        );
        let below = scene.layout().card_bounds(3, 0.0);
        assert_eq!(
            at(&pixels, px(below.0) + 20, px(below.1) + 20),
            rgb(BACKDROP)
        );
        // The heading's text is drawn in the header.
        let lit = (0..px(layout.header_height))
            .flat_map(|y| (0..px(layout.width / 2.0)).map(move |x| (x, y)))
            .filter(|&(x, y)| at(&pixels, x, y) == rgb(TITLE_TEXT))
            .count();
        assert!(lit > 100, "{lit} heading pixels");
    }

    #[test]
    fn a_pressed_card_lights_up() {
        let mut scene = scene(3);
        let card = scene.layout().card_bounds(1, 0.0);
        let probe = (px(card.0) + 2, px(card.1) + 2);
        assert_eq!(at(&drawn(&scene), probe.0, probe.1), rgb(CARD_FILL));
        let finger = center(card);
        scene.on_touch(1, TouchPhase::Started, finger.0, finger.1);
        assert_eq!(at(&drawn(&scene), probe.0, probe.1), rgb(CARD_PRESSED));
        // Sliding away from the card lets it go dark again.
        scene.on_touch(1, TouchPhase::Moved, finger.0, finger.1 - 200.0);
        assert_eq!(at(&drawn(&scene), probe.0, probe.1), rgb(CARD_FILL));
    }

    #[test]
    fn the_header_stays_over_cards_scrolled_beneath_it() {
        let mut scene = scene(20);
        scene.on_touch(1, TouchPhase::Started, 500.0, 900.0);
        scene.on_touch(1, TouchPhase::Moved, 500.0, 900.0 - 500.0);
        let pixels = drawn(&scene);
        for y in [5, 40, px(scene.layout().header_height) - 4] {
            assert_eq!(
                at(&pixels, px(scene.layout().margin) + 3, y),
                rgb(HEADER_FILL),
                "y {y}"
            );
        }
    }

    #[test]
    fn no_games_shows_the_instructions() {
        let scene = LauncherScene::new(Vec::new(), W, H);
        let layout = *scene.layout();
        let pixels = drawn(&scene);
        let top = px(layout.header_height + layout.gap);
        assert_eq!(at(&pixels, px(layout.margin) + 2, top + 2), rgb(CARD_FILL));
        let lit = (top..top + 400)
            .flat_map(|y| (0..W as i32).map(move |x| (x, y)))
            .filter(|&(x, y)| at(&pixels, x, y) == rgb(TITLE_TEXT))
            .count();
        assert!(lit > 200, "{lit} text pixels");
        assert_eq!(
            tap(
                &mut { LauncherScene::new(Vec::new(), W, H) },
                (500.0, 400.0)
            ),
            None
        );
    }

    #[test]
    fn an_icon_is_drawn_and_a_game_without_one_gets_a_placeholder() {
        let mut with_icon = game("Iconic", "iconic");
        let mut png = Vec::new();
        image::RgbaImage::from_pixel(4, 4, image::Rgba([200, 20, 30, 255]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        with_icon.icon = Some(png);
        let scene = LauncherScene::new(vec![with_icon, game("Plain", "plain")], W, H);
        let layout = *scene.layout();
        let pixels = drawn(&scene);
        let icon_edge = 32 * layout.icon_scale;
        for (index, drawn_icon) in [(0usize, true), (1, false)] {
            let card = layout.card_bounds(index, 0.0);
            let pad = px(layout.card_height * 0.14);
            let x = px(card.0) + pad + 3;
            let y = px(card.1) + (px(layout.card_height) - icon_edge) / 2 + 3;
            let pixel = at(&pixels, x, y);
            if drawn_icon {
                assert_eq!(pixel, rgb([200, 20, 30, 255]));
            } else {
                assert_ne!(pixel, rgb(CARD_FILL));
            }
        }
    }

    #[test]
    fn a_message_is_shown_at_the_bottom() {
        let mut scene = scene(2);
        assert!(scene.take_dirty());
        assert!(!scene.take_dirty());
        let probe = (px(scene.layout().margin) - 3, H as i32 - 3);
        assert_eq!(at(&drawn(&scene), probe.0, probe.1), rgb(BACKDROP));
        scene.set_message(Some("cannot read game".to_owned()));
        assert!(scene.take_dirty());
        assert_eq!(at(&drawn(&scene), probe.0, probe.1), rgb(ERROR_FILL));
    }

    #[test]
    fn a_buffer_too_short_is_left_alone() {
        let scene = scene(2);
        let mut short = vec![7u32; 100];
        scene.draw(&mut short, W, H);
        assert_eq!(short, vec![7u32; 100]);
    }
}
