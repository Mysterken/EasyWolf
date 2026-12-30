//! The sound player of the native front ends: sound effects, looping music and background sounds,
//! and the sound of video pictures, mixed by `rodio`. Fades come from [`wolf_core::AudioMixer`] as
//! sink volumes.
//!
//! [`SoundPlayer`] plays a game's [`SoundFiles`](wolf_host::native_audio::SoundFiles) on a
//! [`SoundOutput`], the one thing each front end keeps to itself. [`forward_audio_engine!`] makes a
//! front end's engine type an [`AudioEngine`](wolf_core::AudioEngine) over it.
//!
//! [`forward_audio_engine!`]: crate::forward_audio_engine

mod direct;
mod effect;
mod journal;
mod player;
mod voices;

pub use direct::{DirectSound, play_direct};
pub use effect::{Effect, SoundOutput};
pub use player::{GameSounds, SoundPlayer};
pub use voices::Voices;
