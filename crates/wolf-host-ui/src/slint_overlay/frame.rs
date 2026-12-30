//! The settings modal's frame: drawing what changed of it, and handing that to the overlay layer,
//! with what a presenter needs to move a sliding drawer.

use super::*;

/// The alignment a part of the window is drawn again with. Slint finds the items of a dirty
/// region in logical pixels and draws them rounded to window pixels, so that a neighbour that
/// rounds onto the region's edge is left out and its row stays blank. With any alignment set it
/// looks a logical pixel further on every side. An alignment has to divide the window's side:
/// the smallest divisor of the width or the height is used.
fn redraw_alignment((width, height): (u32, u32)) -> (u16, u16) {
    let divisor = |side: u32| (2..=side).find(|d| side.is_multiple_of(*d)).unwrap_or(2);
    let (across, down) = (divisor(width), divisor(height));
    let narrow = |d: u32| u16::try_from(d).unwrap_or(u16::MAX);
    if across <= down {
        (narrow(across), 1)
    } else {
        (1, narrow(down))
    }
}

/// Adds a drawn rectangle to `dirty`, leaving out what another one already holds.
fn push_dirty(dirty: &mut Vec<HudBounds>, rect: HudBounds) {
    let holds = |a: &HudBounds, b: &HudBounds| {
        a.x <= b.x
            && a.y <= b.y
            && a.x.saturating_add_unsigned(a.width) >= b.x.saturating_add_unsigned(b.width)
            && a.y.saturating_add_unsigned(a.height) >= b.y.saturating_add_unsigned(b.height)
    };
    if dirty.iter().any(|held| holds(held, &rect)) {
        return;
    }
    dirty.retain(|held| !holds(&rect, held));
    dirty.push(rect);
}

impl SlintOverlay {
    /// Draws the modal if anything changed since the last draw and returns whether it did. The
    /// frame is then available from [`Self::copy_to_layer`] and [`Self::render`].
    pub fn refresh(&mut self) -> bool {
        if self.buffer.is_empty() {
            return false;
        }
        let japanese = wolf_text::system_language() == wolf_text::Language::Japanese;
        self.ui.set_system_japanese(japanese);
        if crate::slint_platform::follow_language(&self.ui.global::<wolf_ui::Tr<'_>>()) {
            self.push_policy();
            self.repaint_all = true;
            self.window.request_redraw();
        }
        let stride = self.size.0 as usize;
        let now = slint_platform::now();
        let settles = self.settles_at().is_some_and(|due| now >= due);
        if settles {
            self.window.request_redraw();
        }
        let whole = std::mem::take(&mut self.repaint_all) || settles;
        let (across, down) = redraw_alignment(self.size);
        let buffer = &mut self.buffer;
        let dirty = &mut self.dirty;
        let drew = self.window.draw_if_needed(|renderer| {
            renderer.set_dirty_region_alignment(across, down);
            if whole {
                // Changing the type forgets what was drawn, so everything is drawn again.
                renderer.set_repaint_buffer_type(RepaintBufferType::NewBuffer);
                renderer.set_repaint_buffer_type(RepaintBufferType::ReusedBuffer);
            }
            let region = renderer.render(buffer, stride);
            for (position, size) in region.iter() {
                let rect = HudBounds {
                    x: position.x,
                    y: position.y,
                    width: size.width,
                    height: size.height,
                };
                push_dirty(dirty, rect);
            }
        });
        self.fresh |= drew;
        if drew {
            self.patched = (!whole).then_some(now);
            self.glide.drawn();
        }
        drew
    }

    /// When a modal drawn in parts is drawn whole again: a moment after its last change, with
    /// nothing moving and nothing held. Slint draws a path once for every dirty rectangle that
    /// covers it, so where two overlap an icon's soft edge is laid on twice; the picture that
    /// stays is exact.
    pub(super) fn settles_at(&self) -> Option<Duration> {
        if self.held || self.drawer.is_moving() || self.window.has_active_animations() {
            return None;
        }
        self.patched.map(|at| at.saturating_add(SETTLE_AFTER))
    }

    /// Draws the modal if anything changed and writes the frame to `output`, row-major, one
    /// premultiplied `0xAARRGGBB` per pixel, `width * height` of them. Returns whether it wrote.
    pub fn render(&mut self, output: &mut [u32]) -> bool {
        self.refresh();
        if !std::mem::take(&mut self.fresh) {
            return false;
        }
        for (target, pixel) in output.iter_mut().zip(&self.buffer) {
            *target = u32::from(pixel.alpha) << 24
                | u32::from(pixel.red) << 16
                | u32::from(pixel.green) << 8
                | u32::from(pixel.blue);
        }
        true
    }

    /// Whether the last frame has not been taken since it was drawn.
    pub fn has_fresh_frame(&self) -> bool {
        self.fresh
    }

    /// How a layer holding the modal is drawn while the drawer is not in place: the frame is
    /// drawn with the drawer in place, and moved from there. `None` once it has arrived, and for
    /// a dialog.
    pub(crate) fn slide(&self) -> Option<LayerSlide> {
        let progress = self.drawer.progress();
        if progress >= 1.0 {
            return None;
        }
        let card = self.card_bounds()?;
        let backdrop = self.buffer.first()?.alpha;
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            clippy::cast_precision_loss
        )]
        let (offset, dim) = (
            (card.width as f32 * (1.0 - progress)).round() as u32,
            (f32::from(backdrop) * progress).round() as u8,
        );
        Some(LayerSlide {
            left: u32::try_from(card.x).ok()?,
            offset,
            dim,
        })
    }

    /// The strip of the card's left edge: the only part of a drawer's card the backdrop shows
    /// through, around its rounded corners.
    pub(crate) fn card_edge(&self) -> Option<HudBounds> {
        let card = self.card_bounds()?;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let radius = (CARD_RADIUS * self.scale).ceil() as u32;
        Some(HudBounds {
            width: card.width.min(radius + 2 * card::CARD_BLEED),
            ..card
        })
    }

    /// Takes the backdrop out of the card's edge in `pixels`, a copy of the frame, so that a
    /// presenter can lay the card over a backdrop of another strength. The backdrop is black,
    /// so it is in the alpha alone.
    pub(crate) fn lift_card(&self, pixels: &mut [Color]) {
        let (Some(edge), Some(backdrop)) = (self.card_edge(), self.buffer.first()) else {
            return;
        };
        let backdrop = u32::from(backdrop.alpha);
        let through = 255 - backdrop;
        if through == 0 {
            return;
        }
        let stride = self.size.0 as usize;
        let left = usize::try_from(edge.x).unwrap_or(0);
        for row in pixels.chunks_exact_mut(stride).take(edge.height as usize) {
            let Some(span) = row.get_mut(left..left + edge.width as usize) else {
                continue;
            };
            for pixel in span.iter_mut().filter(|pixel| pixel.a < 255) {
                let over = u32::from(pixel.a).saturating_sub(backdrop);
                pixel.a = u8::try_from((over * 255 + through / 2) / through).unwrap_or(255);
            }
        }
    }

    /// Whether the drawer is sliding in or out.
    #[cfg(test)]
    pub(crate) fn drawer_is_moving(&self) -> bool {
        self.drawer.is_moving()
    }

    /// Where the card stands in the window, in window pixels: the dialog in the middle, or, once
    /// it is in place, the drawer's strip on the right edge as high as the window. Outside it
    /// there is only the dimmed backdrop. `None` before the window has a size.
    pub fn card_bounds(&self) -> Option<HudBounds> {
        card::card_rect(self.presentation(), self.size, self.scale)
    }

    /// Like [`Self::copy_to_layer`], for the pixels of `region` alone (clipped to the window): the
    /// rest of the frame is not read, nor the rest of the layer written.
    pub fn copy_region_to_layer(&mut self, pixels: &mut [Color], region: HudBounds) {
        self.fresh = false;
        let stride = self.size.0 as usize;
        let left = usize::try_from(region.x).unwrap_or(0).min(stride);
        let right = left.saturating_add(region.width as usize).min(stride);
        let top = usize::try_from(region.y).unwrap_or(0);
        let bottom = top.saturating_add(region.height as usize);
        for row in top..bottom.min(self.size.1 as usize) {
            let (start, end) = (row * stride + left, row * stride + right);
            let (Some(targets), Some(sources)) =
                (pixels.get_mut(start..end), self.buffer.get(start..end))
            else {
                continue;
            };
            for (target, pixel) in targets.iter_mut().zip(sources) {
                *target = Color::rgba(pixel.red, pixel.green, pixel.blue, pixel.alpha);
            }
        }
    }

    /// The window rectangles drawn since the last frame was taken, for a layer that holds that
    /// frame: copying them ([`Self::copy_region_to_layer`]) brings it up to date.
    pub(crate) fn take_dirty(&mut self) -> Vec<HudBounds> {
        self.fresh = false;
        std::mem::take(&mut self.dirty)
    }

    /// Writes the last frame to the overlay layer's `pixels` and marks it taken. The layer is
    /// premultiplied like the frame (see [`wolf_host::overlay_layer`]), so each pixel is copied as it
    /// is: no division by the alpha, which on a phone's several million pixels was most of the
    /// time of a frame.
    pub fn copy_to_layer(&mut self, pixels: &mut [Color]) {
        self.fresh = false;
        self.dirty.clear();
        for (target, pixel) in pixels.iter_mut().zip(&self.buffer) {
            *target = Color::rgba(pixel.red, pixel.green, pixel.blue, pixel.alpha);
        }
    }
}
