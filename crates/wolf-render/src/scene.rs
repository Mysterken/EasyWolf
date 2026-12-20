//! Three-pass scene compositing.

use crate::camera::Camera2D;
use crate::color::Color;
use crate::entity::{
    RenderEntity, draw_entity, draw_entity_zoomed, sort_by_depth, visible_entities,
};
use crate::fog::{Fog, render_fog};
use crate::framebuffer::FrameBuffer;
use crate::panorama::{Panorama, render_panorama, render_panorama_zoomed};
use crate::picture::{PictureLayer, PictureSlot};
use crate::scratch;
use crate::screen_mask::{SceneMask, ScreenMask};
use crate::tilemap::{StarFilter, TileMapView, render_layer_rows_zoomed, visible_span};
use crate::tone::{SceneTone, apply_screen_tone, toned_texture};
use crate::zoom::ZoomedDraw;
use wolf_core::fog::FogBlend;
use wolf_core::picture::Picture;

/// Everything drawn in one frame.
#[derive(Debug, Clone, Copy)]
pub struct Scene<'a> {
    /// The map: tiles, tileset and textures.
    pub tilemap: TileMapView<'a>,
    /// The player and visible map events, in any order: they are drawn
    /// depth-sorted ([`crate::entity::depth_sorted`]).
    pub entities: &'a [RenderEntity<'a>],
    /// Drawn over the clear color, beneath every tile.
    pub panorama: Option<Panorama<'a>>,
    /// The screen mask while it is active (command 290 target 3), for the map when its mask
    /// flag is on and the characters whose [`RenderEntity::masked`] is set. `None` clips nothing.
    pub mask: Option<SceneMask<'a>>,
    /// Drawn last, over every tile and character.
    pub fog: Option<Fog<'a>>,
    /// The pictures attached to the characters (command 290 type 52) drawn in the character pass,
    /// through [`PictureLayer::attached`]: those under every character first, then those behind
    /// and in front of each character around it ([`crate::AttachedPictures`]). `None` draws none.
    pub character_pictures: Option<PictureLayer<'a>>,
}

/// Renders a full frame: clear, the panorama, non-star tiles of every layer, the entities
/// in depth order, then star tiles of every layer over them.
pub fn render_scene(
    framebuffer: &mut FrameBuffer,
    camera: &Camera2D,
    scene: &Scene<'_>,
    clear_color: Color,
) {
    framebuffer.clear(clear_color);
    draw_panorama(framebuffer, camera, scene, None);
    draw_ground(framebuffer, camera, scene, None);
    draw_above_ground(framebuffer, camera, scene, None);
    draw_fog(framebuffer, scene);
}

/// The fog, the last thing of the map scene (Game.exe draws it after the
/// last tile layer). It is never zoomed with the map: the zoomed path
/// draws it over the zoomed layers.
fn draw_fog(framebuffer: &mut FrameBuffer, scene: &Scene<'_>) {
    if let Some(fog) = &scene.fog {
        render_fog(framebuffer, fog);
    }
}

/// One tile layer's tiles that pass `filter`, as the map is or, with `zoom`, zoomed.
fn draw_layer(
    framebuffer: &mut FrameBuffer,
    camera: &Camera2D,
    scene: &Scene<'_>,
    layer: usize,
    filter: StarFilter,
    zoom: Option<&ZoomedDraw>,
) {
    let (mask, map_masked) = scene_mask(scene);
    ScreenMask::clip_one(mask, framebuffer, map_masked, |framebuffer| {
        render_layer_rows_zoomed(
            framebuffer,
            camera,
            &scene.tilemap,
            layer,
            filter,
            None,
            zoom,
        );
    });
}

/// Tile layer 0, but for its star tiles.
fn draw_ground(
    framebuffer: &mut FrameBuffer,
    camera: &Camera2D,
    scene: &Scene<'_>,
    zoom: Option<&ZoomedDraw>,
) {
    draw_layer(framebuffer, camera, scene, 0, StarFilter::NonStarOnly, zoom);
}

/// The other layers, the characters, then the star tiles of every layer.
fn draw_above_ground(
    framebuffer: &mut FrameBuffer,
    camera: &Camera2D,
    scene: &Scene<'_>,
    zoom: Option<&ZoomedDraw>,
) {
    let layers = scene.tilemap.map.layer_count as usize;
    for layer in 1..layers {
        draw_layer(
            framebuffer,
            camera,
            scene,
            layer,
            StarFilter::NonStarOnly,
            zoom,
        );
    }
    let (mask, _) = scene_mask(scene);
    let visible = visible_entities(
        scene.entities,
        camera,
        (framebuffer.width, framebuffer.height),
        scene.tilemap.tile_size,
    );
    ScreenMask::clip_runs(
        mask,
        framebuffer,
        sort_by_depth(visible, scene.tilemap.tile_size),
        |entity| entity.masked,
        |framebuffer, entity| {
            draw_entity(
                framebuffer,
                camera,
                entity,
                scene.tilemap.texture,
                scene.tilemap.tile_size,
            );
        },
    );
    for layer in 0..layers {
        draw_layer(
            framebuffer,
            camera,
            scene,
            layer,
            StarFilter::StarOnly,
            zoom,
        );
    }
}

/// Tile pass 0: every layer, per cell, up to the first star or triangle tile.
fn draw_ground_pass(
    framebuffer: &mut FrameBuffer,
    camera: &Camera2D,
    scene: &Scene<'_>,
    zoom: Option<&ZoomedDraw>,
) {
    for layer in 0..scene.tilemap.map.layer_count as usize {
        draw_layer(
            framebuffer,
            camera,
            scene,
            layer,
            StarFilter::GroundPass,
            zoom,
        );
    }
}

/// The characters with the triangle (▲) tiles between them by row, then what
/// is left of every layer: Game.exe's passes `(1, row)` in the character sort
/// and `(2, -1)`, the same triangle rule as [`render_scene_stacked`]. A
/// triangle tile on a row above a character's foot row is behind it, so a
/// sprite taller than its tile (the heroine asleep, her head on a pillow one
/// row up) is drawn over the pillow, not under it.
fn draw_after_ground_pass(
    framebuffer: &mut FrameBuffer,
    camera: &Camera2D,
    scene: &Scene<'_>,
    zoom: Option<&ZoomedDraw>,
) {
    draw_characters_and_triangles(framebuffer, camera, scene, zoom);
    for layer in 0..scene.tilemap.map.layer_count as usize {
        draw_layer(
            framebuffer,
            camera,
            scene,
            layer,
            StarFilter::AfterGroundPass,
            zoom,
        );
    }
}

/// What the host draws inside the scene's passes, which no tile or
/// character covers, and the map zoom those passes take.
/// Game.exe's legacy picture order draws pictures between the background,
/// tile pass 0 and the characters; the zoom scales the map layers and the
/// characters but not those pictures.
pub struct SceneInsets<'a> {
    /// After the clear and the panorama, before tile pass 0.
    pub behind_ground: &'a mut dyn FnMut(&mut FrameBuffer),
    /// After tile pass 0, before the characters and the rest of the tiles.
    pub over_ground: &'a mut dyn FnMut(&mut FrameBuffer),
    /// The map zoom, `(center, percent)`; none, or 100 %, draws the map as
    /// it is.
    pub zoom: Option<((i32, i32), i32)>,
    /// Whether the zoom samples bilinearly (the game's picture draw mode) instead of nearest.
    pub bilinear_zoom: bool,
}

/// [`render_scene`] in Game.exe's legacy order, with `insets` drawn at their
/// points. The ground is tile pass 0: per cell, every layer up to
/// the first star or triangle tile, so the layers of the tiles under the
/// `over_ground` inset are not just layer 0. The rest is the characters and
/// what pass 0 left.
///
/// Under a map zoom (in or out) the panorama, the tiles and the characters are drawn
/// straight into the frame at their zoomed positions and sizes, over the part of the map the
/// zoomed screen shows (`ZoomedDraw`); the clear color, the insets and the fog are not
/// zoomed.
pub fn render_scene_with(
    framebuffer: &mut FrameBuffer,
    camera: &Camera2D,
    scene: &Scene<'_>,
    clear_color: Color,
    insets: &mut SceneInsets<'_>,
) {
    let mut toning = Toning::untoned();
    scene_with(framebuffer, camera, scene, clear_color, insets, &mut toning);
}

/// How a toned scene ([`render_scene_with_toned`], [`render_scene_stacked_toned`]) tones its map
/// apart from the pictures drawn inside it.
pub struct ToneSplit<'a> {
    /// The scene's tone.
    pub tone: SceneTone,
    /// Whether a picture slot holds pictures ([`crate::PictureLayer::has_pictures`]).
    pub occupied: &'a dyn Fn(PictureSlot) -> bool,
}

/// [`render_scene_with`], toned by `split`: the map takes the whole tone, the insets only
/// [`SceneTone::pictures`].
///
/// While the pictures share the map's whole tone (or no inset slot holds pictures) the scene is
/// drawn and toned once at the end. Otherwise the map drawn before the first inset slot that holds
/// pictures is toned before that slot; each map pass after it is drawn into a layer of its own,
/// toned and composited (source-over, as a zoomed pass is), and the fog is blended from its image
/// toned (a multiplied fog from its own image, which the toned frame already scales). The tone the
/// pictures share is applied to the whole scene at the end.
pub fn render_scene_with_toned(
    framebuffer: &mut FrameBuffer,
    camera: &Camera2D,
    scene: &Scene<'_>,
    clear_color: Color,
    insets: &mut SceneInsets<'_>,
    split: &ToneSplit<'_>,
) {
    let mut toning = Toning::split(split);
    scene_with(framebuffer, camera, scene, clear_color, insets, &mut toning);
}

/// [`render_scene_stacked`], toned by `split` as [`render_scene_with_toned`] tones its scene.
pub fn render_scene_stacked_toned(
    framebuffer: &mut FrameBuffer,
    camera: &Camera2D,
    scene: &Scene<'_>,
    clear_color: Color,
    stack: &mut PictureStack<'_>,
    split: &ToneSplit<'_>,
) {
    let mut toning = Toning::split(split);
    scene_stacked(framebuffer, camera, scene, clear_color, stack, &mut toning);
}

/// Where a scene stands with its tone: whether the map drawn so far is toned already.
struct Toning<'t> {
    /// The scene's tone.
    tone: SceneTone,
    /// Whether a picture slot holds pictures; `None` for an untoned scene.
    occupied: Option<&'t dyn Fn(PictureSlot) -> bool>,
    /// The map drawn so far took [`SceneTone::map_only`] already.
    toned: bool,
}

impl<'t> Toning<'t> {
    /// A scene drawn without a tone.
    fn untoned() -> Self {
        Self {
            tone: SceneTone::default(),
            occupied: None,
            toned: false,
        }
    }

    /// A scene toned as `split` says.
    fn split(split: &'t ToneSplit<'t>) -> Self {
        Self {
            tone: split.tone,
            occupied: Some(split.occupied),
            toned: false,
        }
    }

    /// Before the pictures of `slot`: the first time a slot holds pictures while the tone is
    /// split, the map drawn so far takes the part of the tone the pictures do not.
    fn before_pictures(&mut self, framebuffer: &mut FrameBuffer, slot: PictureSlot) {
        if !self.toned
            && self.tone.is_split()
            && self.occupied.is_some_and(|occupied| occupied(slot))
        {
            apply_screen_tone(framebuffer, self.tone.map_only);
            self.toned = true;
        }
    }

    /// The tone a map pass drawn now takes on its own: none until the map is toned.
    fn pass_tone(&self) -> Option<[i32; 3]> {
        self.toned.then_some(self.tone.map_only)
    }

    /// After the scene: the tone left for everything drawn.
    fn finish(&self, framebuffer: &mut FrameBuffer) {
        let left = if self.toned {
            self.tone.shared
        } else {
            self.tone.map()
        };
        apply_screen_tone(framebuffer, left);
    }
}

/// Draws one map pass with `draw`: straight onto `framebuffer`, or, once the map is toned, into a
/// transparent layer that is toned on its own and composited.
fn toned_pass(
    framebuffer: &mut FrameBuffer,
    toning: &Toning<'_>,
    draw: impl FnOnce(&mut FrameBuffer),
) {
    let Some(offsets) = toning.pass_tone() else {
        return draw(framebuffer);
    };
    let size = (framebuffer.width, framebuffer.height);
    scratch::with_frame(size, Color::TRANSPARENT, |layer| {
        draw(layer);
        if !is_blank(layer) {
            apply_screen_tone(layer, offsets);
            composite(framebuffer, layer);
        }
    });
}

/// The fog ([`draw_fog`]); once the map is toned, blended from its image toned, so it adds,
/// subtracts or covers what a toned scene would. A multiplied fog scales a frame that is toned
/// already, so its image is kept.
fn draw_toned_fog(framebuffer: &mut FrameBuffer, scene: &Scene<'_>, toning: &Toning<'_>) {
    let Some(fog) = &scene.fog else {
        return;
    };
    match toning.pass_tone() {
        Some(offsets) if fog.blend != FogBlend::Multiply => {
            let texture = toned_texture(fog.texture, offsets);
            render_fog(
                framebuffer,
                &Fog {
                    texture: &texture,
                    ..*fog
                },
            );
        }
        _ => render_fog(framebuffer, fog),
    }
}

/// [`render_scene_with`] with `toning`.
fn scene_with(
    framebuffer: &mut FrameBuffer,
    camera: &Camera2D,
    scene: &Scene<'_>,
    clear_color: Color,
    insets: &mut SceneInsets<'_>,
    toning: &mut Toning<'_>,
) {
    let screen = (framebuffer.width, framebuffer.height);
    let direct = ZoomedDraw::new(insets.zoom, insets.bilinear_zoom, screen);
    framebuffer.clear(clear_color);
    draw_panorama(framebuffer, camera, scene, direct.as_ref());
    toning.before_pictures(framebuffer, PictureSlot::BehindGround);
    (insets.behind_ground)(framebuffer);
    toned_pass(framebuffer, toning, |dest| {
        draw_ground_pass(dest, camera, scene, direct.as_ref());
    });
    toning.before_pictures(framebuffer, PictureSlot::OverGround);
    (insets.over_ground)(framebuffer);
    toned_pass(framebuffer, toning, |dest| {
        draw_after_ground_pass(dest, camera, scene, direct.as_ref());
    });
    draw_toned_fog(framebuffer, scene, toning);
    toning.finish(framebuffer);
}

/// What the host draws between the layers of a "Picture Behavior Ver 2"
/// scene ([`render_scene_stacked`]), and the map zoom those layers take.
pub struct PictureStack<'a> {
    /// Draws the pictures of one [`PictureSlot`] onto the frame. The map
    /// zoom never scales them.
    pub pictures: &'a mut dyn FnMut(&mut FrameBuffer, PictureSlot),
    /// The map zoom, `(center, percent)`; none, or 100 %, draws the map as
    /// it is.
    pub zoom: Option<((i32, i32), i32)>,
    /// Whether the zoom samples bilinearly (the game's picture draw mode) instead of nearest.
    pub bilinear_zoom: bool,
}

/// One compositing pass of the scene.
type ScenePass = fn(&mut FrameBuffer, &Camera2D, &Scene<'_>, Option<&ZoomedDraw>);

/// [`render_scene`] with the seven picture layers of Ver 2 between its
/// passes, bottom to top: the clear color, [`PictureSlot::UnderneathAll`],
/// the panorama, [`PictureSlot::AbovePanorama`], the base tile layers,
/// [`PictureSlot::AboveBaseTiles`], the characters with the triangle (▲)
/// tiles, [`PictureSlot::AboveCharacters`], the star (★) tiles,
/// [`PictureSlot::AboveStars`] and the fog. The screen-space layers above
/// are the host's, after the screen tone.
///
/// A triangle tile is drawn after the characters whose foot row
/// ([`RenderEntity::foot_row`]) is its own or above it, and before those
/// below it, except that a character with the "Above Characters" option
/// whose feet end on the row's bottom edge or below is drawn after it; a
/// star tile is drawn over every character. Under a map zoom, in or out, every map
/// pass is drawn straight into the frame at its zoomed positions and sizes over the part of the
/// map the zoomed screen shows (`ZoomedDraw`). The pictures are drawn between the passes and
/// the zoom never scales a picture, the clear color or the fog.
pub fn render_scene_stacked(
    framebuffer: &mut FrameBuffer,
    camera: &Camera2D,
    scene: &Scene<'_>,
    clear_color: Color,
    stack: &mut PictureStack<'_>,
) {
    let mut toning = Toning::untoned();
    scene_stacked(framebuffer, camera, scene, clear_color, stack, &mut toning);
}

/// [`render_scene_stacked`] with `toning`.
fn scene_stacked(
    framebuffer: &mut FrameBuffer,
    camera: &Camera2D,
    scene: &Scene<'_>,
    clear_color: Color,
    stack: &mut PictureStack<'_>,
    toning: &mut Toning<'_>,
) {
    let screen = (framebuffer.width, framebuffer.height);
    let direct = ZoomedDraw::new(stack.zoom, stack.bilinear_zoom, screen);
    framebuffer.clear(clear_color);
    toning.before_pictures(framebuffer, PictureSlot::UnderneathAll);
    (stack.pictures)(framebuffer, PictureSlot::UnderneathAll);
    let passes: [(ScenePass, PictureSlot); 4] = [
        (draw_panorama, PictureSlot::AbovePanorama),
        (draw_base_tiles, PictureSlot::AboveBaseTiles),
        (draw_characters_and_triangles, PictureSlot::AboveCharacters),
        (draw_star_tiles, PictureSlot::AboveStars),
    ];
    for (draw, slot) in passes {
        toned_pass(framebuffer, toning, |dest| {
            draw(dest, camera, scene, direct.as_ref());
        });
        toning.before_pictures(framebuffer, slot);
        (stack.pictures)(framebuffer, slot);
    }
    draw_toned_fog(framebuffer, scene, toning);
    toning.finish(framebuffer);
}

/// The panorama alone, over whatever is under it: tiled over the whole zoomed screen under a
/// direct map zoom.
fn draw_panorama(
    framebuffer: &mut FrameBuffer,
    camera: &Camera2D,
    scene: &Scene<'_>,
    zoom: Option<&ZoomedDraw>,
) {
    let Some(panorama) = &scene.panorama else {
        return;
    };
    match zoom {
        Some(zoom) => render_panorama_zoomed(
            framebuffer,
            panorama.texture,
            (camera.x, camera.y),
            panorama.accum,
            panorama.scroll_flag,
            zoom,
        ),
        None => render_panorama(
            framebuffer,
            panorama.texture,
            camera.x,
            camera.y,
            panorama.accum.0,
            panorama.accum.1,
            panorama.scroll_flag,
        ),
    }
}

/// Every layer's tiles that are below the first star or triangle tile of their cell.
fn draw_base_tiles(
    framebuffer: &mut FrameBuffer,
    camera: &Camera2D,
    scene: &Scene<'_>,
    zoom: Option<&ZoomedDraw>,
) {
    for layer in 0..scene.tilemap.map.layer_count as usize {
        draw_layer(
            framebuffer,
            camera,
            scene,
            layer,
            StarFilter::GroundPass,
            zoom,
        );
    }
}

/// Every layer's star tiles.
fn draw_star_tiles(
    framebuffer: &mut FrameBuffer,
    camera: &Camera2D,
    scene: &Scene<'_>,
    zoom: Option<&ZoomedDraw>,
) {
    for layer in 0..scene.tilemap.map.layer_count as usize {
        draw_layer(
            framebuffer,
            camera,
            scene,
            layer,
            StarFilter::StarChipsOnly,
            zoom,
        );
    }
}

/// The characters in depth order with the triangle tiles between them ([`characters_and_triangles`]).
/// Under a map zoom the characters and rows of the whole unzoomed view the zoomed
/// screen shows take part, and each character is drawn at its zoomed position and size.
fn draw_characters_and_triangles(
    framebuffer: &mut FrameBuffer,
    camera: &Camera2D,
    scene: &Scene<'_>,
    zoom: Option<&ZoomedDraw>,
) {
    let view = &scene.tilemap;
    let tile_size = view.tile_size;
    let culling = zoom.map(|zoom| zoom.culling_camera(camera));
    let frame = (framebuffer.width, framebuffer.height);
    let (mask, map_masked) = scene_mask(scene);
    characters_and_triangles(camera, scene, culling.as_ref(), frame, |step| match step {
        CharacterStep::TriangleRows(rows) => {
            ScreenMask::clip_one(mask, framebuffer, map_masked, |framebuffer| {
                for layer in 0..view.map.layer_count as usize {
                    render_layer_rows_zoomed(
                        framebuffer,
                        camera,
                        view,
                        layer,
                        StarFilter::TriangleChipsOnly,
                        Some(rows.clone()),
                        zoom,
                    );
                }
            });
        }
        CharacterStep::Pictures(placed) => {
            if let Some(layer) = &scene.character_pictures {
                layer.draw_placed(framebuffer, placed);
            }
        }
        CharacterStep::Entity(entity) => {
            ScreenMask::clip_one(mask, framebuffer, entity.masked, |framebuffer| match zoom {
                Some(zoom) => {
                    draw_entity_zoomed(framebuffer, camera, entity, view.texture, tile_size, zoom);
                }
                None => draw_entity(framebuffer, camera, entity, view.texture, tile_size),
            });
        }
    });
}

/// The scene's mask buffer, if any, and whether the map is clipped by it.
pub(crate) fn scene_mask<'a>(scene: &Scene<'a>) -> (Option<&'a ScreenMask>, bool) {
    scene.mask.map_or((None, false), |scene_mask| {
        (Some(scene_mask.mask), scene_mask.map)
    })
}

/// One step of [`characters_and_triangles`].
pub(crate) enum CharacterStep<'e, 'a> {
    /// The triangle (▲) tiles of these map rows, on every layer: rows of the view
    /// ([`crate::tilemap::visible_span`]), past the map's edge on a looping axis.
    TriangleRows(std::ops::Range<i32>),
    /// One character.
    Entity(&'e RenderEntity<'a>),
    /// Pictures attached to the characters, placed ([`Scene::character_pictures`]).
    Pictures(&'a [(i32, Picture)]),
}

/// Hands `step` the characters in depth order with the triangle tiles between them: each
/// character comes after the tiles of the rows above
/// [`RenderEntity::first_triangle_row_in_front`] and before the rest. `culling` is the camera
/// that culls the rows and characters when it is not the drawing camera (a map zoom); `frame` the drawn surface's size. The one walk the CPU rasterizer and the GPU batcher
/// share.
pub(crate) fn characters_and_triangles<'e>(
    camera: &Camera2D,
    scene: &Scene<'e>,
    culling: Option<&Camera2D>,
    frame: (u32, u32),
    mut step: impl FnMut(CharacterStep<'_, 'e>),
) {
    let view = &scene.tilemap;
    let tile_size = view.tile_size;
    let culling_camera = culling.unwrap_or(camera);
    let (_, rows) = visible_span(
        culling_camera,
        tile_size,
        (view.map.width, view.map.height),
        view.map_loop,
    );
    // A set with no triangle tile has none to draw between the characters.
    let triangles = view.tileset.has_triangle_tiles() && view.map.layer_count > 0;
    // The visible rows from `drawn` on have no triangle drawn yet.
    let mut drawn = rows.start;
    let mut triangles_to = |step: &mut dyn FnMut(CharacterStep<'_, 'e>), end: i32| {
        let end = end.clamp(drawn, rows.end);
        if end > drawn {
            if triangles {
                step(CharacterStep::TriangleRows(drawn..end));
            }
            drawn = end;
        }
    };
    let view_size = match culling {
        Some(_) => (
            culling_camera.viewport_width,
            culling_camera.viewport_height,
        ),
        None => frame,
    };
    let attached = scene
        .character_pictures
        .and_then(|layer| layer.attached)
        .filter(|attached| !attached.is_empty());
    let placed = |step: &mut dyn FnMut(CharacterStep<'_, 'e>), pictures: &'e [_]| {
        if !pictures.is_empty() {
            step(CharacterStep::Pictures(pictures));
        }
    };
    if let Some(attached) = attached {
        placed(&mut step, attached.under());
    }
    let visible = visible_entities(scene.entities, culling_camera, view_size, tile_size);
    for entity in crate::entity::sort_by_depth(visible, tile_size) {
        // The rows behind the entity. One with the "Above Characters" option is drawn after the
        // triangles of the row its feet end on too (a tray of bottles on a table made of ▲ tiles
        // is seen on the table). The pass-through characters come first in the depth order, all
        // of them before the ordinary ones: they take no part in the row walk, or one low on the
        // map would draw the rows above its feet before an ordinary character higher up, which
        // the tiles of its own row would then no longer hide.
        if entity.sub_bucket() != 0 {
            triangles_to(&mut step, entity.first_triangle_row_in_front(tile_size));
        }
        let index = attached.and_then(|_| {
            scene
                .entities
                .iter()
                .position(|candidate| std::ptr::eq(candidate, entity))
        });
        if let (Some(attached), Some(index)) = (attached, index) {
            placed(&mut step, attached.behind(index));
            step(CharacterStep::Entity(entity));
            placed(&mut step, attached.front(index));
        } else {
            step(CharacterStep::Entity(entity));
        }
    }
    triangles_to(&mut step, rows.end);
}

/// Whether every pixel of `layer` is transparent.
fn is_blank(layer: &FrameBuffer) -> bool {
    layer.pixels.iter().all(|pixel| pixel.a == 0)
}

/// `layer` over `dest`, pixel by pixel.
fn composite(dest: &mut FrameBuffer, layer: &FrameBuffer) {
    // Only the part both buffers cover, row by row.
    let width = dest.width.min(layer.width) as usize;
    let height = dest.height.min(layer.height) as usize;
    let (dest_stride, layer_stride) = (dest.width as usize, layer.width as usize);
    for y in 0..height {
        let (Some(from), Some(to)) = (
            layer.pixels.get(y * layer_stride..y * layer_stride + width),
            dest.pixels
                .get_mut(y * dest_stride..y * dest_stride + width),
        ) else {
            continue;
        };
        for (&src, dst) in from.iter().zip(to.iter_mut()) {
            match src.a {
                0 => {}
                u8::MAX => *dst = src,
                _ => *dst = src.blend_over(*dst),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entity::{Shadow, event_entities};
    use crate::panorama::Panorama;
    use crate::test_support::{solid_tiles_texture, test_event, test_map, test_page, test_tileset};
    use crate::texture::Texture;
    use pretty_assertions::assert_eq;
    use std::collections::HashMap;
    use wolf_core::Player;
    use wolf_core::collision::BASE_TILE_SLOT_OFFSET;
    use wolf_core::collision::NO_TILE;
    use wolf_parsers::tileset::passability::TRIANGLE_ABOVE;

    const TILE: u32 = 4;
    const PLAYER: Color = Color::rgb(200, 0, 200);

    /// A 3 x 4 sheet of 4 x 4 frames, all `PLAYER`.
    fn player_sheet() -> Texture {
        let size = 3 * TILE * 4 * TILE;
        Texture::from_rgba(3 * TILE, 4 * TILE, vec![PLAYER; size as usize]).unwrap()
    }

    #[test]
    fn composites_ground_player_and_overhead_star() {
        // 2 x 2 ground of tile 1 (green). Layer 2 holds star tile 4 (blue, top
        // half only) at (1, 1), where the player stands.
        let map = test_map(2, 2, &[&[1, 1, 1, 1], &[NO_TILE, NO_TILE, NO_TILE, 4]]);
        let tileset = test_tileset();
        let tiles = solid_tiles_texture(TILE);
        let player = Player::new(1, 1);
        let sheet = player_sheet();
        let entities = [RenderEntity::player(&player, &sheet, TILE)];
        let scene = Scene {
            tilemap: TileMapView {
                map: &map,
                tileset: &tileset,
                texture: &tiles,
                autotile_textures: &[],
                autotile_frame: 0,
                tile_size: TILE,
                map_loop: (false, false),
            },
            entities: &entities,
            panorama: None,
            mask: None,
            fog: None,
            character_pictures: None,
        };
        let camera = Camera2D::new(2 * TILE, 2 * TILE);
        let mut fb = FrameBuffer::new(2 * TILE, 2 * TILE);
        render_scene(&mut fb, &camera, &scene, Color::BLACK);

        // Ground everywhere the player and star are not.
        for (x, y) in [(0, 0), (7, 0), (0, 7), (3, 3)] {
            assert_eq!(
                fb.get_pixel(x, y),
                Some(Color::GREEN),
                "ground at ({x}, {y})"
            );
        }
        // The player covers the ground in the bottom half of tile (1, 1)...
        assert_eq!(fb.get_pixel(5, 6), Some(PLAYER));
        assert_eq!(fb.get_pixel(7, 7), Some(PLAYER));
        // ...and the star tile is drawn over the player in the top half.
        assert_eq!(fb.get_pixel(4, 4), Some(Color::BLUE));
        assert_eq!(fb.get_pixel(7, 5), Some(Color::BLUE));
    }

    #[test]
    fn a_looping_map_shows_its_other_side_and_the_character_standing_there() {
        // 2 x 2: green, red over red, green; the player on tile (1, 1).
        let map = test_map(2, 2, &[&[1, 3, 3, 1]]);
        let tileset = test_tileset();
        let tiles = solid_tiles_texture(TILE);
        let player = Player::new(1, 1);
        let sheet = player_sheet();
        // The view half a tile up and left of the map: its middle on the map's top-left corner.
        let mut camera = Camera2D::new(2 * TILE, 2 * TILE);
        camera.x = -(TILE as f32);
        camera.y = -(TILE as f32);
        let map_size = (2.0 * TILE as f32, 2.0 * TILE as f32);
        let draw = |loops: (bool, bool)| {
            let mut entities = [RenderEntity::player(&player, &sheet, TILE)];
            crate::entity::wrap_into_view(&mut entities, &camera, map_size, loops);
            let scene = Scene {
                tilemap: TileMapView {
                    map: &map,
                    tileset: &tileset,
                    texture: &tiles,
                    autotile_textures: &[],
                    autotile_frame: 0,
                    tile_size: TILE,
                    map_loop: loops,
                },
                entities: &entities,
                panorama: None,
                mask: None,
                fog: None,
                character_pictures: None,
            };
            let mut fb = FrameBuffer::new(2 * TILE, 2 * TILE);
            render_scene(&mut fb, &camera, &scene, Color::BLACK);
            fb
        };
        let looping = draw((true, true));
        // The top-left screen tile is map tile (-1, -1), i.e. (1, 1), where the player stands.
        assert_eq!(looping.get_pixel(1, 3), Some(PLAYER));
        assert_eq!(looping.get_pixel(5, 1), Some(Color::RED));
        assert_eq!(looping.get_pixel(1, 5), Some(Color::RED));
        assert_eq!(looping.get_pixel(5, 5), Some(Color::GREEN));
        // Without the loop that part of the view is the void, and the player is off-screen.
        let plain = draw((false, false));
        assert_eq!(plain.get_pixel(1, 3), Some(Color::BLACK));
        assert_eq!(plain.get_pixel(5, 1), Some(Color::BLACK));
        assert_eq!(plain.get_pixel(5, 5), Some(Color::GREEN));
    }

    /// The ground/player/star scene of `composites_ground_player_and_overhead_star`
    /// with a screen-sized fog adding `(10, 0, 0)` everywhere.
    fn fogged(draw: impl FnOnce(&mut FrameBuffer, &Camera2D, &Scene<'_>)) -> FrameBuffer {
        let map = test_map(2, 2, &[&[1, 1, 1, 1], &[NO_TILE, NO_TILE, NO_TILE, 4]]);
        let tileset = test_tileset();
        let tiles = solid_tiles_texture(TILE);
        let player = Player::new(1, 1);
        let sheet = player_sheet();
        let entities = [RenderEntity::player(&player, &sheet, TILE)];
        let side = 2 * TILE;
        let mist = Texture::from_rgba(
            side,
            side,
            vec![Color::rgb(10, 0, 0); (side * side) as usize],
        )
        .unwrap();
        let scene = Scene {
            tilemap: TileMapView {
                map: &map,
                tileset: &tileset,
                texture: &tiles,
                autotile_textures: &[],
                autotile_frame: 0,
                tile_size: TILE,
                map_loop: (false, false),
            },
            entities: &entities,
            panorama: None,
            mask: None,
            fog: Some(Fog {
                texture: &mist,
                origin: (0, 0),
                shift: (0, 0),
                blend: wolf_core::FogBlend::Add,
                alpha: 255,
            }),
            character_pictures: None,
        };
        let mut fb = FrameBuffer::new(2 * TILE, 2 * TILE);
        draw(&mut fb, &Camera2D::new(2 * TILE, 2 * TILE), &scene);
        fb
    }

    fn assert_fog_over_everything(fb: &FrameBuffer) {
        // Over the ground, the player (bottom half) and the star tile
        // (top half) alike.
        assert_eq!(fb.get_pixel(0, 0), Some(Color::rgb(10, 255, 0)));
        assert_eq!(fb.get_pixel(5, 6), Some(Color::rgb(210, 0, 200)));
        assert_eq!(fb.get_pixel(4, 4), Some(Color::rgb(10, 0, 255)));
    }

    #[test]
    fn the_fog_is_drawn_over_the_tiles_and_the_characters() {
        let fb = fogged(|fb, camera, scene| render_scene(fb, camera, scene, Color::BLACK));
        assert_fog_over_everything(&fb);
    }

    #[test]
    fn the_fog_is_drawn_last_in_the_layered_order_too() {
        let fb = fogged(|fb, camera, scene| {
            let mut nothing = |_: &mut FrameBuffer| {};
            let mut also_nothing = |_: &mut FrameBuffer| {};
            render_scene_with(
                fb,
                camera,
                scene,
                Color::BLACK,
                &mut SceneInsets {
                    behind_ground: &mut nothing,
                    over_ground: &mut also_nothing,
                    zoom: None,
                    bilinear_zoom: false,
                },
            );
        });
        assert_fog_over_everything(&fb);
    }

    #[test]
    fn the_fog_is_drawn_over_the_picture_insets() {
        let fb = fogged(|fb, camera, scene| {
            let mut behind = |dest: &mut FrameBuffer| dest.set_pixel(0, 0, Color::rgb(0, 0, 90));
            let mut over = |dest: &mut FrameBuffer| dest.set_pixel(1, 0, Color::rgb(0, 0, 80));
            render_scene_with(
                fb,
                camera,
                scene,
                Color::BLACK,
                &mut SceneInsets {
                    behind_ground: &mut behind,
                    over_ground: &mut over,
                    zoom: None,
                    bilinear_zoom: false,
                },
            );
        });
        // The inset behind the ground is covered by it; the one over the
        // ground shows, with the fog on it.
        assert_eq!(fb.get_pixel(0, 0), Some(Color::rgb(10, 255, 0)));
        assert_eq!(fb.get_pixel(1, 0), Some(Color::rgb(10, 0, 80)));
    }

    #[test]
    fn the_fog_is_drawn_over_a_zoomed_map_without_being_zoomed() {
        let fb = fogged(|fb, camera, scene| {
            let mut nothing = |_: &mut FrameBuffer| {};
            let mut also_nothing = |_: &mut FrameBuffer| {};
            render_scene_with(
                fb,
                camera,
                scene,
                Color::BLACK,
                &mut SceneInsets {
                    behind_ground: &mut nothing,
                    over_ground: &mut also_nothing,
                    zoom: Some(((TILE as i32, TILE as i32), 200)),
                    bilinear_zoom: false,
                },
            );
        });
        // A one-pixel fog is the same everywhere: every pixel took it.
        assert!(fb.pixels.iter().all(|p| p.r >= 10));
    }

    #[test]
    fn the_panorama_shows_through_transparent_ground_and_is_covered_by_tiles() {
        // Tile 5 is transparent, tile 1 green: the panorama fills only the
        // transparent cell and is cleared away by nothing else.
        let map = test_map(2, 1, &[&[5, 1]]);
        let tileset = test_tileset();
        let tiles = solid_tiles_texture(TILE);
        let backdrop = Texture::from_rgba(1, 1, vec![Color::RED]).unwrap();
        let scene = Scene {
            tilemap: TileMapView {
                map: &map,
                tileset: &tileset,
                texture: &tiles,
                autotile_textures: &[],
                autotile_frame: 0,
                tile_size: TILE,
                map_loop: (false, false),
            },
            entities: &[],
            panorama: Some(Panorama {
                texture: &backdrop,
                accum: (0.0, 0.0),
                scroll_flag: 1,
            }),
            mask: None,
            fog: None,
            character_pictures: None,
        };
        let mut fb = FrameBuffer::new(2 * TILE, TILE);
        render_scene(
            &mut fb,
            &Camera2D::new(2 * TILE, TILE),
            &scene,
            Color::BLACK,
        );
        assert_eq!(fb.get_pixel(0, 0), Some(Color::RED));
        assert_eq!(fb.get_pixel(TILE, 0), Some(Color::GREEN));
    }

    #[test]
    fn clears_before_drawing() {
        // Only an empty (-1) cell: nothing but the clear color is drawn.
        let map = test_map(1, 1, &[&[u32::MAX]]);
        let tileset = test_tileset();
        let tiles = solid_tiles_texture(TILE);
        let player = Player::new(5, 5); // off-screen
        let sheet = player_sheet();
        let entities = [RenderEntity::player(&player, &sheet, TILE)];
        let scene = Scene {
            tilemap: TileMapView {
                map: &map,
                tileset: &tileset,
                texture: &tiles,
                autotile_textures: &[],
                autotile_frame: 0,
                tile_size: TILE,
                map_loop: (false, false),
            },
            entities: &entities,
            panorama: None,
            mask: None,
            fog: None,
            character_pictures: None,
        };
        let mut fb = FrameBuffer::new(TILE, TILE);
        fb.clear(Color::RED);
        let clear = Color::rgb(1, 2, 3);
        render_scene(&mut fb, &Camera2D::new(TILE, TILE), &scene, clear);
        assert!(fb.pixels.iter().all(|&p| p == clear));
    }

    #[test]
    fn events_sit_between_ground_and_overhead_passes() {
        // 3 x 2 ground of tile 1 (green); layer 2 holds star tile 2 (blue) at
        // (2, 1). An NPC with 4 x 8 frames stands at (0, 1), so its head
        // covers tile (0, 0), where the player stands. A red tile event
        // stands under the star tile; an event without a graphic at (1, 1).
        let map = test_map(
            3,
            2,
            &[&[1; 6], &[NO_TILE, NO_TILE, NO_TILE, NO_TILE, NO_TILE, 2]],
        );
        let tileset = test_tileset();
        let tiles = solid_tiles_texture(TILE);
        let npc_color = Color::rgb(10, 20, 30);
        let mut textures = HashMap::new();
        textures.insert(
            "CharaChip/Npc.png".to_owned(),
            Texture::from_rgba(12, 32, vec![npc_color; 12 * 32]).unwrap(),
        );
        let events = [
            test_event(0, 0, 1, vec![test_page(-1, "CharaChip/Npc.png")]),
            test_event(1, 2, 1, vec![test_page(3, "")]),
            test_event(2, 1, 1, vec![test_page(-1, "")]),
        ];
        let player = Player::new(0, 0);
        let sheet = player_sheet();
        let mut entities = event_entities(&events, &[], |_| Some(0), &textures, &[], TILE, false);
        assert_eq!(entities.len(), 2, "the blank page is skipped");
        entities.push(RenderEntity::player(&player, &sheet, TILE));
        let scene = Scene {
            tilemap: TileMapView {
                map: &map,
                tileset: &tileset,
                texture: &tiles,
                autotile_textures: &[],
                autotile_frame: 0,
                tile_size: TILE,
                map_loop: (false, false),
            },
            entities: &entities,
            panorama: None,
            mask: None,
            fog: None,
            character_pictures: None,
        };
        let mut fb = FrameBuffer::new(3 * TILE, 2 * TILE);
        render_scene(
            &mut fb,
            &Camera2D::new(3 * TILE, 2 * TILE),
            &scene,
            Color::BLACK,
        );

        // The NPC, lower on screen, is drawn over the player on tile (0, 0).
        assert_eq!(fb.get_pixel(1, 1), Some(npc_color));
        assert_eq!(fb.get_pixel(2, 6), Some(npc_color));
        // The tile event covers the ground but not the star tile above it.
        assert_eq!(fb.get_pixel(9, 5), Some(Color::BLUE));
        // The event without a graphic leaves the ground visible.
        assert_eq!(fb.get_pixel(5, 5), Some(Color::GREEN));
    }

    /// The test floor: 4 x 4 pixels of green, a player at tile `(1, 1)` and a
    /// camera showing the whole map; `insets` are drawn into it.
    fn inset_scene(
        map_layers: &[&[u32]],
        zoom: Option<((i32, i32), i32)>,
        mut behind: impl FnMut(&mut FrameBuffer),
        mut over: impl FnMut(&mut FrameBuffer),
    ) -> FrameBuffer {
        let map = test_map(2, 2, map_layers);
        let tileset = test_tileset();
        let tiles = solid_tiles_texture(TILE);
        let player = Player::new(1, 1);
        let sheet = player_sheet();
        let entities = [RenderEntity::player(&player, &sheet, TILE)];
        let scene = Scene {
            tilemap: TileMapView {
                map: &map,
                tileset: &tileset,
                texture: &tiles,
                autotile_textures: &[],
                autotile_frame: 0,
                tile_size: TILE,
                map_loop: (false, false),
            },
            entities: &entities,
            panorama: None,
            mask: None,
            fog: None,
            character_pictures: None,
        };
        let mut fb = FrameBuffer::new(2 * TILE, 2 * TILE);
        render_scene_with(
            &mut fb,
            &Camera2D::new(2 * TILE, 2 * TILE),
            &scene,
            Color::BLACK,
            &mut SceneInsets {
                behind_ground: &mut behind,
                over_ground: &mut over,
                zoom,
                bilinear_zoom: false,
            },
        );
        fb
    }

    fn paint(color: Color) -> impl FnMut(&mut FrameBuffer) {
        move |fb| {
            for y in 0..fb.height {
                for x in 0..fb.width {
                    fb.set_pixel(x as i32, y as i32, color);
                }
            }
        }
    }

    fn nothing(_: &mut FrameBuffer) {}

    #[test]
    fn a_picture_over_the_ground_is_under_the_characters() {
        // The UTF-8 3.x game's -1825 over tile (13, 11): the event standing there is
        // drawn after it, so it shows through an opaque picture.
        let fb = inset_scene(&[&[1; 4]], None, nothing, paint(Color::RED));
        assert_eq!(fb.get_pixel(0, 0), Some(Color::RED), "covers the ground");
        assert_eq!(fb.get_pixel(5, 6), Some(PLAYER), "the player is over it");
    }

    #[test]
    fn a_picture_behind_the_ground_is_covered_by_tile_layer_0() {
        // Tile 5 is transparent: the picture shows there only.
        let fb = inset_scene(&[&[5, 1, 1, 1]], None, paint(Color::RED), nothing);
        assert_eq!(fb.get_pixel(0, 0), Some(Color::RED));
        assert_eq!(fb.get_pixel(TILE, 0), Some(Color::GREEN));
    }

    #[test]
    fn every_plain_layer_is_under_the_picture() {
        // Tile pass 0 draws all the priority 0 tiles of every layer before
        // a legacy picture: the red tile on layer 1 is covered.
        let gray = Color::rgb(9, 9, 9);
        let fb = inset_scene(
            &[&[1; 4], &[3, NO_TILE, NO_TILE, NO_TILE]],
            None,
            nothing,
            paint(gray),
        );
        assert_eq!(fb.get_pixel(0, 0), Some(gray));
        assert_eq!(fb.get_pixel(TILE, 0), Some(gray));
    }

    #[test]
    fn a_star_tile_ends_the_cells_walk_in_pass_0() {
        // Layer 0 holds star tiles (blue) at (0, 0) and (1, 0); layer 1 a
        // plain red tile above the first. Both cells wait for the pass
        // after the characters, the red tile over its star tile; the plain
        // ground of the bottom row stays under the picture.
        let gray = Color::rgb(9, 9, 9);
        let fb = inset_scene(
            &[&[2, 2, 1, 1], &[3, NO_TILE, NO_TILE, NO_TILE]],
            None,
            nothing,
            paint(gray),
        );
        assert_eq!(fb.get_pixel(0, 0), Some(Color::RED), "above the star");
        assert_eq!(fb.get_pixel(TILE, 0), Some(Color::BLUE), "star tile");
        assert_eq!(fb.get_pixel(0, TILE), Some(gray), "plain ground");
    }

    #[test]
    fn the_map_zoom_does_not_scale_the_pictures_in_the_scene() {
        // 200 % around the top-left corner: the ground is enlarged, the
        // inset's marker pixel at (1, 1) stays one pixel.
        let marker = Color::rgb(9, 8, 7);
        let mut stamp = |fb: &mut FrameBuffer| fb.set_pixel(1, 1, marker);
        let fb = inset_scene(&[&[1; 4]], Some(((0, 0), 200)), nothing, &mut stamp);
        assert_eq!(fb.get_pixel(1, 1), Some(marker));
        assert_eq!(fb.get_pixel(2, 2), Some(Color::GREEN), "not enlarged");
        assert_eq!(fb.get_pixel(0, 0), Some(Color::GREEN));
    }

    #[test]
    fn the_map_zoom_scales_the_ground_and_the_characters() {
        // 200 % around (0, 0): the player's 4 x 4 sprite at (4, 4) is an 8 x 8
        // one at (8, 8), off the 8 x 8 screen; the ground fills it and the
        // zoomed player is not visible at (5, 6).
        let fb = inset_scene(&[&[1; 4]], Some(((0, 0), 200)), nothing, nothing);
        assert_eq!(fb.get_pixel(5, 6), Some(Color::GREEN));
        // Zoomed around the player's own corner instead, it is enlarged.
        let fb = inset_scene(&[&[1; 4]], Some(((4, 4), 200)), nothing, nothing);
        assert_eq!(fb.get_pixel(7, 7), Some(PLAYER));
        assert_eq!(fb.get_pixel(3, 3), Some(Color::GREEN));
    }

    /// A `TILE` x `2 * TILE` frame sheet, all `PLAYER`.
    fn tall_sheet() -> Texture {
        let (w, h) = (3 * TILE, 4 * 2 * TILE);
        Texture::from_rgba(w, h, vec![PLAYER; (w * h) as usize]).unwrap()
    }

    /// Runs the stacked renderer and records what the frame held at `probe`
    /// when each slot was drawn.
    fn stacked(
        scene: &Scene<'_>,
        (view_w, view_h): (u32, u32),
        zoom: Option<((i32, i32), i32)>,
        probe: (u32, u32),
    ) -> (FrameBuffer, Vec<(PictureSlot, Option<Color>)>) {
        let camera = Camera2D::new(view_w, view_h);
        let mut fb = FrameBuffer::new(view_w, view_h);
        let mut seen = Vec::new();
        let mut pictures = |dest: &mut FrameBuffer, slot| {
            seen.push((slot, dest.get_pixel(probe.0, probe.1)));
        };
        render_scene_stacked(
            &mut fb,
            &camera,
            scene,
            Color::BLACK,
            &mut PictureStack {
                pictures: &mut pictures,
                zoom,
                bilinear_zoom: false,
            },
        );
        (fb, seen)
    }

    #[test]
    fn the_picture_layers_sit_between_the_map_passes() {
        // 2 x 2 map: ground of tile 1 (green); layer 1 holds a star tile
        // (blue) at (0, 0). Probing (0, 0).
        let map = test_map(2, 2, &[&[1, 1, 1, 1], &[2, NO_TILE, NO_TILE, NO_TILE]]);
        let tileset = test_tileset();
        let tiles = solid_tiles_texture(TILE);
        let scene = Scene {
            tilemap: TileMapView {
                map: &map,
                tileset: &tileset,
                texture: &tiles,
                autotile_textures: &[],
                autotile_frame: 0,
                tile_size: TILE,
                map_loop: (false, false),
            },
            entities: &[],
            panorama: None,
            mask: None,
            fog: None,
            character_pictures: None,
        };
        let (_, seen) = stacked(&scene, (2 * TILE, 2 * TILE), None, (0, 0));
        assert_eq!(
            seen,
            [
                (PictureSlot::UnderneathAll, Some(Color::BLACK)),
                (PictureSlot::AbovePanorama, Some(Color::BLACK)),
                (PictureSlot::AboveBaseTiles, Some(Color::GREEN)),
                (PictureSlot::AboveCharacters, Some(Color::GREEN)),
                (PictureSlot::AboveStars, Some(Color::BLUE)),
            ],
            "the star tile comes after the characters' layer and before the next"
        );
    }

    #[test]
    fn plain_and_star_tiles_above_a_triangle_tile_draw_over_it() {
        // Cell (0, 0): a triangle tile (red) on layer 0, a plain tile (green) on layer 1; cell
        // (1, 0): the same triangle tile with a star tile (blue) on layer 1. Each upper tile
        // ends on top of the triangle tile under it.
        let map = test_map(2, 1, &[&[3, 3], &[1, 2]]);
        let mut tileset = test_tileset();
        tileset.passability_flags[BASE_TILE_SLOT_OFFSET + 3] = TRIANGLE_ABOVE;
        let tiles = solid_tiles_texture(TILE);
        let scene = Scene {
            tilemap: TileMapView {
                map: &map,
                tileset: &tileset,
                texture: &tiles,
                autotile_textures: &[],
                autotile_frame: 0,
                tile_size: TILE,
                map_loop: (false, false),
            },
            entities: &[],
            panorama: None,
            mask: None,
            fog: None,
            character_pictures: None,
        };
        let (fb, _) = stacked(&scene, (2 * TILE, TILE), None, (0, 0));
        assert_eq!(
            fb.get_pixel(0, 0),
            Some(Color::GREEN),
            "plain over triangle"
        );
        assert_eq!(
            fb.get_pixel(TILE, 0),
            Some(Color::BLUE),
            "star over triangle"
        );
    }

    /// The tone of the split-tone tests: brightens red, darkens green and blue.
    const SPLIT_OFFSETS: [i32; 3] = [40, -60, -80];
    /// The color of the inside (negative-ID) picture of the split-tone tests.
    const INSIDE_PICTURE: Color = Color::rgb(128, 128, 128);

    /// `color` toned by `offsets` as the screen tone tones a pixel.
    fn toned(color: Color, offsets: [i32; 3]) -> Color {
        let mut pixel = FrameBuffer::new(1, 1);
        pixel.clear(color);
        apply_screen_tone(&mut pixel, offsets);
        pixel.get_pixel(0, 0).unwrap()
    }

    /// The 2 x 2 map of `the_picture_layers_sit_between_the_map_passes` (green ground, a blue
    /// star tile at (0, 0)) drawn by [`render_scene_stacked_toned`] at `SPLIT_OFFSETS`, with an
    /// inside picture of `INSIDE_PICTURE` over the top tile row in `slot`.
    fn split_toned(
        pictures_darken: bool,
        slot: PictureSlot,
        zoom: Option<((i32, i32), i32)>,
    ) -> FrameBuffer {
        let map = test_map(2, 2, &[&[1, 1, 1, 1], &[2, NO_TILE, NO_TILE, NO_TILE]]);
        let tileset = test_tileset();
        let tiles = solid_tiles_texture(TILE);
        let scene = Scene {
            tilemap: TileMapView {
                map: &map,
                tileset: &tileset,
                texture: &tiles,
                autotile_textures: &[],
                autotile_frame: 0,
                tile_size: TILE,
                map_loop: (false, false),
            },
            entities: &[],
            panorama: None,
            mask: None,
            fog: None,
            character_pictures: None,
        };
        let camera = Camera2D::new(2 * TILE, 2 * TILE);
        let mut fb = FrameBuffer::new(2 * TILE, 2 * TILE);
        let mut pictures = |dest: &mut FrameBuffer, at: PictureSlot| {
            if at != slot {
                return;
            }
            let tile = i32::try_from(TILE).unwrap();
            for (x, y) in (0..tile).flat_map(|y| (0..2 * tile).map(move |x| (x, y))) {
                dest.set_pixel(x, y, INSIDE_PICTURE);
            }
        };
        let occupied = |at: PictureSlot| at == slot;
        render_scene_stacked_toned(
            &mut fb,
            &camera,
            &scene,
            Color::BLACK,
            &mut PictureStack {
                pictures: &mut pictures,
                zoom,
                bilinear_zoom: false,
            },
            &ToneSplit {
                tone: SceneTone::new(SPLIT_OFFSETS, pictures_darken),
                occupied: &occupied,
            },
        );
        fb
    }

    #[test]
    fn before_3_06_an_inside_picture_takes_no_screen_tone() {
        let fb = split_toned(false, PictureSlot::AboveBaseTiles, None);
        // The map takes the whole tone...
        assert_eq!(
            fb.get_pixel(1, 6),
            Some(toned(Color::GREEN, SPLIT_OFFSETS)),
            "ground"
        );
        // ...the star tile still covers the picture under it, toned...
        assert_eq!(
            fb.get_pixel(1, 1),
            Some(toned(Color::BLUE, SPLIT_OFFSETS)),
            "star over the picture"
        );
        // ...and the picture is brightened but not darkened.
        assert_eq!(
            fb.get_pixel(6, 1),
            Some(Color::rgb(168, 128, 128)),
            "picture"
        );
    }

    #[test]
    fn from_3_06_an_inside_picture_takes_the_darkening_too() {
        let fb = split_toned(true, PictureSlot::AboveBaseTiles, None);
        assert_eq!(
            fb.get_pixel(1, 6),
            Some(toned(Color::GREEN, SPLIT_OFFSETS)),
            "ground"
        );
        assert_eq!(
            fb.get_pixel(1, 1),
            Some(toned(Color::BLUE, SPLIT_OFFSETS)),
            "star over the picture"
        );
        // Red brightened (128 + 40), green and blue darkened (128 * 195 / 255, 128 * 175 / 255).
        assert_eq!(fb.get_pixel(6, 1), Some(Color::rgb(168, 97, 87)), "picture");
        assert_eq!(
            fb.get_pixel(6, 1),
            Some(toned(INSIDE_PICTURE, SPLIT_OFFSETS))
        );
    }

    #[test]
    fn a_zoomed_in_map_pass_after_an_inside_picture_takes_the_whole_tone() {
        // 200 % around (0, 0): the star tile at (0, 0) fills the screen, drawn in a zoomed pass
        // after the pictures above the panorama, which it covers.
        for pictures_darken in [false, true] {
            let fb = split_toned(
                pictures_darken,
                PictureSlot::AbovePanorama,
                Some(((0, 0), 200)),
            );
            for (x, y) in [(1, 1), (7, 7)] {
                assert_eq!(
                    fb.get_pixel(x, y),
                    Some(toned(Color::BLUE, SPLIT_OFFSETS)),
                    "({x}, {y}), pictures darken: {pictures_darken}"
                );
            }
        }
        // Above the stars the picture lies over the zoomed map and keeps its own tone.
        let fb = split_toned(false, PictureSlot::AboveStars, Some(((0, 0), 200)));
        assert_eq!(fb.get_pixel(6, 1), Some(toned(INSIDE_PICTURE, [40, 0, 0])));
        assert_eq!(fb.get_pixel(6, 6), Some(toned(Color::BLUE, SPLIT_OFFSETS)));
    }

    /// A 2 x 2 map at the left of a 3 x 2 tile frame cleared to `CLEAR` (the right tile column is
    /// bare), with an inside picture over the top tile row in `slot`, its map tiles at
    /// `tile_alpha` and `fog` over it, toned at `offsets`.
    fn bordered_toned(
        offsets: [i32; 3],
        pictures_darken: bool,
        slot: PictureSlot,
        tile_alpha: u8,
        fog: Option<Fog<'_>>,
    ) -> FrameBuffer {
        const CLEAR: Color = Color::rgb(8, 8, 10);
        let map = test_map(2, 2, &[&[1, 1, 1, 1], &[2, NO_TILE, NO_TILE, NO_TILE]]);
        let tileset = test_tileset();
        let mut tiles = solid_tiles_texture(TILE);
        for pixel in &mut tiles.pixels {
            pixel.a = pixel.a.min(tile_alpha);
        }
        let tiles = Texture::from_rgba(tiles.width, tiles.height, tiles.pixels).unwrap();
        let scene = Scene {
            tilemap: TileMapView {
                map: &map,
                tileset: &tileset,
                texture: &tiles,
                autotile_textures: &[],
                autotile_frame: 0,
                tile_size: TILE,
                map_loop: (false, false),
            },
            entities: &[],
            panorama: None,
            mask: None,
            fog,
            character_pictures: None,
        };
        let camera = Camera2D::new(3 * TILE, 2 * TILE);
        let mut fb = FrameBuffer::new(3 * TILE, 2 * TILE);
        let tile = i32::try_from(TILE).unwrap();
        let mut pictures = |dest: &mut FrameBuffer, at: PictureSlot| {
            if at == slot {
                for (x, y) in (0..tile).flat_map(|y| (0..tile).map(move |x| (x, y))) {
                    dest.set_pixel(x, y, INSIDE_PICTURE);
                }
            }
        };
        let occupied = |at: PictureSlot| at == slot;
        render_scene_stacked_toned(
            &mut fb,
            &camera,
            &scene,
            CLEAR,
            &mut PictureStack {
                pictures: &mut pictures,
                zoom: None,
                bilinear_zoom: false,
            },
            &ToneSplit {
                tone: SceneTone::new(offsets, pictures_darken),
                occupied: &occupied,
            },
        );
        fb
    }

    #[test]
    fn positive_offsets_are_added_once_over_the_whole_scene() {
        let slot = PictureSlot::AboveStars;
        let plain = bordered_toned([0; 3], false, slot, 255, None);
        for pictures_darken in [false, true] {
            let fb = bordered_toned([25; 3], pictures_darken, slot, 255, None);
            for (got, was) in fb.pixels.iter().zip(&plain.pixels) {
                assert_eq!(
                    *got,
                    toned(*was, [25; 3]),
                    "pictures darken: {pictures_darken}"
                );
            }
            // The bare border, the ground and the picture, each exactly 25 up.
            assert_eq!(fb.get_pixel(2 * TILE, 1), Some(Color::rgb(33, 33, 35)));
            assert_eq!(fb.get_pixel(1, TILE + 1), Some(Color::rgb(25, 255, 25)));
            assert_eq!(fb.get_pixel(1, 1), Some(Color::rgb(153, 153, 153)));
        }
    }

    #[test]
    fn mixed_offsets_darken_by_scale_and_brighten_by_one_add() {
        let slot = PictureSlot::AboveStars;
        let offsets = [-50, 25, 0];
        let plain = bordered_toned([0; 3], false, slot, 255, None);
        for pictures_darken in [false, true] {
            let fb = bordered_toned(offsets, pictures_darken, slot, 255, None);
            for at in [(2 * TILE, 1), (1, TILE + 1)] {
                let was = plain.get_pixel(at.0, at.1).unwrap();
                assert_eq!(fb.get_pixel(at.0, at.1), Some(toned(was, offsets)));
            }
            let picture = if pictures_darken {
                Color::rgb(102, 153, 128)
            } else {
                Color::rgb(128, 153, 128)
            };
            assert_eq!(fb.get_pixel(1, 1), Some(picture), "{pictures_darken}");
        }
    }

    #[test]
    fn positive_offsets_are_added_once_over_translucent_layers_and_fog() {
        let fog_image = Texture::from_rgba(
            TILE,
            TILE,
            vec![Color::rgb(60, 40, 20); (TILE * TILE) as usize],
        )
        .unwrap();
        let fog = Fog {
            texture: &fog_image,
            origin: (0, 0),
            shift: (0, 0),
            blend: FogBlend::Add,
            alpha: 255,
        };
        // A picture below the map passes splits the scene for every later pass.
        let slot = PictureSlot::BehindGround;
        let plain = bordered_toned([0; 3], false, slot, 128, Some(fog));
        let fb = bordered_toned([25; 3], false, slot, 128, Some(fog));
        for (got, was) in fb.pixels.iter().zip(&plain.pixels) {
            assert_eq!(*got, toned(*was, [25; 3]));
        }
    }

    #[test]
    fn the_panorama_is_between_the_two_lowest_picture_layers() {
        let map = test_map(1, 1, &[&[5]]);
        let tileset = test_tileset();
        let tiles = solid_tiles_texture(TILE);
        let sky = Texture::from_rgba(TILE, TILE, vec![Color::RED; (TILE * TILE) as usize]).unwrap();
        let scene = Scene {
            tilemap: TileMapView {
                map: &map,
                tileset: &tileset,
                texture: &tiles,
                autotile_textures: &[],
                autotile_frame: 0,
                tile_size: TILE,
                map_loop: (false, false),
            },
            entities: &[],
            panorama: Some(Panorama {
                texture: &sky,
                accum: (0.0, 0.0),
                scroll_flag: 0,
            }),
            mask: None,
            fog: None,
            character_pictures: None,
        };
        let (_, seen) = stacked(&scene, (TILE, TILE), None, (1, 1));
        assert_eq!(seen[0], (PictureSlot::UnderneathAll, Some(Color::BLACK)));
        assert_eq!(seen[1], (PictureSlot::AbovePanorama, Some(Color::RED)));
    }

    /// A 1 x 3 map of green ground whose row 1 has a triangle (▲) tile (red),
    /// with the tall player at `row`.
    fn triangle_frame(row: i32) -> FrameBuffer {
        triangle_frame_with(row, false)
    }

    /// [`triangle_frame`] with the player's "Above Characters" option as `above`.
    fn triangle_frame_with(row: i32, above: bool) -> FrameBuffer {
        use wolf_parsers::tileset::passability::TRIANGLE_ABOVE;
        let map = test_map(1, 3, &[&[1, 1, 1], &[NO_TILE, 3, NO_TILE]]);
        let mut tileset = test_tileset();
        tileset.passability_flags[wolf_core::collision::BASE_TILE_SLOT_OFFSET + 3] = TRIANGLE_ABOVE;
        let tiles = solid_tiles_texture(TILE);
        let player = Player::new(0, row);
        let sheet = tall_sheet();
        let mut entity = RenderEntity::player(&player, &sheet, TILE);
        entity.above_characters = above;
        let entities = [entity];
        let scene = Scene {
            tilemap: TileMapView {
                map: &map,
                tileset: &tileset,
                texture: &tiles,
                autotile_textures: &[],
                autotile_frame: 0,
                tile_size: TILE,
                map_loop: (false, false),
            },
            entities: &entities,
            panorama: None,
            mask: None,
            fog: None,
            character_pictures: None,
        };
        stacked(&scene, (TILE, 3 * TILE), None, (0, 0)).0
    }

    #[test]
    fn an_above_characters_entity_is_seen_over_the_triangle_tile_of_its_own_row() {
        // A tray on a table of ▲ tiles: the option puts it over the tile that hides a plain
        // character standing on that row.
        let plain = triangle_frame_with(1, false);
        assert_eq!(plain.get_pixel(2, TILE + 2), Some(Color::RED), "hidden");
        let above = triangle_frame_with(1, true);
        assert_eq!(above.get_pixel(2, TILE + 2), Some(PLAYER), "over the tile");
        // A triangle on a row below the feet is still not reached.
        let beside = triangle_frame_with(0, true);
        assert_eq!(beside.get_pixel(2, TILE + 2), Some(Color::RED));
    }

    #[test]
    fn a_half_tile_up_above_characters_entity_leaves_the_next_rows_triangle_for_later() {
        use wolf_parsers::tileset::passability::TRIANGLE_ABOVE;
        const ROW: u32 = 12;
        let ground = [1; ROW as usize + 1];
        let mut upper = [0; ROW as usize + 1];
        upper[ROW as usize] = 3;
        let map = test_map(1, ROW + 1, &[&ground, &upper]);
        let mut tileset = test_tileset();
        tileset.passability_flags[wolf_core::collision::BASE_TILE_SLOT_OFFSET + 3] = TRIANGLE_ABOVE;
        let tiles = solid_tiles_texture(TILE);
        let sheet = tall_sheet();
        // An "Above Characters" entity half a tile above the ▲ row, and a plain character
        // standing on it.
        let mut raised = RenderEntity::player(&Player::new(0, 12), &sheet, TILE);
        raised.world_y = 11.5 * TILE as f32;
        raised.above_characters = true;
        let grounded = RenderEntity::player(&Player::new(0, 12), &sheet, TILE);
        let size = (TILE, (ROW + 1) * TILE);
        for entities in [vec![raised, grounded], vec![raised]] {
            let scene = Scene {
                tilemap: TileMapView {
                    map: &map,
                    tileset: &tileset,
                    texture: &tiles,
                    autotile_textures: &[],
                    autotile_frame: 0,
                    tile_size: TILE,
                    map_loop: (false, false),
                },
                entities: &entities,
                panorama: None,
                mask: None,
                fog: None,
                character_pictures: None,
            };
            let frame = stacked(&scene, size, None, (0, 0)).0;
            // The top of the row, which both reach, and its bottom, which only the grounded
            // character reaches.
            for y in [ROW * TILE, ROW * TILE + TILE - 1] {
                assert_eq!(
                    frame.get_pixel(2, y),
                    Some(Color::RED),
                    "y {y}, {} entities",
                    entities.len()
                );
            }
        }
    }

    #[test]
    fn a_triangle_tile_hides_the_character_on_its_row_but_not_one_below() {
        // Standing on the triangle's row: the tile covers the character's
        // feet, and the part of the tall sprite above it shows.
        let on_it = triangle_frame(1);
        assert_eq!(on_it.get_pixel(2, TILE + 2), Some(Color::RED), "hidden");
        assert_eq!(on_it.get_pixel(2, 1), Some(PLAYER), "the head shows");
        // One row below, the tall sprite reaches up over the triangle's
        // row, in front of it.
        let below = triangle_frame(2);
        assert_eq!(below.get_pixel(2, TILE + 2), Some(PLAYER), "in front");
        // Above the triangle, the character is behind it: the tile is not
        // reached by the sprite, the ground stays.
        let above = triangle_frame(0);
        assert_eq!(above.get_pixel(2, TILE + 2), Some(Color::RED));
        assert_eq!(above.get_pixel(2, 2 * TILE + 2), Some(Color::GREEN));
    }

    #[test]
    fn a_pass_through_character_lower_down_does_not_use_up_the_triangle_rows() {
        // Pass-through characters form the first depth bucket and are drawn before every
        // ordinary one. One standing low on the map must not draw the triangle rows above its
        // feet on its way: the ordinary character on the ▲ row is still hidden by that row.
        let map = test_map(1, 3, &[&[1, 1, 1], &[NO_TILE, 3, NO_TILE]]);
        let mut tileset = test_tileset();
        tileset.passability_flags[wolf_core::collision::BASE_TILE_SLOT_OFFSET + 3] = TRIANGLE_ABOVE;
        let tiles = solid_tiles_texture(TILE);
        let sheet = tall_sheet();
        let hero = RenderEntity::player(&Player::new(0, 1), &sheet, TILE);
        let low = RenderEntity::player(&Player::new(0, 2), &sheet, TILE).with_pass_through(true);
        let entities = [hero, low];
        let scene = Scene {
            tilemap: TileMapView {
                map: &map,
                tileset: &tileset,
                texture: &tiles,
                autotile_textures: &[],
                autotile_frame: 0,
                tile_size: TILE,
                map_loop: (false, false),
            },
            entities: &entities,
            panorama: None,
            mask: None,
            fog: None,
            character_pictures: None,
        };
        let frame = stacked(&scene, (TILE, 3 * TILE), None, (0, 0)).0;
        assert_eq!(frame.get_pixel(2, TILE + 2), Some(Color::RED), "hidden");
    }

    /// [`triangle_frame`] drawn in the legacy order ([`render_scene_with`]).
    fn legacy_triangle_frame(row: i32) -> FrameBuffer {
        use wolf_parsers::tileset::passability::TRIANGLE_ABOVE;
        let map = test_map(1, 3, &[&[1, 1, 1], &[NO_TILE, 3, NO_TILE]]);
        let mut tileset = test_tileset();
        tileset.passability_flags[wolf_core::collision::BASE_TILE_SLOT_OFFSET + 3] = TRIANGLE_ABOVE;
        let tiles = solid_tiles_texture(TILE);
        let player = Player::new(0, row);
        let sheet = tall_sheet();
        let entities = [RenderEntity::player(&player, &sheet, TILE)];
        let scene = Scene {
            tilemap: TileMapView {
                map: &map,
                tileset: &tileset,
                texture: &tiles,
                autotile_textures: &[],
                autotile_frame: 0,
                tile_size: TILE,
                map_loop: (false, false),
            },
            entities: &entities,
            panorama: None,
            mask: None,
            fog: None,
            character_pictures: None,
        };
        let mut fb = FrameBuffer::new(TILE, 3 * TILE);
        render_scene_with(
            &mut fb,
            &Camera2D::new(TILE, 3 * TILE),
            &scene,
            Color::BLACK,
            &mut SceneInsets {
                behind_ground: &mut nothing,
                over_ground: &mut nothing,
                zoom: None,
                bilinear_zoom: false,
            },
        );
        fb
    }

    #[test]
    fn the_legacy_order_draws_a_triangle_tile_by_row_with_the_characters() {
        // Game.exe's pass (1, row) sorts the triangle tiles in with the
        // characters, in the legacy order too: a sprite one row below the
        // tile covers it (the heroine's head over her pillow), one on its
        // row or above is covered by it.
        let on_it = legacy_triangle_frame(1);
        assert_eq!(on_it.get_pixel(2, TILE + 2), Some(Color::RED), "hidden");
        assert_eq!(on_it.get_pixel(2, 1), Some(PLAYER), "the head shows");
        let below = legacy_triangle_frame(2);
        assert_eq!(below.get_pixel(2, TILE + 2), Some(PLAYER), "in front");
        let above = legacy_triangle_frame(0);
        assert_eq!(above.get_pixel(2, TILE + 2), Some(Color::RED));
        assert_eq!(above.get_pixel(2, 2 * TILE + 2), Some(Color::GREEN));
    }

    #[test]
    fn a_star_tile_stays_over_a_character_in_front_of_it() {
        // The star (blue) is on the character's own row; ▲ would let a
        // character below pass in front, ★ never does.
        let map = test_map(1, 3, &[&[1, 1, 1], &[NO_TILE, 2, NO_TILE]]);
        let tileset = test_tileset();
        let tiles = solid_tiles_texture(TILE);
        let player = Player::new(0, 2);
        let sheet = tall_sheet();
        let entities = [RenderEntity::player(&player, &sheet, TILE)];
        let scene = Scene {
            tilemap: TileMapView {
                map: &map,
                tileset: &tileset,
                texture: &tiles,
                autotile_textures: &[],
                autotile_frame: 0,
                tile_size: TILE,
                map_loop: (false, false),
            },
            entities: &entities,
            panorama: None,
            mask: None,
            fog: None,
            character_pictures: None,
        };
        let (fb, _) = stacked(&scene, (TILE, 3 * TILE), None, (0, 0));
        assert_eq!(fb.get_pixel(2, TILE + 2), Some(Color::BLUE));
    }

    #[test]
    fn the_map_zoom_never_scales_a_picture_layer() {
        // Ground: tile 1 (green) on the left cell, tile 3 (red) on the
        // right. Zoomed 200 % about (0, 0), the green fills the 8 x 4 frame
        // to x = 8, and a picture pixel painted in a layer stays one pixel.
        let map = test_map(2, 1, &[&[1, 3]]);
        let tileset = test_tileset();
        let tiles = solid_tiles_texture(TILE);
        let scene = Scene {
            tilemap: TileMapView {
                map: &map,
                tileset: &tileset,
                texture: &tiles,
                autotile_textures: &[],
                autotile_frame: 0,
                tile_size: TILE,
                map_loop: (false, false),
            },
            entities: &[],
            panorama: None,
            mask: None,
            fog: None,
            character_pictures: None,
        };
        let camera = Camera2D::new(2 * TILE, TILE);
        let mut fb = FrameBuffer::new(2 * TILE, TILE);
        let mut pictures = |dest: &mut FrameBuffer, slot| {
            if slot == PictureSlot::AboveBaseTiles {
                dest.set_pixel(1, 1, Color::WHITE);
            }
        };
        render_scene_stacked(
            &mut fb,
            &camera,
            &scene,
            Color::BLACK,
            &mut PictureStack {
                pictures: &mut pictures,
                zoom: Some(((0, 0), 200)),
                bilinear_zoom: false,
            },
        );
        assert_eq!(
            fb.get_pixel(1, 1),
            Some(Color::WHITE),
            "one pixel, unzoomed"
        );
        assert_eq!(fb.get_pixel(2, 1), Some(Color::GREEN), "the map is zoomed");
        assert_eq!(fb.get_pixel(7, 1), Some(Color::GREEN), "twice as wide");
    }

    // --- Map zoom out (below 100 %): drawn directly over the part of the map the zoomed
    // screen shows, so nothing past the unzoomed screen is black.

    /// Not black, so a void shows.
    const CLEAR: Color = Color::rgb(7, 7, 7);

    /// How a zoomed-out frame is drawn: the legacy order or the stacked pictures one.
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Order {
        Legacy,
        Stacked,
    }

    /// Renders `scene` on a `screen` frame with the map zoomed to `zoom` (`(center, percent)`),
    /// the camera at the world origin, a marker pixel `behind` the ground (legacy order,
    /// slot `AbovePanorama` in the stacked one) and one `over` it (`AboveBaseTiles`).
    fn zoomed_out(
        scene: &Scene<'_>,
        screen: (u32, u32),
        zoom: ((i32, i32), i32),
        bilinear: bool,
        order: Order,
        markers: [Option<((i32, i32), Color)>; 2],
    ) -> FrameBuffer {
        let camera = Camera2D::new(screen.0, screen.1);
        let mut fb = FrameBuffer::new(screen.0, screen.1);
        let stamp = |dest: &mut FrameBuffer, marker: Option<((i32, i32), Color)>| {
            if let Some(((x, y), color)) = marker {
                dest.set_pixel(x, y, color);
            }
        };
        match order {
            Order::Legacy => {
                let mut behind = |dest: &mut FrameBuffer| stamp(dest, markers[0]);
                let mut over = |dest: &mut FrameBuffer| stamp(dest, markers[1]);
                render_scene_with(
                    &mut fb,
                    &camera,
                    scene,
                    CLEAR,
                    &mut SceneInsets {
                        behind_ground: &mut behind,
                        over_ground: &mut over,
                        zoom: Some(zoom),
                        bilinear_zoom: bilinear,
                    },
                );
            }
            Order::Stacked => {
                let mut pictures = |dest: &mut FrameBuffer, slot| match slot {
                    PictureSlot::AbovePanorama => stamp(dest, markers[0]),
                    PictureSlot::AboveBaseTiles => stamp(dest, markers[1]),
                    _ => {}
                };
                render_scene_stacked(
                    &mut fb,
                    &camera,
                    scene,
                    CLEAR,
                    &mut PictureStack {
                        pictures: &mut pictures,
                        zoom: Some(zoom),
                        bilinear_zoom: bilinear,
                    },
                );
            }
        }
        fb
    }

    const ORDERS: [Order; 2] = [Order::Legacy, Order::Stacked];

    /// A scene of `map` over the test tileset and tiles with `entities`, `panorama` and `fog`.
    macro_rules! scene_of {
        ($map:expr, $tileset:expr, $tiles:expr, $entities:expr, $panorama:expr, $fog:expr) => {
            Scene {
                tilemap: TileMapView {
                    map: &$map,
                    tileset: &$tileset,
                    texture: &$tiles,
                    autotile_textures: &[],
                    autotile_frame: 0,
                    tile_size: TILE,
                    map_loop: (false, false),
                },
                entities: $entities,
                panorama: $panorama,
                mask: None,
                fog: $fog,
                character_pictures: None,
            }
        };
    }

    #[test]
    fn zooming_out_draws_the_tiles_past_the_unzoomed_screen() {
        // An 8 x 8 tile map (32 x 32 px) of green with a red tile at (3, 3), on an 8 x 8 screen.
        // At 50 % around (0, 0) the screen shows the map's first 16 x 16 px: the red tile is at
        // x, y = 12..16 unzoomed, outside the screen at 100 %, and at 6..8 zoomed.
        let mut ground = [1; 64];
        ground[3 * 8 + 3] = 3;
        let map = test_map(8, 8, &[&ground]);
        let (tileset, tiles) = (test_tileset(), solid_tiles_texture(TILE));
        let scene = scene_of!(map, tileset, tiles, &[], None, None);
        for order in ORDERS {
            let fb = zoomed_out(&scene, (8, 8), ((0, 0), 50), false, order, [None, None]);
            assert_eq!(
                fb.get_pixel(7, 7),
                Some(Color::RED),
                "{order:?}: past the box"
            );
            assert_eq!(fb.get_pixel(6, 6), Some(Color::RED), "{order:?}");
            assert_eq!(fb.get_pixel(5, 5), Some(Color::GREEN), "{order:?}");
            assert!(
                fb.pixels.iter().all(|&pixel| pixel != Color::BLACK),
                "{order:?}: no black void"
            );
        }
    }

    #[test]
    fn zooming_out_keeps_the_clear_color_where_the_map_ends() {
        // A 2 x 2 tile map (8 x 8 px) zoomed to 50 % around (4, 4) on an 8 x 8 screen: its
        // edges are x, y = 2 and 6 zoomed; what is past them is the clear color, not black.
        let map = test_map(2, 2, &[&[1; 4]]);
        let (tileset, tiles) = (test_tileset(), solid_tiles_texture(TILE));
        let scene = scene_of!(map, tileset, tiles, &[], None, None);
        for order in ORDERS {
            let fb = zoomed_out(&scene, (8, 8), ((4, 4), 50), false, order, [None, None]);
            assert_eq!(
                fb.get_pixel(1, 4),
                Some(CLEAR),
                "{order:?}: left of the map"
            );
            assert_eq!(fb.get_pixel(2, 2), Some(Color::GREEN), "{order:?}");
            assert_eq!(fb.get_pixel(5, 5), Some(Color::GREEN), "{order:?}");
            assert_eq!(
                fb.get_pixel(6, 6),
                Some(CLEAR),
                "{order:?}: right of the map"
            );
        }
    }

    #[test]
    fn adjacent_zoomed_tiles_share_their_edges_with_no_seam() {
        // Three tiles of green on a 12 x 4 screen at 75 % (an uneven ratio, 3 px per tile): the
        // 9 px they cover are all green, in nearest and bilinear sampling.
        let map = test_map(3, 1, &[&[1; 3]]);
        let (tileset, tiles) = (test_tileset(), solid_tiles_texture(TILE));
        let scene = scene_of!(map, tileset, tiles, &[], None, None);
        for order in ORDERS {
            for bilinear in [false, true] {
                let fb = zoomed_out(&scene, (12, 4), ((0, 0), 75), bilinear, order, [None, None]);
                for x in 0..9 {
                    assert_eq!(
                        fb.get_pixel(x, 1),
                        Some(Color::GREEN),
                        "{order:?} bilinear {bilinear}: x {x}"
                    );
                }
                assert_eq!(fb.get_pixel(9, 1), Some(CLEAR), "{order:?}: past the map");
            }
        }
    }

    #[test]
    fn a_zoomed_out_autotile_has_no_seam_between_its_quarters() {
        // Autotile 1 (slot 1, the first image), pattern 0 (every quarter from row 0): a 2 x 1 map
        // of it zoomed to 75 %.
        let raw = 2 * wolf_core::collision::AUTOTILE_ID_BASE;
        let map = test_map(2, 1, &[&[raw, raw]]);
        let mut tileset = test_tileset();
        tileset
            .auto_tile_files
            .push(wolf_parsers::WolfString::new("a"));
        let tiles = solid_tiles_texture(TILE);
        let autotile = [Some(crate::test_support::autotile_texture(TILE, 1))];
        let mut scene = scene_of!(map, tileset, tiles, &[], None, None);
        scene.tilemap.autotile_textures = &autotile;
        let fb = zoomed_out(
            &scene,
            (8, 4),
            ((0, 0), 75),
            false,
            Order::Legacy,
            [None, None],
        );
        // The 8 px of map are 6 px wide zoomed, each quarter 1 or 2 px: no pixel is left clear.
        for x in 0..6 {
            for y in 0..3 {
                assert_ne!(fb.get_pixel(x, y), Some(CLEAR), "({x}, {y})");
            }
        }
    }

    #[test]
    fn zooming_out_tiles_the_panorama_over_the_whole_screen() {
        // A 4 x 4 panorama, red on its left half and blue on its right; the map is transparent
        // tiles. At 50 % each copy is 2 px wide: red, blue, red, blue... across all 8 px, though
        // the unzoomed screen is only 8 px wide (two copies) of the 16 px the zoom shows.
        let pixels = (0..4 * 4)
            .map(|i| if i % 4 < 2 { Color::RED } else { Color::BLUE })
            .collect();
        let backdrop = Texture::from_rgba(4, 4, pixels).unwrap();
        let map = test_map(4, 4, &[&[5; 16]]);
        let (tileset, tiles) = (test_tileset(), solid_tiles_texture(TILE));
        let panorama = Some(Panorama {
            texture: &backdrop,
            accum: (0.0, 0.0),
            scroll_flag: 1,
        });
        let scene = scene_of!(map, tileset, tiles, &[], panorama, None);
        for order in ORDERS {
            let fb = zoomed_out(&scene, (8, 8), ((0, 0), 50), false, order, [None, None]);
            for x in 0..8 {
                let expected = if x % 2 == 0 { Color::RED } else { Color::BLUE };
                assert_eq!(fb.get_pixel(x, 5), Some(expected), "{order:?}: x {x}");
            }
        }
    }

    #[test]
    fn a_zoomed_out_panorama_covers_what_is_left_of_the_unzoomed_corner() {
        // Zoomed around (4, 4), the screen shows the unzoomed view -4..12: the copies of the
        // panorama left of and above the unzoomed corner are drawn too.
        let backdrop = Texture::from_rgba(4, 4, vec![Color::RED; 16]).unwrap();
        let map = test_map(1, 1, &[&[5]]);
        let (tileset, tiles) = (test_tileset(), solid_tiles_texture(TILE));
        let panorama = Some(Panorama {
            texture: &backdrop,
            accum: (0.0, 0.0),
            scroll_flag: 0,
        });
        let scene = scene_of!(map, tileset, tiles, &[], panorama, None);
        let fb = zoomed_out(
            &scene,
            (8, 8),
            ((4, 4), 50),
            false,
            Order::Legacy,
            [None, None],
        );
        assert!(fb.pixels.iter().all(|&pixel| pixel == Color::RED));
    }

    /// A 1 x 3 map of ground with a triangle (▲) tile (red) on row 1 and the tall player at
    /// `row`, on a `TILE` x `3 * TILE` screen zoomed to 50 % around the origin.
    fn zoomed_triangle_frame(row: i32, order: Order) -> FrameBuffer {
        use wolf_parsers::tileset::passability::TRIANGLE_ABOVE;
        let map = test_map(1, 3, &[&[1, 1, 1], &[NO_TILE, 3, NO_TILE]]);
        let mut tileset = test_tileset();
        tileset.passability_flags[wolf_core::collision::BASE_TILE_SLOT_OFFSET + 3] = TRIANGLE_ABOVE;
        let tiles = solid_tiles_texture(TILE);
        let player = Player::new(0, row);
        let sheet = tall_sheet();
        let entities = [RenderEntity::player(&player, &sheet, TILE)];
        let scene = scene_of!(map, tileset, tiles, &entities, None, None);
        zoomed_out(
            &scene,
            (TILE, 3 * TILE),
            ((0, 0), 50),
            false,
            order,
            [None, None],
        )
    }

    #[test]
    fn zoomed_out_characters_scale_and_sort_with_the_triangle_tiles() {
        // The 4 x 8 sprite is 2 x 4 zoomed, the triangle tile (row 1) is at y 2..4 zoomed, and
        // the ground ends at y = 6 (the clear color below).
        for order in ORDERS {
            // On the triangle's row: the tile covers the feet, the head shows above it.
            let on_it = zoomed_triangle_frame(1, order);
            assert_eq!(on_it.get_pixel(0, 3), Some(Color::RED), "{order:?}: hidden");
            assert_eq!(
                on_it.get_pixel(0, 0),
                Some(PLAYER),
                "{order:?}: the head shows"
            );
            assert_eq!(
                on_it.get_pixel(1, 1),
                Some(PLAYER),
                "{order:?}: scaled to 2 px wide"
            );
            assert_eq!(
                on_it.get_pixel(2, 1),
                Some(CLEAR),
                "{order:?}: no wider than 2 px"
            );
            // One row below, the sprite (zoomed y 2..6) is in front of the triangle.
            let below = zoomed_triangle_frame(2, order);
            assert_eq!(below.get_pixel(0, 3), Some(PLAYER), "{order:?}: in front");
            assert_eq!(below.get_pixel(0, 5), Some(PLAYER), "{order:?}: feet");
            // One row above, the triangle is in front of the character.
            let above = zoomed_triangle_frame(0, order);
            assert_eq!(above.get_pixel(0, 3), Some(Color::RED), "{order:?}: behind");
            assert_eq!(
                above.get_pixel(0, 5),
                Some(Color::GREEN),
                "{order:?}: ground"
            );
        }
    }

    #[test]
    fn a_zoomed_out_character_past_the_unzoomed_screen_is_drawn() {
        // The player at tile (3, 3) of an 8 x 8 map, 12..16 px unzoomed on a 8 x 8 screen: at
        // 50 % around (0, 0) it is at 6..8 zoomed, within the screen.
        let map = test_map(8, 8, &[&[1; 64]]);
        let (tileset, tiles) = (test_tileset(), solid_tiles_texture(TILE));
        let player = Player::new(3, 3);
        let sheet = player_sheet();
        let entities = [RenderEntity::player(&player, &sheet, TILE)];
        let scene = scene_of!(map, tileset, tiles, &entities, None, None);
        for order in ORDERS {
            let fb = zoomed_out(&scene, (8, 8), ((0, 0), 50), false, order, [None, None]);
            assert_eq!(fb.get_pixel(7, 7), Some(PLAYER), "{order:?}");
            assert_eq!(fb.get_pixel(5, 7), Some(Color::GREEN), "{order:?}");
        }
    }

    #[test]
    fn a_zoomed_out_shadow_is_scaled_like_a_character() {
        // The shadow sheet's cell is 4 x 4 (half width 2): drawn under the feet of the player at
        // tile (3, 3) it covers 12..16 unzoomed, 6..8 zoomed at 50 %. The player's own sheet is
        // transparent, so only the shadow shows.
        let map = test_map(8, 8, &[&[1; 64]]);
        let (tileset, tiles) = (test_tileset(), solid_tiles_texture(TILE));
        let player = Player::new(3, 3);
        let sheet =
            Texture::from_rgba(3 * TILE, 4 * TILE, vec![Color::TRANSPARENT; 12 * 16]).unwrap();
        let shade = Color::rgb(50, 60, 70);
        let shadow_sheet = Texture::from_rgba(3 * TILE, 4 * TILE, vec![shade; 12 * 16]).unwrap();
        let mut entity = RenderEntity::player(&player, &sheet, TILE);
        entity.shadow = Some(crate::entity::Shadow {
            texture: &shadow_sheet,
            height: 0,
        });
        let entities = [entity];
        let scene = scene_of!(map, tileset, tiles, &entities, None, None);
        for bilinear in [false, true] {
            let fb = zoomed_out(
                &scene,
                (8, 8),
                ((0, 0), 50),
                bilinear,
                Order::Legacy,
                [None; 2],
            );
            assert_eq!(fb.get_pixel(6, 6), Some(shade), "bilinear {bilinear}");
            assert_eq!(fb.get_pixel(7, 7), Some(shade), "bilinear {bilinear}");
            assert_eq!(
                fb.get_pixel(5, 6),
                Some(Color::GREEN),
                "bilinear {bilinear}"
            );
            assert_eq!(
                fb.get_pixel(6, 5),
                Some(Color::GREEN),
                "bilinear {bilinear}"
            );
        }
    }

    #[test]
    fn a_zoomed_out_map_leaves_the_pictures_unzoomed() {
        // A marker pixel behind the ground is covered by it; one over the ground is one pixel,
        // not two, at 50 %: the pictures are not scaled.
        let map = test_map(8, 8, &[&[1; 64]]);
        let (tileset, tiles) = (test_tileset(), solid_tiles_texture(TILE));
        let scene = scene_of!(map, tileset, tiles, &[], None, None);
        let marker = Color::rgb(9, 8, 7);
        for order in ORDERS {
            let fb = zoomed_out(
                &scene,
                (8, 8),
                ((0, 0), 50),
                false,
                order,
                [Some(((0, 0), Color::RED)), Some(((3, 3), marker))],
            );
            assert_eq!(
                fb.get_pixel(0, 0),
                Some(Color::GREEN),
                "{order:?}: behind the ground"
            );
            assert_eq!(fb.get_pixel(3, 3), Some(marker), "{order:?}: over it");
            assert_eq!(
                fb.get_pixel(4, 3),
                Some(Color::GREEN),
                "{order:?}: one pixel"
            );
            assert_eq!(
                fb.get_pixel(3, 4),
                Some(Color::GREEN),
                "{order:?}: one pixel"
            );
        }
    }

    #[test]
    fn a_zoomed_out_map_leaves_the_fog_unzoomed() {
        // A screen-sized fog adds (10, 0, 0) everywhere, the clear color around the map included.
        let map = test_map(1, 1, &[&[1]]);
        let (tileset, tiles) = (test_tileset(), solid_tiles_texture(TILE));
        let mist = Texture::from_rgba(8, 8, vec![Color::rgb(10, 0, 0); 64]).unwrap();
        let fog = Some(Fog {
            texture: &mist,
            origin: (0, 0),
            shift: (0, 0),
            blend: wolf_core::FogBlend::Add,
            alpha: 255,
        });
        let scene = scene_of!(map, tileset, tiles, &[], None, fog);
        for order in ORDERS {
            let fb = zoomed_out(&scene, (8, 8), ((0, 0), 50), false, order, [None, None]);
            assert_eq!(
                fb.get_pixel(0, 0),
                Some(Color::rgb(10, 255, 0)),
                "{order:?}: map"
            );
            assert_eq!(
                fb.get_pixel(7, 7),
                Some(Color::rgb(17, 7, 7)),
                "{order:?}: clear"
            );
        }
    }

    #[test]
    fn a_zoomed_in_map_is_the_unzoomed_view_enlarged_pixel_for_pixel() {
        // A map with a panorama, mixed ground, a star tile, and a character with a shadow. At a
        // whole zoom around (0, 0), drawing every piece straight at its zoomed place gives the
        // unzoomed view of a screen that many times smaller, each pixel repeated.
        let mut ground = [1; 64];
        for (index, tile) in ground.iter_mut().enumerate() {
            if index % 3 == 0 {
                *tile = 3;
            }
        }
        ground[5] = 0;
        let mut over = [0; 64];
        over[8 + 1] = 4;
        let map = test_map(8, 8, &[&ground, &over]);
        let (tileset, tiles) = (test_tileset(), solid_tiles_texture(TILE));
        let sheet = player_sheet();
        let shadow_sheet = Texture::from_rgba(
            3 * TILE,
            4 * TILE,
            vec![Color::rgba(0, 0, 0, 128); (12 * TILE * TILE) as usize],
        )
        .unwrap();
        let player = Player::new(1, 1);
        let entities = [
            RenderEntity::player(&player, &sheet, TILE).with_lift_and_shadow(
                2,
                Some(Shadow {
                    texture: &shadow_sheet,
                    height: 0,
                }),
            ),
        ];
        let backdrop = Texture::from_rgba(
            2,
            2,
            vec![Color::RED, Color::BLUE, Color::GREEN, Color::WHITE],
        )
        .unwrap();
        let panorama = Panorama {
            texture: &backdrop,
            scroll_flag: 0,
            accum: (0.0, 0.0),
        };
        let scene = scene_of!(map, tileset, tiles, &entities, Some(panorama), None);
        for factor in [2_u32, 3] {
            let percent = i32::try_from(factor).unwrap() * 100;
            for order in ORDERS {
                let actual =
                    zoomed_out(&scene, (12, 12), ((0, 0), 100), false, order, [None, None]);
                let side = 12 * factor;
                let zoomed = zoomed_out(
                    &scene,
                    (side, side),
                    ((0, 0), percent),
                    false,
                    order,
                    [None, None],
                );
                let upscaled: Vec<Color> = (0..side * side)
                    .map(|i| {
                        let (x, y) = ((i % side) / factor, (i / side) / factor);
                        actual.pixels[(y * 12 + x) as usize]
                    })
                    .collect();
                assert!(zoomed.pixels == upscaled, "{percent} % {order:?}");
            }
        }
    }

    #[test]
    fn a_zoomed_in_map_leaves_the_pictures_inside_it_unzoomed() {
        let map = test_map(2, 2, &[&[1; 4]]);
        let (tileset, tiles) = (test_tileset(), solid_tiles_texture(TILE));
        let scene = scene_of!(map, tileset, tiles, &[], None, None);
        for order in ORDERS {
            // The ground pass covers the first marker; the second lies over it.
            let markers = [Some(((1, 1), Color::RED)), Some(((5, 6), Color::BLUE))];
            let fb = zoomed_out(&scene, (8, 8), ((0, 0), 300), false, order, markers);
            assert_eq!(fb.get_pixel(5, 6), Some(Color::BLUE), "{order:?}");
            assert_eq!(fb.get_pixel(1, 1), Some(Color::GREEN), "{order:?}");
            assert_eq!(
                fb.pixels.iter().filter(|&&p| p == Color::BLUE).count(),
                1,
                "{order:?}"
            );
        }
    }

    #[test]
    fn an_empty_map_zoomed_stays_the_clear_color() {
        // A title screen's map: no tile, no panorama, no character. The zoom never touches the
        // clear color, wherever its center is.
        let map = test_map(0, 0, &[]);
        let tileset = test_tileset();
        let tiles = solid_tiles_texture(TILE);
        let scene = scene_of!(map, tileset, tiles, &[], None, None);
        for bilinear in [false, true] {
            for zoom in [
                ((4, 4), 200),
                ((0, 0), 300),
                ((-100, -100), 200),
                ((4, 4), 50),
            ] {
                for order in ORDERS {
                    let fb = zoomed_out(&scene, (8, 8), zoom, bilinear, order, [None, None]);
                    assert!(
                        fb.pixels.iter().all(|&pixel| pixel == CLEAR),
                        "{zoom:?} bilinear {bilinear} {order:?}"
                    );
                }
            }
        }
    }
}
