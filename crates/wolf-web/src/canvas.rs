//! Presents the software renderer's frame on a `<canvas>`: the canvas runs
//! at the game's resolution and the page scales it with CSS.

use wasm_bindgen::{JsCast, JsValue};
use web_sys::{CanvasRenderingContext2d, HtmlCanvasElement, ImageData};
use wolf_render::FrameBuffer;

use crate::presenter::FilterMode;

/// Writes `frame` into `rgba` as `[r, g, b, 255]` bytes, resizing it to
/// fit. The canvas would show the page through translucent pixels; the
/// desktop window ignores alpha the same way.
pub fn fill_rgba(frame: &FrameBuffer, rgba: &mut Vec<u8>) {
    rgba.resize(frame.pixels.len() * 4, 0);
    for (out, pixel) in rgba.as_chunks_mut::<4>().0.iter_mut().zip(&frame.pixels) {
        *out = [pixel.r, pixel.g, pixel.b, u8::MAX];
    }
}

/// The canvas, with one `ImageData` reused for every frame.
pub struct CanvasPresenter {
    canvas: HtmlCanvasElement,
    context: CanvasRenderingContext2d,
    image: ImageData,
    /// The `ImageData`'s own pixel array, written in place each frame.
    image_pixels: js_sys::Uint8ClampedArray,
    /// The frame as RGBA bytes, kept between frames to avoid reallocating.
    rgba: Vec<u8>,
}

impl CanvasPresenter {
    /// Sizes `canvas` to `width` x `height` pixels and takes its 2D context.
    pub fn new(canvas: HtmlCanvasElement, width: u32, height: u32) -> Result<Self, JsValue> {
        let context = canvas
            .get_context("2d")?
            .ok_or_else(|| JsValue::from_str("the canvas has no 2D context"))?
            .dyn_into::<CanvasRenderingContext2d>()?;
        let (image, image_pixels) = image_data(width, height)?;
        canvas.set_width(width);
        canvas.set_height(height);
        Ok(Self {
            canvas,
            context,
            image,
            image_pixels,
            rgba: Vec::new(),
        })
    }

    /// Returns the canvas element drawn on.
    pub fn canvas(&self) -> &HtmlCanvasElement {
        &self.canvas
    }

    /// Sets how the page's CSS samples the canvas when it scales it (`image-rendering`).
    pub fn set_display(&mut self, filter: FilterMode) {
        let _ = self
            .canvas
            .style()
            .set_property("image-rendering", filter.image_rendering());
    }

    /// Draws `frame` at the canvas origin, resizing the canvas first if the
    /// frame's size changed.
    pub fn present(&mut self, frame: &FrameBuffer) -> Result<(), JsValue> {
        if (self.image.width(), self.image.height()) != (frame.width, frame.height) {
            (self.image, self.image_pixels) = image_data(frame.width, frame.height)?;
            self.canvas.set_width(frame.width);
            self.canvas.set_height(frame.height);
        }
        fill_rgba(frame, &mut self.rgba);
        if self.rgba.len() != self.image_pixels.length() as usize {
            return Err(JsValue::from_str("frame and canvas sizes differ"));
        }
        self.image_pixels.copy_from(&self.rgba);
        self.context.put_image_data(&self.image, 0.0, 0.0)
    }
}

/// A `width` x `height` `ImageData` and its pixel array.
fn image_data(width: u32, height: u32) -> Result<(ImageData, js_sys::Uint8ClampedArray), JsValue> {
    let image = ImageData::new_with_sw(width.max(1), height.max(1))?;
    // `ImageData::data()` returns a copy; the `data` property is the array
    // the canvas reads.
    let pixels = js_sys::Reflect::get(&image, &JsValue::from_str("data"))?.dyn_into()?;
    Ok((image, pixels))
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use wolf_render::Color;

    #[test]
    fn frames_become_opaque_rgba_bytes() {
        let mut frame = FrameBuffer::new(2, 1);
        frame.set_pixel(0, 0, Color::rgba(10, 20, 30, 40));
        frame.set_pixel(1, 0, Color::rgb(200, 150, 100));
        let mut rgba = vec![9; 3];
        fill_rgba(&frame, &mut rgba);
        assert_eq!(rgba, vec![10, 20, 30, 255, 200, 150, 100, 255]);
        // Reused for a smaller frame.
        fill_rgba(&FrameBuffer::new(1, 1), &mut rgba);
        assert_eq!(rgba, vec![0, 0, 0, 255]);
    }
}
