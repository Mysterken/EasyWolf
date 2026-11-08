// crates/wolf-android/src/aaudio_raw.rs
//! The part of `AAudio` the output stream needs, over `ndk-sys`.
//!
//! `ndk::audio` cannot ask for the one thing that matters for latency: `AAudioStreamBuilder_setUsage`
//! and `_setContentType` are API 28 calls behind its `api-level-28` feature, which does not link
//! for the app's minimum API of 26, and the builder's pointer is private, so the two cannot be
//! called on it by hand. A stream that says nothing of its use is `USAGE_MEDIA`, which Android 12
//! and later (`MagicOS`, One UI, MIUI) route through the deep-buffer media path, 100 ms and more
//! behind the game; `USAGE_GAME` with `CONTENT_TYPE_SONIFICATION` gets the fast mixer. So the stream
//! is opened here, with the two setters looked up when the app runs ([`dlsym`](libc::dlsym)) and
//! skipped on a system that has not got them.

#![allow(unsafe_code)] // The FFI to AAudio; every `unsafe` block says why it holds.

use std::ffi::{CStr, c_void};
use std::fmt;
use std::ptr::NonNull;
use std::sync::OnceLock;

use ndk_sys as sys;

use crate::reopen::StreamError;

/// `AAUDIO_USAGE_GAME`: the stream is the sound of a game.
const USAGE_GAME: i32 = 14;
/// `AAUDIO_CONTENT_TYPE_SONIFICATION`: short sounds of an interface or game, not a media player.
const CONTENT_TYPE_SONIFICATION: i32 = 4;

// The codes this module reads by number (see `reopen::stream_error_from_aaudio`) are the NDK's.
const _: () = {
    assert!(sys::AAUDIO_ERROR_DISCONNECTED == -899);
    assert!(sys::AAUDIO_ERROR_INVALID_RATE == -880);
    assert!(sys::AAUDIO_ERROR_NO_SERVICE == -881);
    assert!(sys::AAUDIO_USAGE_GAME as i32 == USAGE_GAME);
    assert!(sys::AAUDIO_CONTENT_TYPE_SONIFICATION as i32 == CONTENT_TYPE_SONIFICATION);
};

/// The NDK declares the values of its enums as `u32` constants and takes them as `i32`
/// arguments; all of them are small, which this checks as the constants are made.
const fn arg(value: u32) -> i32 {
    assert!(value <= i32::MAX as u32);
    value as i32
}

const DIRECTION_OUTPUT: i32 = arg(sys::AAUDIO_DIRECTION_OUTPUT);
const PERFORMANCE_LOW_LATENCY: i32 = arg(sys::AAUDIO_PERFORMANCE_MODE_LOW_LATENCY);
const SHARING_SHARED: i32 = arg(sys::AAUDIO_SHARING_MODE_SHARED);
const CALLBACK_CONTINUE: i32 = arg(sys::AAUDIO_CALLBACK_RESULT_CONTINUE);
const CALLBACK_STOP: i32 = arg(sys::AAUDIO_CALLBACK_RESULT_STOP);

/// An `AAudio` result code that is not `AAUDIO_OK`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Code(pub i32);

impl Code {
    /// What a loss with this code means for reopening.
    pub fn error(self) -> StreamError {
        crate::reopen::stream_error_from_aaudio(self.0)
    }
}

impl fmt::Display for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // SAFETY: `AAudio_convertResultToText` takes any code and returns a pointer to a static,
        // NUL-terminated string (never null).
        let text = unsafe { sys::AAudio_convertResultToText(self.0) };
        if text.is_null() {
            return write!(f, "AAudio error {}", self.0);
        }
        // SAFETY: non-null, static, NUL-terminated, as above.
        let text = unsafe { CStr::from_ptr(text) };
        write!(f, "{} ({})", text.to_string_lossy(), self.0)
    }
}

fn check(result: i32) -> Result<(), Code> {
    if result == sys::AAUDIO_OK {
        Ok(())
    } else {
        Err(Code(result))
    }
}

/// The calls of API 28 the builder needs, found when the app runs.
struct LateSetters {
    usage: Option<SetOption>,
    content_type: Option<SetOption>,
}

/// `void AAudioStreamBuilder_setUsage(AAudioStreamBuilder*, aaudio_usage_t)` and its content-type
/// twin: both take the builder and one `int32_t`.
type SetOption = unsafe extern "C" fn(*mut sys::AAudioStreamBuilder, i32);

fn late_setters() -> &'static LateSetters {
    static SETTERS: OnceLock<LateSetters> = OnceLock::new();
    SETTERS.get_or_init(|| {
        let find = |name: &CStr| {
            // SAFETY: `dlsym` on the default namespace with a NUL-terminated name has no other
            // requirement; `libaaudio.so` is linked into the app, so its symbols are there.
            let symbol = unsafe { libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr()) };
            // SAFETY: the NDK declares both setters as `void f(AAudioStreamBuilder*, int32_t)`,
            // which is `SetOption`; a non-null symbol of that name is that function.
            (!symbol.is_null())
                .then(|| unsafe { std::mem::transmute::<*mut c_void, SetOption>(symbol) })
        };
        LateSetters {
            usage: find(c"AAudioStreamBuilder_setUsage"),
            content_type: find(c"AAudioStreamBuilder_setContentType"),
        }
    })
}

/// A view of a stream, valid while the borrow lasts: what the data callback may ask of the stream
/// that calls it.
#[derive(Clone, Copy)]
pub struct StreamRef<'a> {
    ptr: NonNull<sys::AAudioStream>,
    _stream: std::marker::PhantomData<&'a sys::AAudioStream>,
}

impl StreamRef<'_> {
    fn get(&self, read: unsafe extern "C" fn(*mut sys::AAudioStream) -> i32) -> i32 {
        // SAFETY: `ptr` is a live stream for the lifetime of the view; the getters of `AAudio`
        // are thread safe and take nothing else.
        unsafe { read(self.ptr.as_ptr()) }
    }

    pub fn sample_rate(&self) -> i32 {
        self.get(sys::AAudioStream_getSampleRate)
    }

    pub fn frames_per_burst(&self) -> i32 {
        self.get(sys::AAudioStream_getFramesPerBurst)
    }

    /// Underruns counted on the stream so far.
    pub fn x_run_count(&self) -> i32 {
        self.get(sys::AAudioStream_getXRunCount)
    }

    /// Frames the stream has been given so far.
    pub fn frames_written(&self) -> i64 {
        // SAFETY: as in `get`.
        unsafe { sys::AAudioStream_getFramesWritten(self.ptr.as_ptr()) }
    }

    /// Whether the stream has the low-latency performance mode.
    pub fn is_low_latency(&self) -> bool {
        self.get(sys::AAudioStream_getPerformanceMode) == PERFORMANCE_LOW_LATENCY
    }

    /// `(frame position, time in nanoseconds)` of a frame the stream has presented, on the
    /// monotonic clock; `None` while it has not presented one.
    pub fn timestamp(&self) -> Option<(i64, i64)> {
        let (mut position, mut nanoseconds) = (0_i64, 0_i64);
        // SAFETY: `ptr` is live, and both out pointers are to locals that outlive the call.
        let result = unsafe {
            sys::AAudioStream_getTimestamp(
                self.ptr.as_ptr(),
                libc::CLOCK_MONOTONIC,
                &raw mut position,
                &raw mut nanoseconds,
            )
        };
        (result == sys::AAUDIO_OK).then_some((position, nanoseconds))
    }
}

/// The samples to fill: `num_frames` frames of the stream, interleaved `f32` stereo.
pub type DataCallback = Box<dyn FnMut(&StreamRef<'_>, &mut [f32]) + Send>;
/// The stream was lost, with the code `AAudio` gave.
pub type ErrorCallback = Box<dyn FnMut(Code) + Send>;

/// Channels of the stream: stereo, which is what the mixer plays.
const CHANNELS: usize = 2;
/// [`CHANNELS`] as the NDK takes it.
const CHANNEL_COUNT: i32 = 2;
const _: () = assert!(CHANNELS == CHANNEL_COUNT as usize);

/// An open `AAudio` output stream; dropping it closes it.
pub struct Stream {
    ptr: NonNull<sys::AAudioStream>,
    // The callbacks the stream calls with a pointer to each. Boxed twice so the pointer stays
    // where it is; each is called from one thread only (the data thread, the error thread), so
    // neither is aliased. They are freed after the stream closes, which waits for them.
    _data: Box<DataCallback>,
    _error: Box<ErrorCallback>,
}

impl Stream {
    /// A view for the calls that only read.
    pub fn view(&self) -> StreamRef<'_> {
        StreamRef {
            ptr: self.ptr,
            _stream: std::marker::PhantomData,
        }
    }

    /// Sizes the buffer of the stream to `frames`; the size it got.
    pub fn set_buffer_size_in_frames(&mut self, frames: i32) -> Result<i32, Code> {
        // SAFETY: `ptr` is a live stream.
        let got = unsafe { sys::AAudioStream_setBufferSizeInFrames(self.ptr.as_ptr(), frames) };
        if got < 0 { Err(Code(got)) } else { Ok(got) }
    }

    pub fn request_start(&mut self) -> Result<(), Code> {
        // SAFETY: `ptr` is a live stream.
        check(unsafe { sys::AAudioStream_requestStart(self.ptr.as_ptr()) })
    }

    pub fn frames_per_data_callback(&self) -> i32 {
        self.view().get(sys::AAudioStream_getFramesPerDataCallback)
    }

    pub fn shared(&self) -> bool {
        self.view().get(sys::AAudioStream_getSharingMode) == SHARING_SHARED
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        // SAFETY: `ptr` is the stream this value opened and nothing else closes it. Closing waits
        // for a callback that is running, so none runs after this returns.
        unsafe {
            sys::AAudioStream_close(self.ptr.as_ptr());
        }
    }
}

/// `AAudioStreamBuilder_delete` on drop.
struct Builder(NonNull<sys::AAudioStreamBuilder>);

impl Drop for Builder {
    fn drop(&mut self) {
        // SAFETY: the builder was created by `AAudio_createStreamBuilder` and is deleted once.
        unsafe {
            sys::AAudioStreamBuilder_delete(self.0.as_ptr());
        }
    }
}

unsafe extern "C" fn on_data(
    stream: *mut sys::AAudioStream,
    user_data: *mut c_void,
    audio_data: *mut c_void,
    num_frames: i32,
) -> i32 {
    let Some(ptr) = NonNull::new(stream) else {
        return CALLBACK_STOP;
    };
    let frames = usize::try_from(num_frames).unwrap_or(0);
    if frames == 0 || audio_data.is_null() || user_data.is_null() {
        return CALLBACK_CONTINUE;
    }
    // SAFETY: `user_data` is the `Box<DataCallback>` of the `Stream`, which outlives every call
    // (closing the stream waits for the callback) and is called from this thread alone.
    let callback = unsafe { &mut *user_data.cast::<DataCallback>() };
    // SAFETY: the stream was opened as `f32` stereo, and for the length of the callback AAudio
    // owns `num_frames` frames of it, `CHANNELS` aligned `f32`s each, at `audio_data`, for the
    // callback alone to write; the slice does not outlive the callback.
    let samples =
        unsafe { std::slice::from_raw_parts_mut(audio_data.cast::<f32>(), frames * CHANNELS) };
    let view = StreamRef {
        ptr,
        _stream: std::marker::PhantomData,
    };
    callback(&view, samples);
    CALLBACK_CONTINUE
}

unsafe extern "C" fn on_error(_stream: *mut sys::AAudioStream, user_data: *mut c_void, error: i32) {
    if user_data.is_null() {
        return;
    }
    // SAFETY: `user_data` is the `Box<ErrorCallback>` of the `Stream`, alive until the stream is
    // closed (which waits for this callback) and called from the one error thread.
    let callback = unsafe { &mut *user_data.cast::<ErrorCallback>() };
    callback(Code(error));
}

/// Opens a low-latency, shared, `f32` stereo output stream at the device's own rate, for the sound
/// of a game (`USAGE_GAME`, `CONTENT_TYPE_SONIFICATION`). `data` fills the buffer on the audio
/// thread; `error` is told when the stream is lost, on a thread of `AAudio`'s, and may not touch
/// the stream.
pub fn open(data: DataCallback, error: ErrorCallback) -> Result<Stream, String> {
    let mut raw = std::ptr::null_mut();
    // SAFETY: `raw` is a local that outlives the call.
    check(unsafe { sys::AAudio_createStreamBuilder(&raw mut raw) })
        .map_err(|code| format!("builder: {code}"))?;
    let builder = Builder(NonNull::new(raw).ok_or("builder: null")?);
    let at = builder.0.as_ptr();
    // SAFETY: `at` is a live builder, and each setter takes the values the NDK documents.
    unsafe {
        sys::AAudioStreamBuilder_setDirection(at, DIRECTION_OUTPUT);
        sys::AAudioStreamBuilder_setPerformanceMode(at, PERFORMANCE_LOW_LATENCY);
        sys::AAudioStreamBuilder_setSharingMode(at, SHARING_SHARED);
        sys::AAudioStreamBuilder_setFormat(at, sys::AAUDIO_FORMAT_PCM_FLOAT);
        sys::AAudioStreamBuilder_setChannelCount(at, CHANNEL_COUNT);
    }
    let late = late_setters();
    if let Some(set_usage) = late.usage {
        // SAFETY: a live builder and `USAGE_GAME`; see `late_setters`.
        unsafe { set_usage(at, USAGE_GAME) };
    }
    if let Some(set_content_type) = late.content_type {
        // SAFETY: a live builder and `CONTENT_TYPE_SONIFICATION`; see `late_setters`.
        unsafe { set_content_type(at, CONTENT_TYPE_SONIFICATION) };
    }
    let mut data = Box::new(data);
    let mut error = Box::new(error);
    // SAFETY: the callbacks and their user data are the two boxes, which the `Stream` returned
    // below keeps until after it has closed the stream. They are not moved (a `Box` keeps its
    // contents where they are).
    unsafe {
        sys::AAudioStreamBuilder_setDataCallback(
            at,
            Some(on_data),
            (&raw mut *data).cast::<c_void>(),
        );
        sys::AAudioStreamBuilder_setErrorCallback(
            at,
            Some(on_error),
            (&raw mut *error).cast::<c_void>(),
        );
    }
    let mut stream = std::ptr::null_mut();
    // SAFETY: a live builder, and `stream` is a local that outlives the call.
    check(unsafe { sys::AAudioStreamBuilder_openStream(at, &raw mut stream) })
        .map_err(|code| code.to_string())?;
    let ptr = NonNull::new(stream).ok_or("stream: null")?;
    Ok(Stream {
        ptr,
        _data: data,
        _error: error,
    })
}

/// The monotonic clock in nanoseconds, the clock of [`StreamRef::timestamp`].
pub fn monotonic_ns() -> Option<i64> {
    let mut now = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `now` is a local that outlives the call.
    let result = unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &raw mut now) };
    // `time_t` and the nanoseconds are 32 bits wide on 32-bit targets, where the conversion widens.
    #[allow(clippy::useless_conversion)]
    (result == 0).then(|| i64::from(now.tv_sec) * 1_000_000_000 + i64::from(now.tv_nsec))
}
