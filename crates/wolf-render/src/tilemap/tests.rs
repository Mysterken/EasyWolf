use super::*;
use crate::color::Color;
use crate::test_support::{
    autotile_color, autotile_texture, solid_tiles_texture, test_map, test_tileset,
};
use pretty_assertions::assert_eq;
use wolf_core::collision::{BASE_TILE_SLOT_OFFSET, BLANK_AUTOTILE_ID, DEFAULT_AUTOTILE_ID};
use wolf_parsers::tileset::passability::{STAR_ABOVE, TRIANGLE_ABOVE};

#[test]
fn eight_column_layout() {
    let cases = [
        (0, (0, 0)),
        (1, (16, 0)),
        (7, (112, 0)),
        (8, (0, 16)),
        (13, (80, 16)),
        (63, (112, 112)),
    ];
    for (id, (x, y)) in cases {
        assert_eq!(
            tile_source_rect(id, 16),
            Rect::new(x, y, 16, 16),
            "tile {id}"
        );
    }
    assert_eq!(tile_source_rect(9, 32), Rect::new(32, 32, 32, 32));
}

#[test]
fn culls_to_the_viewport() {
    let mut camera = Camera2D::new(64, 48);
    assert_eq!(visible_tiles(&camera, 16, 100, 100), (0..4, 0..3));
    // A subpixel offset exposes one more partial tile on each axis.
    camera.x = 8.0;
    camera.y = 20.0;
    assert_eq!(visible_tiles(&camera, 16, 100, 100), (0..5, 1..5));
    // Clipped to the map, including a camera left of / above it.
    camera.x = -40.0;
    camera.y = 1000.0;
    assert_eq!(visible_tiles(&camera, 16, 3, 100), (0..2, 62..66));
    camera.y = 5000.0;
    assert_eq!(visible_tiles(&camera, 16, 3, 100).1, 100..100);
}

#[test]
fn star_filter_separates_passes() {
    // Ground tile 1 (green) at (0, 0), star tile 2 (blue) at (1, 0).
    let map = test_map(2, 1, &[&[1, 2]]);
    let tileset = test_tileset();
    let texture = solid_tiles_texture(4);
    let view = TileMapView {
        map: &map,
        tileset: &tileset,
        texture: &texture,
        autotile_textures: &[],
        autotile_frame: 0,
        tile_size: 4,
        map_loop: (false, false),
    };
    let camera = Camera2D::new(8, 4);

    let mut fb = FrameBuffer::new(8, 4);
    render_layer(&mut fb, &camera, &view, 0, StarFilter::NonStarOnly);
    assert_eq!(
        fb.get_pixel(0, 0),
        Some(Color::GREEN),
        "non-star drawn in pass 1"
    );
    assert_eq!(
        fb.get_pixel(4, 0),
        Some(Color::BLACK),
        "star skipped in pass 1"
    );

    let mut fb = FrameBuffer::new(8, 4);
    render_layer(&mut fb, &camera, &view, 0, StarFilter::StarOnly);
    assert_eq!(
        fb.get_pixel(0, 0),
        Some(Color::BLACK),
        "non-star skipped in pass 3"
    );
    assert_eq!(
        fb.get_pixel(4, 0),
        Some(Color::BLUE),
        "star drawn in pass 3"
    );
}

#[test]
fn triangle_tiles_are_drawn_in_the_star_pass() {
    // Tile 3 (red) carries the sample game's tree-canopy flags: the ▲
    // attribute plus passability from the layer below (0x300).
    let map = test_map(1, 1, &[&[3]]);
    let mut tileset = test_tileset();
    tileset.passability_flags[BASE_TILE_SLOT_OFFSET + 3] = 0x300;
    let texture = solid_tiles_texture(4);
    let view = TileMapView {
        map: &map,
        tileset: &tileset,
        texture: &texture,
        autotile_textures: &[],
        autotile_frame: 0,
        tile_size: 4,
        map_loop: (false, false),
    };
    let camera = Camera2D::new(4, 4);
    let mut fb = FrameBuffer::new(4, 4);
    render_layer(&mut fb, &camera, &view, 0, StarFilter::NonStarOnly);
    assert_eq!(fb.get_pixel(0, 0), Some(Color::BLACK), "skipped in pass 1");
    render_layer(&mut fb, &camera, &view, 0, StarFilter::StarOnly);
    assert_eq!(fb.get_pixel(0, 0), Some(Color::RED), "drawn in pass 3");
}

#[test]
fn the_passes_split_each_cell_at_its_first_star_tile() {
    // One cell: plain green, star blue, plain red. Pass 0 takes the
    // green layer only; the rest takes the star and the red above it.
    let map = test_map(1, 1, &[&[1], &[2], &[3]]);
    let tileset = test_tileset();
    let texture = solid_tiles_texture(4);
    let view = TileMapView {
        map: &map,
        tileset: &tileset,
        texture: &texture,
        autotile_textures: &[],
        autotile_frame: 0,
        tile_size: 4,
        map_loop: (false, false),
    };
    let camera = Camera2D::new(4, 4);
    let drawn = |filter| {
        let mut fb = FrameBuffer::new(4, 4);
        (0..3).for_each(|layer| render_layer(&mut fb, &camera, &view, layer, filter));
        fb.get_pixel(0, 0)
    };
    assert_eq!(drawn(StarFilter::GroundPass), Some(Color::GREEN));
    assert_eq!(drawn(StarFilter::AfterGroundPass), Some(Color::RED));
}

#[test]
fn the_three_passes_draw_each_cell_in_layer_order() {
    // Tile 3 (red) is a triangle tile, tile 2 (blue) a star tile, tile 1 (green) plain.
    // Cells, bottom layer first: (0) triangle, plain; (1) triangle, star; (2) plain, triangle,
    // plain; (3) triangle, star, plain, triangle; (4) star, triangle.
    let map = test_map(
        5,
        1,
        &[
            &[3, 3, 1, 3, 2],
            &[1, 2, 3, 2, 3],
            &[NO_TILE, NO_TILE, 1, 1, NO_TILE],
            &[NO_TILE, NO_TILE, NO_TILE, 3, NO_TILE],
        ],
    );
    let mut tileset = test_tileset();
    tileset.passability_flags[BASE_TILE_SLOT_OFFSET + 3] = TRIANGLE_ABOVE;
    let texture = solid_tiles_texture(4);
    let view = TileMapView {
        map: &map,
        tileset: &tileset,
        texture: &texture,
        autotile_textures: &[],
        autotile_frame: 0,
        tile_size: 4,
        map_loop: (false, false),
    };
    let camera = Camera2D::new(20, 4);
    let mut fb = FrameBuffer::new(20, 4);
    // The three passes, as the scene draws them, each over every layer.
    for filter in [
        StarFilter::GroundPass,
        StarFilter::TriangleChipsOnly,
        StarFilter::StarChipsOnly,
    ] {
        (0..4).for_each(|layer| render_layer(&mut fb, &camera, &view, layer, filter));
    }
    let top = |col: u32| fb.get_pixel(col * 4, 0);
    assert_eq!(top(0), Some(Color::GREEN), "plain over triangle");
    assert_eq!(top(1), Some(Color::BLUE), "star over triangle");
    assert_eq!(top(2), Some(Color::GREEN), "plain over plain over triangle");
    assert_eq!(top(3), Some(Color::RED), "triangle over star over plain");
    assert_eq!(top(4), Some(Color::RED), "triangle over star");
}

#[test]
fn triangle_and_star_passes_split_each_cell_at_its_first_star() {
    // One cell: triangle (red), plain (green), star (blue), plain (green).
    let map = test_map(1, 1, &[&[3], &[1], &[2], &[1]]);
    let mut tileset = test_tileset();
    tileset.passability_flags[BASE_TILE_SLOT_OFFSET + 3] = TRIANGLE_ABOVE;
    let texture = solid_tiles_texture(4);
    let view = TileMapView {
        map: &map,
        tileset: &tileset,
        texture: &texture,
        autotile_textures: &[],
        autotile_frame: 0,
        tile_size: 4,
        map_loop: (false, false),
    };
    let camera = Camera2D::new(4, 4);
    let layer_drawn = |filter, layer| {
        let mut fb = FrameBuffer::new(4, 4);
        render_layer(&mut fb, &camera, &view, layer, filter);
        fb.get_pixel(0, 0) != Some(Color::BLACK)
    };
    let drawn = |filter| [0, 1, 2, 3].map(|layer| layer_drawn(filter, layer));
    assert_eq!(drawn(StarFilter::GroundPass), [false; 4]);
    assert_eq!(
        drawn(StarFilter::TriangleChipsOnly),
        [true, true, false, false]
    );
    assert_eq!(drawn(StarFilter::StarChipsOnly), [false, false, true, true]);
    assert_eq!(
        drawn(StarFilter::AfterGroundPass),
        [false, false, true, true]
    );
}

/// The color of each quarter of a `tile`-sized tile drawn at the origin,
/// sampled at the quarter's top-left pixel, in digit order: TL, TR, BL, BR.
fn quarters(fb: &FrameBuffer, tile: u32) -> [Color; 4] {
    let half = tile / 2;
    [(0, 0), (half, 0), (0, half), (half, half)].map(|(x, y)| fb.get_pixel(x, y).unwrap())
}

/// The colors [`quarters`] reads when each quarter, in digit order, comes
/// from the given row of frame 0.
fn rows_of_frame_0(rows: [u32; 4]) -> [Color; 4] {
    [0, 1, 2, 3].map(|q| autotile_color(0, rows[q as usize], q))
}

#[test]
fn autotile_digits_pick_each_quarters_row() {
    let texture = autotile_texture(4, 1);
    // TL from row 1, TR from row 2, BL from row 3, BR from row 4.
    let mut fb = FrameBuffer::new(4, 4);
    render_autotile(&mut fb, &texture, 3 * AUTOTILE_ID_BASE + 1234, 0, 0, 4, 0);
    assert_eq!(
        quarters(&fb, 4),
        [
            autotile_color(0, 1, 0),
            autotile_color(0, 2, 1),
            autotile_color(0, 3, 2),
            autotile_color(0, 4, 3),
        ]
    );
    // Each quarter is a full 2 x 2 block from its own source quarter.
    assert_eq!(fb.get_pixel(1, 1), Some(autotile_color(0, 1, 0)));
    assert_eq!(fb.get_pixel(3, 3), Some(autotile_color(0, 4, 3)));
    // 0000 is the outer corner; digits above 4 read as the solid center.
    render_autotile(&mut fb, &texture, AUTOTILE_ID_BASE + 9, 0, 0, 4, 0);
    let expected = [0, 0, 0, 4];
    for (quarter, color) in quarters(&fb, 4).into_iter().enumerate() {
        let q = u32::try_from(quarter).unwrap();
        assert_eq!(
            color,
            autotile_color(0, expected[quarter], q),
            "quarter {q}"
        );
    }
}

#[test]
fn autotile_edges_follow_the_digit_order() {
    // A top edge (2244) runs the horizontal strip across both top
    // quarters; a left edge (1414) runs the vertical strip down both left
    // quarters. The sample game's ponds store their edges this way.
    let texture = autotile_texture(4, 1);
    let mut fb = FrameBuffer::new(4, 4);
    render_autotile(&mut fb, &texture, 4 * AUTOTILE_ID_BASE + 2244, 0, 0, 4, 0);
    assert_eq!(quarters(&fb, 4), rows_of_frame_0([2, 2, 4, 4]));
    render_autotile(&mut fb, &texture, 4 * AUTOTILE_ID_BASE + 1414, 0, 0, 4, 0);
    assert_eq!(quarters(&fb, 4), rows_of_frame_0([1, 4, 1, 4]));
}

#[test]
fn autotile_frames_advance_and_wrap() {
    let texture = autotile_texture(4, 3);
    for (frame, column) in [(0, 0), (1, 1), (2, 2), (3, 0), (7, 1)] {
        let mut fb = FrameBuffer::new(4, 4);
        render_autotile(&mut fb, &texture, AUTOTILE_ID_BASE + 4444, 0, 0, 4, frame);
        assert_eq!(
            quarters(&fb, 4),
            [0, 1, 2, 3].map(|q| autotile_color(column, 4, q)),
            "frame {frame}"
        );
    }
    // An image narrower than one tile is treated as a single frame.
    let narrow = Texture::from_rgba(2, 20, vec![Color::RED; 40]).unwrap();
    let mut fb = FrameBuffer::new(4, 4);
    render_autotile(&mut fb, &narrow, AUTOTILE_ID_BASE + 4444, 0, 0, 4, 5);
    assert_eq!(fb.get_pixel(0, 0), Some(Color::RED));
    assert_eq!(
        fb.get_pixel(2, 0),
        Some(Color::BLACK),
        "clipped to the image"
    );
}

#[test]
fn autotile_is_clipped_and_placed_on_screen() {
    let texture = autotile_texture(4, 1);
    let mut fb = FrameBuffer::new(4, 4);
    // Shifted up-left by 2: only the bottom-right quarter is visible.
    render_autotile(&mut fb, &texture, AUTOTILE_ID_BASE + 4444, -2, -2, 4, 0);
    assert_eq!(fb.get_pixel(0, 0), Some(autotile_color(0, 4, 3)));
    assert_eq!(fb.get_pixel(2, 2), Some(Color::BLACK));
    // Far off-screen positions and a tile too small to halve draw nothing.
    let mut fb = FrameBuffer::new(4, 4);
    render_autotile(
        &mut fb,
        &texture,
        AUTOTILE_ID_BASE,
        i32::MAX,
        i32::MIN,
        4,
        0,
    );
    render_autotile(&mut fb, &texture, AUTOTILE_ID_BASE, 0, 0, 1, 0);
    assert!(fb.pixels.iter().all(|&p| p == Color::BLACK));
}

#[test]
fn layers_draw_autotiles_by_slot() {
    // Ground: autotile 1 (solid center), autotile 2 (outer corner), and
    // autotile 3, which has no image.
    let map = test_map(
        3,
        1,
        &[&[
            2 * AUTOTILE_ID_BASE + 4444,
            3 * AUTOTILE_ID_BASE + 1,
            4 * AUTOTILE_ID_BASE + 4444,
        ]],
    );
    let tileset = test_tileset();
    let texture = solid_tiles_texture(4);
    let autotiles = [
        Some(autotile_texture(4, 2)),
        Some(autotile_texture(4, 1)),
        None,
    ];
    let view = TileMapView {
        map: &map,
        tileset: &tileset,
        texture: &texture,
        autotile_textures: &autotiles,
        autotile_frame: 1,
        tile_size: 4,
        map_loop: (false, false),
    };
    let mut fb = FrameBuffer::new(12, 4);
    render_layer(
        &mut fb,
        &Camera2D::new(12, 4),
        &view,
        0,
        StarFilter::NonStarOnly,
    );
    // Autotile 1 is image 0 (2 frames: frame 1), autotile 2 is image 1.
    assert_eq!(fb.get_pixel(0, 0), Some(autotile_color(1, 4, 0)));
    assert_eq!(fb.get_pixel(4, 0), Some(autotile_color(0, 0, 0)));
    assert_eq!(fb.get_pixel(7, 3), Some(autotile_color(0, 1, 3)));
    assert_eq!(fb.get_pixel(8, 0), Some(Color::BLACK), "no image: skipped");
}

#[test]
fn ground_autotiles_are_drawn_over_base_tile_zero() {
    // One-frame autotile image: the left half of every tile is
    // transparent, the right half red.
    let half_clear = Texture::from_rgba(
        4,
        AUTOTILE_ROWS * 4,
        (0..AUTOTILE_ROWS * 4 * 4)
            .map(|i| {
                if i % 4 < 2 {
                    Color::TRANSPARENT
                } else {
                    Color::RED
                }
            })
            .collect(),
    )
    .unwrap();
    // Autotiles 1, 3 and 4 have that image, autotile 2 has none;
    // autotile 3 is a star tile.
    let mut tileset = test_tileset();
    tileset.passability_flags[3] = STAR_ABOVE;
    let texture = solid_tiles_texture(4);
    let autotiles = [
        Some(half_clear.clone()),
        None,
        Some(half_clear.clone()),
        Some(half_clear),
    ];
    let camera = Camera2D::new(12, 4);
    let render = |map: &WolfMap, layer: usize, filter: StarFilter| {
        let view = TileMapView {
            map,
            tileset: &tileset,
            texture: &texture,
            autotile_textures: &autotiles,
            autotile_frame: 0,
            tile_size: 4,
            map_loop: (false, false),
        };
        let mut fb = FrameBuffer::new(12, 4);
        render_layer(&mut fb, &camera, &view, layer, filter);
        [0, 2, 4, 6, 8, 10].map(|x| fb.get_pixel(x, 0).unwrap())
    };

    // Ground: autotile 1, autotile 2 (no image), the star autotile 3.
    // Layer 1: autotile 4, nothing, the star autotile 3.
    let map = test_map(
        3,
        1,
        &[
            &[
                2 * AUTOTILE_ID_BASE + 4444,
                3 * AUTOTILE_ID_BASE + 4444,
                4 * AUTOTILE_ID_BASE + 4444,
            ],
            &[
                5 * AUTOTILE_ID_BASE + 4444,
                NO_TILE,
                4 * AUTOTILE_ID_BASE + 4444,
            ],
        ],
    );
    let (b, r, w) = (Color::BLACK, Color::RED, Color::WHITE);
    assert_eq!(
        render(&map, 0, StarFilter::NonStarOnly),
        [w, r, b, b, b, b],
        "ground pass: underlay only under an autotile with an image"
    );
    assert_eq!(
        render(&map, 0, StarFilter::StarOnly),
        [b, b, b, b, b, r],
        "star pass: no underlay"
    );
    assert_eq!(
        render(&map, 1, StarFilter::NonStarOnly),
        [b, r, b, b, b, b],
        "upper layer: no underlay"
    );
    assert_eq!(
        render(&map, 1, StarFilter::StarOnly),
        [b, b, b, b, b, r],
        "upper layer star pass: no underlay"
    );
}

#[test]
fn star_autotiles_are_drawn_in_the_star_pass() {
    let map = test_map(1, 1, &[&[2 * AUTOTILE_ID_BASE + 4444]]);
    let mut tileset = test_tileset();
    tileset.passability_flags[1] = STAR_ABOVE;
    let texture = solid_tiles_texture(4);
    let autotiles = [Some(autotile_texture(4, 1))];
    let view = TileMapView {
        map: &map,
        tileset: &tileset,
        texture: &texture,
        autotile_textures: &autotiles,
        autotile_frame: 0,
        tile_size: 4,
        map_loop: (false, false),
    };
    let camera = Camera2D::new(4, 4);
    let mut fb = FrameBuffer::new(4, 4);
    render_layer(&mut fb, &camera, &view, 0, StarFilter::NonStarOnly);
    assert_eq!(fb.get_pixel(0, 0), Some(Color::BLACK));
    render_layer(&mut fb, &camera, &view, 0, StarFilter::StarOnly);
    assert_eq!(fb.get_pixel(0, 0), Some(autotile_color(0, 4, 0)));
}

#[test]
fn unpainted_autotile_cells_are_transparent_above_the_ground() {
    // Ground: base tile 1 (green), the blank chip, autotile 1's solid
    // center and one of its edges (real tiles on this layer). Layer 1:
    // autotile 1 in three patterns (transparent there) and autotile 2.
    let map = test_map(
        4,
        1,
        &[
            &[
                1,
                BLANK_AUTOTILE_ID,
                2 * AUTOTILE_ID_BASE + 4444,
                2 * AUTOTILE_ID_BASE + 1414,
            ],
            &[
                DEFAULT_AUTOTILE_ID,
                BLANK_AUTOTILE_ID,
                AUTOTILE_ID_BASE + 2244,
                3 * AUTOTILE_ID_BASE + 4444,
            ],
        ],
    );
    let tileset = test_tileset();
    let texture = solid_tiles_texture(4);
    let autotiles = [Some(autotile_texture(4, 1)), Some(autotile_texture(4, 2))];
    let view = TileMapView {
        map: &map,
        tileset: &tileset,
        texture: &texture,
        autotile_textures: &autotiles,
        autotile_frame: 1,
        tile_size: 4,
        map_loop: (false, false),
    };
    let camera = Camera2D::new(16, 4);
    let mut fb = FrameBuffer::new(16, 4);
    render_layer(&mut fb, &camera, &view, 1, StarFilter::NonStarOnly);
    let drawn: Vec<_> = (0..16)
        .filter(|&x| fb.get_pixel(x, 0) != Some(Color::BLACK))
        .collect();
    assert_eq!(drawn, vec![12, 13, 14, 15], "only autotile 2 on layer 1");
    assert_eq!(fb.get_pixel(12, 0), Some(autotile_color(1, 4, 0)));

    let mut fb = FrameBuffer::new(16, 4);
    render_layer(&mut fb, &camera, &view, 0, StarFilter::NonStarOnly);
    assert_eq!(fb.get_pixel(0, 0), Some(Color::GREEN));
    assert_eq!(
        fb.get_pixel(4, 0),
        Some(Color::BLACK),
        "100000 is never drawn"
    );
    assert_eq!(fb.get_pixel(8, 0), Some(autotile_color(0, 4, 0)));
    assert_eq!(fb.get_pixel(12, 0), Some(autotile_color(0, 1, 0)));
}

#[test]
fn skips_empty_cells_and_autotiles_without_an_image() {
    // Upper layer: -1 and 100000 are empty; autotile 2 has no image.
    let upper = [BLANK_AUTOTILE_ID, NO_TILE, 3 * AUTOTILE_ID_BASE];
    let map = test_map(3, 1, &[&[1, 1, 1], &upper]);
    let tileset = test_tileset();
    let texture = solid_tiles_texture(4);
    let view = TileMapView {
        map: &map,
        tileset: &tileset,
        texture: &texture,
        autotile_textures: &[],
        autotile_frame: 0,
        tile_size: 4,
        map_loop: (false, false),
    };
    let mut fb = FrameBuffer::new(12, 4);
    render_layer(
        &mut fb,
        &Camera2D::new(12, 4),
        &view,
        1,
        StarFilter::NonStarOnly,
    );
    assert!(fb.pixels.iter().all(|&p| p == Color::BLACK));

    // Out-of-range layers and a zero tile size draw nothing.
    render_layer(
        &mut fb,
        &Camera2D::new(12, 4),
        &view,
        2,
        StarFilter::NonStarOnly,
    );
    let zero = TileMapView {
        tile_size: 0,
        map_loop: (false, false),
        ..view
    };
    render_layer(
        &mut fb,
        &Camera2D::new(12, 4),
        &zero,
        0,
        StarFilter::NonStarOnly,
    );
    assert!(fb.pixels.iter().all(|&p| p == Color::BLACK));
}

#[test]
fn omitted_grid_draws_nothing_on_any_layer() {
    let mut map = test_map(2, 1, &[&[0, 0], &[0, 0]]);
    map.tiles.clear();
    let tileset = test_tileset();
    let texture = solid_tiles_texture(4);
    let view = TileMapView {
        map: &map,
        tileset: &tileset,
        texture: &texture,
        autotile_textures: &[],
        autotile_frame: 0,
        tile_size: 4,
        map_loop: (false, false),
    };
    let camera = Camera2D::new(8, 4);
    let mut fb = FrameBuffer::new(8, 4);
    render_layer(&mut fb, &camera, &view, 1, StarFilter::NonStarOnly);
    render_layer(&mut fb, &camera, &view, 0, StarFilter::NonStarOnly);
    assert!(fb.pixels.iter().all(|&p| p == Color::BLACK));
}

#[test]
fn default_autotile_on_the_ground_layer_draws_nothing() {
    // Base tile 0 is opaque white and autotile 1 has an image, yet the
    // default autotile chip on layer 0 draws neither.
    let map = test_map(1, 1, &[&[DEFAULT_AUTOTILE_ID]]);
    let tileset = test_tileset();
    let texture = solid_tiles_texture(4);
    let autotiles = [Some(autotile_texture(4, 1))];
    let view = TileMapView {
        map: &map,
        tileset: &tileset,
        texture: &texture,
        autotile_textures: &autotiles,
        autotile_frame: 0,
        tile_size: 4,
        map_loop: (false, false),
    };
    let camera = Camera2D::new(4, 4);
    for filter in [StarFilter::NonStarOnly, StarFilter::GroundPass] {
        let mut fb = FrameBuffer::new(4, 4);
        render_layer(&mut fb, &camera, &view, 0, filter);
        assert!(fb.pixels.iter().all(|&p| p == Color::BLACK), "{filter:?}");
    }
}

#[test]
fn draws_relative_to_the_camera() {
    let map = test_map(2, 1, &[&[1, 3]]);
    let tileset = test_tileset();
    let texture = solid_tiles_texture(4);
    let view = TileMapView {
        map: &map,
        tileset: &tileset,
        texture: &texture,
        autotile_textures: &[],
        autotile_frame: 0,
        tile_size: 4,
        map_loop: (false, false),
    };
    let mut camera = Camera2D::new(4, 4);
    camera.x = 2.0;
    let mut fb = FrameBuffer::new(4, 4);
    render_layer(&mut fb, &camera, &view, 0, StarFilter::NonStarOnly);
    // Half of tile 1 (green), then half of tile 3 (red).
    let row: Vec<_> = (0..4).map(|x| fb.get_pixel(x, 0).unwrap()).collect();
    assert_eq!(
        row,
        vec![Color::GREEN, Color::GREEN, Color::RED, Color::RED]
    );
}

/// What the ground layer drew before the shortcut: base tile 0, then every autotile.
fn ground_with_base_tile_zero_always(
    view: &TileMapView<'_>,
    camera: &Camera2D,
    size: (u32, u32),
) -> FrameBuffer {
    let mut fb = FrameBuffer::new(size.0, size.1);
    let tile = view.tile_size;
    for col in 0..view.map.width {
        let (x, y) = camera.world_to_screen((col * tile) as f32, 0.0);
        let raw = view.map.tiles[col as usize];
        if raw >= AUTOTILE_ID_BASE {
            view.texture
                .blit_rect(&mut fb, x, y, tile_source_rect(0, tile));
            let slot = MapCollision::tile_slot(raw);
            if let Some(Some(texture)) = view.autotile_textures.get(slot - 1) {
                render_autotile(&mut fb, texture, raw, x, y, tile, view.autotile_frame);
            }
        }
    }
    fb
}

#[test]
fn base_tile_zero_is_skipped_only_under_opaque_autotiles() {
    let half_clear = |tile: u32| {
        Texture::from_rgba(
            tile,
            AUTOTILE_ROWS * tile,
            (0..AUTOTILE_ROWS * tile * tile)
                .map(|i| {
                    if i % tile < tile / 2 {
                        Color::TRANSPARENT
                    } else {
                        Color::RED
                    }
                })
                .collect(),
        )
        .unwrap()
    };
    let translucent = |tile: u32| {
        Texture::from_rgba(
            tile,
            AUTOTILE_ROWS * tile,
            vec![Color::rgba(255, 0, 0, 128); (AUTOTILE_ROWS * tile * tile) as usize],
        )
        .unwrap()
    };
    for tile in [4, 5] {
        let opaque = autotile_texture(tile, 1);
        // Whether the shortcut may hold: opaque quarters over an even tile only.
        for (name, texture, covers) in [
            ("opaque", opaque, tile % 2 == 0),
            ("half clear", half_clear(tile), false),
            ("translucent", translucent(tile), false),
        ] {
            assert_eq!(
                autotile_covers_tile_opaquely(&texture, 2 * AUTOTILE_ID_BASE + 4321, tile, 0),
                covers,
                "{name} at tile size {tile}"
            );
            let map = test_map(
                2,
                1,
                &[&[2 * AUTOTILE_ID_BASE + 4321, 2 * AUTOTILE_ID_BASE + 1]],
            );
            let tileset = test_tileset();
            let ground = solid_tiles_texture(tile);
            let autotiles = [Some(texture)];
            let view = TileMapView {
                map: &map,
                tileset: &tileset,
                texture: &ground,
                autotile_textures: &autotiles,
                autotile_frame: 0,
                tile_size: tile,
                map_loop: (false, false),
            };
            let camera = Camera2D::new(2 * tile, tile);
            let mut fb = FrameBuffer::new(2 * tile, tile);
            render_layer(&mut fb, &camera, &view, 0, StarFilter::NonStarOnly);
            assert_eq!(
                fb,
                ground_with_base_tile_zero_always(&view, &camera, (2 * tile, tile)),
                "{name} at tile size {tile}"
            );
        }
    }
}

#[test]
fn a_transparent_base_tile_zero_is_never_drawn_under_autotiles() {
    // The image's first tile is clear: nothing for the autotile's holes to show.
    let mut ground = solid_tiles_texture(4);
    for y in 0..4 {
        for x in 0..4 {
            ground.pixels[(y * ground.width + x) as usize] = Color::TRANSPARENT;
        }
    }
    ground.refresh_content_bounds();
    let hole = Texture::from_rgba(
        4,
        AUTOTILE_ROWS * 4,
        vec![Color::TRANSPARENT; (AUTOTILE_ROWS * 16) as usize],
    )
    .unwrap();
    let map = test_map(1, 1, &[&[2 * AUTOTILE_ID_BASE + 4444]]);
    let tileset = test_tileset();
    let autotiles = [Some(hole)];
    let view = TileMapView {
        map: &map,
        tileset: &tileset,
        texture: &ground,
        autotile_textures: &autotiles,
        autotile_frame: 0,
        tile_size: 4,
        map_loop: (false, false),
    };
    let mut fb = FrameBuffer::new(4, 4);
    render_layer(
        &mut fb,
        &Camera2D::new(4, 4),
        &view,
        0,
        StarFilter::NonStarOnly,
    );
    assert_eq!(fb, FrameBuffer::new(4, 4));
}

#[test]
fn passes_without_their_tiles_or_layers_draw_nothing() {
    // No star or triangle in the set: those passes draw nothing, tiles 1 and 2 are still
    // drawn by the others.
    let mut plain = test_tileset();
    plain.passability_flags.fill(0);
    let map = test_map(2, 1, &[&[1, 2]]);
    let texture = solid_tiles_texture(4);
    let view = TileMapView {
        map: &map,
        tileset: &plain,
        texture: &texture,
        autotile_textures: &[],
        autotile_frame: 0,
        tile_size: 4,
        map_loop: (false, false),
    };
    let camera = Camera2D::new(8, 4);
    for filter in [
        StarFilter::StarOnly,
        StarFilter::StarChipsOnly,
        StarFilter::TriangleChipsOnly,
    ] {
        let mut fb = FrameBuffer::new(8, 4);
        render_layer(&mut fb, &camera, &view, 0, filter);
        assert_eq!(fb, FrameBuffer::new(8, 4), "{filter:?}");
    }
    let mut fb = FrameBuffer::new(8, 4);
    render_layer(&mut fb, &camera, &view, 0, StarFilter::NonStarOnly);
    assert_eq!(fb.get_pixel(0, 0), Some(Color::GREEN));
    assert_eq!(fb.get_pixel(4, 0), Some(Color::BLUE));
    // A map that omits its tiles draws nothing on any layer.
    let empty = WolfMap {
        tiles: Vec::new(),
        layer_count: 2,
        ..test_map(2, 1, &[&[0, 0]])
    };
    let view = TileMapView {
        map: &empty,
        ..view
    };
    let mut upper = FrameBuffer::new(8, 4);
    render_layer(&mut upper, &camera, &view, 1, StarFilter::NonStarOnly);
    assert_eq!(upper, FrameBuffer::new(8, 4));
    let mut ground = FrameBuffer::new(8, 4);
    render_layer(&mut ground, &camera, &view, 0, StarFilter::NonStarOnly);
    assert_eq!(ground, FrameBuffer::new(8, 4));
}

#[test]
fn a_looping_axis_spans_past_the_map_and_the_other_is_clipped() {
    let mut camera = Camera2D::new(64, 48);
    camera.x = -40.0;
    camera.y = -20.0;
    // 3 x 100 map: x wraps, so the columns left of the map are kept; y is clipped.
    assert_eq!(
        visible_span(&camera, 16, (3, 100), (true, false)),
        (-3..2, 0..2)
    );
    assert_eq!(
        visible_span(&camera, 16, (3, 100), (false, true)),
        (0..2, -2..2)
    );
    // Not wrapping, it is `visible_tiles`.
    let (cols, rows) = visible_tiles(&camera, 16, 3, 100);
    let as_i32 = |r: Range<u32>| r.start as i32..r.end as i32;
    assert_eq!(
        visible_span(&camera, 16, (3, 100), (false, false)),
        (as_i32(cols), as_i32(rows))
    );
    // An empty map spans nothing, wrapping or not.
    assert_eq!(
        visible_span(&camera, 16, (0, 0), (true, true)),
        (0..0, 0..0)
    );
}

#[test]
fn a_looping_map_draws_the_other_sides_tiles_past_its_edges() {
    // 2 x 2: green, red over red, green.
    let map = test_map(2, 2, &[&[1, 3, 3, 1]]);
    let tileset = test_tileset();
    let texture = solid_tiles_texture(4);
    let draw = |loops: (bool, bool)| {
        let view = TileMapView {
            map: &map,
            tileset: &tileset,
            texture: &texture,
            autotile_textures: &[],
            autotile_frame: 0,
            tile_size: 4,
            map_loop: loops,
        };
        // Half a tile up and left of the map, and 4 tiles across: past every edge.
        let mut camera = Camera2D::new(16, 16);
        camera.x = -4.0;
        camera.y = -4.0;
        let mut fb = FrameBuffer::new(16, 16);
        render_layer(&mut fb, &camera, &view, 0, StarFilter::NonStarOnly);
        fb
    };
    let empty = FrameBuffer::new(1, 1).get_pixel(0, 0);
    let both = draw((true, true));
    // Screen (0, 0) is tile (-1, -1), map tile (1, 1): green; (4, 0) is (0, -1), map (0, 1): red.
    assert_eq!(both.get_pixel(0, 0), Some(Color::GREEN));
    assert_eq!(both.get_pixel(4, 0), Some(Color::RED));
    assert_eq!(both.get_pixel(0, 4), Some(Color::RED));
    assert_eq!(both.get_pixel(4, 4), Some(Color::GREEN));
    // Past the far edges: (12, 12) is tile (2, 2), map (0, 0).
    assert_eq!(both.get_pixel(12, 12), Some(Color::GREEN));
    assert_eq!(both.get_pixel(15, 8), Some(Color::RED));
    // Only x wraps: the row above the map stays empty, the left column wraps.
    let x_only = draw((true, false));
    assert_eq!(x_only.get_pixel(0, 0), empty);
    assert_eq!(x_only.get_pixel(0, 4), Some(Color::RED));
    assert_eq!(x_only.get_pixel(12, 4), Some(Color::GREEN));
    // Not looping: only the map itself.
    let plain = draw((false, false));
    assert_eq!(plain.get_pixel(0, 0), empty);
    assert_eq!(plain.get_pixel(4, 4), Some(Color::GREEN));
    assert_eq!(plain.get_pixel(12, 12), empty);
}

#[test]
fn upper_layer_base_tile_zero_is_drawn() {
    // Chip 0 is red; layer 0 holds chip 1 (green) under every cell. The
    // last two cells hold the values that draw nothing.
    let upper = [0, BLANK_AUTOTILE_ID, DEFAULT_AUTOTILE_ID];
    let none = [NO_TILE; 3];
    let tileset = test_tileset();
    let mut texture = solid_tiles_texture(4);
    for y in 0..4 {
        for x in 0..4 {
            texture.pixels[(y * texture.width + x) as usize] = Color::RED;
        }
    }
    for layer in [1, 2] {
        let layers: [&[u32]; 3] = if layer == 1 {
            [&[1, 1, 1], &upper, &none]
        } else {
            [&[1, 1, 1], &none, &upper]
        };
        let map = test_map(3, 1, &layers);
        let view = TileMapView {
            map: &map,
            tileset: &tileset,
            texture: &texture,
            autotile_textures: &[],
            autotile_frame: 0,
            tile_size: 4,
            map_loop: (false, false),
        };
        let mut fb = FrameBuffer::new(12, 4);
        render_layer(
            &mut fb,
            &Camera2D::new(12, 4),
            &view,
            layer,
            StarFilter::NonStarOnly,
        );
        assert_eq!(fb.get_pixel(0, 0), Some(Color::RED), "layer {layer}");
        assert_eq!(fb.get_pixel(4, 0), Some(Color::BLACK), "100000");
        assert_eq!(fb.get_pixel(8, 0), Some(Color::BLACK), "104444");
    }
}
