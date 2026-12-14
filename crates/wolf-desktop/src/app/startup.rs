//! The start-up work kept off the way to the first frame: the window shows the game as soon as it
//! can, and what only later frames need is done in the idle moments after the first one is on
//! screen. The gamepads are opened, the host's fonts are indexed on a thread of their own, and
//! the scene renderer's remaining pipelines are built one per idle moment, after which the
//! presenter writes them to its cache file.

use super::DesktopApp;

/// A piece of the work done after the first frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum IdleStep {
    /// Opens the system's gamepad backend ([`crate::gamepad::PadState::open`]).
    OpenPads,
    /// Starts indexing the host's fonts ([`wolf_host::fonts::prewarm_system_fonts`]).
    PrewarmFonts,
    /// Builds one more scene renderer pipeline ([`wolf_host::EngineHost::warm_gpu_pipeline`]).
    WarmPipeline,
}

/// What is left of the work after the first frame.
#[derive(Debug, Default)]
pub(super) struct AfterFirstFrame {
    /// The first frame is on screen: the work may begin.
    presented: bool,
    pads_opened: bool,
    fonts_started: bool,
    pipelines_warm: bool,
}

impl AfterFirstFrame {
    /// Notes that a frame reached the screen.
    pub(super) const fn presented(&mut self) {
        self.presented = true;
    }

    /// The step for the next idle moment: the gamepads first (the player may press a button at
    /// once), then the fonts' thread, then the pipelines one at a time. `None` before the first
    /// frame, and once everything is done.
    pub(super) const fn next_step(&self) -> Option<IdleStep> {
        if !self.presented {
            None
        } else if !self.pads_opened {
            Some(IdleStep::OpenPads)
        } else if !self.fonts_started {
            Some(IdleStep::PrewarmFonts)
        } else if !self.pipelines_warm {
            Some(IdleStep::WarmPipeline)
        } else {
            None
        }
    }

    /// Whether the first frame is on screen and nothing is left to do after it.
    pub(super) const fn is_done(&self) -> bool {
        self.presented && self.next_step().is_none()
    }

    /// Notes that `step` ran; `finished` says whether it has nothing more to do (the last
    /// pipeline was built). The pads and the fonts take one step each.
    pub(super) const fn ran(&mut self, step: IdleStep, finished: bool) {
        match step {
            IdleStep::OpenPads => self.pads_opened = true,
            IdleStep::PrewarmFonts => self.fonts_started = true,
            IdleStep::WarmPipeline => self.pipelines_warm = finished,
        }
    }
}

impl DesktopApp {
    /// Does one step of the work after the first frame, if any is left: called in the event
    /// loop's idle moments, once per moment so that no frame waits for more than one step.
    pub(super) fn after_first_frame_step(&mut self) {
        let Some(step) = self.after_first_frame.next_step() else {
            return;
        };
        let finished = match step {
            IdleStep::OpenPads => {
                self.pads.open();
                true
            }
            IdleStep::PrewarmFonts => {
                wolf_host::fonts::prewarm_system_fonts();
                true
            }
            IdleStep::WarmPipeline => self.host.warm_gpu_pipeline(),
        };
        // Every pipeline is built: a later run can start from them.
        if step == IdleStep::WarmPipeline
            && finished
            && let Some(presenter) = &mut self.presenter
        {
            presenter.save_pipeline_cache();
        }
        self.after_first_frame.ran(step, finished);
    }

    /// Takes the audio output's handles (the stream probe for the HUD, the voice of the settings
    /// modal's sounds) once the device, opened on a background thread, is there.
    pub(super) fn take_audio_links(&mut self) {
        let Some(handles) = self.audio_links.as_ref().and_then(|links| links.take()) else {
            return;
        };
        self.audio_links = None;
        self.set_audio_probe(handles.probe);
        self.set_ui_voice(handles.ui_voice);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_runs_before_the_first_frame_and_each_step_runs_in_turn() {
        let mut work = AfterFirstFrame::default();
        assert_eq!(work.next_step(), None, "the first frame comes first");
        work.presented();
        assert_eq!(work.next_step(), Some(IdleStep::OpenPads));
        work.ran(IdleStep::OpenPads, true);
        assert_eq!(work.next_step(), Some(IdleStep::PrewarmFonts));
        work.ran(IdleStep::PrewarmFonts, true);
        // The pipelines take a step each until the last is built.
        for _ in 0..3 {
            assert_eq!(work.next_step(), Some(IdleStep::WarmPipeline));
            work.ran(IdleStep::WarmPipeline, false);
        }
        assert!(!work.is_done(), "a pipeline is left");
        work.ran(IdleStep::WarmPipeline, true);
        assert!(work.is_done());
        assert_eq!(work.next_step(), None, "all done");
        work.presented();
        assert_eq!(work.next_step(), None, "later frames start nothing again");
    }
}
