//! The open modal's frame on the session's overlay layer.

use super::*;

impl SettingsSession {
    /// For a front end that shows a screen of its own and composes no overlay while the modal is
    /// closed (the library): a modal just closed is put aside at once, and the frames the
    /// overlay holds, each a window's worth of pixels, are given back. Nothing while the modal
    /// is open.
    pub fn release_frames(&mut self) {
        if self.overlay.is_open() {
            return;
        }
        if let Some(mut slint) = self.slint.take() {
            slint.release_frame();
            self.slint_parked = Some(slint);
        }
        self.layer.release();
        self.layer_is_slint = false;
        self.hud_drawn = None;
        self.quick_bar_drawn = None;
    }

    /// Draws the Slint UI's new frame into the layer, when it has one or the layer is not its
    /// own.
    pub(super) fn compose_slint(&mut self, width: u32, height: u32) {
        let Some(slint) = &mut self.slint else {
            return;
        };
        slint.resize(width, height);
        if slint.is_animating() || slint.has_settling_to_do() {
            slint.advance(ANIMATION_STEP);
        }
        slint.refresh();
        let same_layer = self.layer_is_slint && self.layer.size() == (width, height);
        // While the drawer slides, the layer holds it in place with its card lifted off the
        // backdrop, and only the slide changes from frame to frame.
        let slide = slint.slide();
        let lifted = slide.is_some();
        // The layer that holds this modal's last frame takes what was drawn since, and no more:
        // a scroll copies and uploads the list alone.
        if !same_layer {
            let full = HudBounds {
                x: 0,
                y: 0,
                width,
                height,
            };
            self.layer.update_slice(width, height, &[full], |pixels| {
                slint.copy_to_layer(pixels);
                if lifted {
                    slint.lift_card(pixels);
                }
            });
        } else {
            let mut drawn = if slint.has_fresh_frame() {
                slint.take_dirty()
            } else {
                Vec::new()
            };
            // The card's edge is copied again whenever it is lifted anew or put back.
            if lifted != self.card_lifted || (lifted && !drawn.is_empty()) {
                drawn.extend(slint.card_edge());
            }
            self.layer
                .update_regions_within(width, height, &drawn, |pixels| {
                    for region in &drawn {
                        slint.copy_region_to_layer(pixels, *region);
                    }
                    if lifted {
                        slint.lift_card(pixels);
                    }
                });
        }
        self.card_lifted = lifted;
        self.layer.set_slide(slide);
    }
}
