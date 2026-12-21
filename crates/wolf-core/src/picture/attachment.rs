//! Pictures attached to characters: command 290 on a character (target 1), type 52 "Attach
//! Picture to Character".
//!
//! Each character keeps four attachment slots, one per [`AttachLayer`], each holding the IDs of
//! the pictures attached there and their "no map zoom" flag. A picture sits in one slot at most:
//! attaching it again moves it, from another slot of the same character or from another
//! character. Layer `-99` takes one picture off a character and `-100` all of them; any other
//! layer value changes nothing. Erasing the picture (command 150) takes it off its character,
//! a map transfer takes the pictures off the map's events (the party keeps theirs), and a load
//! of a Game.exe save replaces them all with the ones it holds (none before version `0x93`).
//!
//! A picture in [`AttachLayer::UnderCharacters`], [`AttachLayer::BehindCharacter`] or
//! [`AttachLayer::InFrontOfCharacter`] is drawn in the character pass instead of its own picture
//! slot; one in [`AttachLayer::PictureLayer`] keeps its slot and drawing order. Both are placed
//! relative to the character's screen anchor ([`Attachment::scale`]).

use std::collections::BTreeMap;

use crate::actor::RouteTarget;

/// Map zoom percentage at which a picture attached with the map zoom keeps its size.
const ACTUAL_SIZE: f64 = 100.0;

/// The slot of a character a picture is attached in (command 290 type 52, `int_args[5]`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AttachLayer {
    /// `-1` (slot 0): drawn under every character, anchored to the character's ground (no jump
    /// arc, no height off the ground).
    UnderCharacters,
    /// `0` (slot 1): drawn just before the character's sprite, anchored where it is drawn.
    BehindCharacter,
    /// `1` (slot 2): drawn just after the character's sprite, anchored where it is drawn.
    InFrontOfCharacter,
    /// `2` (slot 3): drawn in the picture's own slot and order, anchored where the character is
    /// drawn.
    PictureLayer,
}

impl AttachLayer {
    /// Whether a picture in this layer is drawn in the character pass and left out of its own
    /// picture slot.
    #[must_use]
    pub const fn in_character_pass(self) -> bool {
        !matches!(self, Self::PictureLayer)
    }

    /// Whether the anchor is the character's ground rather than where it is drawn: the jump arc
    /// and the height off the ground do not lift it.
    #[must_use]
    pub const fn on_ground(self) -> bool {
        matches!(self, Self::UnderCharacters)
    }
}

/// What command 290 type 52's layer argument does (`int_args[5]`, read as it is).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttachOp {
    /// `-1..=2`: attach the picture in this layer.
    Attach(AttachLayer),
    /// `-99`: take the picture off this character.
    DetachOne,
    /// `-100`: take every picture off this character.
    DetachAll,
    /// Any other value: nothing changes.
    NoOp,
}

impl AttachOp {
    /// The operation of the raw layer argument `layer`.
    #[must_use]
    pub const fn from_layer(layer: i32) -> Self {
        match layer {
            -1 => Self::Attach(AttachLayer::UnderCharacters),
            0 => Self::Attach(AttachLayer::BehindCharacter),
            1 => Self::Attach(AttachLayer::InFrontOfCharacter),
            2 => Self::Attach(AttachLayer::PictureLayer),
            -99 => Self::DetachOne,
            -100 => Self::DetachAll,
            _ => Self::NoOp,
        }
    }
}

/// Command 290 type 52 resolved: what happens to which picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PictureAttach {
    /// The picture's ID (`int_args[4]`, resolved as a reference).
    pub picture: i32,
    /// What the layer argument does (`int_args[5]`, as it is).
    pub op: AttachOp,
    /// `int_args[6]` (as it is) is not 0: the attached picture is not scaled with the map zoom.
    pub no_map_zoom: bool,
}

/// Where one picture is attached.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Attachment {
    /// The character the picture follows.
    pub owner: RouteTarget,
    /// The slot it is attached in.
    pub layer: AttachLayer,
    /// It keeps its size whatever the map zoom.
    pub no_map_zoom: bool,
}

impl Attachment {
    /// The factor the picture's offset from its character and its size take under a map zoom
    /// of `map_zoom_percent`: the zoom over 100, or 1 when [`Self::no_map_zoom`] is set.
    #[must_use]
    pub fn scale(&self, map_zoom_percent: i32) -> f64 {
        if self.no_map_zoom {
            1.0
        } else {
            f64::from(map_zoom_percent) / ACTUAL_SIZE
        }
    }
}

/// Every picture attached to a character, by picture ID.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PictureAttachments {
    by_picture: BTreeMap<i32, Attachment>,
}

impl PictureAttachments {
    /// Applies command 290 type 52 `attach` to `owner`.
    pub fn apply(&mut self, owner: RouteTarget, attach: PictureAttach) {
        match attach.op {
            AttachOp::Attach(layer) => {
                // One slot per picture: the new one replaces the old, on this character or
                // another.
                self.by_picture.insert(
                    attach.picture,
                    Attachment {
                        owner,
                        layer,
                        no_map_zoom: attach.no_map_zoom,
                    },
                );
            }
            AttachOp::DetachOne => {
                if self
                    .by_picture
                    .get(&attach.picture)
                    .is_some_and(|found| found.owner == owner)
                {
                    self.by_picture.remove(&attach.picture);
                }
            }
            AttachOp::DetachAll => self.by_picture.retain(|_, found| found.owner != owner),
            AttachOp::NoOp => {}
        }
    }

    /// Attaches to `owner` the pictures a save holds for it.
    pub(crate) fn restore(&mut self, owner: RouteTarget, held: &[(AttachLayer, i32, bool)]) {
        for &(layer, picture, no_map_zoom) in held {
            self.apply(
                owner,
                PictureAttach {
                    picture,
                    op: AttachOp::Attach(layer),
                    no_map_zoom,
                },
            );
        }
    }

    /// The pictures attached to `owner`, as a save holds them.
    pub(crate) fn of(&self, owner: RouteTarget) -> Vec<(AttachLayer, i32, bool)> {
        self.iter()
            .filter(|(_, found)| found.owner == owner)
            .map(|(picture, found)| (found.layer, picture, found.no_map_zoom))
            .collect()
    }

    /// Where picture `id` is attached, if it is.
    #[must_use]
    pub fn get(&self, id: i32) -> Option<&Attachment> {
        self.by_picture.get(&id)
    }

    /// Every attached picture, by ascending ID.
    pub fn iter(&self) -> impl Iterator<Item = (i32, &Attachment)> {
        self.by_picture.iter().map(|(&id, found)| (id, found))
    }

    /// Whether no picture is attached.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.by_picture.is_empty()
    }

    /// Whether picture `id` is drawn in the character pass instead of its own slot.
    #[must_use]
    pub fn in_character_pass(&self, id: i32) -> bool {
        self.get(id)
            .is_some_and(|found| found.layer.in_character_pass())
    }

    /// Takes picture `id` off its character (the picture was erased).
    pub fn forget(&mut self, id: i32) {
        self.by_picture.remove(&id);
    }

    /// Takes every picture off the map's events (a map transfer): the hero and the followers
    /// keep theirs.
    pub fn drop_map_events(&mut self) {
        self.by_picture
            .retain(|_, found| !matches!(found.owner, RouteTarget::Event(_)));
    }

    /// Takes every picture off every character.
    pub fn clear(&mut self) {
        self.by_picture.clear();
    }
}

crate::savestate::codec::persist_enum!(AttachLayer {
    0 => UnderCharacters {},
    1 => BehindCharacter {},
    2 => InFrontOfCharacter {},
    3 => PictureLayer {},
});
crate::savestate::codec::persist_struct!(Attachment {
    owner,
    layer,
    no_map_zoom
});
crate::savestate::codec::persist_struct!(PictureAttachments { by_picture });

#[cfg(test)]
mod tests {
    use super::*;

    fn attach(picture: i32, layer: i32) -> PictureAttach {
        PictureAttach {
            picture,
            op: AttachOp::from_layer(layer),
            no_map_zoom: false,
        }
    }

    #[test]
    fn layer_values_map_to_operations() {
        assert_eq!(
            AttachOp::from_layer(-1),
            AttachOp::Attach(AttachLayer::UnderCharacters)
        );
        assert_eq!(
            AttachOp::from_layer(2),
            AttachOp::Attach(AttachLayer::PictureLayer)
        );
        assert_eq!(AttachOp::from_layer(-99), AttachOp::DetachOne);
        assert_eq!(AttachOp::from_layer(-100), AttachOp::DetachAll);
        for other in [-2, 3, 52, -98, -101] {
            assert_eq!(AttachOp::from_layer(other), AttachOp::NoOp);
        }
    }

    #[test]
    fn reattaching_moves_the_picture_between_layers_and_characters() {
        let mut attachments = PictureAttachments::default();
        attachments.apply(RouteTarget::Hero, attach(5, 0));
        attachments.apply(RouteTarget::Hero, attach(5, 1));
        let found = attachments.get(5).copied();
        assert_eq!(
            found.map(|a| a.layer),
            Some(AttachLayer::InFrontOfCharacter)
        );
        attachments.apply(RouteTarget::Event(3), attach(5, -1));
        let found = attachments.get(5).copied();
        assert_eq!(found.map(|a| a.owner), Some(RouteTarget::Event(3)));
        assert_eq!(attachments.iter().count(), 1);
    }

    #[test]
    fn detach_one_and_all_only_touch_their_character() {
        let mut attachments = PictureAttachments::default();
        attachments.apply(RouteTarget::Hero, attach(1, 0));
        attachments.apply(RouteTarget::Hero, attach(2, 2));
        attachments.apply(RouteTarget::Event(4), attach(3, 1));
        // `-99` on a character the picture is not attached to changes nothing.
        attachments.apply(RouteTarget::Event(4), attach(1, -99));
        assert!(attachments.get(1).is_some());
        attachments.apply(RouteTarget::Hero, attach(1, -99));
        assert!(attachments.get(1).is_none());
        attachments.apply(RouteTarget::Hero, attach(9, -100));
        assert!(attachments.get(2).is_none());
        assert!(attachments.get(3).is_some());
        // Other layer values are no-ops.
        attachments.apply(RouteTarget::Event(4), attach(3, 7));
        assert_eq!(
            attachments.get(3).map(|a| a.layer),
            Some(AttachLayer::InFrontOfCharacter)
        );
    }

    #[test]
    fn map_transfer_keeps_the_party_attachments() {
        let mut attachments = PictureAttachments::default();
        attachments.apply(RouteTarget::Hero, attach(1, 0));
        attachments.apply(RouteTarget::Follower(0), attach(2, 0));
        attachments.apply(RouteTarget::Event(0), attach(3, 0));
        attachments.drop_map_events();
        let ids: Vec<i32> = attachments.iter().map(|(id, _)| id).collect();
        assert_eq!(ids, [1, 2]);
    }

    #[test]
    fn scale_follows_the_map_zoom_unless_told_not_to() {
        let zoomed = Attachment {
            owner: RouteTarget::Hero,
            layer: AttachLayer::BehindCharacter,
            no_map_zoom: false,
        };
        assert!((zoomed.scale(200) - 2.0).abs() < f64::EPSILON);
        let fixed = Attachment {
            no_map_zoom: true,
            ..zoomed
        };
        assert!((fixed.scale(200) - 1.0).abs() < f64::EPSILON);
    }
}
