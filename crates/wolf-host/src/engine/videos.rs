// crates/wolf-host/src/engine/videos.rs
//! Video pictures: an `.ogv` file shown as a picture plays as an Ogg Theora
//! video, one video frame per 1/60 s engine frame, and a picture naming any
//! other movie, or an `.ogv` that cannot be decoded, stays the transparent
//! stand-in [`is_video_file`](super::is_video_file) describes.

use super::*;
use crate::video::{Video, VideoPlayer};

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

/// The picture the player shows now, as a texture.
fn frame_texture(player: &mut VideoPlayer) -> Option<Texture> {
    let (width, height) = player.size();
    let rgba = player.rgba()?;
    let pixels = bytemuck::cast_slice::<u8, Color>(rgba).to_vec();
    Texture::from_rgba(width, height, pixels).ok()
}

/// The videos playing as pictures.
#[derive(Default)]
pub(super) struct Videos {
    /// A player per file shown now.
    players: HashMap<String, VideoPlayer>,
    /// Files that are no playable video: they keep the stand-in.
    unplayable: HashSet<String>,
    /// Each player's position in milliseconds, which the picture metrics of
    /// command 124 read.
    pub(super) positions: Rc<RefCell<HashMap<String, i32>>>,
}

impl EngineHost {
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
        if shown.is_empty() && self.videos.players.is_empty() {
            return;
        }
        let gone: Vec<String> = self
            .videos
            .players
            .keys()
            .filter(|file| !shown.contains(*file))
            .cloned()
            .collect();
        for file in gone {
            self.videos.players.remove(&file);
            self.videos.positions.borrow_mut().remove(&file);
            self.picture_textures.remove(&file);
        }
        let Some(files) = self.files.clone() else {
            return;
        };
        let mut fresh = HashSet::new();
        for file in &shown {
            if self.videos.players.contains_key(file) || self.videos.unplayable.contains(file) {
                continue;
            }
            let path = data_path(file);
            if files.is_pending(&path) {
                continue;
            }
            let player =
                open_video(files.as_ref(), file).map(|video| VideoPlayer::new(video, loops(file)));
            let first = player.and_then(|mut player| {
                let texture = frame_texture(&mut player)?;
                Some((player, texture))
            });
            match first {
                Some((player, texture)) => {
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
                self.picture_textures.insert(file.clone(), texture);
            }
            self.videos
                .positions
                .borrow_mut()
                .insert(file.clone(), player.timing().0);
        }
    }
}
