//! What the host keeps of a script screen between touches (an `EasyWolf` host option, not
//! Game.exe behaviour): the map of the screen's cursor positions a drag-to-select reads
//! ([`crate::probe::NodeMap`]), and which way a drag on the screen is being read.
//!
//! The map is built from one finger's first move, a few probes a tick
//! ([`crate::probe::Explorer::step`]), on a copy of the game, and is kept for as long as the
//! screen keeps its pictures in kind ([`ScreenSignature`]).

use wolf_core::EventRunner;
use wolf_core::picture::PictureSource;

use crate::probe::{Explorer, NodeMap};

/// What a screen is made of, as far as a map of its cursor positions is concerned: the common
/// event running it and which pictures are shown, by id and kind (a file, a text or a window).
/// A picture erased or shown changes it; a picture that moves, changes its text or its effects
/// does not, so a cursor moving about, a list's quantities changing or a row being highlighted
/// keep the map. A screen that reuses its pictures for another meaning under the same ids is not
/// told apart: its map is stale until a picture is erased or shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ScreenSignature {
    root: Option<u32>,
    pictures: Vec<(i32, u8)>,
}

impl ScreenSignature {
    pub(crate) fn of(runner: &EventRunner) -> Self {
        Self {
            root: runner.interpreter.root_common_event(),
            pictures: runner
                .world
                .pictures
                .iter()
                .map(|(id, picture)| {
                    let kind = match picture.source {
                        PictureSource::File(_) => 0,
                        PictureSource::Text(_) => 1,
                        PictureSource::Window { .. } => 2,
                    };
                    (id, kind)
                })
                .collect(),
        }
    }
}

/// The map of the screen being touched.
pub(crate) enum TouchMap {
    None,
    /// Being explored on a copy of the game, a few probes a tick.
    Building {
        screen: ScreenSignature,
        explorer: Box<Explorer>,
    },
    /// Every cursor position was reached and every key tried at it.
    Ready {
        screen: ScreenSignature,
        map: Box<NodeMap>,
    },
    /// The screen has no cursor the probe can follow, or the exploration did not finish: a drag
    /// on it is a stepped swipe.
    Failed {
        screen: ScreenSignature,
    },
    /// None of the four directions changes anything on the screen: there is nothing to choose.
    /// A tap there is a Confirm; swipes and drags press nothing.
    NothingToChoose {
        screen: ScreenSignature,
    },
}

impl TouchMap {
    /// The screen the map (or the failure) belongs to.
    pub(crate) fn screen(&self) -> Option<&ScreenSignature> {
        match self {
            Self::None => None,
            Self::Building { screen, .. }
            | Self::Ready { screen, .. }
            | Self::Failed { screen }
            | Self::NothingToChoose { screen } => Some(screen),
        }
    }

    /// Whether the screen `runner` shows is known to have nothing to choose.
    pub(crate) fn has_nothing_to_choose(&self, runner: &EventRunner) -> bool {
        matches!(self, Self::NothingToChoose { screen } if *screen == ScreenSignature::of(runner))
    }

    /// The map, when it is ready for the screen `runner` shows now.
    pub(crate) fn ready_for(&self, runner: &EventRunner) -> Option<&NodeMap> {
        match self {
            Self::Ready { screen, map } if *screen == ScreenSignature::of(runner) => Some(map),
            _ => None,
        }
    }
}

/// How the finger that is dragging on a script screen is read. One mode for the whole drag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DragMode {
    /// No drag.
    Idle,
    /// The map is being built; the drag presses nothing meanwhile.
    Waiting,
    /// The selection follows the finger: it snaps to the item under it, and steps by distance
    /// where the finger is over none.
    Select,
    /// The drag does not select by place. On a [`TouchMap::Failed`] screen it is stepped by
    /// distance; with nothing to choose, or after a path that missed, it presses nothing.
    Ignored,
}
