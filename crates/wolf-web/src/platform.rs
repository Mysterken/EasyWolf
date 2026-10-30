// crates/wolf-web/src/platform.rs
//! What a phone or laptop offers a game being played: keeping the screen on
//! ([`WakeLock`]) and a short buzz under the thumb ([`vibrate`]). Both are
//! courtesies, so a browser without them, or one that refuses, gets no error.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use js_sys::Reflect;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::Navigator;

/// How long a tap on the touch gamepad buzzes (milliseconds).
pub const TAP_VIBRATION_MS: u32 = 12;

/// `object[name]` as a function, when it is one.
pub(crate) fn method(object: &JsValue, name: &str) -> Option<js_sys::Function> {
    Reflect::get(object, &name.into()).ok()?.dyn_into().ok()
}

/// Whether the touch selection buzzes at each step (a swipe press, a selection a drag moved, a
/// tap that moved the cursor). A constant for now; the player settings (P4) will
/// make it a saved setting.
pub const HAPTIC_TICKS: bool = true;

/// Buzzes the device for `ms` milliseconds (`navigator.vibrate`). A browser
/// without it (Safari on iOS, desktops among them) is detected, not called:
/// nothing happens and nothing fails.
pub fn vibrate(navigator: &Navigator, ms: u32) -> bool {
    let Some(buzz) = method(navigator.as_ref(), "vibrate") else {
        return false;
    };
    buzz.call1(navigator.as_ref(), &JsValue::from(ms))
        .ok()
        .and_then(|done| done.as_bool())
        .unwrap_or(false)
}

/// The screen wake lock (`navigator.wakeLock.request('screen')`): while held,
/// the screen does not dim or lock during a long cutscene. A browser drops the
/// lock when the page is hidden, so [`Self::request`] is called again when
/// the page is back.
#[derive(Debug, Clone, Default)]
pub struct WakeLock {
    sentinel: Rc<RefCell<Option<JsValue>>>,
    /// A request is on its way; asking again waits for its answer.
    requesting: Rc<Cell<bool>>,
}

impl WakeLock {
    /// Whether the lock is held: a sentinel the browser has not released.
    pub fn is_held(&self) -> bool {
        self.sentinel.borrow().as_ref().is_some_and(|sentinel| {
            !Reflect::get(sentinel, &"released".into())
                .ok()
                .and_then(|released| released.as_bool())
                .unwrap_or(true)
        })
    }

    /// Asks for the lock unless it is held already or being asked for.
    pub fn request(&self) {
        if self.requesting.get() || self.is_held() {
            return;
        }
        let Some(window) = web_sys::window() else {
            return;
        };
        let Some(lock) = Reflect::get(&window.navigator(), &"wakeLock".into())
            .ok()
            .filter(JsValue::is_object)
        else {
            return;
        };
        let Some(request) = method(&lock, "request") else {
            return;
        };
        // Throws in an insecure context or when the page is hidden.
        let Ok(promise) = request.call1(&lock, &"screen".into()) else {
            return;
        };
        self.requesting.set(true);
        let (slot, requesting) = (self.sentinel.clone(), self.requesting.clone());
        spawn_local(async move {
            let granted = JsFuture::from(js_sys::Promise::from(promise)).await;
            requesting.set(false);
            match granted {
                Ok(sentinel) => *slot.borrow_mut() = Some(sentinel),
                Err(error) => log::debug!("no screen wake lock: {error:?}"),
            }
        });
    }

    /// Gives the lock up.
    pub fn release(&self) {
        let sentinel = self.sentinel.borrow_mut().take();
        if let Some(sentinel) = sentinel
            && let Some(release) = method(&sentinel, "release")
        {
            let _ = release.call0(&sentinel);
        }
    }
}
