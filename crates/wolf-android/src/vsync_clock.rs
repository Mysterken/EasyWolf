//! When the display takes pictures: a frame deadline and the refresh period, asked of
//! `AChoreographer` on the thread that runs the event loop, whose looper delivers the answers.
//!
//! Deadlines are Android 13's (API 33) and the app runs from Android 8, so the functions are
//! found in `libandroid.so` when the app runs. Where they are missing, and off Android, nothing
//! is ever seen and ticks stay on the schedule's own times.

use std::time::{Duration, Instant};

use wolf_host::FixedTimestep;
use wolf_host::phase_lock::PhaseLock;

/// Ticks between two questions to the display: half a second of a 60 fps game, well within
/// what [`PhaseLock`] trusts an answer for.
const TICKS_PER_ASK: u32 = 30;

/// Runs a game's ticks at a steady place in the display's refresh cycle.
#[derive(Debug, Default)]
pub struct TickPhase {
    lock: PhaseLock,
    /// When the latest tick ran, until its picture is queued.
    woke: Option<Instant>,
    until_ask: u32,
}

impl TickPhase {
    /// The ticks of `timestep` due at `now`; `locked` moves each to its place in the refresh
    /// cycle, and otherwise it runs when the schedule has it due.
    pub fn advance(&mut self, timestep: &mut FixedTimestep, now: Instant, locked: bool) -> u32 {
        if let Some((deadline, period)) = take() {
            self.lock.observe(deadline, period, now);
        }
        let ticks = timestep.advance_at(now, |due| self.run_at(due, locked));
        if ticks > 0 {
            self.woke = Some(now);
            if self.until_ask == 0 {
                ask();
                self.until_ask = TICKS_PER_ASK;
            }
            self.until_ask -= 1;
        }
        ticks
    }

    /// When the tick the schedule has due at `due` is to run.
    pub fn run_at(&self, due: Instant, locked: bool) -> Instant {
        if locked { self.lock.wake_for(due) } else { due }
    }

    /// The picture of the latest tick was queued at `now`; `behind` while the graphics chip
    /// was still drawing the one before it.
    pub fn queued(&mut self, now: Instant, behind: bool) {
        if let Some(woke) = self.woke.take() {
            self.lock.observe_work(now.saturating_duration_since(woke));
            let released = self.lock.is_released();
            self.lock.observe_backlog(behind);
            if self.lock.is_released() != released {
                if released {
                    log::info!("tick phase: locked to the display again");
                } else {
                    log::info!("tick phase: let go, pictures back up behind the graphics chip");
                }
            }
        }
    }
}

/// A deadline and the refresh period.
type Seen = (Instant, Duration);

/// Asks for the next deadline. The answer arrives through the thread's looper; [`take`] gets it.
fn ask() {
    #[cfg(target_os = "android")]
    platform::ask();
}

/// The answer to the last [`ask`], once.
fn take() -> Option<Seen> {
    #[cfg(target_os = "android")]
    {
        platform::take()
    }
    #[cfg(not(target_os = "android"))]
    {
        None
    }
}

#[cfg(target_os = "android")]
#[allow(unsafe_code)] // The NDK's C functions, found at run time; each `unsafe` block says why it holds.
mod platform {
    use std::ffi::{CStr, c_void};
    use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
    use std::sync::{Once, OnceLock};
    use std::time::{Duration, Instant};

    /// `AChoreographer* AChoreographer_getInstance()`.
    type GetInstance = unsafe extern "C" fn() -> *mut c_void;
    /// `void (*)(const AChoreographerFrameCallbackData*, void*)`.
    type VsyncCallback = unsafe extern "C" fn(*const c_void, *mut c_void);
    /// `void AChoreographer_postVsyncCallback(AChoreographer*, AChoreographer_vsyncCallback, void*)`.
    type PostVsync = unsafe extern "C" fn(*mut c_void, VsyncCallback, *mut c_void);
    /// `size_t AChoreographerFrameCallbackData_getPreferredFrameTimelineIndex(const ..*)`.
    type PreferredIndex = unsafe extern "C" fn(*const c_void) -> usize;
    /// `int64_t AChoreographerFrameCallbackData_getFrameTimelineDeadlineNanos(const ..*, size_t)`.
    type Deadline = unsafe extern "C" fn(*const c_void, usize) -> i64;
    /// `void (*)(int64_t vsyncPeriodNanos, void*)`.
    type RateCallback = unsafe extern "C" fn(i64, *mut c_void);
    /// `void AChoreographer_registerRefreshRateCallback(AChoreographer*, .., void*)`.
    type RegisterRate = unsafe extern "C" fn(*mut c_void, RateCallback, *mut c_void);

    struct Api {
        get_instance: GetInstance,
        post_vsync: PostVsync,
        preferred_index: PreferredIndex,
        deadline: Deadline,
        register_rate: RegisterRate,
    }

    /// The last deadline not yet taken, in `CLOCK_MONOTONIC` nanoseconds; 0 for none.
    static DEADLINE: AtomicI64 = AtomicI64::new(0);
    /// The refresh period in nanoseconds; 0 until the system told it.
    static PERIOD: AtomicI64 = AtomicI64::new(0);
    /// A callback is on its way: one at a time.
    static ASKED: AtomicBool = AtomicBool::new(false);

    fn api() -> Option<&'static Api> {
        static API: OnceLock<Option<Api>> = OnceLock::new();
        API.get_or_init(|| {
            // SAFETY: `dlopen` of a system library name and `dlsym` of NUL-terminated names have
            // no other requirement; the handle is never closed, so the symbols stay valid.
            let library = unsafe { libc::dlopen(c"libandroid.so".as_ptr(), libc::RTLD_NOW) };
            if library.is_null() {
                return None;
            }
            let find = |name: &CStr| {
                // SAFETY: as above.
                let symbol = unsafe { libc::dlsym(library, name.as_ptr()) };
                (!symbol.is_null()).then_some(symbol)
            };
            let get_instance = find(c"AChoreographer_getInstance")?;
            let post_vsync = find(c"AChoreographer_postVsyncCallback")?;
            let preferred_index =
                find(c"AChoreographerFrameCallbackData_getPreferredFrameTimelineIndex")?;
            let deadline = find(c"AChoreographerFrameCallbackData_getFrameTimelineDeadlineNanos")?;
            let register_rate = find(c"AChoreographer_registerRefreshRateCallback")?;
            // SAFETY: each symbol is the NDK function of that name, whose C signature is the one
            // its type above spells (`choreographer.h`, API 24 to 33).
            unsafe {
                Some(Api {
                    get_instance: std::mem::transmute::<*mut c_void, GetInstance>(get_instance),
                    post_vsync: std::mem::transmute::<*mut c_void, PostVsync>(post_vsync),
                    preferred_index: std::mem::transmute::<*mut c_void, PreferredIndex>(
                        preferred_index,
                    ),
                    deadline: std::mem::transmute::<*mut c_void, Deadline>(deadline),
                    register_rate: std::mem::transmute::<*mut c_void, RegisterRate>(register_rate),
                })
            }
        })
        .as_ref()
    }

    unsafe extern "C" fn on_vsync(data: *const c_void, _: *mut c_void) {
        ASKED.store(false, Ordering::Relaxed);
        if let Some(api) = api() {
            // SAFETY: `data` is the callback's own, valid while it runs, and the index is the one
            // it names itself.
            let deadline = unsafe { (api.deadline)(data, (api.preferred_index)(data)) };
            DEADLINE.store(deadline, Ordering::Relaxed);
        }
    }

    unsafe extern "C" fn on_rate(period: i64, _: *mut c_void) {
        PERIOD.store(period, Ordering::Relaxed);
    }

    pub(super) fn ask() {
        let Some(api) = api() else { return };
        // SAFETY: takes nothing; returns the calling thread's choreographer, or null on a thread
        // with no looper.
        let choreographer = unsafe { (api.get_instance)() };
        if choreographer.is_null() {
            return;
        }
        static RATE: Once = Once::new();
        RATE.call_once(|| {
            // SAFETY: the choreographer is this thread's; the callback reads no data.
            unsafe { (api.register_rate)(choreographer, on_rate, std::ptr::null_mut()) }
        });
        if !ASKED.swap(true, Ordering::Relaxed) {
            // SAFETY: as above.
            unsafe { (api.post_vsync)(choreographer, on_vsync, std::ptr::null_mut()) }
        }
    }

    pub(super) fn take() -> Option<super::Seen> {
        let period = u64::try_from(PERIOD.load(Ordering::Relaxed)).ok()?;
        if period == 0 {
            return None;
        }
        let deadline = DEADLINE.swap(0, Ordering::Relaxed);
        if deadline == 0 {
            return None;
        }
        let mut now = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: `now` is a timespec to write to; `Instant` counts the same clock.
        if unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &raw mut now) } != 0 {
            return None;
        }
        let here = Instant::now();
        // The two are narrower than `i64` on a 32-bit processor.
        #[allow(clippy::useless_conversion)]
        let now = i64::from(now.tv_sec) * 1_000_000_000 + i64::from(now.tv_nsec);
        let ahead = deadline - now;
        let by = Duration::from_nanos(ahead.unsigned_abs());
        let at = if ahead < 0 {
            here.checked_sub(by)?
        } else {
            here + by
        };
        Some((at, Duration::from_nanos(period)))
    }
}
