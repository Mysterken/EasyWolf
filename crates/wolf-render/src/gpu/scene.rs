//! Scene translators: the CPU renderer's scene pieces as [`DrawList`] quads, produced by the very
//! walks the CPU draws with (the tile walk, the entity draws, the character/triangle interleave,
//! the panorama and fog lattices, the picture order and shapes), so both draw the same things in
//! the same painter order.

use std::collections::HashMap;
use std::ops::Range;

use wolf_core::fog::FogBlend;
use wolf_core::picture::BlendMode;

use super::draw_list::{DrawList, Paint, TexRef};
use super::key::TextureKey;
use crate::camera::Camera2D;
use crate::entity::{EntityBlit, RenderEntity, entity_blits, sort_by_depth, visible_entities};
use crate::fog::{Fog, fog_tiles};
use crate::panorama::{Panorama, panorama_tiles};
use crate::picture::{PictureLayer, PictureSlot};
use crate::scene::{CharacterStep, Scene, characters_and_triangles};
use crate::texture::{Rect, Texture};
use crate::tilemap::{LayerPass, StarFilter, TileMapView, walk_layer};

/// Appends scene pieces to a [`DrawList`]. Textures are keyed by `keys` once per translator
/// (a texture is looked up by address after its first use), so a tileset drawn as hundreds of
/// tiles is keyed once.
pub struct SceneQuads<'l, 'a> {
    list: &'l mut DrawList<'a>,
    keys: &'l mut dyn FnMut(&Texture) -> TextureKey,
    by_address: HashMap<usize, TexRef>,
}

impl std::fmt::Debug for SceneQuads<'_, '_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SceneQuads")
            .field("textures", &self.by_address.len())
            .finish_non_exhaustive()
    }
}

impl<'l, 'a> SceneQuads<'l, 'a> {
    /// A translator appending to `list`, keying textures with `keys` (a host's stable keys, or
    /// [`TextureKey::of_texture`]).
    pub fn new(
        list: &'l mut DrawList<'a>,
        keys: &'l mut dyn FnMut(&Texture) -> TextureKey,
    ) -> Self {
        Self {
            list,
            keys,
            by_address: HashMap::new(),
        }
    }

    /// The list being appended to.
    pub fn list(&mut self) -> &mut DrawList<'a> {
        self.list
    }

    fn texref(&mut self, texture: &'a Texture) -> TexRef {
        let address = std::ptr::from_ref(texture) as usize;
        if let Some(&texref) = self.by_address.get(&address) {
            return texref;
        }
        let texref = self.list.texture((self.keys)(texture), texture);
        self.by_address.insert(address, texref);
        texref
    }

    fn blit(&mut self, texture: &'a Texture, src: Rect, at: (i32, i32), paint: Paint) {
        let texref = self.texref(texture);
        self.list.blit(texref, src, at, paint);
    }

    /// The tiles of `layer` that pass `filter` ([`crate::tilemap::render_layer`]).
    pub fn tile_layer(
        &mut self,
        camera: &Camera2D,
        view: &TileMapView<'a>,
        layer: usize,
        filter: StarFilter,
    ) {
        self.tile_layer_rows(camera, view, layer, filter, None);
    }

    /// [`Self::tile_layer`] limited to the map rows `only_rows` ([`crate::tilemap::render_layer_rows`]).
    pub fn tile_layer_rows(
        &mut self,
        camera: &Camera2D,
        view: &TileMapView<'a>,
        layer: usize,
        filter: StarFilter,
        only_rows: Option<Range<u32>>,
    ) {
        let pass = LayerPass {
            layer_index: layer,
            filter,
            only_rows,
            culling: None,
        };
        walk_layer(camera, view, &pass, |tile| {
            self.blit(tile.texture, tile.src, tile.at, Paint::PLAIN);
        });
    }

    /// One entity: its shadow, then its graphic ([`crate::entity::draw_entity`]).
    pub fn entity(
        &mut self,
        camera: &Camera2D,
        entity: &RenderEntity<'a>,
        tileset: &'a Texture,
        tile_size: u32,
    ) {
        entity_blits(camera, entity, tileset, tile_size, |blit| match blit {
            EntityBlit::Toned {
                texture,
                src,
                at,
                opacity,
                tint,
            } => self.blit(texture, src, at, Paint::toned(opacity, tint)),
            EntityBlit::Stretched {
                texture,
                src,
                rect: (x1, y1, x2, y2),
                opacity,
            } => {
                let (Ok(w), Ok(h)) = (u32::try_from(x2 - x1), u32::try_from(y2 - y1)) else {
                    return;
                };
                let texref = self.texref(texture);
                self.list
                    .stretch(texref, src, (x1, y1), (w, h), Paint::with_opacity(opacity));
            }
        });
    }

    /// The entities that can reach a `frame`-sized target, in depth order
    /// ([`crate::entity::render_entities`]).
    pub fn entities(
        &mut self,
        camera: &Camera2D,
        entities: &[RenderEntity<'a>],
        (tileset, tile_size): (&'a Texture, u32),
        frame: (u32, u32),
    ) {
        let visible = visible_entities(entities, camera, frame, tile_size);
        for entity in sort_by_depth(visible, tile_size) {
            self.entity(camera, entity, tileset, tile_size);
        }
    }

    /// The panorama tiled over a `frame`-sized target ([`crate::panorama::render_panorama`]).
    pub fn panorama(&mut self, camera: &Camera2D, panorama: &Panorama<'a>, frame: (u32, u32)) {
        let texture = panorama.texture;
        let full = Rect::new(0, 0, texture.width, texture.height);
        let scroll = ((camera.x, camera.y), panorama.accum, panorama.scroll_flag);
        panorama_tiles(frame, texture, scroll, |x, y| {
            self.blit(texture, full, (x, y), Paint::PLAIN);
        });
    }

    /// The fog tiled over a `frame`-sized target ([`crate::fog::render_fog`]). The blend units
    /// round the fog's add, subtract and multiply as the pictures' (within 1 of the CPU's
    /// nearest rounding).
    pub fn fog(&mut self, fog: &Fog<'a>, frame: (u32, u32)) {
        let texture = fog.texture;
        let full = Rect::new(0, 0, texture.width, texture.height);
        let paint = Paint {
            blend: match fog.blend {
                FogBlend::Normal => BlendMode::Normal,
                FogBlend::Add => BlendMode::Add,
                FogBlend::Subtract => BlendMode::Subtract,
                FogBlend::Multiply => BlendMode::Multiply,
            },
            ..Paint::with_opacity(fog.alpha)
        };
        fog_tiles(frame, fog, |x, y| self.blit(texture, full, (x, y), paint));
    }

    /// The pictures of `slot` ([`PictureLayer::draw`]); returns the IDs of the pictures left to
    /// the CPU ([`PictureLayer::gpu_quads`]).
    pub fn pictures(
        &mut self,
        layer: &PictureLayer<'a>,
        slot: PictureSlot,
        frame: (u32, u32),
    ) -> Vec<i32> {
        let keys = &mut *self.keys;
        layer.gpu_quads(self.list, slot, frame, &mut |_, texture| keys(texture))
    }

    /// [`crate::scene::render_scene`] after its clear (the list's clear color): the panorama, the
    /// non-star tiles of layer 0, of the other layers, the characters, the star tiles of every
    /// layer, the fog.
    pub fn scene(&mut self, camera: &Camera2D, scene: &Scene<'a>, frame: (u32, u32)) {
        let view = &scene.tilemap;
        if let Some(panorama) = &scene.panorama {
            self.panorama(camera, panorama, frame);
        }
        let layers = view.map.layer_count as usize;
        for layer in 0..layers {
            self.tile_layer(camera, view, layer, StarFilter::NonStarOnly);
        }
        self.entities(
            camera,
            scene.entities,
            (view.texture, view.tile_size),
            frame,
        );
        for layer in 0..layers {
            self.tile_layer(camera, view, layer, StarFilter::StarOnly);
        }
        if let Some(fog) = &scene.fog {
            self.fog(fog, frame);
        }
    }

    /// [`crate::scene::render_scene_stacked`] without a map zoom, after its clear: `pictures`
    /// appends the pictures of each [`PictureSlot`] between the passes (usually through
    /// [`Self::pictures`]). A zoomed frame is not translated yet (the host draws it on the CPU).
    pub fn stacked(
        &mut self,
        camera: &Camera2D,
        scene: &Scene<'a>,
        frame: (u32, u32),
        pictures: &mut dyn FnMut(&mut Self, PictureSlot),
    ) {
        let view = &scene.tilemap;
        let layers = view.map.layer_count as usize;
        pictures(self, PictureSlot::UnderneathAll);
        if let Some(panorama) = &scene.panorama {
            self.panorama(camera, panorama, frame);
        }
        pictures(self, PictureSlot::AbovePanorama);
        for layer in 0..layers {
            self.tile_layer(camera, view, layer, StarFilter::NonStarOnly);
        }
        pictures(self, PictureSlot::AboveBaseTiles);
        characters_and_triangles(camera, scene, None, frame, |step| match step {
            CharacterStep::TriangleRows(rows) => {
                for layer in 0..layers {
                    let filter = StarFilter::TriangleChipsOnly;
                    self.tile_layer_rows(camera, view, layer, filter, Some(rows.clone()));
                }
            }
            CharacterStep::Entity(entity) => {
                self.entity(camera, entity, view.texture, view.tile_size);
            }
        });
        pictures(self, PictureSlot::AboveCharacters);
        for layer in 0..layers {
            self.tile_layer(camera, view, layer, StarFilter::StarChipsOnly);
        }
        pictures(self, PictureSlot::AboveStars);
        if let Some(fog) = &scene.fog {
            self.fog(fog, frame);
        }
    }
}
