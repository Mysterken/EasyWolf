//! Window-independent game runner: simulation tick and frame rendering.

use std::collections::HashMap;

use wolf_core::{InputSnapshot, MapCollision, Player};
use wolf_parsers::{WolfMap, WolfTileSet};
use wolf_render::{
    Camera2D, Color, FrameBuffer, RenderEntity, Scene, Texture, TileMapView, event_entities,
    render_scene,
};

use crate::asset_loader::LoadedGame;

/// Simulation ticks each autotile animation frame is shown for.
pub const TICKS_PER_AUTOTILE_FRAME: u32 = 16;

/// All game state of the vertical slice. Hosts set [`EngineHost::input`],
/// call [`EngineHost::step`] at the fixed tick rate, and present
/// [`EngineHost::framebuffer`] after [`EngineHost::render`].
pub struct EngineHost {
    pub player: Player,
    pub map: WolfMap,
    pub tileset: WolfTileSet,
    pub base_texture: Texture,
    /// Autotile images by autotile number - 1.
    pub autotile_textures: Vec<Option<Texture>>,
    /// Animation frame drawn for every autotile: advances once every
    /// [`TICKS_PER_AUTOTILE_FRAME`] ticks of [`EngineHost::tick_count`].
    pub autotile_frame: u32,
    /// Simulation ticks run by [`EngineHost::step`], wrapping on overflow.
    pub tick_count: u64,
    pub player_texture: Texture,
    /// Character sheets of the map's events, by page `graphic_name`.
    pub event_textures: HashMap<String, Texture>,
    pub camera: Camera2D,
    /// The frame at the game's logical resolution.
    pub framebuffer: FrameBuffer,
    /// Input applied on the next [`EngineHost::step`].
    pub input: InputSnapshot,
    pub tile_size: u32,
    pub clear_color: Color,
}

impl EngineHost {
    /// Places the player at `loaded.player_start` and aims the camera at it.
    pub fn new(loaded: LoadedGame) -> Self {
        let player = Player::new(loaded.player_start.0, loaded.player_start.1);
        let mut host = Self {
            player,
            map: loaded.map,
            tileset: loaded.tileset,
            base_texture: loaded.base_texture,
            autotile_textures: loaded.autotile_textures,
            autotile_frame: 0,
            tick_count: 0,
            player_texture: loaded.player_texture,
            event_textures: loaded.event_textures,
            camera: Camera2D::new(loaded.resolution_width, loaded.resolution_height),
            framebuffer: FrameBuffer::new(loaded.resolution_width, loaded.resolution_height),
            input: InputSnapshot::default(),
            tile_size: loaded.tile_size,
            clear_color: Color::BLACK,
        };
        host.update_camera();
        host
    }

    /// Advances the simulation by one tick: autotile animation clock, player
    /// movement, then camera.
    pub fn step(&mut self) {
        self.tick_count = self.tick_count.wrapping_add(1);
        // Keeping the low 32 bits is harmless: the renderer wraps the frame
        // at each image's frame count.
        #[allow(clippy::cast_possible_truncation)]
        let frame = (self.tick_count / u64::from(TICKS_PER_AUTOTILE_FRAME)) as u32;
        self.autotile_frame = frame;
        let world = MapCollision::new(&self.map, &self.tileset);
        self.player.tick(&self.input, &world);
        self.update_camera();
    }

    /// Composites the current state into [`EngineHost::framebuffer`]: the
    /// map's events as shown by their first page, and the player, which is
    /// drawn over events on its own row.
    pub fn render(&mut self) {
        let mut entities = event_entities(&self.map.events, &self.event_textures, self.tile_size);
        entities.push(RenderEntity::player(
            &self.player,
            &self.player_texture,
            self.tile_size,
        ));
        let scene = Scene {
            tilemap: TileMapView {
                map: &self.map,
                tileset: &self.tileset,
                texture: &self.base_texture,
                autotile_textures: &self.autotile_textures,
                autotile_frame: self.autotile_frame,
                tile_size: self.tile_size,
            },
            entities: &entities,
        };
        render_scene(
            &mut self.framebuffer,
            &self.camera,
            &scene,
            self.clear_color,
        );
    }

    /// Centers the camera on the middle of the player's tile.
    fn update_camera(&mut self) {
        let tile = self.tile_size as f32;
        let (x, y) = self.player.render_position(tile);
        self.camera.update(
            x + tile / 2.0,
            y + tile / 2.0,
            self.map.width as f32 * tile,
            self.map.height as f32 * tile,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::asset_loader::{AssetLoader, SYNTHETIC_STAR_CELL};
    use pretty_assertions::assert_eq;
    use wolf_core::{DEFAULT_WALK_TICKS, Direction};
    use wolf_parsers::WolfString;
    use wolf_parsers::map::{WolfEventPage, WolfMapEvent};

    fn synthetic_host() -> EngineHost {
        EngineHost::new(AssetLoader::load_from(None))
    }

    /// A synthetic host on a 40 x 30 map, larger than the 320 x 240 viewport.
    fn scrolling_host() -> EngineHost {
        let mut game = AssetLoader::load_from(None);
        game.map = AssetLoader::create_synthetic_map(40, 30);
        game.player_start = (20, 15);
        EngineHost::new(game)
    }

    fn walk(host: &mut EngineHost, direction: Direction, ticks: u8) {
        host.input = InputSnapshot {
            up: direction == Direction::Up,
            down: direction == Direction::Down,
            left: direction == Direction::Left,
            right: direction == Direction::Right,
            ..InputSnapshot::default()
        };
        for _ in 0..ticks {
            host.step();
        }
        host.input = InputSnapshot::default();
    }

    #[test]
    fn starts_at_the_map_center() {
        let host = synthetic_host();
        assert_eq!((host.player.tile_x, host.player.tile_y), (10, 7));
        assert_eq!(
            (host.framebuffer.width, host.framebuffer.height),
            (320, 240)
        );
    }

    #[test]
    fn walks_one_tile_in_eight_ticks() {
        let mut host = synthetic_host();
        walk(&mut host, Direction::Right, DEFAULT_WALK_TICKS);
        assert!(host.player.is_moving);
        assert_eq!(host.player.tile_x, 10);
        host.step(); // released: the step completes
        assert!(!host.player.is_moving);
        assert_eq!((host.player.tile_x, host.player.tile_y), (11, 7));
        assert_eq!(host.player.facing, Direction::Right);
    }

    #[test]
    fn walls_stop_the_player() {
        let mut host = synthetic_host();
        walk(&mut host, Direction::Left, 200);
        host.step();
        assert_eq!(host.player.tile_x, 1, "stopped by the perimeter wall");
    }

    #[test]
    fn camera_tracks_the_player() {
        let mut host = scrolling_host();
        // Player at (20, 15): its tile center (328, 248) is the viewport center.
        assert_eq!((host.camera.x, host.camera.y), (168.0, 128.0));
        // The first tick starts the step; four more reach its halfway point.
        walk(&mut host, Direction::Right, 5);
        assert_eq!(host.camera.x, 168.0 + 8.0, "follows mid-step");
        // Four more complete it (and chain the next step while still held).
        walk(&mut host, Direction::Right, 4);
        assert_eq!(host.player.tile_x, 21);
        assert_eq!(host.camera.x, 168.0 + 16.0);
        // Clamped at the map's left edge.
        walk(&mut host, Direction::Left, 255);
        assert_eq!(host.camera.x, 0.0);
    }

    #[test]
    fn camera_stays_put_when_the_map_fits() {
        let mut host = synthetic_host();
        walk(&mut host, Direction::Right, 24);
        assert_eq!((host.camera.x, host.camera.y), (0.0, 0.0));
    }

    #[test]
    fn autotile_frame_advances_every_sixteen_ticks() {
        let mut host = synthetic_host();
        assert_eq!((host.tick_count, host.autotile_frame), (0, 0));
        for _ in 0..TICKS_PER_AUTOTILE_FRAME - 1 {
            host.step();
        }
        assert_eq!(host.autotile_frame, 0, "after 15 steps");
        host.step();
        assert_eq!((host.tick_count, host.autotile_frame), (16, 1));
        for _ in 0..TICKS_PER_AUTOTILE_FRAME {
            host.step();
        }
        assert_eq!((host.tick_count, host.autotile_frame), (32, 2));
    }

    #[test]
    fn renders_autotiles_from_their_images() {
        let mut host = synthetic_host();
        assert!(host.autotile_textures.iter().all(Option::is_none));
        // Autotile 1, solid center, at (2, 2) on the ground layer; its image
        // is one 16 x 80 frame of magenta.
        let magenta = Color::rgb(255, 0, 255);
        let image = Texture::from_rgba(16, 80, vec![magenta; 16 * 80]).unwrap();
        host.autotile_textures[0] = Some(image);
        let cell = 2 * host.map.width as usize + 2;
        host.map.tiles[cell] = 2 * wolf_core::collision::AUTOTILE_ID_BASE + 4444;
        host.render();
        for (x, y) in [(32, 32), (40, 40), (47, 47)] {
            assert_eq!(
                host.framebuffer.get_pixel(x, y),
                Some(magenta),
                "({x}, {y})"
            );
        }
        // Neighbouring grass is untouched.
        assert_eq!(
            host.framebuffer.get_pixel(48 + 8, 40),
            Some(Color::rgb(34, 139, 34))
        );
    }

    /// Page 0 of an event at tile `(x, y)` showing `graphic_name`, or base
    /// tile `graphic_tile_id` when the name is empty.
    fn add_event(host: &mut EngineHost, x: i32, y: i32, graphic_tile_id: i32, graphic_name: &str) {
        let page = WolfEventPage {
            graphic_tile_id,
            graphic_name: WolfString::new(graphic_name),
            direction: 2,
            frame: 1,
            opacity: 255,
            render_mode: 0,
            trigger_type: 0,
            condition_operators: [0x20; 4],
            condition_variables: [0; 4],
            condition_values: [0; 4],
            movement_settings: [3; 3],
            move_type: 0,
            flags: 0x23,
            route_flags: 0,
            route: Vec::new(),
            commands: Vec::new(),
            shadow_graphic: 0,
            contact_width: 0,
            contact_height: 0,
            extra_settings: Vec::new(),
        };
        let id = u32::try_from(host.map.events.len()).unwrap();
        host.map.events.push(WolfMapEvent {
            id,
            name: WolfString::new("event"),
            x,
            y,
            pages: vec![page],
        });
    }

    #[test]
    fn renders_events_depth_sorted_with_the_player() {
        let mut host = synthetic_host();
        let (px, py) = (host.player.tile_x, host.player.tile_y);
        // A 16 x 32 NPC one row below the player: its head covers the
        // player's tile. A tile event (sand, tile 7) left of the player, and
        // an invisible trigger right of it.
        let npc = Color::rgb(1, 2, 3);
        let sheet = Texture::from_rgba(48, 128, vec![npc; 48 * 128]).unwrap();
        host.event_textures
            .insert("CharaChip/Npc.png".to_owned(), sheet);
        add_event(&mut host, px, py + 1, -1, "CharaChip/Npc.png");
        add_event(&mut host, px - 1, py, 7, "");
        add_event(&mut host, px + 1, py, -1, "");
        add_event(&mut host, px, py - 3, -1, "CharaChip/NotLoaded.png");
        host.render();
        let fb = &host.framebuffer;
        let tile = |tx: i32, ty: i32| {
            let center = |t: i32| u32::try_from(t).unwrap() * 16 + 8;
            fb.get_pixel(center(tx), center(ty)).unwrap()
        };
        assert_eq!(tile(px, py), npc, "the lower NPC is drawn over the player");
        assert_eq!(tile(px, py + 1), npc);
        assert_eq!(tile(px - 1, py), Color::rgb(245, 245, 220));
        let grass = Color::rgb(34, 139, 34);
        assert_eq!((tile(px + 1, py), tile(px, py - 3)), (grass, grass));

        // With the NPC moved one row above the player, the player's 24 x 32
        // sprite reaches into the NPC's tile and is drawn in front of it.
        host.map.events[0].y = py - 1;
        host.render();
        let (x, y) = (
            u32::try_from(px).unwrap() * 16,
            u32::try_from(py).unwrap() * 16,
        );
        let fb = &host.framebuffer;
        assert_eq!(fb.get_pixel(x + 8, y - 4), Some(Color::rgb(0, 120, 215)));
        assert_eq!(fb.get_pixel(x + 8, y - 12), Some(npc));
    }

    #[test]
    fn renders_a_non_empty_frame() {
        let mut host = synthetic_host();
        host.render();
        let fb = &host.framebuffer;
        assert!(fb.pixels.iter().any(|&c| c != host.clear_color));
        // Grass inside tile (1, 1), a wall in tile (0, 0).
        assert_eq!(fb.get_pixel(24, 24), Some(Color::rgb(34, 139, 34)));
        assert_eq!(fb.get_pixel(8, 8), Some(Color::rgb(105, 105, 105)));
        // The player's body (facing down: blue) is drawn on its tile.
        let (px, py) = (10 * 16 + 8, 7 * 16 + 8);
        assert_eq!(fb.get_pixel(px, py), Some(Color::rgb(0, 120, 215)));
        // The canopy blends translucent gold over the grass.
        let (sx, sy) = SYNTHETIC_STAR_CELL;
        let canopy = fb.get_pixel(sx * 16 + 8, sy * 16 + 8).unwrap();
        assert_ne!(canopy, Color::rgb(34, 139, 34));
        assert_eq!(canopy.a, 255);
    }
}
