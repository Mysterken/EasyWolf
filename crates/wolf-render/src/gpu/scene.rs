//! Scene translators: the CPU renderer's scene pieces as [`DrawList`] quads, produced by the very
//! walks the CPU draws with (the tile walk, the entity draws, the character/triangle interleave,
//! the panorama and fog lattices, the picture order and shapes), so both draw the same things in
//! the same painter order.

use std::collections::HashMap;
use std::ops::Range;

use wolf_core::fog::FogBlend;
use wolf_core::picture::BlendMode;

use super::draw_list::{
    DrawList, Effect, Filter, Paint, Quad, QuadPlacement, RowBand, Shape, TexRef,
};
use super::key::TextureKey;
use crate::camera::Camera2D;
use crate::entity::{EntityBlit, RenderEntity, entity_blits, sort_by_depth, visible_entities};
use crate::fog::{Fog, fog_quads, fog_quads_f32};
use crate::panorama::{Panorama, panorama_tiles, panorama_tiles_f32, panorama_tiles_zoomed};
use crate::picture::{PictureBakes, PictureLayer, PictureSlot};
use crate::scene::{CharacterStep, Scene, ToneSplit, characters_and_triangles, scene_mask};
use crate::screen_mask::{GpuMaskRun, ScreenMask};
use crate::texture::{Rect, Texture};
use crate::tilemap::{LayerPass, StarFilter, TileBlit, TileMapView, walk_layer};
use crate::zoom::{Rect4, ZoomedDraw};

mod zoomed;

/// How a scene is drawn at the display's resolution instead of the game's ([`SceneQuads::subpixel`]):
/// everything keeps its place in game pixels, the camera's fraction included, and is scaled onto a
/// larger target.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SceneTransform {
    /// Target pixels per game pixel, on each axis.
    pub scale: (f32, f32),
    /// How the map and its characters are sampled.
    pub filter: Filter,
}

impl SceneTransform {
    /// The placement of what is laid out in game pixels (pictures, window layers) on the same
    /// target, `shift` game pixels further along.
    #[must_use]
    pub fn placement(&self, shift: (f32, f32)) -> QuadPlacement {
        QuadPlacement {
            scale: self.scale,
            shift,
            smooth: matches!(
                self.filter,
                Filter::SharpBilinear | Filter::SharpBilinearToned
            ),
        }
    }
}

/// The fractions of a game pixel a scene drawn at the display's resolution is off the integer
/// positions it is given.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SubpixelDrift {
    /// What the pictures linked to the map scroll move by: the whole-pixel scroll they are laid
    /// out with, less the camera's.
    pub scroll: (f32, f32),
    /// How far past [`Fog::shift`] the fog has scrolled, `0..1` on each axis.
    pub fog: (f32, f32),
}

/// Appends scene pieces to a [`DrawList`]. Textures are keyed by `keys` once per translator
/// (a texture is looked up by address after its first use), so a tileset drawn as hundreds of
/// tiles is keyed once.
pub struct SceneQuads<'l, 'a> {
    list: &'l mut DrawList<'a>,
    keys: &'l mut dyn FnMut(&Texture) -> TextureKey,
    by_address: HashMap<usize, TexRef>,
    /// A map zoom: the panorama, the tiles and the characters drawn at their zoomed places.
    zoom: Option<ZoomedDraw>,
    /// The scene's tone split between the map and the pictures inside it ([`Self::toned`]).
    split: Option<&'l ToneSplit<'l>>,
    /// The map drawn so far took [`crate::SceneTone::map_only`] already: each map quad drawn now
    /// takes it in its paint.
    map_toned: bool,
    /// Drawing at the display's resolution ([`Self::subpixel`]).
    subpixel: Option<SceneTransform>,
    drift: SubpixelDrift,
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
            zoom: None,
            split: None,
            map_toned: false,
            subpixel: None,
            drift: SubpixelDrift::default(),
        }
    }

    /// This translator placing everything in fractional target pixels as `transform` says, so a
    /// camera between two game pixels scrolls in steps of a target pixel. `None` draws on the
    /// game's own integer pixels.
    #[must_use]
    pub fn subpixel(mut self, transform: Option<SceneTransform>) -> Self {
        self.subpixel = transform;
        self
    }

    /// The fractions the pictures and the fog are off their integer positions; read only with
    /// [`Self::subpixel`].
    #[must_use]
    pub fn drift(mut self, drift: SubpixelDrift) -> Self {
        self.drift = drift;
        self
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

    /// This translator drawing [`Self::stacked`] and [`Self::legacy`] under the map zoom `zoom`
    /// (`(center, percent)`; none or 100 % unzoomed) on a `frame`-sized target, sampling
    /// `bilinear`ly or nearest, as the CPU scene does: the panorama, the tiles, the shadows and
    /// the characters each stretched to its zoomed place, over the part of the map the zoomed
    /// screen shows. The pictures between the passes, the clear color and the fog are never
    /// zoomed.
    #[must_use]
    pub fn map_zoom(
        mut self,
        zoom: Option<((i32, i32), i32)>,
        bilinear: bool,
        frame: (u32, u32),
    ) -> Self {
        self.zoom = ZoomedDraw::new(zoom, bilinear, frame);
        self
    }

    /// Runs `draw`, clipped by `mask` when `masked` ([`GpuMaskRun`], a run of one).
    fn clipped(
        &mut self,
        mask: Option<&'a ScreenMask>,
        masked: bool,
        draw: impl FnOnce(&mut Self),
    ) {
        let mut run = GpuMaskRun::new(mask);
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
        let zoom = self.zoom;
        let subpixel = self.subpixel;
        let culling = zoom.map(|zoom| zoom.culling_camera(camera));
        let pass = LayerPass {
            layer_index: layer,
            filter,
            only_rows,
            culling: culling.as_ref(),
        };
        walk_layer(camera, view, &pass, |tile| match (subpixel, &zoom) {
            (Some(transform), _) => self.float_tile(camera, &tile, transform),
            (None, Some(zoom)) => {
                let rect = zoom.tile_rect(tile.at, (tile.src.width, tile.src.height));
                let image = (tile.texture, tile.src);
                self.stretch_to(image, rect, Paint::PLAIN, zoom.bilinear());
            }
            (None, None) => self.blit(tile.texture, tile.src, tile.at, Paint::PLAIN),
        });
    }

    /// One tile, or quarter of an autotile, at its exact place on the target.
    fn float_tile(&mut self, camera: &Camera2D, tile: &TileBlit<'a>, transform: SceneTransform) {
        let (x, y) = tile.world;
        let far = (x + tile.src.width as f32, y + tile.src.height as f32);
        let corners = (
            camera.world_to_screen_f32(x, y),
            camera.world_to_screen_f32(far.0, far.1),
        );
        let image = (tile.texture, tile.src);
        self.float_box(
            image,
            self.zoomed_box(corners),
            (transform, None),
            Paint::PLAIN,
        );
    }

    /// A box of the map in camera-relative game pixels, as the frame shows it: under a map zoom,
    /// at its zoomed place.
    fn zoomed_box(&self, (min, max): ((f32, f32), (f32, f32))) -> ((f32, f32), (f32, f32)) {
        match self.zoom {
            Some(zoom) => (zoom.project_f32(min), zoom.project_f32(max)),
            None => (min, max),
        }
    }

    /// How a piece of the map is sampled: as the map zoom's setting asks, or as `transform`
    /// does. A `toned` piece mixes taps already painted.
    fn map_filter(&self, transform: SceneTransform, toned: bool) -> Filter {
        let filter = if self.zoom.is_some_and(|zoom| zoom.bilinear()) {
            Filter::Bilinear
        } else {
            transform.filter
        };
        match filter {
            Filter::Bilinear if toned => Filter::BilinearToned,
            Filter::SharpBilinear if toned => Filter::SharpBilinearToned,
            other => other,
        }
    }

    /// The `src` region of `texture` over the box from `min` to `max` (game pixels, already
    /// zoomed), its rows from `band` on at the band's opacity.
    fn float_box(
        &mut self,
        (texture, src): (&'a Texture, Rect),
        (min, max): ((f32, f32), (f32, f32)),
        (transform, band): (SceneTransform, Option<RowBand>),
        paint: Paint,
    ) {
        let toned = band.is_some() || self.zoom.is_some();
        let filter = self.map_filter(transform, toned);
        let shape = transform
            .placement((0.0, 0.0))
            .float_axis(min, max, (false, false));
        let texture = self.texref(texture);
        let paint = self.map_paint(paint);
        self.list.push(Quad {
            texture,
            cell: src,
            shape,
            filter,
            paint,
            mask_color: [0; 3],
            band,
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
        if let Some(transform) = self.subpixel {
            self.entity_subpixel(camera, entity, (tileset, tile_size), transform);
            return;
        }
        if let Some(zoom) = self.zoom {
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
                blend,
            } => self.blit(
                texture,
                src,
                at,
                Paint {
                    blend,
                    ..Paint::toned(opacity, tint)
                },
            ),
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
        if let Some(transform) = self.subpixel {
            #[expect(
                clippy::cast_precision_loss,
                reason = "frame coordinates are small and exact in f32"
            )]
            let area = self.zoom.map_or_else(
                || (0.0, 0.0, frame.0 as f32, frame.1 as f32),
                |zoom| {
                    let (left, top, right, bottom) = zoom.unzoomed_view();
                    (left as f32, top as f32, right as f32, bottom as f32)
                },
            );
            panorama_tiles_f32(texture, scroll, area, |min, max| {
                let corners = self.zoomed_box((min, max));
                self.float_box((texture, full), corners, (transform, None), Paint::PLAIN);
            });
            return;
        }
        if let Some(zoom) = self.zoom {
            panorama_tiles_zoomed(texture, scroll, &zoom, |rect| {
                self.stretch_to((texture, full), rect, Paint::PLAIN, zoom.bilinear());
            });
            return;
        }
        panorama_tiles(frame, texture, scroll, |x, y| {
            self.blit(texture, full, (x, y), Paint::PLAIN);
        });
    }

    /// The fog drawn over a `frame`-sized target ([`crate::fog::render_fog`]). The blend units
    /// round the fog's add, subtract and multiply as the pictures' (within 1 of the CPU's
    /// nearest rounding).
    pub fn fog(&mut self, fog: &Fog<'a>, frame: (u32, u32)) {
        let texture = fog.texture;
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
        match self.subpixel {
            Some(transform) => {
                let drift = self.drift.fog;
                fog_quads_f32(frame, fog, drift, |src, min, max| {
                    self.fog_box((texture, src), (min, max), transform, paint);
                });
            }
            None => fog_quads(frame, fog, |src, at| self.blit(texture, src, at, paint)),
        }
        self.map_toned = toned;
    }

    /// A piece of the fog, which no map zoom moves.
    fn fog_box(
        &mut self,
        (texture, src): (&'a Texture, Rect),
        (min, max): ((f32, f32), (f32, f32)),
        transform: SceneTransform,
        paint: Paint,
    ) {
        let shape = transform
            .placement((0.0, 0.0))
            .float_axis(min, max, (false, false));
        let texture = self.texref(texture);
        let paint = self.map_paint(paint);
        self.list.push(Quad {
            texture,
            cell: src,
            shape,
            filter: transform.filter,
            paint,
            mask_color: [0; 3],
            band: None,
        });
    }

    /// The placement of the pictures inside the scene, when it is drawn at the display's
    /// resolution.
    fn picture_placement(&self) -> Option<QuadPlacement> {
        self.subpixel
            .map(|transform| transform.placement(self.drift.scroll))
    }

    /// The pictures of `slot` ([`PictureLayer::draw`]); returns the IDs of the pictures left to
    /// the CPU ([`PictureLayer::gpu_quads`]).
    pub fn pictures(
        &mut self,
        layer: &PictureLayer<'a>,
        slot: PictureSlot,
        frame: (u32, u32),
    ) -> Vec<i32> {
        let placement = self.picture_placement();
        let keys = &mut *self.keys;
        self.list.placed(placement, |list| {
            layer.gpu_quads(list, slot, frame, &mut |_, texture| keys(texture))
        })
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
        let placement = self.picture_placement();
        let keys = &mut *self.keys;
        self.list.placed(placement, |list| {
            layer.gpu_quads_baked(list, slot, frame, &mut |_, texture| keys(texture), bakes);
        });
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
        self.before_pictures(PictureSlot::BehindGround);
        insets(self, PictureSlot::BehindGround);
        for layer in 0..layers {
            self.scene_layer(camera, scene, layer, StarFilter::GroundPass);
        }
        self.before_pictures(PictureSlot::OverGround);
        insets(self, PictureSlot::OverGround);
        self.characters_and_triangles(camera, scene, frame);
        for layer in 0..layers {
            self.scene_layer(camera, scene, layer, StarFilter::AfterGroundPass);
        }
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
        let culling = self.zoom.map(|zoom| zoom.culling_camera(camera));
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
                    let placement = self.picture_placement();
                    let keys = &mut *self.keys;
                    self.list.placed(placement, |list| {
                        layer.gpu_placed(list, placed, frame, &mut |_, texture| keys(texture));
                    });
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
        self.before_pictures(PictureSlot::UnderneathAll);
        pictures(self, PictureSlot::UnderneathAll);
        if let Some(panorama) = &scene.panorama {
            self.panorama(camera, panorama, frame);
        }
        self.before_pictures(PictureSlot::AbovePanorama);
        pictures(self, PictureSlot::AbovePanorama);
        for layer in 0..layers {
            self.scene_layer(camera, scene, layer, StarFilter::GroundPass);
        }
        self.before_pictures(PictureSlot::AboveBaseTiles);
        pictures(self, PictureSlot::AboveBaseTiles);
        self.characters_and_triangles(camera, scene, frame);
        self.before_pictures(PictureSlot::AboveCharacters);
        pictures(self, PictureSlot::AboveCharacters);
        for layer in 0..layers {
            self.scene_layer(camera, scene, layer, StarFilter::StarChipsOnly);
        }
        self.before_pictures(PictureSlot::AboveStars);
        pictures(self, PictureSlot::AboveStars);
        if let Some(fog) = &scene.fog {
            self.fog(fog, frame);
        }
    }
}
