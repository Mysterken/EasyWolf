// crates/wolf-render/src/screen_mask.rs
//! The screen mask of command 290 target 3 ([`wolf_core::screen_mask`]) as pixels, and the
//! clipping of the draws whose mask flag is on.
//!
//! [`ScreenMask::rasterize`] replays the recorded writes into a screen-sized buffer of one byte
//! per pixel (`0` shown, `0xFF` hidden). A masked draw (or a run of them in painter order) is
//! clipped by keeping a copy of the target from before it and putting the copy's pixels back
//! where the mask hides ([`ScreenMask::restore_hidden`]): exact whatever the draw's blend. The
//! put-back is the rule-image wipe with a hard border ([`MASK_RULE_ALPHA`]), so the CPU and the
//! GPU ([`crate::gpu::Effect::RuleTransition`] over a capture) clip the same pixels; the mask
//! is stretched over the target as a rule image is (`scale` times the screen at a larger UI
//! scale).

use wolf_core::screen_mask::MaskOp;

use crate::color::Color;
use crate::framebuffer::FrameBuffer;
use crate::gpu::{CaptureSlot, DrawList, Effect, TextureKey};
use crate::texture::Texture;
use crate::transition::apply_rule_transition;

/// A mask byte that shows what is drawn.
pub const MASK_SHOWN: u8 = 0;
/// A mask byte that hides what is drawn.
pub const MASK_HIDDEN: u8 = 0xFF;
/// The rule wipe's progress that puts the frame from before back exactly where the mask is
/// [`MASK_HIDDEN`] and nowhere it is [`MASK_SHOWN`]: border 128, whose soft edge covers values
/// 98..=160 only.
pub const MASK_RULE_ALPHA: u8 = 127;

/// The mask buffer of one frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenMask {
    width: u32,
    height: u32,
    bytes: Vec<u8>,
    /// The bytes as a gray rule image, for [`apply_rule_transition`].
    rule: Texture,
}

impl ScreenMask {
    /// Replays `ops` over a `size` buffer that starts all shown. `image` gives a write's loaded
    /// image by file name (a missing one writes nothing). A write shows where the image's
    /// opaque pixels are dark (`(r + g + b) / 3 < 128`, type 5) or hides where they are bright
    /// (type 6), from `(x, y)`, or from `(x - w / 2, y - h / 2)` when centered; the other
    /// pixels leave the buffer as it is.
    pub fn rasterize<'t>(
        size: (u32, u32),
        ops: &[MaskOp],
        image: &dyn Fn(&str) -> Option<&'t Texture>,
    ) -> Self {
        let (width, height) = size;
        let len = usize::try_from(u64::from(width) * u64::from(height)).unwrap_or(0);
        let mut bytes = vec![MASK_SHOWN; len];
        for op in ops {
            match op {
                MaskOp::FillShow => bytes.fill(MASK_SHOWN),
                MaskOp::FillHide => bytes.fill(MASK_HIDDEN),
                MaskOp::Write {
                    file,
                    x,
                    y,
                    center,
                    hide,
                } => {
                    if let Some(texture) = image(file) {
                        write_image(&mut bytes, size, texture, (*x, *y, *center), *hide);
                    }
                }
            }
        }
        Self::from_bytes(size, bytes)
    }

    /// A mask of `size` holding `bytes` (one per pixel, row by row).
    #[must_use]
    pub fn from_bytes((width, height): (u32, u32), bytes: Vec<u8>) -> Self {
        let rule = Texture::from_rgba(
            width,
            height,
            bytes
                .iter()
                .map(|&value| Color {
                    r: value,
                    g: value,
                    b: value,
                    a: 255,
                })
                .collect(),
        )
        .unwrap_or_default();
        Self {
            width,
            height,
            bytes,
            rule,
        }
    }

    /// Width and height.
    #[must_use]
    pub const fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// One byte per pixel, row by row.
    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Whether the screen pixel `(x, y)` is hidden (outside the buffer is shown).
    #[must_use]
    pub fn hidden_at(&self, x: u32, y: u32) -> bool {
        if x >= self.width || y >= self.height {
            return false;
        }
        let at = u64::from(y) * u64::from(self.width) + u64::from(x);
        usize::try_from(at)
            .ok()
            .and_then(|at| self.bytes.get(at))
            .is_some_and(|&value| value == MASK_HIDDEN)
    }

    /// Whether no pixel is hidden: a masked draw needs no clipping.
    #[must_use]
    pub fn shows_all(&self) -> bool {
        self.bytes.iter().all(|&value| value != MASK_HIDDEN)
    }

    /// Puts `saved`'s pixels back into `dest` wherever the mask hides, the mask stretched over
    /// `dest`: the clipping of what was drawn since `saved` was copied.
    pub fn restore_hidden(&self, dest: &mut FrameBuffer, saved: &FrameBuffer) {
        apply_rule_transition(dest, saved, &self.rule, MASK_RULE_ALPHA);
    }

    /// Runs `draws` on `dest`, each `(masked, draw)`, in order; the masked ones are clipped by
    /// this mask (when there is one), a run of them sharing one copy of the target.
    pub fn clip_runs<T>(
        mask: Option<&Self>,
        dest: &mut FrameBuffer,
        items: impl IntoIterator<Item = T>,
        masked: impl Fn(&T) -> bool,
        mut draw: impl FnMut(&mut FrameBuffer, T),
    ) {
        let mask = mask.filter(|mask| !mask.shows_all());
        let mut saved: Option<FrameBuffer> = None;
        for item in items {
            match (mask, masked(&item)) {
                (Some(_), true) => {
                    if saved.is_none() {
                        saved = Some(dest.clone());
                    }
                }
                (Some(mask), false) => {
                    if let Some(saved) = saved.take() {
                        mask.restore_hidden(dest, &saved);
                    }
                }
                (None, _) => {}
            }
            draw(dest, item);
        }
        if let (Some(mask), Some(saved)) = (mask, saved) {
            mask.restore_hidden(dest, &saved);
        }
    }
}

/// The screen mask as the map scene takes it ([`crate::Scene::mask`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SceneMask<'a> {
    /// The mask buffer.
    pub mask: &'a ScreenMask,
    /// The map's mask flag (types 9 / 10): its tile layers are clipped.
    pub map: bool,
}

impl ScreenMask {
    /// Runs `draw` on `dest`, clipped by `mask` when `masked` (a run of one).
    pub fn clip_one(
        mask: Option<&Self>,
        dest: &mut FrameBuffer,
        masked: bool,
        draw: impl FnOnce(&mut FrameBuffer),
    ) {
        let mut draw = Some(draw);
        Self::clip_runs(
            mask,
            dest,
            [masked],
            |&masked| masked,
            |dest, _| {
                if let Some(draw) = draw.take() {
                    draw(dest);
                }
            },
        );
    }
}

/// The capture a GPU run of masked draws keeps the frame from before it in.
pub const MASK_CAPTURE: CaptureSlot = CaptureSlot(8);

/// The GPU form of [`ScreenMask::clip_runs`]: told before each draw whether it is masked, it
/// captures the target before the first draw of a masked run ([`Effect::Capture`]) and puts the
/// capture back where the mask hides after the run's last ([`Effect::RuleTransition`] with
/// [`MASK_RULE_ALPHA`]), as the CPU does.
#[derive(Debug)]
pub struct GpuMaskRun<'a> {
    mask: Option<&'a ScreenMask>,
    open: bool,
}

impl<'a> GpuMaskRun<'a> {
    /// A run clipping by `mask` (none, or a mask hiding nothing: no clipping).
    #[must_use]
    pub fn new(mask: Option<&'a ScreenMask>) -> Self {
        Self {
            mask: mask.filter(|mask| !mask.shows_all()),
            open: false,
        }
    }

    /// Before a draw: opens a run for a masked one, closes it before an unmasked one.
    pub fn before(&mut self, list: &mut DrawList<'a>, masked: bool) {
        if self.mask.is_none() {
            return;
        }
        if masked && !self.open {
            list.effect(Effect::Capture(MASK_CAPTURE));
            self.open = true;
        } else if !masked {
            self.finish(list);
        }
    }

    /// Closes the run, if one is open: the hidden pixels put back.
    pub fn finish(&mut self, list: &mut DrawList<'a>) {
        let Some(mask) = self.mask.filter(|_| self.open) else {
            return;
        };
        self.open = false;
        let size = mask.size();
        let rule = list.mask(TextureKey::of_mask(size, mask.bytes()), size, mask.bytes());
        list.effect(Effect::RuleTransition {
            frozen: MASK_CAPTURE,
            rule,
            alpha: MASK_RULE_ALPHA,
        });
    }
}

/// One image write into `bytes` (a `size` buffer).
fn write_image(
    bytes: &mut [u8],
    (width, height): (u32, u32),
    texture: &Texture,
    (x, y, center): (i32, i32, bool),
    hide: bool,
) {
    let (left, top) = if center {
        (
            x.saturating_sub(i32::try_from(texture.width / 2).unwrap_or(i32::MAX)),
            y.saturating_sub(i32::try_from(texture.height / 2).unwrap_or(i32::MAX)),
        )
    } else {
        (x, y)
    };
    let stride = width as usize;
    for (row, line) in texture
        .pixels
        .chunks(texture.width.max(1) as usize)
        .enumerate()
    {
        let Some(sy) = i32::try_from(row).ok().and_then(|r| top.checked_add(r)) else {
            continue;
        };
        let Ok(sy) = u32::try_from(sy) else {
            continue;
        };
        if sy >= height {
            break;
        }
        for (column, pixel) in line.iter().enumerate() {
            if pixel.a == 0 {
                continue;
            }
            let Some(sx) = i32::try_from(column).ok().and_then(|c| left.checked_add(c)) else {
                continue;
            };
            let Ok(sx) = u32::try_from(sx) else {
                continue;
            };
            if sx >= width {
                break;
            }
            let bright = (u32::from(pixel.r) + u32::from(pixel.g) + u32::from(pixel.b)) / 3 >= 128;
            let value = match (hide, bright) {
                (false, false) => MASK_SHOWN,
                (true, true) => MASK_HIDDEN,
                _ => continue,
            };
            if let Some(byte) = bytes.get_mut(sy as usize * stride + sx as usize) {
                *byte = value;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 4 x 2 image: black on the left half, white on the right, one transparent pixel.
    fn half_black() -> Texture {
        let (black, white) = (Color::BLACK, Color::WHITE);
        let clear = Color {
            r: 0,
            g: 0,
            b: 0,
            a: 0,
        };
        Texture::from_rgba(
            4,
            2,
            vec![black, black, white, white, clear, black, white, white],
        )
        .unwrap_or_default()
    }

    fn hidden_rows(mask: &ScreenMask) -> Vec<String> {
        let (width, height) = mask.size();
        (0..height)
            .map(|y| {
                (0..width)
                    .map(|x| if mask.hidden_at(x, y) { '#' } else { '.' })
                    .collect()
            })
            .collect()
    }

    #[test]
    fn writes_show_dark_and_hide_bright_pixels() {
        let texture = half_black();
        let image = |name: &str| (name == "m.png").then_some(&texture);
        let write = |x, y, center, hide| MaskOp::Write {
            file: "m.png".into(),
            x,
            y,
            center,
            hide,
        };
        // Fill hidden, then show the black pixels at (1, 1).
        let mask = ScreenMask::rasterize(
            (6, 4),
            &[MaskOp::FillHide, write(1, 1, false, false)],
            &image,
        );
        assert_eq!(hidden_rows(&mask), ["######", "#..###", "##.###", "######"]);
        // Centered at (2, 1): from (0, 0); white pixels hide over a shown buffer.
        let mask = ScreenMask::rasterize((6, 3), &[write(2, 1, true, true)], &image);
        assert_eq!(hidden_rows(&mask), ["..##..", "..##..", "......"]);
        // A missing image writes nothing; a fill drops what came before.
        let mask = ScreenMask::rasterize(
            (2, 1),
            &[write(0, 0, false, true), MaskOp::FillShow],
            &|_| None,
        );
        assert!(mask.shows_all());
    }

    #[test]
    fn clip_runs_put_back_hidden_pixels_of_masked_draws_only() {
        // The right half hidden.
        let half = ScreenMask::from_bytes((4, 1), vec![0, 0, MASK_HIDDEN, MASK_HIDDEN]);
        let red = Color {
            r: 255,
            g: 0,
            b: 0,
            a: 255,
        };
        let mut dest = FrameBuffer::new(4, 1);
        dest.clear(Color::BLACK);
        // A masked fill, then an unmasked one on pixel 3.
        let draws = [(true, None), (false, Some(3))];
        ScreenMask::clip_runs(
            Some(&half),
            &mut dest,
            draws,
            |&(masked, _)| masked,
            |dest, (_, only)| match only {
                None => dest.clear(red),
                Some(x) => dest.set_pixel(x, 0, Color::WHITE),
            },
        );
        assert_eq!(dest.pixels, [red, red, Color::BLACK, Color::WHITE]);
    }
}
