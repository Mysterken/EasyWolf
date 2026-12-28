//! Video pictures: an `.ogv`, `.mp4` or `.avi` file shown as a picture plays
//! as a video, one video frame per 1/60 s engine frame at normal speed, under
//! the picture's playback controls (command 290 types 18 to 20: speed and
//! pause, seek, volume); a video's sound track plays through the audio engine.
//! A picture naming any other movie, or a video that cannot be decoded, stays
//! the transparent stand-in [`is_video_file`](super::is_video_file) describes.
//!
//! A frame is shown as a texture. While the GPU draws the frames, a 4:2:0
//! video hands over its planes instead, which the renderer converts to RGB as
//! it draws them; the picture's texture then keeps only the video's size, and
//! its pixels are converted when something on the CPU reads them
//! (`sync_video_textures`).

#[cfg(not(target_arch = "wasm32"))]
use super::video_worker::{AsyncVideoPlayer, Poll};
use super::*;
use std::sync::Arc;
use wolf_core::picture_effect::VideoPlayback;
use wolf_core::{VideoAudio, VideoAudioClip, VideoAudioState};
use wolf_render::{TextureStream, YuvFrame, yuv};
use wolf_video::{DecodedVideoAudio, Video, VideoPlayer};

/// System variable holding the game's sound effect volume in percent, which scales the volume
/// of a video's own sound.
const SYSVAR_SE_VOLUME: u32 = 102;

/// Whether `file` names a movie the host plays: the formats [`Video::open`] decodes.
pub(super) fn is_playable_video_file(file: &str) -> bool {
    file.rsplit_once('.').is_some_and(|(_, extension)| {
        ["ogv", "mp4", "avi"]
            .iter()
            .any(|playable| extension.eq_ignore_ascii_case(playable))
    })
}

/// The sound track `pcm` as the clip the audio engine plays; the samples are copied once.
pub(super) fn audio_clip(pcm: &DecodedVideoAudio) -> VideoAudioClip {
    VideoAudioClip {
        sample_rate: pcm.sample_rate,
        channels: pcm.channels,
        samples: Arc::from(pcm.samples.as_slice()),
    }
}

/// A percentage as a factor, `0.0` below zero and `max_percent / 100` at most.
fn factor(percent: i32, max_percent: i32) -> f32 {
    let clamped = percent.clamp(0, max_percent.min(i32::from(u16::MAX)));
    f32::from(u16::try_from(clamped).unwrap_or(0)) / 100.0
}

/// How the sound of a video plays under the picture's `playback` controls and the game's sound
/// effect volume `se_percent`.
fn audio_state(playback: VideoPlayback, se_percent: i32) -> VideoAudioState {
    VideoAudioState {
        paused: !playback.playing,
        // A paused video keeps no speed of its own; its sound resumes at the normal one.
        speed: if playback.speed_pct > 0 {
            factor(playback.speed_pct, i32::MAX)
        } else {
            1.0
        },
        volume: factor(playback.volume_pct, 100) * factor(se_percent, 100),
    }
}

/// What a picture asks of its video in one engine frame.
#[derive(Debug, Clone, Copy)]
struct VideoRequest {
    /// The playback controls of command 290 types 18 and 20.
    playback: VideoPlayback,
    /// A seek of command 290 type 19, in milliseconds, not carried out yet.
    seek_ms: Option<i32>,
}

/// The units of a video's clock in a millisecond ([`VideoPlayer::clock_units`]).
const CLOCK_UNITS_PER_MS: u64 = 6000;

/// Whether a video repeats: Game.exe loops the files named `..._loop.ext`.
fn loops(file: &str) -> bool {
    file.contains("_loop.") || file.contains("_LOOP.")
}

/// What command 124 reports about a video before it plays.
#[derive(Debug, Clone, Copy)]
pub(super) struct VideoMeta {
    /// Width and height of the picture, in pixels.
    pub(super) size: (u32, u32),
    /// The length, in milliseconds.
    pub(super) duration_ms: i32,
}

/// Opens the video `file` of the game's files, if it is a Theora video.
fn open_video(files: &dyn GameFiles, file: &str) -> Option<Video> {
    Video::open(&files.read(&data_path(file))?).ok()
}

/// The size and length of the video `file`, `None` when it is no video.
pub(super) fn probe_video(files: &dyn GameFiles, file: &str) -> Option<VideoMeta> {
    let video = open_video(files, file)?;
    Some(VideoMeta {
        size: (video.info().width, video.info().height),
        duration_ms: i32::try_from(video.duration_ms()).unwrap_or(i32::MAX),
    })
}

/// The most pixel buffers a [`FramePool`] holds: a worker's frames ahead, the one shown and the
/// one being decoded.
const SPARE_FRAMES: usize = 6;

/// A decoded video frame as it is handed on to be shown.
pub(super) enum VideoFrame {
    /// RGBA pixels.
    Rgba(Texture),
    /// 4:2:0 planes, for the GPU renderer to convert.
    Planar(YuvFrame),
}

/// Drops the oldest of `buffers` when another one would exceed [`SPARE_FRAMES`].
fn keep_spare<T>(buffers: &mut Vec<Vec<T>>, buffer: Vec<T>) {
    if buffers.len() >= SPARE_FRAMES {
        buffers.remove(0);
    }
    buffers.push(buffer);
}

/// The first of `buffers` holding `len` elements without growing, emptied, or a new one.
fn take_spare<T>(buffers: &mut Vec<Vec<T>>, len: usize) -> Vec<T> {
    match buffers.iter().position(|buffer| buffer.capacity() >= len) {
        Some(at) => {
            let mut buffer = buffers.remove(at);
            buffer.clear();
            buffer
        }
        None => Vec::with_capacity(len),
    }
}

/// Pixel and plane buffers of video frames no longer shown, refilled for the next ones, so that
/// steady playback allocates none.
#[derive(Default)]
pub(super) struct FramePool {
    colors: Vec<Vec<Color>>,
    planes: Vec<Vec<u8>>,
}

impl FramePool {
    /// Keeps the pixel buffer of `texture`, dropping the oldest one kept when full.
    pub(super) fn recycle(&mut self, texture: Texture) {
        keep_spare(&mut self.colors, texture.pixels);
    }

    /// Keeps the plane buffer `planes`, dropping the oldest one kept when full.
    pub(super) fn recycle_planes(&mut self, planes: Vec<u8>) {
        keep_spare(&mut self.planes, planes);
    }

    /// Keeps the buffer of `frame`.
    pub(super) fn recycle_frame(&mut self, frame: VideoFrame) {
        match frame {
            VideoFrame::Rgba(texture) => self.recycle(texture),
            VideoFrame::Planar(planar) => self.recycle_planes(planar.into_planes()),
        }
    }

    /// How many pixel buffers are kept.
    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.colors.len()
    }

    /// How many plane buffers are kept.
    #[cfg(all(test, feature = "gpu"))]
    pub(super) fn planes_len(&self) -> usize {
        self.planes.len()
    }

    /// An empty buffer for `len` colors, a recycled one when one is large enough.
    pub(super) fn take(&mut self, len: usize) -> Vec<Color> {
        take_spare(&mut self.colors, len)
    }

    /// An empty buffer for `len` bytes of planes, a recycled one when one is large enough.
    pub(super) fn take_planes(&mut self, len: usize) -> Vec<u8> {
        take_spare(&mut self.planes, len)
    }
}

/// A texture of the top-down RGBA bytes `rgba` of a `size` video frame, held in `buffer`. An
/// `opaque` frame is not searched for transparent pixels.
pub(super) fn video_texture(
    (width, height): (u32, u32),
    rgba: &[u8],
    opaque: bool,
    mut buffer: Vec<Color>,
) -> Option<Texture> {
    buffer.clear();
    buffer.extend_from_slice(bytemuck::cast_slice::<u8, Color>(rgba));
    if opaque {
        Texture::from_opaque_rgba(width, height, buffer).ok()
    } else {
        Texture::from_rgba(width, height, buffer).ok()
    }
}

/// The picture the player shows now: its planes when `planar` and the video has them, otherwise
/// a texture.
fn player_frame(
    player: &mut VideoPlayer,
    spare: &mut FramePool,
    planar: bool,
) -> Option<VideoFrame> {
    let (width, height) = player.size();
    if planar {
        let buffer = spare.take_planes(yuv::packed_len(width, height));
        match player.planar(buffer) {
            Ok(frame) => return Some(VideoFrame::Planar(frame)),
            Err(buffer) => spare.recycle_planes(buffer),
        }
    }
    let opaque = player.is_opaque();
    let rgba = player.rgba()?;
    video_texture((width, height), rgba, opaque, spare.take(rgba.len() / 4)).map(VideoFrame::Rgba)
}

/// Where the frames of a video are decoded.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) enum VideoDecodeMode {
    /// In the engine step: deterministic, what tests and replays use.
    #[default]
    Sync,
    /// On a worker thread per video, ahead of the engine clock.
    Async,
}

/// The planes a video shows.
pub(super) struct PlanarPicture {
    pub(super) frame: YuvFrame,
    /// Whether the picture's texture still holds something else than `frame`.
    stale: bool,
}

/// The videos playing as pictures.
#[derive(Default)]
pub(super) struct Videos {
    /// A player per file shown now.
    players: HashMap<String, VideoPlayer>,
    /// Where new videos are decoded.
    pub(super) mode: VideoDecodeMode,
    /// A player per file shown now, decoded by a worker thread.
    #[cfg(not(target_arch = "wasm32"))]
    async_players: HashMap<String, AsyncVideoPlayer>,
    /// Buffers of frames the engine-decoded players no longer show.
    spare: FramePool,
    /// The texture stream of each file that has played, kept when it stops so that playing it
    /// again takes the same place in VRAM.
    streams: HashMap<String, TextureStream>,
    /// The planes of the frame each video shows, for those shown by the GPU from planes.
    pub(super) planes: HashMap<String, PlanarPicture>,
    /// Files that are no playable video: they keep the stand-in.
    unplayable: HashSet<String>,
    /// The videos whose sound track has been looked for (whether or not they have one).
    audio_probed: HashSet<String>,
    /// What the audio engine was last told about the sound of each video that has one.
    audio: HashMap<String, VideoAudioState>,
    /// Each player's position in milliseconds, which the picture metrics of
    /// command 124 read.
    pub(super) positions: Rc<RefCell<HashMap<String, i32>>>,
}

impl Videos {
    /// Whether no video plays.
    fn is_idle(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        if !self.async_players.is_empty() {
            return false;
        }
        self.players.is_empty()
    }

    /// The files of the videos playing.
    fn playing(&self) -> Vec<String> {
        #[cfg(not(target_arch = "wasm32"))]
        let async_files = self.async_players.keys();
        #[cfg(target_arch = "wasm32")]
        let async_files = std::iter::empty::<&String>();
        self.players.keys().chain(async_files).cloned().collect()
    }

    /// Whether `file` plays or cannot play.
    fn knows(&self, file: &str) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        if self.async_players.contains_key(file) {
            return true;
        }
        self.players.contains_key(file) || self.unplayable.contains(file)
    }

    /// Stops the video `file`, and its sound on `audio`.
    fn stop(&mut self, file: &str, audio: &dyn AudioEngine) {
        self.players.remove(file);
        #[cfg(not(target_arch = "wasm32"))]
        self.async_players.remove(file);
        self.planes.remove(file);
        self.positions.borrow_mut().remove(file);
        if self.is_idle() {
            self.spare = FramePool::default();
        }
        self.audio_probed.remove(file);
        if self.audio.remove(file).is_some() {
            audio.stop_video_audio(file);
        }
    }

    /// Stops the sound of every video on `audio`, which is about to be replaced; the videos play
    /// on, and a track the engine decoded itself starts again on the next engine frame.
    pub(super) fn silence(&mut self, audio: &dyn AudioEngine) {
        for (file, _) in self.audio.drain() {
            audio.stop_video_audio(&file);
        }
        self.audio_probed.clear();
    }

    /// Where each video is, in 1/6000 ms, by file name.
    pub(super) fn places(&self) -> Vec<(String, u64)> {
        let units = |units: u128| u64::try_from(units).unwrap_or(u64::MAX);
        let mut places: Vec<(String, u64)> = self
            .players
            .iter()
            .map(|(file, player)| (file.clone(), units(player.clock_units())))
            .collect();
        #[cfg(not(target_arch = "wasm32"))]
        {
            // A worker's player tells its position in whole milliseconds.
            let positions = self.positions.borrow();
            places.extend(self.async_players.keys().filter_map(|file| {
                let ms = u64::try_from(*positions.get(file)?).unwrap_or(0);
                Some((file.clone(), ms.saturating_mul(CLOCK_UNITS_PER_MS)))
            }));
        }
        places.sort();
        places
    }

    /// The sound track of the playing video `file`, once, when it has one.
    fn take_clip(&mut self, file: &str) -> Option<VideoAudioClip> {
        if let Some(player) = self.players.get(file) {
            return player.audio_pcm().map(audio_clip);
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(player) = self.async_players.get_mut(file) {
            return player.take_audio();
        }
        None
    }

    /// Starts the video of `bytes` on a worker thread; gives it back when no thread starts.
    #[cfg(not(target_arch = "wasm32"))]
    fn start_async(&mut self, file: &str, bytes: Vec<u8>, planar: bool) -> Result<(), Vec<u8>> {
        let bytes = Arc::new(bytes);
        match AsyncVideoPlayer::spawn(file, Arc::clone(&bytes), loops(file), planar) {
            Ok(player) => {
                self.async_players.insert(file.to_owned(), player);
                Ok(())
            }
            Err(_) => Err(Arc::try_unwrap(bytes).unwrap_or_default()),
        }
    }

    /// The worker-decoded player of `file`.
    #[cfg(test)]
    pub(super) fn async_player(&mut self, file: &str) -> Option<&mut AsyncVideoPlayer> {
        self.async_players.get_mut(file)
    }

    /// The addresses of the buffers kept for the engine-decoded players.
    #[cfg(test)]
    pub(super) fn spare_buffers(&self) -> Vec<*const Color> {
        self.spare
            .colors
            .iter()
            .map(|buffer| buffer.as_ptr())
            .collect()
    }

    /// Takes the worker-decoded player of `file` out.
    #[cfg(test)]
    pub(super) fn take_async_player(&mut self, file: &str) -> Option<AsyncVideoPlayer> {
        self.async_players.remove(file)
    }

    /// How many plane buffers are kept for the engine-decoded players.
    #[cfg(all(test, feature = "gpu"))]
    pub(super) fn spare_planes(&self) -> usize {
        self.spare.planes_len()
    }

    /// Whether `file` was found no playable video.
    #[cfg(test)]
    pub(super) fn is_unplayable(&self, file: &str) -> bool {
        self.unplayable.contains(file)
    }
}

impl EngineHost {
    /// Whether videos hand over planes: only the GPU renderer draws those.
    fn wants_planar_video(&self) -> bool {
        #[cfg(feature = "gpu")]
        {
            self.has_gpu_renderer()
        }
        #[cfg(not(feature = "gpu"))]
        {
            false
        }
    }

    /// Makes `frame` the one the video `file` shows, as a frame of that video's texture stream;
    /// the frames it replaces are given back for their buffers.
    fn show_video_frame(&mut self, file: &str, frame: VideoFrame) -> [Option<VideoFrame>; 2] {
        self.bilinear_cache.get_mut().invalidate(file);
        self.filtered_pictures.invalidate(file);
        let wants_planar = self.wants_planar_video();
        let stream = self.videos.streams.entry(file.to_owned()).or_default();
        let (mut texture, unshown) = match frame {
            VideoFrame::Rgba(texture) => (texture, None),
            VideoFrame::Planar(mut planar) if wants_planar => {
                stream.stamp_yuv(&mut planar);
                let (width, height) = planar.size();
                // The picture's texture stands for the video's size; its pixels stay unread
                // until something asks for them.
                let stands = self.picture_textures.get(file).is_some_and(|texture| {
                    texture.is_frame_of(stream)
                        && (texture.width, texture.height) == (width, height)
                });
                if !stands {
                    let black = vec![Color::BLACK; width as usize * height as usize];
                    if let Ok(mut texture) = Texture::from_opaque_rgba(width, height, black) {
                        stream.stamp(&mut texture);
                        self.picture_textures.insert(file.to_owned(), texture);
                    }
                }
                let replaced = self.videos.planes.insert(
                    file.to_owned(),
                    PlanarPicture {
                        frame: planar,
                        stale: true,
                    },
                );
                return [replaced.map(|old| VideoFrame::Planar(old.frame)), None];
            }
            // Decoded ahead for a renderer that is gone.
            VideoFrame::Planar(planar) => {
                let (width, height) = planar.size();
                let buffer = Vec::with_capacity(width as usize * height as usize);
                match planar.to_texture(buffer) {
                    Ok(texture) => (texture, Some(VideoFrame::Planar(planar))),
                    Err(_) => return [Some(VideoFrame::Planar(planar)), None],
                }
            }
        };
        stream.stamp(&mut texture);
        let planes = self.videos.planes.remove(file);
        let replaced = self.picture_textures.insert(file.to_owned(), texture);
        [
            replaced.map(VideoFrame::Rgba),
            unshown.or_else(|| planes.map(|old| VideoFrame::Planar(old.frame))),
        ]
    }

    /// Brings the textures of [`Self::picture_textures`] up to the frames their videos show. A
    /// video the GPU draws from its planes converts them to RGB only here; every other texture
    /// is current already.
    pub(crate) fn sync_video_textures(&mut self) {
        let files: Vec<String> = self.videos.planes.keys().cloned().collect();
        for file in files {
            self.sync_video_texture(&file);
        }
    }

    /// `sync_video_textures` for the video `file`.
    fn sync_video_texture(&mut self, file: &str) {
        let Some(picture) = self
            .videos
            .planes
            .get_mut(file)
            .filter(|picture| picture.stale)
        else {
            return;
        };
        let stream = self.videos.streams.entry(file.to_owned()).or_default();
        let pixels = self
            .picture_textures
            .remove(file)
            .map(|texture| texture.pixels)
            .unwrap_or_default();
        if let Ok(mut texture) = picture.frame.to_texture(pixels) {
            stream.stamp(&mut texture);
            self.picture_textures.insert(file.to_owned(), texture);
            picture.stale = false;
        }
    }

    /// Converts the videos a render reads on the CPU: all of them without a GPU renderer, else
    /// those a filtered picture (command 290) or a window picture's skin is drawn from.
    pub(super) fn sync_video_textures_for_cpu(&mut self) {
        if self.videos.planes.is_empty() {
            return;
        }
        if !self.wants_planar_video() {
            self.sync_video_textures();
            return;
        }
        let read: Vec<String> = self
            .events
            .world
            .pictures
            .iter()
            .filter_map(|(_, picture)| match &picture.source {
                PictureSource::File(file) if !picture.filters.is_empty() => Some(file),
                PictureSource::Window { file, .. } => Some(file),
                _ => None,
            })
            .filter(|file| self.videos.planes.contains_key(*file))
            .cloned()
            .collect();
        for file in read {
            self.sync_video_texture(&file);
        }
    }

    /// Decodes the videos shown as pictures on a worker thread each (`true`),
    /// or in the engine step (`false`, the default, which tests and replays
    /// rely on). Browsers always decode in the step. It applies to videos
    /// shown from now on.
    pub fn set_async_video(&mut self, enabled: bool) {
        self.videos.mode = if enabled && cfg!(not(target_arch = "wasm32")) {
            VideoDecodeMode::Async
        } else {
            VideoDecodeMode::Sync
        };
    }

    /// What each video picture shown asks of its video now, by file: its playback controls and
    /// the seek not carried out yet (taken here, so a seek is carried out once). Of several
    /// pictures showing one file, the lowest ID sets the controls.
    fn video_requests(&mut self) -> HashMap<String, VideoRequest> {
        let pictures = &mut self.events.world.pictures;
        let shown: Vec<(i32, String, VideoPlayback)> = pictures
            .iter()
            .filter(|(_, picture)| is_picture_active_and_visible(picture))
            .filter_map(|(id, picture)| {
                let file = drawn_by_file(picture).filter(|file| is_playable_video_file(file))?;
                Some((id, file.to_owned(), picture.effects.video_playback_state()))
            })
            .collect();
        let mut requests: HashMap<String, VideoRequest> = HashMap::new();
        for (id, file, playback) in shown {
            let seek_ms = pictures.take_video_seek_ms(id);
            let request = requests.entry(file).or_insert(VideoRequest {
                playback,
                seek_ms: None,
            });
            request.seek_ms = seek_ms.or(request.seek_ms);
        }
        requests
    }

    /// Moves every video shown as a picture on by one engine frame: starts the
    /// ones shown anew from their first frame, drops the ones no longer shown
    /// (with their texture and sound), hands each its picture's playback
    /// controls, and replaces the texture of a video whose frame changed.
    pub(super) fn step_videos(&mut self) {
        let requests = self.video_requests();
        if requests.is_empty() && self.videos.is_idle() {
            return;
        }
        for file in self.videos.playing() {
            if !requests.contains_key(&file) {
                self.videos.stop(&file, self.audio.as_ref());
                self.bilinear_cache.get_mut().invalidate(&file);
                self.filtered_pictures.invalidate(&file);
                self.picture_textures.remove(&file);
            }
        }
        let Some(files) = self.files.clone() else {
            return;
        };
        let fresh = self.start_new_videos(files.as_ref(), &requests);
        self.advance_videos(&fresh, &requests);
        #[cfg(not(target_arch = "wasm32"))]
        self.step_async_videos(&fresh, &requests);
        self.forward_video_audio(&requests);
    }

    /// Puts the videos back where [`Videos::places`] read them: what plays now is dropped,
    /// and each video of `saved` a restored picture shows starts again at its place.
    pub(super) fn restore_videos(&mut self, saved: &[(String, u64)]) {
        for file in self.videos.playing() {
            self.videos.stop(&file, self.audio.as_ref());
            self.bilinear_cache.get_mut().invalidate(&file);
            self.filtered_pictures.invalidate(&file);
        }
        self.videos.positions.borrow_mut().clear();
        let Some(files) = self.files.clone() else {
            return;
        };
        let mut requests = self.video_requests();
        requests.retain(|file, _| saved.iter().any(|(saved, _)| saved == file));
        self.start_new_videos(files.as_ref(), &requests);
        for (file, units) in saved {
            let ms = i32::try_from(units / CLOCK_UNITS_PER_MS).unwrap_or(i32::MAX);
            let planar = self.wants_planar_video();
            let frame = match self.videos.players.get_mut(file) {
                Some(player) => {
                    player.set_clock_units(u128::from(*units));
                    player_frame(player, &mut self.videos.spare, planar)
                }
                None => None,
            };
            if let Some(frame) = frame {
                for replaced in self.show_video_frame(file, frame).into_iter().flatten() {
                    self.videos.spare.recycle_frame(replaced);
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            if let Some(player) = self.videos.async_players.get_mut(file) {
                player.seek_ms(ms);
            }
            if requests.contains_key(file) {
                self.videos.positions.borrow_mut().insert(file.clone(), ms);
            }
        }
    }

    /// Starts the videos in `requests` that do not play yet, on a worker thread or here; the
    /// files that started.
    fn start_new_videos(
        &mut self,
        files: &dyn GameFiles,
        requests: &HashMap<String, VideoRequest>,
    ) -> HashSet<String> {
        let mut fresh = HashSet::new();
        let planar = self.wants_planar_video();
        for file in requests.keys() {
            if self.videos.knows(file) {
                continue;
            }
            let path = data_path(file);
            if files.is_pending(&path) {
                continue;
            }
            let Some(bytes) = files.read(&path) else {
                self.videos.unplayable.insert(file.clone());
                continue;
            };
            #[cfg(not(target_arch = "wasm32"))]
            let bytes = if self.videos.mode == VideoDecodeMode::Async {
                match self.videos.start_async(file, bytes, planar) {
                    Ok(()) => {
                        fresh.insert(file.clone());
                        continue;
                    }
                    // No thread: this video decodes in the step.
                    Err(bytes) => bytes,
                }
            } else {
                bytes
            };
            let first = Video::open(&bytes)
                .ok()
                .map(|video| VideoPlayer::new(video, loops(file)))
                .and_then(|mut player| {
                    let frame = player_frame(&mut player, &mut self.videos.spare, planar)?;
                    Some((player, frame))
                });
            match first {
                Some((player, frame)) => {
                    for replaced in self.show_video_frame(file, frame).into_iter().flatten() {
                        self.videos.spare.recycle_frame(replaced);
                    }
                    self.videos.players.insert(file.clone(), player);
                    fresh.insert(file.clone());
                }
                None => {
                    self.videos.unplayable.insert(file.clone());
                }
            }
        }
        fresh
    }

    /// Hands the engine-decoded players their picture's controls and moves them on by one
    /// engine frame (the ones in `fresh` stay on their first).
    fn advance_videos(
        &mut self,
        fresh: &HashSet<String>,
        requests: &HashMap<String, VideoRequest>,
    ) {
        let planar = self.wants_planar_video();
        let mut frames = Vec::new();
        for (file, player) in &mut self.videos.players {
            let mut changed = false;
            if let Some(request) = requests.get(file) {
                player.set_speed_pct(request.playback.speed_pct);
                if let Some(ms) = request.seek_ms {
                    changed = player.seek_ms(ms);
                }
            }
            if !fresh.contains(file) {
                changed |= player.advance();
            }
            if changed && let Some(frame) = player_frame(player, &mut self.videos.spare, planar) {
                frames.push((file.clone(), frame));
            }
            self.videos
                .positions
                .borrow_mut()
                .insert(file.clone(), player.timing().0);
        }
        for (file, frame) in frames {
            for replaced in self.show_video_frame(&file, frame).into_iter().flatten() {
                self.videos.spare.recycle_frame(replaced);
            }
        }
    }

    /// Takes the frames the worker threads decoded for the engine clock, after handing them
    /// their picture's controls.
    #[cfg(not(target_arch = "wasm32"))]
    fn step_async_videos(
        &mut self,
        fresh: &HashSet<String>,
        requests: &HashMap<String, VideoRequest>,
    ) {
        let planar = self.wants_planar_video();
        let mut failed = Vec::new();
        let mut frames = Vec::new();
        for (file, player) in &mut self.videos.async_players {
            player.set_planar(planar);
            if let Some(request) = requests.get(file) {
                player.set_speed_pct(request.playback.speed_pct);
                if let Some(ms) = request.seek_ms {
                    player.seek_ms(ms);
                }
            }
            match player.poll(fresh.contains(file)) {
                // Until its first frame the picture keeps the blank stand-in.
                Poll::Opening => {}
                Poll::Failed => failed.push(file.clone()),
                Poll::Playing { timing, frame } => {
                    if let Some(frame) = frame {
                        frames.push((file.clone(), frame));
                    }
                    self.videos
                        .positions
                        .borrow_mut()
                        .insert(file.clone(), timing.0);
                }
            }
        }
        for (file, frame) in frames {
            let replaced = self.show_video_frame(&file, frame);
            if let Some(player) = self.videos.async_players.get(&file) {
                for replaced in replaced.into_iter().flatten() {
                    player.recycle(replaced);
                }
            }
        }
        for file in failed {
            self.videos.stop(&file, self.audio.as_ref());
            self.videos.unplayable.insert(file);
        }
    }

    /// Tells the audio engine about the sound of each video playing: starts a track that has
    /// just been opened (at the video's position), then keeps its pause, speed, volume and
    /// position as the picture's controls and the game's sound effect volume give them.
    fn forward_video_audio(&mut self, requests: &HashMap<String, VideoRequest>) {
        let se_percent = self.events.world.variables.system_var(SYSVAR_SE_VOLUME);
        for (file, request) in requests {
            let Some(position) = self.videos.positions.borrow().get(file).copied() else {
                // Not open yet, or no video.
                continue;
            };
            let state = audio_state(request.playback, se_percent);
            if self.videos.audio_probed.insert(file.clone()) {
                if let Some(clip) = self.videos.take_clip(file) {
                    self.audio.play_video_audio(&VideoAudio {
                        file: file.clone(),
                        clip,
                        looping: loops(file),
                        start_ms: u32::try_from(position).unwrap_or(0),
                        state,
                    });
                    self.videos.audio.insert(file.clone(), state);
                }
            } else if let Some(told) = self.videos.audio.get_mut(file) {
                if let Some(ms) = request.seek_ms {
                    self.audio
                        .seek_video_audio(file, u32::try_from(ms).unwrap_or(0));
                }
                if *told != state {
                    self.audio.set_video_audio_state(file, state);
                    *told = state;
                }
            }
        }
    }
}
