//! Screen transitions of commands 161 / 162: the frame frozen by
//! "Prepare Transition", laid over the live scene while "Execute
//! Transition" fades it out.

use crate::color::Color;
use crate::framebuffer::FrameBuffer;

/// Lays `frozen` over `dest` at `alpha` (Game.exe draws the frozen screen
/// with `SetDrawBlendMode(DX_BLENDMODE_ALPHA, alpha)`). Buffers
/// of different sizes blend over their common area.
pub fn apply_transition(dest: &mut FrameBuffer, frozen: &FrameBuffer, alpha: u8) {
    if alpha == 0 {
        return;
    }
    let a = u32::from(alpha);
    let mix = |dst: u8, src: u8| {
        let value = (u32::from(src) * a + u32::from(dst) * (255 - a)) / 255;
        u8::try_from(value).unwrap_or(u8::MAX)
    };
    let width = dest.width.min(frozen.width) as usize;
    let height = dest.height.min(frozen.height) as usize;
    for y in 0..height {
        let row = y * dest.width as usize;
        let src_row = y * frozen.width as usize;
        for x in 0..width {
            let (Some(pixel), Some(&src)) =
                (dest.pixels.get_mut(row + x), frozen.pixels.get(src_row + x))
            else {
                continue;
            };
            *pixel = Color {
                r: mix(pixel.r, src.r),
                g: mix(pixel.g, src.g),
                b: mix(pixel.b, src.b),
                a: pixel.a,
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn blends_the_frozen_frame_over_the_scene() {
        let mut scene = FrameBuffer::new(2, 1);
        scene.clear(Color::rgb(0, 0, 200));
        let mut frozen = FrameBuffer::new(3, 1);
        frozen.clear(Color::rgb(255, 0, 0));
        apply_transition(&mut scene, &frozen, 51);
        assert_eq!(scene.pixels[0], Color::rgb(51, 0, 160));
        let before = scene.clone();
        apply_transition(&mut scene, &frozen, 0);
        assert_eq!(scene, before, "alpha 0 changes nothing");
        apply_transition(&mut scene, &frozen, 255);
        assert_eq!(scene.pixels[1], Color::rgb(255, 0, 0));
    }
}
