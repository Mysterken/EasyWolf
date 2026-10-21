//! Characters and map events drawn between the ground and overhead passes,
//! in depth (Y) order.

use std::collections::HashMap;

use wolf_core::actor::EventActor;
use wolf_core::{CharacterEffects, Player, event_sheet_column};
use wolf_parsers::map::{WolfEventPage, WolfMapEvent};

use crate::camera::Camera2D;
use crate::framebuffer::FrameBuffer;
use crate::sprite::{SheetFacing, columns_frame_rect, draw_sheet_frame, sheet_columns};
use crate::texture::Texture;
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
/// under it on the ground (Game.exe's).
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
    /// World pixel position of the top-left corner of the entity's tile.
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
}

impl<'a> RenderEntity<'a> {
    /// The player's current frame at its interpolated position.
    pub fn player(player: &Player, texture: &'a Texture, tile_size: u32) -> Self {
        let (world_x, world_y) = player.render_position(tile_size as f32);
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

    /// `event` drawn as `page` on tick `tick`, with its character sheet
    /// looked up by name in `textures`. With `actor`, its live sheet
    /// ([`EventActor::sprite_name`]), position, facing, column
    /// ([`EventActor::sheet_column`]), opacity and effects
    /// ([`Self::with_effects`]); without, the page's
    /// sheet, the map position, the page's direction, [`event_sheet_column`]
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
        tick: u64,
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
                column: actor.map_or_else(
                    || event_sheet_column(page, tick),
                    |actor| actor.sheet_column(tick),
                ),
                facing: actor.map_or_else(
                    || SheetFacing::from_numpad(page.direction),
                    |actor| actor.body.facing.into(),
                ),
            }
        };
        let tile = tile_size as f32;
        let (world_x, world_y) = actor
            .map_or((event.x as f32 * tile, event.y as f32 * tile), |actor| {
                actor.body.render_position(tile)
            });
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
        }
        .with_lift_and_shadow(lift, shadow);
        Some(actor.map_or(entity, |actor| entity.with_effects(&actor.effects)))
    }

    /// World Y of the entity's feet: the bottom edge of its tile.
    pub fn bottom_y(&self, tile_size: u32) -> f32 {
        self.world_y + tile_size as f32
    }
}

/// Every event of `events` that shows a graphic on its active page, in event
/// order, as shown on tick `tick`. `active_page` picks each event's page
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
    tick: u64,
    diagonal_sprites: bool,
) -> Vec<RenderEntity<'a>> {
    events
        .iter()
        .enumerate()
        .filter_map(|(index, event)| {
            let page = event.pages.get(active_page(event)?)?;
            let actor = actors.get(index);
            RenderEntity::from_event_page(event, page, actor, textures, shadows, tile_size, tick)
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
    let mut sorted: Vec<_> = entities.iter().collect();
    sorted.sort_by(|a, b| a.bottom_y(tile_size).total_cmp(&b.bottom_y(tile_size)));
    sorted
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

/// Draws `entity`'s shadow, if it casts one (Game.exe ): the shadow sheet's cell at the character's frame, cut into the
/// character sheet's columns; half its width `hw` and its height `ch`,
/// centered under the feet (the tile's bottom middle,: no jump arc, no height). A height `h` off the ground shrinks
/// it: `min(4 hw / 5, h / 4)` off each side, `min(ch, h / 8)` off the top
/// and `min(hw / 2, h / 8)` off the bottom. Drawn with the character's
/// opacity.
///
/// Not modelled: the third of the opacity on a "bush" tile
/// and the character's blend mode.
fn draw_shadow(
    dest: &mut FrameBuffer,
    camera: &Camera2D,
    entity: &RenderEntity<'_>,
    tile_size: u32,
) {
    let (
        Some(shadow),
        EntityGraphic::Sheet {
            texture,
            column,
            facing,
        },
    ) = (entity.shadow, entity.graphic)
    else {
        return;
    };
    let columns = sheet_columns(texture.width, entity.diagonal_sprites);
    let sheet = shadow.texture;
    let Some(cell) = columns_frame_rect(sheet.width, sheet.height, columns, column, facing) else {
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
    sheet.blit_rect_stretched(dest, rect, cell, entity.opacity);
}

/// Draws `entities` in [`depth_sorted`] order.
pub fn render_entities(
    dest: &mut FrameBuffer,
    camera: &Camera2D,
    entities: &[RenderEntity<'_>],
    tileset: &Texture,
    tile_size: u32,
) {
    for entity in depth_sorted(entities, tile_size) {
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
            RenderEntity::from_event_page(&event, &event.pages[0], None, &textures, &[], TILE, 0),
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
                0,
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
        let entities = event_entities(&events, &[], FIRST_PAGE, &textures, &[], TILE, 0, false);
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
            event_entities(events, &[], |_| page, &textures, &[], TILE, 0, false)
                .first()
                .map(|e| e.graphic)
        };
        assert_eq!(tile(Some(0)), Some(EntityGraphic::Tile(862)));
        assert_eq!(tile(Some(1)), Some(EntityGraphic::Tile(870)));
        assert_eq!(tile(None), None, "no active page: hidden");
        assert_eq!(tile(Some(2)), None, "out of range");
    }

    #[test]
    fn idle_animated_sheets_step_with_the_tick() {
        let mut textures = HashMap::new();
        textures.insert("CharaChip/Npc.png".to_owned(), solid_sheet(Color::RED));
        // Sample Game NPCs: idle animation on (0x23), standard frequency
        // (30 ticks per pattern).
        let events = [test_event(
            0,
            0,
            0,
            vec![test_page(-1, "CharaChip/Npc.png")],
        )];
        let column = |tick| {
            let entities =
                event_entities(&events, &[], FIRST_PAGE, &textures, &[], TILE, tick, false);
            match entities[0].graphic {
                EntityGraphic::Sheet { column, .. } => column,
                EntityGraphic::Tile(_) => panic!("expected a sheet graphic"),
            }
        };
        let columns: Vec<usize> = (0..4).map(|n| column(n * 30)).collect();
        assert_eq!(columns, [1, 0, 1, 2]);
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
            0,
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
            0,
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
            0,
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
}
