//! Row strips for the full-screen software passes (the UI scale's enlargement, the screen tone,
//! the map zoom): a frame of at least [`PARALLEL_PIXELS`] pixels is cut into strips of whole rows
//! worked on by rayon's threads; a smaller one, and every frame on wasm32 (no threads), is worked
//! on in one piece on the calling thread. A strip holds at least [`MIN_STRIP_PIXELS`] pixels, so a
//! frame just past the threshold wakes fewer threads instead of handing each a sliver. Each row is
//! written from its own inputs only, so the strips produce the very bytes the sequential pass does.

/// The pixel count from which a pass runs in parallel (640 x 640). A 640 x 480 frame stays on the
/// calling thread: its passes are short enough that waking the workers sixty times a second costs
/// more than it saves. An 800 x 600 frame and everything larger is split.
pub(crate) const PARALLEL_PIXELS: usize = 409_600;

/// The least pixels worth handing to another thread (128 x 128).
const MIN_STRIP_PIXELS: usize = 16_384;

/// The rows of each strip when `rows` rows of `line` pixels run on `threads` threads: a few strips
/// per thread, so a thread that finishes early takes another, and none under [`MIN_STRIP_PIXELS`]
/// (but the last, which holds what is left).
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
fn strip_rows(rows: usize, line: usize, threads: usize) -> usize {
    let strips = threads.saturating_mul(4).max(1);
    rows.div_ceil(strips)
        .max(MIN_STRIP_PIXELS.div_ceil(line.max(1)))
}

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
    let rows_per_strip = strip_rows(rows, line, rayon::current_num_threads());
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
pub(crate) const LARGE: (u32, u32) = (801, 513);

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
    fn common_screen_sizes_fall_on_the_expected_side_of_the_threshold() {
        for (width, height) in [(320, 240), (640, 480)] {
            assert_eq!(Split::for_pixels(width * height), Split::Sequential);
        }
        for (width, height) in [(800, 600), (1280, 960), (1920, 1080)] {
            assert_eq!(Split::for_pixels(width * height), Split::Parallel);
        }
    }

    #[test]
    fn no_strip_is_a_sliver_and_a_large_frame_still_gives_every_thread_some() {
        // Wide and short: rows are long, but two of them are still under the minimum.
        assert_eq!(strip_rows(100, 4096, 16), 4);
        // One element per row (the per-pixel passes).
        assert_eq!(strip_rows(PARALLEL_PIXELS, 1, 16), MIN_STRIP_PIXELS);
        // A large frame splits by the thread count.
        assert_eq!(strip_rows(2160, 3840, 4), 135);
        for (width, height) in [(800_usize, 600_usize), (1280, 960), (3840, 2160)] {
            for threads in [1, 4, 8, 16, 64] {
                let rows = strip_rows(height, width, threads);
                assert!(
                    rows * width >= MIN_STRIP_PIXELS,
                    "{width}x{height} {threads}"
                );
                assert!(height.div_ceil(rows) <= threads * 4);
            }
        }
        assert_eq!(strip_rows(3, 0, 0), MIN_STRIP_PIXELS, "no division by zero");
    }

    #[test]
    fn the_strips_cover_every_whole_row_once_with_its_index() {
        for split in [Split::Sequential, Split::Parallel] {
            // Enough rows of 5 for several strips and a short last one, and a partial row left
            // alone.
            let rows = MIN_STRIP_PIXELS + 37;
            let mut items = vec![0_usize; rows * 5 + 3];
            row_strips(split, &mut items, 5, |first_row, strip| {
                for (offset, row) in strip.as_chunks_mut::<5>().0.iter_mut().enumerate() {
                    for item in row {
                        *item += first_row + offset + 1;
                    }
                }
            });
            let expected: Vec<usize> = (0..rows)
                .flat_map(|row| [row + 1; 5])
                .chain([0; 3])
                .collect();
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
