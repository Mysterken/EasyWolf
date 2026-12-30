//! Taking a moment of the running game, and going back to one.

use std::fmt;
use wolf_text::tr;

use wolf_render::FrameBuffer;

use super::savestate::deflate_state;
use super::*;
use crate::history::HistoryEntry;
use crate::moments::{self, GameFingerprint, MomentFiles, MomentHeader, MomentKind, MomentProblem};

/// The files read at the start whose change makes a game another one.
const BASE_FILES: [&str; 10] = [
    "BasicData/Game.dat",
    "BasicData/CommonEvent.dat",
    "BasicData/SysDataBase.project",
    "BasicData/SysDataBase.dat",
    "BasicData/SysDatabase.project",
    "BasicData/SysDatabase.dat",
    "BasicData/DataBase.project",
    "BasicData/DataBase.dat",
    "BasicData/CDataBase.project",
    "BasicData/CDataBase.dat",
];

/// Why a moment cannot be taken right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MomentBlocker {
    /// The game has stopped for good.
    Stopped,
    /// A map, a save or the game itself is still loading.
    Loading,
    /// A screen transition is prepared or running.
    Transition,
    /// Text entry is open.
    Typing,
}

impl MomentBlocker {
    /// What the player is told.
    pub fn message(self) -> &'static str {
        match self {
            Self::Stopped => tr::messages_the_game_has_stopped(),
            Self::Loading => tr::messages_wait_until_the_game_has(),
            Self::Transition => tr::messages_wait_until_the_screen_has(),
            Self::Typing => tr::messages_finish_typing_first(),
        }
    }
}

/// Why the game did not go back to a moment. It is left as it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GoBackError {
    /// The moment cannot be opened.
    Moment(MomentProblem),
    /// The game as it is now cannot be kept first: going back would lose it. Ask the player.
    NotKept,
}

impl fmt::Display for GoBackError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Moment(problem) => problem.message(),
            Self::NotKept => tr::messages_the_place_where_you_are(),
        })
    }
}

impl std::error::Error for GoBackError {}

/// A moment taken from the game and not yet packed into its file: packing holds no part of the
/// engine, so a host may do it on another thread.
#[derive(Debug)]
pub struct CapturedMoment {
    header: MomentHeader,
    pub(super) frame: FrameBuffer,
    state: Vec<u8>,
}

impl CapturedMoment {
    /// When it was taken, in milliseconds since 1970.
    pub fn created_ms(&self) -> u64 {
        self.header.created_ms
    }

    /// The content of the moment's file: the picture encoded and the state deflated.
    pub fn encode(&self) -> Vec<u8> {
        let picture = moments::picture_png(self.frame.width, self.frame.height, &self.frame.pixels);
        moments::encode(&self.header, &picture, &deflate_state(&self.state))
    }
}

/// FNV-1a, which gives the same number on every build.
fn fnv1a(mut hash: u64, bytes: &[u8]) -> u64 {
    for &byte in bytes {
        hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

const FNV_START: u64 = 0xcbf2_9ce4_8422_2325;

impl EngineHost {
    /// Why a moment cannot be taken now; `None` when it can.
    pub fn moment_blocker(&self) -> Option<MomentBlocker> {
        let screen = &self.events.world.screen_transition;
        if self.halted_by.is_some() {
            Some(MomentBlocker::Stopped)
        } else if self.tick_count == 0
            || self.boot_veil
            || self.pending_transfer.is_some()
            || self.pending_restart.is_some()
            || self.pending_follow_up.is_some()
        {
            Some(MomentBlocker::Loading)
        } else if screen.frozen || screen.is_running() {
            Some(MomentBlocker::Transition)
        } else if self.text_entry.is_some() {
            Some(MomentBlocker::Typing)
        } else {
            None
        }
    }

    /// The game as it is, taken between two ticks, as made at `created_ms` (milliseconds since
    /// 1970). The picture is the frame without what the player's controls draw over it.
    ///
    /// # Errors
    ///
    /// [`Self::moment_blocker`].
    pub fn capture_moment(&mut self, created_ms: u64) -> Result<CapturedMoment, MomentBlocker> {
        if let Some(blocker) = self.moment_blocker() {
            return Err(blocker);
        }
        self.sync_cpu_frame();
        let builder = self.build_state();
        let maps = builder
            .maps()
            .into_iter()
            .chain([self.events.map_id])
            .collect::<std::collections::BTreeSet<_>>();
        let header = MomentHeader {
            engine: env!("CARGO_PKG_VERSION").to_owned(),
            state_version: wolf_core::savestate::FORMAT_VERSION,
            created_ms,
            play_ms: self.play_time.play_ms(),
            game: GameFingerprint {
                base: self.base_hash(),
                maps: maps
                    .into_iter()
                    .map(|map_id| (map_id, self.map_hash(map_id)))
                    .collect(),
            },
        };
        Ok(CapturedMoment {
            header,
            // Not the framebuffer: at a UI scale that is the scene alone, under the windows.
            frame: self.shown_frame().clone(),
            state: builder.finish(),
        })
    }

    /// Why the moment file `bytes` cannot be opened in this game; `None` when it can.
    pub fn moment_problem(&self, bytes: &[u8]) -> Option<MomentProblem> {
        moments::parse(bytes)
            .and_then(|moment| self.check_moment_game(&moment.header.game))
            .err()
    }

    /// Goes back to the moment `name` of `files`, keeping the game as it is now as an automatic
    /// moment made at `now_ms` first. With `even_unkept` it goes back when that cannot be done.
    ///
    /// # Errors
    ///
    /// [`GoBackError`]; the game is left as it was.
    pub fn go_back_to_moment(
        &mut self,
        files: &dyn MomentFiles,
        name: &str,
        now_ms: u64,
        even_unkept: bool,
    ) -> Result<(), GoBackError> {
        let unreadable = GoBackError::Moment(MomentProblem::Unreadable);
        let bytes = files.read(name).ok_or(unreadable)?;
        let moment = moments::parse(&bytes).map_err(GoBackError::Moment)?;
        self.check_moment_game(&moment.header.game)
            .map_err(GoBackError::Moment)?;
        let kept = self
            .capture_moment(now_ms)
            .ok()
            .map(|current| moments::add(files, now_ms, MomentKind::Automatic, &current.encode()));
        match kept {
            Some(Ok(_)) => {}
            Some(Err(error)) if !even_unkept => {
                log::warn!("the game is not kept before going back: {error}");
                return Err(GoBackError::NotKept);
            }
            None if !even_unkept => return Err(GoBackError::NotKept),
            _ => {}
        }
        if let Err(error) = self.restore_state_bytes(moment.state) {
            log::warn!("a moment is not restored: {error}");
            return Err(unreadable);
        }
        self.record_moment_start();
        self.history.push(HistoryEntry::WentBack);
        Ok(())
    }

    fn check_moment_game(&self, game: &GameFingerprint) -> Result<(), MomentProblem> {
        let same = game.base == self.base_hash()
            && game
                .maps
                .iter()
                .all(|&(map_id, hash)| hash == self.map_hash(map_id));
        if same {
            Ok(())
        } else {
            Err(MomentProblem::GameChanged)
        }
    }

    fn base_hash(&self) -> u64 {
        *self.game_hash.get_or_init(|| {
            let Some(files) = self.files.as_deref() else {
                return 0;
            };
            BASE_FILES.iter().fold(FNV_START, |hash, path| {
                files
                    .read(path)
                    .map_or(hash, |bytes| fnv1a(fnv1a(hash, path.as_bytes()), &bytes))
            })
        })
    }

    /// The hash of the file of map `map_id`; 0 without one.
    fn map_hash(&self, map_id: u32) -> u64 {
        let Some(files) = self.files.as_deref() else {
            return 0;
        };
        AssetLoader::map_file_candidates(files, map_id)
            .iter()
            .find_map(|path| files.read(path))
            .map_or(0, |bytes| fnv1a(FNV_START, &bytes))
    }
}

#[cfg(test)]
pub(in crate::engine) mod tests;
