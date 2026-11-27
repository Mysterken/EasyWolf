//! Scene translators: the CPU renderer's scene pieces as [`DrawList`] quads, produced by the very
//! walks the CPU draws with (the tile walk, the entity draws, the character/triangle interleave,
//! the panorama and fog lattices, the picture order and shapes), so both draw the same things in
//! the same painter order.

use std::collections::HashMap;
use std::ops::Range;

use wolf_core::fog::FogBlend;
use wolf_core::picture::BlendMode;

use super::draw_list::{DrawList, Effect, Filter, Paint, Quad, RowBand, Shape, TexRef};
use super::key::TextureKey;
use crate::camera::Camera2D;
use crate::color::Color;
use crate::entity::{EntityBlit, RenderEntity, entity_blits, sort_by_depth, visible_entities};
use crate::fog::{Fog, fog_tiles};
use crate::panorama::{Panorama, panorama_tiles, panorama_tiles_zoomed};
use crate::picture::{PictureBakes, PictureLayer, PictureSlot};
use crate::scene::{CharacterStep, Scene, ToneSplit, characters_and_triangles, scene_mask};
use crate::screen_mask::{GpuMaskRun, ScreenMask};
use crate::texture::{Rect, Texture};
use crate::tilemap::{LayerPass, StarFilter, TileMapView, walk_layer};
use crate::zoom::{Rect4, ZoomedDraw};

mod zoom_out;

/// A map zoom-in (above 100 %) as the CPU scene draws it: each map pass drawn into a layer of its
/// own, zoomed, and composited, with the pictures between the passes and the fog unzoomed. A
/// zoom-out (below 100 %) draws the map straight at its zoomed positions instead
/// ([`SceneQuads::map_zoom`]), and has no `LayerZoom`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LayerZoom {
    /// Screen point kept in place.
    pub center: (i32, i32),
    /// Zoom percentage, above 100.
    pub percent: i32,
    /// Bilinear sampling (`SystemInfo::picture_bilinear`).
    pub bilinear: bool,
}

impl LayerZoom {
    /// The layer zoom of the map zoom `zoom` (`(center, percent)`): `None` without a zoom, at
    /// 100 %, and for a zoom-out.
    #[must_use]
    pub fn zoom_in(zoom: Option<((i32, i32), i32)>, bilinear: bool) -> Option<Self> {
        let (center, percent) = zoom?;
        (percent > 100).then_some(Self {
            center,
            percent,
            bilinear,
        })
    }
}

/// Appends scene pieces to a [`DrawList`]. Textures are keyed by `keys` once per translator
/// (a texture is looked up by address after its first use), so a tileset drawn as hundreds of
/// tiles is keyed once.
pub struct SceneQuads<'l, 'a> {
    list: &'l mut DrawList<'a>,
    keys: &'l mut dyn FnMut(&Texture) -> TextureKey,
    by_address: HashMap<usize, TexRef>,
    zoom_in: Option<LayerZoom>,
    /// A map zoom-out: the panorama, the tiles and the characters drawn at their zoomed places.
    zoom_out: Option<ZoomedDraw>,
    /// The scene's tone split between the map and the pictures inside it ([`Self::toned`]).
    split: Option<&'l ToneSplit<'l>>,
    /// The map drawn so far took [`crate::SceneTone::map_only`] already: each map quad drawn now
    /// takes it in its paint.
    map_toned: bool,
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
            zoom_in: None,
            zoom_out: None,
            split: None,
            map_toned: false,
        }
    }

    /// This translator toning [`Self::stacked`] and [`Self::legacy`] as `split` says, as
    /// [`crate::render_scene_with_toned`] does: while the pictures take less of the tone than the
    /// map, the map drawn before the first inset slot that holds pictures is toned
    /// ([`Effect::Tone`]) before that slot, and every map quad after it takes the map's part in
    /// its paint ([`Paint::toned_by`]; a multiplied fog keeps its image). The host appends the tone
    /// the pictures share ([`Self::finish_tone`]) after the scene.
    #[must_use]
    pub fn toned(mut self, split: &'l ToneSplit<'l>) -> Self {
        self.split = Some(split);
        self
    }

    /// Before the pictures of `slot`: the first time a slot holds pictures while the tone is
    /// split, the map drawn so far takes the part of the tone the pictures do not.
    fn before_pictures(&mut self, slot: PictureSlot) {
        let Some(split) = self.split else {
            return;
        };
        if !self.map_toned && split.tone.is_split() && (split.occupied)(slot) {
            self.list.effect(Effect::Tone(split.tone.map_only));
            self.map_toned = true;
        }
    }

    /// The tone left for the whole scene once it is drawn ([`Self::toned`]): the tone the
    /// pictures share when the map was toned apart, else the map's whole tone; none without
    /// [`Self::toned`] or when it is neutral.
    #[must_use]
    pub fn finish_tone(&self) -> Option<[i32; 3]> {
        let split = self.split?;
        let left = if self.map_toned {
            split.tone.shared
        } else {
            split.tone.map()
        };
        (left != [0; 3]).then_some(left)
    }

    /// `paint` for a map quad: toned by the map's part of the tone once the map is toned apart.
    fn map_paint(&self, paint: Paint) -> Paint {
        match self.split {
            Some(split) if self.map_toned => paint.toned_by(split.tone.map_only),
            _ => paint,
        }
    }

    /// This translator drawing [`Self::stacked`] and [`Self::legacy`] under the map zoom-in
    /// `zoom` (none: unzoomed).
    #[must_use]
    pub fn zoomed_in(mut self, zoom: Option<LayerZoom>) -> Self {
        self.zoom_in = zoom;
        self.zoom_out = None;
        self
    }

    /// This translator drawing [`Self::stacked`] and [`Self::legacy`] under the map zoom `zoom`
    /// (`(center, percent)`; none or 100 % unzoomed) on a `frame`-sized target, sampling
    /// `bilinear`ly or nearest, as the CPU scene does: a zoom-in by layers ([`LayerZoom`]), a
    /// zoom-out with the panorama, the tiles, the shadows and the characters each stretched to
    /// its zoomed place, over the part of the map the zoomed screen shows. The pictures between
    /// the passes, the clear color and the fog are never zoomed.
    #[must_use]
    pub fn map_zoom(
        mut self,
        zoom: Option<((i32, i32), i32)>,
        bilinear: bool,
        frame: (u32, u32),
    ) -> Self {
        self.zoom_in = LayerZoom::zoom_in(zoom, bilinear);
        self.zoom_out = ZoomedDraw::new(zoom, bilinear, frame);
        self
    }

    /// Draws one map pass: into a layer that is zoomed and composited under a zoom-in, else
    /// straight into the frame.
    fn map_pass(&mut self, draw: impl FnOnce(&mut Self)) {
        let Some(zoom) = self.zoom_in else {
            return draw(self);
        };
        self.list.effect(Effect::BeginLayer);
        draw(self);
        self.list.effect(Effect::CompositeLayer {
            center: zoom.center,
            percent: zoom.percent,
            bilinear: zoom.bilinear,
        });
    }

    /// Zooms what the frame holds (the clear color, the legacy order's panorama) with black past
    /// its edge, as the CPU scene does before its zoomed passes.
    fn zoom_frame(&mut self) {
        if let Some(zoom) = self.zoom_in {
            self.list.effect(Effect::Zoom {
                center: zoom.center,
                percent: zoom.percent,
                outside: Color::BLACK,
                bilinear: zoom.bilinear,
            });
        }
    }

    /// Runs `draw`, clipped by `mask` when `masked` ([`GpuMaskRun`], a run of one).
    fn clipped(
        &mut self,
        mask: Option<&'a ScreenMask>,
        masked: bool,
        draw: impl FnOnce(&mut Self),
    ) {
        // A zoom-in's map passes draw into a layer, where no capture may run: not clipped (the
        // host gives no mask then, on the CPU as well).
        let mut run = GpuMaskRun::new(mask.filter(|_| self.zoom_in.is_none()));
        run.before(self.list, masked);
        draw(self);
        run.finish(self.list);
    }

    /// One tile layer of `scene`, clipped by the screen mask when the map's mask flag is on.
    fn scene_layer(
        &mut self,
        camera: &Camera2D,
        scene: &Scene<'a>,
        layer: usize,
        filter: StarFilter,
    ) {
        let (mask, map_masked) = scene_mask(scene);
        self.clipped(mask, map_masked, |quads| {
            quads.tile_layer(camera, &scene.tilemap, layer, filter);
        });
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
        let paint = self.map_paint(paint);
        self.list.blit(texref, src, at, paint);
    }

    /// The `src` region of `texture` stretched over the screen rectangle `rect`, nearest or
    /// `bilinear`: a map piece under a zoom-out (`ZoomedDraw::blit`).
    fn stretch_to(
        &mut self,
        (texture, src): (&'a Texture, Rect),
        rect: Rect4,
        paint: Paint,
        bilinear: bool,
    ) {
        let filter = if bilinear {
            Filter::Bilinear
        } else {
            Filter::Nearest
        };
        self.stretch_filtered((texture, src), rect, paint, (filter, None));
    }

    /// [`Self::stretch_to`] sampled as `filter` says, its cell's rows from `band` on at the
    /// band's opacity.
    fn stretch_filtered(
        &mut self,
        (texture, src): (&'a Texture, Rect),
        rect: Rect4,
        paint: Paint,
        (filter, band): (Filter, Option<RowBand>),
    ) {
        let (x1, y1, x2, y2) = rect;
        let (Ok(width), Ok(height)) = (u32::try_from(x2 - x1), u32::try_from(y2 - y1)) else {
            return;
        };
        let texture = self.texref(texture);
        let paint = self.map_paint(paint);
        self.list.push(Quad {
            texture,
            cell: src,
            shape: Shape::Axis {
                at: (x1, y1),
                size: (width, height),
                flip: (false, false),
            },
            filter,
            paint,
            mask_color: [0; 3],
            band,
        });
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

    /// [`Self::tile_layer`] limited to the map rows `only_rows` ([`crate::tilemap::render_layer_rows`]):
    /// rows of the view, which run past the map's edge (negative, or beyond its height) on a
    /// looping axis ([`TileMapView::map_loop`]), each the wrapped map row.
    pub fn tile_layer_rows(
        &mut self,
        camera: &Camera2D,
        view: &TileMapView<'a>,
        layer: usize,
        filter: StarFilter,
        only_rows: Option<Range<i32>>,
    ) {
        let zoom = self.zoom_out;
        let culling = zoom.map(|zoom| zoom.culling_camera(camera));
        let pass = LayerPass {
            layer_index: layer,
            filter,
            only_rows,
            culling: culling.as_ref(),
        };
        walk_layer(camera, view, &pass, |tile| match &zoom {
            Some(zoom) => {
                let rect = zoom.tile_rect(tile.at, (tile.src.width, tile.src.height));
                let image = (tile.texture, tile.src);
                self.stretch_to(image, rect, Paint::PLAIN, zoom.bilinear());
            }
            None => self.blit(tile.texture, tile.src, tile.at, Paint::PLAIN),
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
        // Fully transparent with no shadow: nothing to draw (an anchor-only character).
        if entity.opacity == 0 && entity.shadow.is_none() {
            return;
        }
        if let Some(zoom) = self.zoom_out {
            self.entity_zoomed(camera, entity, (tileset, tile_size), &zoom);
            return;
        }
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
                let paint = self.map_paint(Paint::with_opacity(opacity));
                self.list.stretch(texref, src, (x1, y1), (w, h), paint);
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
        if let Some(zoom) = self.zoom_out {
            panorama_tiles_zoomed(texture, scroll, &zoom, |rect| {
                self.stretch_to((texture, full), rect, Paint::PLAIN, zoom.bilinear());
            });
            return;
        }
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
        // A multiplied fog scales a frame toned already, so its image is kept.
        let toned = self.map_toned;
        if fog.blend == FogBlend::Multiply {
            self.map_toned = false;
        }
        fog_tiles(frame, fog, |x, y| self.blit(texture, full, (x, y), paint));
        self.map_toned = toned;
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

    /// The pictures of `slot` with the text and window pictures drawn from `bakes`
    /// ([`PictureLayer::gpu_quads_baked`]).
    pub fn baked_pictures(
        &mut self,
        layer: &PictureLayer<'a>,
        slot: PictureSlot,
        frame: (u32, u32),
        bakes: &'a PictureBakes,
    ) {
        let keys = &mut *self.keys;
        layer.gpu_quads_baked(
            self.list,
            slot,
            frame,
            &mut |_, texture| keys(texture),
            bakes,
        );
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
            self.scene_layer(camera, scene, layer, StarFilter::NonStarOnly);
        }
        let (mask, _) = scene_mask(scene);
        let visible = visible_entities(scene.entities, camera, frame, view.tile_size);
        let mut run = GpuMaskRun::new(mask);
        for entity in sort_by_depth(visible, view.tile_size) {
            run.before(self.list, entity.masked);
            self.entity(camera, entity, view.texture, view.tile_size);
        }
        run.finish(self.list);
        for layer in 0..layers {
            self.scene_layer(camera, scene, layer, StarFilter::StarOnly);
        }
        if let Some(fog) = &scene.fog {
            self.fog(fog, frame);
        }
    }

    /// [`crate::scene::render_scene_with`] (Game.exe's legacy picture order) after its clear,
    /// unzoomed or under a map zoom ([`Self::map_zoom`]): the panorama, the inset
    /// [`PictureSlot::BehindGround`], tile pass 0 (every
    /// layer per cell up to its first star or triangle tile), the inset
    /// [`PictureSlot::OverGround`], the characters with the triangle tiles between them, what
    /// pass 0 left of every layer, the fog. `insets` appends the pictures of each inset slot
    /// (usually through [`Self::pictures`]).
    pub fn legacy(
        &mut self,
        camera: &Camera2D,
        scene: &Scene<'a>,
        frame: (u32, u32),
        insets: &mut dyn FnMut(&mut Self, PictureSlot),
    ) {
        let view = &scene.tilemap;
        let layers = view.map.layer_count as usize;
        if let Some(panorama) = &scene.panorama {
            self.panorama(camera, panorama, frame);
        }
        self.zoom_frame();
        self.before_pictures(PictureSlot::BehindGround);
        insets(self, PictureSlot::BehindGround);
        self.map_pass(|quads| {
            for layer in 0..layers {
                quads.scene_layer(camera, scene, layer, StarFilter::GroundPass);
            }
        });
        self.before_pictures(PictureSlot::OverGround);
        insets(self, PictureSlot::OverGround);
        self.map_pass(|quads| {
            quads.characters_and_triangles(camera, scene, frame);
            for layer in 0..layers {
                quads.scene_layer(camera, scene, layer, StarFilter::AfterGroundPass);
            }
        });
        if let Some(fog) = &scene.fog {
            self.fog(fog, frame);
        }
    }

    /// The characters in depth order with the triangle tiles between them by row
    /// ([`characters_and_triangles`]).
    fn characters_and_triangles(
        &mut self,
        camera: &Camera2D,
        scene: &Scene<'a>,
        frame: (u32, u32),
    ) {
        let view = &scene.tilemap;
        let layers = view.map.layer_count as usize;
        let culling = self.zoom_out.map(|zoom| zoom.culling_camera(camera));
        let (mask, map_masked) = scene_mask(scene);
        characters_and_triangles(camera, scene, culling.as_ref(), frame, |step| match step {
            CharacterStep::TriangleRows(rows) => {
                self.clipped(mask, map_masked, |quads| {
                    for layer in 0..layers {
                        let filter = StarFilter::TriangleChipsOnly;
                        quads.tile_layer_rows(camera, view, layer, filter, Some(rows.clone()));
                    }
                });
            }
            CharacterStep::Entity(entity) => {
                self.clipped(mask, entity.masked, |quads| {
                    quads.entity(camera, entity, view.texture, view.tile_size);
                });
            }
            CharacterStep::Pictures(placed) => {
                if let Some(layer) = &scene.character_pictures {
                    let keys = &mut *self.keys;
                    let layer = PictureLayer {
                        mask: layer.mask.filter(|_| self.zoom_in.is_none()),
                        ..*layer
                    };
                    layer.gpu_placed(self.list, placed, frame, &mut |_, texture| keys(texture));
                }
            }
        });
    }

    /// [`crate::scene::render_scene_stacked`] after its clear, unzoomed or under a map zoom
    /// ([`Self::map_zoom`]): `pictures` appends the pictures of each [`PictureSlot`] between the
    /// passes (usually through [`Self::pictures`]).
    pub fn stacked(
        &mut self,
        camera: &Camera2D,
        scene: &Scene<'a>,
        frame: (u32, u32),
        pictures: &mut dyn FnMut(&mut Self, PictureSlot),
    ) {
        let view = &scene.tilemap;
        let layers = view.map.layer_count as usize;
        self.zoom_frame();
        self.before_pictures(PictureSlot::UnderneathAll);
        pictures(self, PictureSlot::UnderneathAll);
        if let Some(panorama) = &scene.panorama {
            self.map_pass(|quads| quads.panorama(camera, panorama, frame));
        }
        self.before_pictures(PictureSlot::AbovePanorama);
        pictures(self, PictureSlot::AbovePanorama);
        self.map_pass(|quads| {
            for layer in 0..layers {
                quads.scene_layer(camera, scene, layer, StarFilter::NonStarOnly);
            }
        });
        self.before_pictures(PictureSlot::AboveBaseTiles);
        pictures(self, PictureSlot::AboveBaseTiles);
        self.map_pass(|quads| quads.characters_and_triangles(camera, scene, frame));
        self.before_pictures(PictureSlot::AboveCharacters);
        pictures(self, PictureSlot::AboveCharacters);
        self.map_pass(|quads| {
            for layer in 0..layers {
                quads.scene_layer(camera, scene, layer, StarFilter::StarChipsOnly);
            }
        });
        self.before_pictures(PictureSlot::AboveStars);
        pictures(self, PictureSlot::AboveStars);
        if let Some(fog) = &scene.fog {
            self.fog(fog, frame);
        }
    }
}
