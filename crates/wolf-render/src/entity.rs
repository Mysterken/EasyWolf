//! Characters and map events drawn between the ground and overhead passes,
//! in depth (Y) order.

use std::collections::HashMap;

use wolf_core::actor::EventActor;
use wolf_core::contact;
use wolf_core::{CharacterEffects, Follower, Player, event_sheet_column};
use wolf_parsers::map::{WolfEventPage, WolfMapEvent};

use crate::camera::Camera2D;
use crate::framebuffer::FrameBuffer;
use crate::sprite::{SheetFacing, SheetLayout, anchor_offset, draw_sheet_frame, sheet_frame_rect};
use crate::texture::{Rect, Texture};
use crate::tilemap::tile_source_rect;

/// What an entity looks like.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum EntityGraphic<'a> {
    /// One frame of a character sheet, bottom-center anchored to the tile.
    Sheet {
        texture: &'a Texture,
        /// Animation column `0..3`.
        column: usize,
        facing: SheetFacing,
    },
    /// A chip of the map's base tileset image, covering the tile.
    Tile(u32),
}

/// A character's shadow: the cell of `texture` at the
/// character's own frame, cut into the character sheet's columns, drawn
/// under it on the ground.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shadow<'a> {
    /// The shadow sheet, a `SysDataBase` type 9 "Shadow Sprites" row.
    pub texture: &'a Texture,
    /// Pixels off the ground (route command 58), which shrink it.
    pub height: i32,
}

/// A player or map event to draw in the entity pass.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RenderEntity<'a> {
    /// World pixel position of the top-left corner of the entity's tile
    /// (an event's, less its half-tile shift).
    pub world_x: f32,
    pub world_y: f32,
    pub graphic: EntityGraphic<'a>,
    /// `0` invisible to `255` opaque.
    pub opacity: u8,
    /// Tone offsets the graphic is drawn with: red, green, blue, `0`
    /// unchanged (the character flash, command 290).
    pub tint: [i32; 3],
    /// Pixels the graphic is drawn above `world_y`: a jump's arc and the
    /// height off the ground ([`EventActor::lift`]). The depth
    /// order and the shadow stay on the ground.
    pub lift: f32,
    /// The shadow drawn under a sheet graphic, if it casts one.
    pub shadow: Option<Shadow<'a>>,
    /// Character sheets hold the diagonal facings in 6 columns
    /// ([`sheet_columns`]): Game.dat's settings byte 1 is 8.
    pub diagonal_sprites: bool,
    /// How the sheet is cut, from its file name ([`SheetLayout::from_path`]).
    pub layout: SheetLayout,
    /// The character stands: no step under way and not in the walking pose.
    /// A `T` or `TX` sheet ([`SheetLayout`]) has frames of its own for it.
    pub idle: bool,
    /// The entity stands on a square (□) tile ([`wolf_parsers::tileset::passability::SQUARE`]):
    /// a sheet graphic with no [`Self::lift`] draws its feet, half a tile
    /// up, at half opacity. Set by the host from the map.
    pub bush: bool,
}

impl<'a> RenderEntity<'a> {
    /// The player's current frame at its interpolated position.
    pub fn player(player: &Player, texture: &'a Texture, tile_size: u32) -> Self {
        Self::player_at(player, texture, tile_size, 0.0)
    }

    /// [`Self::player`] a fraction `alpha` of a tick after the last one
    /// ([`Player::render_position_at`]), for a display that refreshes faster than the game ticks.
    pub fn player_at(player: &Player, texture: &'a Texture, tile_size: u32, alpha: f32) -> Self {
        let (world_x, world_y) = player.render_position_at(tile_size as f32, alpha);
        Self {
            world_x,
            world_y,
            graphic: EntityGraphic::Sheet {
                texture,
                column: player.animation_column(),
                facing: player.facing.into(),
            },
            opacity: u8::MAX,
            tint: [0; 3],
            lift: 0.0,
            shadow: None,
            diagonal_sprites: false,
            layout: SheetLayout::Normal,
            idle: player.is_idle(),
            bush: false,
        }
    }

    /// A party follower's current frame at its interpolated position.
    pub fn follower(follower: &Follower, texture: &'a Texture, tile_size: u32) -> Self {
        Self::follower_at(follower, texture, tile_size, 0.0)
    }

    /// [`Self::follower`] a fraction `alpha` of a tick after the last one
    /// ([`Follower::render_position_at`]).
    pub fn follower_at(
        follower: &Follower,
        texture: &'a Texture,
        tile_size: u32,
        alpha: f32,
    ) -> Self {
        let (world_x, world_y) = follower.render_position_at(tile_size as f32, alpha);
        Self {
            world_x,
            world_y,
            graphic: EntityGraphic::Sheet {
                texture,
                column: follower.animation_column(),
                facing: follower.facing.into(),
            },
            opacity: u8::MAX,
            tint: [0; 3],
            lift: 0.0,
            shadow: None,
            diagonal_sprites: false,
            layout: SheetLayout::Normal,
            idle: !follower.is_moving,
            bush: false,
        }
    }

    /// This entity with its sheet cut as the game's settings say
    /// ([`Self::diagonal_sprites`]).
    #[must_use]
    pub fn with_diagonal_sprites(self, diagonal_sprites: bool) -> Self {
        Self {
            diagonal_sprites,
            ..self
        }
    }

    /// This entity with its sheet laid out as `layout` says
    /// ([`Self::layout`]).
    #[must_use]
    pub fn with_layout(self, layout: SheetLayout) -> Self {
        Self { layout, ..self }
    }

    /// This entity standing on a square tile or not ([`Self::bush`]).
    #[must_use]
    pub fn with_bush(self, bush: bool) -> Self {
        Self { bush, ..self }
    }

    /// This entity drawn at `opacity` (255 is opaque, 0 invisible).
    #[must_use]
    pub fn with_opacity(self, opacity: u8) -> Self {
        Self { opacity, ..self }
    }

    /// This entity lifted `lift` pixels (see [`Self::lift`]) and casting
    /// `shadow`.
    #[must_use]
    pub fn with_lift_and_shadow(self, lift: i32, shadow: Option<Shadow<'a>>) -> Self {
        #[allow(clippy::cast_precision_loss)]
        let lift = lift as f32;
        Self {
            lift,
            shadow,
            ..self
        }
    }

    /// This entity with a character's flash and shake (command 290): moved by the shake's offset, which Game.exe adds to every
    /// screen position it takes of the character, and tinted by the flash.
    #[must_use]
    pub fn with_effects(self, effects: &CharacterEffects) -> Self {
        let (dx, dy) = effects.offset();
        #[allow(clippy::cast_precision_loss)]
        let (dx, dy) = (dx as f32, dy as f32);
        Self {
            world_x: self.world_x + dx,
            world_y: self.world_y + dy,
            tint: effects.flash_tint().unwrap_or([0; 3]),
            ..self
        }
    }

    /// `event` drawn as `page`, with its character sheet
    /// looked up by name in `textures`. With `actor`, its live sheet
    /// ([`EventActor::sprite_name`]), position, facing, column
    /// ([`EventActor::sheet_column`]), opacity and effects
    /// ([`Self::with_effects`]); without, the page's
    /// sheet, the map position less the page's half-tile shift
    /// ([`contact::placed`]), the page's direction, [`event_sheet_column`]
    /// and the page's opacity.
    ///
    /// A page with a sheet name draws that sheet (and nothing when the sheet
    /// is not in `textures`); one without draws base tile `graphic_tile_id`
    /// when it is not negative. Pages with neither show nothing: `None`.
    ///
    /// A sheet casts the shadow of the page's shadow number, a row of
    /// `shadows` (`0xFF`, a missing row or image: none), lifted with the
    /// actor's [`EventActor::lift`] and its height.
    pub fn from_event_page(
        event: &WolfMapEvent,
        page: &WolfEventPage,
        actor: Option<&EventActor>,
        textures: &'a HashMap<String, Texture>,
        shadows: &'a [Option<Texture>],
        tile_size: u32,
    ) -> Option<Self> {
        Self::from_event_page_at(event, page, actor, textures, shadows, tile_size, 0.0)
    }

    /// [`Self::from_event_page`] a fraction `alpha` of a tick after the last one
    /// ([`EventActor::render_position_at`]); an event without an actor does not move.
    pub fn from_event_page_at(
        event: &WolfMapEvent,
        page: &WolfEventPage,
        actor: Option<&EventActor>,
        textures: &'a HashMap<String, Texture>,
        shadows: &'a [Option<Texture>],
        tile_size: u32,
        alpha: f32,
    ) -> Option<Self> {
        let name = actor.map_or_else(
            || page.graphic_name.as_str(),
            |actor| actor.sprite_name(page),
        );
        let graphic = if name.is_empty() {
            EntityGraphic::Tile(u32::try_from(page.graphic_tile_id).ok()?)
        } else {
            EntityGraphic::Sheet {
                texture: textures.get(name)?,
                column: actor.map_or_else(|| event_sheet_column(page), EventActor::sheet_column),
                facing: actor.map_or_else(
                    || SheetFacing::from_numpad(page.direction),
                    |actor| actor.body.facing.into(),
                ),
            }
        };
        let tile = tile_size as f32;
        let (world_x, world_y) = actor.map_or_else(
            || {
                // Without an actor, the page's own half-tile shift.
                let at = contact::placed(0, 0, Some(page));
                let unit = tile / contact::UNITS_PER_TILE as f32;
                (
                    event.x as f32 * tile + at.x as f32 * unit,
                    event.y as f32 * tile + at.y as f32 * unit,
                )
            },
            |actor| actor.render_position_at(tile, alpha),
        );
        let shadow = matches!(graphic, EntityGraphic::Sheet { .. })
            .then(|| shadows.get(usize::from(page.shadow_graphic))?.as_ref())
            .flatten()
            .map(|texture| Shadow {
                texture,
                height: actor.map_or(0, |actor| actor.height),
            });
        let tile_px = i32::try_from(tile_size).unwrap_or(i32::MAX);
        let lift = actor.map_or(0, |actor| actor.lift(tile_px));
        let entity = Self {
            world_x,
            world_y,
            graphic,
            opacity: actor.map_or(page.opacity, |actor| actor.opacity),
            tint: [0; 3],
            lift: 0.0,
            shadow: None,
            diagonal_sprites: false,
            layout: SheetLayout::from_path(name),
            idle: actor.is_none_or(|actor| actor.body.is_idle()),
            bush: false,
        }
        .with_lift_and_shadow(lift, shadow);
        Some(actor.map_or(entity, |actor| entity.with_effects(&actor.effects)))
    }

    /// The map tile the entity stands on: the one holding the middle of its
    /// own tile square, so it changes halfway through a step. Provisional:
    /// Game.exe's rule for the tile under a character mid-step is not
    /// confirmed.
    #[allow(clippy::cast_possible_truncation)]
    pub fn tile(&self, tile_size: u32) -> (i32, i32) {
        let tile = tile_size.max(1) as f32;
        let of = |world: f32| ((world + tile / 2.0) / tile).floor() as i32;
        (of(self.world_x), of(self.world_y))
    }

    /// The map row of the entity's bottom edge: its feet's tile row. A
    /// triangle (▲) tile hides the characters whose foot row is its own or
    /// above it (`02tileset`: the same Y coordinate or a smaller one) and
    /// not those below. Height does not change the row. An entity half a
    /// tile down a step has its bottom edge in the next row; that rounding
    /// is provisional, the manual only states whole rows.
    #[allow(clippy::cast_possible_truncation)]
    pub fn foot_row(&self, tile_size: u32) -> i32 {
        let tile = tile_size.max(1) as f32;
        (self.world_y / tile).ceil() as i32
    }

    /// World Y of the entity's feet: the bottom edge of its tile.
    pub fn bottom_y(&self, tile_size: u32) -> f32 {
        self.world_y + tile_size as f32
    }

    /// The cell of `sheet`, the entity's own sheet or its shadow's, at
    /// `column` (the animation pattern) and `facing`: Game.exe cuts a
    /// shadow sheet into the character sheet's grid.
    pub(crate) fn cell(&self, sheet: &Texture, column: usize, facing: SheetFacing) -> Option<Rect> {
        sheet_frame_rect(
            sheet.width,
            sheet.height,
            self.layout,
            self.diagonal_sprites,
            facing,
            column,
            self.idle,
        )
    }

    /// The world rectangle `[left, top, right, bottom]` the entity can
    /// paint: its graphic [`Self::lift`] pixels up (a sheet frame
    /// bottom-center anchored to its tile, a tile chip covering it) and, for
    /// a sheet, the grounded shadow at its largest, before the height
    /// shrinks it. Pixels are rounded to the screen, so it can run a pixel
    /// short on each side.
    pub fn world_bounds(&self, tile_size: u32) -> [f32; 4] {
        let tile = tile_size as f32;
        let raised = self.world_y - self.lift;
        let tile_box = [self.world_x, raised, self.world_x + tile, raised + tile];
        let EntityGraphic::Sheet {
            texture,
            column,
            facing,
        } = self.graphic
        else {
            return tile_box;
        };
        let Some(frame) = self.cell(texture, column, facing) else {
            return tile_box;
        };
        let (offset_x, offset_y) = anchor_offset(tile_size, frame.width, frame.height);
        let left = self.world_x + offset_x;
        let top = self.world_y + offset_y - self.lift;
        let mut bounds = [
            left,
            top,
            left + frame.width as f32,
            top + frame.height as f32,
        ];
        let shadow_cell = self
            .shadow
            .and_then(|shadow| self.cell(shadow.texture, column, facing));
        if let Some(cell) = shadow_cell {
            let (feet_x, feet_y) = (self.world_x + tile / 2.0, self.world_y + tile);
            let half_width = (cell.width / 2) as f32;
            bounds = [
                bounds[0].min(feet_x - half_width),
                bounds[1].min(feet_y - cell.height as f32),
                bounds[2].max(feet_x + half_width),
                bounds[3].max(feet_y),
            ];
        }
        bounds
    }
}

/// Every event of `events` that shows a graphic on its active page, in event
/// order. `active_page` picks each event's page
/// index (`None`: hidden); `actors[i]`, when present, is event `i`'s live
/// state. `diagonal_sprites` says how the sheets are cut
/// ([`RenderEntity::diagonal_sprites`]).
#[allow(clippy::too_many_arguments)]
pub fn event_entities<'a>(
    events: &[WolfMapEvent],
    actors: &[EventActor],
    active_page: impl Fn(&WolfMapEvent) -> Option<usize>,
    textures: &'a HashMap<String, Texture>,
    shadows: &'a [Option<Texture>],
    tile_size: u32,
    diagonal_sprites: bool,
) -> Vec<RenderEntity<'a>> {
    event_entities_indexed(
        events,
        actors,
        |_, event| active_page(event),
        textures,
        shadows,
        tile_size,
        diagonal_sprites,
    )
}

/// [`event_entities`] with `active_page` given the event's index in `events`
/// as well, for a lookup that need not search for the event's actor.
#[allow(clippy::too_many_arguments)]
pub fn event_entities_indexed<'a>(
    events: &[WolfMapEvent],
    actors: &[EventActor],
    active_page: impl Fn(usize, &WolfMapEvent) -> Option<usize>,
    textures: &'a HashMap<String, Texture>,
    shadows: &'a [Option<Texture>],
    tile_size: u32,
    diagonal_sprites: bool,
) -> Vec<RenderEntity<'a>> {
    event_entities_indexed_at(
        events,
        actors,
        active_page,
        textures,
        shadows,
        tile_size,
        diagonal_sprites,
        0.0,
    )
}

/// [`event_entities_indexed`] with every actor drawn a fraction `alpha` of a tick after the
/// last one ([`RenderEntity::from_event_page_at`]).
#[allow(clippy::too_many_arguments)]
pub fn event_entities_indexed_at<'a>(
    events: &[WolfMapEvent],
    actors: &[EventActor],
    active_page: impl Fn(usize, &WolfMapEvent) -> Option<usize>,
    textures: &'a HashMap<String, Texture>,
    shadows: &'a [Option<Texture>],
    tile_size: u32,
    diagonal_sprites: bool,
    alpha: f32,
) -> Vec<RenderEntity<'a>> {
    events
        .iter()
        .enumerate()
        .filter_map(|(index, event)| {
            let page = event.pages.get(active_page(index, event)?)?;
            let actor = actors.get(index);
            RenderEntity::from_event_page_at(
                event, page, actor, textures, shadows, tile_size, alpha,
            )
            .map(|entity| entity.with_diagonal_sprites(diagonal_sprites))
        })
        .collect()
}

/// `entities` in drawing order: by [`RenderEntity::bottom_y`] ascending, so
/// entities lower on screen are drawn over those above them. The sort is
/// stable: entities on the same row keep their order in `entities`.
pub fn depth_sorted<'e, 'a>(
    entities: &'e [RenderEntity<'a>],
    tile_size: u32,
) -> Vec<&'e RenderEntity<'a>> {
    sort_by_depth(entities.iter().collect(), tile_size)
}

pub(crate) fn sort_by_depth<'e, 'a>(
    mut entities: Vec<&'e RenderEntity<'a>>,
    tile_size: u32,
) -> Vec<&'e RenderEntity<'a>> {
    entities.sort_by(|a, b| a.bottom_y(tile_size).total_cmp(&b.bottom_y(tile_size)));
    entities
}

/// The `entities` that can reach a `view_size` pixel frame seen through
/// `camera` ([`RenderEntity::world_bounds`], a tile of margin on every
/// side), in their order in `entities`. The rest paint nothing there, so
/// leaving them out of the sort and the drawing changes no pixel.
pub fn visible_entities<'e, 'a>(
    entities: &'e [RenderEntity<'a>],
    camera: &Camera2D,
    (view_width, view_height): (u32, u32),
    tile_size: u32,
) -> Vec<&'e RenderEntity<'a>> {
    let margin = tile_size as f32;
    let (left, top) = (camera.x - margin, camera.y - margin);
    let right = camera.x + view_width as f32 + margin;
    let bottom = camera.y + view_height as f32 + margin;
    entities
        .iter()
        .filter(|entity| {
            let [l, t, r, b] = entity.world_bounds(tile_size);
            // Written as a miss so that a NaN position is kept and drawn
            // where it always was.
            !(r <= left || l >= right || b <= top || t >= bottom)
        })
        .collect()
}

/// Draws one entity: its shadow, then its graphic, [`RenderEntity::lift`]
/// pixels up. Tile graphics are cut from `tileset`, the base tileset image.
pub fn draw_entity(
    dest: &mut FrameBuffer,
    camera: &Camera2D,
    entity: &RenderEntity<'_>,
    tileset: &Texture,
    tile_size: u32,
) {
    draw_shadow(dest, camera, entity, tile_size);
    match entity.graphic {
        EntityGraphic::Sheet { .. } => draw_sheet_frame(dest, camera, entity, tile_size),
        EntityGraphic::Tile(tile_id) => {
            let (screen_x, screen_y) =
                camera.world_to_screen(entity.world_x, entity.world_y - entity.lift);
            let source = tile_source_rect(tile_id, tile_size);
            tileset.blit_rect_toned(
                dest,
                screen_x,
                screen_y,
                source,
                entity.opacity,
                entity.tint,
            );
        }
    }
}

/// Draws `entity`'s shadow, if it casts one: the shadow sheet's cell at the character's frame, cut into the
/// character sheet's columns; half its width `hw` and its height `ch`,
/// centered under the feet (the tile's bottom middle,
/// no jump arc, no height). A height `h` off the ground shrinks
/// it: `min(4 hw / 5, h / 4)` off each side, `min(ch, h / 8)` off the top
/// and `min(hw / 2, h / 8)` off the bottom. Drawn with the character's
/// opacity.
///
/// On a square (□, "bush") tile a grounded character's shadow is drawn at a
/// third of that opacity ([`BUSH_SHADOW_DIVISOR`]); a lifted one casts it as
/// usual.
///
/// Not modelled: the character's blend mode.
fn draw_shadow(
    dest: &mut FrameBuffer,
    camera: &Camera2D,
    entity: &RenderEntity<'_>,
    tile_size: u32,
) {
    let (Some(shadow), EntityGraphic::Sheet { column, facing, .. }) =
        (entity.shadow, entity.graphic)
    else {
        return;
    };
    let sheet = shadow.texture;
    let Some(cell) = entity.cell(sheet, column, facing) else {
        return;
    };
    let half_width = i32::try_from(cell.width / 2).unwrap_or(i32::MAX);
    let height = i32::try_from(cell.height).unwrap_or(i32::MAX);
    let h = shadow.height.max(0);
    let side = (half_width.saturating_mul(4) / 5).min(h / 4);
    let top = height.min(h / 8);
    let bottom = (half_width / 2).min(h / 8);
    let tile = tile_size as f32;
    let (x, y) = camera.world_to_screen(entity.world_x + tile / 2.0, entity.world_y + tile);
    let rect = (
        x - half_width + side,
        y - height + top,
        x + half_width - side,
        y - bottom,
    );
    sheet.blit_rect_stretched(dest, rect, cell, shadow_opacity(entity));
}

/// A grounded character on a square (□) tile casts a shadow at this
/// fraction of its opacity: `1 / BUSH_SHADOW_DIVISOR`, the third.
const BUSH_SHADOW_DIVISOR: u8 = 3;

/// The opacity `entity`'s shadow is drawn at: the entity's own, cut to a
/// third on a bush tile when the entity is on the ground (the condition that
/// makes its feet half see-through, [`RenderEntity::bush`]).
fn shadow_opacity(entity: &RenderEntity<'_>) -> u8 {
    if entity.bush && entity.lift <= 0.0 {
        entity.opacity / BUSH_SHADOW_DIVISOR
    } else {
        entity.opacity
    }
}

/// Draws the [`visible_entities`] of `dest` in [`depth_sorted`] order.
pub fn render_entities(
    dest: &mut FrameBuffer,
    camera: &Camera2D,
    entities: &[RenderEntity<'_>],
    tileset: &Texture,
    tile_size: u32,
) {
    let visible = visible_entities(entities, camera, (dest.width, dest.height), tile_size);
    for entity in sort_by_depth(visible, tile_size) {
        draw_entity(dest, camera, entity, tileset, tile_size);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::Color;
    use crate::test_support::{solid_tiles_texture, test_event, test_page};
    use crate::texture::Rect;
    use pretty_assertions::assert_eq;
    use wolf_core::HalfPoint;

    const TILE: u32 = 4;
    /// Every event shown as its first page.
    const FIRST_PAGE: fn(&WolfMapEvent) -> Option<usize> = |_| Some(0);

    /// A `TILE` x `TILE`-framed 3 x 4 sheet painted `color` everywhere.
    fn solid_sheet(color: Color) -> Texture {
        let (w, h) = (3 * TILE, 4 * TILE);
        Texture::from_rgba(w, h, vec![color; (w * h) as usize]).unwrap()
    }

    fn sheet_entity(texture: &Texture, tile_y: f32) -> RenderEntity<'_> {
        RenderEntity {
            world_x: 0.0,
            world_y: tile_y * TILE as f32,
            graphic: EntityGraphic::Sheet {
                texture,
                column: 1,
                facing: SheetFacing::default(),
            },
            opacity: u8::MAX,
            tint: [0; 3],
            lift: 0.0,
            shadow: None,
            diagonal_sprites: false,
            layout: SheetLayout::Normal,
            idle: true,
            bush: false,
        }
    }

    #[test]
    fn sorts_by_bottom_y() {
        let sheet = solid_sheet(Color::RED);
        let entities: Vec<_> = [3.0, 0.5, 2.0, 0.0]
            .map(|y| sheet_entity(&sheet, y))
            .to_vec();
        let order: Vec<f32> = depth_sorted(&entities, TILE)
            .iter()
            .map(|e| e.bottom_y(TILE))
            .collect();
        assert_eq!(order, vec![4.0, 6.0, 12.0, 16.0]);
    }

    #[test]
    fn same_row_keeps_list_order() {
        let (a, b) = (solid_sheet(Color::RED), solid_sheet(Color::BLUE));
        let entities = [
            sheet_entity(&b, 1.0),
            sheet_entity(&a, 0.0),
            sheet_entity(&a, 1.0),
        ];
        let sorted = depth_sorted(&entities, TILE);
        assert!(std::ptr::eq(sorted[0], &entities[1]));
        assert!(std::ptr::eq(sorted[1], &entities[0]));
        assert!(std::ptr::eq(sorted[2], &entities[2]));
    }

    #[test]
    fn lower_entities_are_drawn_in_front() {
        // Two 4 x 8 sprites on a 4 px tile grid: each covers its own tile and
        // the one above. The red one stands on row 1, the blue one on row 2,
        // so they overlap on row 1; the lower (blue) one must win there.
        let tall = |color| Texture::from_rgba(12, 32, vec![color; 12 * 32]).unwrap();
        let (red, blue) = (tall(Color::RED), tall(Color::BLUE));
        let tiles = solid_tiles_texture(TILE);
        let camera = Camera2D::new(TILE, 3 * TILE);
        // Listed lower first: the sort, not the list, decides.
        for entities in [
            [sheet_entity(&blue, 2.0), sheet_entity(&red, 1.0)],
            [sheet_entity(&red, 1.0), sheet_entity(&blue, 2.0)],
        ] {
            let mut fb = FrameBuffer::new(TILE, 3 * TILE);
            render_entities(&mut fb, &camera, &entities, &tiles, TILE);
            let column: Vec<_> = (0..12).map(|y| fb.get_pixel(0, y).unwrap()).collect();
            let expected = [[Color::RED; 4], [Color::BLUE; 4], [Color::BLUE; 4]].concat();
            assert_eq!(column, expected);
        }
    }

    #[test]
    fn skips_pages_without_a_graphic() {
        let textures = HashMap::new();
        // Invisible trigger: no tile, no sheet.
        let event = test_event(0, 1, 1, vec![test_page(-1, "")]);
        assert_eq!(
            RenderEntity::from_event_page(&event, &event.pages[0], None, &textures, &[], TILE),
            None
        );
        // A sheet that was not loaded, and an event without pages.
        let missing = test_event(1, 1, 1, vec![test_page(-1, "CharaChip/Missing.png")]);
        let empty = test_event(2, 1, 1, Vec::new());
        assert!(
            event_entities(
                &[event, missing, empty],
                &[],
                FIRST_PAGE,
                &textures,
                &[],
                TILE,
                false
            )
            .is_empty()
        );
    }

    #[test]
    fn builds_sheet_and_tile_entities_from_the_first_page() {
        let mut textures = HashMap::new();
        textures.insert("CharaChip/Npc.png".to_owned(), solid_sheet(Color::RED));
        let mut npc = test_page(-1, "CharaChip/Npc.png");
        // No idle animation: the page's frame is the column.
        (npc.direction, npc.frame, npc.opacity, npc.flags) = (9, 2, 128, 0x22);
        let events = [
            test_event(0, 2, 3, vec![npc, test_page(-1, "")]),
            test_event(1, 5, 0, vec![test_page(862, ""), test_page(870, "")]),
        ];
        let entities = event_entities(&events, &[], FIRST_PAGE, &textures, &[], TILE, false);
        assert_eq!(entities.len(), 2);
        assert_eq!((entities[0].world_x, entities[0].world_y), (8.0, 12.0));
        assert_eq!(entities[0].opacity, 128);
        let EntityGraphic::Sheet { column, facing, .. } = entities[0].graphic else {
            panic!("expected a sheet graphic");
        };
        assert_eq!((column, facing), (2, SheetFacing::from_numpad(9)));
        assert_eq!(entities[1].graphic, EntityGraphic::Tile(862));
        assert_eq!((entities[1].world_x, entities[1].world_y), (20.0, 0.0));
    }

    #[test]
    fn draws_each_events_active_page() {
        let textures = HashMap::new();
        // Sample Game "Chest": closed 862 on page 0, open 870 on page 1.
        let chest = test_event(0, 1, 1, vec![test_page(862, ""), test_page(870, "")]);
        let events = std::slice::from_ref(&chest);
        let tile = |page: Option<usize>| {
            event_entities(events, &[], |_| page, &textures, &[], TILE, false)
                .first()
                .map(|e| e.graphic)
        };
        assert_eq!(tile(Some(0)), Some(EntityGraphic::Tile(862)));
        assert_eq!(tile(Some(1)), Some(EntityGraphic::Tile(870)));
        assert_eq!(tile(None), None, "no active page: hidden");
        assert_eq!(tile(Some(2)), None, "out of range");
    }

    #[test]
    fn sheets_without_an_actor_show_the_page_frame() {
        let mut textures = HashMap::new();
        textures.insert("CharaChip/Npc.png".to_owned(), solid_sheet(Color::RED));
        // The idle animation lives in the event's actor: without one, even
        // a page with "Idle Animation" (0x23) holds its frame.
        let mut page = test_page(-1, "CharaChip/Npc.png");
        page.frame = 1;
        let events = [test_event(0, 0, 0, vec![page])];
        let entities = event_entities(&events, &[], FIRST_PAGE, &textures, &[], TILE, false);
        match entities[0].graphic {
            EntityGraphic::Sheet { column, .. } => assert_eq!(column, 1),
            EntityGraphic::Tile(_) => panic!("expected a sheet graphic"),
        }
    }

    #[test]
    fn numpad_directions_map_to_sheet_rows() {
        for (numpad, row) in [(2, 0), (4, 1), (6, 2), (8, 3)] {
            assert_eq!(
                SheetFacing::from_numpad(numpad),
                SheetFacing::cardinal(row),
                "direction {numpad}"
            );
        }
        for (numpad, row) in [(1, 0), (3, 1), (7, 2), (9, 3)] {
            let facing = SheetFacing::from_numpad(numpad);
            assert_eq!(
                (facing.row, facing.diagonal),
                (row, true),
                "direction {numpad}"
            );
        }
        // Unknown values face down.
        for numpad in [0, 5, 10, u8::MAX] {
            assert_eq!(SheetFacing::from_numpad(numpad), SheetFacing::cardinal(0));
        }
    }

    #[test]
    fn character_effects_move_and_tint_events() {
        use wolf_core::CharacterEffect;
        // Base tile 3 (red) at tile (1, 0), flashing and shaking.
        let tiles = solid_tiles_texture(TILE);
        let event = test_event(0, 1, 0, vec![test_page(3, "")]);
        let mut actor = EventActor::new(&event);
        actor.effects.apply(CharacterEffect::Flash {
            color: [-50, 100, 0],
            frames: 4,
        });
        actor.effects.apply(CharacterEffect::Shake {
            x: 2,
            y: 0,
            times: 1,
            half_period: 1,
        });
        actor.effects.tick();
        actor.effects.tick();
        let textures = HashMap::new();
        let entities = event_entities(
            std::slice::from_ref(&event),
            std::slice::from_ref(&actor),
            FIRST_PAGE,
            &textures,
            &[],
            TILE,
            false,
        );
        // At the top of the swing, 2 pixels right; the flash at 2 of 4
        // frames: -25 and 50 steps, × 2.55.
        assert_eq!((entities[0].world_x, entities[0].world_y), (6.0, 0.0));
        assert_eq!(entities[0].tint, [-63, 127, 0]);
        let mut fb = FrameBuffer::new(3 * TILE, TILE);
        render_entities(
            &mut fb,
            &Camera2D::new(3 * TILE, TILE),
            &entities,
            &tiles,
            TILE,
        );
        assert_eq!(fb.get_pixel(5, 0), Some(Color::BLACK));
        // Red darkens to 255 × 192 / 255; green has nothing to brighten.
        assert_eq!(fb.get_pixel(6, 0), Some(Color::rgb(192, 0, 0)));
        assert_eq!(fb.get_pixel(9, 3), Some(Color::rgb(192, 0, 0)));
    }

    #[test]
    fn flashes_brighten_sprites_like_the_screen_tone() {
        let tiles = solid_tiles_texture(TILE);
        let sheet = solid_sheet(Color::rgb(100, 200, 40));
        let entity = RenderEntity {
            tint: [254, 254, -254],
            ..sheet_entity(&sheet, 0.0)
        };
        let mut fb = FrameBuffer::new(TILE, TILE);
        render_entities(&mut fb, &Camera2D::new(TILE, TILE), &[entity], &tiles, TILE);
        // 100 × 509 / 255 = 199; 200 saturates; 40 × 1 / 255 = 0.
        assert_eq!(fb.get_pixel(1, 1), Some(Color::rgb(199, 255, 0)));
    }

    /// The entity of a tile-graphic event at tile `(x, y)` whose page has
    /// `flags`, placed as the map load places it.
    fn placed_entity(flags: u8, (x, y): (i32, i32)) -> (WolfMapEvent, EventActor) {
        let mut page = test_page(3, "");
        page.flags = flags;
        let event = test_event(0, x, y, vec![page]);
        let mut actor = EventActor::new(&event);
        actor.place(event.pages.first());
        (event, actor)
    }

    fn drawn_at(event: &WolfMapEvent, actor: &EventActor) -> (f32, f32) {
        let textures = HashMap::new();
        let entity = RenderEntity::from_event_page(
            event,
            &event.pages[0],
            Some(actor),
            &textures,
            &[],
            TILE,
        )
        .unwrap();
        (entity.world_x, entity.world_y)
    }

    #[test]
    fn half_tile_up_draws_the_event_half_a_tile_higher() {
        let (event, actor) = placed_entity(0x40, (1, 2));
        assert_eq!(drawn_at(&event, &actor), (4.0, 6.0));
    }

    #[test]
    fn half_tile_left_draws_the_event_half_a_tile_further_left() {
        let (event, actor) = placed_entity(0x80, (1, 2));
        assert_eq!(drawn_at(&event, &actor), (2.0, 8.0));
        let (event, actor) = placed_entity(0xc0, (1, 2));
        assert_eq!(drawn_at(&event, &actor), (2.0, 6.0));
    }

    #[test]
    fn a_stepping_event_keeps_its_half_tile_shift() {
        let (event, mut actor) = placed_entity(0x40, (1, 2));
        // Half way through a step right: 2 of 4 pixels on, still half a tile up.
        let to = HalfPoint {
            x: actor.body.position().x + 2,
            y: actor.body.position().y,
        };
        assert!(actor.body.begin_step_to(to, 4));
        actor.body.step_progress = 2;
        assert_eq!(drawn_at(&event, &actor), (6.0, 6.0));
    }

    #[test]
    fn an_event_without_an_actor_is_shifted_by_its_page() {
        let textures = HashMap::new();
        let mut page = test_page(3, "");
        page.flags = 0xc0;
        let events = [test_event(0, 1, 2, vec![page])];
        let entities = event_entities(&events, &[], FIRST_PAGE, &textures, &[], TILE, false);
        assert_eq!((entities[0].world_x, entities[0].world_y), (2.0, 6.0));
    }

    #[test]
    fn the_shifted_event_sorts_and_lifts_from_where_it_is_drawn() {
        let (event, mut actor) = placed_entity(0x40, (1, 2));
        actor.body.pixel = (0, 0);
        let textures = HashMap::new();
        let entity = RenderEntity::from_event_page(
            &event,
            &event.pages[0],
            Some(&actor),
            &textures,
            &[],
            TILE,
        )
        .unwrap();
        // The feet are half a tile above the tile's bottom (12), and an
        // unshifted event on the row above would sort level with them.
        assert_eq!(entity.bottom_y(TILE), 10.0);
        assert_eq!(entity.lift, 0.0);
    }

    #[test]
    fn draws_tile_events_from_the_tileset() {
        // Base tile 3 (red) at tile (1, 0).
        let tiles = solid_tiles_texture(TILE);
        let event = test_event(0, 1, 0, vec![test_page(3, "")]);
        let textures = HashMap::new();
        let entities = event_entities(
            std::slice::from_ref(&event),
            &[],
            FIRST_PAGE,
            &textures,
            &[],
            TILE,
            false,
        );
        let mut fb = FrameBuffer::new(2 * TILE, TILE);
        render_entities(
            &mut fb,
            &Camera2D::new(2 * TILE, TILE),
            &entities,
            &tiles,
            TILE,
        );
        assert_eq!(fb.get_pixel(0, 0), Some(Color::BLACK));
        assert_eq!(fb.get_pixel(4, 0), Some(Color::RED));
        assert_eq!(fb.get_pixel(7, 3), Some(Color::RED));
        // Out-of-range tile IDs draw nothing.
        let far = test_event(0, 0, 0, vec![test_page(10_000, "")]);
        let entities = event_entities(
            std::slice::from_ref(&far),
            &[],
            FIRST_PAGE,
            &textures,
            &[],
            TILE,
            false,
        );
        let mut fb = FrameBuffer::new(TILE, TILE);
        render_entities(&mut fb, &Camera2D::new(TILE, TILE), &entities, &tiles, TILE);
        assert!(fb.pixels.iter().all(|&p| p == Color::BLACK));
    }

    #[test]
    fn translucent_entities_blend_over_the_scene() {
        let tiles = solid_tiles_texture(TILE);
        let sheet = solid_sheet(Color::RED);
        let camera = Camera2D::new(TILE, TILE);
        let mut half = sheet_entity(&sheet, 0.0);
        half.opacity = 128;
        let mut fb = FrameBuffer::new(TILE, TILE);
        fb.clear(Color::BLUE);
        render_entities(&mut fb, &camera, &[half], &tiles, TILE);
        assert!(fb.pixels.iter().all(|&p| p == Color::rgb(128, 0, 127)));

        // A translucent tile event too; opacity 0 hides an entity.
        let tile = RenderEntity {
            graphic: EntityGraphic::Tile(3),
            ..half
        };
        let hidden = RenderEntity { opacity: 0, ..half };
        let mut fb = FrameBuffer::new(TILE, TILE);
        render_entities(&mut fb, &camera, &[tile, hidden], &tiles, TILE);
        assert_eq!(fb.get_pixel(1, 1), Some(Color::rgb(128, 0, 0)));
    }

    #[test]
    fn player_entity_follows_the_player() {
        let sheet = solid_sheet(Color::RED);
        let mut player = Player::new(2, 5);
        player.facing = wolf_core::Direction::Left;
        let entity = RenderEntity::player(&player, &sheet, 16);
        assert_eq!((entity.world_x, entity.world_y), (32.0, 80.0));
        assert_eq!(entity.bottom_y(16), 96.0);
        assert_eq!(entity.opacity, 255);
        let EntityGraphic::Sheet { column, facing, .. } = entity.graphic else {
            panic!("expected a sheet graphic");
        };
        assert_eq!((column, facing), (1, SheetFacing::cardinal(1)));
        assert_eq!(
            crate::sprite::facing_frame_rect(72, 128, column, facing, false),
            Some(Rect::new(24, 32, 24, 32))
        );
    }

    #[test]
    fn the_at_constructors_draw_a_fraction_of_a_tick_further_along() {
        use wolf_core::contact::HalfPoint;
        use wolf_core::follower::Follower;
        let sheet = solid_sheet(Color::RED);
        let mut player = Player::new(2, 5);
        player.begin_step_to(HalfPoint::of_tile(3, 5), 8);
        player.advance_step_by(2);
        let now = RenderEntity::player(&player, &sheet, 16);
        assert_eq!(now.world_x, 36.0);
        // Two pixels a tick at 16-pixel tiles over an 8-tick step.
        for (alpha, x) in [(0.0, 36.0), (0.5, 37.0), (1.0, 38.0)] {
            let entity = RenderEntity::player_at(&player, &sheet, 16, alpha);
            assert_eq!((entity.world_x, entity.world_y), (x, 80.0), "{alpha}");
        }
        assert_eq!(
            RenderEntity::player_at(&player, &sheet, 16, 0.0).world_x,
            now.world_x
        );

        let mut follower = Follower::new(1);
        follower.warp(2, 5, wolf_core::Direction::Down);
        follower.start_step(HalfPoint::of_tile(3, 5), 8);
        follower.advance_step_by(2);
        for (alpha, x) in [(0.0, 36.0), (0.5, 37.0), (1.0, 38.0)] {
            let entity = RenderEntity::follower_at(&follower, &sheet, 16, alpha);
            assert_eq!(entity.world_x, x, "{alpha}");
        }
        assert_eq!(
            RenderEntity::follower_at(&follower, &sheet, 16, 0.0).world_x,
            RenderEntity::follower(&follower, &sheet, 16).world_x
        );
    }

    #[test]
    fn with_opacity_replaces_only_the_opacity() {
        let sheet = solid_sheet(Color::RED);
        let player = Player::new(2, 5);
        let entity = RenderEntity::player(&player, &sheet, 16).with_opacity(90);
        assert_eq!(entity.opacity, 90);
        assert_eq!((entity.world_x, entity.world_y), (32.0, 80.0));
    }

    #[test]
    fn follower_entity_follows_the_follower() {
        let sheet = solid_sheet(Color::RED);
        let mut follower = Follower::new(1);
        follower.warp(2, 5, wolf_core::Direction::Right);
        let entity = RenderEntity::follower(&follower, &sheet, 16);
        assert_eq!((entity.world_x, entity.world_y), (32.0, 80.0));
        assert_eq!(entity.opacity, 255);
        let EntityGraphic::Sheet { column, facing, .. } = entity.graphic else {
            panic!("expected a sheet graphic");
        };
        assert_eq!((column, facing), (1, SheetFacing::cardinal(2)));

        // Mid-step it is drawn between its tiles, in the walk cycle.
        follower.start_step(wolf_core::HalfPoint::of_tile(3, 5), 22);
        follower.advance_step_by(11);
        let entity = RenderEntity::follower(&follower, &sheet, 16);
        assert_eq!((entity.world_x, entity.world_y), (40.0, 80.0));
        let EntityGraphic::Sheet { column, .. } = entity.graphic else {
            panic!("expected a sheet graphic");
        };
        assert_eq!(column, 2, "the right foot comes first");
    }

    /// Tiles and sheet cells of the shadow tests.
    const T: u32 = 16;

    /// A 3 x 4 sheet of `T` x `T` cells: `color` on the cells' last
    /// `rows` rows, transparent above.
    fn bar_sheet(color: Color, rows: u32) -> Texture {
        let (w, h) = (3 * T, 4 * T);
        let pixels = (0..w * h)
            .map(|i| {
                let y = (i / w) % T;
                if y >= T - rows {
                    color
                } else {
                    Color::TRANSPARENT
                }
            })
            .collect();
        Texture::from_rgba(w, h, pixels).unwrap()
    }

    fn sheet_at<'a>(texture: &'a Texture, shadow: &'a Texture, height: i32) -> RenderEntity<'a> {
        RenderEntity {
            world_x: 0.0,
            world_y: T as f32,
            graphic: EntityGraphic::Sheet {
                texture,
                column: 1,
                facing: SheetFacing::default(),
            },
            opacity: u8::MAX,
            tint: [0; 3],
            lift: 0.0,
            shadow: Some(Shadow {
                texture: shadow,
                height,
            }),
            diagonal_sprites: false,
            layout: SheetLayout::Normal,
            idle: true,
            bush: false,
        }
    }

    /// The pixels of `fb` holding `color`, as `(x, y)`.
    fn covered(fb: &FrameBuffer, color: Color) -> Vec<(u32, u32)> {
        (0..fb.height)
            .flat_map(|y| (0..fb.width).map(move |x| (x, y)))
            .filter(|&(x, y)| fb.get_pixel(x, y) == Some(color))
            .collect()
    }

    /// The smallest and largest coordinates of `pixels`.
    fn bounds(pixels: &[(u32, u32)]) -> Option<((u32, u32), (u32, u32))> {
        let xs = pixels.iter().map(|&(x, _)| x);
        let ys = pixels.iter().map(|&(_, y)| y);
        Some((
            (xs.clone().min()?, ys.clone().min()?),
            (xs.max()?, ys.max()?),
        ))
    }

    /// A full-cell red entity in tile row 1 of a `T` x `3T` view, over black.
    fn bush_pixels(bush: bool, lift: i32) -> FrameBuffer {
        let tiles = solid_tiles_texture(T);
        let sheet = bar_sheet(Color::RED, T);
        let camera = Camera2D::new(T, 3 * T);
        let entity = sheet_at(&sheet, &sheet, 0)
            .with_lift_and_shadow(lift, None)
            .with_bush(bush);
        let mut fb = FrameBuffer::new(T, 3 * T);
        render_entities(&mut fb, &camera, &[entity], &tiles, T);
        fb
    }

    #[test]
    fn a_grounded_entity_on_a_square_tile_is_half_see_through_below_half_a_tile() {
        let fb = bush_pixels(true, 0);
        let red = |y| fb.get_pixel(8, y).map(|c| c.r);
        // The upper half of the tile row (rows T..T+8) is opaque, the lower
        // half (rows T+8..2T) is drawn at alpha 128 over black.
        assert_eq!(red(T), Some(255));
        assert_eq!(red(T + 7), Some(255));
        let half = red(T + 8).unwrap();
        assert!((126..=130).contains(&half), "half opacity, got {half}");
        assert_eq!(red(2 * T - 1), Some(half));
    }

    #[test]
    fn the_bush_split_is_half_the_tile_whatever_its_size() {
        // 40 px tiles: the lower 20 rows are see-through.
        let tile = 40;
        let tiles = solid_tiles_texture(tile);
        let (w, h) = (3 * tile, 4 * tile);
        let sheet = Texture::from_rgba(w, h, vec![Color::RED; (w * h) as usize]).unwrap();
        let camera = Camera2D::new(tile, 3 * tile);
        let mut entity = sheet_at(&sheet, &sheet, 0).with_bush(true);
        entity.world_y = tile as f32;
        entity.shadow = None;
        let mut fb = FrameBuffer::new(tile, 3 * tile);
        render_entities(&mut fb, &camera, &[entity], &tiles, tile);
        let red = |y| fb.get_pixel(5, y).map(|c| c.r);
        assert_eq!(red(tile + 19), Some(255));
        assert!(red(tile + 20).unwrap() < 200);
    }

    #[test]
    fn a_lifted_entity_on_a_square_tile_is_drawn_opaque() {
        let fb = bush_pixels(true, 1);
        // Raised one pixel, the whole sprite (rows T-1..2T-1) stays opaque.
        assert_eq!(fb.get_pixel(8, 2 * T - 2).map(|c| c.r), Some(255));
        assert_eq!(fb.get_pixel(8, T + 12).map(|c| c.r), Some(255));
    }

    #[test]
    fn an_entity_off_the_square_tiles_is_drawn_opaque() {
        let fb = bush_pixels(false, 0);
        assert_eq!(fb.get_pixel(8, 2 * T - 1).map(|c| c.r), Some(255));
    }

    #[test]
    fn an_entity_stands_on_the_tile_its_middle_is_in() {
        let sheet = bar_sheet(Color::RED, T);
        let at = |x: f32, y: f32| RenderEntity {
            world_x: x,
            world_y: y,
            ..sheet_entity(&sheet, 0.0)
        };
        let t = T as f32;
        assert_eq!(at(t, 2.0 * t).tile(T), (1, 2));
        // Walking right: still on tile 1 until the middle crosses into 2.
        assert_eq!(at(1.4 * t, 2.0 * t).tile(T), (1, 2));
        assert_eq!(at(1.5 * t, 2.0 * t).tile(T), (2, 2));
        // Off the top-left of the map.
        assert_eq!(at(-0.6 * t, -0.6 * t).tile(T), (-1, -1));
    }

    #[test]
    fn lifted_entities_draw_higher_over_their_grounded_shadow() {
        let tiles = solid_tiles_texture(T);
        // The character: a red bar 12 rows tall; the shadow: 2 blue rows.
        let sheet = bar_sheet(Color::RED, 12);
        let shade = bar_sheet(Color::BLUE, 2);
        let camera = Camera2D::new(T, 3 * T);
        let entity = sheet_at(&sheet, &shade, 0);
        // At rest the sprite covers the shadow.
        let mut fb = FrameBuffer::new(T, 3 * T);
        render_entities(&mut fb, &camera, &[entity], &tiles, T);
        assert_eq!(covered(&fb, Color::BLUE), []);
        // Lifted 5 pixels: the sprite rises, the shadow stays on the
        // ground (the tile's last two rows), and so does the depth.
        let lifted = entity.with_lift_and_shadow(5, entity.shadow);
        assert_eq!(lifted.bottom_y(T), entity.bottom_y(T));
        let mut fb = FrameBuffer::new(T, 3 * T);
        render_entities(&mut fb, &camera, &[lifted], &tiles, T);
        assert_eq!(
            bounds(&covered(&fb, Color::BLUE)),
            Some(((0, 2 * T - 2), (T - 1, 2 * T - 1)))
        );
        assert_eq!(
            bounds(&covered(&fb, Color::RED)),
            Some(((0, T + 4 - 5), (T - 1, 2 * T - 1 - 5)))
        );
    }

    /// The blue channel of the middle of the full-cell shadow under a
    /// see-through character, over black.
    fn shadow_blue(bush: bool, lift: i32) -> u8 {
        let tiles = solid_tiles_texture(T);
        let sheet = bar_sheet(Color::TRANSPARENT, 0);
        let shade = bar_sheet(Color::BLUE, T);
        let camera = Camera2D::new(T, 2 * T);
        let entity = sheet_at(&sheet, &shade, 0)
            .with_lift_and_shadow(
                lift,
                Some(Shadow {
                    texture: &shade,
                    height: 0,
                }),
            )
            .with_bush(bush);
        let mut fb = FrameBuffer::new(T, 2 * T);
        render_entities(&mut fb, &camera, &[entity], &tiles, T);
        fb.get_pixel(T / 2, 2 * T - 1).map(|c| c.b).unwrap_or(0)
    }

    #[test]
    fn a_grounded_shadow_on_a_square_tile_is_a_third_as_opaque() {
        assert_eq!(shadow_blue(false, 0), 255, "off the bush");
        let third = shadow_blue(true, 0);
        assert!(
            (84..=86).contains(&third),
            "a third of 255, not a half: {third}"
        );
        // Lifted off the ground the bush does nothing, as for the sprite.
        assert_eq!(shadow_blue(true, 1), 255);
    }

    #[test]
    fn the_foot_row_is_the_tile_row_of_the_bottom_edge() {
        let sheet = bar_sheet(Color::RED, T);
        let at = |row: f32| RenderEntity {
            world_y: row * T as f32,
            ..sheet_entity(&sheet, 0.0)
        };
        assert_eq!(at(0.0).foot_row(T), 0);
        assert_eq!(at(3.0).foot_row(T), 3);
        // Half a tile into the next row, the feet are in that row.
        assert_eq!(at(3.5).foot_row(T), 4);
        assert_eq!(at(-1.0).foot_row(T), -1);
        // A lifted character keeps its row: the height does not count.
        let lifted = at(3.0).with_lift_and_shadow(40, None);
        assert_eq!(lifted.foot_row(T), 3);
    }

    #[test]
    fn height_shrinks_the_shadow() {
        let tiles = solid_tiles_texture(T);
        let sheet = bar_sheet(Color::TRANSPARENT, 0);
        // A shadow covering its whole cell.
        let shade = bar_sheet(Color::BLUE, T);
        let camera = Camera2D::new(T, 2 * T);
        // Half width 8, height 16 off the ground: min(32 / 5, 16 / 4) = 4
        // off each side, min(16, 2) = 2 off the top, min(4, 2) = 2 off the
        // bottom: x 4..12, y 2..14 of the tile above the feet.
        let entity = sheet_at(&sheet, &shade, 16);
        let mut fb = FrameBuffer::new(T, 2 * T);
        render_entities(&mut fb, &camera, &[entity], &tiles, T);
        assert_eq!(
            bounds(&covered(&fb, Color::BLUE)),
            Some(((4, T + 2), (11, 2 * T - 3)))
        );
    }

    /// A 3 x 4 sheet of `frame_w` x `frame_h` cells painted `color`.
    fn solid_sheet_of(frame_w: u32, frame_h: u32, color: Color) -> Texture {
        let (w, h) = (3 * frame_w, 4 * frame_h);
        Texture::from_rgba(w, h, vec![color; (w * h) as usize]).unwrap()
    }

    /// Everything `render_entities` drew before culling: every entity, in
    /// depth order.
    fn render_all(
        fb: &mut FrameBuffer,
        camera: &Camera2D,
        entities: &[RenderEntity<'_>],
        tiles: &Texture,
    ) {
        for entity in depth_sorted(entities, T) {
            draw_entity(fb, camera, entity, tiles, T);
        }
    }

    #[test]
    fn bounds_cover_the_sprite_its_lift_and_its_shadow() {
        let sheet = solid_sheet_of(2 * T, 2 * T, Color::RED);
        let shade = bar_sheet(Color::BLUE, T);
        // A 32 x 32 frame on a 16 px tile: it overhangs 8 px a side and
        // stands 16 px above the tile.
        let entity = RenderEntity {
            world_x: 3.0 * T as f32,
            world_y: 5.0 * T as f32,
            ..sheet_at(&sheet, &shade, 0)
        };
        let [left, top, right, bottom] = entity.world_bounds(T);
        assert_eq!((left, right), (40.0, 72.0));
        assert_eq!((top, bottom), (64.0, 96.0));
        // Lifted, the sprite rises while the shadow stays on the ground.
        let lifted = entity.with_lift_and_shadow(20, entity.shadow);
        let [_, top, _, bottom] = lifted.world_bounds(T);
        assert_eq!((top, bottom), (44.0, 96.0));
        // A tile graphic covers its tile, lifted.
        let tile = RenderEntity {
            graphic: EntityGraphic::Tile(3),
            shadow: None,
            ..lifted
        };
        assert_eq!(tile.world_bounds(T), [48.0, 60.0, 64.0, 76.0]);
    }

    #[test]
    fn entities_off_screen_are_left_out_in_depth_order() {
        let sheet = solid_sheet_of(T, 2 * T, Color::RED);
        let shade = bar_sheet(Color::BLUE, T);
        let camera = Camera2D::new(4 * T, 4 * T);
        let at = |x: f32, y: f32| RenderEntity {
            world_x: x * T as f32,
            world_y: y * T as f32,
            ..sheet_at(&sheet, &shade, 0)
        };
        let entities = [
            at(1.0, 3.0),  // on screen
            at(9.0, 1.0),  // far right
            at(1.0, -9.0), // far above
            at(1.0, 2.0),  // on screen, higher
            at(-9.0, 2.0), // far left
            at(1.0, 9.0),  // far below
            at(4.5, 2.0),  // half a tile past the edge: inside the margin
            at(1.0, -1.0), // just above the edge: inside the margin
        ];
        let kept: Vec<_> = visible_entities(&entities, &camera, (4 * T, 4 * T), T)
            .into_iter()
            .map(|e| (e.world_x / T as f32, e.world_y / T as f32))
            .collect();
        assert_eq!(
            kept,
            [(1.0, 3.0), (1.0, 2.0), (4.5, 2.0), (1.0, -1.0)],
            "in list order"
        );
        // A tall sprite whose feet are below the edge still shows its head.
        let tall = [at(1.0, 4.0)];
        assert_eq!(visible_entities(&tall, &camera, (4 * T, 4 * T), T).len(), 1);
        let nothing = [at(1.0, 6.0)];
        assert!(visible_entities(&nothing, &camera, (4 * T, 4 * T), T).is_empty());
    }

    #[test]
    fn culling_changes_no_pixel() {
        let tiles = solid_tiles_texture(T);
        let wide = solid_sheet_of(2 * T, T, Color::RED);
        let plain = bar_sheet(Color::GREEN, 9);
        let shade = bar_sheet(Color::BLUE, 3);
        let mut seed = 0x9e37_79b9_u32;
        let mut next = |bound: u32| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) % bound
        };
        let entities: Vec<_> = (0..120)
            .map(|_| {
                let sheet = if next(2) == 0 { &wide } else { &plain };
                let mut entity = sheet_at(sheet, &shade, next(40) as i32);
                entity.world_x = next(16 * T) as f32 - 6.0 * T as f32;
                entity.world_y = next(16 * T) as f32 - 6.0 * T as f32;
                entity.opacity = u8::try_from(100 + next(150)).unwrap();
                if next(4) == 0 {
                    entity.shadow = None;
                }
                if next(3) == 0 {
                    entity.lift = next(30) as f32;
                }
                if next(5) == 0 {
                    entity.graphic = EntityGraphic::Tile(next(6));
                }
                entity
            })
            .collect();
        for (shake, view) in [((0, 0), (5 * T, 4 * T)), ((3, -5), (3 * T, 3 * T))] {
            let mut camera = Camera2D::new(view.0, view.1);
            camera.x = 2.0 * T as f32;
            camera.y = T as f32 / 2.0;
            let camera = camera.shifted(shake);
            let mut culled = FrameBuffer::new(view.0, view.1);
            let mut all = FrameBuffer::new(view.0, view.1);
            render_entities(&mut culled, &camera, &entities, &tiles, T);
            render_all(&mut all, &camera, &entities, &tiles);
            assert!(culled.pixels == all.pixels, "view {view:?}");
            assert!(all.pixels.iter().any(|&p| p != Color::BLACK));
        }
    }
    #[test]
    fn a_separated_stand_sheet_draws_one_24_pixel_body() {
        // `ユゥ華奢T.png`: eight 24 px columns; cut as six 32 px ones it drew
        // the standing frame and part of the first walk frame together.
        let (w, h) = (192, 96);
        let sheet = Texture::from_rgba(w, h, vec![Color::RED; (w * h) as usize]).unwrap();
        let entity = RenderEntity {
            diagonal_sprites: true,
            layout: SheetLayout::from_path("CharaChip/ユゥ華奢T.png"),
            ..sheet_entity(&sheet, 0.0)
        };
        let [left, _, right, _] = entity.world_bounds(TILE);
        assert_eq!(right - left, 24.0);
        let plain = RenderEntity {
            layout: SheetLayout::Normal,
            ..entity
        };
        let [left, _, right, _] = plain.world_bounds(TILE);
        assert_eq!(right - left, 32.0, "as a plain sheet it is cut in six");
    }
}
