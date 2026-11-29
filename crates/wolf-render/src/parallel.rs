//! Row strips for the full-screen software passes (the UI scale's enlargement, the screen tone,
//! the map zoom): a frame of at least [`PARALLEL_PIXELS`] pixels is cut into strips of whole rows
//! worked on by rayon's threads; a smaller one, and every frame on wasm32 (no threads), is worked
//! on in one piece on the calling thread. Each row is written from its own inputs only, so the
//! strips produce the very bytes the sequential pass does.

/// The pixel count from which a pass runs in parallel: below it waking the threads costs more
/// than they save (a few hundred pixels square of blending takes less than the fork and join).
pub(crate) const PARALLEL_PIXELS: usize = 262_144;

/// How a pass splits its rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Split {
    /// One strip, on the calling thread.
    Sequential,
    /// Strips of whole rows on rayon's threads (sequential on wasm32).
    Parallel,
}

impl Split {
    /// The split of a pass over `pixels` pixels: parallel from [`PARALLEL_PIXELS`] on.
    pub(crate) const fn for_pixels(pixels: usize) -> Self {
        if pixels >= PARALLEL_PIXELS {
            Self::Parallel
        } else {
            Self::Sequential
        }
    }
}

/// Calls `body(first_row, strip)` for strips of whole `line`-element rows of `items` (a trailing
/// partial row is left out), as `split` says. The strips cover every row once, in any order.
pub(crate) fn row_strips<T: Send>(
    split: Split,
    items: &mut [T],
    line: usize,
    body: impl Fn(usize, &mut [T]) + Sync + Send,
) {
    if line == 0 {
        return;
    }
    let rows = items.len() / line;
    let items = &mut items[..rows * line];
    if split == Split::Sequential || rows < 2 {
        body(0, items);
        return;
    }
    parallel_strips(items, line, rows, &body);
}

#[cfg(not(target_arch = "wasm32"))]
fn parallel_strips<T: Send>(
    items: &mut [T],
    line: usize,
    rows: usize,
    body: &(impl Fn(usize, &mut [T]) + Sync + Send),
) {
    use rayon::prelude::*;
    // A few strips per thread, so a thread that finishes early takes another.
    let strips = rayon::current_num_threads().saturating_mul(4).max(1);
    let rows_per_strip = rows.div_ceil(strips).max(1);
    items
        .par_chunks_mut(rows_per_strip * line)
        .enumerate()
        .for_each(|(index, strip)| body(index * rows_per_strip, strip));
}

#[cfg(target_arch = "wasm32")]
fn parallel_strips<T: Send>(
    items: &mut [T],
    _line: usize,
    _rows: usize,
    body: &(impl Fn(usize, &mut [T]) + Sync + Send),
) {
    body(0, items);
}

/// A `width` x `height` frame of deterministic noise (alpha included), for the tests that compare
/// a parallel pass with its sequential run.
#[cfg(test)]
pub(crate) fn noise_frame(width: u32, height: u32, seed: u32) -> crate::framebuffer::FrameBuffer {
    let mut frame = crate::framebuffer::FrameBuffer::new(width, height);
    let mut state = seed.wrapping_mul(0x9E37_79B9) | 1;
    for pixel in &mut frame.pixels {
        // xorshift32
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        let [r, g, b, a] = state.to_le_bytes();
        *pixel = crate::color::Color { r, g, b, a };
    }
    frame
}

/// A frame large enough to run in parallel ([`PARALLEL_PIXELS`]), of an odd size.
#[cfg(test)]
pub(crate) const LARGE: (u32, u32) = (641, 411);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_test_frame_is_large_enough_to_run_in_parallel() {
        let pixels = usize::try_from(LARGE.0 * LARGE.1).unwrap();
        assert_eq!(Split::for_pixels(pixels), Split::Parallel);
    }

    #[test]
    fn the_split_turns_parallel_at_the_threshold() {
        assert_eq!(Split::for_pixels(PARALLEL_PIXELS - 1), Split::Sequential);
        assert_eq!(Split::for_pixels(PARALLEL_PIXELS), Split::Parallel);
    }

    #[test]
    fn the_strips_cover_every_whole_row_once_with_its_index() {
        for split in [Split::Sequential, Split::Parallel] {
            // 37 rows of 5, and a partial row left alone.
            let mut items = vec![0_usize; 37 * 5 + 3];
            row_strips(split, &mut items, 5, |first_row, strip| {
                for (offset, row) in strip.as_chunks_mut::<5>().0.iter_mut().enumerate() {
                    for item in row {
                        *item += first_row + offset + 1;
                    }
                }
            });
            let expected: Vec<usize> = (0..37).flat_map(|row| [row + 1; 5]).chain([0; 3]).collect();
            assert_eq!(items, expected, "{split:?}");
        }
    }

    #[test]
    fn an_empty_line_or_buffer_does_nothing() {
        let mut items = vec![1_u8; 4];
        row_strips(Split::Parallel, &mut items, 0, |_, strip| strip.fill(0));
        assert_eq!(items, [1; 4]);
        let mut empty: Vec<u8> = Vec::new();
        row_strips(Split::Parallel, &mut empty, 4, |_, strip| strip.fill(0));
        assert!(empty.is_empty());
    }
}
