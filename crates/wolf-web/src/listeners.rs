// crates/wolf-web/src/listeners.rs
//! The event listeners of a running game, kept so that they can be taken off
//! again when the page switches to another game.

use std::any::Any;

use wasm_bindgen::convert::FromWasmAbi;
use wasm_bindgen::prelude::*;
use web_sys::EventTarget;

/// An attached listener and the closure behind it.
struct Listener {
    target: EventTarget,
    name: &'static str,
    function: js_sys::Function,
    /// The `Closure`, kept alive while the listener is attached.
    closure: Box<dyn Any>,
}

/// The listeners a game attached to the page. Dropping them detaches them.
#[derive(Default)]
pub struct Listeners(Vec<Listener>);

impl Listeners {
    /// Calls `handler` for every `name` event on `target`.
    ///
    /// # Errors
    ///
    /// The browser refuses the listener.
    pub fn add<E: FromWasmAbi + 'static>(
        &mut self,
        target: &EventTarget,
        name: &'static str,
        handler: impl FnMut(E) + 'static,
    ) -> Result<(), JsValue> {
        let closure = Closure::<dyn FnMut(E)>::new(handler);
        let function: js_sys::Function =
            closure.as_ref().unchecked_ref::<js_sys::Function>().clone();
        target.add_event_listener_with_callback(name, &function)?;
        self.0.push(Listener {
            target: target.clone(),
            name,
            function,
            closure: Box::new(closure),
        });
        Ok(())
    }

    /// Detaches every listener and frees its closure.
    pub fn remove_all(&mut self) {
        for listener in self.0.drain(..) {
            let _ = listener
                .target
                .remove_event_listener_with_callback(listener.name, &listener.function);
        }
    }

    /// Leaves every listener attached for good: the page owns them from now
    /// on, as when a game that is never stopped loses its handle.
    pub fn leak(&mut self) {
        for listener in self.0.drain(..) {
            std::mem::forget(listener.closure);
        }
    }
}

impl Drop for Listeners {
    fn drop(&mut self) {
        self.remove_all();
    }
}
