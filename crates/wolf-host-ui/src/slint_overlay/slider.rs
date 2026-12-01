//! The sliders of the modal, which the host drags itself: a press on a track holds it, and the
//! slider follows the pointer until it comes up.

use super::{SlintOverlay, index};
use crate::settings_overlay::pages;
use crate::settings_overlay::{Setting, SettingsTab};
use crate::slint_ui::{SettingsModal, SliderTrack};

/// The room at each end of a slider's track for its thumb, as the component keeps it.
pub(super) const SLIDER_INSET: f32 = 10.0;
/// How far, in logical pixels, a press may be from a slider's track and still hold it: along the
/// track past its ends, and across it.
const SLIDER_REACH: (f32, f32) = (14.0, 20.0);

/// A slider of the modal, which the host drags itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SliderKind {
    PadOpacity,
    PadScale,
    LongPress,
    SwipeStep,
    MasterVolume,
    BgmVolume,
    SeVolume,
    FastForward,
}

impl SliderKind {
    const ALL: [Self; 8] = [
        Self::PadOpacity,
        Self::PadScale,
        Self::LongPress,
        Self::SwipeStep,
        Self::MasterVolume,
        Self::BgmVolume,
        Self::SeVolume,
        Self::FastForward,
    ];

    /// The tab that holds it.
    pub(super) fn tab(self) -> SettingsTab {
        match self {
            Self::PadOpacity | Self::PadScale => SettingsTab::Controls,
            Self::LongPress | Self::SwipeStep => SettingsTab::Touch,
            Self::MasterVolume | Self::BgmVolume | Self::SeVolume => SettingsTab::Audio,
            Self::FastForward => SettingsTab::System,
        }
    }

    /// The row it is the slider of.
    fn setting(self) -> Setting {
        match self {
            Self::PadOpacity => Setting::PadOpacity,
            Self::PadScale => Setting::PadScale,
            Self::LongPress => Setting::LongPress,
            Self::SwipeStep => Setting::SwipeStep,
            Self::MasterVolume => Setting::MasterVolume,
            Self::BgmVolume => Setting::BgmVolume,
            Self::SeVolume => Setting::SeVolume,
            Self::FastForward => Setting::FastForward,
        }
    }

    fn track(self, ui: &SettingsModal) -> SliderTrack {
        match self {
            Self::PadOpacity => ui.get_pad_opacity_track(),
            Self::PadScale => ui.get_pad_scale_track(),
            Self::LongPress => ui.get_long_press_track(),
            Self::SwipeStep => ui.get_swipe_step_track(),
            Self::MasterVolume => ui.get_master_volume_track(),
            Self::BgmVolume => ui.get_bgm_volume_track(),
            Self::SeVolume => ui.get_se_volume_track(),
            Self::FastForward => ui.get_fast_forward_track(),
        }
    }

    fn set(self, ui: &SettingsModal, value: f32) {
        match self {
            Self::PadOpacity => ui.set_pad_opacity(value),
            Self::PadScale => ui.set_pad_scale(value),
            Self::LongPress => ui.set_long_press_ms(value),
            Self::SwipeStep => ui.set_swipe_step_mm(value),
            Self::MasterVolume => ui.set_master_volume(value),
            Self::BgmVolume => ui.set_bgm_volume(value),
            Self::SeVolume => ui.set_se_volume(value),
            Self::FastForward => ui.set_fast_forward(value),
        }
    }
}

impl SlintOverlay {
    /// The slider whose track a press at logical `(x, y)` lands on, on the page shown.
    pub(super) fn slider_at(&self, x: f32, y: f32) -> Option<SliderKind> {
        if y < self.ui.get_pages_top() || y > self.ui.get_pages_bottom() {
            return None;
        }
        let tab = self.ui.get_active_tab();
        let on_page = |kind: SliderKind| {
            if self.pages.is_flat() {
                self.pages.tabs().contains(&kind.tab())
            } else {
                index(kind.tab().index()) == tab
            }
        };
        SliderKind::ALL.into_iter().find(|&kind| {
            if !on_page(kind)
                || !pages::shows(&self.policy, kind.setting())
                || (kind == SliderKind::FastForward && !self.ui.get_developer_options())
            {
                return false;
            }
            let track = kind.track(&self.ui);
            x >= track.left - SLIDER_REACH.0
                && x <= track.right + SLIDER_REACH.0
                && (y - track.y).abs() <= SLIDER_REACH.1
        })
    }

    /// Sets `kind` to where logical pixel `x` is along its track, as the slider itself would.
    pub(super) fn drag_slider(&mut self, kind: SliderKind, x: f32) {
        let track = kind.track(&self.ui);
        let span = (track.right - track.left - 2.0 * SLIDER_INSET).max(1.0);
        let ratio = ((x - track.left - SLIDER_INSET) / span).clamp(0.0, 1.0);
        kind.set(
            &self.ui,
            track.minimum + (track.maximum - track.minimum) * ratio,
        );
        self.fresh = true;
    }
}
