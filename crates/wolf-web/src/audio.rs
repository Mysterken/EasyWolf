// crates/wolf-web/src/audio.rs
//! Browser audio through the Web Audio API: sound effects and looping background
//! music and sounds from the fetched `Data` folder. Fades come from
//! [`wolf_core::AudioMixer`] as gain levels, as on the desktop.
//!
//! Ogg Vorbis is decoded in Rust with `lewton`, synchronously, into an
//! `AudioBuffer` (cached). MIDI is synthesized with `rustysynth` through a
//! SoundFont the page hands over ([`WebAudio::set_soundfont`]), in blocks
//! rendered ahead of the context's clock by [`WebAudio::pump`] each frame
//! and queued back to back.
//!
//! Browsers start an `AudioContext` suspended until the page gets a user
//! gesture; [`WebAudio::resume`] is called from those. Sound effects asked
//! for while it is suspended are dropped (they would all play at once on
//! resume); music starts when the context does.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::io::Cursor;
use std::rc::Rc;
use std::sync::Arc;

use lewton::inside_ogg::OggStreamReader;
use rustysynth::{
    MidiFile, MidiFileLoopType, MidiFileSequencer, SoundFont, Synthesizer, SynthesizerSettings,
};
use wasm_bindgen::JsValue;
use web_sys::{
    AudioBuffer, AudioBufferSourceNode, AudioContext, AudioContextState, AudioNode, AudioParam,
    AudioScheduledSourceNode, GainNode,
};
use wolf_core::{AudioEngine, BgmTrack, SoundEffect};
use wolf_host::GameFiles;
use wolf_host::files::data_path;

/// Decoded files kept; the cache is emptied when it grows past this (the
/// desktop's limit).
pub const SOUND_CACHE_LIMIT: usize = 64;
/// Seconds of MIDI music rendered ahead of the context's clock.
pub const MIDI_LOOKAHEAD: f64 = 0.3;
/// Frames of MIDI rendered per queued buffer (about 43 ms at 48 kHz).
pub const MIDI_BLOCK_FRAMES: usize = 2048;
/// Seconds between the clock and the first MIDI block, or the next one
/// after the queue ran dry (a hidden tab gets no frames).
pub const MIDI_START_LEAD: f64 = 0.05;
/// Seconds a level change ramps over: one game frame.
const LEVEL_RAMP: f64 = 1.0 / 60.0;
/// Key of the warning given when MIDI music has no SoundFont.
const NO_SOUNDFONT: &str = "<no SoundFont>";

/// Decoded audio: one sample vector per channel.
#[derive(Debug, Clone, PartialEq)]
pub struct Pcm {
    pub sample_rate: u32,
    pub channels: Vec<Vec<f32>>,
}

impl Pcm {
    /// Samples per channel.
    pub fn frames(&self) -> usize {
        self.channels.first().map_or(0, Vec::len)
    }
}

/// The Ogg Vorbis file `bytes` decoded whole; an error for bytes that are
/// not Ogg Vorbis or hold no samples.
pub fn decode_ogg(bytes: &[u8]) -> Result<Pcm, String> {
    let mut reader = OggStreamReader::new(Cursor::new(bytes)).map_err(|e| e.to_string())?;
    let sample_rate = reader.ident_hdr.audio_sample_rate;
    let mut channels = vec![Vec::new(); usize::from(reader.ident_hdr.audio_channels)];
    while let Some(packet) = reader
        .read_dec_packet_generic::<Vec<Vec<f32>>>()
        .map_err(|e| e.to_string())?
    {
        for (channel, samples) in channels.iter_mut().zip(packet) {
            channel.extend(samples);
        }
    }
    let pcm = Pcm {
        sample_rate,
        channels,
    };
    if pcm.frames() == 0 {
        return Err("no samples".to_owned());
    }
    Ok(pcm)
}

/// The MIDI file `bytes`, with CC #111 as its loop start (A6).
pub fn parse_midi(bytes: &[u8]) -> Result<MidiFile, String> {
    MidiFile::new_with_loop_type(&mut Cursor::new(bytes), MidiFileLoopType::RpgMaker)
        .map_err(|error| error.to_string())
}

/// The bytes of the file `relative` names (WOLF `\` separators allowed):
/// `Data/<relative>`, else its file name inside `Data/<fallback>/`, as the
/// desktop resolves it.
pub fn read_audio_file(files: &dyn GameFiles, relative: &str, fallback: &str) -> Option<Vec<u8>> {
    let path = data_path(relative);
    let name = path.rsplit('/').next().filter(|name| !name.is_empty())?;
    files
        .read(&path)
        .or_else(|| files.read(&format!("{fallback}/{name}")))
}

/// Starts the music `pending` waits for, when none plays: `start` is given
/// the track and answers the music, or `None` while it still cannot play, in
/// which case the track keeps waiting.
fn resume_pending<M>(
    playing: bool,
    pending: &mut Option<BgmTrack>,
    start: impl FnOnce(&BgmTrack) -> Option<M>,
) -> Option<M> {
    if playing {
        return None;
    }
    let music = start(pending.as_ref()?)?;
    *pending = None;
    Some(music)
}

/// Whether `file` is MIDI music (`.mid` / `.midi`).
pub fn is_midi(file: &str) -> bool {
    file.rsplit_once('.')
        .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("mid") || ext.eq_ignore_ascii_case("midi"))
}

/// When the next MIDI block plays: right after the one before (`next`),
/// or [`MIDI_START_LEAD`] after `now` when that time has passed.
pub fn block_start(next: f64, now: f64) -> f64 {
    if next <= now {
        now + MIDI_START_LEAD
    } else {
        next
    }
}

/// A looping MIDI track rendered block by block as stereo.
pub struct MidiRenderer {
    sequencer: MidiFileSequencer,
    sample_rate: u32,
    left: Vec<f32>,
    right: Vec<f32>,
}

impl MidiRenderer {
    /// `midi` through `soundfont` at `sample_rate` Hz, looping at its loop
    /// start.
    pub fn new(
        midi: &Arc<MidiFile>,
        soundfont: &Arc<SoundFont>,
        sample_rate: u32,
    ) -> Result<Self, String> {
        let rate = i32::try_from(sample_rate).map_err(|error| error.to_string())?;
        let synthesizer = Synthesizer::new(soundfont, &SynthesizerSettings::new(rate))
            .map_err(|error| error.to_string())?;
        let mut sequencer = MidiFileSequencer::new(synthesizer);
        sequencer.play(midi, true);
        Ok(Self {
            sequencer,
            sample_rate,
            left: vec![0.0; MIDI_BLOCK_FRAMES],
            right: vec![0.0; MIDI_BLOCK_FRAMES],
        })
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// The next [`MIDI_BLOCK_FRAMES`] frames, left and right.
    pub fn render(&mut self) -> (&[f32], &[f32]) {
        self.sequencer.render(&mut self.left, &mut self.right);
        (&self.left, &self.right)
    }
}

/// The SoundFont MIDI music plays through.
enum SoundFontState {
    /// The page is still fetching one: MIDI tracks wait, silent.
    Pending,
    Loaded(Arc<SoundFont>),
    /// None, or it failed to load: MIDI tracks are skipped.
    Missing,
}

/// A sound effect playing, so a stop can reach it.
struct Sound {
    channel: i32,
    node: AudioBufferSourceNode,
    /// Context time it ends at.
    end: f64,
}

/// MIDI blocks queued on the context.
struct MidiStream {
    renderer: MidiRenderer,
    /// Context time the next block starts at.
    next: f64,
    /// The blocks not finished yet, with their end time.
    queued: VecDeque<(AudioBufferSourceNode, f64)>,
}

/// What sounds on a music channel.
enum Voice {
    /// A decoded Ogg file, looping.
    Looped(AudioBufferSourceNode),
    Midi(Box<MidiStream>),
    /// MIDI waiting for the SoundFont.
    Waiting(Arc<MidiFile>),
}

/// A playing music channel (the BGM or one BGS channel).
struct Music {
    track: BgmTrack,
    /// The track's volume times the fade level; the channel's output.
    gain: GainNode,
    voice: Voice,
    /// No level was set since the track started: the first one is set at
    /// once instead of ramped (a fade-in starts at 0, not at full volume).
    fresh: bool,
}

impl Music {
    fn stop(self) {
        match self.voice {
            Voice::Looped(node) => {
                stop(&node);
            }
            Voice::Midi(stream) => {
                for (node, _) in &stream.queued {
                    stop(node);
                }
            }
            Voice::Waiting(_) => {}
        }
        let _ = self.gain.disconnect();
    }

    fn set_level(&mut self, context: &AudioContext, level: f32) {
        let value = self.track.volume * level;
        let gain = self.gain.gain();
        if std::mem::take(&mut self.fresh) {
            gain.set_value(value);
        } else {
            ramp(&gain, value, context.current_time());
        }
    }
}

/// Stops `node` now (an error, for a node that ended, is of no interest).
fn stop(node: &AudioScheduledSourceNode) {
    let _ = node.stop();
}

/// Moves `param` linearly to `value` over [`LEVEL_RAMP`] from `now`.
fn ramp(param: &AudioParam, value: f32, now: f64) {
    let _ = param.cancel_scheduled_values(now);
    let _ = param.set_value_at_time(param.value(), now);
    let _ = param.linear_ramp_to_value_at_time(value, now + LEVEL_RAMP);
}

struct Inner {
    /// `None` when the browser has no Web Audio: every call is a no-op.
    context: Option<AudioContext>,
    files: Option<Rc<dyn GameFiles>>,
    /// Decoded files by name as asked; `None` for those that failed (tried
    /// once).
    buffers: RefCell<HashMap<String, Option<AudioBuffer>>>,
    midis: RefCell<HashMap<String, Option<Arc<MidiFile>>>>,
    sounds: RefCell<Vec<Sound>>,
    bgm: RefCell<Option<Music>>,
    /// The BGM asked for while its file was still downloading; started by
    /// [`WebAudio::pump`] once it can be read.
    pending_bgm: RefCell<Option<BgmTrack>>,
    bgs: RefCell<BTreeMap<i32, Music>>,
    soundfont: RefCell<SoundFontState>,
    /// Warnings already given, so each is given once.
    reported: RefCell<HashSet<String>>,
}

/// Plays audio on the page's `AudioContext`. Clones share it: the engine
/// owns one, the page keeps another to resume it and pump MIDI.
#[derive(Clone)]
pub struct WebAudio {
    inner: Rc<Inner>,
}

impl WebAudio {
    /// Creates the page's `AudioContext` (suspended until
    /// [`Self::resume`]) over the `Data` folder `files`; without Web Audio,
    /// warns and stays silent. MIDI waits for [`Self::set_soundfont`] or
    /// [`Self::soundfont_missing`].
    pub fn new(files: Option<Rc<dyn GameFiles>>) -> Self {
        let context = AudioContext::new()
            .map_err(|error| warn(&format!("no Web Audio ({error:?}); running silent")))
            .ok();
        Self {
            inner: Rc::new(Inner {
                context,
                files,
                buffers: RefCell::default(),
                midis: RefCell::default(),
                sounds: RefCell::default(),
                bgm: RefCell::default(),
                pending_bgm: RefCell::default(),
                bgs: RefCell::default(),
                soundfont: RefCell::new(SoundFontState::Pending),
                reported: RefCell::default(),
            }),
        }
    }

    /// Resumes the context; call from a user gesture (key, click, touch),
    /// which browsers require before audio plays.
    pub fn resume(&self) {
        if let Some(context) = &self.inner.context
            && !matches!(
                context.state(),
                AudioContextState::Running | AudioContextState::Closed
            )
        {
            let _ = context.resume();
        }
    }

    /// Ends the game's audio: every sound and track stops and the context
    /// closes, so a page that starts another game does not pile up
    /// contexts (browsers allow only a few). Later calls play nothing.
    pub fn shutdown(&self) {
        self.stop_sounds(None);
        self.stop_bgm();
        let channels: Vec<i32> = self.inner.bgs.borrow().keys().copied().collect();
        for channel in channels {
            self.stop_bgs(channel);
        }
        *self.inner.soundfont.borrow_mut() = SoundFontState::Missing;
        if let Some(context) = &self.inner.context {
            let _ = context.close();
        }
    }

    /// Loads the SoundFont `bytes` for MIDI music; waiting tracks start.
    /// A SoundFont that does not parse is warned of, and MIDI stays
    /// silent.
    pub fn set_soundfont(&self, bytes: &[u8]) {
        match SoundFont::new(&mut Cursor::new(bytes)) {
            Ok(soundfont) => {
                *self.inner.soundfont.borrow_mut() = SoundFontState::Loaded(Arc::new(soundfont));
                self.pump();
            }
            Err(error) => {
                self.warn_once(
                    NO_SOUNDFONT,
                    &format!("cannot load the SoundFont: {error}; MIDI music is skipped"),
                );
                self.soundfont_missing();
            }
        }
    }

    /// There is no SoundFont: MIDI music is skipped, with one warning.
    pub fn soundfont_missing(&self) {
        *self.inner.soundfont.borrow_mut() = SoundFontState::Missing;
        let inner = &self.inner;
        let waiting = |music: &Music| matches!(music.voice, Voice::Waiting(_));
        let bgm_waits = inner.bgm.borrow().as_ref().is_some_and(waiting);
        if bgm_waits {
            self.warn_no_soundfont();
            let music = inner.bgm.borrow_mut().take();
            if let Some(music) = music {
                music.stop();
            }
        }
        let waiting_bgs: Vec<i32> = inner
            .bgs
            .borrow()
            .iter()
            .filter(|(_, music)| waiting(music))
            .map(|(&channel, _)| channel)
            .collect();
        for channel in waiting_bgs {
            self.warn_no_soundfont();
            let music = inner.bgs.borrow_mut().remove(&channel);
            if let Some(music) = music {
                music.stop();
            }
        }
    }

    /// Queues MIDI music up to [`MIDI_LOOKAHEAD`] ahead of the clock, and
    /// starts tracks that waited for the SoundFont. Call once a frame.
    pub fn pump(&self) {
        let Some(context) = &self.inner.context else {
            return;
        };
        self.resume_pending_bgm();
        let soundfont = match &*self.inner.soundfont.borrow() {
            SoundFontState::Loaded(soundfont) => Some(Arc::clone(soundfont)),
            SoundFontState::Pending | SoundFontState::Missing => None,
        };
        let mut bgm = self.inner.bgm.borrow_mut();
        let mut bgs = self.inner.bgs.borrow_mut();
        for music in bgm.iter_mut().chain(bgs.values_mut()) {
            if let Err(error) = pump_music(context, music, soundfont.as_ref()) {
                self.report(&music.track.file, &format!("{error:?}"));
            }
        }
    }

    /// Starts the BGM that waited for its file, once nothing else plays.
    fn resume_pending_bgm(&self) {
        let playing = self.inner.bgm.borrow().is_some();
        let mut pending = self.inner.pending_bgm.take();
        let music = resume_pending(playing, &mut pending, |track| self.start_music(track));
        *self.inner.pending_bgm.borrow_mut() = pending;
        if music.is_some() {
            *self.inner.bgm.borrow_mut() = music;
        }
    }

    /// Whether the file `relative` (or its namesake in `fallback`) is in the
    /// game's archive and not fetched yet: asking again later may find it.
    fn is_pending(&self, relative: &str, fallback: &str) -> bool {
        let path = data_path(relative);
        let Some(name) = path.rsplit('/').next().filter(|name| !name.is_empty()) else {
            return false;
        };
        self.inner.files.as_deref().is_some_and(|files| {
            files.is_pending(&path) || files.is_pending(&format!("{fallback}/{name}"))
        })
    }

    /// The decoded file `relative` as a buffer, or `None` (reported once)
    /// when it is missing or not Ogg Vorbis.
    fn buffer(
        &self,
        context: &AudioContext,
        relative: &str,
        fallback: &str,
    ) -> Option<AudioBuffer> {
        if let Some(buffer) = self.inner.buffers.borrow().get(relative) {
            return buffer.clone();
        }
        let buffer = self
            .bytes(relative, fallback)
            .and_then(|bytes| {
                decode_ogg(&bytes)
                    .map_err(|error| self.report(relative, &error))
                    .ok()
            })
            .and_then(|pcm| {
                audio_buffer(context, &pcm)
                    .map_err(|error| self.report(relative, &format!("{error:?}")))
                    .ok()
            });
        // A file still downloading is not given up on.
        if buffer.is_none() && self.is_pending(relative, fallback) {
            return None;
        }
        let mut buffers = self.inner.buffers.borrow_mut();
        if buffers.len() >= SOUND_CACHE_LIMIT {
            buffers.clear();
        }
        buffers.insert(relative.to_owned(), buffer.clone());
        buffer
    }

    /// The MIDI file `relative`, parsed once.
    fn midi(&self, relative: &str) -> Option<Arc<MidiFile>> {
        if let Some(midi) = self.inner.midis.borrow().get(relative) {
            return midi.clone();
        }
        let midi = self.bytes(relative, "BGM").and_then(|bytes| {
            parse_midi(&bytes)
                .map(Arc::new)
                .map_err(|error| self.report(relative, &error))
                .ok()
        });
        if midi.is_none() && self.is_pending(relative, "BGM") {
            return None;
        }
        let mut midis = self.inner.midis.borrow_mut();
        if midis.len() >= SOUND_CACHE_LIMIT {
            midis.clear();
        }
        midis.insert(relative.to_owned(), midi.clone());
        midi
    }

    fn bytes(&self, relative: &str, fallback: &str) -> Option<Vec<u8>> {
        let bytes = self
            .inner
            .files
            .as_deref()
            .and_then(|files| read_audio_file(files, relative, fallback));
        if bytes.is_none() && !self.is_pending(relative, fallback) {
            self.report(relative, "file not found");
        }
        bytes
    }

    /// `track` started on a new gain node, or `None` (reported once) when
    /// it cannot play.
    fn start_music(&self, track: &BgmTrack) -> Option<Music> {
        let context = self.inner.context.as_ref()?;
        let midi = is_midi(&track.file);
        let voice = if midi {
            let file = self.midi(&track.file)?;
            if matches!(*self.inner.soundfont.borrow(), SoundFontState::Missing) {
                self.warn_no_soundfont();
                return None;
            }
            Voice::Waiting(file)
        } else {
            let buffer = self.buffer(context, &track.file, "BGM")?;
            let node = context.create_buffer_source().ok()?;
            node.set_buffer(Some(&buffer));
            node.set_loop(true);
            Voice::Looped(node)
        };
        let gain = context.create_gain().ok()?;
        gain.gain().set_value(track.volume);
        // MIDI ignores the pan (the editor: "Invalid for MIDI").
        let pan = if midi { 0.0 } else { track.pan };
        if let Err(error) = connect_out(context, &gain, pan) {
            self.report(&track.file, &format!("{error:?}"));
            return None;
        }
        let music = Music {
            track: track.clone(),
            gain,
            voice,
            fresh: true,
        };
        if let Voice::Looped(node) = &music.voice {
            node.playback_rate().set_value(track.pitch);
            let started = node
                .connect_with_audio_node(&music.gain)
                .and_then(|_| node.start_with_when_and_grain_offset(0.0, start_offset(track)));
            if let Err(error) = started {
                self.report(&track.file, &format!("{error:?}"));
                music.stop();
                return None;
            }
        }
        Some(music)
    }

    fn report(&self, file: &str, reason: &str) {
        self.warn_once(file, &format!("cannot play {file}: {reason}"));
    }

    fn warn_no_soundfont(&self) {
        self.warn_once(
            NO_SOUNDFONT,
            "no SoundFont; MIDI music is skipped (put one at game/soundfont.sf2 or name it \
             with ?soundfont=URL)",
        );
    }

    fn warn_once(&self, key: &str, message: &str) {
        if self.inner.reported.borrow_mut().insert(key.to_owned()) {
            warn(message);
        }
    }

    /// The context, when it is running; sounds asked for otherwise are
    /// dropped.
    fn running_context(&self) -> Option<&AudioContext> {
        self.inner
            .context
            .as_ref()
            .filter(|context| context.state() == AudioContextState::Running)
    }
}

/// Where `track` starts in its file, in seconds (`start` is in ms).
fn start_offset(track: &BgmTrack) -> f64 {
    f64::from(track.start.max(0)) / 1000.0
}

/// Starts MIDI that waited for the SoundFont and tops up its queue.
fn pump_music(
    context: &AudioContext,
    music: &mut Music,
    soundfont: Option<&Arc<SoundFont>>,
) -> Result<(), JsValue> {
    if let (Voice::Waiting(midi), Some(soundfont)) = (&music.voice, soundfont) {
        // The context's own rate, so blocks need no resampling.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let rate = context.sample_rate().round() as u32;
        let renderer = MidiRenderer::new(midi, soundfont, rate).map_err(JsValue::from)?;
        music.voice = Voice::Midi(Box::new(MidiStream {
            renderer,
            next: 0.0,
            queued: VecDeque::new(),
        }));
    }
    let Voice::Midi(stream) = &mut music.voice else {
        return Ok(());
    };
    let now = context.current_time();
    while stream.queued.front().is_some_and(|&(_, end)| end <= now) {
        stream.queued.pop_front();
    }
    stream.next = block_start(stream.next, now);
    let pitch = f64::from(music.track.pitch.max(0.01));
    let rate = stream.renderer.sample_rate();
    while stream.next < now + MIDI_LOOKAHEAD {
        let (left, right) = stream.renderer.render();
        let pcm = Pcm {
            sample_rate: rate,
            channels: vec![left.to_vec(), right.to_vec()],
        };
        let buffer = audio_buffer(context, &pcm)?;
        let node = context.create_buffer_source()?;
        node.set_buffer(Some(&buffer));
        node.playback_rate().set_value(music.track.pitch);
        node.connect_with_audio_node(&music.gain)?;
        node.start_with_when(stream.next)?;
        let end = stream.next + buffer.duration() / pitch;
        stream.queued.push_back((node, end));
        stream.next = end;
    }
    Ok(())
}

/// `pcm` as an `AudioBuffer` of `context`.
fn audio_buffer(context: &AudioContext, pcm: &Pcm) -> Result<AudioBuffer, JsValue> {
    let channels = u32::try_from(pcm.channels.len()).map_err(|e| e.to_string())?;
    let frames = u32::try_from(pcm.frames()).map_err(|e| e.to_string())?;
    // Sample rates are at most 192 kHz, exact in f32.
    #[allow(clippy::cast_precision_loss)]
    let rate = pcm.sample_rate as f32;
    let buffer = context.create_buffer(channels, frames, rate)?;
    for (index, samples) in (0_i32..).zip(&pcm.channels) {
        buffer.copy_to_channel(samples, index)?;
    }
    Ok(buffer)
}

/// Connects `node` to the speakers, through a stereo panner when `pan`
/// (`-1.0` left .. `1.0` right) is not centered.
fn connect_out(context: &AudioContext, node: &AudioNode, pan: f32) -> Result<(), JsValue> {
    let destination = context.destination();
    if pan == 0.0 {
        node.connect_with_audio_node(&destination)?;
        return Ok(());
    }
    let panner = context.create_stereo_panner()?;
    panner.pan().set_value(pan.clamp(-1.0, 1.0));
    node.connect_with_audio_node(&panner)?;
    panner.connect_with_audio_node(&destination)?;
    Ok(())
}

/// Logs `message` as a console warning.
pub fn warn(message: &str) {
    web_sys::console::warn_1(&JsValue::from_str(&format!("EasyWolf: {message}")));
}

impl AudioEngine for WebAudio {
    fn active_sounds(&self) -> usize {
        let Some(context) = &self.inner.context else {
            return 0;
        };
        let now = context.current_time();
        self.inner
            .sounds
            .borrow()
            .iter()
            .filter(|sound| sound.end > now)
            .count()
    }

    fn play_sound(&self, sound: &SoundEffect) {
        let Some(context) = self.running_context() else {
            return;
        };
        let Some(buffer) = self.buffer(context, &sound.file, "SE") else {
            return;
        };
        let played = (|| -> Result<AudioBufferSourceNode, JsValue> {
            let node = context.create_buffer_source()?;
            node.set_buffer(Some(&buffer));
            node.playback_rate().set_value(sound.pitch);
            let gain = context.create_gain()?;
            gain.gain().set_value(sound.volume);
            node.connect_with_audio_node(&gain)?;
            connect_out(context, &gain, sound.pan)?;
            node.start()?;
            Ok(node)
        })();
        match played {
            Ok(node) => {
                let now = context.current_time();
                let end = now + buffer.duration() / f64::from(sound.pitch.max(0.01));
                let mut sounds = self.inner.sounds.borrow_mut();
                sounds.retain(|sound| sound.end > now);
                sounds.push(Sound {
                    channel: sound.channel,
                    node,
                    end,
                });
            }
            Err(error) => self.report(&sound.file, &format!("{error:?}")),
        }
    }

    fn play_bgm(&self, bgm: &BgmTrack) {
        self.stop_bgm();
        let music = self.start_music(bgm);
        // A track whose file is still downloading starts when it is here.
        if music.is_none() && self.is_pending(&bgm.file, "BGM") {
            *self.inner.pending_bgm.borrow_mut() = Some(bgm.clone());
        }
        *self.inner.bgm.borrow_mut() = music;
        self.pump();
    }

    fn stop_bgm(&self) {
        self.inner.pending_bgm.borrow_mut().take();
        let music = self.inner.bgm.borrow_mut().take();
        if let Some(music) = music {
            music.stop();
        }
    }

    fn set_bgm_level(&self, level: f32) {
        if let Some(context) = &self.inner.context
            && let Some(music) = self.inner.bgm.borrow_mut().as_mut()
        {
            music.set_level(context, level);
        }
    }

    fn play_bgs(&self, channel: i32, bgs: &BgmTrack) {
        self.stop_bgs(channel);
        if let Some(music) = self.start_music(bgs) {
            self.inner.bgs.borrow_mut().insert(channel, music);
            self.pump();
        }
    }

    fn set_bgs_level(&self, channel: i32, level: f32) {
        if let Some(context) = &self.inner.context
            && let Some(music) = self.inner.bgs.borrow_mut().get_mut(&channel)
        {
            music.set_level(context, level);
        }
    }

    fn stop_bgs(&self, channel: i32) {
        let music = self.inner.bgs.borrow_mut().remove(&channel);
        if let Some(music) = music {
            music.stop();
        }
    }

    fn stop_sounds(&self, channel: Option<i32>) {
        self.inner.sounds.borrow_mut().retain(|sound| {
            let named = channel.is_none_or(|channel| channel == sound.channel);
            if named {
                stop(&sound.node);
            }
            !named
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use std::path::PathBuf;
    use wolf_host::MemoryFiles;

    fn sample_data() -> Option<PathBuf> {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.targets/wolf_game/Data");
        if dir.is_dir() {
            Some(dir)
        } else {
            eprintln!("skipped: {} not found", dir.display());
            None
        }
    }

    #[test]
    fn audio_files_resolve_like_the_desktop() {
        let mut files = MemoryFiles::new();
        files.insert("SE/Get.ogg", b"get".to_vec());
        files.insert("BGM/Town.mid", b"town".to_vec());
        let read = |relative, fallback| read_audio_file(&files, relative, fallback);
        assert_eq!(read("SE/Get.ogg", "SE").as_deref(), Some(&b"get"[..]));
        assert_eq!(read(r"SE\Get.ogg", "SE").as_deref(), Some(&b"get"[..]));
        // A bare name, or another folder: its name inside the fallback.
        assert_eq!(read("Get.ogg", "SE").as_deref(), Some(&b"get"[..]));
        assert_eq!(read("Old/Town.mid", "BGM").as_deref(), Some(&b"town"[..]));
        assert_eq!(read("Get.ogg", "BGM"), None);
        assert_eq!(read("SE/", "SE"), None);
        assert_eq!(read("", "SE"), None);
    }

    #[test]
    fn midi_files_are_told_by_extension() {
        for midi in ["BGM/a.mid", "a.MID", r"BGM\b.midi"] {
            assert!(is_midi(midi), "{midi}");
        }
        for other in ["BGM/a.ogg", "mid", "BGM.mid/a.ogg", "a.mi"] {
            assert!(!is_midi(other), "{other}");
        }
    }

    #[test]
    fn midi_blocks_follow_each_other_or_restart_after_a_stall() {
        // Back to back while ahead of the clock.
        assert_eq!(block_start(1.25, 1.0), 1.25);
        // Behind it (or exactly on it): a short lead after now.
        assert_eq!(block_start(0.0, 0.0), MIDI_START_LEAD);
        assert_eq!(block_start(0.5, 3.0), 3.0 + MIDI_START_LEAD);
    }

    #[test]
    fn bad_files_do_not_decode() {
        assert!(decode_ogg(b"not vorbis").is_err());
        assert!(decode_ogg(b"").is_err());
        assert!(parse_midi(b"MThd").is_err());
    }

    #[test]
    fn sample_game_sound_effects_decode() {
        let Some(dir) = sample_data() else {
            return;
        };
        for file in [
            "SE/System_Get2_wolf.ogg",
            "SE/Effect_Bomb1_panop.ogg",
            "SystemFile/SE_Enter.ogg",
            "SystemFile/SE_Cursor.ogg",
        ] {
            let bytes = std::fs::read(dir.join(file)).unwrap();
            let pcm = decode_ogg(&bytes).unwrap_or_else(|error| panic!("{file}: {error}"));
            assert!(pcm.sample_rate > 0, "{file}");
            assert!(matches!(pcm.channels.len(), 1 | 2), "{file}");
            assert!(pcm.frames() > 1000, "{file}");
            assert!(
                pcm.channels.iter().all(|c| c.len() == pcm.frames()),
                "{file}: channels of one length"
            );
            assert!(
                pcm.channels
                    .iter()
                    .flatten()
                    .all(|s| s.is_finite() && s.abs() <= 2.0),
                "{file}"
            );
        }
    }

    #[test]
    fn sample_game_midi_renders_through_a_soundfont() {
        let Some(dir) = sample_data() else {
            return;
        };
        let bytes = std::fs::read(dir.join("BGM/Town05_Kagamiyomi.mid")).unwrap();
        let midi = Arc::new(parse_midi(&bytes).unwrap());
        let soundfont = [
            "/usr/share/sounds/sf2/default-GM.sf2",
            "/usr/share/sounds/sf2/FluidR3_GM.sf2",
        ]
        .into_iter()
        .find_map(|path| std::fs::read(path).ok());
        let Some(soundfont) = soundfont else {
            eprintln!("skipped: no system SoundFont");
            return;
        };
        let soundfont = Arc::new(SoundFont::new(&mut Cursor::new(soundfont)).unwrap());
        let mut renderer = MidiRenderer::new(&midi, &soundfont, 48_000).unwrap();
        assert_eq!(renderer.sample_rate(), 48_000);
        // Two seconds: the first bar only sets the instruments up, the
        // notes start at its CC #111 loop start (tick 960, 1 s).
        let mut peak = 0.0_f32;
        for _ in 0..2 * 48_000 / MIDI_BLOCK_FRAMES {
            let (left, right) = renderer.render();
            assert_eq!(
                (left.len(), right.len()),
                (MIDI_BLOCK_FRAMES, MIDI_BLOCK_FRAMES)
            );
            assert!(left.iter().chain(right).all(|s| s.is_finite()));
            peak = left
                .iter()
                .chain(right)
                .fold(peak, |peak, s| peak.max(s.abs()));
        }
        assert!(peak > 0.01, "peak {peak}");
    }

    fn track(file: &str) -> BgmTrack {
        BgmTrack::from_percents(file.to_owned(), 100, 100)
    }

    #[test]
    fn a_track_waiting_for_its_file_starts_when_the_file_can_be_read() {
        let mut pending = Some(track("BGM/Late.mid"));
        // The file is not here yet: nothing starts, the track keeps waiting.
        assert_eq!(resume_pending(false, &mut pending, |_| None::<u8>), None);
        assert_eq!(pending, Some(track("BGM/Late.mid")));
        // It arrived: the track starts and stops waiting.
        let started = resume_pending(false, &mut pending, |track| {
            assert_eq!(track.file, "BGM/Late.mid");
            Some(7)
        });
        assert_eq!(started, Some(7));
        assert_eq!(pending, None);
    }

    #[test]
    fn a_track_waiting_does_not_start_over_one_playing() {
        let mut pending = Some(track("BGM/Late.mid"));
        let started = resume_pending(true, &mut pending, |_| -> Option<u8> {
            panic!("a track is playing")
        });
        assert_eq!(started, None);
        assert_eq!(pending, Some(track("BGM/Late.mid")));
    }

    #[test]
    fn nothing_starts_when_no_track_waits() {
        let mut pending = None;
        let started = resume_pending(false, &mut pending, |_| -> Option<u8> {
            panic!("nothing waits")
        });
        assert_eq!(started, None);
    }
}
