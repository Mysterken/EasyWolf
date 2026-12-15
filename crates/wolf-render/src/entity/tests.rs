use super::*;
use crate::color::Color;
use crate::test_support::{solid_tiles_texture, test_event, test_page};
use crate::texture::Rect;
use pretty_assertions::assert_eq;
use std::collections::BTreeMap;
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
        pattern_count: 3,
        layout: SheetLayout::Normal,
        idle: true,
        walk_animation: true,
        bush: false,
        masked: false,
        blend: BlendMode::Normal,
        above_characters: false,
        pass_through: false,
        overlays: None,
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
fn above_characters_come_after_every_row_of_the_ordinary_entities() {
    let sheet = solid_sheet(Color::RED);
    let above = |y| RenderEntity {
        above_characters: true,
        ..sheet_entity(&sheet, y)
    };
    // Listed first, it still draws after the ordinary entity of its row...
    let entities = [
        above(1.0),
        sheet_entity(&sheet, 1.0),
        sheet_entity(&sheet, 0.0),
    ];
    let sorted = depth_sorted(&entities, TILE);
    assert!(std::ptr::eq(sorted[0], &entities[2]));
    assert!(std::ptr::eq(sorted[1], &entities[1]));
    assert!(std::ptr::eq(sorted[2], &entities[0]));
    // ...and over an ordinary entity on a lower row too (sub-bucket 2).
    let entities = [sheet_entity(&sheet, 2.0), above(1.0)];
    let sorted = depth_sorted(&entities, TILE);
    assert!(std::ptr::eq(sorted[0], &entities[0]));
    assert!(std::ptr::eq(sorted[1], &entities[1]));
}

#[test]
fn a_pass_through_entity_on_a_lower_row_is_drawn_under_the_ordinary_one() {
    let sheet = solid_sheet(Color::RED);
    let pass = |y| RenderEntity {
        pass_through: true,
        ..sheet_entity(&sheet, y)
    };
    // The player-like ordinary entity on row 1, the pass-through one on row 2.
    let entities = [sheet_entity(&sheet, 1.0), pass(2.0)];
    let sorted = depth_sorted(&entities, TILE);
    assert!(std::ptr::eq(sorted[0], &entities[1]));
    assert!(std::ptr::eq(sorted[1], &entities[0]));
    // Pass-through entities still sort by row among themselves.
    let entities = [pass(2.0), pass(1.0)];
    let sorted = depth_sorted(&entities, TILE);
    assert!(std::ptr::eq(sorted[0], &entities[1]));
}

#[test]
fn above_characters_wins_over_pass_through() {
    let sheet = solid_sheet(Color::RED);
    let both = RenderEntity {
        pass_through: true,
        above_characters: true,
        ..sheet_entity(&sheet, 0.0)
    };
    assert_eq!(both.sub_bucket(), 2);
    let pass = RenderEntity {
        pass_through: true,
        ..sheet_entity(&sheet, 3.0)
    };
    let entities = [both, sheet_entity(&sheet, 2.0), pass];
    let sorted = depth_sorted(&entities, TILE);
    assert!(std::ptr::eq(sorted[0], &entities[2]));
    assert!(std::ptr::eq(sorted[1], &entities[1]));
    assert!(std::ptr::eq(sorted[2], &entities[0]));
}

#[test]
fn the_page_option_marks_an_entity_as_above_characters() {
    let mut textures = HashMap::new();
    textures.insert("CharaChip/Npc.png".to_owned(), solid_sheet(Color::RED));
    let mut curtain = test_page(-1, "CharaChip/Npc.png");
    curtain.flags = 0x38;
    let mut npc = test_page(-1, "CharaChip/Npc.png");
    npc.flags = 0x24;
    let events = [
        test_event(0, 1, 1, vec![curtain]),
        test_event(1, 2, 1, vec![npc]),
    ];
    let entities = event_entities(&events, &[], FIRST_PAGE, &textures, &[], TILE, false);
    assert!(entities[0].above_characters);
    assert!(!entities[1].above_characters);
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
fn a_page_less_event_draws_only_its_live_sheet() {
    let mut textures = HashMap::new();
    textures.insert("CharaChip/Npc.png".to_owned(), solid_sheet(Color::RED));
    let event = test_event(0, 2, 3, vec![test_page(-1, "")]);
    let drawn = |sprite: Option<&str>, erase: bool| {
        let mut actor = EventActor::new(&event);
        actor.place(None);
        actor.sprite = sprite.map(str::to_owned);
        if erase {
            actor.erase(0);
            assert!(actor.step_erase());
            actor.sprite = sprite.map(str::to_owned);
        }
        event_entities(
            std::slice::from_ref(&event),
            &[actor],
            |_| None,
            &textures,
            &[],
            TILE,
            false,
        )
    };
    let entities = drawn(Some("CharaChip/Npc.png"), false);
    assert_eq!(entities.len(), 1);
    assert_eq!(entities[0].blend, BlendMode::Normal);
    assert!(matches!(entities[0].graphic, EntityGraphic::Sheet { .. }));
    assert!(drawn(None, false).is_empty(), "no sheet");
    assert!(drawn(Some(""), false).is_empty(), "blank sheet");
    assert!(drawn(Some("CharaChip/Npc.png"), true).is_empty(), "erased");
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

/// The pixel `(1, 1)` of a `TILE` square showing the sheet `base` at `opacity` with the overlay
/// sheets `layers`, as `(slot, name, color)`.
fn overlaid_pixel(base: &Texture, opacity: u8, layers: &[(i32, &str, Color)]) -> Option<Color> {
    let textures: HashMap<String, Texture> = layers
        .iter()
        .map(|&(_, name, color)| (name.to_owned(), solid_sheet(color)))
        .collect();
    let slots: BTreeMap<i32, String> = layers
        .iter()
        .map(|&(slot, name, _)| (slot, name.to_owned()))
        .collect();
    let entity = sheet_entity(base, 0.0)
        .with_opacity(opacity)
        .with_overlays(SheetOverlays::new(&slots, &textures));
    let tiles = solid_tiles_texture(TILE);
    let mut fb = FrameBuffer::new(TILE, TILE);
    render_entities(&mut fb, &Camera2D::new(TILE, TILE), &[entity], &tiles, TILE);
    fb.get_pixel(1, 1)
}

#[test]
fn an_overlay_layer_of_a_positive_slot_draws_over_the_base_sheet() {
    let base = solid_sheet(Color::RED);
    let pixel = overlaid_pixel(&base, u8::MAX, &[(1, "front", Color::BLUE)]);
    assert_eq!(pixel, Some(Color::BLUE));
}

#[test]
fn an_overlay_layer_of_a_negative_slot_draws_behind_the_base_sheet() {
    let base = solid_sheet(Color::RED);
    let pixel = overlaid_pixel(&base, u8::MAX, &[(-1, "back", Color::BLUE)]);
    assert_eq!(
        pixel,
        Some(Color::RED),
        "an opaque base hides the layer behind it"
    );
    // Where the base is see-through, the layer behind it shows.
    let clear = solid_sheet(Color::TRANSPARENT);
    let pixel = overlaid_pixel(&clear, u8::MAX, &[(-1, "back", Color::BLUE)]);
    assert_eq!(pixel, Some(Color::BLUE));
}

#[test]
fn overlay_layers_draw_in_ascending_slot_order_around_the_base_sheet() {
    let base = solid_sheet(Color::RED);
    let layers = [
        (2, "top", Color::GREEN),
        (-3, "bottom", Color::WHITE),
        (1, "middle", Color::BLUE),
    ];
    assert_eq!(overlaid_pixel(&base, u8::MAX, &layers), Some(Color::GREEN));
    let layers = [(1, "a", Color::GREEN), (2, "b", Color::BLUE)];
    assert_eq!(overlaid_pixel(&base, u8::MAX, &layers), Some(Color::BLUE));
}

#[test]
fn an_overlay_layer_follows_the_opacity_of_the_base_sheet() {
    let base = solid_sheet(Color::RED);
    let layers = [(1, "front", Color::BLUE)];
    let pixel = overlaid_pixel(&base, 0, &layers);
    assert_eq!(
        pixel,
        Some(Color::BLACK),
        "an invisible character shows no layer"
    );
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
    let entity =
        RenderEntity::from_event_page(event, &event.pages[0], Some(actor), &textures, &[], TILE)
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
    let entity =
        RenderEntity::from_event_page(&event, &event.pages[0], Some(&actor), &textures, &[], TILE)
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
fn zoomed_entities_honor_their_blend_mode() {
    let tiles = solid_tiles_texture(TILE);
    let camera = Camera2D::new(TILE * 2, TILE * 2);
    let zoom = ZoomedDraw::new(Some(((0, 0), 50)), false, (TILE * 2, TILE * 2)).unwrap();
    let sheet = solid_sheet(Color::RED);
    let base = sheet_entity(&sheet, 1.0);
    let draw = |graphic, blend, background: Color| {
        let entity = RenderEntity {
            graphic,
            blend,
            ..base
        };
        let mut fb = FrameBuffer::new(TILE * 2, TILE * 2);
        fb.clear(background);
        draw_entity_zoomed(&mut fb, &camera, &entity, &tiles, TILE, &zoom);
        fb.pixels
    };
    let backdrop = Color::rgb(100, 200, 50);
    let tile = EntityGraphic::Tile(3);
    let sheet_graphic = base.graphic;
    for graphic in [tile, sheet_graphic] {
        // Red multiplied by a backdrop keeps only the backdrop's red; black stays black.
        let multiplied = draw(graphic, BlendMode::Multiply, backdrop);
        assert!(multiplied.contains(&Color::rgb(100, 0, 0)));
        assert!(!multiplied.contains(&Color::RED));
        let on_black = draw(graphic, BlendMode::Multiply, Color::BLACK);
        assert!(on_black.iter().all(|&p| p == Color::BLACK));
        // Normal blending still paints the graphic over the backdrop.
        assert!(draw(graphic, BlendMode::Normal, backdrop).contains(&Color::RED));
    }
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
fn with_opacity_replaces_only_the_opacity() {
    let sheet = solid_sheet(Color::RED);
    let player = Player::new(2, 5);
    let entity = RenderEntity::player(&player, &sheet, 16).with_opacity(90);
    assert_eq!(entity.opacity, 90);
    assert_eq!((entity.world_x, entity.world_y), (32.0, 80.0));
}

#[test]
fn a_standing_player_draws_the_pattern_the_route_commands_left() {
    // Route commands 50 to 52 on the hero set the column it stands on, as they do for an event
    // ([`EventActor::sheet_column`]); a step brings back the walk cycle.
    let sheet = solid_sheet(Color::RED);
    let column_of = |entity: RenderEntity<'_>| match entity.graphic {
        EntityGraphic::Sheet { column, .. } => column,
        EntityGraphic::Tile(_) => panic!("expected a sheet graphic"),
    };
    let player = Player::new(2, 5);
    assert_eq!(column_of(RenderEntity::player(&player, &sheet, 16)), 1);
    for pattern in 0..3 {
        let standing = RenderEntity::player(&player, &sheet, 16).with_rest_pattern(pattern);
        assert_eq!(column_of(standing), usize::from(pattern));
    }
    let mut walking = Player::new(2, 5);
    walking.is_moving = true;
    walking.cycle_index = 1;
    let plain = RenderEntity::player(&walking, &sheet, 16);
    let stepping = plain.with_rest_pattern(0);
    assert_eq!(column_of(stepping), column_of(plain), "the walk cycle");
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
        pattern_count: 3,
        layout: SheetLayout::Normal,
        idle: true,
        walk_animation: true,
        bush: false,
        masked: false,
        blend: BlendMode::Normal,
        above_characters: false,
        pass_through: false,
        overlays: None,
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
        pattern_count: 3,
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

#[test]
fn the_opacity_offset_fades_an_entity_and_is_clamped() {
    use wolf_core::{CharacterEffect, CharacterEffects};
    let sheet = solid_sheet(Color::RED);
    let entity = RenderEntity::player(&Player::new(0, 0), &sheet, 16);
    let mut effects = CharacterEffects::default();
    assert_eq!(entity.with_effects(&effects).opacity, 255);
    effects.apply(CharacterEffect::Opacity {
        offset: -100,
        frames: 0,
    });
    assert_eq!(entity.with_effects(&effects).opacity, 155);
    effects.apply(CharacterEffect::Opacity {
        offset: -255,
        frames: 0,
    });
    assert_eq!(entity.with_effects(&effects).opacity, 0);
    effects.apply(CharacterEffect::Opacity {
        offset: 300,
        frames: 0,
    });
    assert_eq!(entity.with_effects(&effects).opacity, 255);
}

#[test]
fn a_page_tile_id_wins_over_the_tileset_image_name_beside_it() {
    // The editor writes the tileset image into the sheet name too; even with
    // that image loaded, the page draws the tile, not a sliced sheet.
    let tileset = solid_sheet(Color::RED);
    let textures = HashMap::from([("MapChip/Base_Tileset.png".to_owned(), tileset)]);
    let event = test_event(0, 1, 1, vec![test_page(366, "MapChip/Base_Tileset.png")]);
    let actor = EventActor::new(&event);
    for actor in [None, Some(&actor)] {
        let entity =
            RenderEntity::from_event_page(&event, &event.pages[0], actor, &textures, &[], TILE)
                .unwrap();
        assert!(matches!(entity.graphic, EntityGraphic::Tile(366)));
        assert_eq!(entity.layout, SheetLayout::Normal);
    }
}

#[test]
fn a_live_sheet_wins_over_a_page_tile_id() {
    let textures = HashMap::from([("CharaChip/New.png".to_owned(), solid_sheet(Color::BLUE))]);
    let event = test_event(0, 1, 1, vec![test_page(366, "MapChip/Base_Tileset.png")]);
    let mut actor = EventActor::new(&event);
    actor.sprite = Some("CharaChip/New.png".to_owned());
    let entity =
        RenderEntity::from_event_page(&event, &event.pages[0], Some(&actor), &textures, &[], TILE)
            .unwrap();
    assert!(matches!(entity.graphic, EntityGraphic::Sheet { .. }));
}

#[test]
fn a_walking_player_with_walk_animation_off_draws_the_pattern_it_was_left_on() {
    // "Walk Animation" off: the hero's route commands 50 to 52 hold their column while it
    // steps, as they do for a standing hero.
    let sheet = solid_sheet(Color::RED);
    let column_of = |entity: RenderEntity<'_>| match entity.graphic {
        EntityGraphic::Sheet { column, .. } => column,
        EntityGraphic::Tile(_) => panic!("expected a sheet graphic"),
    };
    let mut walking = Player::new(2, 5);
    walking.is_moving = true;
    walking.walk_animation = false;
    let entity = RenderEntity::player(&walking, &sheet, 16).with_rest_pattern(0);
    assert_eq!(column_of(entity), 0);
}

#[test]
fn a_looping_map_moves_characters_to_the_copy_nearest_the_view() {
    let sheet = solid_sheet(Color::RED);
    let at = |x: f32, y: f32| RenderEntity {
        world_x: x,
        world_y: y,
        ..sheet_entity(&sheet, 0.0)
    };
    // A 64 x 48 map; the 32 x 32 view looks past its top-left corner, its middle at (-4, -6).
    let mut camera = Camera2D::new(32, 32);
    camera.x = -20.0;
    camera.y = -22.0;
    let positions = [(60.0, 44.0), (4.0, 4.0), (20.0, 12.0)];
    let wrapped = |loops: (bool, bool)| {
        let mut entities: Vec<_> = positions.iter().map(|&(x, y)| at(x, y)).collect();
        wrap_into_view(&mut entities, &camera, (64.0, 48.0), loops);
        entities
            .iter()
            .map(|e| (e.world_x, e.world_y))
            .collect::<Vec<_>>()
    };
    // The far corner's character shows past the near edges; the ones within half a map of the
    // view's middle stay where they are.
    assert_eq!(
        wrapped((true, true)),
        [(-4.0, -4.0), (4.0, 4.0), (20.0, 12.0)]
    );
    assert_eq!(
        wrapped((true, false)),
        [(-4.0, 44.0), (4.0, 4.0), (20.0, 12.0)]
    );
    assert_eq!(wrapped((false, false)), positions);
    // The far side of the map seen from its near side: the near character moves past the far edge.
    camera.x = 50.0;
    camera.y = 30.0;
    let mut entities = [at(4.0, 4.0)];
    wrap_into_view(&mut entities, &camera, (64.0, 48.0), (true, true));
    assert_eq!((entities[0].world_x, entities[0].world_y), (68.0, 52.0));
    // A map with no size moves nothing.
    wrap_into_view(&mut entities, &camera, (0.0, 0.0), (true, true));
    assert_eq!((entities[0].world_x, entities[0].world_y), (68.0, 52.0));
}

/// A sheet entity covering the whole `TILE` x `TILE` frame, drawn with `blend` over `under`;
/// returns the pixel in its middle.
fn blended_pixel(source: Color, under: Color, blend: BlendMode) -> Color {
    let sheet = solid_sheet(source);
    let entity = RenderEntity {
        blend,
        ..sheet_entity(&sheet, 0.0)
    };
    let tiles = solid_tiles_texture(TILE);
    let mut fb = FrameBuffer::new(TILE, TILE);
    fb.clear(under);
    draw_entity(&mut fb, &Camera2D::new(TILE, TILE), &entity, &tiles, TILE);
    fb.get_pixel(1, 2).unwrap()
}

#[test]
fn multiply_leaves_the_destination_under_a_transparent_pixel() {
    let under = Color::rgb(200, 100, 50);
    let source = Color {
        a: 0,
        ..Color::rgb(10, 20, 30)
    };
    assert_eq!(blended_pixel(source, under, BlendMode::Multiply), under);
}

#[test]
fn multiply_scales_the_destination_by_an_opaque_pixel() {
    let out = blended_pixel(
        Color::rgb(255, 128, 0),
        Color::rgb(200, 100, 50),
        BlendMode::Multiply,
    );
    assert_eq!(out, Color::rgb(200, 50, 0));
}

#[test]
fn multiply_keeps_a_black_destination_black() {
    let out = blended_pixel(Color::rgb(200, 150, 100), Color::BLACK, BlendMode::Multiply);
    assert_eq!(out, Color::BLACK);
}

#[test]
fn add_and_subtract_combine_with_the_destination() {
    let under = Color::rgb(100, 100, 250);
    let source = Color::rgb(50, 120, 20);
    assert_eq!(
        blended_pixel(source, under, BlendMode::Add),
        Color::rgb(150, 220, 255)
    );
    assert_eq!(
        blended_pixel(source, under, BlendMode::Subtract),
        Color::rgb(50, 0, 230)
    );
}

#[test]
fn normal_still_covers_the_destination() {
    let out = blended_pixel(Color::rgb(1, 2, 3), Color::rgb(9, 9, 9), BlendMode::Normal);
    assert_eq!(out, Color::rgb(1, 2, 3));
}

#[test]
fn an_event_page_render_mode_picks_the_entity_blend() {
    let textures = HashMap::new();
    for (mode, expected) in [
        (0, BlendMode::Normal),
        (1, BlendMode::Add),
        (2, BlendMode::Subtract),
        (3, BlendMode::Multiply),
        (9, BlendMode::Normal),
    ] {
        let mut page = test_page(5, "");
        page.render_mode = mode;
        let event = test_event(0, 1, 1, vec![page]);
        let entity =
            RenderEntity::from_event_page(&event, &event.pages[0], None, &textures, &[], TILE)
                .unwrap();
        assert_eq!(entity.blend, expected, "render mode {mode}");
    }
}

#[test]
fn the_above_characters_builder_puts_a_pass_through_entity_in_sub_bucket_2() {
    let sheet = solid_sheet(Color::RED);
    let entity = RenderEntity::player(&Player::new(2, 5), &sheet, TILE)
        .with_pass_through(true)
        .with_above_characters(true);
    assert!(entity.above_characters);
    assert_eq!(entity.sub_bucket(), 2);
    assert_eq!(entity.with_above_characters(false).sub_bucket(), 0);
}
