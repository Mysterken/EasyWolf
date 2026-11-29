// crates/wolf-host/src/engine/videos.rs
//! Video pictures: an `.ogv` file shown as a picture plays as an Ogg Theora
//! video, one video frame per 1/60 s engine frame, and a picture naming any
//! other movie, or an `.ogv` that cannot be decoded, stays the transparent
//! stand-in [`is_video_file`](super::is_video_file) describes.

#[cfg(not(target_arch = "wasm32"))]
use super::video_worker::{AsyncVideoPlayer, Poll};
use super::*;
use crate::video::{Video, VideoPlayer};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::Arc;

/// Whether `file` names an Ogg video, the one movie format the host plays.
pub(super) fn is_ogv_file(file: &str) -> bool {
    file.rsplit_once('.')
        .is_some_and(|(_, extension)| extension.eq_ignore_ascii_case("ogv"))
}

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

/// A texture of the top-down RGBA bytes `rgba` of a `size` picture.
pub(super) fn texture_from_rgba(size: (u32, u32), rgba: &[u8]) -> Option<Texture> {
    let pixels = bytemuck::cast_slice::<u8, Color>(rgba).to_vec();
    Texture::from_rgba(size.0, size.1, pixels).ok()
}

/// The picture the player shows now, as a texture.
fn frame_texture(player: &mut VideoPlayer) -> Option<Texture> {
    let size = player.size();
    texture_from_rgba(size, player.rgba()?)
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
    /// Files that are no playable video: they keep the stand-in.
    unplayable: HashSet<String>,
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

    /// Stops the video `file`.
    fn stop(&mut self, file: &str) {
        self.players.remove(file);
        #[cfg(not(target_arch = "wasm32"))]
        self.async_players.remove(file);
        self.positions.borrow_mut().remove(file);
    }

    /// Starts the video of `bytes` on a worker thread; gives it back when no thread starts.
    #[cfg(not(target_arch = "wasm32"))]
    fn start_async(&mut self, file: &str, bytes: Vec<u8>) -> Result<(), Vec<u8>> {
        let bytes = Arc::new(bytes);
        match AsyncVideoPlayer::spawn(file, Arc::clone(&bytes), loops(file)) {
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

    /// Takes the worker-decoded player of `file` out.
    #[cfg(test)]
    pub(super) fn take_async_player(&mut self, file: &str) -> Option<AsyncVideoPlayer> {
        self.async_players.remove(file)
    }

    /// Whether `file` was found no playable video.
    #[cfg(test)]
    pub(super) fn is_unplayable(&self, file: &str) -> bool {
        self.unplayable.contains(file)
    }
}

impl EngineHost {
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

    /// Moves every video shown as a picture on by one engine frame: starts the
    /// ones shown anew from their first frame, drops the ones no longer shown
    /// (with their texture), and replaces the texture of a video whose frame
    /// changed.
    pub(super) fn step_videos(&mut self) {
        let shown: HashSet<String> = self
            .events
            .world
            .pictures
            .iter()
            .filter(|(_, picture)| is_picture_active_and_visible(picture))
            .filter_map(|(_, picture)| drawn_by_file(picture))
            .filter(|file| is_ogv_file(file))
            .map(str::to_owned)
            .collect();
        if shown.is_empty() && self.videos.is_idle() {
            return;
        }
        for file in self.videos.playing() {
            if !shown.contains(&file) {
                self.videos.stop(&file);
                self.bilinear_cache.get_mut().invalidate(&file);
                self.filtered_pictures.invalidate(&file);
                self.picture_textures.remove(&file);
            }
        }
        let Some(files) = self.files.clone() else {
            return;
        };
        let mut fresh = HashSet::new();
        for file in &shown {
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
                match self.videos.start_async(file, bytes) {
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
                    let texture = frame_texture(&mut player)?;
                    Some((player, texture))
                });
            match first {
                Some((player, texture)) => {
                    self.bilinear_cache.get_mut().invalidate(file);
                    self.filtered_pictures.invalidate(file);
                    self.picture_textures.insert(file.clone(), texture);
                    self.videos.players.insert(file.clone(), player);
                    fresh.insert(file.clone());
                }
                None => {
                    self.videos.unplayable.insert(file.clone());
                }
            }
        }
        for (file, player) in &mut self.videos.players {
            if !fresh.contains(file)
                && player.advance()
                && let Some(texture) = frame_texture(player)
            {
                self.bilinear_cache.get_mut().invalidate(file);
                self.filtered_pictures.invalidate(file);
                self.picture_textures.insert(file.clone(), texture);
            }
            self.videos
                .positions
                .borrow_mut()
                .insert(file.clone(), player.timing().0);
        }
        #[cfg(not(target_arch = "wasm32"))]
        self.step_async_videos(&fresh);
    }

    /// Takes the frames the worker threads decoded for the engine clock.
    #[cfg(not(target_arch = "wasm32"))]
    fn step_async_videos(&mut self, fresh: &HashSet<String>) {
        let mut failed = Vec::new();
        for (file, player) in &mut self.videos.async_players {
            match player.poll(fresh.contains(file)) {
                // Until its first frame the picture keeps the blank stand-in.
                Poll::Opening => {}
                Poll::Failed => failed.push(file.clone()),
                Poll::Playing { timing, frame } => {
                    if let Some(texture) = frame {
                        self.bilinear_cache.get_mut().invalidate(file);
                        self.filtered_pictures.invalidate(file);
                        self.picture_textures.insert(file.clone(), texture);
                    }
                    self.videos
                        .positions
                        .borrow_mut()
                        .insert(file.clone(), timing.0);
                }
            }
        }
        for file in failed {
            self.videos.stop(&file);
            self.videos.unplayable.insert(file);
        }
    }
}
