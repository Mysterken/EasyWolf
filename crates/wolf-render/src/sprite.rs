//! Character sprite sheet slicing and bottom-center tile anchoring.

use wolf_core::Player;

use crate::camera::Camera2D;
use crate::framebuffer::FrameBuffer;
use crate::texture::{Rect, Texture};

/// Character sheets have 3 animation columns per facing...
pub const SPRITE_SHEET_COLS: u32 = 3;
/// ...and 4 facing rows (down, left, right, up).
pub const SPRITE_SHEET_ROWS: u32 = 4;
/// 8-direction sheets add the 4 diagonal facings as 3 more columns on the
/// right; the cardinal facings stay in the left 3 columns.
pub const SPRITE_SHEET_COLS_8DIR: u32 = 6;

/// Number of frame columns in a `sheet_width` x `sheet_height` sheet: 6 for an
/// 8-direction sheet, else 3.
///
/// A sheet is 8-direction when its width divides into 6 columns and slicing it
/// into 3 would give frames wider than they are tall. Each of those wide "frames"
/// would hold two characters side by side; real 3-column frames are as tall as
/// or taller than they are wide (24 x 32, 32 x 32, 32 x 48).
pub fn sheet_columns(sheet_width: u32, sheet_height: u32) -> u32 {
    let width_4dir_frames = u64::from(sheet_width) * u64::from(SPRITE_SHEET_ROWS);
    let height_4dir_frames = u64::from(sheet_height) * u64::from(SPRITE_SHEET_COLS);
    // Compares frame width (w / 3) with frame height (h / 4) without rounding.
    if sheet_width % SPRITE_SHEET_COLS_8DIR == 0 && width_4dir_frames > height_4dir_frames {
        SPRITE_SHEET_COLS_8DIR
    } else {
        SPRITE_SHEET_COLS
    }
}

/// Source rectangle of the frame at animation `column` and facing `row` of a
/// `sheet_width` x `sheet_height` sheet (3 or 6 columns, see [`sheet_columns`]),
/// or `None` if the sheet is too small to slice. Out-of-range indices are
/// clamped to the last animation column / facing row.
pub fn frame_rect(sheet_width: u32, sheet_height: u32, column: usize, row: usize) -> Option<Rect> {
    let frame_w = sheet_width / sheet_columns(sheet_width, sheet_height);
    let frame_h = sheet_height / SPRITE_SHEET_ROWS;
    if frame_w == 0 || frame_h == 0 {
        return None;
    }
    let col = u32::try_from(column)
        .unwrap_or(u32::MAX)
        .min(SPRITE_SHEET_COLS - 1);
    let row = u32::try_from(row)
        .unwrap_or(u32::MAX)
        .min(SPRITE_SHEET_ROWS - 1);
    Some(Rect::new(col * frame_w, row * frame_h, frame_w, frame_h))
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
) {
    let Some(frame) = frame_rect(
        texture.width,
        texture.height,
        player.animation_column(),
        player.facing.sprite_row(),
    ) else {
        return;
    };
    let (world_x, world_y) = player.render_position(tile_size as f32);
    let (offset_x, offset_y) = anchor_offset(tile_size, frame.width, frame.height);
    let (screen_x, screen_y) = camera.world_to_screen(world_x + offset_x, world_y + offset_y);
    texture.blit_rect(dest, screen_x, screen_y, frame);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::Color;
    use pretty_assertions::assert_eq;
    use wolf_core::Direction;

    #[test]
    fn slices_frames_for_every_facing_and_column() {
        // A 72 x 128 sheet: 24 x 32 frames.
        for direction in Direction::ALL {
            for column in 0..3u32 {
                let row = direction.sprite_row();
                let rect = frame_rect(72, 128, column as usize, row).unwrap();
                let row = u32::try_from(row).unwrap();
                let expected = Rect::new(column * 24, row * 32, 24, 32);
                assert_eq!(rect, expected, "{direction:?} column {column}");
            }
        }
        assert_eq!(Direction::Down.sprite_row(), 0);
        assert_eq!(
            frame_rect(72, 128, 1, Direction::Up.sprite_row()),
            Some(Rect::new(24, 96, 24, 32))
        );
    }

    #[test]
    fn clamps_indices_and_rejects_tiny_sheets() {
        assert_eq!(frame_rect(48, 64, 9, 9), Some(Rect::new(32, 48, 16, 16)));
        assert_eq!(frame_rect(2, 64, 0, 0), None);
        assert_eq!(frame_rect(48, 3, 0, 0), None);
        // Remainder pixels beyond 3 x 4 whole frames are ignored.
        assert_eq!(frame_rect(50, 66, 2, 3), Some(Rect::new(32, 48, 16, 16)));
    }

    #[test]
    fn detects_8_direction_sheets() {
        // Sizes from the WOLF sample game's CharaChip folder.
        let six = [
            (84, 84),
            (84, 80),
            (84, 76),
            (96, 92),
            (72, 40),
            (180, 96),
            (240, 112),
        ];
        for (w, h) in six {
            assert_eq!(sheet_columns(w, h), 6, "{w}x{h}");
        }
        // 3-column frames as tall as or taller than wide, or a width not
        // divisible by 6, stay 3 columns.
        let three = [
            (72, 128),
            (96, 128),
            (48, 64),
            (96, 192),
            (50, 20),
            (84, 112),
        ];
        for (w, h) in three {
            assert_eq!(sheet_columns(w, h), 3, "{w}x{h}");
        }
        // No overflow at the extremes.
        assert_eq!(sheet_columns(u32::MAX - 3, 1), 6);
        assert_eq!(sheet_columns(u32::MAX, u32::MAX), 3);
    }

    #[test]
    fn slices_6_column_sheets_from_the_left_half() {
        // 84 x 84 (Chara_Hero1_USM): 14 x 21 frames, not 28-wide pairs.
        for direction in Direction::ALL {
            for column in 0..3u32 {
                let row = u32::try_from(direction.sprite_row()).unwrap();
                let rect = frame_rect(84, 84, column as usize, row as usize).unwrap();
                let expected = Rect::new(column * 14, row * 21, 14, 21);
                assert_eq!(rect, expected, "{direction:?} column {column}");
            }
        }
        // 84 x 80 (Special_Wolfarl): 14 x 20 frames.
        assert_eq!(frame_rect(84, 80, 2, 3), Some(Rect::new(28, 60, 14, 20)));
        // Animation columns clamp within the cardinal (left) half.
        assert_eq!(frame_rect(84, 84, 5, 0), Some(Rect::new(28, 0, 14, 21)));
    }

    #[test]
    fn draws_a_single_character_from_a_6_column_sheet() {
        // 6 x 4 frames of 2 x 2; frame (col, row) is rgb(col, row, 7).
        let pixels = (0..8)
            .flat_map(|y: u8| (0..12).map(move |x: u8| Color::rgb(x / 2, y / 2, 7)))
            .collect();
        let sheet = Texture::from_rgba(12, 8, pixels).unwrap();
        assert_eq!(sheet_columns(12, 8), 6);
        let mut fb = FrameBuffer::new(4, 4);
        draw_player(&mut fb, &Camera2D::new(4, 4), &Player::new(0, 0), &sheet, 4);
        // Facing down, neutral: only frame (1, 0), 2 px wide, centered on the tile.
        let row: Vec<_> = (0..4).map(|x| fb.get_pixel(x, 3).unwrap()).collect();
        let frame = Color::rgb(1, 0, 7);
        assert_eq!(row, vec![Color::BLACK, frame, frame, Color::BLACK]);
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
        draw_player(&mut fb, &Camera2D::new(8, 8), &player, &sheet, 4);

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
        draw_player(&mut fb, &Camera2D::new(4, 4), &Player::new(0, 0), &tiny, 4);
        assert!(fb.pixels.iter().all(|&p| p == Color::BLACK));
    }
}
