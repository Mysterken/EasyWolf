//! Android audio through `rodio`: sound effects and looping
//! background music and sounds (Ogg, or MIDI through a SoundFont) read
//! through the game's [`GameFiles`], so APK assets and a sideloaded `Data`
//! folder play alike. Fades come from [`wolf_core::AudioMixer`] as sink
//! volumes. The sinks play into [`crate::out_stream`]'s output: a low-latency `AAudio` stream on
//! Android, `rodio`'s default stream where that does not open.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rodio::source::ChannelVolume;
use rodio::{Player, Source};
use wolf_core::{AudioEngine, BgmTrack, SoundEffect, VideoAudio, VideoAudioState};
use wolf_host::GameFiles;
use wolf_host::files::{data_path, join};
use wolf_host::native_audio::{SoundFiles, SoundLibrary, UiVoice, VideoVoices};
use wolf_host::settings::PlayerSettings;
use wolf_host::ui_feedback::{DEFAULT_RATE, UiCue, cue_gain};

pub use wolf_host::native_audio::{
    BGM_CACHE_LIMIT, BgmSource, DecodedSound, PcmSource, SOUND_CACHE_LIMIT, TaggedLoop, is_midi,
    pan_gains,
};

use crate::midi::{SoundFontSource, soundfont_loader};
use crate::out_stream;

/// A sound effect that may still be playing.
struct ActiveSound {
    channel: i32,
    /// The file as asked for.
    file: String,
    sink: Player,
}

/// The sinks playing now.
#[derive(Default)]
struct Playing {
    bgm: RefCell<Option<Player>>,
    /// One looping sink per BGS channel.
    bgs: RefCell<HashMap<i32, Player>>,
    /// Sound effects still playing, so a stop can reach them.
    sounds: RefCell<Vec<ActiveSound>>,
    /// The sound of each video picture on screen.
    videos: VideoVoices,
}

impl Playing {
    /// Pauses every sink, or lets them go on from where they stopped.
    fn set_paused(&self, paused: bool) {
        let set = |sink: &Player| if paused { sink.pause() } else { sink.play() };
        self.bgm.borrow().iter().for_each(set);
        self.bgs.borrow().values().for_each(set);
        self.sounds
            .borrow()
            .iter()
            .for_each(|sound| set(&sound.sink));
        // A video the game has paused stays paused when the app comes back.
        self.videos.set_suspended(paused);
    }

    /// Stops every sink on every channel and forgets them.
    fn stop_all(&self) {
        if let Some(sink) = self.bgm.borrow_mut().take() {
            sink.stop();
        }
        for (_, sink) in self.bgs.borrow_mut().drain() {
            sink.stop();
        }
        for sound in self.sounds.borrow_mut().drain(..) {
            sound.sink.stop();
        }
        self.videos.stop_all();
    }
}

/// An open output device.
struct Output {
    /// Dropping the stream stops all audio, so it lives as long as the host.
    stream: out_stream::Output,
    playing: Rc<Playing>,
}

/// Pauses and resumes an [`AndroidAudio`] that the host owns: the activity
/// going to the background must not keep the speaker busy.
#[derive(Clone, Default)]
pub struct AudioControl {
    playing: Option<Rc<Playing>>,
    /// The output stream's figures and the way to ask for a new one.
    link: Option<out_stream::StreamLink>,
}

impl AudioControl {
    /// Pauses the output stream; does nothing without one.
    pub fn pause(&self) {
        if let Some(playing) = &self.playing {
            playing.set_paused(true);
        }
    }

    /// Plays on, and asks for a new output stream at once if the old one was lost while the app
    /// was away (earbuds put in or taken out): the supervisor would otherwise wait out its delay.
    pub fn resume(&self) {
        if let Some(playing) = &self.playing {
            playing.set_paused(false);
        }
        if let Some(link) = &self.link {
            link.wake();
        }
    }

    /// What the output stream reports of its timing and health, for the developer HUD; `None`
    /// for the default stream and for a run without a device.
    pub fn telemetry(&self) -> Option<wolf_render::AudioTelemetry> {
        self.link.as_ref().map(out_stream::StreamLink::telemetry)
    }
}

impl wolf_host::library::AudioHandle for AudioControl {
    fn pause(&self) {
        AudioControl::pause(self);
    }

    fn resume(&self) {
        AudioControl::resume(self);
    }

    fn telemetry(&self) -> Option<wolf_render::AudioTelemetry> {
        AudioControl::telemetry(self)
    }
}

/// How long the UI output stays open once the last cue has played: a library or a modal that is
/// left alone does not keep a stream (and the speaker) busy, and the next cue opens it again.
pub const UI_OUTPUT_IDLE: Duration = Duration::from_secs(30);

/// How long after a failed opening the UI output is not tried again.
const UI_OUTPUT_RETRY: Duration = Duration::from_secs(10);

/// Where the UI sounds ([`UiCue`]) of the library and the settings modal play.
///
/// The library has no game, so no [`AndroidAudio`] and no stream, and a game's stream is its own
/// (the host owns it behind a handle that only pauses it). The UI plays on a stream of its own,
/// opened by the first cue that can be heard and closed again after [`UI_OUTPUT_IDLE`]. Nothing is
/// opened for a muted player, for a frame with no cue, or in a test.
pub struct UiAudio {
    place: UiPlace,
    open: Option<UiOpen>,
    /// When a failed opening may be tried again.
    retry_at: Option<Instant>,
}

/// Where a [`UiAudio`] gets its voice from.
enum UiPlace {
    /// Nowhere: no sound.
    Silent,
    /// The device's output stream, opened on demand.
    Device,
    /// A voice made by the caller, kept for good (a test's mixer).
    Fixed,
}

/// An open UI output.
struct UiOpen {
    voice: UiVoice,
    /// Dropping the stream stops its sound, so it lives as long as the voice is used.
    _stream: Option<out_stream::Output>,
    /// When the last cue was played.
    last: Instant,
}

impl UiAudio {
    /// No sound: what the app has until the front end gives it the device.
    pub const fn silent() -> Self {
        Self {
            place: UiPlace::Silent,
            open: None,
            retry_at: None,
        }
    }

    /// The UI sounds on the device's output, opened by the first cue that can be heard.
    pub const fn on_device() -> Self {
        Self {
            place: UiPlace::Device,
            open: None,
            retry_at: None,
        }
    }

    /// The UI sounds on `voice`, which stays open.
    pub fn with_voice(voice: UiVoice, now: Instant) -> Self {
        Self {
            place: UiPlace::Fixed,
            open: Some(UiOpen {
                voice,
                _stream: None,
                last: now,
            }),
            retry_at: None,
        }
    }

    /// Plays the strongest of `cues` ([`UiVoice::play_frame`]) under the player's volume sliders
    /// (`settings`) at `now`, opening the output if it is not. The cue played, if any: none for a
    /// muted player, for no cue, or without an output.
    pub fn play(
        &mut self,
        cues: &[UiCue],
        settings: &PlayerSettings,
        now: Instant,
    ) -> Option<UiCue> {
        if cues.is_empty() || cue_gain(settings).is_none() {
            return None;
        }
        let open = self.opened(now)?;
        open.last = now;
        open.voice.play_frame(cues, settings)
    }

    /// Closes the output of the device when no cue has played on it for [`UI_OUTPUT_IDLE`].
    pub fn close_if_idle(&mut self, now: Instant) {
        if matches!(self.place, UiPlace::Device)
            && self
                .open
                .as_ref()
                .is_some_and(|open| now.saturating_duration_since(open.last) >= UI_OUTPUT_IDLE)
        {
            self.open = None;
        }
    }

    /// Closes the output of the device now (the app went to the background). The next cue opens
    /// it again.
    pub fn close(&mut self) {
        if matches!(self.place, UiPlace::Device) {
            self.open = None;
        }
    }

    /// Whether an output of the device is open.
    pub fn is_open(&self) -> bool {
        matches!(self.place, UiPlace::Device) && self.open.is_some()
    }

    /// The open output, opened now if the device is the place and no output is.
    fn opened(&mut self, now: Instant) -> Option<&mut UiOpen> {
        if self.open.is_none()
            && matches!(self.place, UiPlace::Device)
            && self.retry_at.is_none_or(|at| now >= at)
        {
            match out_stream::open() {
                Ok(stream) => {
                    let rate = stream.mixer_rate().unwrap_or(DEFAULT_RATE);
                    self.open = Some(UiOpen {
                        voice: UiVoice::new(stream.mixing.clone(), rate),
                        _stream: Some(stream),
                        last: now,
                    });
                    self.retry_at = None;
                }
                Err(error) => {
                    log::debug!("no audio output for the UI sounds ({error})");
                    self.retry_at = Some(now + UI_OUTPUT_RETRY);
                }
            }
        }
        self.open.as_mut()
    }
}

/// Plays audio on the default output device, or nothing when there is none
/// (headless runs, no permission): every call is then a no-op.
pub struct AndroidAudio {
    library: SoundLibrary<AndroidFiles>,
    output: Option<Output>,
    /// Where MIDI music's SoundFont comes from; `None` skips it.
    soundfont: Option<SoundFontSource>,
}

/// The game's files, as the sound library reads them: a sound named by the game is `Data/<name>`,
/// else its file name in the `fallback` folder.
struct AndroidFiles {
    files: Option<Arc<dyn GameFiles>>,
}

impl SoundFiles for AndroidFiles {
    fn candidates(&self, relative: &str, fallback: &str) -> Vec<String> {
        candidates(relative, fallback).into()
    }

    fn read(&self, key: &str) -> Result<Vec<u8>, String> {
        self.files
            .as_ref()
            .and_then(|files| files.read(key))
            .ok_or_else(|| "file not found".to_owned())
    }
}

impl AndroidAudio {
    /// Opens the default output device; without one, logs a warning and
    /// stays silent. `files` are the game's files (`None`: the synthetic
    /// game, which has no audio). MIDI music uses `soundfont`
    /// ([`crate::midi::SoundFontPlan::find`] finds it), loaded when the first
    /// MIDI track plays.
    pub fn new(files: Option<Arc<dyn GameFiles>>, soundfont: Option<SoundFontSource>) -> Self {
        let output = match out_stream::open() {
            Ok(stream) => {
                log::info!("audio output: {:?}", stream.opened);
                Some(Output {
                    stream,
                    playing: Rc::default(),
                })
            }
            Err(error) => {
                log::warn!("no audio output ({error}); running silent");
                None
            }
        };
        let mut audio = Self::silent(files).with_soundfont(soundfont);
        // MIDI is synthesized at the stream's native rate (48 kHz on most phones), so neither the
        // mixer nor AudioFlinger resamples it.
        if let Some(rate) = output
            .as_ref()
            .and_then(|output| output.stream.mixer_rate())
        {
            audio.library.set_midi_rate(rate);
        }
        audio.output = output;
        audio
    }

    /// Resolves and decodes files but never opens a device; MIDI is skipped
    /// until [`AndroidAudio::with_soundfont`] names a SoundFont.
    pub fn silent(files: Option<Arc<dyn GameFiles>>) -> Self {
        Self {
            library: SoundLibrary::new(AndroidFiles { files }),
            output: None,
            soundfont: None,
        }
    }

    /// Synthesizes MIDI with the SoundFont at `source` (read on first use).
    pub fn with_soundfont(mut self, source: Option<SoundFontSource>) -> Self {
        self.library
            .set_soundfont(source.as_ref().map(soundfont_loader));
        self.soundfont = source;
        self
    }

    /// Returns whether an output stream is open.
    pub fn has_output(&self) -> bool {
        self.output.is_some()
    }

    /// The handle that pauses and resumes this engine's sinks, usable after
    /// the engine moved into the host.
    pub fn control(&self) -> AudioControl {
        AudioControl {
            playing: self
                .output
                .as_ref()
                .map(|output| Rc::clone(&output.playing)),
            link: self.output.as_ref().and_then(|output| output.stream.link()),
        }
    }

    /// What the output stream reports of its timing and health, for the developer HUD.
    pub fn telemetry(&self) -> Option<wolf_render::AudioTelemetry> {
        self.output
            .as_ref()
            .and_then(|output| output.stream.telemetry())
    }

    /// The SoundFont MIDI music uses, if any.
    pub fn soundfont_source(&self) -> Option<&SoundFontSource> {
        self.soundfont.as_ref()
    }

    /// The sound effect at `relative` decoded to PCM, or `None` (reported
    /// once) when it is missing or not a format `rodio` decodes (MIDI
    /// included). Decoded on first use only.
    pub fn decode(&self, relative: &str, fallback: &str) -> Option<DecodedSound> {
        self.library.decode(relative, fallback)
    }

    /// `bgm` as a looping source with its volume and pitch, or `None`
    /// (reported once) when it cannot play. MIDI without a SoundFont gives
    /// one warning for all tracks.
    pub fn bgm_source(&self, bgm: &BgmTrack) -> Option<BgmSource> {
        self.library.bgm_source(bgm)
    }

    /// A sink playing `bgm` looped on `output`, or `None` (reported).
    fn music_sink(&self, output: &Output, bgm: &BgmTrack) -> Option<Player> {
        let source = self.library.bgm_source(bgm)?;
        // The source is queued before the mixer can poll the sink: see `Mixing::sink_with`.
        Some(output.stream.mixing.sink_with(source))
    }
}

/// Dropping the engine silences it: the sinks stop at once instead of lingering in the mixer for
/// as long as anything still holds the output stream.
impl Drop for AndroidAudio {
    fn drop(&mut self) {
        if let Some(output) = &self.output {
            output.playing.stop_all();
            output.playing.set_paused(true);
        }
    }
}

impl AudioEngine for AndroidAudio {
    fn active_sounds(&self) -> usize {
        self.output.as_ref().map_or(0, |output| {
            output
                .playing
                .sounds
                .borrow()
                .iter()
                .filter(|sound| !sound.sink.empty())
                .count()
        })
    }

    fn play_sound(&self, sound: &SoundEffect) {
        let Some(output) = &self.output else {
            return;
        };
        let Some(decoded) = self.decode(&sound.file, "SE") else {
            return;
        };
        let (left, right) = pan_gains(sound.pan);
        let source = PcmSource::new(&decoded)
            .amplify(sound.volume)
            .speed(sound.pitch);
        let panned = ChannelVolume::new(source, vec![left, right]);
        let mut sounds = output.playing.sounds.borrow_mut();
        // Channel 0 has one handle per file, so a replay restarts it; other
        // channels play a copy each, which overlaps.
        sounds.retain(|active| {
            let restarted = sound.channel == 0
                && active.channel == 0
                && active.file.eq_ignore_ascii_case(&sound.file);
            if restarted {
                active.sink.stop();
            }
            !restarted && !active.sink.empty()
        });
        sounds.push(ActiveSound {
            channel: sound.channel,
            file: sound.file.clone(),
            sink: output.stream.mixing.sink_with(panned),
        });
    }

    fn play_bgm(&self, bgm: &BgmTrack) {
        let Some(output) = &self.output else {
            return;
        };
        self.stop_bgm();
        *output.playing.bgm.borrow_mut() = self.music_sink(output, bgm);
    }

    fn set_bgm_level(&self, level: f32) {
        if let Some(output) = &self.output
            && let Some(sink) = output.playing.bgm.borrow().as_ref()
        {
            sink.set_volume(level);
        }
    }

    fn play_bgs(&self, channel: i32, bgs: &BgmTrack) {
        let Some(output) = &self.output else {
            return;
        };
        self.stop_bgs(channel);
        if let Some(sink) = self.music_sink(output, bgs) {
            output.playing.bgs.borrow_mut().insert(channel, sink);
        }
    }

    fn set_bgs_level(&self, channel: i32, level: f32) {
        if let Some(output) = &self.output
            && let Some(sink) = output.playing.bgs.borrow().get(&channel)
        {
            sink.set_volume(level);
        }
    }

    fn stop_bgs(&self, channel: i32) {
        if let Some(output) = &self.output
            && let Some(sink) = output.playing.bgs.borrow_mut().remove(&channel)
        {
            sink.stop();
        }
    }

    fn stop_sounds(&self, channel: Option<i32>) {
        if let Some(output) = &self.output {
            output.playing.sounds.borrow_mut().retain(|sound| {
                let stop = channel.is_none_or(|channel| channel == sound.channel);
                if stop {
                    sound.sink.stop();
                }
                !stop && !sound.sink.empty()
            });
        }
    }

    fn stop_bgm(&self) {
        if let Some(output) = &self.output
            && let Some(sink) = output.playing.bgm.borrow_mut().take()
        {
            sink.stop();
        }
    }

    fn play_video_audio(&self, video: &VideoAudio) {
        if let Some(output) = &self.output {
            output
                .playing
                .videos
                .play(video, |source| output.stream.mixing.sink_with(source));
        }
    }

    fn set_video_audio_state(&self, file: &str, state: VideoAudioState) {
        if let Some(output) = &self.output {
            output.playing.videos.set_state(file, state);
        }
    }

    fn seek_video_audio(&self, file: &str, ms: u32) {
        if let Some(output) = &self.output {
            output
                .playing
                .videos
                .seek(file, ms, |source| output.stream.mixing.sink_with(source));
        }
    }

    fn stop_video_audio(&self, file: &str) {
        if let Some(output) = &self.output {
            output.playing.videos.stop(file);
        }
    }
}

/// The paths a sound file may have: `Data/<relative>` (WOLF `\\` separators
/// allowed), else its file name inside `Data/<fallback>/`.
fn candidates(relative: &str, fallback: &str) -> [String; 2] {
    let normalized = data_path(relative);
    let file_name = normalized.rsplit('/').next().unwrap_or_default();
    let in_fallback = join(fallback, file_name);
    [normalized, in_fallback]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::Arc;

    use crate::files::DirFiles;
    use pretty_assertions::assert_eq;
    use wolf_host::MemoryFiles;
    use wolf_host::native_audio::{NO_SOUNDFONT, SoundBytes};

    fn sample_data() -> Option<PathBuf> {
        crate::fixtures::path("sample_en/Data")
    }

    fn sample_files() -> Option<Arc<dyn GameFiles>> {
        Some(Arc::new(DirFiles::new(&sample_data()?)))
    }

    fn sound(file: &str) -> SoundEffect {
        SoundEffect::from_percents(file.to_owned(), 100, 100, 0.0)
    }

    fn track(file: &str) -> BgmTrack {
        BgmTrack::from_percents(file.to_owned(), 100, 100)
    }

    fn memory(files: &[(&str, &[u8])]) -> Arc<dyn GameFiles> {
        let mut memory = MemoryFiles::new();
        for (path, bytes) in files {
            memory.insert(path, bytes.to_vec());
        }
        Arc::new(memory)
    }

    #[test]
    fn pans_by_fading_the_far_side() {
        assert_eq!(pan_gains(0.0), (1.0, 1.0));
        assert_eq!(pan_gains(-1.0), (1.0, 0.0));
        assert_eq!(pan_gains(0.5), (0.5, 1.0));
        assert_eq!(pan_gains(7.0), (0.0, 1.0));
    }

    #[test]
    fn no_files_and_no_device_is_silent_and_never_panics() {
        let audio = AndroidAudio::silent(None);
        assert!(!audio.has_output());
        audio.play_sound(&sound("SE/Nope.ogg"));
        audio.play_bgm(&track("BGM/Nope.ogg"));
        audio.set_bgm_level(0.5);
        audio.play_bgs(1, &track("BGS/Nope.ogg"));
        audio.set_bgs_level(1, 0.5);
        audio.stop_bgs(1);
        audio.stop_sounds(None);
        audio.stop_bgm();
        audio.control().pause();
        audio.control().resume();
        assert!(audio.decode("SE/Nope.ogg", "SE").is_none());
    }

    #[test]
    fn dropping_the_engine_stops_every_sink_and_empties_the_mixer_state() {
        let playing = Rc::new(Playing::default());
        let mut audio = AndroidAudio::silent(None);
        let Ok(stream) = out_stream::open() else {
            // Test runners have no sound card; the silent engine's drop is a no-op.
            drop(audio);
            return;
        };
        audio.output = Some(Output {
            stream,
            playing: Rc::clone(&playing),
        });
        drop(audio);
        assert!(playing.bgm.borrow().is_none());
        assert!(playing.bgs.borrow().is_empty());
        assert!(playing.sounds.borrow().is_empty());
    }

    #[test]
    fn dropping_a_silent_engine_is_harmless() {
        let audio = AndroidAudio::silent(None);
        let control = audio.control();
        drop(audio);
        control.pause();
        control.resume();
    }

    #[test]
    fn a_device_that_cannot_open_leaves_a_silent_engine() {
        // Test runners have no sound card; with one, the engine has output.
        let audio = AndroidAudio::new(None, None);
        audio.play_sound(&sound("SE/Nope.ogg"));
        audio.stop_bgm();
    }

    #[test]
    fn unplayable_files_are_reported_once() {
        let files = memory(&[("SE/bad.ogg", b"not vorbis"), ("BGM/Town.mid", b"MThd")]);
        let audio = AndroidAudio::silent(Some(files));
        for _ in 0..2 {
            assert!(audio.decode("SE/missing.ogg", "SE").is_none());
            assert!(audio.decode("SE/bad.ogg", "SE").is_none());
        }
        assert!(audio.decode("BGM/Town.mid", "BGM").is_none());
        let mut reported: Vec<String> = audio.library.reported();
        reported.sort();
        assert_eq!(reported, ["BGM/Town.mid", "SE/bad.ogg", "SE/missing.ogg"]);
    }

    #[test]
    fn midi_without_a_soundfont_warns_once_for_all_tracks() {
        let files = memory(&[(
            "BGM/A.mid",
            &wolf_host::native_audio::test_support::one_note_midi(),
        )]);
        let audio = AndroidAudio::silent(Some(files));
        assert_eq!(audio.soundfont_source(), None);
        assert!(audio.bgm_source(&track("BGM/A.mid")).is_none());
        assert!(audio.bgm_source(&track("BGM/B.mid")).is_none());
        audio.play_bgm(&track("BGM/A.mid"));
        assert_eq!(audio.library.reported(), [NO_SOUNDFONT]);
        // Ogg is unaffected: a missing file is its own warning.
        assert!(audio.bgm_source(&track("BGM/C.ogg")).is_none());
        assert_eq!(audio.library.reported().len(), 2);
    }

    #[test]
    fn midi_with_a_soundfont_becomes_a_stereo_source() {
        let files = memory(&[
            (
                "BGM/A.mid",
                &wolf_host::native_audio::test_support::one_note_midi(),
            ),
            ("BGM/Bad.mid", b"MThd"),
        ]);
        // The SoundFont is read in the background; a missing one only ends
        // the source once the load fails.
        let missing = SoundFontSource::File(PathBuf::from("/nonexistent/easywolf.sf2"));
        let audio = AndroidAudio::silent(Some(files)).with_soundfont(Some(missing.clone()));
        assert_eq!(audio.soundfont_source(), Some(&missing));
        let source = audio.bgm_source(&track("A.mid")).expect("MIDI source");
        assert_eq!(
            (source.channels().get(), source.sample_rate().get()),
            (2, 44_100)
        );
        // Bad SMF data is reported, checked through the parser: once the
        // missing SoundFont has failed to load, MIDI tracks skip parsing.
        assert!(audio.library.parse_midi("BGM/Bad.mid").is_none());
        assert!(audio.library.reported().iter().any(|r| r == "BGM/Bad.mid"));
    }

    #[test]
    fn files_resolve_relative_to_data_or_their_folder() {
        let files = memory(&[("SE/Get.ogg", b"a"), ("BGM/Town.mid", b"b")]);
        let audio = AndroidAudio::silent(Some(files));
        assert_eq!(
            audio.library.bytes("SE/Get.ogg", "SE").as_deref(),
            Some(&b"a"[..])
        );
        assert_eq!(
            audio.library.bytes(r"SE\Get.ogg", "SE").as_deref(),
            Some(&b"a"[..])
        );
        assert_eq!(
            audio.library.bytes("Get.ogg", "SE").as_deref(),
            Some(&b"a"[..])
        );
        assert_eq!(
            audio.library.bytes("Town.mid", "BGM").as_deref(),
            Some(&b"b"[..])
        );
        assert_eq!(audio.library.bytes("SE/Nope.ogg", "SE"), None);
    }

    #[test]
    fn bgm_cache_respects_four_track_limit() {
        // Four tracks of music, where sixty-four sounds are kept: music is megabytes a file.
        assert_eq!(BGM_CACHE_LIMIT, 4);
        assert_eq!(SOUND_CACHE_LIMIT, 64);
        let mut memory_files = MemoryFiles::new();
        for n in 0..=SOUND_CACHE_LIMIT {
            memory_files.insert(&format!("SE/{n}.ogg"), vec![0]);
            memory_files.insert(&format!("BGM/{n}.ogg"), vec![0]);
        }
        let audio = AndroidAudio::silent(Some(Arc::new(memory_files)));
        for n in 0..BGM_CACHE_LIMIT {
            audio.library.bytes(&format!("BGM/{n}.ogg"), "BGM").unwrap();
        }
        assert_eq!(audio.library.cached_music(), 4);
        audio.library.bytes("BGM/4.ogg", "BGM").unwrap();
        assert_eq!(audio.library.cached_music(), 1, "the fifth track made room");
        // Sound effects keep their own, larger, bound: a music track does not count in it.
        for n in 0..SOUND_CACHE_LIMIT {
            audio.decode(&format!("SE/{n}.ogg"), "SE");
        }
        assert_eq!(audio.library.cached_music(), 1);
    }

    #[test]
    fn music_files_are_read_once_and_their_cache_is_bounded() {
        let mut memory_files = MemoryFiles::new();
        for n in 0..=BGM_CACHE_LIMIT {
            memory_files.insert(&format!("BGM/{n}.ogg"), vec![0]);
        }
        let audio = AndroidAudio::silent(Some(Arc::new(memory_files)));
        let first = audio.library.bytes("BGM/0.ogg", "BGM").unwrap();
        assert!(Arc::ptr_eq(
            &first,
            &audio.library.bytes("BGM/0.ogg", "BGM").unwrap()
        ));
        for n in 1..BGM_CACHE_LIMIT {
            audio.library.bytes(&format!("BGM/{n}.ogg"), "BGM").unwrap();
        }
        assert_eq!(audio.library.cached_music(), BGM_CACHE_LIMIT);
        // One more than the limit empties the cache before inserting.
        audio
            .library
            .bytes(&format!("BGM/{BGM_CACHE_LIMIT}.ogg"), "BGM")
            .unwrap();
        assert_eq!(audio.library.cached_music(), 1);
    }

    /// A 16-bit PCM WAV file of `samples` (interleaved).
    fn wav(channels: u16, sample_rate: u32, samples: &[i16]) -> Vec<u8> {
        let data_len = u32::try_from(samples.len() * 2).unwrap();
        let mut bytes = Vec::new();
        bytes.extend(b"RIFF");
        bytes.extend((36 + data_len).to_le_bytes());
        bytes.extend(b"WAVEfmt ");
        bytes.extend(16_u32.to_le_bytes());
        bytes.extend(1_u16.to_le_bytes());
        bytes.extend(channels.to_le_bytes());
        bytes.extend(sample_rate.to_le_bytes());
        bytes.extend((sample_rate * u32::from(channels) * 2).to_le_bytes());
        bytes.extend((channels * 2).to_le_bytes());
        bytes.extend(16_u16.to_le_bytes());
        bytes.extend(b"data");
        bytes.extend(data_len.to_le_bytes());
        bytes.extend(samples.iter().flat_map(|sample| sample.to_le_bytes()));
        bytes
    }

    /// Counts the reads that reach the wrapped files.
    #[derive(Debug)]
    struct CountingFiles {
        files: MemoryFiles,
        reads: std::sync::atomic::AtomicUsize,
    }

    impl GameFiles for CountingFiles {
        fn read(&self, path: &str) -> Option<Vec<u8>> {
            self.reads
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.files.read(path)
        }

        fn list(&self, dir: &str) -> Vec<String> {
            self.files.list(dir)
        }
    }

    #[test]
    fn pcm_source_streams_the_shared_samples_in_their_format() {
        let sound = DecodedSound {
            channels: 2,
            sample_rate: 22_050,
            samples: Arc::from(vec![0.5, -0.5, 0.25, -0.25]),
        };
        let source = PcmSource::new(&sound);
        assert_eq!(
            (source.channels().get(), source.sample_rate().get()),
            (2, 22_050)
        );
        assert_eq!(
            source.total_duration(),
            Some(std::time::Duration::from_secs_f64(2.0 / 22_050.0))
        );
        assert_eq!(Arc::strong_count(&sound.samples), 2, "shares the buffer");
        assert_eq!(source.collect::<Vec<_>>(), [0.5, -0.5, 0.25, -0.25]);
        assert_eq!(Arc::strong_count(&sound.samples), 1);
    }

    #[test]
    fn sounds_decode_once_and_keep_their_format() {
        let mut files = MemoryFiles::new();
        files.insert("SE/Beep.wav", wav(2, 22_050, &[0, 16_384, -16_384, 32_767]));
        let files = Arc::new(CountingFiles {
            files,
            reads: std::sync::atomic::AtomicUsize::new(0),
        });
        let audio = AndroidAudio::silent(Some(files.clone()));

        let first = audio.decode("SE/Beep.wav", "SE").expect("decodes");
        assert_eq!((first.channels, first.sample_rate), (2, 22_050));
        assert_eq!(first.samples.len(), 4);
        assert!((first.samples[1] - 0.5).abs() < 1e-3);

        let reads = files.reads.load(std::sync::atomic::Ordering::Relaxed);
        assert!(reads > 0);
        let second = audio.decode("SE/Beep.wav", "SE").expect("cache hit");
        assert_eq!(
            files.reads.load(std::sync::atomic::Ordering::Relaxed),
            reads,
            "a hit reads nothing"
        );
        assert!(Arc::ptr_eq(&first.samples, &second.samples));
        // Found by file name in the fallback folder, it is the same entry.
        let third = audio.decode("Beep.wav", "SE").expect("cache hit");
        assert!(Arc::ptr_eq(&first.samples, &third.samples));
        assert_eq!(audio.library.cached_sounds(), 1);
    }

    #[test]
    fn the_decoded_sound_cache_is_bounded() {
        let mut files = MemoryFiles::new();
        for n in 0..=SOUND_CACHE_LIMIT {
            files.insert(&format!("SE/{n}.wav"), wav(1, 8_000, &[0, 1]));
        }
        let audio = AndroidAudio::silent(Some(Arc::new(files)));
        for n in 0..SOUND_CACHE_LIMIT {
            audio.decode(&format!("SE/{n}.wav"), "SE").unwrap();
        }
        assert_eq!(audio.library.cached_sounds(), SOUND_CACHE_LIMIT);
        // One more than the limit empties the cache before inserting.
        audio
            .decode(&format!("SE/{SOUND_CACHE_LIMIT}.wav"), "SE")
            .unwrap();
        assert_eq!(audio.library.cached_sounds(), 1);
    }

    #[test]
    fn sample_game_sound_effects_decode_from_the_game_files() {
        let Some(files) = sample_files() else {
            return;
        };
        let audio = AndroidAudio::silent(Some(files));
        for file in [
            "SE/System_Get2_wolf.ogg",
            "SE/Effect_Bomb1_panop.ogg",
            "SystemFile/SE_Enter.ogg",
            "SystemFile/SE_Cursor.ogg",
        ] {
            let sound = audio.decode(file, "SE").unwrap_or_else(|| panic!("{file}"));
            assert!(sound.sample_rate > 0 && sound.channels > 0, "{file}");
            assert!(!sound.samples.is_empty(), "{file} has samples");
        }
        // Decoded twice, decoded once: the second comes from the cache.
        audio.decode("SE/System_Get2_wolf.ogg", "SE").unwrap();
        assert_eq!(audio.library.cached_sounds(), 4);
    }

    /// A silent MPEG-1 Layer III file of `frames` frames (stereo, 44.1 kHz),
    /// behind an `ID3v2` tag holding `text`.
    fn silent_mp3(text: &str, frames: usize) -> Vec<u8> {
        // The frame's size covers its encoding byte and the text: a decoder that reads the tag
        // frame by frame (symphonia) rejects a size that runs past the tag.
        let frame_size = u8::try_from(text.len() + 1).unwrap();
        let mut body = vec![b'T', b'X', b'X', b'X', 0, 0, 0, frame_size, 0, 0, 0];
        body.extend_from_slice(text.as_bytes());
        let size = body.len();
        let mut bytes = b"ID3\x03\0\0".to_vec();
        bytes.extend_from_slice(&[
            0,
            0,
            u8::try_from(size >> 7 & 0x7f).unwrap(),
            u8::try_from(size & 0x7f).unwrap(),
        ]);
        bytes.extend_from_slice(&body);
        for _ in 0..frames {
            bytes.extend_from_slice(&[0xFF, 0xFB, 0x90, 0x00]);
            bytes.extend_from_slice(&[0; 413]);
        }
        bytes
    }

    #[test]
    fn music_with_loop_tags_loops_between_them() {
        let file: SoundBytes = silent_mp3("LOOPSTART=100", 40).into();
        let mut tagged = TaggedLoop::new(&file).expect("tagged loop");
        assert_eq!(
            (tagged.channels().get(), tagged.sample_rate().get()),
            (2, 44_100)
        );
        assert_eq!(tagged.total_duration(), None, "endless");
        // Well past the 40 frames of the file: the loop wraps.
        let played = 40 * 1152 * 2 * 3;
        assert_eq!(tagged.by_ref().take(played).count(), played);
    }

    #[test]
    fn music_without_usable_loop_tags_is_not_tagged() {
        // No tag, a tag of 0 (no loop start) and a start past the end.
        for text in ["TIT2 Field", "LOOPSTART=0", "LOOPSTART=900000"] {
            let file: SoundBytes = silent_mp3(text, 40).into();
            assert!(TaggedLoop::new(&file).is_none(), "{text}");
        }
        let wav: SoundBytes = wav(1, 8000, &[0; 64]).into();
        assert!(TaggedLoop::new(&wav).is_none(), "not Ogg or MP3");
    }

    #[test]
    fn ogg_bgm_loops_with_volume_and_pitch() {
        let Some(files) = sample_files() else {
            return;
        };
        let audio = AndroidAudio::silent(Some(files));
        let source = audio
            .bgm_source(&BgmTrack::from_percents(
                "SE/System_Get2_wolf.ogg".to_owned(),
                50,
                200,
            ))
            .expect("Ogg source");
        assert_eq!(source.total_duration(), None, "looped");
        assert!(source.take(44_100 * 2 * 5).count() == 44_100 * 2 * 5);
    }

    #[test]
    fn sample_game_midi_tracks_parse() {
        let Some(dir) = sample_data() else {
            return;
        };
        let audio = AndroidAudio::silent(sample_files());
        let mut tracks = 0;
        for entry in std::fs::read_dir(dir.join("BGM")).unwrap() {
            let name = entry.unwrap().file_name().into_string().unwrap();
            if is_midi(&name) {
                assert!(
                    audio.library.parse_midi(&format!("BGM/{name}")).is_some(),
                    "{name}"
                );
                tracks += 1;
            }
        }
        assert_eq!(tracks, 72);
        assert!(audio.library.reported().is_empty());
    }

    #[test]
    fn pausing_stops_every_sink_and_resuming_restarts_them() {
        let (sink, _queue) = Player::new();
        let (loop_sink, _loop_queue) = Player::new();
        let (sound_sink, _sound_queue) = Player::new();
        let playing = Playing::default();
        *playing.bgm.borrow_mut() = Some(sink);
        playing.bgs.borrow_mut().insert(1, loop_sink);
        playing.sounds.borrow_mut().push(ActiveSound {
            channel: 0,
            file: "SE/blip.wav".to_owned(),
            sink: sound_sink,
        });
        let paused = |playing: &Playing| {
            (
                playing.bgm.borrow().as_ref().unwrap().is_paused(),
                playing.bgs.borrow()[&1].is_paused(),
                playing.sounds.borrow()[0].sink.is_paused(),
            )
        };
        assert_eq!(paused(&playing), (false, false, false));
        playing.set_paused(true);
        assert_eq!(paused(&playing), (true, true, true));
        playing.set_paused(false);
        assert_eq!(paused(&playing), (false, false, false));
    }

    /// A UI voice playing into the mixer that is returned.
    fn ui_voice() -> (UiVoice, rodio::mixer::MixerSource) {
        use wolf_host::native_audio::output::Mixing;
        use wolf_host::native_audio::{channel_count, sample_rate};
        let (handle, source) = rodio::mixer::mixer(channel_count(2), sample_rate(48_000));
        (UiVoice::new(Mixing::Direct(handle), 48_000), source)
    }

    fn peak(source: rodio::mixer::MixerSource) -> f32 {
        source
            .take(9_600)
            .fold(0.0, |peak: f32, sample| peak.max(sample.abs()))
    }

    #[test]
    fn a_cue_is_heard_under_the_players_volume() {
        let (voice, source) = ui_voice();
        let now = Instant::now();
        let mut audio = UiAudio::with_voice(voice, now);
        let played = audio.play(
            &[UiCue::FocusTick, UiCue::SheetThud],
            &PlayerSettings::default(),
            now,
        );
        assert_eq!(played, Some(UiCue::SheetThud), "the strongest of the frame");
        assert!(peak(source) > 0.0);
    }

    #[test]
    fn a_muted_player_or_a_quiet_frame_plays_nothing() {
        let (voice, source) = ui_voice();
        let now = Instant::now();
        let mut audio = UiAudio::with_voice(voice, now);
        let muted = PlayerSettings {
            master_volume: 0,
            ..PlayerSettings::default()
        };
        assert_eq!(audio.play(&[UiCue::LaunchChime], &muted, now), None);
        assert_eq!(audio.play(&[], &PlayerSettings::default(), now), None);
        assert_eq!(peak(source), 0.0);
    }

    #[test]
    fn the_ui_sounds_switch_silences_the_cues_and_opens_no_stream() {
        let (voice, source) = ui_voice();
        let now = Instant::now();
        let mut audio = UiAudio::with_voice(voice, now);
        let off = PlayerSettings {
            ui_sounds: false,
            ..PlayerSettings::default()
        };
        assert_eq!(audio.play(&[UiCue::LaunchChime], &off, now), None);
        assert_eq!(peak(source), 0.0);
        let mut device = UiAudio::on_device();
        assert_eq!(device.play(&[UiCue::FocusTick], &off, now), None);
        assert!(!device.is_open(), "a switched-off cue opens no stream");
    }

    #[test]
    fn the_device_is_not_opened_until_a_cue_can_be_heard() {
        let now = Instant::now();
        let mut audio = UiAudio::on_device();
        assert!(!audio.is_open());
        assert_eq!(audio.play(&[], &PlayerSettings::default(), now), None);
        let muted = PlayerSettings {
            se_volume: 0,
            ..PlayerSettings::default()
        };
        assert_eq!(audio.play(&[UiCue::FocusTick], &muted, now), None);
        assert!(!audio.is_open(), "a muted cue opens no stream");
        // The app's own audio is silent until the front end gives it the device.
        let mut silent = UiAudio::silent();
        assert_eq!(
            silent.play(&[UiCue::LaunchChime], &PlayerSettings::default(), now),
            None
        );
        assert!(!silent.is_open());
    }

    #[test]
    fn a_fixed_voice_is_never_closed_for_being_idle() {
        let (voice, _source) = ui_voice();
        let now = Instant::now();
        let mut audio = UiAudio::with_voice(voice, now);
        audio.close_if_idle(now + UI_OUTPUT_IDLE * 2);
        audio.close();
        let played = audio.play(
            &[UiCue::ToggleLatch],
            &PlayerSettings::default(),
            now + UI_OUTPUT_IDLE * 3,
        );
        assert_eq!(played, Some(UiCue::ToggleLatch));
    }
}
