//! Character sprite sheet slicing and bottom-center tile anchoring.

use wolf_core::{Direction, Player};

use crate::camera::Camera2D;
use crate::entity::{EntityGraphic, RenderEntity};
use crate::framebuffer::FrameBuffer;
use crate::texture::{Rect, Texture};

/// Character sheets have 3 animation columns per facing...
pub const SPRITE_SHEET_COLS: u32 = 3;
/// ...and 4 facing rows (down, left, right, up).
pub const SPRITE_SHEET_ROWS: u32 = 4;
/// 8-direction sheets add the 4 diagonal facings as 3 more columns on the
/// right; the cardinal facings stay in the left 3 columns.
pub const SPRITE_SHEET_COLS_8DIR: u32 = 6;

/// Number of frame columns of a plain sheet: 6 in an 8-direction game, else 3.
///
/// Whether sheets hold the diagonal half is the game's setting, not a
/// property of the image: Game.dat's settings byte 1 is 8
/// (`diagonal_sprites`, `wolf_core::CharacterSettings`). Without it every
/// sheet has 3 columns, whatever its proportions (the v2 game's 288 x 256
/// chandelier is three 96 px frames). With it every sheet has 6, cut by whole
/// pixels: a game's 256 px wide arrow sheet holds its three arrows 42 px apart,
/// the frames of a 6-column cut (`256 / 6`, the remainder is ignored), and
/// a width that does not divide still counts as 6 columns.
pub fn sheet_columns(diagonal_sprites: bool) -> u32 {
    if diagonal_sprites {
        SPRITE_SHEET_COLS_8DIR
    } else {
        SPRITE_SHEET_COLS
    }
}

/// The patterns per facing a `Game.dat` settings byte 7 selects: `5`, else
/// the standard `3`.
pub const fn normalize_pattern_count(pattern_count: u32) -> u32 {
    if pattern_count == WIDE_WALK_PATTERNS {
        WIDE_WALK_PATTERNS
    } else {
        WALK_PATTERNS
    }
}

/// [`sheet_columns`] of a plain sheet with `pattern_count` patterns per
/// facing (`3` or `5`, any other value counts as `3`): `P` columns, `2 * P`
/// with the diagonal block.
pub const fn sheet_columns_for(diagonal_sprites: bool, pattern_count: u32) -> u32 {
    let patterns = normalize_pattern_count(pattern_count);
    if diagonal_sprites {
        patterns * 2
    } else {
        patterns
    }
}

/// Where a facing is drawn in a character sheet: one of 4 rows, in the
/// cardinal (left) or diagonal (right) half of an 8-direction sheet.
///
/// The right half of every 6-column sheet in the Sample Game's `CharaChip/`
/// holds, top to bottom: down-left, down-right, up-left, up-right.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct SheetFacing {
    /// Row `0..4`: down, left, right, up in the cardinal half; down-left,
    /// down-right, up-left, up-right in the diagonal half.
    pub row: usize,
    /// True for the diagonal half of an 8-direction sheet, false for the cardinal half.
    pub diagonal: bool,
}

impl SheetFacing {
    /// Creates the cardinal-half facing on sheet row `row`.
    pub const fn cardinal(row: usize) -> Self {
        Self {
            row,
            diagonal: false,
        }
    }

    /// The facing of a numpad direction (`2` down, `4` left, `6` right,
    /// `8` up; `1`, `3`, `7`, `9` diagonals). Other values face down.
    pub fn from_numpad(direction: u8) -> Self {
        Direction::from_numpad(direction).unwrap_or_default().into()
    }

    /// The row drawn from a 3-column sheet, which has no diagonal half: a
    /// diagonal facing falls back to its horizontal component (left for
    /// down-left and up-left, right for the others). Provisional: no Sample
    /// Game event shows a diagonal facing on a 3-column sheet.
    const fn cardinal_row(self) -> usize {
        if !self.diagonal {
            return self.row;
        }
        match self.row {
            0 | 2 => 1,
            _ => 2,
        }
    }
}

impl From<Direction> for SheetFacing {
    fn from(direction: Direction) -> Self {
        let (diagonal, row) = direction.sheet_facing();
        Self { row, diagonal }
    }
}

/// Source rectangle of the frame at animation `column` and facing `row` of a
/// `sheet_width` x `sheet_height` sheet (3 or 6 columns, see [`sheet_columns`]),
/// or `None` if the sheet is too small to slice. Out-of-range indices are
/// clamped to the last animation column / facing row.
pub fn frame_rect(
    sheet_width: u32,
    sheet_height: u32,
    column: usize,
    row: usize,
    diagonal_sprites: bool,
) -> Option<Rect> {
    facing_frame_rect(
        sheet_width,
        sheet_height,
        column,
        SheetFacing::cardinal(row),
        diagonal_sprites,
    )
}

/// Like [`frame_rect`], for any [`SheetFacing`]: diagonal facings are cut from
/// the right half of a 6-column sheet, and fall back to a cardinal row on a
/// 3-column sheet.
pub fn facing_frame_rect(
    sheet_width: u32,
    sheet_height: u32,
    column: usize,
    facing: SheetFacing,
    diagonal_sprites: bool,
) -> Option<Rect> {
    let columns = sheet_columns(diagonal_sprites);
    columns_frame_rect(sheet_width, sheet_height, columns, column, facing)
}

/// Like [`facing_frame_rect`], for a sheet cut into `columns` columns (3 or
/// 6) whatever its size: Game.exe cuts a character's shadow sheet into the
/// character sheet's columns.
pub fn columns_frame_rect(
    sheet_width: u32,
    sheet_height: u32,
    columns: u32,
    column: usize,
    facing: SheetFacing,
) -> Option<Rect> {
    if columns == 0 {
        return None;
    }
    let frame_w = sheet_width / columns;
    let frame_h = sheet_height / SPRITE_SHEET_ROWS;
    if frame_w == 0 || frame_h == 0 {
        return None;
    }
    let (half, row) = if columns == SPRITE_SHEET_COLS_8DIR && facing.diagonal {
        (1, facing.row)
    } else {
        (0, facing.cardinal_row())
    };
    let col = u32::try_from(column)
        .unwrap_or(u32::MAX)
        .min(SPRITE_SHEET_COLS - 1);
    let row = u32::try_from(row)
        .unwrap_or(u32::MAX)
        .min(SPRITE_SHEET_ROWS - 1);
    let x = (half * SPRITE_SHEET_COLS + col) * frame_w;
    Some(Rect::new(x, row * frame_h, frame_w, frame_h))
}

/// How a character sheet is laid out, from the suffix of its file name
/// (Game.exe tests the last characters of the name, in upper or lower case
/// `png`): a plain sheet has the three walk patterns per facing, and a
/// `T`, `TX` or `$` suffix changes the grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SheetLayout {
    /// Three walk patterns per facing.
    #[default]
    Normal,
    /// `T.png`: a standing pose in the first column, then the three walk
    /// patterns.
    SeparatedStand,
    /// `TX.png`: three idle patterns, then three walk patterns.
    IdleWalkAnim,
    /// `$.png`: the whole image is the one frame.
    SingleGraphic,
}

impl SheetLayout {
    /// The layout of the sheet file `path`.
    pub fn from_path(path: &str) -> Self {
        let clean = path.trim();
        if clean.ends_with("TX.png") || clean.ends_with("TX.PNG") {
            Self::IdleWalkAnim
        } else if clean.ends_with("T.png") || clean.ends_with("T.PNG") {
            Self::SeparatedStand
        } else if clean.ends_with("$.png") || clean.ends_with("$.PNG") {
            Self::SingleGraphic
        } else {
            Self::Normal
        }
    }

    /// Frame columns of a 3-pattern sheet: the cardinal block, and with
    /// `diagonal_sprites` the same again for the diagonal facings.
    pub const fn columns(self, diagonal_sprites: bool) -> u32 {
        self.columns_for(diagonal_sprites, WALK_PATTERNS)
    }

    /// Frame columns of a sheet with `pattern_count` patterns per facing
    /// (`3` or `5`, any other value counts as `3`): `P` for a plain sheet,
    /// `P + 1` for `T.png`, `2 * P` for `TX.png` and `1` for `$.png`, doubled
    /// with `diagonal_sprites` (except `$.png`).
    pub const fn columns_for(self, diagonal_sprites: bool, pattern_count: u32) -> u32 {
        let patterns = normalize_pattern_count(pattern_count);
        let block = match self {
            Self::SingleGraphic => return 1,
            Self::SeparatedStand => patterns + 1,
            Self::IdleWalkAnim => patterns * 2,
            Self::Normal => patterns,
        };
        if diagonal_sprites { block * 2 } else { block }
    }

    /// Frame rows of the sheet: the four facings, or the one frame.
    pub const fn rows(self) -> u32 {
        match self {
            Self::SingleGraphic => 1,
            _ => SPRITE_SHEET_ROWS,
        }
    }
}

/// Walk patterns per facing of a standard sheet.
const WALK_PATTERNS: u32 = SPRITE_SHEET_COLS;

/// Walk patterns per facing of a 5-pattern sheet (`Game.dat` settings byte 7
/// is 5).
const WIDE_WALK_PATTERNS: u32 = 5;

/// Source rectangle of the frame of a sheet of `layout`: `sheet_width` x
/// `sheet_height`, cut into the layout's grid (`diagonal_sprites` adds the
/// diagonal block on the right). `pattern` is the animation pattern
/// `0..pattern_count` and `is_idle` says the character stands (no step, no
/// walking pose). `pattern_count` is `P`, the patterns per facing: `3` or
/// `5` (`Game.dat` settings byte 7; any other value counts as `3`).
/// `None` if the sheet is too small to slice.
///
/// - [`SheetLayout::Normal`]: column `pattern` (clamped to the last).
/// - [`SheetLayout::SeparatedStand`]: column 0 standing, else
///   `1 + pattern % P`.
/// - [`SheetLayout::IdleWalkAnim`]: column `pattern % P` standing, else
///   `P + pattern % P`.
/// - [`SheetLayout::SingleGraphic`]: the whole image.
///
/// A diagonal facing is cut from the diagonal block, and falls back to a
/// cardinal row where the sheet has none.
#[allow(
    clippy::too_many_arguments,
    reason = "the sheet's size, layout, facing, pattern and idle state are all inputs of one pure cut"
)]
pub fn sheet_frame_rect(
    sheet_width: u32,
    sheet_height: u32,
    layout: SheetLayout,
    diagonal_sprites: bool,
    facing: SheetFacing,
    pattern: usize,
    is_idle: bool,
    pattern_count: u32,
) -> Option<Rect> {
    if layout == SheetLayout::SingleGraphic {
        return (sheet_width > 0 && sheet_height > 0)
            .then(|| Rect::new(0, 0, sheet_width, sheet_height));
    }
    // A plain sheet whose width does not divide into the diagonal grid is
    // cut without it ([`sheet_columns`]).
    let columns = if layout == SheetLayout::Normal {
        sheet_columns_for(diagonal_sprites, pattern_count)
    } else {
        layout.columns_for(diagonal_sprites, pattern_count)
    };
    let rows = layout.rows();
    let frame_w = sheet_width / columns;
    let frame_h = sheet_height / rows;
    if frame_w == 0 || frame_h == 0 {
        return None;
    }
    let has_diagonal_block = columns == layout.columns_for(true, pattern_count);
    let (base, row) = if has_diagonal_block && facing.diagonal {
        (columns / 2, facing.row)
    } else {
        (0, facing.cardinal_row())
    };
    let walk = usize::try_from(normalize_pattern_count(pattern_count)).unwrap_or(3);
    let in_block = match layout {
        SheetLayout::SeparatedStand if is_idle => 0,
        SheetLayout::SeparatedStand => 1 + pattern % walk,
        SheetLayout::IdleWalkAnim if is_idle => pattern % walk,
        SheetLayout::IdleWalkAnim => walk + pattern % walk,
        SheetLayout::Normal | SheetLayout::SingleGraphic => pattern.min(walk - 1),
    };
    let column = base + u32::try_from(in_block).unwrap_or(0);
    let row = u32::try_from(row).unwrap_or(u32::MAX).min(rows - 1);
    Some(Rect::new(column * frame_w, row * frame_h, frame_w, frame_h))
}

/// Offset from a tile's top-left corner to a `frame_w` x `frame_h` sprite's
/// top-left corner, so the sprite is centered horizontally and its bottom edge
/// sits on the tile's bottom edge.
pub fn anchor_offset(tile_size: u32, frame_w: u32, frame_h: u32) -> (f32, f32) {
    let tile = tile_size as f32;
    ((tile - frame_w as f32) / 2.0, tile - frame_h as f32)
}

/// Draws `player`'s current frame (facing row, animation column) anchored to
/// its interpolated tile position.
pub fn draw_player(
    dest: &mut FrameBuffer,
    camera: &Camera2D,
    player: &Player,
    texture: &Texture,
    tile_size: u32,
    diagonal_sprites: bool,
) {
    draw_sheet_frame(
        dest,
        camera,
        &RenderEntity::player(player, texture, tile_size).with_diagonal_sprites(diagonal_sprites),
        tile_size,
    );
}

/// A character-sheet entity's frame: the sheet, the frame's cell of it, and the screen position of
/// its top-left corner (bottom-center anchored to the entity's tile, [`RenderEntity::lift`]
/// pixels up). `None` for a tile graphic or a sheet with no such cell.
pub(crate) fn sheet_frame_placement<'a>(
    camera: &Camera2D,
    entity: &RenderEntity<'a>,
    tile_size: u32,
) -> Option<(&'a Texture, Rect, (i32, i32))> {
    let EntityGraphic::Sheet { texture, .. } = entity.graphic else {
        return None;
    };
    sheet_placement(camera, entity, texture, tile_size)
}

/// `sheet`'s cell at the entity's own frame (column and facing) and the screen position of its
/// top-left corner, anchored as the entity's own sheet is. `None` for a tile graphic or a sheet
/// with no such cell.
fn sheet_placement<'a>(
    camera: &Camera2D,
    entity: &RenderEntity<'_>,
    sheet: &'a Texture,
    tile_size: u32,
) -> Option<(&'a Texture, Rect, (i32, i32))> {
    let EntityGraphic::Sheet { column, facing, .. } = entity.graphic else {
        return None;
    };
    let frame = entity.cell(sheet, column, facing)?;
    let (offset_x, offset_y) = anchor_offset(tile_size, frame.width, frame.height);
    let at = camera.world_to_screen(
        entity.world_x + offset_x,
        entity.world_y + offset_y - entity.lift,
    );
    Some((sheet, frame, at))
}

/// Hands `each` the sheet draws of a character in painting order, as `(sheet, cell, top-left)`:
/// the overlay layers of a negative slot, then the character's own sheet, then the layers of a
/// positive slot (each group in ascending slot order, [`RenderEntity::overlays`]). Every sheet
/// is cut at the character's own frame and anchored alike, so the layers line up. Nothing for a
/// tile graphic.
pub(crate) fn sheet_layers<'a>(
    camera: &Camera2D,
    entity: &RenderEntity<'a>,
    tile_size: u32,
    mut each: impl FnMut(&'a Texture, Rect, (i32, i32)),
) {
    if !matches!(entity.graphic, EntityGraphic::Sheet { .. }) {
        return;
    }
    let layers = |behind: bool| {
        entity
            .overlays
            .into_iter()
            .flat_map(|overlays| overlays.sheets())
            .filter(move |&(slot, _)| if behind { slot < 0 } else { slot > 0 })
            .filter_map(|(_, sheet)| sheet_placement(camera, entity, sheet, tile_size))
    };
    for (sheet, frame, at) in layers(true) {
        each(sheet, frame, at);
    }
    if let Some((sheet, frame, at)) = sheet_frame_placement(camera, entity, tile_size) {
        each(sheet, frame, at);
    }
    for (sheet, frame, at) in layers(false) {
        each(sheet, frame, at);
    }
}

/// Draws a character-sheet entity's frame, bottom-center anchored to the tile
/// at the entity's position, at the entity's opacity.
pub(crate) fn draw_sheet_frame(
    dest: &mut FrameBuffer,
    camera: &Camera2D,
    entity: &RenderEntity<'_>,
    tile_size: u32,
) {
    sheet_layers(camera, entity, tile_size, |texture, frame, at| {
        draw_sheet_frame_at(dest, texture, frame, at, entity, tile_size);
    });
}

/// Draws `frame` of the sheet `texture` with its top-left corner at the screen position `at`, as
/// the entity's frame ([`draw_sheet_frame`]): its opacity, tint, and the half-opacity feet on a
/// square tile.
pub(crate) fn draw_sheet_frame_at(
    dest: &mut FrameBuffer,
    texture: &Texture,
    frame: Rect,
    at: (i32, i32),
    entity: &RenderEntity<'_>,
    tile_size: u32,
) {
    sheet_frame_blits(frame, at, entity, tile_size, |src, (x, y), opacity| {
        texture.blit_rect_toned(dest, x, y, src, opacity, entity.tint);
    });
}

/// The 1:1 blits [`draw_sheet_frame_at`] draws `frame` with, as `(src, at, opacity)` (the
/// entity's tint applies to each). On a square (□) tile, with no height off the ground, the feet
/// are half a tile deep in the terrain: the bottom `tile_size / 2` rows of the frame are drawn at
/// half opacity (alpha 128), the rest as usual.
pub(crate) fn sheet_frame_blits(
    frame: Rect,
    (screen_x, screen_y): (i32, i32),
    entity: &RenderEntity<'_>,
    tile_size: u32,
    mut emit: impl FnMut(Rect, (i32, i32), u8),
) {
    let submerged = if entity.bush && entity.lift <= 0.0 {
        (tile_size / 2).min(frame.height)
    } else {
        0
    };
    if submerged == 0 {
        emit(frame, (screen_x, screen_y), entity.opacity);
        return;
    }
    let upper_height = frame.height - submerged;
    let upper = Rect::new(frame.x, frame.y, frame.width, upper_height);
    let lower = Rect::new(frame.x, frame.y + upper_height, frame.width, submerged);
    let lower_opacity = u8::try_from(u16::from(entity.opacity) * BUSH_ALPHA / 255).unwrap_or(0);
    let lower_y = screen_y.saturating_add(i32::try_from(upper_height).unwrap_or(i32::MAX));
    if upper_height > 0 {
        emit(upper, (screen_x, screen_y), entity.opacity);
    }
    emit(lower, (screen_x, lower_y), lower_opacity);
}

/// The alpha of a character's submerged feet on a square tile.
const BUSH_ALPHA: u16 = 128;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::Color;
    use pretty_assertions::assert_eq;

    #[test]
    fn slices_frames_for_every_facing_and_column() {
        // A 72 x 128 sheet: 24 x 32 frames.
        for direction in Direction::CARDINAL {
            for column in 0..3u32 {
                let row = direction.sprite_row();
                let rect = frame_rect(72, 128, column as usize, row, false).unwrap();
                let row = u32::try_from(row).unwrap();
                let expected = Rect::new(column * 24, row * 32, 24, 32);
                assert_eq!(rect, expected, "{direction:?} column {column}");
            }
        }
        assert_eq!(Direction::Down.sprite_row(), 0);
        assert_eq!(
            frame_rect(72, 128, 1, Direction::Up.sprite_row(), false),
            Some(Rect::new(24, 96, 24, 32))
        );
    }

    #[test]
    fn clamps_indices_and_rejects_tiny_sheets() {
        assert_eq!(
            frame_rect(48, 64, 9, 9, false),
            Some(Rect::new(32, 48, 16, 16))
        );
        assert_eq!(frame_rect(2, 64, 0, 0, false), None);
        assert_eq!(frame_rect(48, 3, 0, 0, false), None);
        // Remainder pixels beyond 3 x 4 whole frames are ignored.
        assert_eq!(
            frame_rect(50, 66, 2, 3, false),
            Some(Rect::new(32, 48, 16, 16))
        );
    }

    #[test]
    fn diagonal_sprites_setting_decides_the_columns() {
        // Settings byte 1 == 8: every sheet is cut into 6 columns.
        assert_eq!(sheet_columns(true), 6);
        // Without the setting every sheet has 3 columns, whatever its proportions.
        assert_eq!(sheet_columns(false), 3);
    }

    #[test]
    fn a_sheet_whose_width_does_not_divide_into_six_is_cut_in_whole_pixels() {
        // A game's 256 x 136 arrow sheet: three arrows 42 px apart, the cardinal block of a
        // 6-column cut (42 x 34 frames, the 4 spare pixels ignored). Cut in 3 columns it drew
        // two arrows per frame.
        assert_eq!(
            frame_rect(256, 136, 0, 0, true),
            Some(Rect::new(0, 0, 42, 34))
        );
        assert_eq!(
            frame_rect(256, 136, 2, 0, true),
            Some(Rect::new(84, 0, 42, 34))
        );
        assert_eq!(
            sheet_frame_rect(
                256,
                136,
                SheetLayout::Normal,
                true,
                SheetFacing::cardinal(0),
                1,
                false,
                3
            ),
            Some(Rect::new(42, 0, 42, 34))
        );
    }

    #[test]
    fn a_wide_object_sheet_is_three_columns_without_diagonal_sprites() {
        // The v2 game's `[オブジェクト]シャンデリア.png`, 288 x 256: three 96 x 64
        // frames (it was cut into six 48 px ones, halving the chandelier).
        assert_eq!(sheet_columns(false), 3);
        assert_eq!(
            frame_rect(288, 256, 1, 2, false),
            Some(Rect::new(96, 128, 96, 64))
        );
    }

    #[test]
    fn slices_6_column_sheets_from_the_left_half() {
        // 84 x 84 (Chara_Hero1_USM): 14 x 21 frames, not 28-wide pairs.
        for direction in Direction::CARDINAL {
            for column in 0..3u32 {
                let row = u32::try_from(direction.sprite_row()).unwrap();
                let rect = frame_rect(84, 84, column as usize, row as usize, true).unwrap();
                let expected = Rect::new(column * 14, row * 21, 14, 21);
                assert_eq!(rect, expected, "{direction:?} column {column}");
            }
        }
        // 84 x 80 (Special_Wolfarl): 14 x 20 frames.
        assert_eq!(
            frame_rect(84, 80, 2, 3, true),
            Some(Rect::new(28, 60, 14, 20))
        );
        // Animation columns clamp within the cardinal (left) half.
        assert_eq!(
            frame_rect(84, 84, 5, 0, true),
            Some(Rect::new(28, 0, 14, 21))
        );
    }

    #[test]
    fn slices_diagonal_facings_from_the_right_half() {
        // 84 x 84: 14 x 21 frames; the right half starts at x = 42.
        let rect = |numpad, column| {
            facing_frame_rect(84, 84, column, SheetFacing::from_numpad(numpad), true)
        };
        assert_eq!(rect(1, 1), Some(Rect::new(56, 0, 14, 21)));
        assert_eq!(rect(3, 0), Some(Rect::new(42, 21, 14, 21)));
        assert_eq!(rect(7, 2), Some(Rect::new(70, 42, 14, 21)));
        assert_eq!(rect(9, 9), Some(Rect::new(70, 63, 14, 21)));
        // Cardinal facings stay in the left half.
        assert_eq!(rect(6, 1), Some(Rect::new(14, 42, 14, 21)));
    }

    #[test]
    fn diagonals_on_3_column_sheets_use_the_horizontal_row() {
        // 72 x 128: 24 x 32 frames, no diagonal half.
        let row = |numpad| {
            let rect =
                facing_frame_rect(72, 128, 1, SheetFacing::from_numpad(numpad), false).unwrap();
            assert_eq!(rect.x, 24, "direction {numpad}");
            rect.y / 32
        };
        assert_eq!([1, 7, 3, 9].map(row), [1, 1, 2, 2]);
    }

    #[test]
    fn draws_a_single_character_from_a_6_column_sheet() {
        // 6 x 4 frames of 2 x 2; frame (col, row) is rgb(col, row, 7).
        let pixels = (0..8)
            .flat_map(|y: u8| (0..12).map(move |x: u8| Color::rgb(x / 2, y / 2, 7)))
            .collect();
        let sheet = Texture::from_rgba(12, 8, pixels).unwrap();
        assert_eq!(sheet_columns(true), 6);
        let mut fb = FrameBuffer::new(4, 4);
        draw_player(
            &mut fb,
            &Camera2D::new(4, 4),
            &Player::new(0, 0),
            &sheet,
            4,
            true,
        );
        // Facing down, neutral: only frame (1, 0), 2 px wide, centered on the tile.
        let row: Vec<_> = (0..4).map(|x| fb.get_pixel(x, 3).unwrap()).collect();
        let frame = Color::rgb(1, 0, 7);
        assert_eq!(row, vec![Color::BLACK, frame, frame, Color::BLACK]);
    }

    #[test]
    fn draws_diagonal_player_facings_from_the_right_half() {
        // 6 x 4 frames of 2 x 2; frame (col, row) is rgb(col, row, 7).
        let pixels = (0..8)
            .flat_map(|y: u8| (0..12).map(move |x: u8| Color::rgb(x / 2, y / 2, 7)))
            .collect();
        let sheet = Texture::from_rgba(12, 8, pixels).unwrap();
        for (facing, row) in [
            (Direction::DownLeft, 0),
            (Direction::DownRight, 1),
            (Direction::UpLeft, 2),
            (Direction::UpRight, 3),
        ] {
            let mut player = Player::new(0, 0);
            player.facing = facing;
            let mut fb = FrameBuffer::new(4, 4);
            draw_player(&mut fb, &Camera2D::new(4, 4), &player, &sheet, 4, true);
            // Neutral column of the right half: sheet column 4.
            assert_eq!(
                fb.get_pixel(1, 3),
                Some(Color::rgb(4, row, 7)),
                "{facing:?}"
            );
        }
    }

    #[test]
    fn anchors_bottom_center() {
        assert_eq!(anchor_offset(16, 16, 16), (0.0, 0.0));
        assert_eq!(anchor_offset(16, 24, 32), (-4.0, -16.0));
        assert_eq!(anchor_offset(16, 32, 48), (-8.0, -32.0));
        assert_eq!(anchor_offset(32, 24, 32), (4.0, 0.0));
    }

    /// A 3 x 4 sheet of 2 x 2 frames; frame `(col, row)` is `rgb(col, row, 9)`.
    fn coded_sheet() -> Texture {
        let pixels = (0..8)
            .flat_map(|y: u8| (0..6).map(move |x: u8| Color::rgb(x / 2, y / 2, 9)))
            .collect();
        Texture::from_rgba(6, 8, pixels).unwrap()
    }

    #[test]
    fn draws_the_current_frame_at_the_anchor() {
        let sheet = coded_sheet();
        let mut player = Player::new(1, 1);
        player.facing = Direction::Right;
        let mut fb = FrameBuffer::new(8, 8);
        draw_player(&mut fb, &Camera2D::new(8, 8), &player, &sheet, 4, false);

        // Tile (1, 1) spans pixels 4..8; a 2 x 2 frame sits at x 5..7, y 6..8.
        let frame = Color::rgb(1, 2, 9); // neutral column, right-facing row
        for (x, y) in [(5, 6), (6, 6), (5, 7), (6, 7)] {
            assert_eq!(fb.get_pixel(x, y), Some(frame), "({x}, {y})");
        }
        let painted = fb.pixels.iter().filter(|&&p| p != Color::BLACK).count();
        assert_eq!(painted, 4);
    }

    #[test]
    fn skips_unsliceable_textures() {
        let tiny = Texture::from_rgba(1, 1, vec![Color::RED]).unwrap();
        let mut fb = FrameBuffer::new(4, 4);
        draw_player(
            &mut fb,
            &Camera2D::new(4, 4),
            &Player::new(0, 0),
            &tiny,
            4,
            false,
        );
        assert!(fb.pixels.iter().all(|&p| p == Color::BLACK));
    }
    #[test]
    fn the_layout_follows_the_file_name_suffix() {
        use SheetLayout::{IdleWalkAnim, Normal, SeparatedStand, SingleGraphic};
        assert_eq!(
            SheetLayout::from_path("CharaChip/HeroT.png"),
            SeparatedStand
        );
        assert_eq!(
            SheetLayout::from_path("CharaChip/HeroT.PNG"),
            SeparatedStand
        );
        assert_eq!(SheetLayout::from_path("CharaChip/HeroTX.png"), IdleWalkAnim);
        assert_eq!(SheetLayout::from_path("CharaChip/HeroTX.PNG"), IdleWalkAnim);
        assert_eq!(SheetLayout::from_path("$.png"), SingleGraphic);
        assert_eq!(SheetLayout::from_path("CharaChip/Door$.PNG"), SingleGraphic);
        assert_eq!(SheetLayout::from_path("CharaChip/Standard.png"), Normal);
        // The check is case-sensitive, and "t.png" is not a suffix.
        assert_eq!(SheetLayout::from_path("CharaChip/Hero.t.png"), Normal);
        assert_eq!(SheetLayout::from_path("CharaChip/Hero.Png"), Normal);
        assert_eq!(SheetLayout::from_path(""), Normal);
    }

    #[test]
    fn the_layout_sets_the_grid() {
        use SheetLayout::{IdleWalkAnim, Normal, SeparatedStand, SingleGraphic};
        let grid =
            |layout: SheetLayout| (layout.columns(false), layout.columns(true), layout.rows());
        assert_eq!(grid(Normal), (3, 6, 4));
        assert_eq!(grid(SeparatedStand), (4, 8, 4));
        assert_eq!(grid(IdleWalkAnim), (6, 12, 4));
        assert_eq!(grid(SingleGraphic), (1, 1, 1));
    }

    #[test]
    fn a_separated_stand_sheet_is_cut_in_24_pixel_cells() {
        // `ユゥ華奢T.png`: 192 x 96, eight columns of 24 px, four rows of 24.
        let rect = |facing, pattern, idle| {
            sheet_frame_rect(
                192,
                96,
                SheetLayout::SeparatedStand,
                true,
                facing,
                pattern,
                idle,
                3,
            )
        };
        let down = SheetFacing::cardinal(0);
        // Standing: the dedicated pose in column 0, whatever the pattern.
        for pattern in 0..3 {
            assert_eq!(rect(down, pattern, true), Some(Rect::new(0, 0, 24, 24)));
        }
        // Walking: columns 1 to 3.
        for pattern in 0..3 {
            assert_eq!(
                rect(down, pattern, false),
                Some(Rect::new(
                    24 * (1 + u32::try_from(pattern).unwrap()),
                    0,
                    24,
                    24
                ))
            );
        }
        // Left is row 1, right row 2, up row 3.
        assert_eq!(
            rect(SheetFacing::cardinal(3), 1, false),
            Some(Rect::new(48, 72, 24, 24))
        );
        // The diagonal block starts at column 4 (x 96).
        let down_right = SheetFacing {
            row: 1,
            diagonal: true,
        };
        assert_eq!(rect(down_right, 0, true), Some(Rect::new(96, 24, 24, 24)));
        assert_eq!(
            rect(down_right, 2, false),
            Some(Rect::new(96 + 72, 24, 24, 24))
        );
        // Without diagonal sprites the sheet has four columns of 48 px and
        // a diagonal facing falls back to a cardinal row.
        let plain = sheet_frame_rect(
            192,
            96,
            SheetLayout::SeparatedStand,
            false,
            down_right,
            0,
            true,
            3,
        );
        assert_eq!(plain, Some(Rect::new(0, 48, 48, 24)));
    }

    #[test]
    fn an_idle_walk_sheet_idles_in_the_first_three_columns() {
        let rect = |pattern, idle| {
            sheet_frame_rect(
                288,
                96,
                SheetLayout::IdleWalkAnim,
                true,
                SheetFacing::cardinal(0),
                pattern,
                idle,
                3,
            )
        };
        // Twelve columns of 24 px: idling 0..=2, walking 3..=5.
        assert_eq!(rect(1, true), Some(Rect::new(24, 0, 24, 24)));
        assert_eq!(rect(2, false), Some(Rect::new(24 * 5, 0, 24, 24)));
        assert_eq!(rect(0, false), Some(Rect::new(72, 0, 24, 24)));
        let diagonal = sheet_frame_rect(
            288,
            96,
            SheetLayout::IdleWalkAnim,
            true,
            SheetFacing {
                row: 2,
                diagonal: true,
            },
            1,
            true,
            3,
        );
        assert_eq!(diagonal, Some(Rect::new(6 * 24 + 24, 48, 24, 24)));
    }

    #[test]
    fn a_single_graphic_is_the_whole_sheet() {
        let rect = sheet_frame_rect(
            48,
            64,
            SheetLayout::SingleGraphic,
            true,
            SheetFacing::cardinal(2),
            2,
            false,
            3,
        );
        assert_eq!(rect, Some(Rect::new(0, 0, 48, 64)));
    }

    #[test]
    fn a_normal_sheet_is_cut_as_before() {
        for (width, diagonal) in [(72, false), (144, true), (96, true)] {
            for row in 0..4 {
                for column in 0..3 {
                    let facing = SheetFacing::cardinal(row);
                    assert_eq!(
                        sheet_frame_rect(
                            width,
                            128,
                            SheetLayout::Normal,
                            diagonal,
                            facing,
                            column,
                            column == 1,
                            3
                        ),
                        facing_frame_rect(width, 128, column, facing, diagonal),
                        "{width} wide, diagonal {diagonal}, row {row}, column {column}"
                    );
                }
            }
        }
        let down_left = SheetFacing {
            row: 0,
            diagonal: true,
        };
        assert_eq!(
            sheet_frame_rect(144, 128, SheetLayout::Normal, true, down_left, 2, false, 3),
            facing_frame_rect(144, 128, 2, down_left, true)
        );
    }
}
