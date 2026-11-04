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

/// Number of frame columns in a sheet `sheet_width` wide: 6 for an
/// 8-direction sheet, else 3.
///
/// Whether sheets hold the diagonal half is the game's setting, not a
/// property of the image: Game.dat's settings byte 1 is 8
/// (`diagonal_sprites`, [`wolf_core::CharacterSettings`]). Without it every
/// sheet has 3 columns, whatever its proportions (the v2 game's 288 x 256
/// chandelier is three 96 px frames). With it, a width that divides
/// into 6 columns is an 8-direction sheet.
pub fn sheet_columns(sheet_width: u32, diagonal_sprites: bool) -> u32 {
    if diagonal_sprites && sheet_width.is_multiple_of(SPRITE_SHEET_COLS_8DIR) {
        SPRITE_SHEET_COLS_8DIR
    } else {
        SPRITE_SHEET_COLS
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
    pub diagonal: bool,
}

impl SheetFacing {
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
    let columns = sheet_columns(sheet_width, diagonal_sprites);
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

/// Draws a character-sheet entity's frame, bottom-center anchored to the tile
/// at the entity's position, at the entity's opacity.
pub(crate) fn draw_sheet_frame(
    dest: &mut FrameBuffer,
    camera: &Camera2D,
    entity: &RenderEntity<'_>,
    tile_size: u32,
) {
    let EntityGraphic::Sheet {
        texture,
        column,
        facing,
    } = entity.graphic
    else {
        return;
    };
    let Some(frame) = facing_frame_rect(
        texture.width,
        texture.height,
        column,
        facing,
        entity.diagonal_sprites,
    ) else {
        return;
    };
    let (offset_x, offset_y) = anchor_offset(tile_size, frame.width, frame.height);
    let (screen_x, screen_y) = camera.world_to_screen(
        entity.world_x + offset_x,
        entity.world_y + offset_y - entity.lift,
    );
    // On a square (□) tile, with no height off the ground, the feet are half a
    // tile deep in the terrain: the bottom `tile_size / 2` rows of the
    // frame are drawn at half opacity (alpha 128), the rest as usual.
    let submerged = if entity.bush && entity.lift <= 0.0 {
        (tile_size / 2).min(frame.height)
    } else {
        0
    };
    if submerged == 0 {
        texture.blit_rect_toned(dest, screen_x, screen_y, frame, entity.opacity, entity.tint);
        return;
    }
    let upper_height = frame.height - submerged;
    let upper = Rect::new(frame.x, frame.y, frame.width, upper_height);
    let lower = Rect::new(frame.x, frame.y + upper_height, frame.width, submerged);
    let lower_opacity = u8::try_from(u16::from(entity.opacity) * BUSH_ALPHA / 255).unwrap_or(0);
    let lower_y = screen_y.saturating_add(i32::try_from(upper_height).unwrap_or(i32::MAX));
    if upper_height > 0 {
        texture.blit_rect_toned(dest, screen_x, screen_y, upper, entity.opacity, entity.tint);
    }
    texture.blit_rect_toned(dest, screen_x, lower_y, lower, lower_opacity, entity.tint);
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
        // Settings byte 1 == 8: a width that divides into 6 columns holds
        // the diagonal half (sizes from the Sample Game's CharaChip).
        for width in [84, 96, 72, 180, 240] {
            assert_eq!(sheet_columns(width, true), 6, "width {width}");
        }
        // A width that does not divide stays 3 columns.
        assert_eq!(sheet_columns(50, true), 3);
        // Without the setting every sheet has 3 columns, whatever its
        // proportions.
        for width in [84, 96, 72, 180, 240, 288, 50] {
            assert_eq!(sheet_columns(width, false), 3, "width {width}");
        }
        // No overflow at the extremes.
        assert_eq!(sheet_columns(u32::MAX - 3, true), 6);
        assert_eq!(sheet_columns(u32::MAX, true), 3);
    }

    #[test]
    fn a_wide_object_sheet_is_three_columns_without_diagonal_sprites() {
        // The v2 game's `[オブジェクト]シャンデリア.png`, 288 x 256: three 96 x 64
        // frames (it was cut into six 48 px ones, halving the chandelier).
        assert_eq!(sheet_columns(288, false), 3);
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
        assert_eq!(sheet_columns(12, true), 6);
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
}
