// crates/wolf-render/src/attached.rs
//! Pictures attached to characters (command 290 type 52, [`wolf_core::picture::PictureAttachments`])
//! placed for one frame.
//!
//! A character's screen anchor is the middle of its tile's bottom edge as the scene draws it:
//! `(ax, ay) = (x - camera_x + tile / 2, y - camera_y + tile)` with the character's shake in its
//! position, the screen shake in the camera and, on a looping map, the copy nearest the view
//! ([`crate::wrap_into_view`]). Where the character is drawn the jump arc and the height lift
//! `ay`; the layer under the characters ([`AttachLayer::UnderCharacters`]) stays on the ground.
//! The map zoom moves the anchor as it moves a character, `a + trunc((a - c) * (zoom - 100) /
//! 100)`, and the picture's own position and size are scaled by `s` ([`Attachment::scale`]): a
//! picture is drawn at `(anchor_x + x * s, anchor_y + y * s)` with its zoom times `s`, and a free
//! transform's corners are `corner * s + anchor`. A picture attached this way ignores its link to
//! the map scroll.
//!
//! Under a map zoom-in (above 100 %) the character pass is drawn unzoomed into a layer that is
//! zoomed afterwards, so the pictures of that pass are placed before the zoom: at the unzoomed
//! anchor, scaled by `s / zoom`, which the layer's zoom takes to the same place and size.

use std::collections::{BTreeMap, BTreeSet};

use wolf_core::actor::RouteTarget;
use wolf_core::picture::{AttachLayer, Attachment, Picture, Pictures};

use crate::camera::Camera2D;
use crate::entity::RenderEntity;

/// Zoom percentage at which the map is drawn as it is.
const ACTUAL_SIZE: i64 = 100;

/// The pictures of one draw slot, in drawing order: by ascending `(z_order, id)`.
pub type PlacedPictures = Vec<(i32, Picture)>;

/// The attached pictures of one frame, placed at their characters ([`Self::place`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AttachedPictures {
    /// The pictures drawn in the character pass or not at all: left out of their own slot.
    excluded: BTreeSet<i32>,
    /// The pictures of [`AttachLayer::PictureLayer`], placed: drawn in their own slot instead of
    /// the picture as it is.
    placed: BTreeMap<i32, Picture>,
    /// [`AttachLayer::UnderCharacters`]: drawn before every character.
    under: PlacedPictures,
    /// [`AttachLayer::BehindCharacter`], by the index of the character's entity.
    behind: BTreeMap<usize, PlacedPictures>,
    /// [`AttachLayer::InFrontOfCharacter`], by the index of the character's entity.
    front: BTreeMap<usize, PlacedPictures>,
}

/// How a frame's scene is seen: the camera the characters are drawn with (screen shake
/// included), the tile size and the map zoom `(center, percent)`.
#[derive(Debug, Clone, Copy)]
pub struct AttachView<'c> {
    /// The game frame's camera, moved by the screen shake.
    pub camera: &'c Camera2D,
    /// The map's tile size in pixels.
    pub tile_size: u32,
    /// The map zoom: its fixed screen point and its percentage.
    pub zoom: ((i32, i32), i32),
}

impl AttachedPictures {
    /// Places the attached pictures of `pictures` at their characters: `entities` are the
    /// scene's characters and `owners[i]` the character entity `i` draws. A picture whose
    /// character has no entity is left out of the character pass; in the picture layer it is
    /// drawn as it is.
    #[must_use]
    pub fn place(
        pictures: &Pictures,
        entities: &[RenderEntity<'_>],
        owners: &[RouteTarget],
        view: &AttachView<'_>,
    ) -> Self {
        let mut placed = Self::default();
        let attachments = pictures.attachments();
        if attachments.is_empty() {
            return placed;
        }
        // Drawing order inside a slot: `(z_order, id)`.
        let mut ordered: Vec<(i32, i32, Attachment)> = attachments
            .iter()
            .filter_map(|(id, found)| Some((pictures.get(id)?.z_order, id, *found)))
            .collect();
        ordered.sort_unstable_by_key(|&(z_order, id, _)| (z_order, id));
        for (_, id, found) in ordered {
            if found.layer.in_character_pass() {
                placed.excluded.insert(id);
            }
            let entity = owners.iter().position(|&owner| owner == found.owner);
            let (Some(index), Some(picture)) = (entity, pictures.get(id)) else {
                continue;
            };
            let Some(character) = entities.get(index) else {
                continue;
            };
            let anchor = screen_anchor(character, view, found.layer.on_ground());
            let percent = view.zoom.1;
            let scale = found.scale(percent);
            let (anchor, factor) = if found.layer.in_character_pass() && percent > 100 {
                // Drawn into the layer the zoom-in enlarges afterwards.
                (anchor, scale * 100.0 / f64::from(percent))
            } else {
                (project(anchor, view.zoom), scale)
            };
            let picture = place_picture(picture, anchor, factor);
            match found.layer {
                AttachLayer::UnderCharacters => placed.under.push((id, picture)),
                AttachLayer::BehindCharacter => {
                    placed.behind.entry(index).or_default().push((id, picture));
                }
                AttachLayer::InFrontOfCharacter => {
                    placed.front.entry(index).or_default().push((id, picture));
                }
                AttachLayer::PictureLayer => {
                    placed.placed.insert(id, picture);
                }
            }
        }
        placed
    }

    /// Whether nothing is attached.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.excluded.is_empty() && self.placed.is_empty()
    }

    /// Whether picture `id` is left out of its own picture slot.
    #[must_use]
    pub fn excludes(&self, id: i32) -> bool {
        self.excluded.contains(&id)
    }

    /// Picture `id` as its own slot draws it when it is attached in the picture layer.
    #[must_use]
    pub fn placed(&self, id: i32) -> Option<&Picture> {
        self.placed.get(&id)
    }

    /// The pictures drawn under every character, in drawing order.
    #[must_use]
    pub fn under(&self) -> &[(i32, Picture)] {
        &self.under
    }

    /// The pictures drawn just before entity `index`, in drawing order.
    #[must_use]
    pub fn behind(&self, index: usize) -> &[(i32, Picture)] {
        self.behind.get(&index).map_or(&[], Vec::as_slice)
    }

    /// The pictures drawn just after entity `index`, in drawing order.
    #[must_use]
    pub fn front(&self, index: usize) -> &[(i32, Picture)] {
        self.front.get(&index).map_or(&[], Vec::as_slice)
    }
}

/// `character`'s unzoomed anchor on screen: the middle of its tile's bottom edge, lifted by the
/// jump arc and the height unless `on_ground`.
fn screen_anchor(
    character: &RenderEntity<'_>,
    view: &AttachView<'_>,
    on_ground: bool,
) -> (i32, i32) {
    let lift = if on_ground { 0.0 } else { character.lift };
    let (x, y) = view
        .camera
        .world_to_screen(character.world_x, character.world_y - lift);
    let tile = i32::try_from(view.tile_size).unwrap_or(0);
    (x.saturating_add(tile / 2), y.saturating_add(tile))
}

/// `anchor` moved by the map zoom `(center, percent)` as a character is:
/// `a + trunc((a - c) * (percent - 100) / 100)`.
#[must_use]
pub fn project(anchor: (i32, i32), (center, percent): ((i32, i32), i32)) -> (i32, i32) {
    let axis = |a: i32, c: i32| {
        let shift =
            (i64::from(a) - i64::from(c)) * (i64::from(percent) - ACTUAL_SIZE) / ACTUAL_SIZE;
        i32::try_from(i64::from(a) + shift).unwrap_or(a)
    };
    (axis(anchor.0, center.0), axis(anchor.1, center.1))
}

/// `picture` placed at `anchor` with its position and size times `factor`; no longer linked to
/// the map scroll.
#[must_use]
pub fn place_picture(picture: &Picture, anchor: (i32, i32), factor: f64) -> Picture {
    #[allow(clippy::cast_possible_truncation)]
    let scaled = |value: i32| (f64::from(value) * factor) as i32;
    let mut placed = picture.clone();
    placed.link_to_scroll = false;
    let look = &mut placed.look;
    look.x = anchor.0.saturating_add(scaled(look.x));
    look.y = anchor.1.saturating_add(scaled(look.y));
    #[allow(clippy::cast_possible_truncation)]
    let zoom = |value: i32| (f64::from(value) * factor).round() as i32;
    look.zoom_width = zoom(look.zoom_width);
    look.zoom_height = zoom(look.zoom_height);
    if let Some(corners) = look.free_transform.as_mut() {
        for corner in corners.iter_mut() {
            *corner = (
                anchor.0.saturating_add(scaled(corner.0)),
                anchor.1.saturating_add(scaled(corner.1)),
            );
        }
    }
    placed
}

#[cfg(test)]
mod tests;
