//! Sound effects played straight on a mixer, without a player: no queue to start up and no
//! silence ahead of the sound.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use rodio::mixer::Mixer;
use rodio::{ChannelCount, SampleRate, Source};

use super::Effect;

/// Whether a sound effect playing straight on the mixer is still going, and
/// the request to cut it short.
#[derive(Default)]
struct SoundState {
    stopped: AtomicBool,
    finished: AtomicBool,
}

/// A handle on a sound effect played by [`play_direct`]: all a
/// sink offered the effects, at the price of one shared allocation.
#[derive(Clone)]
pub struct DirectSound(Arc<SoundState>);

impl Effect for DirectSound {
    fn is_playing(&self) -> bool {
        !self.0.finished.load(Ordering::Relaxed)
    }

    /// Ends the sound at its next sample.
    fn stop(&self) {
        self.0.stopped.store(true, Ordering::Relaxed);
    }

    /// A sound on the mixer has no pause: the front end that plays this way never suspends its
    /// sound.
    fn set_paused(&self, _paused: bool) {}
}

/// A source that ends when its [`DirectSound`] stops it, and reports when
/// it is over (by its end, a stop, or the mixer dropping it).
struct Tracked<S> {
    inner: S,
    state: Arc<SoundState>,
}

impl<S: Source> Iterator for Tracked<S> {
    type Item = f32;

    #[inline]
    fn next(&mut self) -> Option<f32> {
        if self.state.stopped.load(Ordering::Relaxed) {
            return None;
        }
        self.inner.next()
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.inner.size_hint()
    }
}

impl<S: Source> Source for Tracked<S> {
    fn current_span_len(&self) -> Option<usize> {
        self.inner.current_span_len()
    }

    fn channels(&self) -> ChannelCount {
        self.inner.channels()
    }

    fn sample_rate(&self) -> SampleRate {
        self.inner.sample_rate()
    }

    fn total_duration(&self) -> Option<std::time::Duration> {
        self.inner.total_duration()
    }
}

impl<S> Drop for Tracked<S> {
    fn drop(&mut self) {
        self.state.finished.store(true, Ordering::Relaxed);
    }
}

/// `source` playing on `mixer`, joined with the format it has from its first
/// sample: no sink, so no queue to start up, no silence ahead of the sound
/// and nothing to build but one shared flag pair.
pub fn play_direct<S>(mixer: &Mixer, source: S) -> DirectSound
where
    S: Source + Send + 'static,
{
    let state = Arc::new(SoundState::default());
    mixer.add(Tracked {
        inner: source,
        state: Arc::clone(&state),
    });
    DirectSound(state)
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;
    use wolf_host::native_audio::{DecodedSound, PcmSource, channel_count, sample_rate};

    use super::*;

    fn mixer(channels: u16, rate: u32) -> (Mixer, rodio::mixer::MixerSource) {
        rodio::mixer::mixer(channel_count(channels), sample_rate(rate))
    }

    fn stereo(samples: &[f32]) -> DecodedSound {
        DecodedSound {
            channels: 2,
            sample_rate: 44_100,
            samples: Arc::from(samples),
        }
    }

    #[test]
    fn a_direct_sound_plays_from_its_first_sample_and_reports_its_end() {
        let (controller, mut stream) = mixer(2, 44_100);
        let sound = stereo(&[0.5, -0.5, 0.25, -0.25]);
        let handle = play_direct(&controller, PcmSource::new(&sound));
        assert!(handle.is_playing());
        // No leading silence, and the stereo kept.
        let played: Vec<f32> = stream.by_ref().take(4).collect();
        assert_eq!(played, [0.5, -0.5, 0.25, -0.25]);
        // The mixer drops the sound once it has run out.
        assert_eq!(stream.next(), None);
        assert!(!handle.is_playing());
    }

    #[test]
    fn direct_sounds_mix_and_stop_on_request() {
        let (controller, mut stream) = mixer(2, 44_100);
        let long = stereo(&[0.25; 400]);
        let first = play_direct(&controller, PcmSource::new(&long));
        let second = play_direct(&controller, PcmSource::new(&long));
        let mixed: Vec<f32> = stream.by_ref().take(4).collect();
        assert_eq!(mixed, [0.5; 4]);
        first.stop();
        // The stopped sound leaves at its next sample; the other goes on.
        let rest: Vec<f32> = stream.by_ref().take(4).collect();
        assert_eq!(rest, [0.25; 4]);
        assert!(!first.is_playing());
        assert!(second.is_playing());
        second.stop();
        assert_eq!(stream.next(), None);
        assert!(!second.is_playing());
    }
}
