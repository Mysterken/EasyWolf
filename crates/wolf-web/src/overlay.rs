//! The settings overlay on the page: a second `<canvas>` laid over the whole viewport, above the
//! game and the touch gamepad, that shows the pixels of a [`wolf_host::OverlayLayer`] (the
//! settings modal, the diagnostic HUD and the gear button). It takes no input of its own
//! (`pointer-events: none`); the game canvas under it hears the pointer, and the runner turns the
//! position into the layer's pixels with [`OverlayCanvas::to_buffer`].
//!
//! The layer is drawn at the size the page shows the canvas in device pixels, so the text stays
//! sharp. Only what the canvas lacks is copied to it ([`OverlayLayer::upload_since`]): nothing
//! while the layer stands still, the changed rectangles after one change, the whole layer after a
//! missed change, a new size or [`OverlayCanvas::invalidate`].

use js_sys::Uint8ClampedArray;
use wasm_bindgen::{JsCast, JsValue};
use web_sys::{CanvasRenderingContext2d, Document, HtmlCanvasElement, ImageData};
use wolf_host::{LayerRect, LayerUpload, OverlayLayer};

use crate::presenter::buffer_size;

/// The canvas laid over the page.
pub struct OverlayCanvas {
    canvas: HtmlCanvasElement,
    context: CanvasRenderingContext2d,
    /// The layer as the canvas holds it, and the array its pixels are written in place to.
    image: Option<(ImageData, Uint8ClampedArray)>,
    /// One row of bytes, reused.
    row: Vec<u8>,
    /// The [`OverlayLayer::revision`] the canvas holds; `None` when it may hold anything.
    shown: Option<u64>,
}

impl OverlayCanvas {
    /// Lays a new canvas over the page, right after `game`.
    ///
    /// # Errors
    ///
    /// The page cannot make a canvas or give it a 2D context.
    pub fn new(document: &Document, game: &HtmlCanvasElement) -> Result<Self, JsValue> {
        let canvas: HtmlCanvasElement = document.create_element("canvas")?.dyn_into()?;
        canvas.set_id("wolf-overlay");
        canvas.set_attribute("aria-hidden", "true")?;
        canvas.set_attribute(
            "style",
            "position:fixed;inset:0;width:100%;height:100%;pointer-events:none;z-index:10;",
        )?;
        game.insert_adjacent_element("afterend", &canvas)?;
        let context = canvas
            .get_context("2d")?
            .ok_or_else(|| JsValue::from_str("the overlay has no 2D context"))?
            .dyn_into::<CanvasRenderingContext2d>()?;
        Ok(Self {
            canvas,
            context,
            image: None,
            row: Vec::new(),
            shown: None,
        })
    }

    /// The size the layer is drawn at: the canvas as the page shows it, in device pixels.
    pub fn buffer_size(&self) -> (u32, u32) {
        let ratio = web_sys::window().map_or(1.0, |window| window.device_pixel_ratio());
        buffer_size(
            (self.canvas.client_width(), self.canvas.client_height()),
            ratio,
        )
    }

    /// The layer pixel under the page position `client` (CSS pixels from the viewport's corner).
    pub fn to_buffer(&self, client: (f64, f64)) -> (i32, i32) {
        let rect = self.canvas.get_bounding_client_rect();
        let (width, height) = self.buffer_size();
        let across = if rect.width() > 0.0 {
            f64::from(width) / rect.width()
        } else {
            1.0
        };
        let down = if rect.height() > 0.0 {
            f64::from(height) / rect.height()
        } else {
            1.0
        };
        #[allow(clippy::cast_possible_truncation)]
        (
            ((client.0 - rect.left()) * across).round() as i32,
            ((client.1 - rect.top()) * down).round() as i32,
        )
    }

    /// The canvas may have lost what it showed: the next [`Self::show`] copies the whole layer.
    pub fn invalidate(&mut self) {
        self.shown = None;
    }

    /// Brings the canvas up to date with `layer`.
    ///
    /// # Errors
    ///
    /// The browser refuses the image data or the draw.
    pub fn show(&mut self, layer: &OverlayLayer) -> Result<(), JsValue> {
        let (width, height) = layer.size();
        if width == 0 || height == 0 {
            self.image = None;
            self.shown = None;
            self.canvas.set_width(1);
            self.canvas.set_height(1);
            return Ok(());
        }
        if (self.canvas.width(), self.canvas.height()) != (width, height) || self.image.is_none() {
            // Sizing the canvas clears it: the whole layer goes back on.
            self.canvas.set_width(width);
            self.canvas.set_height(height);
            let image = ImageData::new_with_sw(width, height)?;
            // `ImageData::data()` returns a copy; the `data` property is the array the canvas
            // reads.
            let pixels = js_sys::Reflect::get(&image, &JsValue::from_str("data"))?.dyn_into()?;
            self.image = Some((image, pixels));
            self.shown = None;
        }
        match layer.upload_since(self.shown) {
            LayerUpload::Current => return Ok(()),
            LayerUpload::Changed(rects) => {
                for rect in rects {
                    self.put(layer, *rect)?;
                }
            }
            LayerUpload::Whole => self.put_whole(layer)?,
        }
        self.shown = Some(layer.revision());
        Ok(())
    }

    fn put_whole(&mut self, layer: &OverlayLayer) -> Result<(), JsValue> {
        let (width, height) = layer.size();
        self.put(
            layer,
            LayerRect {
                x: 0,
                y: 0,
                width,
                height,
            },
        )
    }

    /// Copies the pixels of `rect` into the image and puts that part of it on the canvas.
    fn put(&mut self, layer: &OverlayLayer, rect: LayerRect) -> Result<(), JsValue> {
        let Some((image, pixels)) = &self.image else {
            return Ok(());
        };
        let (width, _) = layer.size();
        for (row, colors) in (rect.y..rect.y + rect.height).zip(layer.rows(rect)) {
            self.row.clear();
            for color in colors {
                // The layer is premultiplied; a canvas `ImageData` is straight alpha. Only the
                // rows the overlay changed are converted, and the browser composites the page
                // itself, so there is no GPU blend to leave this to.
                let color = color.unpremultiplied();
                self.row
                    .extend_from_slice(&[color.r, color.g, color.b, color.a]);
            }
            let start = (row * width + rect.x) * 4;
            let end = start + rect.width * 4;
            pixels.subarray(start, end).copy_from(&self.row);
        }
        self.context
            .put_image_data_with_dirty_x_and_dirty_y_and_dirty_width_and_dirty_height(
                image,
                0.0,
                0.0,
                f64::from(rect.x),
                f64::from(rect.y),
                f64::from(rect.width),
                f64::from(rect.height),
            )
    }
}
