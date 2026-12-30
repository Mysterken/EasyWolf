//! Telling a frame the CPU drew that repeats the one before, so that a front end need not put it
//! on the screen again.
//!
//! What is compared is the finished picture ([`EngineHost::shown_frame`]), after the last thing
//! that draws into it: nothing that draws has to report a change, so a new kind of drawing
//! cannot be left out. Anything that writes the frame must be drawn by
//! `EngineHost::render_frame`, which this follows. What a front end lays over the frame (the overlay layer)
//! has a revision of its own.

use wolf_render::FrameBuffer;

use super::super::EngineHost;

/// After this many different frames in a row, only one frame in [`PROBE`] is kept and compared:
/// a scrolling map then costs next to nothing, and a scene that stops is noticed within
/// [`PROBE`] frames.
const EAGER: u32 = 8;

/// See [`EAGER`].
const PROBE: u32 = 16;

/// The last frame kept for comparison.
#[derive(Debug)]
pub(in crate::engine) struct RepeatedFrames {
    kept: FrameBuffer,
    /// The frame generation [`Self::kept`] is the picture of; `None` when it is none's.
    of: Option<u64>,
    /// Frames in a row that differed from the one before, as far as they were compared.
    differing: u32,
}

impl Default for RepeatedFrames {
    fn default() -> Self {
        Self {
            kept: FrameBuffer::new(0, 0),
            of: None,
            differing: 0,
        }
    }
}

impl RepeatedFrames {
    /// The frame generation of `frame`, just drawn and counted as `drawn`; the one `before` when
    /// it is the same picture as the frame of that generation.
    pub(super) fn generation(&mut self, before: u64, drawn: u64, frame: &FrameBuffer) -> u64 {
        // A generation moved by anything else since (the UI scale, a renderer) matches no kept
        // picture.
        if self.of == Some(before)
            && (self.kept.width, self.kept.height) == (frame.width, frame.height)
            && self.kept.pixels == frame.pixels
        {
            self.differing = 0;
            return before;
        }
        self.differing = self.differing.wrapping_add(1);
        if self.differing <= EAGER || self.differing.is_multiple_of(PROBE) {
            self.kept.width = frame.width;
            self.kept.height = frame.height;
            self.kept.pixels.clone_from(&frame.pixels);
            self.of = Some(drawn);
        } else {
            self.of = None;
        }
        drawn
    }
}

impl EngineHost {
    /// Has a CPU frame that is pixel for pixel the one before keep its
    /// [`Self::frame_generation`], so that a front end that goes by it leaves the screen alone.
    /// Off unless turned on. Nothing is compared while [`Self::has_visual_motion`] says the next
    /// frame will differ, and after several different frames in a row only some are compared, so
    /// a scene that stops can still count a few frames anew.
    pub fn set_repeated_frames_detected(&mut self, on: bool) {
        self.motion.repeated = on.then(Default::default);
    }

    /// [`Self::render_frame`], then the comparison: nothing may draw into the frame after this.
    pub(in crate::engine) fn render_cpu_frame(&mut self) {
        let before = self.frame_generation;
        self.render_frame();
        self.keep_generation_of_a_repeated_frame(before);
    }

    fn keep_generation_of_a_repeated_frame(&mut self, before: u64) {
        // A moving scene: comparing would cost more than it saves. The picture kept, if any, is
        // of an older generation, which the next comparison does not take.
        if self.has_visual_motion() {
            return;
        }
        let Some(mut repeated) = self.motion.repeated.take() else {
            return;
        };
        let drawn = self.frame_generation;
        self.frame_generation = repeated.generation(before, drawn, self.shown_frame());
        self.motion.repeated = Some(repeated);
    }
}

#[cfg(test)]
#[path = "repeated_frames_tests.rs"]
mod tests;
