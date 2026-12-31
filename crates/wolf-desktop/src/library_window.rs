//! Where the library's window opens: at its preferred size where that fits the usable part of the
//! screen it opens on, else at the largest size that does, wholly on that screen.

use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::window::Window;

/// The size the library's window opens at when there is room, in logical pixels.
pub const PREFERRED: (f64, f64) = (1280.0, 720.0);

/// The smallest size the window can be made, in logical pixels: a narrow phone's, at which the
/// library still works. A screen with less room than that is filled instead.
pub const SMALLEST: (f64, f64) = (360.0, 480.0);

/// The height a title bar is taken to have while the system does not say, in logical pixels.
const TITLE_BAR: f64 = 32.0;

/// The usable part of a screen (without the task bar, where the system tells it), in physical
/// pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Screen {
    /// Its top left corner on the desktop.
    pub position: (i32, i32),
    /// Its width and height.
    pub size: (u32, u32),
}

/// Where a window goes, in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Placement {
    /// The top left corner of the window with its title bar and borders.
    pub position: (i32, i32),
    /// The size of the window's inside.
    pub size: (u32, u32),
}

/// The window on `screen` at display scale `scale`, whose title bar and borders add `frame`
/// pixels to the inside. `None` when the system gives no screen: the window then stays as it was
/// asked for.
pub fn placement(screen: Option<Screen>, scale: f64, frame: (u32, u32)) -> Option<Placement> {
    let screen = screen.filter(|screen| screen.size.0 > frame.0 && screen.size.1 > frame.1)?;
    let fit = |preferred: f64, room: u32| pixels(preferred, scale).min(room);
    let size = (
        fit(PREFERRED.0, screen.size.0 - frame.0),
        fit(PREFERRED.1, screen.size.1 - frame.1),
    );
    let middle = |origin: i32, room: u32, taken: u32| {
        origin.saturating_add(i32::try_from(room.saturating_sub(taken) / 2).unwrap_or(0))
    };
    Some(Placement {
        position: (
            middle(screen.position.0, screen.size.0, size.0 + frame.0),
            middle(screen.position.1, screen.size.1, size.1 + frame.1),
        ),
        size,
    })
}

/// `logical` pixels at display scale `scale`, in physical ones.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn pixels(logical: f64, scale: f64) -> u32 {
    (logical * scale).round().max(1.0) as u32
}

/// The inside of a game's window whose picture is `size`: `size` itself when it fits `screen`
/// with its `frame`, else the largest size of the same proportions that does.
pub fn fit_keeping_aspect(size: (u32, u32), screen: (u32, u32), frame: (u32, u32)) -> (u32, u32) {
    let room = (
        screen.0.saturating_sub(frame.0),
        screen.1.saturating_sub(frame.1),
    );
    let fits = size.0 <= room.0 && size.1 <= room.1;
    if fits || room.0 == 0 || room.1 == 0 || size.0 == 0 || size.1 == 0 {
        return size;
    }
    let (w, h) = (u64::from(size.0), u64::from(size.1));
    let narrowed = |value: u64| u32::try_from(value).unwrap_or(u32::MAX).max(1);
    let by_width = (room.0, narrowed(h * u64::from(room.0) / w));
    if by_width.1 <= room.1 {
        by_width
    } else {
        (narrowed(w * u64::from(room.1) / h), room.1)
    }
}

/// Shrinks a game's window whose inside is `size` to fit the screen it is on, keeping the
/// picture's proportions, and brings it wholly onto that screen. A window that fits is left
/// alone.
pub fn shrink_to_screen(window: &Window, size: PhysicalSize<u32>) {
    let Some(screen) = usable_screen(window) else {
        return;
    };
    let frame = frame_of(window);
    let fitted = fit_keeping_aspect((size.width, size.height), screen.size, frame);
    if fitted == (size.width, size.height) {
        return;
    }
    let _ = window.request_inner_size(PhysicalSize::new(fitted.0, fitted.1));
    let middle = |origin: i32, room: u32, taken: u32| {
        origin.saturating_add(i32::try_from(room.saturating_sub(taken) / 2).unwrap_or(0))
    };
    window.set_outer_position(PhysicalPosition::new(
        middle(screen.position.0, screen.size.0, fitted.0 + frame.0),
        middle(screen.position.1, screen.size.1, fitted.1 + frame.1),
    ));
}

/// What the title bar and borders add to the inside of `window`, in physical pixels.
fn frame_of(window: &Window) -> (u32, u32) {
    let inner = window.inner_size();
    let outer = window.outer_size();
    let mut frame = (
        outer.width.saturating_sub(inner.width),
        outer.height.saturating_sub(inner.height),
    );
    if frame.1 == 0 {
        // The window manager adds the title bar only once the window shows: leave it room.
        frame.1 = pixels(TITLE_BAR, window.scale_factor());
    }
    frame
}

/// A window whose top left corner is at `position` and whose inside is `size`, brought wholly
/// onto `screen`: as it is when it is there already, else made no larger than the screen and moved
/// the least that puts all of it there. Half the width of `frame` may hang over an edge, which is
/// where a window system keeps the border a player cannot see.
pub fn inside(
    position: (i32, i32),
    size: (u32, u32),
    screen: Screen,
    frame: (u32, u32),
) -> Placement {
    let border = i64::from(frame.0.div_ceil(2));
    let along = |at: i32, taken: u32, origin: i32, room: u32| {
        let (at, origin) = (i64::from(at), i64::from(origin));
        let end = origin + i64::from(room);
        let held = at >= origin - border && at + i64::from(taken) <= end + border;
        let moved = if held {
            at
        } else {
            at.min(end - i64::from(taken)).max(origin)
        };
        i32::try_from(moved).unwrap_or(0)
    };
    let fitted = |wanted: u32, room: u32, taken: u32| wanted.min(room.saturating_sub(taken).max(1));
    let size = (
        fitted(size.0, screen.size.0, frame.0),
        fitted(size.1, screen.size.1, frame.1),
    );
    Placement {
        position: (
            along(
                position.0,
                size.0 + frame.0,
                screen.position.0,
                screen.size.0,
            ),
            along(
                position.1,
                size.1 + frame.1,
                screen.position.1,
                screen.size.1,
            ),
        ),
        size,
    }
}

/// Brings `window` wholly onto the screen it is mostly on ([`inside`]). Where the system tells no
/// screen or place it is left alone.
pub fn keep_on_screen(window: &Window) {
    let (Some(screen), Ok(at)) = (usable_screen(window), window.outer_position()) else {
        return;
    };
    let size = window.inner_size();
    let placed = inside(
        (at.x, at.y),
        (size.width, size.height),
        screen,
        frame_of(window),
    );
    if placed.size != (size.width, size.height) {
        let _ = window.request_inner_size(PhysicalSize::new(placed.size.0, placed.size.1));
    }
    if placed.position != (at.x, at.y) {
        window.set_outer_position(PhysicalPosition::new(placed.position.0, placed.position.1));
    }
}

/// Sizes and places `window`, still hidden, on the screen it opens on. Where the system tells no
/// screen it is left as it was asked for.
pub fn fit_to_screen(window: &Window) {
    let scale = window.scale_factor();
    let frame = frame_of(window);
    let Some(placed) = placement(usable_screen(window), scale, frame) else {
        return;
    };
    window.set_min_inner_size(Some(PhysicalSize::new(
        pixels(SMALLEST.0, scale).min(placed.size.0),
        pixels(SMALLEST.1, scale).min(placed.size.1),
    )));
    // Applied at once or announced by a `Resized` event, which the window answers anyway.
    let _ = window.request_inner_size(PhysicalSize::new(placed.size.0, placed.size.1));
    window.set_outer_position(PhysicalPosition::new(placed.position.0, placed.position.1));
}

/// The whole screen the window is on: the other systems do not tell what a task bar or a dock
/// takes of it. Wayland tells no screen for a window that does not show yet.
#[cfg(not(windows))]
fn usable_screen(window: &Window) -> Option<Screen> {
    let monitor = window.current_monitor()?;
    Some(Screen {
        position: (monitor.position().x, monitor.position().y),
        size: (monitor.size().width, monitor.size().height),
    })
}

/// The work area (the screen without the task bar) of the screen the window is on.
#[cfg(windows)]
#[allow(unsafe_code)]
fn usable_screen(window: &Window) -> Option<Screen> {
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

    #[repr(C)]
    #[derive(Default)]
    struct Rect {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }
    #[repr(C)]
    #[derive(Default)]
    struct MonitorInfo {
        size: u32,
        monitor: Rect,
        work: Rect,
        flags: u32,
    }
    #[link(name = "user32")]
    unsafe extern "system" {
        fn MonitorFromWindow(window: isize, flags: u32) -> isize;
        fn GetMonitorInfoW(monitor: isize, info: *mut MonitorInfo) -> i32;
    }
    const DEFAULT_TO_NEAREST: u32 = 2;

    let RawWindowHandle::Win32(handle) = window.window_handle().ok()?.as_raw() else {
        return None;
    };
    let mut info = MonitorInfo {
        size: u32::try_from(size_of::<MonitorInfo>()).ok()?,
        ..MonitorInfo::default()
    };
    // SAFETY: the handle is that of a window that lives through both calls, and `info` is a
    // `MONITORINFO` with its size set, written only by the second call.
    let told = unsafe {
        let monitor = MonitorFromWindow(handle.hwnd.get(), DEFAULT_TO_NEAREST);
        GetMonitorInfoW(monitor, &raw mut info) != 0
    };
    let width = u32::try_from(info.work.right - info.work.left).ok()?;
    let height = u32::try_from(info.work.bottom - info.work.top).ok()?;
    told.then_some(Screen {
        position: (info.work.left, info.work.top),
        size: (width, height),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const UPRIGHT: Screen = Screen {
        position: (0, 0),
        size: (1080, 1872),
    };

    /// Left centred on a 2560 pixels wide screen that has since been unplugged, the window would
    /// reach far past the right edge of the upright one that is left.
    #[test]
    fn a_window_left_on_a_wider_screen_opens_wholly_on_the_one_there_is() {
        let placed = inside((632, 340), (1280, 720), UPRIGHT, FRAME);
        assert_eq!((placed.position, placed.size), ((0, 340), (1064, 720)));
    }

    #[test]
    fn a_window_partly_below_or_before_a_screen_is_moved_onto_it() {
        let low = inside((40, 1700), (600, 700), UPRIGHT, FRAME);
        assert_eq!((low.position, low.size), ((40, 1133), (600, 700)));
        let before = inside((-500, -200), (600, 700), UPRIGHT, FRAME);
        assert_eq!((before.position, before.size), ((0, 0), (600, 700)));
    }

    #[test]
    fn a_window_already_on_the_screen_stays_where_it_was_left() {
        for at in [(100, 50), (-8, 0), (464, 300)] {
            let placed = inside(at, (600, 700), UPRIGHT, FRAME);
            assert_eq!((placed.position, placed.size), (at, (600, 700)), "{at:?}");
        }
    }
    use pretty_assertions::assert_eq;

    /// A Windows frame at 100%: 8 pixels of border a side and a title bar.
    const FRAME: (u32, u32) = (16, 39);

    fn on(position: (i32, i32), size: (u32, u32), scale: f64, frame: (u32, u32)) -> Placement {
        let placed = placement(Some(Screen { position, size }), scale, frame).unwrap();
        // Whatever the screen, the whole window is on it.
        let right = i64::from(placed.position.0) + i64::from(placed.size.0 + frame.0);
        let bottom = i64::from(placed.position.1) + i64::from(placed.size.1 + frame.1);
        assert!(placed.position.0 >= position.0 && placed.position.1 >= position.1);
        assert!(
            right <= i64::from(position.0) + i64::from(size.0),
            "{placed:?}"
        );
        assert!(
            bottom <= i64::from(position.1) + i64::from(size.1),
            "{placed:?}"
        );
        placed
    }

    #[test]
    fn a_portrait_screen_takes_the_width_that_fits() {
        let placed = on((0, 0), (1080, 1872), 1.0, FRAME);
        assert_eq!(placed.size, (1064, 720));
        assert_eq!(placed.position, (0, 556));
    }

    #[test]
    fn a_small_laptop_screen_with_a_task_bar_takes_the_height_that_fits() {
        let placed = on((0, 0), (1366, 728), 1.0, FRAME);
        assert_eq!(placed.size, (1280, 689));
    }

    #[test]
    fn the_display_scale_counts() {
        let placed = on((0, 0), (1920, 1032), 2.0, (32, 78));
        assert_eq!(placed.size, (1888, 954));
        let roomy = on((0, 0), (3840, 2112), 2.0, (32, 78));
        assert_eq!(roomy.size, (2560, 1440));
    }

    #[test]
    fn a_large_screen_keeps_the_preferred_size_in_its_middle() {
        let placed = on((-2560, 100), (2560, 1400), 1.0, FRAME);
        assert_eq!(placed.size, (1280, 720));
        assert_eq!(placed.position, (-1928, 420));
    }

    #[test]
    fn a_game_wider_than_the_screen_shrinks_and_keeps_its_proportions() {
        // A 1280 x 960 picture on a portrait 1080 x 1872 screen.
        assert_eq!(
            fit_keeping_aspect((1280, 960), (1080, 1872), FRAME),
            (1064, 798)
        );
        // A tall one on a short screen is held by the height.
        assert_eq!(
            fit_keeping_aspect((480, 960), (1366, 728), FRAME),
            (344, 689)
        );
        // One that fits is left alone, and so is a screen that says nothing.
        assert_eq!(
            fit_keeping_aspect((640, 480), (1920, 1032), FRAME),
            (640, 480)
        );
        assert_eq!(fit_keeping_aspect((640, 480), (0, 0), FRAME), (640, 480));
    }

    #[test]
    fn an_unknown_screen_changes_nothing() {
        assert_eq!(placement(None, 1.0, FRAME), None);
        let empty = Screen {
            position: (0, 0),
            size: (0, 0),
        };
        assert_eq!(placement(Some(empty), 1.0, FRAME), None);
    }
}
