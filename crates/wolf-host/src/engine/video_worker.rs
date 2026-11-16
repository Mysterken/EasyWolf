// crates/wolf-host/src/engine/video_worker.rs
//! The background decode-ahead worker of one playing `.ogv` picture: a thread
//! opens the video and decodes frames into a short ring the simulation thread
//! drains, so video decoding never runs inside the 60 Hz step.
//!
//! The thread owns the [`Video`]; the two sides share only a [`RingState`]
//! behind a mutex and a condition variable. Dropping the
//! [`AsyncVideoPlayer`] cancels the worker, which exits on its own.

use std::collections::VecDeque;
use std::io;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;

use wolf_render::Texture;

use super::videos::texture_from_rgba;
use crate::video::{Video, clock_seq, seq_to_frame, timing_ms};

/// How many decoded frames the worker keeps ahead of the engine clock.
pub(super) const LOOKAHEAD_FRAMES: usize = 4;

/// What the simulation thread needs to know about an opened video.
#[derive(Debug, Clone, Copy)]
pub(super) struct WorkerMeta {
    duration_ms: u64,
    frame_count: usize,
    fps_num: u32,
    fps_den: u32,
}

/// A decoded frame and the presentation sequence number it is for.
struct DecodedFrame {
    seq: u64,
    texture: Texture,
}

/// What the two threads share.
struct RingState {
    /// `None` until the worker opened the video; `Err` when it cannot play.
    meta: Option<Result<WorkerMeta, ()>>,
    /// Decoded frames in increasing sequence order.
    frames: VecDeque<DecodedFrame>,
    /// The sequence number the engine clock asks for.
    wanted_seq: u64,
    /// The worker has nothing more to deliver.
    finished: bool,
    /// The picture is gone: the worker must stop.
    cancelled: bool,
}

type Shared = Arc<(Mutex<RingState>, Condvar)>;

fn lock(shared: &Shared) -> MutexGuard<'_, RingState> {
    shared.0.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Marks the stream finished when the worker ends, however it ends.
struct FinishGuard(Shared);

impl Drop for FinishGuard {
    fn drop(&mut self) {
        let mut state = lock(&self.0);
        if state.meta.is_none() {
            state.meta = Some(Err(()));
        }
        state.finished = true;
        self.0.1.notify_all();
    }
}

/// What one tick of the simulation thread learns from the worker.
pub(super) enum Poll {
    /// The video is not open yet, or cannot be played.
    Opening,
    Failed,
    /// The video plays: the position and length in milliseconds, and the new
    /// picture when the shown frame changed.
    Playing {
        timing: (i32, i32),
        frame: Option<Texture>,
    },
}

/// A video decoded by a worker thread.
pub(super) struct AsyncVideoPlayer {
    shared: Shared,
    looping: bool,
    /// Engine frames elapsed since the video started.
    ticks: u64,
    /// The sequence number of the frame shown now.
    shown_seq: Option<u64>,
    /// Read by tests, which join the worker; elsewhere it exits on its own.
    #[cfg_attr(not(test), allow(dead_code))]
    handle: Option<JoinHandle<()>>,
}

impl AsyncVideoPlayer {
    /// Starts a worker decoding `bytes`; gives the bytes back when no thread
    /// can be started.
    pub(super) fn spawn(file: &str, bytes: Arc<Vec<u8>>, looping: bool) -> Result<Self, io::Error> {
        let shared: Shared = Arc::new((
            Mutex::new(RingState {
                meta: None,
                frames: VecDeque::new(),
                wanted_seq: 0,
                finished: false,
                cancelled: false,
            }),
            Condvar::new(),
        ));
        let worker = Arc::clone(&shared);
        let handle = std::thread::Builder::new()
            .name(format!("video:{file}"))
            .spawn(move || run(&bytes, looping, &worker))?;
        Ok(Self {
            shared,
            looping,
            ticks: 0,
            shown_seq: None,
            handle: Some(handle),
        })
    }

    /// Moves the clock on by one engine frame (none on the first tick), and
    /// takes the frame the clock stands at from the worker.
    pub(super) fn poll(&mut self, fresh: bool) -> Poll {
        if !fresh {
            self.ticks = self.ticks.saturating_add(1);
        }
        let mut state = lock(&self.shared);
        let meta = match state.meta {
            None => return Poll::Opening,
            Some(Err(())) => return Poll::Failed,
            Some(Ok(meta)) => meta,
        };
        let raw = clock_seq(self.ticks, meta.fps_num, meta.fps_den);
        let target = if self.looping {
            raw
        } else {
            raw.min(meta.frame_count as u64 - 1)
        };
        state.wanted_seq = target;
        let mut candidate = None;
        if self.shown_seq != Some(target) {
            while state
                .frames
                .front()
                .is_some_and(|frame| frame.seq <= target)
            {
                candidate = state.frames.pop_front();
            }
            if candidate.is_some() {
                self.shared.1.notify_one();
            }
        }
        drop(state);
        let frame = candidate.map(|frame| {
            self.shown_seq = Some(frame.seq);
            frame.texture
        });
        Poll::Playing {
            timing: timing_ms(self.ticks, meta.duration_ms, self.looping),
            frame,
        }
    }
}

impl Drop for AsyncVideoPlayer {
    fn drop(&mut self) {
        let mut state = lock(&self.shared);
        state.cancelled = true;
        self.shared.1.notify_all();
    }
}

#[cfg(test)]
impl AsyncVideoPlayer {
    /// The state the worker shares, to watch the worker exit.
    pub(super) fn shared_handle(&self) -> Arc<dyn std::any::Any + Send + Sync> {
        self.shared.clone()
    }

    /// Whether the worker delivered a frame of sequence `seq` or later, or ended.
    pub(super) fn has_frame_from(&self, seq: u64) -> bool {
        let state = lock(&self.shared);
        state.finished || state.frames.iter().any(|frame| frame.seq >= seq)
    }

    /// The sequence number of the frame shown now.
    pub(super) fn shown_seq(&self) -> Option<u64> {
        self.shown_seq
    }

    /// Sets the engine frames elapsed, to make the clock jump.
    pub(super) fn set_ticks(&mut self, ticks: u64) {
        self.ticks = ticks;
    }

    /// Cancels the worker and waits until it has exited.
    pub(super) fn cancel_and_join(mut self) -> bool {
        let handle = self.handle.take();
        drop(self);
        handle.is_some_and(|handle| handle.join().is_ok())
    }
}

/// The frame `video` is at as a texture.
fn frame_texture(video: &mut Video) -> Option<Texture> {
    let info = video.info();
    let size = (info.width, info.height);
    texture_from_rgba(size, video.rgba()?)
}

/// Delivers `texture` as frame `seq`; whether the worker goes on.
fn deliver(shared: &Shared, seq: u64, texture: Texture, last: bool) -> bool {
    let mut state = lock(shared);
    if state.cancelled {
        return false;
    }
    state.frames.push_back(DecodedFrame { seq, texture });
    if last {
        state.finished = true;
    }
    shared.1.notify_all();
    !last
}

/// The worker thread: opens the video, then decodes frames ahead of the clock.
fn run(bytes: &Arc<Vec<u8>>, looping: bool, shared: &Shared) {
    let _guard = FinishGuard(Arc::clone(shared));
    if lock(shared).cancelled {
        return;
    }
    let opened = Video::open(bytes);
    // The video holds the packets it needs; the file's bytes are not kept.
    let Ok(mut video) = opened else {
        return;
    };
    let frame_count = video.frame_count();
    let info = video.info();
    let meta = WorkerMeta {
        duration_ms: video.duration_ms(),
        frame_count,
        fps_num: info.fps_num,
        fps_den: info.fps_den,
    };
    video.seek(0);
    // A video whose first frame cannot be decoded is no playable video.
    let Some(first) = frame_texture(&mut video) else {
        return;
    };
    let last = !looping && frame_count == 1;
    {
        let mut state = lock(shared);
        if state.cancelled {
            return;
        }
        state.meta = Some(Ok(meta));
        shared.1.notify_all();
    }
    if !deliver(shared, 0, first, last) {
        return;
    }
    let mut next_seq = 1u64;
    loop {
        let wanted = {
            let mut state = lock(shared);
            while !state.cancelled && !state.finished && state.frames.len() >= LOOKAHEAD_FRAMES {
                state = shared.1.wait(state).unwrap_or_else(PoisonError::into_inner);
            }
            if state.cancelled || state.finished {
                return;
            }
            state.wanted_seq
        };
        if looping && wanted > next_seq {
            // Whole loops decode to the same frames: skip them.
            let cycles = (wanted - next_seq) / frame_count as u64;
            next_seq += cycles * frame_count as u64;
        }
        let index = seq_to_frame(next_seq, frame_count, looping);
        let last = !looping && index + 1 >= frame_count;
        video.seek(index);
        if next_seq < wanted && !last {
            // The clock is past this frame: decoded for the next ones, not converted.
            next_seq += 1;
            continue;
        }
        let Some(texture) = frame_texture(&mut video) else {
            return;
        };
        if !deliver(shared, next_seq, texture, last) {
            return;
        }
        next_seq += 1;
    }
}
