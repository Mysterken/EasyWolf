//! Which numbers are screen positions that move with the camera.
//!
//! A position read off the map (a character's screen X or Y, a tile's screen position) is the
//! map position less the camera. The tags here follow how often the camera went into a variable
//! through sums and differences, so that a front end drawing the map through another camera than
//! the game's can move the pictures placed from one. Presentation only: no command reads a tag,
//! and none is saved.

use rustc_hash::FxHashMap;

use crate::savestate::StateError;
use crate::savestate::codec::{Persist, Reader, Writer};
use crate::variables::{EventScope, VarRef};

/// How many times the camera's origin went into a number, per axis `(x, y)`.
pub(crate) type CameraAxes = (i8, i8);

/// A number that stays where it is when the camera moves.
pub(crate) const NO_AXES: CameraAxes = (0, 0);
/// A screen X read off the map.
pub(crate) const SCREEN_X_AXES: CameraAxes = (1, 0);
/// A screen Y read off the map.
pub(crate) const SCREEN_Y_AXES: CameraAxes = (0, 1);

/// The axes of `a + b`.
pub(crate) const fn sum(a: CameraAxes, b: CameraAxes) -> CameraAxes {
    (a.0.saturating_add(b.0), a.1.saturating_add(b.1))
}

/// The axes of `a - b`: two positions read off the map cancel.
pub(crate) const fn difference(a: CameraAxes, b: CameraAxes) -> CameraAxes {
    (a.0.saturating_sub(b.0), a.1.saturating_sub(b.1))
}

/// A variable that can hold a tag.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum AxesSlot {
    Normal(u32),
    SelfVar {
        map_id: u32,
        event_id: u32,
        slot: usize,
    },
    CommonSelf {
        common_event: u32,
        slot: usize,
    },
}

impl AxesSlot {
    /// The variable `raw` refers to from `scope`, in a frame running `common_event`; `None`
    /// for a literal and for what takes no tag.
    pub(crate) fn of(raw: i32, scope: EventScope, common_event: Option<u32>) -> Option<Self> {
        let self_var = |event_id, slot| Self::SelfVar {
            map_id: scope.map_id,
            event_id,
            slot,
        };
        Some(match VarRef::decode(raw) {
            VarRef::Normal(n) => Self::Normal(n),
            VarRef::SelfVar(slot) => self_var(scope.event_id, slot),
            VarRef::MapEventSelf { event_id, slot } => self_var(event_id, slot),
            VarRef::CommonSelf(slot) => Self::CommonSelf {
                common_event: common_event?,
                slot,
            },
            VarRef::OtherCommonSelf { common_event, slot } => {
                Self::CommonSelf { common_event, slot }
            }
            _ => return None,
        })
    }
}

/// The tags of the variables that have one.
#[derive(Debug, Clone, Default)]
pub(crate) struct CameraTags(FxHashMap<AxesSlot, CameraAxes>);

impl CameraTags {
    /// The axes of the number in `slot`.
    pub(crate) fn get(&self, slot: Option<AxesSlot>) -> CameraAxes {
        slot.and_then(|slot| self.0.get(&slot).copied())
            .unwrap_or(NO_AXES)
    }

    /// Tags the number in `slot`; every write of a variable starts with [`NO_AXES`].
    pub(crate) fn set(&mut self, slot: Option<AxesSlot>, axes: CameraAxes) {
        // Most games never read a screen position: nothing to look up then.
        if axes == NO_AXES && self.0.is_empty() {
            return;
        }
        let Some(slot) = slot else {
            return;
        };
        if axes == NO_AXES {
            self.0.remove(&slot);
        } else {
            self.0.insert(slot, axes);
        }
    }
}

/// Tags are a drawing hint: they make no two stores differ.
impl PartialEq for CameraTags {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for CameraTags {}

/// Takes no bytes of a state, and a restore drops the tags of the variables it replaces.
impl Persist for CameraTags {
    fn save(&self, _: &mut Writer) {}

    fn load(_: &mut Reader<'_>) -> Result<Self, StateError> {
        Ok(Self::default())
    }
}
