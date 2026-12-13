//! The background decode-ahead worker of one playing video picture: a thread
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

use wolf_core::VideoAudioClip;
use wolf_render::yuv;

use super::videos::{FramePool, VideoFrame, audio_clip, video_texture};
use crate::video::{PlaybackClock, Video, seq_to_frame};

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
    picture: VideoFrame,
}

/// What the two threads share.
struct RingState {
    /// `None` until the worker opened the video; `Err` when it cannot play.
    meta: Option<Result<WorkerMeta, ()>>,
    /// Decoded frames in increasing sequence order.
    frames: VecDeque<DecodedFrame>,
    /// Buffers of frames no longer needed, for the worker to refill.
    spare: FramePool,
    /// The sequence number the engine clock asks for.
    wanted_seq: u64,
    /// Whether the frames decoded from now on are wanted as planes.
    planar: bool,
    /// Counts the seeks: a worker that sees it change drops what it was decoding and goes on
    /// from `wanted_seq`.
    epoch: u64,
    /// The sound track of the video, until the simulation thread takes it.
    audio: Option<VideoAudioClip>,
    /// The worker has nothing more to deliver (until a seek).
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
        frame: Option<VideoFrame>,
    },
}

/// A video decoded by a worker thread.
pub(super) struct AsyncVideoPlayer {
    shared: Shared,
    looping: bool,
    /// The playback clock the engine frames and the picture's controls drive.
    clock: PlaybackClock,
    /// A seek the worker has not been told about yet (it is not open until it sets its meta).
    reseek: bool,
    /// The sequence number of the frame shown now.
    shown_seq: Option<u64>,
    /// Read by tests, which join the worker; elsewhere it exits on its own.
    #[cfg_attr(not(test), allow(dead_code))]
    handle: Option<JoinHandle<()>>,
}

impl AsyncVideoPlayer {
    /// Starts a worker decoding `bytes`; gives the bytes back when no thread
    /// can be started.
    pub(super) fn spawn(
        file: &str,
        bytes: Arc<Vec<u8>>,
        looping: bool,
        planar: bool,
    ) -> Result<Self, io::Error> {
        let shared: Shared = Arc::new((
            Mutex::new(RingState {
                meta: None,
                frames: VecDeque::new(),
                spare: FramePool::default(),
                wanted_seq: 0,
                planar,
                epoch: 0,
                audio: None,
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
            clock: PlaybackClock::default(),
            reseek: false,
            shown_seq: None,
            handle: Some(handle),
        })
    }

    /// Sets the playback speed in percent of normal: `0` or less pauses the clock, anything
    /// above runs it at that rate.
    pub(super) fn set_speed_pct(&mut self, speed_pct: i32) {
        self.clock.set_speed_pct(speed_pct);
    }

    /// Moves the playback position to `ms` milliseconds; the worker starts decoding from there.
    pub(super) fn seek_ms(&mut self, ms: i32) {
        self.clock.seek_ms(ms);
        self.reseek = true;
    }

    /// The sound track of the video once the worker has opened it; handed out only once.
    pub(super) fn take_audio(&mut self) -> Option<VideoAudioClip> {
        lock(&self.shared).audio.take()
    }

    /// Wants the frames decoded from now on as planes (`true`) or as textures. Those decoded
    /// ahead already stay as they are.
    pub(super) fn set_planar(&self, planar: bool) {
        lock(&self.shared).planar = planar;
    }

    /// Takes back a frame a newer one of this video replaced, for its buffer.
    pub(super) fn recycle(&self, frame: VideoFrame) {
        let mut state = lock(&self.shared);
        if state.finished {
            // Nothing more is decoded until a seek: hold no memory for it.
            state.spare = FramePool::default();
        } else {
            state.spare.recycle_frame(frame);
        }
    }

    /// Moves the clock on by one engine frame (none on the first tick, nor while paused), and
    /// takes the frame the clock stands at from the worker.
    pub(super) fn poll(&mut self, fresh: bool) -> Poll {
        if !fresh {
            self.clock.tick();
        }
        let mut state = lock(&self.shared);
        let meta = match state.meta {
            None => return Poll::Opening,
            Some(Err(())) => return Poll::Failed,
            Some(Ok(meta)) => meta,
        };
        let raw = self.clock.seq(meta.fps_num, meta.fps_den);
        let target = if self.looping {
            raw
        } else {
            raw.min(meta.frame_count as u64 - 1)
        };
        state.wanted_seq = target;
        if std::mem::take(&mut self.reseek) {
            // Frames decoded for the old position are of no use: decode afresh from the new one.
            state.epoch += 1;
            while let Some(stale) = state.frames.pop_front() {
                state.spare.recycle_frame(stale.picture);
            }
            state.finished = false;
            self.shown_seq = None;
            self.shared.1.notify_all();
        }
        let mut candidate = None;
        if self.shown_seq != Some(target) {
            while state
                .frames
                .front()
                .is_some_and(|frame| frame.seq <= target)
            {
                if let Some(passed) = std::mem::replace(&mut candidate, state.frames.pop_front()) {
                    state.spare.recycle_frame(passed.picture);
                }
            }
            if candidate.is_some() {
                self.shared.1.notify_one();
            }
        }
        drop(state);
        let frame = candidate.map(|frame| {
            self.shown_seq = Some(frame.seq);
            frame.picture
        });
        Poll::Playing {
            timing: (
                self.clock.position_ms(meta.duration_ms, self.looping),
                i32::try_from(meta.duration_ms).unwrap_or(i32::MAX),
            ),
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
        self.clock.set_units(u128::from(ticks) * 100_000);
    }

    /// Cancels the worker and waits until it has exited.
    pub(super) fn cancel_and_join(mut self) -> bool {
        let handle = self.handle.take();
        drop(self);
        handle.is_some_and(|handle| handle.join().is_ok())
    }
}

/// The frame `video` is at, as planes when `shared` asks for them and the video has them,
/// otherwise as a texture, in a buffer of `shared`'s pool when it has one.
fn decoded_frame(video: &mut Video, shared: &Shared) -> Option<VideoFrame> {
    let info = video.info();
    let size = (info.width, info.height);
    let opaque = video.is_opaque();
    let planar = {
        let mut state = lock(shared);
        state
            .planar
            .then(|| state.spare.take_planes(yuv::packed_len(size.0, size.1)))
    };
    if let Some(buffer) = planar {
        match video.planar(buffer) {
            Ok(frame) => return Some(VideoFrame::Planar(frame)),
            Err(buffer) => lock(shared).spare.recycle_planes(buffer),
        }
    }
    let rgba = video.rgba()?;
    let buffer = lock(shared).spare.take(rgba.len() / 4);
    video_texture(size, rgba, opaque, buffer).map(VideoFrame::Rgba)
}

/// Delivers `picture` as frame `seq` decoded in seek epoch `epoch`; whether the worker goes on.
/// A frame of an epoch a seek has ended is dropped.
fn deliver(shared: &Shared, epoch: u64, seq: u64, picture: VideoFrame, last: bool) -> bool {
    let mut state = lock(shared);
    if state.cancelled {
        return false;
    }
    if state.epoch != epoch {
        state.spare.recycle_frame(picture);
        return true;
    }
    state.frames.push_back(DecodedFrame { seq, picture });
    if last {
        state.finished = true;
    }
    shared.1.notify_all();
    true
}

/// Blocks until the worker has a frame to decode: the clock's wanted sequence number, or `None`
/// once cancelled. A seek moves `epoch` and `next_seq` to the position it asked for.
fn await_work(shared: &Shared, epoch: &mut u64, next_seq: &mut u64) -> Option<u64> {
    let mut state = lock(shared);
    loop {
        if state.cancelled {
            return None;
        }
        if state.epoch != *epoch {
            *epoch = state.epoch;
            *next_seq = state.wanted_seq;
            break;
        }
        if !state.finished && state.frames.len() < LOOKAHEAD_FRAMES {
            break;
        }
        state = shared.1.wait(state).unwrap_or_else(PoisonError::into_inner);
    }
    Some(state.wanted_seq)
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
    let audio = video.audio_pcm().map(audio_clip);
    video.seek(0);
    // A video whose first frame cannot be decoded is no playable video.
    let Some(first) = decoded_frame(&mut video, shared) else {
        return;
    };
    let last = !looping && frame_count == 1;
    {
        let mut state = lock(shared);
        if state.cancelled {
            return;
        }
        state.meta = Some(Ok(meta));
        state.audio = audio;
        shared.1.notify_all();
    }
    let mut epoch = 0u64;
    if !deliver(shared, epoch, 0, first, last) {
        return;
    }
    let mut next_seq = 1u64;
    loop {
        let Some(wanted) = await_work(shared, &mut epoch, &mut next_seq) else {
            return;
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
        let Some(picture) = decoded_frame(&mut video, shared) else {
            return;
        };
        if !deliver(shared, epoch, next_seq, picture, last) {
            return;
        }
        next_seq += 1;
    }
}
