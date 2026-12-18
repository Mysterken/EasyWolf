//! The desktop's synthetic voice for command 122's `<<MS_VOICE_PLAY`: the
//! system's own speech, driven from a thread of its own so that the
//! simulation loop never waits for it.
//!
//! - Windows: the system's speech synthesizer (`WinRT`), in process.
//! - macOS: the `say` command.
//! - Linux: Speech Dispatcher through its `spd-say` client. Nothing of it is
//!   linked, so a build needs no speech package and a system without one
//!   only has no voice.

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration;

use wolf_core::SpeechRequest;
use wolf_host::SpeechEngine;

#[cfg(any(test, not(windows)))]
#[cfg_attr(
    windows,
    allow(
        dead_code,
        reason = "only the pure helpers are tested on Windows; the command voice runs elsewhere"
    )
)]
mod command;
#[cfg(windows)]
mod windows;

/// How long closing the voice waits for it to fall silent.
const CLOSE_WAIT: Duration = Duration::from_millis(500);

/// A [`SpeechRequest`] that owns its strings, for the worker thread.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Utterance {
    pub(crate) text: String,
    pub(crate) voice: Option<String>,
    pub(crate) speed: Option<i32>,
    pub(crate) volume: Option<i32>,
}

impl From<&SpeechRequest<'_>> for Utterance {
    fn from(request: &SpeechRequest<'_>) -> Self {
        Self {
            text: request.text.to_owned(),
            voice: request.voice.map(str::to_owned),
            speed: request.speed,
            volume: request.volume,
        }
    }
}

/// One platform's voice. It lives on the worker thread, so its calls may
/// take their time, but must not wait for the speaking to end.
pub(crate) trait VoiceBackend {
    /// Stops what is being spoken, then starts `utterance`.
    fn speak(&mut self, utterance: &Utterance) -> Result<(), String>;

    /// Stops what is being spoken.
    fn stop(&mut self);
}

/// The system's voice. The error says why there is none.
fn system_voice() -> Result<Box<dyn VoiceBackend>, String> {
    #[cfg(windows)]
    {
        windows::open()
    }
    #[cfg(not(windows))]
    {
        command::open()
    }
}

enum Order {
    Speak(Utterance),
    Cancel,
}

/// The desktop's [`SpeechEngine`]: orders go to a worker thread, which speaks
/// only the newest of them. It opens the system's voice at the first text to
/// say, so a game that never speaks loads no speech libraries or voices.
///
/// Requests are accepted until the worker has found that there is no voice;
/// it logs that once, and from then on every request is refused.
pub(crate) struct DesktopSpeech {
    /// `None` once closing.
    orders: Option<Sender<Order>>,
    unavailable: Arc<AtomicBool>,
    /// Disconnects when the worker ends.
    ended: Receiver<()>,
}

impl fmt::Debug for DesktopSpeech {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DesktopSpeech")
            .field("unavailable", &self.unavailable)
            .finish_non_exhaustive()
    }
}

impl DesktopSpeech {
    /// The system's voice.
    pub(crate) fn system() -> Self {
        Self::with_voice(system_voice)
    }

    /// The voice `open` makes, on the worker thread, when first needed.
    fn with_voice(
        open: impl FnOnce() -> Result<Box<dyn VoiceBackend>, String> + Send + 'static,
    ) -> Self {
        let (orders, inbox) = mpsc::channel();
        let (alive, ended) = mpsc::channel::<()>();
        let unavailable = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&unavailable);
        let worker = thread::Builder::new()
            .name("speech".to_owned())
            .spawn(move || {
                let _alive = alive;
                let Some(first) = first_utterance(&inbox) else {
                    return;
                };
                match open() {
                    Ok(mut voice) => serve(voice.as_mut(), first, &inbox),
                    Err(reason) => {
                        flag.store(true, Ordering::Release);
                        log::warn!("no synthetic voice, spoken text stays unspoken: {reason}");
                    }
                }
            });
        if let Err(error) = worker {
            unavailable.store(true, Ordering::Release);
            log::warn!("no synthetic voice, its thread did not start: {error}");
        }
        Self {
            orders: Some(orders),
            unavailable,
            ended,
        }
    }

    /// False when the order cannot reach a voice.
    fn send(&self, order: Order) -> bool {
        !self.unavailable.load(Ordering::Acquire)
            && self
                .orders
                .as_ref()
                .is_some_and(|orders| orders.send(order).is_ok())
    }
}

impl SpeechEngine for DesktopSpeech {
    fn speak(&self, request: &SpeechRequest<'_>) -> bool {
        self.send(Order::Speak(request.into()))
    }

    fn cancel(&self) {
        self.send(Order::Cancel);
    }
}

impl Drop for DesktopSpeech {
    fn drop(&mut self) {
        self.cancel();
        self.orders = None;
        // The process may end right after this: give the worker the time to
        // stop a voice that runs outside it. A stuck one is left behind.
        let _ = self.ended.recv_timeout(CLOSE_WAIT);
    }
}

/// The next order, or the newest of those already waiting behind it: with one
/// voice, only that one counts. `None` once their sender is gone.
fn next_order(inbox: &Receiver<Order>) -> Option<Order> {
    let order = inbox.recv().ok()?;
    Some(inbox.try_iter().last().unwrap_or(order))
}

/// Waits for the first order with something to say. Until then there is no
/// voice to silence, so the others are dropped.
fn first_utterance(inbox: &Receiver<Order>) -> Option<Order> {
    loop {
        let order = next_order(inbox)?;
        if matches!(&order, Order::Speak(utterance) if !utterance.text.trim().is_empty()) {
            return Some(order);
        }
    }
}

/// Carries out `first` and the orders after it until their sender is gone, then
/// falls silent.
fn serve(voice: &mut dyn VoiceBackend, first: Order, inbox: &Receiver<Order>) {
    let mut warned = false;
    // Newer orders may have arrived while the voice was opening.
    let mut waiting = Some(inbox.try_iter().last().unwrap_or(first));
    while let Some(order) = waiting.take().or_else(|| next_order(inbox)) {
        match order {
            Order::Speak(utterance) if !utterance.text.trim().is_empty() => {
                if let Err(reason) = voice.speak(&utterance)
                    && !warned
                {
                    warned = true;
                    log::warn!("the synthetic voice failed: {reason}");
                }
            }
            // Nothing to say still silences the one before it.
            Order::Speak(_) | Order::Cancel => voice.stop(),
        }
    }
    voice.stop();
}

#[cfg(test)]
mod tests;
