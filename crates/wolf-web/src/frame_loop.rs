//! The browser glue the runner sits on: the clock, the gamepad poll, the DOM listeners,
//! the IME bridge and the `requestAnimationFrame` loop.

use super::*;

/// The play time's clock (system variables 28 to 31): the page's `performance.now()`.
pub(super) struct WebClock;

impl wolf_core::play_time::MonotonicClock for WebClock {
    fn now_ms(&self) -> u64 {
        // `performance.now()` is never negative; the fraction of a millisecond is dropped.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let ms = now_ms().max(0.0) as u64;
        ms
    }
}

/// Milliseconds on the page's monotonic clock, 0 without one.
pub(super) fn now_ms() -> f64 {
    web_sys::window()
        .and_then(|window| window.performance())
        .map_or(0.0, |performance| performance.now())
}

/// The game keys held on the connected gamepads with the standard mapping, or with none: many
/// generic USB and Bluetooth controllers report an empty mapping and still number their
/// buttons and axes as the standard does. Other mappings and `getGamepads()` errors (a page
/// the permissions policy denies gamepads) hold none.
pub(super) fn poll_gamepads(navigator: &Navigator) -> InputSnapshot {
    let Ok(pads) = navigator.get_gamepads() else {
        return InputSnapshot::default();
    };
    pads.iter()
        .filter_map(|pad| pad.dyn_into::<Gamepad>().ok())
        .filter(|pad| {
            pad.connected()
                && matches!(
                    pad.mapping(),
                    GamepadMappingType::Standard | GamepadMappingType::None
                )
        })
        .map(|pad| {
            let buttons: Vec<bool> = pad
                .buttons()
                .iter()
                .map(|button| {
                    button
                        .dyn_into::<GamepadButton>()
                        .is_ok_and(|button| button.pressed())
                })
                .collect();
            let axes: Vec<f64> = pad
                .axes()
                .iter()
                .map(|axis| axis.as_f64().unwrap_or(0.0))
                .collect();
            gamepad_snapshot(&buttons, &axes)
        })
        .fold(InputSnapshot::default(), either)
}

/// Attaches the keyboard, gesture and focus listeners to `window`, and the
/// pointer ones to the canvas, recording them in `listeners`.
pub(super) fn listen(
    window: &Window,
    runner: &Rc<RefCell<Runner>>,
    listeners: &mut Listeners,
) -> Result<(), JsValue> {
    for (name, pressed) in [("keydown", true), ("keyup", false)] {
        let runner = runner.clone();
        listeners.add(window, name, move |event: KeyboardEvent| {
            runner.borrow_mut().key(&event, pressed);
        })?;
    }
    // Browsers let audio start on these gestures only (`keydown` above too); a
    // dropped game (`drop`) is one the player started on purpose.
    for name in ["pointerdown", "pointerup", "touchend", "click", "drop"] {
        let audio = runner.borrow().audio.clone();
        listeners.add(window, name, move |_: Event| audio.resume())?;
    }
    // The pointer is the canvas's; a right click is the game's, not the
    // page's menu.
    let canvas: EventTarget = runner.borrow().presenter.canvas().clone().into();
    for name in [
        "pointerdown",
        "pointermove",
        "pointerup",
        "pointercancel",
        "pointerleave",
    ] {
        let runner = runner.clone();
        listeners.add(&canvas, name, move |event: PointerEvent| {
            runner.borrow_mut().pointer(&event);
        })?;
    }
    {
        let runner = runner.clone();
        listeners.add(&canvas, "wheel", move |event: WheelEvent| {
            if runner.borrow_mut().wheel(&event) {
                event.prevent_default();
            }
        })?;
    }
    // The side buttons that open a panel are not the browser's "back" and "forward".
    {
        let runner = runner.clone();
        listeners.add(&canvas, "mouseup", move |event: MouseEvent| {
            if runner.borrow().has_side_button(event.button()) {
                event.prevent_default();
            }
        })?;
    }
    listeners.add(&canvas, "contextmenu", |event: Event| {
        event.prevent_default()
    })?;
    listen_ime(&runner.borrow().ime_input, runner, listeners)?;
    for (name, focused) in [("focus", true), ("blur", false)] {
        let runner = runner.clone();
        listeners.add(window, name, move |_: Event| {
            runner.borrow_mut().focus(focused);
        })?;
    }
    listen_runtime(window, runner, listeners)
}

/// Attaches the listeners of the pack's `[runtime]` table: `visibilitychange` on the document
/// (a hidden tab mutes and pauses as an unfocused one does), and, only for a pack that asks
/// (`confirm_on_exit`), `beforeunload` on the window, which has the browser ask before the page
/// closes while a game runs. They come off with the game's other listeners, so a page with no
/// game running never asks.
fn listen_runtime(
    window: &Window,
    runner: &Rc<RefCell<Runner>>,
    listeners: &mut Listeners,
) -> Result<(), JsValue> {
    let document = runner.borrow().document.clone();
    let hidden_runner = runner.clone();
    let shown = document.clone();
    listeners.add(&document, "visibilitychange", move |_: Event| {
        let visible = shown.visibility_state() == web_sys::VisibilityState::Visible;
        if let Ok(mut runner) = hidden_runner.try_borrow_mut() {
            runner.visibility(visible);
        }
    })?;
    if runner.borrow().page.wants_exit_guard() {
        let runner = runner.clone();
        listeners.add(
            window,
            "beforeunload",
            move |event: web_sys::BeforeUnloadEvent| {
                let confirms = runner
                    .try_borrow()
                    .is_ok_and(|runner| runner.page.confirms_exit(!runner.host.should_exit));
                if confirms {
                    // The browser shows its own text; an empty return value asks in the browsers
                    // that still look at it.
                    event.prevent_default();
                    event.set_return_value("");
                }
            },
        )?;
    }
    Ok(())
}

/// The hidden `<input id="wolf-ime-input">` of the page, or one made here.
/// It must be rendered (not `display: none`) for touch screens to raise their
/// keyboard for it, so it is only made invisible.
pub(super) fn ime_input(document: &Document) -> Result<HtmlInputElement, JsValue> {
    if let Some(found) = document.get_element_by_id("wolf-ime-input") {
        return Ok(found.dyn_into()?);
    }
    let input: HtmlInputElement = document.create_element("input")?.dyn_into()?;
    input.set_id("wolf-ime-input");
    input.set_type("text");
    for (name, value) in [
        ("autocomplete", "off"),
        ("autocorrect", "off"),
        ("autocapitalize", "off"),
        ("spellcheck", "false"),
        ("enterkeyhint", "done"),
        ("aria-hidden", "true"),
        ("tabindex", "-1"),
        (
            "style",
            "position:fixed;left:0;bottom:0;width:1px;height:1px;opacity:0;\
             pointer-events:none;border:0;padding:0;font-size:16px",
        ),
    ] {
        input.set_attribute(name, value)?;
    }
    document.body().ok_or("no body")?.append_child(&input)?;
    Ok(input)
}

/// Attaches the composition and `input` listeners of the hidden `<input>`:
/// what an IME or a touch screen's keyboard types reaches the input box
/// there. A listener that finds the runner busy (the focus moved inside a
/// frame) skips its event.
pub(super) fn listen_ime(
    input: &HtmlInputElement,
    runner: &Rc<RefCell<Runner>>,
    listeners: &mut Listeners,
) -> Result<(), JsValue> {
    let target: EventTarget = input.clone().into();
    let state = runner.clone();
    listeners.add(&target, "compositionstart", move |_: CompositionEvent| {
        if let Ok(mut runner) = state.try_borrow_mut() {
            runner.composing = true;
        }
    })?;

    let state = runner.clone();
    listeners.add(&target, "compositionend", move |event: CompositionEvent| {
        if let Ok(mut runner) = state.try_borrow_mut() {
            runner.composing = false;
            if let Some(edit) = composition_end_edit(event.data().as_deref()) {
                runner.host.text_entry_key(edit);
            }
            runner.just_composed = true;
            runner.ime_input.set_value(IME_SENTINEL);
        }
    })?;

    let state = runner.clone();
    listeners.add(&target, "input", move |event: InputEvent| {
        if let Ok(mut runner) = state.try_borrow_mut() {
            if runner.just_composed {
                runner.just_composed = false;
                runner.ime_input.set_value(IME_SENTINEL);
                return;
            }
            // The sentinel is gone: the soft Backspace deleted it.
            if !runner.composing && runner.ime_input.value().is_empty() {
                runner.host.text_entry_key(EntryKey::Backspace);
                runner.ime_input.set_value(IME_SENTINEL);
                return;
            }
            let edit = input_event_edit(
                &event.input_type(),
                event.data().as_deref(),
                runner.composing,
            );
            if let Some(edit) = edit {
                runner.host.text_entry_key(edit);
            }
            // While composing the IME owns the text; clearing it would end it.
            if !runner.composing {
                runner.ime_input.set_value(IME_SENTINEL);
            }
        }
    })?;

    let state = runner.clone();
    listeners.add(&target, "blur", move |_: Event| {
        if let Ok(mut runner) = state.try_borrow_mut() {
            runner.composing = false;
            runner.ime_input.set_value(IME_SENTINEL);
        }
    })
}

pub(super) type FrameCallback = Closure<dyn FnMut(f64)>;

/// The animation-frame loop of a game.
pub(super) struct FrameLoop {
    pub(super) window: Window,
    /// The callback, which requests the next frame with itself.
    pub(super) callback: Rc<RefCell<Option<FrameCallback>>>,
    /// The frame requested last.
    pub(super) pending: Rc<Cell<i32>>,
}

impl FrameLoop {
    /// Withdraws the requested frame and frees the callback.
    pub(super) fn cancel(&self) {
        self.window.cancel_animation_frame(self.pending.get()).ok();
        self.callback.borrow_mut().take();
    }
}

/// Runs [`Runner::frame`] on every animation frame, from the next one on.
pub(super) fn run_frames(
    window: &Window,
    runner: Rc<RefCell<Runner>>,
) -> Result<FrameLoop, JsValue> {
    let callback: Rc<RefCell<Option<FrameCallback>>> = Rc::new(RefCell::new(None));
    let pending = Rc::new(Cell::new(0));
    let next = callback.clone();
    let requested = pending.clone();
    let frame_window = window.clone();
    *callback.borrow_mut() = Some(Closure::new(move |now: f64| {
        runner.borrow_mut().frame(now);
        // Command 175 ended the game: no further frames. The page hears of it as a `wolf-exit`
        // event on the window and goes back to its drop zone.
        if runner.borrow().host.should_exit {
            if let Ok(event) = web_sys::Event::new("wolf-exit") {
                let _ = frame_window.dispatch_event(&event);
            }
            return;
        }
        if let Some(next) = next.borrow().as_ref() {
            match frame_window.request_animation_frame(next.as_ref().unchecked_ref()) {
                Ok(handle) => requested.set(handle),
                Err(error) => web_sys::console::error_1(&error),
            }
        }
    }));
    let first = callback.borrow();
    let first = first.as_ref().ok_or("no frame callback")?;
    pending.set(window.request_animation_frame(first.as_ref().unchecked_ref())?);
    Ok(FrameLoop {
        window: window.clone(),
        callback: callback.clone(),
        pending,
    })
}

pub(super) fn log(message: &str) {
    web_sys::console::log_1(&JsValue::from_str(message));
}
