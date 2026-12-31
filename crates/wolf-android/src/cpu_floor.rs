//! Keeps the game's thread off the processor's slowest cores.
//!
//! The thread's work is a few milliseconds a picture, little enough for Android to leave it on a
//! small core, where the same work takes over twice as long and a picture can miss the screen's
//! deadline. Seen on a 120 Hz phone held upright. A minimum for the thread's utilization
//! (`uclamp`) tells the scheduler to take a faster core for it.

/// The minimum asked for, of the 1024 that stand for the fastest core at full speed: enough
/// for the scheduler of the measured phone to take a faster core. A higher minimum used
/// clearly more power on a still picture.
const UTILIZATION_FLOOR: u32 = 220;

/// The first Android version this is asked on: the calls are allowed to apps from Android 12,
/// and their effect was measured on a later one.
const SINCE_SDK: i32 = 33;

/// Linux's `struct sched_attr`, with the two utilization clamps (`SCHED_ATTR_SIZE_VER1`).
#[repr(C)]
#[derive(Default)]
struct SchedAttr {
    size: u32,
    policy: u32,
    flags: u64,
    nice: i32,
    priority: u32,
    runtime: u64,
    deadline: u64,
    period: u64,
    util_min: u32,
    util_max: u32,
}

/// The size of [`SchedAttr`], which tells the kernel which fields it has.
const ATTR_SIZE: u32 = 56;
const _: () = assert!(size_of::<SchedAttr>() == ATTR_SIZE as usize);

/// Threads started by this one begin without the minimum: audio and loading stay as they were.
const RESET_ON_FORK: u64 = 0x01;
/// The thread's priority stays as it is.
const KEEP_PARAMS: u64 = 0x10;
/// `util_min` is to be taken.
const UTIL_CLAMP_MIN: u64 = 0x20;

/// Asks for the minimum for the calling thread. A kernel without `uclamp` refuses it, and the
/// thread is then scheduled as before.
#[allow(unsafe_code)] // `sched_setattr` has no wrapper; the call's `unsafe` says why it holds.
pub(crate) fn apply() {
    if sdk_version() < SINCE_SDK {
        return;
    }
    let attr = SchedAttr {
        size: ATTR_SIZE,
        // `SCHED_NORMAL`, the policy an app's thread has. The reset-on-fork flag is only read
        // when a policy is given.
        policy: 0,
        flags: RESET_ON_FORK | KEEP_PARAMS | UTIL_CLAMP_MIN,
        util_min: UTILIZATION_FLOOR,
        ..SchedAttr::default()
    };
    // SAFETY: thread id 0 is the calling thread; the kernel reads `attr.size` bytes, the size of
    // the live `attr`, and keeps no pointer to it.
    let result = unsafe { libc::syscall(libc::SYS_sched_setattr, 0, &raw const attr, 0_u32) };
    if result == 0 {
        log::info!("game thread: minimum utilization {UTILIZATION_FLOOR}");
    } else {
        log::info!(
            "game thread: no minimum utilization ({})",
            std::io::Error::last_os_error()
        );
    }
}

/// The system's API level, or 0 where it cannot be read.
#[allow(unsafe_code)] // bionic's property call; the `unsafe` says why it holds.
fn sdk_version() -> i32 {
    let mut value = [0_u8; libc::PROP_VALUE_MAX as usize];
    // SAFETY: the name ends in a zero byte, and the buffer has the size the call may fill.
    let length = unsafe {
        libc::__system_property_get(c"ro.build.version.sdk".as_ptr(), value.as_mut_ptr().cast())
    };
    value
        .get(..usize::try_from(length).unwrap_or(0))
        .and_then(|bytes| std::str::from_utf8(bytes).ok())
        .and_then(|text| text.parse().ok())
        .unwrap_or(0)
}
