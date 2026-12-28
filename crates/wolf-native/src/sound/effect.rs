//! What a front end's output stream does for the player.

use rodio::{Player, Source};
use wolf_host::native_audio::output::Output;

/// A sound effect on its way: the handle a stop, a replay or a pause reaches it by.
pub trait Effect {
    /// Whether it has not ended yet.
    fn is_playing(&self) -> bool;

    /// Ends it.
    fn stop(&self);

    /// Holds it where it is, or lets it go on. Only a front end that suspends its sound needs it.
    fn set_paused(&self, paused: bool);
}

impl Effect for Player {
    fn is_playing(&self) -> bool {
        !self.empty()
    }

    fn stop(&self) {
        Player::stop(self);
    }

    fn set_paused(&self, paused: bool) {
        if paused {
            self.pause();
        } else {
            self.play();
        }
    }
}

/// The output stream of a front end: how a source reaches the device.
pub trait SoundOutput {
    /// What plays a sound effect.
    type Effect: Effect;

    /// A new player playing `source`: music, background sounds and video tracks.
    fn player<S>(&self, source: S) -> Player
    where
        S: Source + Send + 'static;

    /// `source` playing as a sound effect.
    fn effect<S>(&self, source: S) -> Self::Effect
    where
        S: Source + Send + 'static;

    /// The rate MIDI music is synthesized at so that the mixer does not resample it, where the
    /// stream's rate is known.
    fn midi_rate(&self) -> Option<u32>;
}

/// The shared output ([`wolf_host::native_audio::output`]): every sound, effects included, plays
/// in a player of its own, so each of them can be paused.
impl SoundOutput for Output {
    type Effect = Player;

    fn player<S>(&self, source: S) -> Player
    where
        S: Source + Send + 'static,
    {
        // The source is queued before the mixer can poll the sink: see `Mixing::sink_with`.
        self.mixing.sink_with(source)
    }

    fn effect<S>(&self, source: S) -> Player
    where
        S: Source + Send + 'static,
    {
        self.mixing.sink_with(source)
    }

    fn midi_rate(&self) -> Option<u32> {
        self.mixer_rate()
    }
}
