//! What a window does when its scale factor changes.
//!
//! On X11 winit answers a change by resizing the window to keep its logical
//! size. Two monitors that disagree on the scale make the window report
//! several changes while it is still being placed, and each resize is worked
//! out from a size the earlier one has not reached yet: a 640 x 480 window
//! asked to go to 1.5x and back ends at 427 x 320. X11 applications keep their
//! pixel size across monitors, so the window does the same.

use winit::dpi::PhysicalSize;
use winit::event::InnerSizeWriter;
use winit::event_loop::ActiveEventLoop;

/// True when `event_loop` talks to an X server.
#[cfg(all(
    unix,
    not(target_vendor = "apple"),
    not(target_os = "android"),
    not(target_os = "redox")
))]
fn uses_x11(event_loop: &ActiveEventLoop) -> bool {
    use winit::platform::x11::ActiveEventLoopExtX11;
    event_loop.is_x11()
}

/// True when `event_loop` talks to an X server (never on this platform).
#[cfg(not(all(
    unix,
    not(target_vendor = "apple"),
    not(target_os = "android"),
    not(target_os = "redox")
)))]
fn uses_x11(_event_loop: &ActiveEventLoop) -> bool {
    false
}

/// Answers a scale factor change of a window that is `current` large: on X11 the window keeps
/// that size, elsewhere the platform's own handling (the logical size is kept) stands.
pub fn keep_size_across_scale_change(
    event_loop: &ActiveEventLoop,
    current: PhysicalSize<u32>,
    writer: &mut InnerSizeWriter,
) {
    if uses_x11(event_loop) {
        // Refused only where the platform cannot resize, and then there is nothing to keep.
        let _ = writer.request_inner_size(current);
    }
}
