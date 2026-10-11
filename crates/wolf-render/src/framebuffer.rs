//! Platform-agnostic software RGBA surface.

use crate::color::Color;

/// A `width` x `height` row-major pixel surface. Writes outside it are clipped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameBuffer {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<Color>,
}

impl FrameBuffer {
    /// A buffer filled with opaque black.
    pub fn new(width: u32, height: u32) -> Self {
        let size = (width as usize).saturating_mul(height as usize);
        Self {
            width,
            height,
            pixels: vec![Color::BLACK; size],
        }
    }

    pub fn clear(&mut self, color: Color) {
        self.pixels.fill(color);
    }

    /// Replaces the pixel at `(x, y)`; a no-op outside the buffer.
    #[inline]
    pub fn set_pixel(&mut self, x: i32, y: i32, color: Color) {
        if let Some(pixel) = self.pixel_mut(x, y) {
            *pixel = color;
        }
    }

    /// Composites `color` over the pixel at `(x, y)`; a no-op outside the buffer.
    #[inline]
    pub fn blend_pixel(&mut self, x: i32, y: i32, color: Color) {
        if let Some(pixel) = self.pixel_mut(x, y) {
            *pixel = color.blend_over(*pixel);
        }
    }

    #[inline]
    pub fn get_pixel(&self, x: u32, y: u32) -> Option<Color> {
        self.index(x, y).and_then(|i| self.pixels.get(i)).copied()
    }

    /// Pixels packed as `0xAARRGGBB`, for desktop window presentation.
    pub fn to_argb_u32_vec(&self) -> Vec<u32> {
        self.pixels.iter().map(|c| c.to_u32_argb()).collect()
    }

    /// Pixels as `[r, g, b, a]` bytes, for GPU texture upload.
    pub fn to_rgba_bytes(&self) -> Vec<u8> {
        self.pixels
            .iter()
            .flat_map(|c| [c.r, c.g, c.b, c.a])
            .collect()
    }

    fn index(&self, x: u32, y: u32) -> Option<usize> {
        (x < self.width && y < self.height).then(|| y as usize * self.width as usize + x as usize)
    }

    fn pixel_mut(&mut self, x: i32, y: i32) -> Option<&mut Color> {
        let index = self.index(u32::try_from(x).ok()?, u32::try_from(y).ok()?)?;
        self.pixels.get_mut(index)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn new_has_dimensions_and_black_pixels() {
        let fb = FrameBuffer::new(4, 3);
        assert_eq!((fb.width, fb.height, fb.pixels.len()), (4, 3, 12));
        assert!(fb.pixels.iter().all(|&p| p == Color::BLACK));
        assert_eq!(FrameBuffer::new(0, 5).pixels.len(), 0);
    }

    #[test]
    fn clear_fills_every_pixel() {
        let mut fb = FrameBuffer::new(3, 2);
        fb.clear(Color::BLUE);
        assert!(fb.pixels.iter().all(|&p| p == Color::BLUE));
    }

    #[test]
    fn set_and_get_pixel() {
        let mut fb = FrameBuffer::new(4, 3);
        fb.set_pixel(3, 2, Color::RED);
        assert_eq!(fb.get_pixel(3, 2), Some(Color::RED));
        assert_eq!(fb.pixels[2 * 4 + 3], Color::RED);
        assert_eq!(fb.get_pixel(0, 0), Some(Color::BLACK));
        assert_eq!(fb.get_pixel(4, 0), None);
        assert_eq!(fb.get_pixel(0, 3), None);
    }

    #[test]
    fn writes_outside_are_clipped() {
        let mut fb = FrameBuffer::new(2, 2);
        let before = fb.clone();
        for (x, y) in [(-1, 0), (0, -1), (2, 0), (0, 2), (i32::MIN, i32::MAX)] {
            fb.set_pixel(x, y, Color::RED);
            fb.blend_pixel(x, y, Color::RED);
        }
        assert_eq!(fb, before);
    }

    #[test]
    fn blend_pixel_composites() {
        let mut fb = FrameBuffer::new(1, 1);
        fb.blend_pixel(0, 0, Color::rgba(255, 255, 255, 128));
        assert_eq!(fb.get_pixel(0, 0), Some(Color::rgb(128, 128, 128)));
        fb.blend_pixel(0, 0, Color::TRANSPARENT);
        assert_eq!(fb.get_pixel(0, 0), Some(Color::rgb(128, 128, 128)));
    }

    #[test]
    fn exports_packed_and_byte_layouts() {
        let mut fb = FrameBuffer::new(2, 1);
        fb.set_pixel(0, 0, Color::rgba(1, 2, 3, 4));
        fb.set_pixel(1, 0, Color::WHITE);
        assert_eq!(fb.to_argb_u32_vec(), vec![0x0401_0203, 0xFFFF_FFFF]);
        assert_eq!(fb.to_rgba_bytes(), vec![1, 2, 3, 4, 255, 255, 255, 255]);
    }
}
