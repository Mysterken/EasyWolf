//! Scratch buffers the software renderer reuses from frame to frame.
//!
//! A frame draws the same passes as the frame before it: the layers of a zoomed map, the copy a
//! zoom reads from, the source columns of a stretched picture. Each of those needs a buffer for
//! the length of one call, and allocating it there would allocate (and free) the same sizes on
//! every frame. The pools here keep the buffers between calls instead, one pool per thread, so a
//! steady frame allocates nothing for them.
//!
//! A buffer is taken out of its pool for the length of the closure and put back after it, so a
//! closure that needs a second buffer of the same kind (a picture drawn inside a zoomed pass)
//! takes another one. A pool keeps at most [`POOL_DEPTH`] buffers and drops any larger than
//! [`MAX_KEPT_BYTES`], so it never holds more than a few screens.

// Every pool below is initialized `const` already; the lint misfires on the Android target.
#![allow(
    clippy::missing_const_for_thread_local,
    reason = "a false positive on the Android target: every initializer below is `const` already"
)]

use std::cell::RefCell;
use std::thread::LocalKey;

use crate::color::Color;
use crate::framebuffer::FrameBuffer;
use crate::texture::BilinearTap;

/// The most buffers a pool keeps: as many as are in use at once (a layer, the copy its zoom
/// reads, a picture's columns inside it), with room to spare.
pub(crate) const POOL_DEPTH: usize = 4;

/// The largest buffer a pool keeps, in bytes (a 4K frame of RGBA pixels); a larger one is freed
/// when its call ends.
pub(crate) const MAX_KEPT_BYTES: usize = 3840 * 2160 * 4;

/// Buffers of one kind, kept between calls.
pub(crate) struct Pool<T>(RefCell<Vec<T>>);

impl<T> Pool<T> {
    const fn new() -> Self {
        Self(RefCell::new(Vec::new()))
    }
}

/// What a pool can keep: a buffer that is cleared before reuse and knows its size.
pub(crate) trait Reusable: Default {
    /// The bytes it holds on to.
    fn kept_bytes(&self) -> usize;
}

impl Reusable for FrameBuffer {
    fn kept_bytes(&self) -> usize {
        self.pixels.capacity() * size_of::<Color>()
    }
}

impl<T> Reusable for Vec<T> {
    fn kept_bytes(&self) -> usize {
        self.capacity() * size_of::<T>()
    }
}

/// Runs `f` with a buffer of `pool`'s, then puts it back for the next call. Its contents are what
/// the last user left: the caller clears or resizes it.
pub(crate) fn with<T: Reusable + 'static, R>(
    pool: &'static LocalKey<Pool<T>>,
    f: impl FnOnce(&mut T) -> R,
) -> R {
    let mut buffer = pool
        .try_with(|pool| pool.0.try_borrow_mut().ok()?.pop())
        .ok()
        .flatten()
        .unwrap_or_default();
    let result = f(&mut buffer);
    if buffer.kept_bytes() <= MAX_KEPT_BYTES {
        // A thread being torn down, or a pool already full, drops the buffer.
        let _ = pool.try_with(|pool| {
            if let Ok(mut kept) = pool.0.try_borrow_mut()
                && kept.len() < POOL_DEPTH
            {
                kept.push(buffer);
            }
        });
    }
    result
}

thread_local! {
    /// Full-frame layers and copies (zoomed passes, the source a zoom reads).
    pub(crate) static FRAMES: Pool<FrameBuffer> = const { Pool::new() };
    /// Source columns of a nearest-pixel stretch.
    pub(crate) static COLUMNS: Pool<Vec<usize>> = const { Pool::new() };
    /// Source columns of a zoom, `None` past the layer.
    pub(crate) static ZOOM_COLUMNS: Pool<Vec<Option<usize>>> = const { Pool::new() };
    /// Pictures of a slot by `(z_order, id)`, for drawing in that order.
    pub(crate) static PICTURE_ORDER: Pool<Vec<(i32, i32)>> = const { Pool::new() };
    /// Two-tap columns of a bilinear stretch.
    pub(crate) static BILINEAR_TAPS: Pool<Vec<BilinearTap>> = const { Pool::new() };
    /// One resampled row of a bilinear blit ([`crate::texture::blit_bilinear`]).
    pub(crate) static COLORS: Pool<Vec<Color>> = const { Pool::new() };
    /// Two-tap columns and rows of a bilinear zoom.
    pub(crate) static ZOOM_TAPS: Pool<Vec<crate::zoom::ZoomTap>> = const { Pool::new() };
}

/// Runs `f` with a scratch frame of `width` x `height`, every pixel `color`.
pub(crate) fn with_frame<R>(
    (width, height): (u32, u32),
    color: Color,
    f: impl FnOnce(&mut FrameBuffer) -> R,
) -> R {
    with(&FRAMES, |frame| {
        frame.reset(width, height, color);
        f(frame)
    })
}

/// Runs `f` with `frame` and a scratch copy of it as it was, for a pass that rewrites a frame
/// from its own pixels.
pub(crate) fn with_copy<R>(
    frame: &mut FrameBuffer,
    f: impl FnOnce(&mut FrameBuffer, &FrameBuffer) -> R,
) -> R {
    with(&FRAMES, |copy| {
        copy.clone_from(frame);
        f(frame, copy)
    })
}

/// Runs `f` with an empty scratch vector of `pool`'s.
pub(crate) fn with_vec<T: 'static, R>(
    pool: &'static LocalKey<Pool<Vec<T>>>,
    f: impl FnOnce(&mut Vec<T>) -> R,
) -> R {
    with(pool, |items| {
        items.clear();
        f(items)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_is_reused_by_the_next_call() {
        let first = with_frame((8, 4), Color::TRANSPARENT, |frame| {
            assert_eq!((frame.width, frame.height), (8, 4));
            assert!(frame.pixels.iter().all(|&p| p == Color::TRANSPARENT));
            frame.pixels.as_ptr() as usize
        });
        let second = with_frame((4, 4), Color::BLACK, |frame| {
            assert_eq!(frame.pixels.len(), 16);
            assert!(frame.pixels.iter().all(|&p| p == Color::BLACK));
            frame.pixels.as_ptr() as usize
        });
        assert_eq!(
            first, second,
            "the smaller frame reuses the larger one's pixels"
        );
    }

    #[test]
    fn nested_calls_take_different_buffers() {
        with_frame((2, 2), Color::WHITE, |outer| {
            with_frame((2, 2), Color::BLACK, |inner| {
                inner.pixels[0] = Color::TRANSPARENT;
            });
            assert!(outer.pixels.iter().all(|&p| p == Color::WHITE));
        });
    }

    #[test]
    fn a_copy_holds_the_source() {
        let mut source = FrameBuffer::new(3, 2);
        source.set_pixel(1, 1, Color::WHITE);
        let before = source.clone();
        with_copy(&mut source, |frame, copy| {
            assert_eq!(*copy, before);
            frame.clear(Color::TRANSPARENT);
            assert_eq!(*copy, before, "the copy is not the frame");
        });
    }

    #[test]
    fn vectors_come_back_empty() {
        with_vec(&COLUMNS, |columns| columns.extend([1, 2, 3]));
        with_vec(&COLUMNS, |columns| assert!(columns.is_empty()));
    }
}
