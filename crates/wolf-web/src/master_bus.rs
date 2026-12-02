// crates/wolf-web/src/master_bus.rs
//! The one gain node every sound and track of the game plays through before the speakers, so the
//! page can silence all of it at once (`mute_on_unfocus`) and bring it back at the level it had:
//! the nodes behind it keep their own volumes and the music keeps its place while it is silent.

use std::cell::{Cell, RefCell};

use wasm_bindgen::JsValue;
use web_sys::{AudioContext, AudioNode, GainNode};

/// Seconds the gain takes to move to its new level: short enough to be at once, long enough
/// not to click.
const RAMP: f64 = 0.02;

/// The master gain of a game's audio.
#[derive(Default)]
pub struct MasterBus {
    /// Made on first use, with the context's destination behind it.
    gain: RefCell<Option<GainNode>>,
    muted: Cell<bool>,
}

impl MasterBus {
    /// What the sounds are connected to: the master gain, made (and connected to the speakers)
    /// the first time, at the level the mute asks.
    pub fn output(&self, context: &AudioContext) -> Result<AudioNode, JsValue> {
        if let Some(gain) = self.gain.borrow().as_ref() {
            return Ok(gain.clone().into());
        }
        let gain = context.create_gain()?;
        gain.gain().set_value(level(self.muted.get()));
        gain.connect_with_audio_node(&context.destination())?;
        let output: AudioNode = gain.clone().into();
        *self.gain.borrow_mut() = Some(gain);
        Ok(output)
    }

    /// Silences everything (`true`) or restores it (`false`).
    pub fn set_muted(&self, context: Option<&AudioContext>, muted: bool) {
        self.muted.set(muted);
        if let (Some(context), Some(gain)) = (context, self.gain.borrow().as_ref()) {
            let _ =
                gain.gain()
                    .set_target_at_time(level(muted), context.current_time(), RAMP / 4.0);
        }
    }

    /// Whether the sound is silenced.
    pub fn is_muted(&self) -> bool {
        self.muted.get()
    }
}

/// The master gain for a muted or an open output.
const fn level(muted: bool) -> f32 {
    if muted { 0.0 } else { 1.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_muted_output_is_silent_and_an_open_one_is_at_full_level() {
        assert_eq!(level(true), 0.0);
        assert_eq!(level(false), 1.0);
    }

    #[test]
    fn the_mute_is_remembered_before_any_sound_made_the_node() {
        let bus = MasterBus::default();
        assert!(!bus.is_muted());
        bus.set_muted(None, true);
        assert!(bus.is_muted());
        bus.set_muted(None, false);
        assert!(!bus.is_muted());
    }
}
