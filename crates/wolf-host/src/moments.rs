//! Saved moments ("Save anywhere"): the file of one moment and the folder that keeps a game's.
//!
//! A moment is one file holding its header, a small picture and the savestate, so no index can
//! get out of step with the files. The [`MOMENTS_KEPT`] newest made by the player are kept, and
//! beside them the [`AUTOMATIC_KEPT`] newest made before going back: an automatic one never
//! removes one of the player's. A new file is written in full before an old one is removed.
//!
//! | Bytes | Field |
//! |-------|-------|
//! | 8 | [`MAGIC`] |
//! | 2 | container version, little-endian |
//! | 4 + n | the header, its length then its body |
//! | 4 + n | the picture, a PNG |
//! | rest | the savestate (`.ewstate`, deflated) |

use std::io;
use std::path::{Path, PathBuf};

use wolf_core::savestate::{FORMAT_VERSION, Persist, Reader, StateError, Writer};
use wolf_render::Color;

use crate::settings::write_atomically;

/// The first bytes of a moment file.
pub const MAGIC: &[u8; 8] = b"EWMOMENT";

/// The container version this build writes and reads.
pub const CONTAINER_VERSION: u16 = 1;

/// Ends the name of the folder a game's moments are in, beside its saves.
pub const MOMENTS_SUFFIX: &str = ".easywolf-moments";

/// Ends the name of a moment file.
pub const MOMENT_EXTENSION: &str = ".ewmoment";

/// How many moments the player made are kept.
pub const MOMENTS_KEPT: usize = 10;

/// How many moments kept automatically are kept beside them.
pub const AUTOMATIC_KEPT: usize = 3;

/// Who made a moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MomentKind {
    /// The player, with "Save this moment".
    Player,
    /// The player's going back to another moment.
    Automatic,
}

impl MomentKind {
    const fn letter(self) -> char {
        match self {
            Self::Player => 'm',
            Self::Automatic => 'a',
        }
    }

    const fn kept(self) -> usize {
        match self {
            Self::Player => MOMENTS_KEPT,
            Self::Automatic => AUTOMATIC_KEPT,
        }
    }
}

/// What the game's files held when a moment was made: a later game may not fit it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GameFingerprint {
    /// A hash of the files read at the start: `Game.dat`, the common events and the databases.
    pub base: u64,
    /// The hash of each map the state reads commands or tiles from, by map number.
    pub maps: Vec<(u32, u64)>,
}

/// What a moment says about itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MomentHeader {
    /// The version of `EasyWolf` that made it.
    pub engine: String,
    /// The savestate format version of its state.
    pub state_version: u16,
    /// When it was made, in milliseconds since 1970.
    pub created_ms: u64,
    /// The game's play time then, in milliseconds.
    pub play_ms: u64,
    /// The game then.
    pub game: GameFingerprint,
}

impl MomentHeader {
    fn save(&self, w: &mut Writer) {
        self.engine.save(w);
        self.state_version.save(w);
        self.created_ms.save(w);
        self.play_ms.save(w);
        self.game.base.save(w);
        self.game.maps.save(w);
    }

    fn load(r: &mut Reader<'_>) -> Result<Self, StateError> {
        Ok(Self {
            engine: Persist::load(r)?,
            state_version: Persist::load(r)?,
            created_ms: Persist::load(r)?,
            play_ms: Persist::load(r)?,
            game: GameFingerprint {
                base: Persist::load(r)?,
                maps: Persist::load(r)?,
            },
        })
    }
}

/// Why a moment cannot be opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MomentProblem {
    /// Another version of `EasyWolf` wrote it in a layout this one does not read.
    OtherVersion,
    /// It is damaged or cut short.
    Unreadable,
    /// The game's files are not those it was made with.
    GameChanged,
}

impl MomentProblem {
    /// What the moment's row tells the player.
    pub const fn message(self) -> &'static str {
        match self {
            Self::OtherVersion => "Saved by a different version of EasyWolf. It cannot be opened.",
            Self::Unreadable => "This moment cannot be read.",
            Self::GameChanged => "The game has changed since this moment. It cannot be opened.",
        }
    }
}

/// A moment file taken apart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Moment<'a> {
    /// What it says about itself.
    pub header: MomentHeader,
    /// The picture, a PNG.
    pub picture: &'a [u8],
    /// The savestate.
    pub state: &'a [u8],
}

/// The moment file of `header`, `picture` and `state`.
pub fn encode(header: &MomentHeader, picture: &[u8], state: &[u8]) -> Vec<u8> {
    let mut body = Writer::new();
    header.save(&mut body);
    let body = body.into_bytes();
    let mut w = Writer::new();
    w.raw(MAGIC);
    w.u16(CONTAINER_VERSION);
    w.count(body.len());
    w.raw(&body);
    w.count(picture.len());
    w.raw(picture);
    w.raw(state);
    w.into_bytes()
}

/// Takes the moment file `bytes` apart. The state is not read.
///
/// # Errors
///
/// [`MomentProblem::OtherVersion`] for a container or state of a version this build does not
/// read, [`MomentProblem::Unreadable`] for anything else.
pub fn parse(bytes: &[u8]) -> Result<Moment<'_>, MomentProblem> {
    let unreadable = |_| MomentProblem::Unreadable;
    let mut r = Reader::new(bytes);
    if r.take(MAGIC.len()).map_err(unreadable)? != MAGIC {
        return Err(MomentProblem::Unreadable);
    }
    if r.u16().map_err(unreadable)? != CONTAINER_VERSION {
        return Err(MomentProblem::OtherVersion);
    }
    let len = r.count().map_err(unreadable)?;
    let mut body = Reader::new(r.take(len).map_err(unreadable)?);
    let header = MomentHeader::load(&mut body).map_err(unreadable)?;
    if !(1..=FORMAT_VERSION).contains(&header.state_version) {
        return Err(MomentProblem::OtherVersion);
    }
    let len = r.count().map_err(unreadable)?;
    let picture = r.take(len).map_err(unreadable)?;
    let state = r.take(r.remaining()).map_err(unreadable)?;
    if state.is_empty() {
        return Err(MomentProblem::Unreadable);
    }
    Ok(Moment {
        header,
        picture,
        state,
    })
}

/// The longest side of a moment's picture, in pixels.
pub const PICTURE_SIDE: u32 = 256;

/// The `pixels` of a `width` x `height` frame as a PNG no larger than [`PICTURE_SIDE`], each
/// pixel the average of those it covers. Empty for a frame that cannot be encoded.
pub fn picture_png(width: u32, height: u32, pixels: &[Color]) -> Vec<u8> {
    let longest = width.max(height);
    if width == 0 || height == 0 || pixels.len() != width as usize * height as usize {
        return Vec::new();
    }
    let side = longest.min(PICTURE_SIDE);
    let scaled = |length: u32| (length * side / longest).max(1);
    let (out_width, out_height) = (scaled(width), scaled(height));
    let mut rgb = Vec::with_capacity(out_width as usize * out_height as usize * 3);
    // The source pixels of output pixel `at` of `of` along a side of `length`.
    let span = |at: u32, of: u32, length: u32| {
        let start = at * length / of;
        start..((at + 1) * length / of).max(start + 1)
    };
    for y in 0..out_height {
        for x in 0..out_width {
            let mut sum = [0_u32; 3];
            let mut count = 0;
            for source_y in span(y, out_height, height) {
                for source_x in span(x, out_width, width) {
                    let pixel = pixels[(source_y * width + source_x) as usize];
                    sum[0] += u32::from(pixel.r);
                    sum[1] += u32::from(pixel.g);
                    sum[2] += u32::from(pixel.b);
                    count += 1;
                }
            }
            rgb.extend(sum.map(|channel| u8::try_from(channel / count).unwrap_or(u8::MAX)));
        }
    }
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, out_width, out_height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let written = encoder
        .write_header()
        .and_then(|mut writer| writer.write_image_data(&rgb));
    match written {
        Ok(()) => out,
        Err(error) => {
            log::warn!("a moment keeps no picture: {error}");
            Vec::new()
        }
    }
}

/// Where the moment files of one game are kept.
pub trait MomentFiles {
    /// The names of the files.
    fn names(&self) -> Vec<String>;
    /// The content of `name`.
    fn read(&self, name: &str) -> Option<Vec<u8>>;
    /// Writes `name` in full or not at all.
    ///
    /// # Errors
    ///
    /// The file cannot be written; what was there stays.
    fn write(&self, name: &str, bytes: &[u8]) -> io::Result<()>;
    /// Removes `name`.
    ///
    /// # Errors
    ///
    /// The file cannot be removed.
    fn remove(&self, name: &str) -> io::Result<()>;
}

/// The moments in a folder on disk.
#[derive(Debug, Clone)]
pub struct MomentFolder {
    folder: PathBuf,
}

impl MomentFolder {
    /// The moments of the game in the folder `game`, which keeps its saves inside it.
    #[cfg(not(target_arch = "wasm32"))]
    #[must_use]
    pub fn of_game_folder(game: &Path) -> Self {
        Self::beside(&game.join(crate::save_history::SAVE_FOLDER))
    }

    /// The moments of the game whose saves are in `saves`: a folder beside it.
    pub fn beside(saves: &Path) -> Self {
        let mut folder = saves.as_os_str().to_owned();
        folder.push(MOMENTS_SUFFIX);
        Self {
            folder: PathBuf::from(folder),
        }
    }

    /// Where the files are.
    pub fn folder(&self) -> &Path {
        &self.folder
    }
}

impl MomentFiles for MomentFolder {
    fn names(&self) -> Vec<String> {
        let Ok(entries) = std::fs::read_dir(&self.folder) else {
            return Vec::new();
        };
        entries
            .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
            .collect()
    }

    fn read(&self, name: &str) -> Option<Vec<u8>> {
        std::fs::read(self.folder.join(name)).ok()
    }

    fn write(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        write_atomically(&self.folder.join(name), bytes)
    }

    fn remove(&self, name: &str) -> io::Result<()> {
        std::fs::remove_file(self.folder.join(name))
    }
}

/// The name of the moment made at `created_ms` by `kind`.
fn file_name(created_ms: u64, kind: MomentKind) -> String {
    format!("{created_ms:015}-{}{MOMENT_EXTENSION}", kind.letter())
}

/// When and by whom the file `name` was made, for a moment file's name.
fn parse_name(name: &str) -> Option<(u64, MomentKind)> {
    let (at, kind) = name.strip_suffix(MOMENT_EXTENSION)?.split_once('-')?;
    let kind = match kind {
        "m" => MomentKind::Player,
        "a" => MomentKind::Automatic,
        _ => return None,
    };
    Some((at.parse().ok()?, kind))
}

/// The names of the moments in `files`, the newest first, with when and by whom each was made.
pub fn list(files: &dyn MomentFiles) -> Vec<(String, u64, MomentKind)> {
    let mut moments: Vec<_> = files
        .names()
        .into_iter()
        .filter_map(|name| {
            let (at, kind) = parse_name(&name)?;
            Some((name, at, kind))
        })
        .collect();
    moments.sort_by(|a, b| (b.1, &b.0).cmp(&(a.1, &a.0)));
    moments
}

/// Writes the moment `bytes`, made at `created_ms` by `kind`, then removes the moments of its
/// kind past the number kept. Its name.
///
/// # Errors
///
/// The moment cannot be written; every older one stays.
pub fn add(
    files: &dyn MomentFiles,
    created_ms: u64,
    kind: MomentKind,
    bytes: &[u8],
) -> io::Result<String> {
    // Two moments in one millisecond, or a clock set back, must not write over one another.
    let newest = list(files).first().map_or(0, |(_, at, _)| *at);
    let at = created_ms.max(newest.saturating_add(1));
    let name = file_name(at, kind);
    files.write(&name, bytes)?;
    for (old, ..) in list(files)
        .into_iter()
        .filter(|(_, _, of)| *of == kind)
        .skip(kind.kept())
    {
        if let Err(error) = files.remove(&old) {
            log::warn!("an old moment is not removed: {error}");
        }
    }
    Ok(name)
}

#[cfg(test)]
mod tests;
