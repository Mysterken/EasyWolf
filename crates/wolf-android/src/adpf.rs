//! Android's Dynamic Performance Framework: an `APerformanceHint` session for the game's thread,
//! told the target and the actual duration of every frame's work, so the scheduler keeps the
//! thread on a fast enough core at a high enough clock ahead of a heavy frame (a transition, a
//! burst of parallel events) instead of after a light one let it slow down.
//!
//! The API is Android 13's (API 33) and the app runs from Android 8 (API 26): its functions are
//! found in `libandroid.so` when the app runs. Where they are missing, the manager has no
//! session to give (the device does not support hints), or the platform is not Android, the
//! session is inactive and every report is dropped ([`wolf_host::perf_hint::PerformanceHint`]).

use std::time::Duration;

use wolf_host::perf_hint::PerformanceHint;

/// Nanoseconds of `duration`, as the NDK takes them (`int64_t`), saturating.
fn nanos(duration: Duration) -> i64 {
    i64::try_from(duration.as_nanos()).unwrap_or(i64::MAX)
}

/// A hint session for the calling thread; inactive where hints are not available.
pub struct Adpf {
    session: Option<platform::Session>,
    /// The target last given, so an unchanged one is not sent again.
    target: Duration,
}

impl Adpf {
    /// Opens a session for the calling thread (the game's), its frames' work to fit in `target`.
    pub fn open(target: Duration) -> Self {
        let session = platform::Session::open(nanos(target));
        match &session {
            Some(_) => log::info!("ADPF: performance hint session open, target {target:?}"),
            None => log::info!("ADPF: no performance hint session (needs Android 13)"),
        }
        Self { session, target }
    }
}

impl PerformanceHint for Adpf {
    fn update_target(&mut self, target: Duration) {
        if target == self.target {
            return;
        }
        self.target = target;
        if let Some(session) = &self.session {
            session.update_target(nanos(target));
        }
    }

    fn report_actual(&mut self, actual: Duration) {
        // The NDK refuses a duration that is not positive.
        if let Some(session) = &self.session
            && !actual.is_zero()
        {
            session.report_actual(nanos(actual));
        }
    }

    fn is_active(&self) -> bool {
        self.session.is_some()
    }
}

#[cfg(target_os = "android")]
#[allow(unsafe_code)] // The NDK's C functions, found at run time; each `unsafe` block says why it holds.
mod platform {
    use std::ffi::{CStr, c_int, c_void};
    use std::ptr::NonNull;
    use std::sync::OnceLock;

    /// `APerformanceHintManager* APerformanceHint_getManager()`.
    type GetManager = unsafe extern "C" fn() -> *mut c_void;
    /// `APerformanceHintSession* APerformanceHint_createSession(APerformanceHintManager*,
    /// const int32_t* threadIds, size_t size, int64_t initialTargetWorkDurationNanos)`.
    type CreateSession = unsafe extern "C" fn(*mut c_void, *const i32, usize, i64) -> *mut c_void;
    /// `int APerformanceHint_updateTargetWorkDuration(APerformanceHintSession*, int64_t)` and
    /// `int APerformanceHint_reportActualWorkDuration(APerformanceHintSession*, int64_t)`.
    type Report = unsafe extern "C" fn(*mut c_void, i64) -> c_int;
    /// `void APerformanceHint_closeSession(APerformanceHintSession*)`.
    type Close = unsafe extern "C" fn(*mut c_void);

    /// The functions of the API, all of them or none.
    struct Api {
        get_manager: GetManager,
        create_session: CreateSession,
        update_target: Report,
        report_actual: Report,
        close: Close,
    }

    fn api() -> Option<&'static Api> {
        static API: OnceLock<Option<Api>> = OnceLock::new();
        API.get_or_init(|| {
            // SAFETY: `dlopen` of a system library name and `dlsym` of NUL-terminated names have
            // no other requirement; `libandroid.so` is loaded in every app process, and the handle
            // is never closed, so the symbols stay valid.
            let library = unsafe { libc::dlopen(c"libandroid.so".as_ptr(), libc::RTLD_NOW) };
            if library.is_null() {
                return None;
            }
            let find = |name: &CStr| {
                // SAFETY: as above.
                let symbol = unsafe { libc::dlsym(library, name.as_ptr()) };
                (!symbol.is_null()).then_some(symbol)
            };
            let get_manager = find(c"APerformanceHint_getManager")?;
            let create_session = find(c"APerformanceHint_createSession")?;
            let update_target = find(c"APerformanceHint_updateTargetWorkDuration")?;
            let report_actual = find(c"APerformanceHint_reportActualWorkDuration")?;
            let close = find(c"APerformanceHint_closeSession")?;
            // SAFETY: each symbol is the NDK function of that name, whose C signature is the one
            // its type above spells (`performance_hint.h`, API 33).
            unsafe {
                Some(Api {
                    get_manager: std::mem::transmute::<*mut c_void, GetManager>(get_manager),
                    create_session: std::mem::transmute::<*mut c_void, CreateSession>(
                        create_session,
                    ),
                    update_target: std::mem::transmute::<*mut c_void, Report>(update_target),
                    report_actual: std::mem::transmute::<*mut c_void, Report>(report_actual),
                    close: std::mem::transmute::<*mut c_void, Close>(close),
                })
            }
        })
        .as_ref()
    }

    /// An open session, closed on drop.
    pub struct Session {
        api: &'static Api,
        session: NonNull<c_void>,
    }

    impl Session {
        /// A session for the calling thread; `None` where the API or a session is not there.
        pub fn open(target_ns: i64) -> Option<Self> {
            let api = api()?;
            // SAFETY: `getManager` takes nothing and returns the process's manager or null.
            let manager = unsafe { (api.get_manager)() };
            if manager.is_null() {
                return None;
            }
            // SAFETY: `gettid` has no preconditions.
            let thread = unsafe { libc::gettid() };
            // SAFETY: `manager` is the live manager, the one thread id is read from a valid
            // pointer with a count of 1, and a positive target is what the call asks for; it
            // returns a session or null.
            let session =
                unsafe { (api.create_session)(manager, &raw const thread, 1, target_ns.max(1)) };
            NonNull::new(session).map(|session| Self { api, session })
        }

        pub fn update_target(&self, target_ns: i64) {
            // SAFETY: `session` is open until drop; the call takes a positive duration.
            unsafe { (self.api.update_target)(self.session.as_ptr(), target_ns.max(1)) };
        }

        pub fn report_actual(&self, actual_ns: i64) {
            // SAFETY: as above.
            unsafe { (self.api.report_actual)(self.session.as_ptr(), actual_ns.max(1)) };
        }
    }

    impl Drop for Session {
        fn drop(&mut self) {
            // SAFETY: the session is open and closed once, here.
            unsafe { (self.api.close)(self.session.as_ptr()) };
        }
    }
}

/// No Android, no hints.
#[cfg(not(target_os = "android"))]
mod platform {
    /// Never opened.
    pub enum Session {}

    impl Session {
        pub fn open(_target_ns: i64) -> Option<Self> {
            None
        }

        pub fn update_target(&self, _target_ns: i64) {
            match *self {}
        }

        pub fn report_actual(&self, _actual_ns: i64) {
            match *self {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_android_the_session_is_inactive_and_takes_every_report() {
        let mut hint = Adpf::open(Duration::from_millis(16));
        assert!(!hint.is_active());
        hint.update_target(Duration::from_millis(8));
        hint.report_actual(Duration::from_millis(5));
        hint.report_actual(Duration::ZERO);
        assert_eq!(nanos(Duration::from_millis(2)), 2_000_000);
        assert_eq!(nanos(Duration::MAX), i64::MAX);
    }
}
