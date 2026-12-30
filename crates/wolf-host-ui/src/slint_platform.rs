//! Slint's view of the host, shared by every component the host draws (the settings modal of
//! [`crate::slint_overlay`], the game launcher of [`crate::slint_launcher`]): a software window per
//! component, and one monotonic clock.
//!
//! Slint owns no window, event loop or GPU context here. The first component of a thread installs
//! the platform; each later one finds it set. The clock is wall-clock natively, so the touch events
//! of a drag carry the real time between them and a `Flickable` gets a true velocity; the browser
//! has none, and the host steps it ([`advance_clock`]).

// The thread-locals below are `const` already; on the Android target clippy asks for it anyway.
#![allow(clippy::missing_const_for_thread_local)]

#[cfg(target_arch = "wasm32")]
use std::cell::Cell;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{Platform, PlatformError, WindowAdapter, set_platform};

/// When the first component asked for the time: Slint's clock starts there.
#[cfg(not(target_arch = "wasm32"))]
static START_INSTANT: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();

thread_local! {
    /// The time Slint's animations see on a target with no monotonic clock (the browser):
    /// advanced by [`advance_clock`].
    #[cfg(target_arch = "wasm32")]
    static CLOCK: Cell<Duration> = const { Cell::new(Duration::ZERO) };
    /// How the next window repaints (see [`next_window_reuses_buffer`]).
    static REUSED_BUFFER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The window Slint made for the component that is being created.
    static NEW_WINDOW: RefCell<Option<Rc<MinimalSoftwareWindow>>> = const { RefCell::new(None) };
}

/// Puts a component's words in the language of the moment; `true` when they were in another, and
/// what the host wrote into it has to be written again. A global is per component.
pub(crate) fn follow_language(words: &wolf_ui::Tr<'_>) -> bool {
    let japanese = wolf_text::is_japanese();
    let changed = words.get_japanese() != japanese;
    if changed {
        words.set_japanese(japanese);
    }
    changed
}

/// Has a new component draw the text the menu face lacks letters for (a path or a title in
/// Japanese, say) with the system's fonts. Every component needs it: a global is per component.
pub(crate) fn use_system_fonts_where_needed(typeface: &wolf_ui::Typeface<'_>) {
    typeface.on_family_for(|text| wolf_ui::family_for(&text));
}

#[cfg(all(test, not(target_arch = "wasm32")))]
thread_local! {
    /// The time of a thread whose test drives its own clock ([`hold_clock`]).
    static HELD_CLOCK: std::cell::Cell<Option<Duration>> = const { std::cell::Cell::new(None) };
}

/// Stops this thread's clock: from now on only [`advance_clock`] moves it, so that what a test
/// sees of an animation does not depend on how fast the machine is.
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) fn hold_clock() {
    let now = current_time();
    HELD_CLOCK.set(Some(now));
}

/// The time Slint sees.
fn current_time() -> Duration {
    #[cfg(all(test, not(target_arch = "wasm32")))]
    if let Some(held) = HELD_CLOCK.get() {
        return held;
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let start = START_INSTANT.get_or_init(std::time::Instant::now);
        start.elapsed()
    }
    #[cfg(target_arch = "wasm32")]
    {
        CLOCK.with(Cell::get)
    }
}

/// The time Slint sees now: for what the host animates itself (the settings drawer's slide).
pub(crate) fn now() -> Duration {
    current_time()
}

/// Moves the clock by `step` on a target that has none of its own; natively the wall clock runs
/// by itself and `step` is not needed.
pub(crate) fn advance_clock(step: Duration) {
    #[cfg(target_arch = "wasm32")]
    CLOCK.with(|clock| clock.set(clock.get().saturating_add(step)));
    #[cfg(all(test, not(target_arch = "wasm32")))]
    HELD_CLOCK.set(HELD_CLOCK.get().map(|held| held.saturating_add(step)));
    #[cfg(not(target_arch = "wasm32"))]
    let _ = step;
}

/// Slint's view of the host: a software window per component, and a monotonic clock.
struct HostPlatform;

impl Platform for HostPlatform {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        let buffer_type = if REUSED_BUFFER.with(std::cell::Cell::take) {
            RepaintBufferType::ReusedBuffer
        } else {
            RepaintBufferType::NewBuffer
        };
        let window = MinimalSoftwareWindow::new(buffer_type);
        NEW_WINDOW.with(|slot| *slot.borrow_mut() = Some(Rc::clone(&window)));
        Ok(window)
    }

    fn duration_since_start(&self) -> Duration {
        current_time()
    }
}

/// Installs the platform for this thread: the first call does, a later one finds it set.
pub(crate) fn install() {
    // Another component of this thread already installed it: the answer is that it is set.
    let _ = set_platform(Box::new(HostPlatform));
}

/// The window the platform made for the component that was just created.
///
/// # Panics
///
/// When no component was created since the last call.
pub(crate) fn take_new_window() -> Rc<MinimalSoftwareWindow> {
    NEW_WINDOW
        .with(|slot| slot.borrow_mut().take())
        .expect("the platform made the component's window")
}

/// Makes the window of the next component created on this thread keep its buffer between draws,
/// so only what changed is drawn again. A component whose background is opaque and whose owner
/// never clears the buffer asks for it; the default is a new, cleared buffer for each draw (what a
/// translucent overlay needs).
pub(crate) fn next_window_reuses_buffer() {
    REUSED_BUFFER.with(|reused| reused.set(true));
}
