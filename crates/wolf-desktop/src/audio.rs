//! Desktop audio: the shared player ([`wolf_native::sound`]) on the desktop's output stream, with
//! the game's files read from disk or from an archive, and the desktop's SoundFont.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use rodio::mixer::Mixer;
use rodio::{DeviceSinkBuilder, MixerDeviceSink, Player, Source};
use wolf_host::native_audio::output::{Mixing, StreamLink};
use wolf_host::native_audio::{SoundFiles, UiVoice};
use wolf_host::ui_feedback::DEFAULT_RATE;
use wolf_host::{GameFiles, resolve_ignoring_case};
use wolf_native::forward_audio_engine;
use wolf_native::sound::{DirectSound, GameSounds, SoundOutput, SoundPlayer, play_direct};

#[cfg(test)]
pub use wolf_host::native_audio::DecodedSound;
#[cfg(test)]
use wolf_host::native_audio::{PcmSource, pan_gains};

use crate::cpal_out;
use crate::midi::{SoundFontSource, find_soundfont, soundfont_loader};

/// A handle on what the output stream reports, which the app reads once per frame for the
/// developer HUD while the host owns the audio engine itself.
#[derive(Clone)]
pub struct AudioProbe {
    link: StreamLink,
}

impl AudioProbe {
    /// The stream's figures as of now: the buffer's length is the delay of a sound (the device's own
    /// latency is not reported through this stream), the errors it has reported and the times it was
    /// opened again.
    pub fn telemetry(&self) -> wolf_render::AudioTelemetry {
        self.link.telemetry()
    }
}

/// How sinks reach the output device.
enum Backend {
    /// A stream opened here with a small fixed buffer and kept alive by a supervisor
    /// ([`cpal_out::open`]): a device that goes away and comes back gets its sound back.
    LowLatency(cpal_out::LowLatency),
    /// rodio's default stream, with the buffer rodio picks.
    Default {
        _stream: MixerDeviceSink,
        mixer: Mixer,
    },
    /// A bare mixer the test reads the output from, with no device.
    #[cfg(test)]
    Offline(Mixer),
}

impl Backend {
    /// Opens the low-latency stream on the default device, else rodio's
    /// default one.
    fn open() -> Result<Self, rodio::DeviceSinkError> {
        if let Some(stream) = cpal_out::open() {
            return Ok(Self::LowLatency(stream));
        }
        let mut stream = DeviceSinkBuilder::open_default_sink()?;
        // rodio writes a line to standard error when its stream is dropped.
        stream.log_on_drop(false);
        let mixer = stream.mixer().clone();
        Ok(Self::Default {
            _stream: stream,
            mixer,
        })
    }

    /// The mixer sounds join; a sound wanted while the low-latency stream's
    /// device is away asks for a new stream at once.
    fn mixer(&self) -> &Mixer {
        match self {
            Self::LowLatency(stream) => {
                stream.link.wake_if_down();
                &stream.mixer
            }
            Self::Default { mixer, .. } => mixer,
            #[cfg(test)]
            Self::Offline(mixer) => mixer,
        }
    }

    /// This output as the shared code plays on it: players through it wake a lost device.
    fn mixing(&self) -> Mixing {
        match self {
            Self::LowLatency(stream) => Mixing::Supervised {
                mixer: stream.mixer.clone(),
                link: stream.link.clone(),
            },
            Self::Default { mixer, .. } => Mixing::Default(mixer.clone()),
            #[cfg(test)]
            Self::Offline(mixer) => Mixing::Direct(mixer.clone()),
        }
    }

    /// The voice of the UI sounds ([`UiVoice`]) on this output's mixer, made at the rate the mixer
    /// runs at where it is known.
    fn ui_voice(&self) -> UiVoice {
        let rate = match self {
            Self::LowLatency(stream) => stream.rate,
            Self::Default { .. } => DEFAULT_RATE,
            #[cfg(test)]
            Self::Offline(_) => DEFAULT_RATE,
        };
        UiVoice::new(self.mixing(), rate)
    }
}

impl SoundOutput for Backend {
    /// Sound effects join the mixer without a player: they need only be stopped.
    type Effect = DirectSound;

    fn player<S>(&self, source: S) -> Player
    where
        S: Source + Send + 'static,
    {
        self.mixing().sink_with(source)
    }

    fn effect<S>(&self, source: S) -> DirectSound
    where
        S: Source + Send + 'static,
    {
        play_direct(self.mixer(), source)
    }

    fn midi_rate(&self) -> Option<u32> {
        match self {
            Self::LowLatency(stream) => Some(stream.rate),
            Self::Default { .. } => None,
            #[cfg(test)]
            Self::Offline(_) => None,
        }
    }
}

/// Plays audio on the default output device, or nothing when there is none
/// (headless machines, containers): every call is then a no-op.
pub struct DesktopAudio {
    player: SoundPlayer<DesktopFiles, Backend>,
    /// Where the window finds the probe and the UI voice once the device is open.
    links: OutputLinks,
    /// Where MIDI music's SoundFont comes from; `None` skips it (only a [`DesktopAudio::silent`]
    /// player without [`DesktopAudio::with_soundfont`]).
    soundfont: Option<SoundFontSource>,
}

forward_audio_engine!(DesktopAudio, player);

/// The handles on the output the window needs beside the engine (which the host owns): the
/// stream's figures for the HUD and the voice of the settings modal's sounds. They exist once the
/// device is open; until then the window plays its cues nowhere.
#[derive(Clone, Default)]
pub struct OutputLinks(Rc<RefCell<Option<OutputHandles>>>);

/// The handles [`OutputLinks`] hands over once the device has opened (both `None` when it
/// could not).
pub struct OutputHandles {
    /// The stream's figures for the HUD.
    pub probe: Option<AudioProbe>,
    /// The voice of the settings modal's sounds, on the game's own output.
    pub ui_voice: Option<UiVoice>,
}

impl OutputLinks {
    /// Hands over the handles once, after the device has opened; `None` before and after.
    pub fn take(&self) -> Option<OutputHandles> {
        self.0.borrow_mut().take()
    }

    /// Publishes the handles of the device just opened.
    fn fill(&self, handles: OutputHandles) {
        *self.0.borrow_mut() = Some(handles);
    }
}

/// An output device that plays the UI sounds alone: the shelf's, where no game (and so no
/// [`DesktopAudio`]) is running. It holds the stream open for as long as it lives.
pub struct UiOutput {
    voice: UiVoice,
    _backend: Backend,
}

impl UiOutput {
    /// Opens the default output device; `None` where there is none (headless machines,
    /// containers), which the caller goes on without.
    pub fn open() -> Option<Self> {
        match Backend::open() {
            Ok(backend) => Some(Self {
                voice: backend.ui_voice(),
                _backend: backend,
            }),
            Err(error) => {
                log::debug!("no audio output for the UI sounds ({error})");
                None
            }
        }
    }

    /// The voice that plays on this output.
    pub fn voice(&self) -> &UiVoice {
        &self.voice
    }
}

/// A sound effect that would take more than this once decoded is decoded as it plays on a real
/// device: some 3 s of CD stereo. A shorter one decodes in a few milliseconds, so it is decoded
/// whole and kept, as every effect is without a device.
const STREAM_EFFECTS_OVER: usize = 1 << 20;

/// The game's files, as the sound library reads them: on disk under the data directory, or in
/// memory when the game is a sideloaded archive.
struct DesktopFiles {
    data_dir: Option<PathBuf>,
    /// The game's files when they are not on disk (a sideloaded archive);
    /// they are then read from here, and `data_dir` only places the SoundFont.
    files: Option<Arc<dyn GameFiles>>,
    /// Unplayable files not yet taken by [`wolf_core::AudioEngine::take_errors`].
    errors: RefCell<Vec<String>>,
}

impl DesktopFiles {
    /// The file `relative` names: `Data/<relative>` (WOLF `\\` separators
    /// allowed), else its file name inside `Data/<fallback>/`. Each is
    /// tried as spelled, then ignoring case: the game's paths come from a
    /// case-insensitive Windows disk.
    fn resolve(&self, relative: &str, fallback: &str) -> Option<PathBuf> {
        let normalized = relative.replace('\\', "/");
        let file_name = Path::new(&normalized).file_name()?.to_str()?;
        let in_fallback = format!("{fallback}/{file_name}");
        if let Some(files) = &self.files {
            return [normalized, in_fallback]
                .into_iter()
                .find_map(|path| listed_ignoring_case(files.as_ref(), &path))
                .map(PathBuf::from);
        }
        let dir = self.data_dir.as_deref()?;
        [normalized.as_str(), in_fallback.as_str()]
            .into_iter()
            .map(|path| dir.join(path))
            .find(|path| path.is_file())
            .or_else(|| {
                [normalized.as_str(), in_fallback.as_str()]
                    .into_iter()
                    .filter_map(|path| resolve_ignoring_case(dir, path))
                    .find(|path| path.is_file())
            })
    }
}

impl GameSounds for DesktopFiles {
    fn take_errors(&self) -> Vec<String> {
        std::mem::take(&mut *self.errors.borrow_mut())
    }
}

impl SoundFiles for DesktopFiles {
    fn candidates(&self, relative: &str, fallback: &str) -> Vec<String> {
        self.resolve(relative, fallback)
            .map(|path| path.to_string_lossy().into_owned())
            .into_iter()
            .collect()
    }

    fn read(&self, key: &str) -> Result<Vec<u8>, String> {
        match &self.files {
            None => std::fs::read(key).map_err(|error| error.to_string()),
            Some(files) => files
                .read(key)
                .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound).to_string()),
        }
    }

    /// Queues the file as unplayable; the host warns of it and records the fault
    /// ([`wolf_core::AudioEngine::take_errors`]).
    fn unplayable(&self, message: &str) {
        self.errors.borrow_mut().push(message.to_owned());
    }

    fn warn(&self, message: &str) {
        eprintln!("warning: {message}");
    }
}

impl DesktopAudio {
    /// Opens the default output device on a background thread, so that the window does not wait
    /// for the system's audio stack; without a device, logs a warning and stays silent. MIDI music
    /// uses the SoundFont [`find_soundfont`] finds (the built-in one when there is no other),
    /// looked for while the device opens and loaded when the first MIDI track plays.
    ///
    /// Until the device is open, every call is kept and played on it once it is, in order, so
    /// the title music and the first sounds are heard a moment late rather than lost. The engine
    /// looks for the device at each call; the host's per-tick
    /// [`wolf_core::AudioEngine::take_errors`] is one, so it is found within a tick of opening.
    pub fn open_in_background(data_dir: Option<PathBuf>) -> Self {
        let (sender, ready) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("audio-open".to_owned())
            .spawn(move || {
                // The engine may be gone already (the window closed at once): nothing to tell.
                let _ = sender.send(Backend::open().map_err(|error| error.to_string()));
            });
        let soundfont = find_soundfont(data_dir.as_deref());
        let audio = Self::silent(data_dir)
            .with_soundfont(Some(soundfont))
            .streaming_long_effects();
        match spawned {
            Ok(_) => audio.player.wait_for(ready),
            Err(error) => {
                log::debug!("audio not opened in the background ({error}); opening it now");
                audio
                    .player
                    .install(Backend::open().map_err(|error| error.to_string()));
            }
        }
        audio
    }

    /// Decodes a long effect as it plays ([`STREAM_EFFECTS_OVER`]), for a player heard on a
    /// device. The kept effects are counted as before and no byte budget is set, so none that
    /// stayed kept is dropped.
    fn streaming_long_effects(mut self) -> Self {
        self.player
            .library_mut()
            .set_stream_over(Some(STREAM_EFFECTS_OVER));
        self
    }

    /// Where the window finds the probe and the UI voice once the device is open, when that happens after the engine has moved into the host.
    pub fn links(&self) -> OutputLinks {
        self.links.clone()
    }

    /// A handle on what the output stream reports of its timing and health, for the developer
    /// HUD, that stays valid after the audio engine has moved into the host; `None` when rodio's
    /// default stream plays (it reports nothing) or there is no device.
    #[cfg(test)]
    pub fn probe(&self) -> Option<AudioProbe> {
        probe_of(self.player.output()?)
    }

    /// Resolves and decodes files but never opens a device; MIDI is skipped
    /// until [`DesktopAudio::with_soundfont`] names a SoundFont.
    pub fn silent(data_dir: Option<PathBuf>) -> Self {
        let mut player = SoundPlayer::new(DesktopFiles {
            data_dir,
            files: None,
            errors: RefCell::new(Vec::new()),
        });
        let links = OutputLinks::default();
        let window = links.clone();
        player.on_open(move |opened: Result<&Backend, &str>| {
            let handles = match opened {
                Ok(backend) => OutputHandles {
                    probe: probe_of(backend),
                    ui_voice: Some(backend.ui_voice()),
                },
                Err(error) => {
                    eprintln!("warning: no audio output ({error}); running silent");
                    OutputHandles {
                        probe: None,
                        ui_voice: None,
                    }
                }
            };
            window.fill(handles);
        });
        Self {
            player,
            links,
            soundfont: None,
        }
    }

    /// Reads the sounds from `files` instead of the disk, for a game held in
    /// memory.
    pub fn with_files(mut self, files: Arc<dyn GameFiles>) -> Self {
        self.player.library_mut().files.files = Some(files);
        self
    }

    /// Synthesizes MIDI with the SoundFont from `source` (read on first use).
    pub fn with_soundfont(mut self, source: Option<SoundFontSource>) -> Self {
        self.player
            .library_mut()
            .set_soundfont(source.as_ref().map(soundfont_loader));
        self.soundfont = source;
        self
    }

    /// Whether the device is open (`false` while it is still opening).
    pub fn has_output(&self) -> bool {
        self.player.output().is_some()
    }

    /// Whether the device is still opening on its background thread.
    pub fn is_opening(&self) -> bool {
        self.player.is_opening()
    }

    /// The SoundFont MIDI music uses, if any.
    pub fn soundfont_source(&self) -> Option<&SoundFontSource> {
        self.soundfont.as_ref()
    }

    /// The sound effect at `relative` decoded to PCM, or `None` (reported
    /// once) when it is missing or not a format `rodio` decodes (MIDI
    /// included). Decoded on first use only.
    #[cfg(test)]
    pub fn decode(&self, relative: &str, fallback: &str) -> Option<DecodedSound> {
        self.player.library().decode(relative, fallback)
    }
}

/// The probe of `backend`'s stream; `None` for rodio's default stream, which reports nothing.
fn probe_of(backend: &Backend) -> Option<AudioProbe> {
    match backend {
        Backend::LowLatency(stream) => Some(AudioProbe {
            link: stream.link.clone(),
        }),
        Backend::Default { .. } => None,
        #[cfg(test)]
        Backend::Offline(_) => None,
    }
}

/// The path `files` lists for `path`, ignoring case: the game's paths come
/// from a case-insensitive Windows disk, an archive's from whoever packed it.
fn listed_ignoring_case(files: &dyn GameFiles, path: &str) -> Option<String> {
    let dir = path.rsplit_once('/').map_or("", |(dir, _)| dir);
    files
        .list(dir)
        .into_iter()
        .find(|listed| listed.eq_ignore_ascii_case(path))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use rodio::Decoder;
    use wolf_core::{AudioEngine, BgmTrack, SoundEffect};
    use wolf_host::native_audio::{EffectSource, channel_count, sample_rate};
    use wolf_native::sound::Effect;

    /// A mixer of `channels` at `rate` Hz, as `rodio` 0.20's `dynamic_mixer::mixer` took them.
    fn mixer(channels: u16, rate: u32) -> (Mixer, rodio::mixer::MixerSource) {
        rodio::mixer::mixer(channel_count(channels), sample_rate(rate))
    }
    use std::io::Cursor;
    use wolf_host::native_audio::{
        BGM_CACHE_LIMIT, MidiSource, NO_SOUNDFONT, SOUND_CACHE_LIMIT, SoundBytes, TaggedLoop,
        is_midi,
    };

    fn sample_data() -> Option<PathBuf> {
        crate::fixtures::path("sample_en/Data")
    }

    /// The Ogg CRC of one page, bit by bit.
    fn ogg_crc(page: &[u8]) -> u32 {
        let mut crc = 0u32;
        for (i, &byte) in page.iter().enumerate() {
            let byte = if (22..26).contains(&i) { 0 } else { byte };
            crc ^= u32::from(byte) << 24;
            for _ in 0..8 {
                crc = if crc & 0x8000_0000 != 0 {
                    (crc << 1) ^ 0x04C1_1DB7
                } else {
                    crc << 1
                };
            }
        }
        crc
    }

    /// The size of the Ogg page at `at`.
    fn ogg_page_len(bytes: &[u8], at: usize) -> usize {
        let segments = usize::from(bytes[at + 26]);
        27 + segments
            + bytes[at + 27..at + 27 + segments]
                .iter()
                .map(|&n| usize::from(n))
                .sum::<usize>()
    }

    #[test]
    fn an_ogg_file_with_a_shift_jis_vendor_string_plays_once_repaired() {
        // A game's music file: the vendor string of the comment header
        // (the second page) is not UTF-8, which the decoder refuses.
        let Some(mut bytes) = crate::fixtures::read("sample_ja/Data/SystemFile/SE_Cursor.ogg")
        else {
            return;
        };
        assert!(Decoder::new(Cursor::new(bytes.clone())).is_ok());
        let second = ogg_page_len(&bytes, 0);
        let vendor = second + 27 + usize::from(bytes[second + 26]) + 7 + 4;
        bytes[vendor] = 0x83;
        let end = second + ogg_page_len(&bytes, second);
        let crc = ogg_crc(&bytes[second..end]);
        bytes[second + 22..second + 26].copy_from_slice(&crc.to_le_bytes());
        // Whether the damaged file is refused depends on the build, not on the file: the Ogg
        // decoder of the `vorbis` feature refuses it, but where Cargo has unified symphonia's
        // Ogg and Vorbis features in (the web crate asks for them, so `cargo test --workspace`
        // has them) rodio's fallback decodes it anyway. What the repair owes is the same either
        // way: it changes the file, and what it gives decodes.
        let repaired = wolf_host::vorbis_comments::repaired(bytes.clone());
        assert_ne!(repaired, bytes, "the repair must change the damaged file");
        assert!(Decoder::new(Cursor::new(repaired)).is_ok());
    }

    fn sound(file: &str) -> SoundEffect {
        SoundEffect::from_percents(file.to_owned(), 100, 100, 0.0)
    }

    #[test]
    fn sounds_of_a_game_in_memory_are_found_ignoring_case_and_decoded() {
        let mut memory = wolf_host::MemoryFiles::new();
        memory.insert("SE/Step.WAV", wav(1, 8000, &[0, 1000, -1000, 0]));
        memory.insert("BGM/theme.wav", wav(1, 8000, &[0; 8]));
        let audio = DesktopAudio::silent(None).with_files(wolf_host::open_memory_files(memory));
        for (relative, fallback, found) in [
            ("SE/step.wav", "SE", "SE/Step.WAV"),
            (r"SE\STEP.wav", "SE", "SE/Step.WAV"),
            ("step.wav", "SE", "SE/Step.WAV"),
            ("BGM/THEME.wav", "BGM", "BGM/theme.wav"),
        ] {
            assert_eq!(
                audio.player.library().files.resolve(relative, fallback),
                Some(PathBuf::from(found))
            );
        }
        assert_eq!(
            audio.player.library().files.resolve("SE/Nope.wav", "SE"),
            None
        );
        let decoded = audio.decode("SE/step.wav", "SE").expect("decodes");
        assert_eq!((decoded.channels, decoded.sample_rate), (1, 8000));
        assert!(
            audio
                .player
                .library()
                .bytes("BGM/theme.wav", "BGM")
                .is_some()
        );
        assert!(audio.decode("SE/Nope.wav", "SE").is_none());
    }

    #[test]
    fn pans_by_fading_the_far_side() {
        assert_eq!(pan_gains(0.0), (1.0, 1.0));
        assert_eq!(pan_gains(-1.0), (1.0, 0.0));
        assert_eq!(pan_gains(0.5), (0.5, 1.0));
        assert_eq!(pan_gains(7.0), (0.0, 1.0));
    }

    #[test]
    fn missing_files_and_devices_do_not_panic() {
        let audio = DesktopAudio::silent(None);
        assert!(!audio.has_output());
        audio.play_sound(&sound("SE/Nope.ogg"));
        audio.play_bgm(&track("BGM/Nope.ogg"));
        audio.set_bgm_level(0.5);
        audio.play_bgs(1, &track("BGS/Nope.ogg"));
        audio.set_bgs_level(1, 0.5);
        audio.stop_bgs(1);
        audio.stop_sounds(None);
        audio.stop_bgm();
        assert!(audio.decode("SE/Nope.ogg", "SE").is_none());
        // A directory without the file, a non-audio file, and MIDI.
        let dir = std::env::temp_dir().join(format!("easywolf-audio-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("SE")).unwrap();
        std::fs::write(dir.join("SE/bad.ogg"), b"not vorbis").unwrap();
        let audio = DesktopAudio::silent(Some(dir.clone()));
        assert!(audio.decode("SE/missing.ogg", "SE").is_none());
        assert!(audio.decode("SE/bad.ogg", "SE").is_none());
        assert!(audio.decode("BGM/Town.mid", "BGM").is_none());
        assert!(
            audio
                .player
                .library()
                .reported()
                .iter()
                .any(|r| r == "BGM/Town.mid")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A 16-bit PCM WAV file of `samples` (interleaved).
    pub(crate) fn wav(channels: u16, sample_rate: u32, samples: &[i16]) -> Vec<u8> {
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

    fn scratch_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("easywolf-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("SE")).unwrap();
        dir
    }

    fn stereo(samples: &[f32]) -> DecodedSound {
        DecodedSound {
            channels: 2,
            sample_rate: 44_100,
            samples: Arc::from(samples),
        }
    }

    /// A player on a bare mixer, with `SE/blip.wav` and `SE/chime.wav` (both
    /// steady; each plays at a quarter of full scale), and the mixer's output.
    fn offline_audio() -> (DesktopAudio, rodio::mixer::MixerSource) {
        let mut memory = wolf_host::MemoryFiles::new();
        for file in ["SE/blip.wav", "SE/chime.wav"] {
            memory.insert(file, wav(2, 44_100, &[4096; 400]));
        }
        let (controller, stream) = mixer(2, 44_100);
        let audio = DesktopAudio::silent(None).with_files(wolf_host::open_memory_files(memory));
        audio.player.install(Ok(Backend::Offline(controller)));
        (audio, stream)
    }

    /// A player whose device is still opening, with `SE/blip.wav` and `BGM/theme.wav`, and the
    /// sender that hands it its device.
    fn opening_audio() -> (
        DesktopAudio,
        std::sync::mpsc::Sender<Result<Backend, String>>,
    ) {
        let mut memory = wolf_host::MemoryFiles::new();
        memory.insert("SE/blip.wav", wav(2, 44_100, &[4096; 400]));
        memory.insert("BGM/theme.wav", wav(2, 44_100, &[2048; 4000]));
        let audio = DesktopAudio::silent(None).with_files(wolf_host::open_memory_files(memory));
        let (sender, ready) = std::sync::mpsc::channel();
        audio.player.wait_for(ready);
        (audio, sender)
    }

    /// Whether `audio` would decode `SE/long.wav` as it plays.
    fn streams(audio: &DesktopAudio) -> bool {
        let effect = audio.player.library().effect("SE/long.wav", "SE");
        matches!(effect, Some(EffectSource::Streamed(_)))
    }

    #[test]
    fn only_a_player_for_a_device_decodes_a_long_effect_as_it_plays() {
        let player = || {
            let mut memory = wolf_host::MemoryFiles::new();
            // Twice the limit once decoded: each sample takes four bytes.
            let frames = vec![4096; STREAM_EFFECTS_OVER / 2];
            memory.insert("SE/long.wav", wav(2, 44_100, &frames));
            memory.insert("SE/blip.wav", wav(2, 44_100, &[4096; 400]));
            DesktopAudio::silent(None).with_files(wolf_host::open_memory_files(memory))
        };
        // Offline runs, recordings and replays build their player so.
        assert!(!streams(&player()));
        let heard = player().streaming_long_effects();
        assert!(streams(&heard));
        assert!(matches!(
            heard.player.library().effect("SE/blip.wav", "SE"),
            Some(EffectSource::Decoded(_))
        ));
    }

    #[test]
    fn quitting_while_a_long_effect_is_being_opened_is_clean() {
        let mut memory = wolf_host::MemoryFiles::new();
        let frames = vec![4096; STREAM_EFFECTS_OVER];
        memory.insert("SE/long.wav", wav(2, 44_100, &frames));
        let audio = DesktopAudio::silent(None)
            .with_files(wolf_host::open_memory_files(memory))
            .streaming_long_effects();
        let (controller, stream) = mixer(2, 44_100);
        audio.player.install(Ok(Backend::Offline(controller)));
        audio.play_sound(&sound("SE/long.wav"));
        drop(audio);
        // The mixer outlives the player, as a device's does for a moment.
        let _ = stream.take(2_000).count();
    }

    #[test]
    fn calls_made_while_the_device_opens_play_on_it_once_it_opens() {
        let (audio, sender) = opening_audio();
        let links = audio.links();
        // The title's first tick: its music, a fade step and a sound, before any device.
        audio.play_bgm(&track("BGM/theme.wav"));
        audio.set_bgm_level(0.25);
        audio.play_sound(&sound("SE/blip.wav"));
        assert!(audio.is_opening());
        assert!(!audio.has_output());
        assert_eq!(audio.active_sounds(), 1, "the sound waits for the device");
        assert!(links.take().is_none(), "no handle before the device");
        let (controller, mut stream) = mixer(2, 44_100);
        sender.send(Ok(Backend::Offline(controller))).unwrap();
        // The host's next tick picks the device up and plays what was kept.
        assert!(audio.take_errors().is_empty());
        assert!(!audio.is_opening());
        assert!(audio.has_output());
        assert_eq!(audio.active_sounds(), 1);
        let output = audio.player.voices().expect("open");
        assert!(output.has_bgm(), "the title music plays");
        let handles = links.take().expect("the window gets its handles");
        assert!(handles.ui_voice.is_some());
        assert!(links.take().is_none(), "handed over once");
        let heard: Vec<f32> = stream.by_ref().take(8).collect();
        assert!(heard.iter().all(|&sample| sample > 0.0), "{heard:?}");
        // From now on calls play at once.
        audio.stop_bgm();
        assert!(!output.has_bgm());
    }

    #[test]
    fn a_call_stopping_what_was_kept_still_stops_it_once_the_device_opens() {
        let (audio, sender) = opening_audio();
        audio.play_bgm(&track("BGM/theme.wav"));
        audio.play_bgs(2, &track("BGM/theme.wav"));
        audio.stop_bgm();
        audio.stop_bgs(2);
        let (controller, _stream) = mixer(2, 44_100);
        sender.send(Ok(Backend::Offline(controller))).unwrap();
        let _ = audio.take_errors();
        let output = audio.player.voices().expect("open");
        assert!(!output.has_bgm());
        assert!(output.bgs_count() == 0);
    }

    #[test]
    fn a_device_that_does_not_open_leaves_the_kept_calls_silent() {
        let (audio, sender) = opening_audio();
        let links = audio.links();
        audio.play_sound(&sound("SE/blip.wav"));
        sender.send(Err("no device".to_owned())).unwrap();
        assert!(audio.take_errors().is_empty());
        assert!(!audio.is_opening());
        assert!(!audio.has_output());
        assert_eq!(audio.active_sounds(), 0);
        let handles = links.take().expect("the window learns there is none");
        assert!(handles.probe.is_none() && handles.ui_voice.is_none());
        // An opening thread gone without an answer is no device either.
        let (audio, sender) = opening_audio();
        drop(sender);
        assert!(!audio.is_opening());
        assert!(!audio.has_output());
    }

    fn on_channel(file: &str, channel: i32) -> SoundEffect {
        SoundEffect {
            channel,
            ..sound(file)
        }
    }

    #[test]
    fn a_sound_replayed_on_channel_0_restarts_without_overlapping() {
        let (audio, mut stream) = offline_audio();
        audio.play_sound(&on_channel("SE/blip.wav", 0));
        let once: Vec<f32> = stream.by_ref().take(8).collect();
        assert!(once.iter().all(|&sample| sample > 0.0), "{once:?}");
        for file in ["SE/blip.wav", "SE/BLIP.WAV"] {
            audio.play_sound(&on_channel(file, 0));
            assert_eq!(audio.active_sounds(), 1, "{file}");
            let again: Vec<f32> = stream.by_ref().take(8).collect();
            assert_eq!(again, once, "{file}");
        }
        // The last start plays its whole length, from the beginning.
        assert_eq!(stream.by_ref().count(), 400 - 8);
        assert_eq!(audio.active_sounds(), 0);
    }

    #[test]
    fn different_sounds_on_channel_0_play_together() {
        let (audio, mut stream) = offline_audio();
        audio.play_sound(&on_channel("SE/blip.wav", 0));
        audio.play_sound(&on_channel("SE/chime.wav", 0));
        assert_eq!(audio.active_sounds(), 2);
        let mixed: Vec<f32> = stream.by_ref().take(8).collect();
        assert_eq!(mixed, [0.5; 8]);
    }

    #[test]
    fn a_sound_replayed_off_channel_0_overlaps_itself() {
        let (audio, mut stream) = offline_audio();
        audio.play_sound(&on_channel("SE/blip.wav", 1));
        audio.play_sound(&on_channel("SE/blip.wav", 1));
        assert_eq!(audio.active_sounds(), 2);
        let mixed: Vec<f32> = stream.by_ref().take(8).collect();
        assert_eq!(mixed, [0.5; 8]);
        // A replay on channel 0 leaves the other channel's copies alone.
        audio.play_sound(&on_channel("SE/blip.wav", 0));
        audio.play_sound(&on_channel("SE/blip.wav", 0));
        assert_eq!(audio.active_sounds(), 3);
        audio.stop_sounds(Some(1));
        assert_eq!(audio.active_sounds(), 1);
        audio.stop_sounds(None);
        assert_eq!(audio.active_sounds(), 0);
    }

    #[test]
    fn a_dropped_mixer_ends_its_sounds() {
        let (controller, stream) = mixer(2, 44_100);
        let handle = play_direct(&controller, PcmSource::new(&stereo(&[0.5; 8])));
        drop(stream);
        drop(controller);
        assert!(!handle.is_playing());
    }

    #[test]
    fn a_sink_queued_before_it_joins_has_no_leading_silence() {
        let (controller, mut stream) = mixer(2, 44_100);
        let sink = Backend::Offline(controller).player(PcmSource::new(&stereo(&[0.5; 4000])));
        let played: Vec<f32> = stream.by_ref().take(8).collect();
        assert!(played.iter().all(|sample| *sample != 0.0), "{played:?}");
        sink.stop();
    }

    #[test]
    fn a_track_at_another_rate_is_resampled_in_one_piece() {
        // (channels, rate of the track, rate of the output)
        for (channels, rate, out) in [
            (1u16, 22_050, 48_000),
            (2, 44_100, 48_000),
            (2, 48_000, 44_100),
        ] {
            let samples: Vec<f32> = (0..4000u16)
                .flat_map(|n| {
                    let turns = f32::from(n) * 1000.0 / 48_000.0;
                    let value = (turns * std::f32::consts::TAU).sin() * 0.5;
                    std::iter::repeat_n(value, usize::from(channels))
                })
                .collect();
            let sound = DecodedSound {
                channels,
                sample_rate: rate,
                samples: Arc::from(samples),
            };
            // The right result: the track itself on the mixer, with no player between them.
            let (controller, stream) = mixer(2, out);
            controller.add(PcmSource::new(&sound));
            let right: Vec<f32> = stream.take(6000).collect();
            let (controller, stream) = mixer(2, out);
            let _sink = Backend::Offline(controller).player(PcmSource::new(&sound));
            let played: Vec<f32> = stream.take(6000).collect();
            let wrong = right.iter().zip(&played).position(|(a, b)| a != b);
            assert_eq!(wrong, None, "{channels} channels, {rate} Hz on {out} Hz");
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
        let dir = scratch_dir("pcm-hit");
        let file = dir.join("SE/Beep.wav");
        std::fs::write(&file, wav(2, 22_050, &[0, 16_384, -16_384, 32_767])).unwrap();
        let audio = DesktopAudio::silent(Some(dir.clone()));

        let first = audio.decode("SE/Beep.wav", "SE").expect("decodes");
        assert_eq!((first.channels, first.sample_rate), (2, 22_050));
        assert_eq!(first.samples.len(), 4);
        assert!((first.samples[1] - 0.5).abs() < 1e-3);

        // The second play neither reads the file nor runs the decoder: a
        // changed file is not noticed.
        std::fs::write(&file, wav(1, 8_000, &[1, 2, 3])).unwrap();
        let second = audio.decode("SE/Beep.wav", "SE").expect("cache hit");
        assert!(Arc::ptr_eq(&first.samples, &second.samples));
        assert_eq!(audio.player.library().cached_sounds(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_decoded_sound_cache_is_bounded() {
        let dir = scratch_dir("pcm-bound");
        for n in 0..=SOUND_CACHE_LIMIT {
            std::fs::write(dir.join(format!("SE/{n}.wav")), wav(1, 8_000, &[0, 1])).unwrap();
        }
        let audio = DesktopAudio::silent(Some(dir.clone()));
        for n in 0..SOUND_CACHE_LIMIT {
            audio.decode(&format!("SE/{n}.wav"), "SE").unwrap();
        }
        assert_eq!(audio.player.library().cached_sounds(), SOUND_CACHE_LIMIT);
        // One more than the limit empties the cache before inserting.
        audio
            .decode(&format!("SE/{SOUND_CACHE_LIMIT}.wav"), "SE")
            .unwrap();
        assert_eq!(audio.player.library().cached_sounds(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bgm_cache_respects_four_track_limit() {
        let dir = scratch_dir("bgm-bound");
        std::fs::create_dir_all(dir.join("BGM")).unwrap();
        for n in 0..=BGM_CACHE_LIMIT {
            std::fs::write(dir.join(format!("BGM/{n}.wav")), wav(1, 8_000, &[0, 1])).unwrap();
        }
        let audio = DesktopAudio::silent(Some(dir.clone()));
        assert_eq!(BGM_CACHE_LIMIT, 4);
        for n in 0..BGM_CACHE_LIMIT {
            audio
                .player
                .library()
                .bytes(&format!("BGM/{n}.wav"), "BGM")
                .unwrap();
        }
        assert_eq!(audio.player.library().cached_music(), BGM_CACHE_LIMIT);
        // A fifth track empties the cache before it is kept.
        audio
            .player
            .library()
            .bytes(&format!("BGM/{BGM_CACHE_LIMIT}.wav"), "BGM")
            .unwrap();
        assert_eq!(audio.player.library().cached_music(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_silent_engine_has_no_stream_to_probe() {
        assert!(DesktopAudio::silent(None).probe().is_none());
    }

    fn track(file: &str) -> BgmTrack {
        BgmTrack::from_percents(file.to_owned(), 100, 100)
    }

    #[test]
    fn midi_without_a_soundfont_warns_once_for_all_tracks() {
        let dir = std::env::temp_dir().join(format!("easywolf-midi-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("BGM")).unwrap();
        std::fs::write(
            dir.join("BGM/A.mid"),
            wolf_host::native_audio::test_support::one_note_midi(),
        )
        .unwrap();
        let audio = DesktopAudio::silent(Some(dir.clone()));
        assert_eq!(audio.soundfont_source(), None);
        assert!(
            audio
                .player
                .library()
                .bgm_source(&track("BGM/A.mid"))
                .is_none()
        );
        assert!(
            audio
                .player
                .library()
                .bgm_source(&track("BGM/B.mid"))
                .is_none()
        );
        audio.play_bgm(&track("BGM/A.mid"));
        assert_eq!(audio.player.library().reported(), [NO_SOUNDFONT]);
        // Ogg is unaffected: a missing file is its own warning.
        assert!(
            audio
                .player
                .library()
                .bgm_source(&track("BGM/C.ogg"))
                .is_none()
        );
        assert_eq!(audio.player.library().reported().len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn midi_with_a_soundfont_becomes_a_stereo_source() {
        let dir = std::env::temp_dir().join(format!("easywolf-midi-sf-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("BGM")).unwrap();
        std::fs::write(
            dir.join("BGM/A.mid"),
            wolf_host::native_audio::test_support::one_note_midi(),
        )
        .unwrap();
        std::fs::write(dir.join("BGM/Bad.mid"), b"MThd").unwrap();
        // The SoundFont is read in the background; a missing one only
        // ends the source once the load fails.
        let missing = SoundFontSource::File(dir.join("missing.sf2"));
        let audio = DesktopAudio::silent(Some(dir.clone())).with_soundfont(Some(missing.clone()));
        assert_eq!(audio.soundfont_source(), Some(&missing));
        let source = audio
            .player
            .library()
            .bgm_source(&track("A.mid"))
            .expect("MIDI source");
        assert_eq!(
            (source.channels().get(), source.sample_rate().get()),
            (2, 44_100)
        );
        // Bad SMF data is reported. Checked through the parser: once the
        // missing SoundFont has failed to load, MIDI tracks skip parsing.
        assert!(audio.player.library().parse_midi("BGM/Bad.mid").is_none());
        assert!(
            audio
                .player
                .library()
                .reported()
                .iter()
                .any(|r| r == "BGM/Bad.mid")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn midi_plays_through_the_built_in_soundfont() {
        let dir = std::env::temp_dir().join(format!("easywolf-midi-emb-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("BGM")).unwrap();
        std::fs::write(
            dir.join("BGM/A.mid"),
            wolf_host::native_audio::test_support::one_note_midi(),
        )
        .unwrap();
        let audio =
            DesktopAudio::silent(Some(dir.clone())).with_soundfont(Some(SoundFontSource::Embedded));
        assert_eq!(audio.soundfont_source(), Some(&SoundFontSource::Embedded));
        assert!(audio.player.library().bgm_source(&track("A.mid")).is_some());
        // Wait for the background load, then the looping note is audible.
        let loader = audio.player.library().soundfont().unwrap();
        let slot = loader.slot();
        while slot.get().is_none() {
            std::thread::yield_now();
        }
        assert!(!loader.failed());
        let midi = audio.player.library().parse_midi("BGM/A.mid").unwrap();
        let source = MidiSource::offline(Arc::new(midi), slot, true);
        let peak = source
            .take(44_100 * 2)
            .fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
        assert!(peak > 0.01, "peak {peak}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A 16-bit mono WAV of `frames` silent frames.
    fn silent_wav(frames: u32) -> Vec<u8> {
        let data = frames * 2;
        let mut wav = b"RIFF".to_vec();
        wav.extend((36 + data).to_le_bytes());
        wav.extend(b"WAVEfmt ");
        wav.extend(16u32.to_le_bytes());
        wav.extend([1, 0, 1, 0]); // PCM, mono
        wav.extend(22_050u32.to_le_bytes());
        wav.extend(44_100u32.to_le_bytes());
        wav.extend([2, 0, 16, 0]);
        wav.extend(b"data");
        wav.extend(data.to_le_bytes());
        wav.resize(wav.len() + usize::try_from(data).unwrap(), 0);
        wav
    }

    #[test]
    fn the_soundfont_is_untouched_until_the_first_midi_track() {
        let dir = std::env::temp_dir().join(format!("easywolf-midi-lazy-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("BGM")).unwrap();
        std::fs::create_dir_all(dir.join("SE")).unwrap();
        std::fs::write(dir.join("BGM/Song.wav"), silent_wav(2_000)).unwrap();
        std::fs::write(dir.join("SE/Ding.wav"), silent_wav(500)).unwrap();
        std::fs::write(
            dir.join("BGM/A.mid"),
            wolf_host::native_audio::test_support::one_note_midi(),
        )
        .unwrap();
        let audio =
            DesktopAudio::silent(Some(dir.clone())).with_soundfont(Some(SoundFontSource::Embedded));
        let loader = audio
            .player
            .library()
            .soundfont()
            .expect("a SoundFont is configured");
        assert!(!loader.started(), "configuring a SoundFont reads nothing");
        // Streamed music and sound effects never ask for it.
        assert!(
            audio
                .player
                .library()
                .bgm_source(&track("BGM/Song.wav"))
                .is_some()
        );
        assert!(audio.player.library().decode("SE/Ding.wav", "SE").is_some());
        audio.play_bgm(&track("BGM/Song.wav"));
        audio.play_sound(&sound("SE/Ding.wav"));
        assert!(!loader.started(), "no MIDI played, no SoundFont read");
        // A MIDI track that does not parse never gets as far as the SoundFont.
        std::fs::write(dir.join("BGM/Bad.mid"), b"MThd").unwrap();
        assert!(
            audio
                .player
                .library()
                .bgm_source(&track("BGM/Bad.mid"))
                .is_none()
        );
        assert!(!loader.started());
        // The first playable MIDI track starts the one-time load, once.
        assert!(
            audio
                .player
                .library()
                .bgm_source(&track("BGM/A.mid"))
                .is_some()
        );
        assert!(loader.started());
        let slot = loader.slot();
        assert!(Arc::ptr_eq(&slot, &loader.slot()), "loaded once");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_loose_soundfont_in_data_is_chosen_over_the_built_in_one() {
        let dir = std::env::temp_dir().join(format!("easywolf-midi-loose-{}", std::process::id()));
        let data = dir.join("Data");
        std::fs::create_dir_all(&data).unwrap();
        // The variable outranks every file, so the check needs it unset.
        if std::env::var_os(wolf_host::native_audio::SOUNDFONT_ENV).is_some() {
            return;
        }
        let loose = data.join("Mine.sf2");
        std::fs::write(&loose, b"").unwrap();
        assert_eq!(find_soundfont(Some(&data)), SoundFontSource::File(loose));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolves_files_relative_to_data_or_their_folder() {
        let dir = std::env::temp_dir().join(format!("easywolf-relative-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("SE")).unwrap();
        std::fs::write(dir.join("SE/System_Get2_wolf.ogg"), b"x").unwrap();
        let audio = DesktopAudio::silent(Some(dir.clone()));
        let get = dir.join("SE/System_Get2_wolf.ogg");
        assert_eq!(
            audio
                .player
                .library()
                .files
                .resolve("SE/System_Get2_wolf.ogg", "SE"),
            Some(get.clone())
        );
        assert_eq!(
            audio
                .player
                .library()
                .files
                .resolve(r"SE\System_Get2_wolf.ogg", "SE"),
            Some(get.clone())
        );
        assert_eq!(
            audio
                .player
                .library()
                .files
                .resolve("System_Get2_wolf.ogg", "SE"),
            Some(get)
        );
        assert_eq!(
            audio.player.library().files.resolve("SE/Nope.ogg", "SE"),
            None
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolves_files_ignoring_case() {
        // The game's paths come from a case-insensitive Windows disk
        // `SE/足音.OGG` finds `se/足音.ogg`, in `Data/` or in the
        // fallback folder.
        let dir = std::env::temp_dir().join(format!("easywolf-case-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("se")).unwrap();
        std::fs::create_dir_all(dir.join("BGM")).unwrap();
        std::fs::write(dir.join("se/Step.ogg"), b"x").unwrap();
        std::fs::write(dir.join("BGM/Theme.OGG"), b"x").unwrap();
        let audio = DesktopAudio::silent(Some(dir.clone()));
        let step = Some(dir.join("se/Step.ogg"));
        let same_file = |found: Option<std::path::PathBuf>, want: &Option<std::path::PathBuf>| {
            // A case-insensitive disk (NTFS, APFS) may answer with the caller's spelling:
            // the file is the same one.
            assert!(found.as_ref().is_some_and(|p| p.is_file()));
            assert_eq!(
                found.and_then(|p| p.canonicalize().ok()),
                want.as_ref().and_then(|p| p.canonicalize().ok())
            );
        };
        same_file(
            audio.player.library().files.resolve("SE/STEP.ogg", "SE"),
            &step,
        );
        same_file(
            audio.player.library().files.resolve(r"SE\step.OGG", "SE"),
            &step,
        );
        // the fallback folder
        same_file(
            audio.player.library().files.resolve("step.ogg", "SE"),
            &step,
        );
        let theme = Some(dir.join("BGM/Theme.OGG"));
        same_file(
            audio.player.library().files.resolve("bgm/theme.ogg", "BGM"),
            &theme,
        );
        assert_eq!(
            audio.player.library().files.resolve("SE/Nope.ogg", "SE"),
            None
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sample_game_sound_effects_decode() {
        let Some(dir) = sample_data() else {
            return;
        };
        let audio = DesktopAudio::silent(Some(dir));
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
        assert_eq!(audio.player.library().cached_sounds(), 4);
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
        let Some(dir) = sample_data() else {
            return;
        };
        let audio = DesktopAudio::silent(Some(dir));
        let source = audio
            .player
            .library()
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
    fn sample_game_midi_tracks_parse_and_the_town_theme_renders() {
        let Some(dir) = sample_data() else {
            return;
        };
        // Every track parses with CC #111 loop starts.
        let audio = DesktopAudio::silent(Some(dir.clone()));
        let mut tracks = 0;
        for entry in std::fs::read_dir(dir.join("BGM")).unwrap() {
            let name = entry.unwrap().file_name().into_string().unwrap();
            if is_midi(&name) {
                assert!(
                    audio
                        .player
                        .library()
                        .parse_midi(&format!("BGM/{name}"))
                        .is_some(),
                    "{name}"
                );
                tracks += 1;
            }
        }
        assert_eq!(tracks, 72);
        assert!(audio.player.library().reported().is_empty());

        // SampleMapA's track (Map Settings): one second of music.
        let Some(soundfont) = crate::midi::tests::test_soundfont() else {
            return;
        };
        let midi = audio
            .player
            .library()
            .parse_midi("BGM/Town05_Kagamiyomi.mid")
            .unwrap();
        let source = MidiSource::offline(
            Arc::new(midi),
            crate::midi::tests::loaded_slot(soundfont),
            true,
        );
        // The first bar (1 s at 120 BPM) only sets the instruments up; the
        // notes start with the CC #111 loop start at tick 960.
        let second: Vec<f32> = source.skip(44_100 * 2).take(44_100 * 2).collect();
        assert_eq!(second.len(), 44_100 * 2);
        let peak = second.iter().fold(0.0_f32, |peak, s| peak.max(s.abs()));
        assert!(peak > 0.01, "peak {peak}");
        assert!(second.iter().all(|s| s.is_finite()));
    }
}
