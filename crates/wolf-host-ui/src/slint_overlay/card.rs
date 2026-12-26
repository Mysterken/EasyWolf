//! The settings modal's card: where it stands in the window, and the slide that brings the drawer
//! in and takes it out. The component (`ui/settings/modal.slint`) lays the card out; the sizes
//! here are its own.

use std::time::Duration;

use wolf_render::overlay::HudBounds;

use super::SettingsPresentation;

/// How long the drawer takes to slide in, and to slide out.
const DRAWER_IN: Duration = Duration::from_millis(180);
const DRAWER_OUT: Duration = Duration::from_millis(160);
/// The drawer's width in logical pixels: the share of the window, and its most.
pub(super) const DRAWER_SHARE: f32 = 0.85;
pub(super) const DRAWER_MAX_WIDTH: f32 = 480.0;
/// The dialog's room to the window's edges (both sides together) and its largest size, in logical
/// pixels, as `modal-width` and `modal-height` in the component.
const DIALOG_MARGIN: f32 = 24.0;
const DIALOG_MAX_SIZE: (f32, f32) = (520.0, 680.0);
/// The radius of the card's corners in logical pixels, as in the component.
pub(super) const CARD_RADIUS: f32 = 16.0;
/// Window pixels added around the card's bounds, for the rounding of its edges.
pub(super) const CARD_BLEED: u32 = 2;

/// The window pixels of the card of a `window` (width, height) laid out at `scale`: the dialog in
/// the middle, or the strip of a drawer in place. `None` for a window with no size.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]
pub(super) fn card_rect(
    presentation: SettingsPresentation,
    window: (u32, u32),
    scale: f32,
) -> Option<HudBounds> {
    let (width, height) = window;
    if width == 0 || height == 0 {
        return None;
    }
    let logical_width = width as f32 / scale;
    // The window pixels `from..to` of a card that covers them logically, within `limit`.
    let span = |from: f32, to: f32, limit: u32| {
        let from = ((from * scale).floor().max(0.0) as u32).saturating_sub(CARD_BLEED);
        let to = ((to * scale).ceil().max(0.0) as u32)
            .saturating_add(CARD_BLEED)
            .min(limit);
        (from.min(to), to)
    };
    let ((left, right), (top, bottom)) = match presentation {
        SettingsPresentation::SideDrawer => {
            let drawer = (logical_width * DRAWER_SHARE).min(DRAWER_MAX_WIDTH);
            let drawer = ((drawer * scale).ceil() as u32)
                .saturating_add(CARD_BLEED)
                .min(width);
            ((width - drawer, width), (0, height))
        }
        SettingsPresentation::CenteredModal => {
            let centred = |window: f32, most: f32| {
                let card = (window - DIALOG_MARGIN).min(most).max(0.0);
                let start = (window - card) / 2.0;
                (start, start + card)
            };
            let (left, right) = centred(logical_width, DIALOG_MAX_SIZE.0);
            let (top, bottom) = centred(height as f32 / scale, DIALOG_MAX_SIZE.1);
            (span(left, right, width), span(top, bottom, height))
        }
    };
    Some(HudBounds {
        x: i32::try_from(left).ok()?,
        y: i32::try_from(top).ok()?,
        width: right - left,
        height: bottom - top,
    })
}

/// How far the settings drawer has slid in, and the slide that moves it: a cubic ease-out.
#[derive(Debug, Clone, Copy)]
pub(super) struct DrawerSlide {
    progress: f32,
    from: f32,
    to: f32,
    start: Duration,
    length: Duration,
    moving: bool,
    closing: bool,
}

impl DrawerSlide {
    /// A drawer that is in place.
    pub(super) fn open() -> Self {
        Self {
            progress: 1.0,
            from: 1.0,
            to: 1.0,
            start: Duration::ZERO,
            length: DRAWER_IN,
            moving: false,
            closing: false,
        }
    }

    /// Begins the slide in from the edge.
    pub(super) fn start_open(&mut self, now: Duration) {
        *self = Self {
            progress: 0.0,
            from: 0.0,
            to: 1.0,
            start: now,
            length: DRAWER_IN,
            moving: true,
            closing: false,
        };
    }

    /// Begins the slide out. False when it is going out already.
    pub(super) fn start_close(&mut self, now: Duration) -> bool {
        if self.closing {
            return false;
        }
        *self = Self {
            progress: self.progress,
            from: self.progress,
            to: 0.0,
            start: now,
            length: DRAWER_OUT,
            moving: true,
            closing: true,
        };
        true
    }

    /// Where the slide is at `now`, when that is not where it was.
    pub(super) fn step(&mut self, now: Duration) -> Option<f32> {
        if !self.moving {
            return None;
        }
        let elapsed = now.saturating_sub(self.start).as_secs_f32();
        let t = (elapsed / self.length.as_secs_f32()).clamp(0.0, 1.0);
        let eased = 1.0 - (1.0 - t).powi(3);
        let progress = self.from + (self.to - self.from) * eased;
        if t >= 1.0 {
            self.moving = false;
        }
        if (progress - self.progress).abs() > f32::EPSILON {
            self.progress = progress;
            Some(progress)
        } else {
            None
        }
    }

    /// Finishes a slide in at once.
    pub(super) fn settle_open(&mut self) -> Option<f32> {
        if self.moving && !self.closing {
            self.moving = false;
            self.progress = 1.0;
            Some(1.0)
        } else {
            None
        }
    }

    pub(super) fn progress(&self) -> f32 {
        self.progress
    }

    pub(super) fn is_moving(&self) -> bool {
        self.moving
    }

    pub(super) fn is_closing(&self) -> bool {
        self.closing
    }

    pub(super) fn has_closed(&self) -> bool {
        self.closing && !self.moving
    }
}
