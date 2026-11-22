//! Platform-agnostic software RGBA surface.

use crate::color::Color;
use crate::parallel::{Split, row_strips};

/// A `width` x `height` row-major pixel surface. Writes outside it are clipped.
#[derive(Debug, PartialEq, Eq)]
pub struct FrameBuffer {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Row-major pixels, `width * height` of them.
    pub pixels: Vec<Color>,
}

/// An empty buffer, `0 x 0`.
impl Default for FrameBuffer {
    fn default() -> Self {
        Self::new(0, 0)
    }
}

impl Clone for FrameBuffer {
    fn clone(&self) -> Self {
        Self {
            width: self.width,
            height: self.height,
            pixels: self.pixels.clone(),
        }
    }

    /// Copies `source` into this buffer, reusing its allocation when it is large enough (a scratch
    /// copy made every frame allocates once).
    fn clone_from(&mut self, source: &Self) {
        self.width = source.width;
        self.height = source.height;
        self.pixels.clone_from(&source.pixels);
    }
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

    /// Makes this buffer `width` x `height`, every pixel `color`, keeping its allocation when it
    /// is large enough: a scratch buffer reused from frame to frame allocates once.
    pub fn reset(&mut self, width: u32, height: u32, color: Color) {
        let size = (width as usize).saturating_mul(height as usize);
        self.width = width;
        self.height = height;
        self.pixels.clear();
        self.pixels.resize(size, color);
    }

    /// Sets every pixel to `color`.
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

    /// Returns the pixel at `(x, y)`, or `None` outside the buffer.
    #[inline]
    pub fn get_pixel(&self, x: u32, y: u32) -> Option<Color> {
        self.index(x, y).and_then(|i| self.pixels.get(i)).copied()
    }

    /// Copies `source` over this buffer with its top-left at `(left, top)`, replacing the pixels
    /// it covers (alpha included); what falls outside this buffer is clipped.
    pub fn copy_from(&mut self, source: &FrameBuffer, left: i32, top: i32) {
        let width = source.width as usize;
        if width == 0 || self.width == 0 {
            return;
        }
        // The columns of a source row that land inside this buffer, and where the first lands.
        let (own_width, own_height) = (i64::from(self.width), i64::from(self.height));
        let first = (-i64::from(left)).clamp(0, i64::from(source.width));
        let last = (own_width - i64::from(left)).clamp(0, i64::from(source.width));
        let (Ok(first), Ok(last), Ok(column)) = (
            usize::try_from(first),
            usize::try_from(last),
            usize::try_from(i64::from(left).max(0)),
        ) else {
            return;
        };
        if first >= last {
            return;
        }
        for (row, line) in source
            .pixels
            .chunks_exact(width)
            .take(source.height as usize)
            .enumerate()
        {
            let y = i64::from(top).saturating_add(i64::try_from(row).unwrap_or(i64::MAX));
            if y < 0 || y >= own_height {
                continue;
            }
            let Ok(y) = usize::try_from(y) else { continue };
            let start = y * self.width as usize + column;
            if let (Some(dest), Some(src)) = (
                self.pixels.get_mut(start..start + (last - first)),
                line.get(first..last),
            ) {
                dest.copy_from_slice(src);
            }
        }
    }

    /// Fills this buffer with the part of `source` that starts at `(left, top)` and is as large as
    /// this buffer: the middle of a wider frame, copied row by row. What lies beyond `source` is
    /// left as it was.
    pub fn copy_region_from(&mut self, source: &FrameBuffer, left: u32, top: u32) {
        let (own_width, source_width) = (self.width as usize, source.width as usize);
        let left = left as usize;
        if own_width == 0 || source_width <= left {
            return;
        }
        let columns = own_width.min(source_width - left);
        for (row, dest) in self
            .pixels
            .chunks_exact_mut(own_width)
            .take(self.height as usize)
            .enumerate()
        {
            let y = row.saturating_add(top as usize);
            if y >= source.height as usize {
                break;
            }
            let start = y * source_width + left;
            if let (Some(dest), Some(src)) = (
                dest.get_mut(..columns),
                source.pixels.get(start..start + columns),
            ) {
                dest.copy_from_slice(src);
            }
        }
    }

    /// Writes this buffer to `dest` enlarged `factor` times (nearest
    /// neighbor), resizing `dest` to fit and reusing its allocation. A large
    /// enlargement is written in parallel strips of rows.
    pub fn upscale_into(&self, factor: u32, dest: &mut FrameBuffer) {
        let pixels = (self.pixels.len()).saturating_mul((factor.max(1) as usize).pow(2));
        self.upscale_in(Split::for_pixels(pixels), factor, dest);
    }

    /// [`Self::upscale_into`] split as `split` says.
    fn upscale_in(&self, split: Split, factor: u32, dest: &mut FrameBuffer) {
        let factor = factor.max(1);
        let scale = factor as usize;
        let (width, height) = (self.width as usize, self.height as usize);
        dest.width = self.width.saturating_mul(factor);
        dest.height = self.height.saturating_mul(factor);
        dest.pixels.clear();
        if scale == 1 {
            // Not enlarged: the rows are one slice.
            let count = (width * height).min(self.pixels.len());
            dest.pixels.extend_from_slice(&self.pixels[..count]);
            return;
        }
        // The whole source rows there are, each written as a block of `scale` lines.
        let rows = (self.pixels.len() / width.max(1)).min(height);
        let out_w = width * scale;
        dest.pixels.resize(rows * scale * out_w, Color::TRANSPARENT);
        let source = &self.pixels;
        row_strips(
            split,
            &mut dest.pixels,
            out_w * scale,
            |first_row, blocks| {
                for (offset, block) in blocks.chunks_exact_mut(out_w * scale).enumerate() {
                    let start = (first_row + offset) * width;
                    let Some(row) = source.get(start..start + width) else {
                        continue;
                    };
                    let (head, rest) = block.split_at_mut(out_w);
                    for (out, &pixel) in head.chunks_exact_mut(scale).zip(row) {
                        out.fill(pixel);
                    }
                    for line in rest.chunks_exact_mut(out_w) {
                        line.copy_from_slice(head);
                    }
                }
            },
        );
    }

    /// [`Self::upscale_into`] for the margins around a centered `inner` window of this buffer
    /// (in this buffer's pixels) only: the rows above and below it, and the columns to its left
    /// and right. The pixels of `dest` that the window covers are not written (the caller draws
    /// them), and `dest` is kept between calls, so a frame that changes only inside the window
    /// costs the margins alone.
    ///
    /// `dest` is resized when it is not this buffer enlarged; its pixels are then black until
    /// written.
    pub fn upscale_margins_into(&self, factor: u32, inner: (u32, u32), dest: &mut FrameBuffer) {
        let factor = factor.max(1);
        let scale = factor as usize;
        let (width, height) = (self.width as usize, self.height as usize);
        let (out_width, out_height) = (
            self.width.saturating_mul(factor),
            self.height.saturating_mul(factor),
        );
        let (out_w, out_h) = (out_width as usize, out_height as usize);
        if (dest.width, dest.height) != (out_width, out_height)
            || dest.pixels.len() != out_w.saturating_mul(out_h)
        {
            dest.width = out_width;
            dest.height = out_height;
            dest.pixels.clear();
            dest.pixels
                .resize(out_w.saturating_mul(out_h), Color::BLACK);
        }
        if width == 0 || height == 0 {
            return;
        }
        let (inner_w, inner_h) = (
            (inner.0 as usize).min(width),
            (inner.1 as usize).min(height),
        );
        // The window's place in the middle, as a whole number of this buffer's pixels.
        let (left, top) = ((width - inner_w) / 2, (height - inner_h) / 2);
        for (y, row) in self.pixels.chunks_exact(width).take(height).enumerate() {
            let in_window_rows = y >= top && y < top + inner_h;
            // The source columns of this row that are margin.
            let spans: [(usize, usize); 2] = if in_window_rows {
                [(0, left), (left + inner_w, width)]
            } else {
                [(0, width), (0, 0)]
            };
            let first_line = y * scale * out_w;
            for span in spans {
                upscale_span(&mut dest.pixels, row, span, (first_line, out_w), scale);
            }
        }
    }

    /// Every `factor`-th pixel of every `factor`-th row: the frame this one
    /// is an enlargement of (`factor` 0 counts as 1).
    pub fn downscale_nearest(&self, factor: u32) -> FrameBuffer {
        let mut small = FrameBuffer::new(0, 0);
        self.downscale_nearest_into(factor, &mut small);
        small
    }

    /// [`Self::downscale_nearest`] into `small`, resized to fit and reusing its allocation.
    pub fn downscale_nearest_into(&self, factor: u32, small: &mut FrameBuffer) {
        let factor = factor.max(1);
        let (width, height) = (self.width / factor, self.height / factor);
        small.reset(width, height, Color::BLACK);
        let step = factor as usize;
        for (y, row) in small
            .pixels
            .chunks_exact_mut(width.max(1) as usize)
            .take(height as usize)
            .enumerate()
        {
            let start = y * step * self.width as usize;
            let Some(source) = self.pixels.get(start..start + self.width as usize) else {
                continue;
            };
            for (pixel, &color) in row.iter_mut().zip(source.iter().step_by(step)) {
                *pixel = color;
            }
        }
    }

    /// Writes into this frame, which `before` and `after` are `factor`
    /// times smaller than, a `factor` x `factor` block of `after`'s color
    /// for every pixel where `after` differs from `before`: the changes of
    /// a drawing done at the smaller size, enlarged. Everything else keeps
    /// its pixels.
    pub fn enlarge_changes(&mut self, before: &FrameBuffer, after: &FrameBuffer, factor: u32) {
        let factor = i32::try_from(factor.max(1)).unwrap_or(1);
        for y in 0..after.height.min(before.height) {
            for x in 0..after.width.min(before.width) {
                let (Some(was), Some(now)) = (before.get_pixel(x, y), after.get_pixel(x, y)) else {
                    continue;
                };
                if was == now {
                    continue;
                }
                let (left, top) = (x as i32 * factor, y as i32 * factor);
                self.fill_square((left, top), factor, now);
            }
        }
    }

    /// Sets the `size` x `size` square whose top-left is `(left, top)` to `color` (clipped).
    fn fill_square(&mut self, (left, top): (i32, i32), size: i32, color: Color) {
        for dy in 0..size {
            for dx in 0..size {
                self.set_pixel(left + dx, top + dy, color);
            }
        }
    }

    /// Pixels packed as `0xAARRGGBB`, for desktop window presentation.
    pub fn to_argb_u32_vec(&self) -> Vec<u32> {
        self.pixels.iter().map(|c| c.to_u32_argb()).collect()
    }

    /// Pixels as `[r, g, b, a]` bytes, for GPU texture upload.
    pub fn to_rgba_bytes(&self) -> Vec<u8> {
        bytemuck::cast_slice(&self.pixels).to_vec()
    }

    fn index(&self, x: u32, y: u32) -> Option<usize> {
        (x < self.width && y < self.height).then(|| y as usize * self.width as usize + x as usize)
    }

    fn pixel_mut(&mut self, x: i32, y: i32) -> Option<&mut Color> {
        let index = self.index(u32::try_from(x).ok()?, u32::try_from(y).ok()?)?;
        self.pixels.get_mut(index)
    }
}

/// Enlarges columns `from..to` of the source `row` by `scale` into `pixels`, whose first
/// line of the row's block starts at `first_line` and whose lines are `out_w` long.
fn upscale_span(
    pixels: &mut [Color],
    row: &[Color],
    (from, to): (usize, usize),
    (first_line, out_w): (usize, usize),
    scale: usize,
) {
    if scale == 1 {
        if to > from {
            pixels[first_line + from..first_line + to].copy_from_slice(&row[from..to]);
        }
        return;
    }
    for (x, &pixel) in row.iter().enumerate().take(to).skip(from) {
        let start = first_line + x * scale;
        pixels[start..start + scale].fill(pixel);
    }
    if to > from {
        let (start, end) = (from * scale, to * scale);
        for line in 1..scale {
            let at = first_line + line * out_w;
            pixels.copy_within(first_line + start..first_line + end, at + start);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn gradient(width: u32, height: u32) -> FrameBuffer {
        let mut frame = FrameBuffer::new(width, height);
        for y in 0..height {
            for x in 0..width {
                let (x8, y8) = (
                    u8::try_from(x % 256).unwrap(),
                    u8::try_from(y % 256).unwrap(),
                );
                frame.set_pixel(x as i32, y as i32, Color::rgba(x8, y8, x8 ^ y8, 255));
            }
        }
        frame
    }

    #[test]
    fn a_region_copy_takes_the_middle_of_a_wider_frame() {
        let wide = gradient(16, 9);
        let mut middle = FrameBuffer::new(10, 5);
        middle.copy_region_from(&wide, 3, 2);
        for y in 0..5 {
            for x in 0..10 {
                assert_eq!(middle.get_pixel(x, y), wide.get_pixel(x + 3, y + 2));
            }
        }
    }

    #[test]
    fn a_region_copy_past_the_source_leaves_the_rest_alone() {
        let wide = gradient(4, 3);
        let mut frame = FrameBuffer::new(4, 4);
        frame.clear(Color::rgb(9, 9, 9));
        frame.copy_region_from(&wide, 2, 1);
        assert_eq!(frame.get_pixel(0, 0), wide.get_pixel(2, 1));
        assert_eq!(frame.get_pixel(1, 1), wide.get_pixel(3, 2));
        // Beyond the source's width and height: untouched.
        assert_eq!(frame.get_pixel(2, 0), Some(Color::rgb(9, 9, 9)));
        assert_eq!(frame.get_pixel(0, 2), Some(Color::rgb(9, 9, 9)));
        // A start outside the source copies nothing.
        let mut untouched = FrameBuffer::new(2, 2);
        untouched.copy_region_from(&wide, 9, 0);
        assert_eq!(untouched, FrameBuffer::new(2, 2));
    }

    #[test]
    fn the_margins_are_enlarged_like_the_whole_frame_and_the_window_is_left_alone() {
        for (factor, inner) in [(1, (6, 4)), (2, (6, 4)), (3, (4, 6)), (4, (10, 3))] {
            let scene = gradient(10, 6);
            let mut whole = FrameBuffer::new(0, 0);
            scene.upscale_into(factor, &mut whole);
            let mut margins = FrameBuffer::new(0, 0);
            scene.upscale_margins_into(factor, inner, &mut margins);
            assert_eq!((margins.width, margins.height), (whole.width, whole.height));
            let (left, top) = ((10 - inner.0.min(10)) / 2, (6 - inner.1.min(6)) / 2);
            for y in 0..whole.height {
                for x in 0..whole.width {
                    let (sx, sy) = (x / factor, y / factor);
                    let in_window = sx >= left
                        && sx < left + inner.0.min(10)
                        && sy >= top
                        && sy < top + inner.1.min(6);
                    if in_window {
                        // Never written: still the black it was made with.
                        assert_eq!(margins.get_pixel(x, y), Some(Color::BLACK), "({x},{y})");
                    } else {
                        assert_eq!(margins.get_pixel(x, y), whole.get_pixel(x, y), "({x},{y})");
                    }
                }
            }
        }
    }

    #[test]
    fn a_window_the_size_of_the_frame_leaves_no_margin_and_an_empty_frame_is_fine() {
        let scene = gradient(4, 3);
        let mut out = FrameBuffer::new(1, 1);
        scene.upscale_margins_into(2, (4, 3), &mut out);
        assert_eq!((out.width, out.height), (8, 6));
        assert!(out.pixels.iter().all(|pixel| *pixel == Color::BLACK));
        let empty = FrameBuffer::new(0, 0);
        empty.upscale_margins_into(2, (4, 3), &mut out);
        assert_eq!((out.width, out.height), (0, 0));
    }

    #[test]
    fn copy_from_replaces_the_covered_pixels_and_clips_the_rest() {
        let mut source = FrameBuffer::new(3, 2);
        source.clear(Color::WHITE);
        let mut dest = FrameBuffer::new(6, 4);
        dest.copy_from(&source, 2, 1);
        let covered: Vec<(u32, u32)> = (0..4)
            .flat_map(|y| (0..6).map(move |x| (x, y)))
            .filter(|&(x, y)| dest.get_pixel(x, y) == Some(Color::WHITE))
            .collect();
        assert_eq!(covered, [(2, 1), (3, 1), (4, 1), (2, 2), (3, 2), (4, 2)]);

        // Hanging over any side clips; fully outside or empty changes nothing.
        let mut clipped = FrameBuffer::new(4, 3);
        clipped.copy_from(&source, -1, -1);
        let count = |b: &FrameBuffer| b.pixels.iter().filter(|p| **p == Color::WHITE).count();
        assert_eq!(count(&clipped), 2);
        clipped.copy_from(&source, 3, 2);
        assert_eq!(count(&clipped), 2 + 1);
        let before = clipped.clone();
        for (x, y) in [
            (10, 0),
            (0, 10),
            (-10, 0),
            (0, -10),
            (i32::MAX, i32::MAX),
            (i32::MIN, i32::MIN),
        ] {
            clipped.copy_from(&source, x, y);
        }
        clipped.copy_from(&FrameBuffer::new(0, 0), 0, 0);
        assert_eq!(clipped, before);
    }

    #[test]
    fn new_has_dimensions_and_black_pixels() {
        let fb = FrameBuffer::new(4, 3);
        assert_eq!((fb.width, fb.height, fb.pixels.len()), (4, 3, 12));
        assert!(fb.pixels.iter().all(|&p| p == Color::BLACK));
        assert_eq!(FrameBuffer::new(0, 5).pixels.len(), 0);
    }

    #[test]
    fn the_parallel_upscale_matches_the_sequential_one_byte_for_byte() {
        use crate::parallel::{LARGE, noise_frame};
        let frame = noise_frame(LARGE.0, LARGE.1, 3);
        for factor in [1, 2, 3] {
            let (mut sequential, mut parallel) = (FrameBuffer::default(), FrameBuffer::new(5, 5));
            frame.upscale_in(Split::Sequential, factor, &mut sequential);
            frame.upscale_in(Split::Parallel, factor, &mut parallel);
            assert!(sequential == parallel, "factor {factor}");
            let mut public = FrameBuffer::default();
            frame.upscale_into(factor, &mut public);
            assert!(public == sequential, "factor {factor}");
            let (x, y) = (LARGE.0 - 1, LARGE.1 - 1);
            assert_eq!(
                parallel.get_pixel(x * factor + factor - 1, y * factor + factor - 1),
                frame.get_pixel(x, y)
            );
        }
    }

    #[test]
    fn upscaling_repeats_each_pixel_into_a_square() {
        let mut src = FrameBuffer::new(2, 1);
        src.set_pixel(1, 0, Color::RED);
        let mut dest = FrameBuffer::new(0, 0);
        src.upscale_into(2, &mut dest);
        assert_eq!((dest.width, dest.height), (4, 2));
        assert_eq!(
            dest.pixels,
            [
                Color::BLACK,
                Color::BLACK,
                Color::RED,
                Color::RED,
                Color::BLACK,
                Color::BLACK,
                Color::RED,
                Color::RED,
            ]
        );
        // Factor 1 is a copy, and 0 counts as 1.
        src.upscale_into(0, &mut dest);
        assert_eq!(dest, src);
    }

    #[test]
    fn changes_drawn_at_the_smaller_size_are_enlarged_into_blocks() {
        let mut big = FrameBuffer::new(4, 4);
        big.set_pixel(0, 1, Color::BLUE);
        let before = big.downscale_nearest(2);
        assert_eq!((before.width, before.height), (2, 2));
        let mut after = before.clone();
        after.set_pixel(1, 1, Color::RED);
        big.enlarge_changes(&before, &after, 2);
        for (x, y) in [(2, 2), (3, 2), (2, 3), (3, 3)] {
            assert_eq!(big.get_pixel(x, y), Some(Color::RED));
        }
        // Unchanged pixels, the odd-row blue one included, keep their value.
        assert_eq!(big.get_pixel(0, 1), Some(Color::BLUE));
        assert_eq!(big.get_pixel(0, 0), Some(Color::BLACK));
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

    #[test]
    fn downscaling_into_a_kept_buffer_matches_a_new_one() {
        let mut big = FrameBuffer::new(7, 5);
        for (i, pixel) in big.pixels.iter_mut().enumerate() {
            let v = u8::try_from(i).unwrap();
            *pixel = Color::rgba(v, v.wrapping_mul(3), 0, 255);
        }
        let mut kept = FrameBuffer::new(40, 40);
        for factor in [0, 1, 2, 3, 8] {
            let fresh = big.downscale_nearest(factor);
            big.downscale_nearest_into(factor, &mut kept);
            assert_eq!(kept, fresh, "factor {factor}");
            let f = factor.max(1);
            for y in 0..fresh.height {
                for x in 0..fresh.width {
                    assert_eq!(fresh.get_pixel(x, y), big.get_pixel(x * f, y * f));
                }
            }
        }
    }

    #[test]
    fn clone_from_reuses_the_pixels() {
        let source = FrameBuffer::new(2, 2);
        let mut copy = FrameBuffer::new(8, 8);
        let before = copy.pixels.as_ptr();
        copy.clone_from(&source);
        assert_eq!(copy, source);
        assert_eq!(copy.pixels.as_ptr(), before);
    }
}
