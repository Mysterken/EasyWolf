//! The mouse and touch screen as the game's mouse: which buttons winit's
//! events are, and where the game is drawn in the window, for each
//! presenter.
//!
//! The window's positions (`CursorMoved`, `Touch`) and its size are both in
//! physical pixels, so the display's scale factor needs no conversion here.

use winit::event::MouseButton;
use wolf_host::{POINTER_LEFT, POINTER_MIDDLE, POINTER_RIGHT, ViewRect};

use crate::wgpu_presenter;

/// How a presenter places the game in the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Geometry {
    /// wgpu: the largest image of the frame's aspect ratio that fits.
    Fractional,
    /// wgpu with `--integer-scale on`: the largest whole multiple of the frame
    /// that fits, or the fitted image when the window is smaller than the frame.
    Whole,
    /// softbuffer: the largest whole-number scale, cropped when the window
    /// is smaller than the frame.
    Integer,
    /// wgpu with the player's Stretch scale mode: the frame fills the window.
    Stretch,
}

/// Where a presenter of `geometry` draws a `frame` (width, height) image in
/// a `window` of this many pixels.
pub fn view_rect(geometry: Geometry, window: (u32, u32), frame: (u32, u32)) -> ViewRect {
    match geometry {
        Geometry::Fractional => wgpu_presenter::view_rect(window, frame),
        Geometry::Whole => wgpu_presenter::view_rect_with(window, frame, true),
        Geometry::Integer => wolf_host::scaler::integer_view_rect(frame, window),
        Geometry::Stretch => wgpu_presenter::view_rect_stretch(window, frame),
    }
}

/// The game's mouse button (`POINTER_*` bit) for a winit button. Back,
/// forward and the extra buttons are not the game's.
pub fn button_bit(button: MouseButton) -> Option<u16> {
    match button {
        MouseButton::Left => Some(POINTER_LEFT),
        MouseButton::Right => Some(POINTER_RIGHT),
        MouseButton::Middle => Some(POINTER_MIDDLE),
        MouseButton::Back | MouseButton::Forward | MouseButton::Other(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn the_three_game_buttons_have_their_bits() {
        assert_eq!(button_bit(MouseButton::Left), Some(POINTER_LEFT));
        assert_eq!(button_bit(MouseButton::Right), Some(POINTER_RIGHT));
        assert_eq!(button_bit(MouseButton::Middle), Some(POINTER_MIDDLE));
        assert_eq!(button_bit(MouseButton::Back), None);
        assert_eq!(button_bit(MouseButton::Forward), None);
        assert_eq!(button_bit(MouseButton::Other(9)), None);
    }

    #[test]
    fn each_presenter_has_its_own_geometry() {
        // A 1000 x 700 window for a 320 x 240 game drawn at 640 x 480
        // (the high-resolution UI): wgpu fills 933 px of the width, softbuffer
        // keeps the whole-number 1x of the 640 x 480 frame.
        let (window, frame) = ((1000, 700), (640, 480));
        let fractional = view_rect(Geometry::Fractional, window, frame);
        assert_eq!(fractional.width.round(), 933.0);
        let integer = view_rect(Geometry::Integer, window, frame);
        assert_eq!((integer.left, integer.top), (180.0, 110.0));
        assert_eq!((integer.width, integer.height), (640.0, 480.0));
        // The same window point is a different game pixel in each.
        let at = |view: ViewRect| view.logical((180.0, 110.0), (320, 240));
        assert_eq!(at(integer), Some((0, 0)));
        assert_ne!(at(fractional), Some((0, 0)));
        // wgpu with whole-number scaling keeps the 1x of the 640 x 480 frame too,
        // on the same pixels as softbuffer.
        let whole = view_rect(Geometry::Whole, window, frame);
        assert_eq!((whole.left, whole.top), (180.0, 110.0));
        assert_eq!((whole.width, whole.height), (640.0, 480.0));
    }

    #[test]
    fn stretch_fills_the_window_and_maps_its_corners_to_the_frames() {
        let (window, frame) = ((1000, 700), (640, 480));
        let stretch = view_rect(Geometry::Stretch, window, frame);
        assert_eq!((stretch.left, stretch.top), (0.0, 0.0));
        assert_eq!((stretch.width, stretch.height), (1000.0, 700.0));
        assert_eq!(stretch.logical((0.0, 0.0), (320, 240)), Some((0, 0)));
        assert_eq!(
            stretch.logical((999.0, 699.0), (320, 240)),
            Some((319, 239))
        );
    }
}
