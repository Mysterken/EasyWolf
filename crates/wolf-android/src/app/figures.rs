//! The figures of the performance display, measured every [`FIGURES_EVERY_FRAMES`] frames and
//! held in between, so the display is drawn and uploaded again only when what it shows changes.
//! Measured at every frame, figures that waver from one frame to the next (the audio latency
//! among them) would have it drawn again every few frames.

use wolf_host::HudMode;
use wolf_render::overlay::HudStats;

/// How many frames one set of figures is shown for, as on the desktop.
const FIGURES_EVERY_FRAMES: u32 = 30;

/// The figures on screen.
#[derive(Debug, Default)]
pub(super) struct Figures {
    held: Option<(HudMode, HudStats)>,
    /// Frames shown since `held` was measured.
    frames: u32,
}

impl Figures {
    /// The figures of one more frame of a display in `mode`: `measure`d when the mode is new,
    /// while no frame rate is known yet and every [`FIGURES_EVERY_FRAMES`] frames, else the
    /// ones held.
    pub(super) fn frame(&mut self, mode: HudMode, measure: impl FnOnce() -> HudStats) -> HudStats {
        self.frames = self.frames.saturating_add(1);
        if let Some((of, stats)) = &self.held
            && *of == mode
            && stats.fps > 0.0
            && self.frames < FIGURES_EVERY_FRAMES
        {
            return stats.clone();
        }
        let mut stats = measure();
        // The frame rate as its text says it: a change too small to show in the text would still
        // draw the display again.
        stats.fps = format!("{:.1}", stats.fps).parse().unwrap_or(stats.fps);
        self.frames = 0;
        self.held = Some((mode, stats.clone()));
        stats
    }
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;
    use wolf_host::PlayerSettings;
    use wolf_host_ui::SettingsSession;

    use super::*;

    /// Figures as a phone measures them: every one wavers a little from frame to frame.
    fn wavering(frame: u32) -> HudStats {
        let wobble = f32::from(u8::try_from(frame % 7).unwrap_or(0));
        HudStats {
            fps: 59.98 + wobble * 0.005,
            frame_time_ms: 16.67,
            tick_time_us: 2_000 + u64::from(frame % 5) * 130,
            draw_time_us: 3_000 + u64::from(frame % 3) * 210,
            heap_bytes: Some(200 << 20),
            audio_latency_ms: Some(40.0 + wobble * 0.4),
            low_1_pct_fps: Some(55.0 + wobble * 0.2),
            target_fps: 60.0,
        }
    }

    #[test]
    fn the_display_is_drawn_again_once_in_thirty_frames_at_most() {
        let mut session = SettingsSession::new(PlayerSettings {
            hud_mode: HudMode::Detailed,
            ..PlayerSettings::default()
        });
        let mut figures = Figures::default();
        let mut shown = None;
        let mut drawn = 0;
        for frame in 0..120 {
            let stats = figures.frame(HudMode::Detailed, || wavering(frame));
            let revision = session.compose(2344, 2156, &stats).revision();
            if shown != Some(revision) {
                drawn += 1;
                shown = Some(revision);
            }
        }
        assert!((1..=4).contains(&drawn), "{drawn} drawings in 120 frames");
    }

    #[test]
    fn figures_are_measured_every_thirty_frames_and_for_a_new_mode() {
        let mut figures = Figures::default();
        let mut measured = Vec::new();
        for frame in 0..62 {
            let mode = if frame < 61 {
                HudMode::Detailed
            } else {
                HudMode::Standard
            };
            figures.frame(mode, || {
                measured.push(frame);
                wavering(frame)
            });
        }
        assert_eq!(measured, [0, 30, 60, 61]);
    }

    #[test]
    fn an_unknown_frame_rate_is_not_held() {
        let mut figures = Figures::default();
        let none = HudStats::default();
        figures.frame(HudMode::Minimal, || none);
        let stats = figures.frame(HudMode::Minimal, || wavering(1));
        assert!(stats.fps > 0.0);
    }

    /// What the display costs on this machine: a frame that changes nothing and one that draws it
    /// again.
    #[test]
    #[ignore = "a timing to run by hand, in release"]
    fn time_the_performance_display() {
        let mut session = SettingsSession::new(PlayerSettings {
            hud_mode: HudMode::Detailed,
            ..PlayerSettings::default()
        });
        let mut time = |stats: &HudStats| {
            let began = std::time::Instant::now();
            session.compose(2344, 2156, stats);
            began.elapsed()
        };
        time(&wavering(0));
        let median = |mut times: Vec<std::time::Duration>| {
            times.sort();
            times[times.len() / 2]
        };
        let same = median((0..101).map(|_| time(&wavering(0))).collect());
        let changed = median((0..101).map(|frame| time(&wavering(frame))).collect());
        let mut pacing = wolf_host::pacing::PacingStats::new(super::super::PACING_FRAMES);
        for frame in 1..=600_u32 {
            pacing.end_frame(wolf_host::pacing::PresentTimes {
                at: std::time::Duration::from_micros(u64::from(frame) * 8_333),
                acquire: std::time::Duration::ZERO,
                present: std::time::Duration::ZERO,
            });
        }
        let percentiles = median(
            (0..101)
                .map(|_| {
                    let began = std::time::Instant::now();
                    std::hint::black_box(pacing.hud());
                    began.elapsed()
                })
                .collect(),
        );
        println!("unchanged {same:?}, drawn again {changed:?}, pacing figures {percentiles:?}");
    }
}
