//! The desktop's game runner: [`EngineHost`] over the `Data` folder on
//! disk, with saves and text files in the game folder around it.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use wolf_core::StepUnit;
use wolf_host::{DiskGameFolder, EngineHost, LoadedGame};

/// The environment variable that asks for the persistent error ledger: `1`
/// writes it, `0` does not even in a dev build.
pub const ERROR_LOG_VAR: &str = "EASYWOLF_ERROR_LOG";

/// The ledger's file, in the working directory.
pub const ERROR_LOG_FILE: &str = "easywolf_errors.log";

/// Where the engine's faults are logged: [`ERROR_LOG_FILE`] when `setting`
/// (the value of [`ERROR_LOG_VAR`]) is `1`, or unset in a `dev` (debug)
/// build; nowhere otherwise.
pub fn error_log_path(setting: Option<&str>, dev: bool) -> Option<PathBuf> {
    let on = match setting {
        Some(value) => value == "1",
        None => dev,
    };
    on.then(|| PathBuf::from(ERROR_LOG_FILE))
}

/// `loaded`'s runner, keeping saves and text files in the folder around
/// `data_dir` (the game folder) when there is one, and logging its faults
/// where [`error_log_path`] says.
pub fn desktop_host(loaded: LoadedGame, data_dir: Option<&Path>) -> EngineHost {
    let mut host = EngineHost::new(loaded);
    host.set_clock(Rc::new(wolf_host::InstantClock::new()));
    host.error_log_path = error_log_path(
        std::env::var(ERROR_LOG_VAR).ok().as_deref(),
        cfg!(debug_assertions),
    );
    if let Some(game_dir) = data_dir.and_then(Path::parent) {
        host.set_game_folder(Rc::new(DiskGameFolder::with_data(
            game_dir,
            host.files.clone(),
        )));
    }
    host
}

/// The environment variable that turns the game's own step unit off (a
/// debug override): with `1` the characters move whole tiles, as the host did
/// before the game's unit became the default.
pub const WHOLE_TILE_STEP_VAR: &str = "EASYWOLF_WHOLE_TILE_STEP";

/// Keeps `host`'s characters in the game's own unit (half tiles when
/// Game.dat settings byte 8 is not 1), which [`EngineHost::new`] already
/// set, unless `whole_tiles` asks for the debug override. Returns whether
/// the characters move in half tiles.
pub fn configure_step_unit(host: &mut EngineHost, whole_tiles: bool) -> bool {
    if whole_tiles {
        host.events.step_unit = StepUnit::Whole;
    }
    host.events.step_unit == StepUnit::Half
}

/// The font files (`*.ttf`, `*.otf`, `*.ttc`) directly inside `dir`, with
/// their bytes, in path order.
fn font_files_in(dir: &Path) -> Vec<Vec<u8>> {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension().is_some_and(|extension| {
                ["ttf", "otf", "ttc"]
                    .iter()
                    .any(|known| extension.eq_ignore_ascii_case(known))
            })
        })
        .collect();
    paths.sort();
    paths
        .into_iter()
        .filter_map(|path| std::fs::read(path).ok())
        .collect()
}

/// Gives `host` the fonts around the game, as Game.exe registers them: the
/// font files in the game folder (the parent of `Data`; the `Data` folder's
/// own are already loaded), then the installed ones for the families the
/// game names.
pub fn load_fonts(host: &mut EngineHost, data_dir: Option<&Path>) {
    if let Some(game_dir) = data_dir.and_then(Path::parent) {
        host.add_game_fonts(font_files_in(game_dir));
    }
    host.use_system_fonts();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::asset_loader::load_from as load_with;
    use wolf_host::{ContainerRegistry, LoadedGame};

    fn load_from(data_dir: Option<&std::path::Path>) -> LoadedGame {
        load_with(data_dir, &ContainerRegistry::builtin())
    }
    use pretty_assertions::assert_eq;
    use wolf_core::{
        CollisionWorld, DEFAULT_WALK_TICKS, Direction, InlineImage, InputSnapshot, MapCollision,
        SaveFiles, StepUnit, StringHost,
    };
    use wolf_host::assets::SYNTHETIC_STAR_CELL;
    use wolf_host::engine::TICKS_PER_AUTOTILE_FRAME;
    use wolf_host::{AssetLoader, EntryKey, TextEntry, TransferError};
    use wolf_parsers::map::{WolfEventPage, WolfMapEvent};
    use wolf_parsers::{EventCommand, WolfString};
    use wolf_render::{Color, Texture};

    #[test]
    fn the_error_log_is_asked_for_by_the_environment_or_a_dev_build() {
        let log = Some(PathBuf::from(ERROR_LOG_FILE));
        assert_eq!(error_log_path(Some("1"), false), log);
        assert_eq!(error_log_path(None, true), log);
        assert_eq!(error_log_path(None, false), None);
        assert_eq!(error_log_path(Some("0"), true), None);
    }

    fn synthetic_host() -> EngineHost {
        let mut host = EngineHost::new(AssetLoader::load_from(None));
        // Windows start their text at system variable 8 (12 on this
        // 320 x 240 screen); the layouts these tests pin down were
        // measured with 16-pixel text.
        host.events.world.variables.system.insert(8, 16);
        host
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
    fn walks_one_tile_in_sixteen_ticks() {
        // The host steps in half tiles, eight ticks each at the standard
        // move speed.
        let mut host = synthetic_host();
        walk(&mut host, Direction::Right, 2 * DEFAULT_WALK_TICKS);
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
        // Whole-tile steps: the wall stops the player on a tile boundary.
        host.events.step_unit = StepUnit::Whole;
        walk(&mut host, Direction::Left, 200);
        host.step();
        assert_eq!(host.player.tile_x, 1, "stopped by the perimeter wall");
    }

    #[test]
    fn camera_tracks_the_player() {
        let mut host = scrolling_host();
        // Player at (20, 15): its tile center (328, 248) is the viewport center.
        assert_eq!((host.camera.x, host.camera.y), (168.0, 128.0));
        // The first tick starts the step, a half tile in eight ticks; four
        // more reach its halfway point.
        walk(&mut host, Direction::Right, 5);
        assert_eq!(host.camera.x, 168.0 + 4.0, "follows mid-step");
        // Twelve more finish the tile (and chain the next step while still
        // held).
        walk(&mut host, Direction::Right, 12);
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

    fn message_command(text: &str) -> EventCommand {
        EventCommand {
            command_type: 101,
            int_args: Vec::new(),
            branch_depth: 0,
            str_args: vec![WolfString::new(text)],
            route: None,
        }
    }

    fn transfer_command(map_id: i32, x: i32, y: i32) -> EventCommand {
        EventCommand {
            command_type: 130,
            int_args: vec![-1, x, y, map_id, 0],
            branch_depth: 0,
            str_args: Vec::new(),
            route: None,
        }
    }

    /// Adds an invisible event at `(x, y)` running `commands` on `trigger_type`.
    fn add_script(
        host: &mut EngineHost,
        x: i32,
        y: i32,
        trigger_type: u8,
        commands: Vec<EventCommand>,
    ) {
        add_event(host, x, y, -1, "");
        let page = &mut host.map.events.last_mut().unwrap().pages[0];
        page.trigger_type = trigger_type;
        page.commands = commands;
    }

    fn press_action(host: &mut EngineHost) {
        host.input = InputSnapshot {
            action: true,
            ..InputSnapshot::default()
        };
        host.step();
        host.input = InputSnapshot::default();
        host.step();
    }

    fn press_up(host: &mut EngineHost) {
        host.input = InputSnapshot {
            up: true,
            ..InputSnapshot::default()
        };
        host.step();
        host.input = InputSnapshot::default();
        host.step();
    }

    fn fixture_host() -> EngineHost {
        let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../wolf-parsers/tests/fixtures/blank_project/Data");
        desktop_host(load_from(Some(&dir)), Some(&dir))
    }

    #[test]
    fn keyboard_input_box_takes_typed_text() {
        // SampleMapA event 7 line 38's form: `[S0, 0x1003, 30]`, then a
        // message showing the string.
        let mut host = synthetic_host();
        host.interactive_text_input = true;
        let (px, py) = (host.player.tile_x, host.player.tile_y);
        let input = EventCommand {
            command_type: 122,
            int_args: vec![3_000_000, 0x1003, 30],
            branch_depth: 0,
            str_args: Vec::new(),
            route: None,
        };
        add_script(
            &mut host,
            px,
            py + 1,
            0,
            vec![input, message_command("\\s[0]")],
        );
        host.map.events.last_mut().unwrap().pages[0].graphic_tile_id = 0;
        press_action(&mut host);
        assert!(host.text_entry.is_some(), "the box opened");
        // The box takes the keys: held arrows do not walk the hero.
        host.input = InputSnapshot {
            left: true,
            ..InputSnapshot::default()
        };
        host.text_entry_key(EntryKey::Text("Taro".to_owned()));
        for _ in 0..20 {
            host.step();
        }
        assert_eq!((host.player.tile_x, host.player.tile_y), (px, py));
        assert_eq!(
            host.events.world.variables.system_string(68),
            "Taro",
            "system string 68 mirrors the box"
        );
        host.render();
        // 16-pixel text (the base size without Game.dat), 18 a line: the
        // second line of the box, four 16-pixel glyphs in.
        let line_y = host.framebuffer.height - 4 - (2 * 18 + 12) + 6 + 18 + 3;
        assert_eq!(
            host.framebuffer.get_pixel(4 + 6 + 4 * 16, line_y),
            Some(wolf_render::dialog::DIALOG_TEXT),
            "the cursor after \"Taro\""
        );
        host.input = InputSnapshot::default();
        // Flag 0x1000: Escape would cancel; Enter answers.
        assert!(
            host.text_entry
                .as_ref()
                .is_some_and(TextEntry::is_cancellable)
        );
        host.text_entry_key(EntryKey::Submit);
        assert!(host.text_entry.is_none());
        host.step();
        assert_eq!(host.events.message(), Some("Taro"));
    }

    #[test]
    fn command_175_asks_the_shell_to_quit() {
        let mut host = synthetic_host();
        let (px, py) = (host.player.tile_x, host.player.tile_y);
        let end = EventCommand {
            command_type: 175,
            ..message_command("")
        };
        add_script(&mut host, px, py + 1, 0, vec![end]);
        host.map.events.last_mut().unwrap().pages[0].graphic_tile_id = 0;
        assert!(!host.should_exit);
        press_action(&mut host);
        assert!(host.should_exit);
    }

    #[test]
    fn talking_to_an_npc_shows_its_messages() {
        let mut host = synthetic_host();
        let (px, py) = (host.player.tile_x, host.player.tile_y);
        let script = vec![message_command("@3\nYuichi\n  Hi!"), message_command("Bye")];
        add_script(&mut host, px, py + 1, 0, script);
        // A visible NPC: an invisible event on open ground is only reached
        // by standing on it.
        host.map.events.last_mut().unwrap().pages[0].graphic_tile_id = 0;

        press_action(&mut host);
        assert_eq!(host.events.message(), Some("Yuichi\n  Hi!"));
        host.render();
        // The message window draws no frame: the Base System's picture does
        let border = host.framebuffer.get_pixel(4, 194);
        assert_ne!(border, Some(wolf_render::dialog::WINDOW_OUTER));

        // Movement is locked while the message is up.
        walk(&mut host, Direction::Right, 20);
        assert_eq!((host.player.tile_x, host.player.tile_y), (px, py));
        assert_eq!(host.player.facing, Direction::Down);

        press_action(&mut host);
        assert_eq!(host.events.message(), Some("Bye"));
        press_action(&mut host);
        assert_eq!(host.events.message(), None);
        assert!(!host.events.is_busy());
        // Free to walk again.
        walk(&mut host, Direction::Right, 2 * DEFAULT_WALK_TICKS);
        host.step();
        assert_eq!(host.player.tile_x, px + 1);
    }

    #[test]
    fn transfers_load_the_destination_map() {
        let mut host = fixture_host();
        assert_eq!(host.transfer(0, 3, 4), Ok(()));
        assert_eq!((host.player.tile_x, host.player.tile_y), (3, 4));
        assert_eq!((host.map.width, host.map.height), (20, 15));
        // Failures leave everything as it was.
        let errors = [
            (
                host.transfer(0, 20, 0),
                TransferError::OutOfBounds {
                    map_id: 0,
                    x: 20,
                    y: 0,
                },
            ),
            (
                host.transfer(0, 0, -1),
                TransferError::OutOfBounds {
                    map_id: 0,
                    x: 0,
                    y: -1,
                },
            ),
            (
                host.transfer(7, 1, 1),
                TransferError::MapNotFound { map_id: 7 },
            ),
        ];
        for (result, expected) in errors {
            assert_eq!(result, Err(expected));
        }
        assert_eq!((host.player.tile_x, host.player.tile_y), (3, 4));
        assert_eq!(
            synthetic_host().transfer(0, 1, 1),
            Err(TransferError::NoDataDirectory)
        );
    }

    #[test]
    fn transfers_with_a_fade_pass_through_the_cleared_screen() {
        // Command 130 mode 2 (flags 32, the Dungeon Door's): the frame shown
        // fades out over the cleared screen while the event waits, then the
        // cleared screen fades out over the new map.
        let mut host = fixture_host();
        let mut fade = transfer_command(0, 3, 4);
        fade.int_args[4] = 32;
        fade.int_args.push(8);
        add_script(&mut host, 10, 10, 1, vec![fade, message_command("after")]);
        host.events.world.transition = wolf_core::Transition {
            image: None,
            frames: 4,
            wait: false,
        };
        let red = Color::rgb(255, 0, 0);
        host.framebuffer.clear(red);
        let mut frames = Vec::new();
        for _ in 0..8 {
            host.step();
            host.render();
            let pixel = host.framebuffer.get_pixel(0, 0).unwrap();
            frames.push((pixel.r, host.events.message().is_some()));
        }
        assert_eq!((host.player.tile_x, host.player.tile_y), (3, 4));
        assert_eq!(host.player.facing, Direction::Up, "int_args[5] = 8");
        // Red over black at 2/4, 1/4, 0/4; then black over the map at
        // 4/4, 2/4, 1/4, 0/4. The message waits for the first run.
        let reds: Vec<u8> = frames.iter().map(|&(r, _)| r).collect();
        assert_eq!(&reds[..4], [127, 63, 0, 0]);
        let shown: Vec<bool> = frames.iter().map(|&(_, shown)| shown).collect();
        assert_eq!(shown, [false, false, false, false, true, true, true, true]);
        assert!(!host.events.world.screen_transition.is_running());
    }

    #[test]
    fn touch_transfer_events_move_the_player() {
        let mut host = fixture_host();
        // One whole-tile step reaches the transfer event's tile.
        host.events.step_unit = StepUnit::Whole;
        // The blank project starts at (0, 0); walk up from mid-map.
        host.player.warp(10, 7);
        let (px, py) = (host.player.tile_x, host.player.tile_y);
        add_script(&mut host, px, py - 1, 3, vec![transfer_command(0, 2, 3)]);
        walk(&mut host, Direction::Up, DEFAULT_WALK_TICKS + 1);
        assert_eq!((host.player.tile_x, host.player.tile_y), (2, 3));
        assert!(!host.player.is_moving);
        // Map 0 is the map already loaded: nothing reloads, the transfer
        // event stays and then completes.
        assert_eq!(host.map.events.len(), 1);
        host.step();
        assert!(!host.events.is_busy());
        // Transfers to missing maps are skipped; the event still finishes.
        add_script(&mut host, 2, 2, 3, vec![transfer_command(9, 1, 1)]);
        walk(&mut host, Direction::Up, DEFAULT_WALK_TICKS + 1);
        host.step();
        assert_eq!((host.player.tile_x, host.player.tile_y), (2, 2));
        assert!(!host.events.is_busy());
    }

    /// Walks the Sample Game's town exit to `SampleMapB` and back
    /// (`.targets/wolf_game`, not checked in). Skipped when absent.
    #[test]
    fn sample_game_exits_connect_the_maps() {
        let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../.targets/wolf_game/Data");
        if !dir.is_dir() {
            eprintln!("skipped: {} not found", dir.display());
            return;
        }
        let mut host = desktop_host(load_from(Some(&dir)), Some(&dir));
        host.transfer(1, 15, 21).unwrap();
        assert_eq!(host.map.events.len(), 24, "on SampleMapA");
        // CE 48 sets the hero's move speed by a move route (line 163, tick
        // 3), which holds the hero until it ends.
        for _ in 0..4 {
            host.step();
        }
        // "[Transfer to B]" at (15, 0), touch, 4 wide: [-1, 12, 24, 2, 16].
        host.player.warp(15, 1);
        walk(&mut host, Direction::Up, DEFAULT_WALK_TICKS + 1);
        assert_eq!((host.map.width, host.map.height), (30, 30));
        assert_eq!((host.player.tile_x, host.player.tile_y), (12, 24));
        assert_eq!(host.map.events.len(), 6);
        assert!(
            host.event_textures
                .contains_key("CharaChip/Animal_Dog1_pochi.png")
        );
        // Mode 1 (flags 16): SampleMapA fades out over SampleMapB, in CE
        // 48's 10 frames with "(Wait)" (line 162), which hold the hero
        let screen = &host.events.world.screen_transition;
        assert!(screen.is_running() && !screen.hides_scene());
        assert_eq!(
            (
                host.events.world.transition.frames,
                host.events.world.transition.wait
            ),
            (10, true)
        );
        let mut held = 0;
        while host.events.world.screen_transition.is_running() {
            host.input = InputSnapshot {
                down: true,
                ..InputSnapshot::default()
            };
            host.step();
            assert_eq!(host.player.tile_y, 24, "held");
            held += 1;
        }
        host.input = InputSnapshot::default();
        assert!(held < 10, "{held}");
        // "Transfer to A" at (11, 26) covers x 9..=13 of row 26.
        walk(&mut host, Direction::Down, 4 * DEFAULT_WALK_TICKS + 2);
        assert_eq!(
            (host.map.width, host.map.height, host.map.events.len()),
            (40, 30, 24)
        );
    }

    /// The Sample Game (`.targets/wolf_game`, not checked in) as it boots:
    /// on its starting position, `TitleMap` (map 0) at (6, 6), before the
    /// title event's first tick; `None` without the game.
    fn sample_boot_host() -> Option<EngineHost> {
        let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../.targets/wolf_game/Data");
        if !dir.is_dir() {
            eprintln!("skipped: {} not found", dir.display());
            return None;
        }
        Some(desktop_host(load_from(Some(&dir)), Some(&dir)))
    }

    /// The Sample Game past its title: where "Start" (`TitleMap` event 0
    /// line 54) moves the hero, `SampleMapA` (map 1) at (15, 21), without
    /// the opening scene.
    fn sample_host() -> Option<EngineHost> {
        let mut host = sample_boot_host()?;
        host.transfer(1, 15, 21).ok()?;
        Some(host)
    }

    /// Steps until the open message's typewriter has shown it all
    fn type_out(host: &mut EngineHost) {
        for _ in 0..1000 {
            if host
                .events
                .shown_message()
                .is_none_or(wolf_core::message::ShownMessage::is_complete)
            {
                return;
            }
            host.step();
        }
        panic!("the message does not finish typing");
    }

    /// Runs the game's first tick if it has not run: CE 48's set-up, whose
    /// hero route (line 163, the move speed) takes that tick's input
    fn settle_boot(host: &mut EngineHost) {
        if host.tick_count == 0 {
            host.step();
        }
    }

    /// Faces `facing` at `(x, y)`, presses confirm, then keeps pressing it
    /// (picking the first choice) until the event ends. Returns the
    /// messages and choice prompts shown, in order.
    fn interact(host: &mut EngineHost, x: i32, y: i32, facing: Direction) -> Vec<String> {
        settle_boot(host);
        host.player.warp(x, y);
        host.player.facing = facing;
        let mut transcript = Vec::new();
        for _ in 0..200 {
            type_out(host);
            press_action(host);
            if let Some(prompt) = host.events.interpreter.choices() {
                transcript.push(format!("[{}]", prompt.options.join(" | ")));
            } else if let Some(text) = host.events.message() {
                transcript.push(text.to_owned());
            }
            if !host.events.is_busy() {
                return transcript;
            }
        }
        panic!("event did not finish: {transcript:?}");
    }

    fn scope(map_id: u32, event_id: u32) -> wolf_core::EventScope {
        wolf_core::EventScope { map_id, event_id }
    }

    #[test]
    fn choice_windows_render_where_game_exe_centers_them() {
        let mut host = synthetic_host();
        let (px, py) = (host.player.tile_x, host.player.tile_y);
        let mut prompt = EventCommand {
            str_args: vec![WolfString::new("Yes"), WolfString::new("No")],
            ..message_command("")
        };
        prompt.command_type = 102;
        prompt.int_args = vec![0x32];
        add_script(
            &mut host,
            px,
            py + 1,
            0,
            vec![message_command("Well?"), prompt],
        );
        host.map.events.last_mut().unwrap().pages[0].graphic_tile_id = 0;
        press_action(&mut host);
        assert_eq!(host.events.message(), Some("Well?"));
        assert!(host.events.interpreter.choices().is_some());
        // Without Game.dat the target is not a legacy one (the executable's
        // own start is the screen branch): centered on (width /
        // 2, height / 5) = (160, 48) with margins of 8; "Yes" / "No"
        // are 48 x 38 in 16-pixel text, so the window is (128, 29), 64 x 54.
        let border = wolf_render::dialog::WINDOW_OUTER;
        host.render();
        // The message window draws no frame.
        assert_ne!(host.framebuffer.get_pixel(4, 170), Some(border));
        // The first frames fade in (64, 128, 192), then 255.
        assert_ne!(
            host.framebuffer.get_pixel(128, 29),
            Some(border),
            "still fading in"
        );
        for _ in 0..3 {
            host.step();
        }
        host.render();
        assert_eq!(host.framebuffer.get_pixel(128, 29), Some(border));
        assert_eq!(host.framebuffer.get_pixel(128, 82), Some(border));
        assert_eq!(host.framebuffer.get_pixel(191, 82), Some(border));
        assert_ne!(host.framebuffer.get_pixel(192, 82), Some(border));
        assert_ne!(host.framebuffer.get_pixel(128, 83), Some(border));
    }

    /// The Sample Game's continue icon and window defaults:
    /// `Text_Pause.png` (17 x 90, 6 frames) of `SysDataBase` type 10 Data 0,
    /// and the system variables Game.exe starts with for Game.dat settings
    /// byte 35 = 1.
    #[test]
    fn sample_game_continue_icon_and_window_defaults() {
        let Some(host) = sample_host() else {
            return;
        };
        let skin = &host.window_skin;
        let pause = skin.pause.as_ref().expect("Text_Pause.png");
        assert_eq!((pause.width, pause.height, skin.pause_frames), (17, 90, 6));
        let vars = &host.events.world.variables;
        let defaults: Vec<i32> = [1, 2, 3, 4, 5, 6, 14, 26, 27]
            .iter()
            .map(|&n| vars.system_var(n))
            .collect();
        assert_eq!(defaults, [-1, -1, -1, -1, 160, 68, 1, 8, 8]);
        let at = wolf_render::continue_icon_position(
            (320, 240),
            (17, 15),
            wolf_render::ContinueIconPlacement {
                window_y: -1,
                x: 160,
                y: 68,
            },
        );
        assert_eq!(at, (152, 225));
    }

    /// The Sample Game's windows: the choice window and cursor
    /// images of `SysDataBase` type 10, and `SampleMapA`'s icon showcase drawn
    /// with its 12 x 12 icons.
    #[test]
    fn sample_game_windows_draw_their_images_and_icons() {
        let Some(mut host) = sample_host() else {
            return;
        };
        let size = |texture: Option<&Texture>| texture.map(|t| (t.width, t.height));
        assert_eq!(size(host.window_skin.window.as_ref()), Some((18, 18)));
        assert_eq!(size(host.window_skin.cursor.as_ref()), Some((12, 12)));
        assert_eq!(host.window_skin.cursor_frames, 1);
        // Type 12 "Text Colors": row 1 "Blue", row 13 "[Sys] Ruby Text".
        let colors = &host.window_skin.text_colors;
        assert_eq!(colors.len(), 30);
        assert_eq!(colors[1], wolf_render::Color::rgb(130, 130, 210));
        assert_eq!(host.window_skin.text_color(13), wolf_render::Color::WHITE);
        let raw = host
            .map
            .events
            .iter()
            .flat_map(|event| &event.pages)
            .flat_map(|page| &page.commands)
            .filter(|command| command.command_type == 101)
            .filter_map(|command| command.str_args.first())
            .map(WolfString::as_str)
            .find(|text| text.contains("0-9 \\i[0]\\i[1]"))
            .expect("the icon showcase")
            .to_owned();
        let message = wolf_core::message::ShownMessage::new(
            &raw,
            |_, _| None,
            wolf_core::message::Typewriter::default(),
        );
        host.load_images(&message.lines);
        let icon = |id| host.inline_images.get(&InlineImage::Icon(id));
        for id in 0..10 {
            assert_eq!(size(icon(id)), Some((12, 12)), "{id}");
        }
        // Icon 0 is drawn as its image, after "0-9 " on the first line.
        let images = &host.inline_images;
        let image_size = |image: &InlineImage| wolf_render::picture::image_size(images, image);
        let fonts = host.fonts.borrow();
        let layout =
            wolf_render::DialogLayout::new(&fonts, 320, 240, &message.lines, image_size).unwrap();
        let first = &layout.text.images[0];
        // After "0-9 " in the base size, on the bottom of the line that the
        // 12-pixel icon is shorter than.
        let size = fonts.base_size();
        let before = u32::try_from(fonts.text_width(0, "0-9 ", size)).unwrap();
        let lift = u32::try_from((size - 12).max(0)).unwrap();
        assert_eq!(
            (&first.image, first.x.unsigned_abs(), first.y.unsigned_abs()),
            (&InlineImage::Icon(0), before, lift)
        );
        let mut fb = wolf_render::FrameBuffer::new(320, 240);
        let style = wolf_render::WindowStyle {
            skin: &host.window_skin,
            images,
            fonts: &fonts,
            scale: 1,
        };
        wolf_render::render_dialog(&mut fb, &message.lines, None, style);
        let image = &images[&InlineImage::Icon(0)];
        let origin = (layout.x + 6 + before, layout.y + 7 + lift);
        let mut opaque = 0;
        for (index, &color) in (0u32..).zip(&image.pixels) {
            let (x, y) = (index % 12, index / 12);
            if color.a == 255 {
                assert_eq!(fb.get_pixel(origin.0 + x, origin.1 + y), Some(color));
                opaque += 1;
            }
        }
        assert!(opaque > 0);
    }

    /// Runs `commands` as a map event until it ends, confirming every
    /// message; returns the messages shown.
    fn run_script(host: &mut EngineHost, commands: &[EventCommand]) -> Vec<String> {
        let scope = wolf_core::EventScope {
            map_id: host.events.map_id,
            event_id: 999,
        };
        host.events.interpreter.start(scope, commands);
        let mut shown = Vec::new();
        for _ in 0..2_000 {
            if !host.events.is_busy() {
                return shown;
            }
            if let Some(text) = host.events.message()
                && shown.last().map(String::as_str) != Some(text)
            {
                shown.push(text.to_owned());
            }
            // Confirm only what waits for it: a press on a tick the script
            // ends reaches the hero's action key.
            let interpreter = &host.events.interpreter;
            if interpreter.has_prompt() || interpreter.is_waiting_for_key() {
                press_action(host);
            } else {
                host.step();
            }
        }
        panic!("script did not finish: {shown:?}");
    }

    /// Command 210 calling Sample Game common event `id` with `args`.
    fn call(id: i32, header: i32, args: &[i32]) -> EventCommand {
        EventCommand {
            command_type: 210,
            int_args: [&[500_000 + id, header][..], args].concat(),
            branch_depth: 0,
            str_args: Vec::new(),
            route: None,
        }
    }

    /// Quantity of item `item` via the Sample Game's own CE 17 into V10.
    fn owned(host: &mut EngineHost, item: i32) -> i32 {
        run_script(host, &[call(17, 0x0100_0001, &[item, 2_000_010])]);
        host.events
            .world
            .variables
            .get_int(scope(1, 999), 2_000_010)
    }

    /// Party member `slot` (1-based) from the variable database "Party".
    fn party_member(host: &EngineHost, slot: i32) -> Option<wolf_core::DbCell> {
        let address = wolf_core::database::DbAddress {
            type_name: Some("Party"),
            type_index: 0,
            data_name: None,
            data_index: 0,
            field_name: None,
            field_index: slot,
        };
        host.events
            .world
            .databases
            .get(wolf_core::DbKind::Variable, &address)
    }

    /// Variable database "Base System Variables" row `n`, field 0.
    fn base_system_variable(host: &EngineHost, n: i32) -> Option<wolf_core::DbCell> {
        let address = wolf_core::database::DbAddress {
            type_name: Some("Base System Variables"),
            type_index: 0,
            data_name: None,
            data_index: n,
            field_name: None,
            field_index: 0,
        };
        host.events
            .world
            .databases
            .get(wolf_core::DbKind::Variable, &address)
    }

    #[test]
    fn sample_game_inn_windows_are_solid_wall() {
        let Some(host) = sample_host() else {
            return;
        };
        // The inn's south wall face (y = 22): windows on layer 2 "match the
        // layer below", the wall on layer 1. From the street, every cell of
        // it is solid, windows included.
        let world = MapCollision::new(&host.map, &host.tileset);
        for x in 29..=37 {
            assert!(!world.is_passable(x, 23, Direction::Up), "({x}, 22)");
        }
    }

    #[test]
    fn sample_game_npcs_are_solid_and_exits_are_not() {
        let Some(host) = sample_host() else {
            return;
        };
        // SampleMapA: every event with a graphic blocks (none is
        // pass-through); invisible ones (exits, the door, the bed) do not.
        let solid = host.events.solid_event_tiles(&host.map.events);
        for (x, y) in [
            (9, 15),
            (30, 17),
            (4, 6),
            (20, 18),
            (7, 15),
            (35, 12),
            (31, 17),
        ] {
            assert!(solid.contains(&(x, y)), "({x}, {y}) is solid");
        }
        for (x, y) in [(15, 0), (15, 29), (34, 11), (37, 18), (31, 24)] {
            assert!(!solid.contains(&(x, y)), "({x}, {y}) is walkable");
        }
    }

    /// Index of the loaded map's event with ID `id`.
    fn event_index(host: &EngineHost, id: u32) -> usize {
        host.map.events.iter().position(|e| e.id == id).unwrap()
    }

    #[test]
    fn sample_game_npcs_face_the_player_by_route() {
        let Some(mut host) = sample_host() else {
            return;
        };
        // Menu Man (event 11, (20, 18)) and Taiga (19, (11, 20)) repeat
        // "Face Toward Leader"; the Inn Cat (18) has the same route but
        // "Don't Move", so it keeps its page's direction (7, up-left). The
        // route turns every second frame (its end takes a frame),
        // so each position gets two.
        let (menu_man, taiga, cat) = (
            event_index(&host, 11),
            event_index(&host, 19),
            event_index(&host, 18),
        );
        for ((x, y), facing) in [((24, 18), Direction::Right), ((20, 23), Direction::Down)] {
            host.player.warp(x, y);
            host.step();
            host.step();
            assert_eq!(
                host.events.actors[menu_man].body.facing, facing,
                "at ({x}, {y})"
            );
        }
        host.player.warp(11, 16);
        host.step();
        host.step();
        assert_eq!(host.events.actors[taiga].body.facing, Direction::Up);
        assert_eq!(host.events.actors[cat].body.facing, Direction::UpLeft);
        let at = |host: &EngineHost, i: usize| {
            let body = &host.events.actors[i].body;
            (body.tile_x, body.tile_y)
        };
        assert_eq!(
            (at(&host, menu_man), at(&host, taiga)),
            ((20, 18), (11, 20))
        );
    }

    #[test]
    fn sample_game_goblin_patrols_its_route() {
        let Some(mut host) = sample_host() else {
            return;
        };
        // The Auto-Move Goblin (event 21) at (32, 17): face left, wait 30,
        // auto-move to (30, 24), wait 30, auto-move back, repeating.
        let goblin = event_index(&host, 21);
        let at = |host: &EngineHost| {
            let body = &host.events.actors[goblin].body;
            (body.tile_x, body.tile_y)
        };
        assert_eq!(at(&host), (32, 17));
        let mut visited = vec![at(&host)];
        // The walk cycle runs across his steps: the sheet shows his feet
        // moving, not only the neutral column.
        let mut walking = std::collections::BTreeSet::new();
        for _ in 0..3_000 {
            host.step();
            if visited.last() != Some(&at(&host)) {
                visited.push(at(&host));
            }
            let actor = &host.events.actors[goblin];
            if actor.body.is_moving {
                walking.insert(actor.sheet_column());
            }
        }
        assert!(
            walking.contains(&1) && walking.contains(&0) && walking.contains(&2),
            "walking columns: {walking:?}"
        );
        let down = visited.iter().position(|&p| p == (30, 24));
        let back = down.and_then(|i| visited[i..].iter().position(|&p| p == (32, 17)));
        assert!(down.is_some() && back.is_some(), "path: {visited:?}");
        // One tile per step, never through a wall or another solid event.
        let world = MapCollision::new(&host.map, &host.tileset);
        for pair in visited.windows(2) {
            let (dx, dy) = (pair[1].0 - pair[0].0, pair[1].1 - pair[0].1);
            let direction = Direction::from_delta(dx, dy).expect("adjacent tiles");
            assert!(
                world.is_passable(pair[0].0, pair[0].1, direction),
                "{pair:?}"
            );
        }
    }

    #[test]
    fn sample_game_common_events_change_and_count_items() {
        let Some(mut host) = sample_host() else {
            return;
        };
        assert_eq!(owned(&mut host, 17), 0, "no Tasty Bread yet");
        // CE 0 "Change Items": item 17, +2, message type 1 (counted item).
        let shown = run_script(&mut host, &[call(0, 3, &[17, 2, 1])]);
        assert_eq!(shown, ["Obtained Tasty Bread」 x2."]);
        assert_eq!(owned(&mut host, 17), 2);
        // Removing more than owned stops at 0 ("at least 0").
        run_script(&mut host, &[call(0, 3, &[17, -5, 0])]);
        assert_eq!(owned(&mut host, 17), 0);
        // "An abnormal Item ID": the worker aborts (172) and CE 17 returns
        // its untouched quantity, 0.
        let quantity = scope(1, 999);
        let vars = &mut host.events.world.variables;
        vars.set_int(quantity, 2_000_010, 77);
        run_script(&mut host, &[call(17, 0x0100_0001, &[-1, 2_000_010])]);
        let vars = &host.events.world.variables;
        assert_eq!(vars.get_int(quantity, 2_000_010), 0);
    }

    #[test]
    fn sample_game_chest_key_opens_the_dungeon_door() {
        let Some(mut host) = sample_host() else {
            return;
        };
        assert_eq!(host.events.map_id, 1, "SampleMapA is map 1");
        // Without the key: locked.
        let locked = interact(&mut host, 34, 12, Direction::Up);
        assert_eq!(
            locked,
            ["It appears to be locked...\nYou must find a key somewhere."]
        );
        // Town chest (event 12) at (7, 15): gives item 19 and opens (871).
        let chest = |host: &EngineHost| {
            let event = host.map.events.iter().find(|e| e.id == 12).unwrap();
            host.events.active_page(event).map(|p| p.graphic_tile_id)
        };
        assert_eq!(chest(&host), Some(863));
        let audio = wolf_core::RecordingAudio::new();
        host.set_audio(Box::new(audio.clone()));
        let opened = interact(&mut host, 7, 16, Direction::Up);
        assert_eq!(opened, ["The chest contained the Dungeon Key!"]);
        assert_eq!(chest(&host), Some(871));
        assert_eq!(owned(&mut host, 19), 1);
        let played: Vec<String> = audio.log().sounds.into_iter().map(|s| s.file).collect();
        assert_eq!(played, ["SE/System_Get2_wolf.ogg"]);
        // With it, the door transfers to the Dungeon entrance.
        interact(&mut host, 34, 12, Direction::Up);
        assert_eq!(host.events.map_id, 3);
        assert_eq!((host.player.tile_x, host.player.tile_y), (7, 27));
        // Map BGM: SampleMapA's on install, then the Dungeon's at 80 %.
        let tracks: Vec<(String, f32)> = audio
            .log()
            .bgm_history
            .into_iter()
            .map(|t| (t.file, t.volume))
            .collect();
        assert_eq!(
            tracks,
            [
                ("BGM/Town05_Kagamiyomi.mid".to_owned(), 1.0),
                ("BGM/Dungeon02_Koya.mid".to_owned(), 0.8),
            ]
        );
    }

    #[test]
    fn sample_game_yuichi_takes_the_bread_and_joins() {
        let Some(mut host) = sample_host() else {
            return;
        };
        // Without bread he only talks.
        assert_eq!(interact(&mut host, 9, 16, Direction::Up).len(), 2);
        assert_eq!(party_member(&host, 2), Some(wolf_core::DbCell::Int(-1)));
        run_script(&mut host, &[call(0, 3, &[17, 1, 0])]);
        let transcript = interact(&mut host, 9, 16, Direction::Up);
        let lines: Vec<&str> = transcript
            .iter()
            .map(|l| l.lines().next().unwrap_or(""))
            .collect();
        assert_eq!(
            lines,
            [
                "Yuichi",
                "Yuichi",
                "[Give Tasty Bread | Some other time]",
                "Yuichi",
                // CE 0 is called with its message on.
                "Lost Tasty Bread x1.",
                "Yuichi the chicken has joined the party!",
                "Yuichi",
                "Wolfarl",
            ]
        );
        // CE 0 took the bread; CE 5 put Yuichi (ally 14) in slot 2.
        assert_eq!(owned(&mut host, 17), 0);
        assert_eq!(party_member(&host, 1), Some(wolf_core::DbCell::Int(12)));
        assert_eq!(party_member(&host, 2), Some(wolf_core::DbCell::Int(14)));
        assert!(
            host.events.active_page(&host.map.events[0]).is_none(),
            "gone"
        );
    }

    /// Each frame of the running event, outermost first: the common event's
    /// name (or "map event") and the opcode it stopped at.
    fn call_stack(host: &EngineHost) -> Vec<String> {
        host.events
            .interpreter
            .call_stack()
            .iter()
            .map(|&(ce, pc)| match ce {
                Some(id) => {
                    let event = host.events.world.common_events.get(id);
                    let name = event.map_or("?", |e| e.name.as_str());
                    let opcode = event
                        .and_then(|e| e.commands.get(pc.saturating_sub(1)))
                        .map_or(0, |c| c.command_type);
                    format!("CE {id} {name:?} line {} (command {opcode})", pc - 1)
                }
                None => format!("map event line {}", pc.saturating_sub(1)),
            })
            .collect()
    }

    fn in_common_event(host: &EngineHost, name: &str) -> bool {
        host.events.interpreter.call_stack().iter().any(|(ce, _)| {
            let event = ce.and_then(|id| host.events.world.common_events.get(id));
            event.is_some_and(|c| c.name == name)
        })
    }

    /// Writes the current frame to `target/headless/<name>.png` for review.
    fn save_frame(host: &EngineHost, name: &str) -> std::path::PathBuf {
        let dir =
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/headless");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("{name}.png"));
        let fb = &host.framebuffer;
        image::save_buffer(
            &path,
            &fb.to_rgba_bytes(),
            fb.width,
            fb.height,
            image::ExtendedColorType::Rgba8,
        )
        .unwrap();
        path
    }

    /// What a headless run of an event saw.
    #[derive(Debug)]
    struct HeadlessRun {
        completed: bool,
        ticks: u32,
        messages: Vec<String>,
        /// The menu frame saved, if one was shown.
        menu_frame: Option<std::path::PathBuf>,
    }

    /// Drives the running event for up to `budget` ticks, pressing confirm
    /// every other tick (picking the first option of every menu).
    fn drive(host: &mut EngineHost, budget: u32) -> HeadlessRun {
        let confirm = InputSnapshot {
            action: true,
            ..InputSnapshot::default()
        };
        let mut run = HeadlessRun {
            completed: false,
            ticks: 0,
            messages: Vec::new(),
            menu_frame: None,
        };
        for tick in 0..budget {
            host.input = if tick % 2 == 0 {
                confirm
            } else {
                InputSnapshot::default()
            };
            host.step();
            run.ticks = tick + 1;
            if let Some(text) = host.events.message()
                && run.messages.last().map(String::as_str) != Some(text)
            {
                run.messages.push(text.to_owned());
            }
            if run.menu_frame.is_none()
                && host.events.interpreter.is_waiting_for_key()
                && in_common_event(host, "X◆Battle Process")
                && host.events.world.pictures.len() > 4
            {
                host.render();
                run.menu_frame = Some(save_frame(host, "dungeon_battle_menu"));
            }
            if !host.events.is_busy() {
                run.completed = true;
                break;
            }
        }
        run
    }

    #[test]
    fn sample_game_base_system_initializes_itself() {
        let Some(mut host) = sample_host() else {
            return;
        };
        let system = |host: &EngineHost, n: i32| {
            host.events
                .world
                .variables
                .get_int(scope(1, 0), 9_000_000 + n)
        };
        // The message speed starts at Game.exe's value.
        assert_eq!(system(&host, 9), 120);
        host.step();
        // CE 48 "Base System Auto-Init" reads the last-used save slot first
        // (221, line 19), which does not end the turn: the first
        // tick goes on to "Other Basic Game Settings" (system variables 9
        // and 37), then its "finish flag" C[99].
        assert_eq!((system(&host, 9), system(&host, 37)), (500, 2));
        assert_eq!(host.events.world.common_selves.int(48, 99), 1);
        // The read-only system variables from Game.exe and Game.dat.
        let read_only: Vec<i32> = (111..=119).map(|n| system(&host, n)).collect();
        assert_eq!(read_only, [1, 0, 0, 10_000, 369, 320, 240, 16, 1]);
        // Lines 40-47: Game.exe 3.69 >= 2.20, so the coordinate scale is
        // sys 116 / 32 and sys 117 / 24 (x10): 10 for 320 x 240.
        assert_eq!(
            [97, 98].map(|n| base_system_variable(&host, n)),
            [
                Some(wolf_core::DbCell::Int(10)),
                Some(wolf_core::DbCell::Int(10))
            ]
        );
        // CE 63 "X[Com]Message Window" runs after CE 48 on the same tick and
        // reads that scale (lines 23-24): the window positions of system
        // variables 1..6.
        let windows: Vec<i32> = (1..=6).map(|n| system(&host, n)).collect();
        assert_eq!(windows, [20, 172, 160, 70, 160, 60]);
        for _ in 0..120 {
            host.step();
        }
        // Parked in its long wait; the other parallel events loop on.
        assert!(host.events.parallel.is_running(48));
        assert!(host.events.parallel.is_running(63));
        assert!(!host.events.parallel.is_running(39), "C[99] is 0: off");
        assert!(!host.events.is_busy(), "nothing holds the player");
    }

    #[test]
    fn sample_game_title_event_waits_for_the_hero_spin() {
        // TitleMap event 0 "Title Event" is autorun (trigger 1): it starts
        // by itself on the first tick. "Start" (line 54) moves to
        // SampleMapA; line 60 zooms the map to 200 % around (160, 120) over
        // 10 frames (290 target 2); line 62 spins the hero with eight right
        // turns two frames apart, then jumps in place; line 63 (202) waits
        // for the route, line 64 waits 7 frames, line 66 talks; line 70
        // zooms back to 100 %.
        let Some(mut host) = sample_boot_host() else {
            return;
        };
        // The game boots on its starting position (SysDataBase type 7 row
        // 0).
        assert_eq!(host.events.map_id, 0, "TitleMap");
        assert_eq!((host.player.tile_x, host.player.tile_y), (6, 6));
        assert!(!host.events.is_busy(), "nothing runs before the first tick");
        let mut route_ticks = Vec::new();
        let mut turned_at = 0;
        let mut title_choices = None;
        let mut messages: Vec<String> = Vec::new();
        let mut first_message = None;
        let mut zoomed_at = None;
        let mut facing = host.player.facing;
        let mut completed = false;
        for tick in 0..2_000 {
            // Confirm every other tick picks "Start" on the title menu and
            // dismisses the messages. The menu opens on "Continue" when
            // Common 48 finds a save (the Sample Game sets system variable
            // 7 then), so Up goes first in that case.
            let off_start = host
                .events
                .interpreter
                .choices()
                .is_some_and(|prompt| prompt.cursor != 0);
            host.input = InputSnapshot {
                action: tick % 2 == 0 && !off_start,
                up: tick % 2 == 0 && off_start,
                ..InputSnapshot::default()
            };
            host.step();
            if tick == 0 {
                assert!(host.events.is_busy(), "the autorun event started");
                assert_eq!(host.events.interpreter.event_id(), Some(0));
            }
            if title_choices.is_none() {
                title_choices = host.events.interpreter.choices().map(|c| c.options.clone());
            }
            if let Some(text) = host.events.message()
                && messages.last().map(String::as_str) != Some(text)
            {
                messages.push(text.to_owned());
            }
            if !host.events.world.routes_running.is_empty() {
                route_ticks.push(tick);
            }
            if host.player.facing != facing {
                facing = host.player.facing;
                turned_at = tick;
            }
            if first_message.is_none() && host.events.message().is_some() {
                first_message = Some(tick);
                assert_eq!(host.events.world.map_zoom.percent(), 200);
            }
            if zoomed_at.is_none() && host.events.world.map_zoom.percent() == 200 {
                zoomed_at = Some(tick);
            }
            if !host.events.is_busy() {
                completed = true;
                break;
            }
        }
        assert!(completed, "the title event ends");
        // Line 44: `102` "<C>Start" "<C>Continue" "<C>Quit".
        let title_choices = title_choices.expect("the title menu");
        assert_eq!(title_choices.len(), 3, "{title_choices:?}");
        for (option, name) in title_choices.iter().zip(["Start", "Continue", "Quit"]) {
            assert!(option.ends_with(name), "{title_choices:?}");
        }
        // Lines 66..69: Wolfarl's four lines, then line 74's controls.
        assert_eq!(messages.len(), 5, "{messages:?}");
        assert!(messages[0].contains("Welcome to the world of WOLF RPG Editor!"));
        assert!(messages[4].contains("Controls"));
        assert_eq!(host.events.map_id, 1, "Start moved to SampleMapA");
        assert_eq!((host.player.tile_x, host.player.tile_y), (15, 21));
        let route_end = *route_ticks.last().expect("the hero's route ran") + 1;
        // The jump at speed 3 keeps the route going 12 frames after the
        // last turn (and its 2-frame wait), and so the event waiting.
        assert!(
            route_end >= turned_at + 12,
            "route ended on tick {route_end}, last turn on tick {turned_at}"
        );
        assert_eq!(facing, Direction::Down, "eight right turns");
        let first_message = first_message.expect("the event talks");
        assert!(
            first_message >= route_end + 7,
            "message on tick {first_message}, route ended on tick {route_end}"
        );
        // The zoom took its 10 frames, and was undone at the end.
        let zoomed_at = zoomed_at.expect("the map zoomed in");
        assert!(zoomed_at < route_end, "zoomed on tick {zoomed_at}");
        assert_eq!(host.events.world.map_zoom.percent(), 100);
        assert!(
            host.skipped.is_empty(),
            "skipped: {:?}",
            host.skipped
                .iter()
                .map(|c| host.describe(c))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn sample_game_transitions_wipe_through_the_rule_image() {
        // SysDataBase type 11 "Transition Types" row 0 "Horizontal Fade"
        // A 160 of kind 0 then 161 / 162 wipes through it.
        let Some(mut host) = sample_host() else {
            return;
        };
        assert_eq!(
            host.events.world.transition_image_file(0).as_deref(),
            Some("SystemFile/Transition_Fade.png")
        );
        assert_eq!(host.events.world.transition_image_file(99), None);
        // The frames keep the hero's sprite as the one part of the line the
        // wipe leaves unchanged. The Sample Game's hero starts without a
        // graphic, so it is given the stock sheet it used to get.
        let files = host.files.clone().expect("the Sample Game's files");
        host.player_texture =
            wolf_host::assets::load_picture_texture(&*files, "CharaChip/Special_Wolfarl.png");
        assert!(host.player_texture.is_some());
        host.events.world.transition.set(0, 20, false);
        host.render();
        assert!(host.events.world.screen_transition.prepare());
        host.step();
        let frozen = host.framebuffer.clone();
        let settings = host.events.world.transition;
        assert!(host.events.world.screen_transition.execute(&settings));
        // Turn the scene white so the wipe shows where it reached.
        host.map.layer_count = 0;
        host.clear_color = Color::rgb(255, 255, 255);
        let mut drawn = Vec::new();
        while host.events.world.screen_transition.is_running() {
            host.step();
            host.render();
            let row = host.framebuffer.width as usize * (host.framebuffer.height as usize / 2);
            let line = &host.framebuffer.pixels[row..row + host.framebuffer.width as usize];
            let frozen_line = &frozen.pixels[row..row + frozen.width as usize];
            drawn.push(line.iter().zip(frozen_line).filter(|(a, b)| a == b).count());
        }
        // A horizontal wipe, not a crossfade: part of the line still shows
        // the frozen frame unchanged midway, and less of it as it goes on.
        let width = host.framebuffer.width as usize;
        assert!(drawn.len() >= 10, "drawn: {drawn:?}");
        let middle = drawn[drawn.len() / 2];
        assert!(middle > 0 && middle < width, "drawn: {drawn:?}");
        assert!(drawn.windows(2).all(|w| w[1] <= w[0]), "drawn: {drawn:?}");
    }

    #[test]
    fn sample_game_recoverer_flashes_the_screen() {
        // Dungeon event 1 "Recoverer" line 4: `151 [0x0196C896, 20]`, the
        // flash (bit 24) of 150 %, 200 %, 150 % over 20 frames: white,
        // fading over 21 frames, the first drawn at 20 / 21; then the
        // event calls common event 4 (`500004`) and plays its sound.
        let Some(mut host) = sample_host() else {
            return;
        };
        host.transfer(3, 7, 6).unwrap();
        let (x, y) = host
            .map
            .events
            .iter()
            .find(|e| e.name.as_str() == "Recoverer")
            .map(|e| (e.x, e.y))
            .expect("the Dungeon has a Recoverer");
        host.player.warp(x, y + 1);
        host.player.facing = Direction::Up;
        let mut alphas = Vec::new();
        let mut completed = false;
        for tick in 0..600 {
            // Confirm the question, "Full recovery" and its reply; then let
            // go, so the event does not start again.
            host.input = InputSnapshot {
                action: tick % 2 == 0 && alphas.is_empty(),
                ..InputSnapshot::default()
            };
            host.step();
            if let Some((color, alpha)) = host.events.world.screen_tone.flash_overlay() {
                assert_eq!(color, [255; 3]);
                if alphas.is_empty() {
                    host.render();
                    let pixel = host.framebuffer.get_pixel(0, 0).unwrap();
                    assert!(pixel.r >= 242 && pixel.g >= 242 && pixel.b >= 242);
                }
                alphas.push(alpha);
            }
            let flashing = host.events.world.screen_tone.flash_overlay().is_some();
            if tick > 0 && !host.events.is_busy() && !alphas.is_empty() && !flashing {
                completed = true;
                break;
            }
        }
        assert!(completed, "the Recoverer's event and flash end");
        assert_eq!(alphas.len(), 20, "flash alphas: {alphas:?}");
        assert_eq!((alphas[0], alphas[19]), (242, 12));
        assert!(host.events.world.screen_tone.is_neutral());
        assert!(
            host.skipped.is_empty(),
            "skipped: {:?}",
            host.skipped
                .iter()
                .map(|c| host.describe(c))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn sample_game_dungeon_chest_battle_runs_headlessly() {
        let Some(mut host) = sample_host() else {
            return;
        };
        settle_boot(&mut host);
        host.transfer(3, 7, 6).unwrap();
        host.player.facing = Direction::Up;
        press_action(&mut host);
        assert!(host.events.is_busy(), "the chest's event starts");
        let run = drive(&mut host, 40_000);
        let entered = host.skipped.iter().any(|c| {
            c.common_event
                .and_then(|id| host.events.world.common_events.get(id))
                .is_some_and(|e| e.name.starts_with('X'))
        }) || run.menu_frame.is_some();
        eprintln!(
            "headless Dungeon chest run: {} after {} ticks",
            if run.completed {
                "ended"
            } else {
                "still running"
            },
            run.ticks
        );
        eprintln!("  messages: {:?}", run.messages);
        eprintln!("  menu frame: {:?}", run.menu_frame);
        match host.skipped.first() {
            Some(first) => eprintln!("  first skipped: {}", host.describe(first)),
            None => eprintln!("  nothing skipped"),
        }
        let mut by_opcode = std::collections::BTreeMap::new();
        for command in &host.skipped {
            *by_opcode.entry(command.opcode).or_insert(0) += 1;
        }
        eprintln!("  places skipped, by opcode: {by_opcode:?}");
        if !run.completed {
            eprintln!("  stopped in: {:?}", call_stack(&host));
        }
        assert!(entered, "the challenge reaches the Base System's battle");
        // It must not hang silently: it ends, or names what it skipped.
        assert!(
            run.completed || !host.skipped.is_empty(),
            "still running with nothing reported: {:?}",
            call_stack(&host)
        );
    }

    #[test]
    fn sample_game_menu_talk_calls_its_common_event() {
        // The Base System menu's first item, "Talk", is special menu A: CE
        // 127 "X[Map]Start Menu" line 135 adds 500000 to C[24] (the common
        // event ID the system settings give) and line 136 calls `[C24, 0]`
        let Some(mut host) = sample_host() else {
            return;
        };
        for _ in 0..10 {
            host.step();
        }
        let press = |host: &mut EngineHost, input: InputSnapshot| {
            host.input = input;
            host.step();
            host.step();
            host.input = InputSnapshot::default();
            for _ in 0..40 {
                host.step();
            }
        };
        press(
            &mut host,
            InputSnapshot {
                cancel: true,
                ..InputSnapshot::default()
            },
        );
        press(
            &mut host,
            InputSnapshot {
                action: true,
                ..InputSnapshot::default()
            },
        );
        assert!(
            in_common_event(&host, "Talk Command"),
            "in {:?}",
            call_stack(&host)
        );
        assert!(
            !host.skipped.iter().any(|c| c.opcode == 210),
            "skipped: {:?}",
            host.skipped
                .iter()
                .map(|c| host.describe(c))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn sample_game_shop_lists_every_item() {
        // SampleMapB's "Shop" (event 3 at (19, 13)) adds five items; CE 86
        // "Update Shop Internal Data" converts them in a loop (lines 18..76)
        // that jumps out to a label (72 -> 179) and back in (299 -> 73)
        // for each row.
        let Some(mut host) = sample_boot_host() else {
            return;
        };
        host.transfer(2, 19, 14).unwrap();
        for _ in 0..30 {
            host.step();
        }
        let press = |host: &mut EngineHost| {
            host.input = InputSnapshot {
                action: true,
                ..InputSnapshot::default()
            };
            host.step();
            host.input = InputSnapshot::default();
        };
        host.player.facing = Direction::Up;
        press(&mut host);
        for _ in 0..20 {
            host.step();
        }
        assert!(
            host.events
                .message()
                .is_some_and(|m| m.starts_with("Welcome!"))
        );
        press(&mut host);
        for _ in 0..60 {
            host.step();
        }
        let items: Vec<String> = (15_009..=15_013)
            .filter_map(|id| match &host.events.world.pictures.get(id)?.source {
                wolf_core::picture::PictureSource::Text(text) => {
                    text.plain().lines().next().map(str::to_owned)
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            items,
            [
                "Medicine Bottle",
                "Mini Blade",
                "Machine Gun",
                "Item Bag",
                "Machine Gun Bullets"
            ]
        );
    }

    #[test]
    fn sample_game_left_ctrl_turns_save_into_load() {
        // CE 131 "Execute Save Menu" line 31 polls Left Ctrl alone
        // (`123 [C4, 0x1100, 129]`): held while Save is picked from
        // the menu, it opens the Load screen instead (line 35).
        let Some(mut host) = sample_host() else {
            return;
        };
        for _ in 0..10 {
            host.step();
        }
        let mut ctrl = InputSnapshot::default();
        ctrl.keys.set(0x1D, true);
        let press = |host: &mut EngineHost, input: InputSnapshot| {
            host.input = input;
            host.step();
            host.step();
            host.input = ctrl;
            for _ in 0..20 {
                host.step();
            }
        };
        let cancel = InputSnapshot {
            cancel: true,
            ..ctrl
        };
        let down = InputSnapshot { down: true, ..ctrl };
        let confirm = InputSnapshot {
            action: true,
            ..ctrl
        };
        press(&mut host, cancel);
        for _ in 0..5 {
            press(&mut host, down);
        }
        press(&mut host, confirm);
        let texts: Vec<String> = host
            .events
            .world
            .pictures
            .iter()
            .filter_map(|(_, picture)| match &picture.source {
                wolf_core::picture::PictureSource::Text(text) => Some(text.plain()),
                _ => None,
            })
            .collect();
        assert!(
            texts.iter().any(|t| t.contains("Opens the Load screen")),
            "{texts:?}"
        );
        assert!(
            !host.skipped.iter().any(|c| c.opcode == 123),
            "skipped: {:?}",
            host.skipped
                .iter()
                .map(|c| host.describe(c))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn sample_game_professor_message_controls() {
        // SampleMapA "Professor" (event 7) lines 53, 55 and 56: `\!` stops
        // the message until confirm; line 55's `\.`s wait and its `\^`
        // closes it without a key, on to line 56.
        let Some(mut host) = sample_host() else {
            return;
        };
        for _ in 0..10 {
            host.step();
        }
        let professor = host.map.events.iter().find(|e| e.id == 7).unwrap();
        let lines: Vec<EventCommand> = [53, 55, 56]
            .iter()
            .map(|&i| professor.pages[0].commands[i].clone())
            .collect();
        let scope = wolf_core::EventScope {
            map_id: host.events.map_id,
            event_id: 999,
        };
        host.events.interpreter.start(scope, &lines);
        host.step();
        let shown = |host: &EngineHost| {
            let message = host.events.shown_message().unwrap();
            (message.reveal().chars, message.shows_continue_icon())
        };
        // Line 53 types 16.7 characters a frame (system variable 9 is 500)
        // up to its `\!`, 62 characters in, where the icon shows.
        assert!(host.events.message().unwrap().ends_with("Like this."));
        assert_eq!(shown(&host), (0, false), "opened: nothing yet");
        host.step();
        assert_eq!(shown(&host), (16, false));
        for _ in 0..30 {
            host.step();
        }
        assert_eq!(shown(&host), (62, true), "stopped at \\!");
        press_action(&mut host);
        assert_eq!(shown(&host), (72, true), "all shown");
        press_action(&mut host);
        assert_eq!(host.events.message(), Some("Professor Rocks!"));
        let mut steps = 0;
        while host.events.message() == Some("Professor Rocks!") {
            host.step();
            steps += 1;
            assert!(steps < 200, "closes by itself");
        }
        // Five `\\.` holds of 16 frames, the typing, then `\\^`.
        assert_eq!(steps, 83);
        // The event goes on with line 56 on the next tick.
        host.step();
        assert!(
            host.events
                .message()
                .is_some_and(|m| m.starts_with("Well, you get the idea."))
        );
    }

    #[test]
    fn sample_game_taiga_switches_pixel_movement_on() {
        // SampleMapA event 19 "Taiga" (11, 20): the first choice turns CE 39
        // "■Switch Pixel Movement" on. Its parallel loop disables the
        // direction keys for movement (126 `[496]`) and moves the hero by
        // pixels itself (290 type 7), accelerating toward the held
        // key.
        let Some(mut host) = sample_host() else {
            return;
        };
        for _ in 0..10 {
            host.step();
        }
        host.player.warp(11, 21);
        host.player.facing = Direction::Up;
        press_action(&mut host);
        assert!(host.events.is_busy(), "Taiga talks");
        // Confirm every other tick while a window is open picks the first
        // choice and closes the messages; stop once the conversation ends.
        let mut messages = Vec::new();
        for tick in 0..600 {
            let window =
                host.events.message().is_some() || host.events.interpreter.choices().is_some();
            host.input = InputSnapshot {
                action: window && tick % 2 == 0,
                ..InputSnapshot::default()
            };
            host.step();
            if let Some(text) = host.events.message()
                && messages.last() != Some(&text.to_owned())
            {
                messages.push(text.to_owned());
            }
            if !host.events.is_busy() {
                break;
            }
        }
        host.input = InputSnapshot::default();
        assert!(
            messages.iter().any(|line| line.contains("move by pixels")),
            "{messages:?}"
        );
        for _ in 0..5 {
            host.step();
        }
        assert_eq!(
            host.events.world.common_selves.int(39, 99),
            1,
            "CE 39 is on"
        );
        assert!(!host.events.world.key_permissions.movement.right);
        let start = host.player.render_position(16.0);
        host.input = InputSnapshot {
            right: true,
            ..InputSnapshot::default()
        };
        for _ in 0..30 {
            host.step();
        }
        let moved = host.player.render_position(16.0);
        assert!(moved.0 > start.0, "from {start:?} to {moved:?}");
        assert_eq!(moved.1, start.1);
        assert!(!host.player.is_moving, "no tile steps");
        assert!(
            host.skipped.iter().all(|c| ![126, 290].contains(&c.opcode)),
            "skipped: {:?}",
            host.skipped
                .iter()
                .map(|c| host.describe(c))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn sample_game_half_tile_movement_is_the_desktop_default() {
        // The Sample Game's Game.dat settings byte 8 is 0, "0.5
        // Tile". The host starts in the game's unit, and the desktop's boot
        // path (`configure_step_unit`, as `main` calls it) keeps it.
        let Some(mut host) = sample_host() else {
            return;
        };
        assert_eq!(host.events.step_unit, StepUnit::Half);
        assert!(configure_step_unit(&mut host, false));
        assert_eq!(host.events.step_unit, StepUnit::Half);
        settle_boot(&mut host);
        host.transfer(1, 15, 21).unwrap();
        walk(&mut host, Direction::Left, DEFAULT_WALK_TICKS + 1);
        assert_eq!(
            host.player.position(),
            wolf_core::HalfPoint { x: 29, y: 42 },
            "half a tile left"
        );
        // The Innkeeper (30, 17) behind the counter (29..=31, 18), from
        // (30, 19) facing up.
        host.transfer(1, 30, 19).unwrap();
        host.player.facing = Direction::Up;
        press_action(&mut host);
        assert!(host.events.is_busy(), "the Innkeeper's event starts");
    }

    #[test]
    fn whole_tile_override_keeps_the_whole_tile_step() {
        let Some(mut host) = sample_host() else {
            return;
        };
        assert_eq!(host.events.step_unit, StepUnit::Half);
        assert!(!configure_step_unit(&mut host, true));
        assert_eq!(host.events.step_unit, StepUnit::Whole);
    }

    #[test]
    fn a_settings_byte_8_of_1_game_keeps_the_whole_tile_step() {
        // The v2 game's Game.dat settings byte 8 is 1: the default boot path
        // must leave its whole-tile steps alone.
        let Some(mut host) = v200_title() else {
            return;
        };
        assert_eq!(host.events.step_unit, StepUnit::Whole);
        assert!(!configure_step_unit(&mut host, false));
        assert_eq!(host.events.step_unit, StepUnit::Whole);
    }

    #[test]
    fn sample_game_dungeon_chest_battle_runs_with_half_tiles() {
        let Some(mut host) = sample_host() else {
            return;
        };
        host.use_game_step_unit();
        settle_boot(&mut host);
        host.transfer(3, 7, 6).unwrap();
        host.player.facing = Direction::Up;
        press_action(&mut host);
        assert!(host.events.is_busy(), "the chest's event starts");
        let run = drive(&mut host, 40_000);
        eprintln!(
            "half-tile Dungeon chest run: completed {} after {} ticks, skipped {}",
            run.completed,
            run.ticks,
            host.skipped.len()
        );
        assert!(run.completed, "the battle ends");
        assert!(host.skipped.is_empty());
    }

    /// Steps walked back and forth on `SampleMapB`'s encounter zone, with
    /// the random numbers seeded with `seed`, before a battle starts.
    fn steps_to_encounter(seed: u64) -> Option<u32> {
        let mut host = sample_host()?;
        host.events
            .world
            .set_random(wolf_core::SeededRandom::new(seed));
        // "Enemy Encounter" at (7, 11): player touch over x 3..=11, y 8..=14,
        // calling CE 37 "Random Encounter" with 20 steps. Each step adds
        // 100000 / 20 to Base System variable 65; at 100000 a battle starts
        // with a randomly picked enemy group, and the next count starts
        // within ±20,000 (both rolled with the seed).
        host.transfer(2, 6, 11).unwrap();
        for step in 1..=60 {
            let direction = if step % 2 == 0 {
                Direction::Left
            } else {
                Direction::Right
            };
            walk(&mut host, direction, DEFAULT_WALK_TICKS + 1);
            for _ in 0..4 {
                host.step();
                if in_common_event(&host, "X◆Battle Process") {
                    return Some(step);
                }
            }
        }
        panic!("no battle after 60 steps (seed {seed})");
    }

    #[test]
    fn sample_game_encounter_zone_rolls_a_battle() {
        let Some(steps) = steps_to_encounter(2024) else {
            return;
        };
        assert!((1..=30).contains(&steps), "battle after {steps} steps");
        assert_eq!(
            steps_to_encounter(2024),
            Some(steps),
            "same seed, same roll"
        );
    }

    #[test]
    fn synthetic_games_are_silent() {
        let mut host = synthetic_host();
        assert_eq!(host.mixer.bgm(), None);
        let audio = wolf_core::RecordingAudio::new();
        host.set_audio(Box::new(audio.clone()));
        host.step();
        assert_eq!(audio.log(), wolf_core::audio::AudioLog::default());
    }

    #[test]
    fn transfers_keep_music_shared_between_maps() {
        let Some(mut host) = sample_host() else {
            return;
        };
        let audio = wolf_core::RecordingAudio::new();
        host.set_audio(Box::new(audio.clone()));
        // SampleMapA and SampleMapB share "Town05": no restart.
        host.transfer(2, 12, 24).unwrap();
        host.transfer(1, 15, 1).unwrap();
        assert_eq!(audio.log().bgm_history.len(), 1);
        host.transfer(3, 7, 27).unwrap();
        assert_eq!(audio.log().bgm_history.len(), 2);
    }

    /// Talks to `SampleMapA` event 14 "Effect Lady" at (19, 23) and picks
    /// choice `choice` (0-based: Flash, Shake, Zoom in, Unzoom, Shake the
    /// screen); returns on the tick the pick reaches the event.
    fn pick_effect(host: &mut EngineHost, choice: usize) {
        host.player.warp(19, 24);
        host.player.facing = Direction::Up;
        press_action(host);
        for _ in 0..10 {
            if host.events.interpreter.choices().is_some() {
                break;
            }
            press_action(host);
        }
        assert!(host.events.interpreter.choices().is_some(), "the choices");
        // The window reads no keys while its message types.
        type_out(host);
        for _ in 0..choice {
            host.input = InputSnapshot {
                down: true,
                ..InputSnapshot::default()
            };
            host.step();
            host.input = InputSnapshot::default();
            host.step();
        }
        host.input = InputSnapshot {
            action: true,
            ..InputSnapshot::default()
        };
        host.step();
        host.input = InputSnapshot::default();
    }

    #[test]
    fn sample_game_effect_lady_flashes_and_shakes() {
        // SampleMapA event 14 "Effect Lady": choice 1 waits 5 frames and
        // runs `290 [1, 40, -1, 0, 100, 100, 100]` (line 4), choice 2
        // `290 [17, 1, -1, 0, 2, 0, 100]` (line 7), choice 5 `280 [68, 30]`
        // (line 16), a vertical screen shake.
        let Some(mut host) = sample_host() else {
            return;
        };
        let lady = event_index(&host, 14);
        let effects = |host: &EngineHost| host.events.actors[lady].effects;

        pick_effect(&mut host, 0);
        let mut tints = Vec::new();
        for _ in 0..80 {
            host.step();
            if let Some(tint) = effects(&host).flash_tint() {
                if tints.is_empty() {
                    host.render();
                }
                tints.push(tint[0]);
            }
        }
        assert_eq!(tints.len(), 40, "flash: {tints:?}");
        assert_eq!((tints[0], tints[1], tints[39]), (254, 247, 5));

        pick_effect(&mut host, 1);
        let mut offsets = Vec::new();
        for _ in 0..260 {
            host.step();
            offsets.push(effects(&host).offset());
        }
        let shaken: Vec<_> = offsets.iter().filter(|&&o| o != (0, 0)).collect();
        assert_eq!(shaken.len(), 100, "one frame at the top of each swing");
        assert!(shaken.iter().all(|&&(x, y)| x.abs() == 2 && y == 0));
        assert!(effects(&host).is_idle());

        pick_effect(&mut host, 4);
        let tile = i32::try_from(host.tile_size).unwrap();
        let mut screen = Vec::new();
        for _ in 0..60 {
            host.step();
            let offset = host.events.world.screen_shake.offset(tile);
            if offset != (0, 0) && screen.is_empty() {
                host.render();
            }
            screen.push(offset);
        }
        assert!(screen.iter().all(|&(x, _)| x == 0), "vertical only");
        let peak = screen.iter().map(|&(_, y)| y.abs()).max().unwrap();
        assert_eq!(peak, 2 * tile * 1638 / 2048, "{screen:?}");
        assert!(host.events.world.screen_shake.is_still());
        assert!(
            host.skipped.is_empty(),
            "skipped: {:?}",
            host.skipped
                .iter()
                .map(|c| host.describe(c))
                .collect::<Vec<_>>()
        );
    }

    /// What a speech request asked: text, voice, speed, `/ABS`.
    type Spoken = (String, Option<String>, Option<i32>, bool);

    /// A game folder that speaks into a log and keeps no files.
    #[derive(Default)]
    struct SpeechLog(std::cell::RefCell<Vec<Spoken>>);

    impl SaveFiles for SpeechLog {
        fn read(&self, _: &str) -> Option<Vec<u8>> {
            None
        }

        fn write(&self, _: &str, _: &[u8]) -> bool {
            false
        }
    }

    impl StringHost for SpeechLog {
        fn speak(&self, request: &wolf_core::SpeechRequest<'_>) -> bool {
            self.0.borrow_mut().push((
                request.text.to_owned(),
                request.voice.map(str::to_owned),
                request.speed,
                request.absolute,
            ));
            true
        }
    }

    /// Talks to the Voice Synth Witch (`SampleMapA` event 23, (23, 25)) and
    /// takes choice `choice`; returns the messages shown after it.
    fn hear_the_witch(host: &mut EngineHost, choice: usize) -> Vec<String> {
        host.player.warp(23, 26);
        host.player.facing = Direction::Up;
        for _ in 0..10 {
            if host.events.interpreter.choices().is_some() {
                break;
            }
            press_action(host);
        }
        let prompt = host.events.interpreter.choices().expect("the choices");
        assert_eq!(
            prompt.options,
            [
                "Listen to the Japanese voice",
                "Listen to the English voice"
            ]
        );
        let options = prompt.options.len();
        type_out(host);
        for _ in 0..options {
            if host.events.interpreter.choices().map(|p| p.cursor) == Some(choice) {
                break;
            }
            host.input = InputSnapshot {
                down: true,
                ..InputSnapshot::default()
            };
            host.step();
            host.input = InputSnapshot::default();
            host.step();
        }
        let mut shown = Vec::new();
        for _ in 0..20 {
            press_action(host);
            if let Some(text) = host.events.message()
                && shown.last().map(String::as_str) != Some(text)
            {
                shown.push(text.to_owned());
            }
            if !host.events.is_busy() {
                return shown;
            }
        }
        panic!("the witch did not finish: {shown:?}");
    }

    #[test]
    fn sample_game_voice_synth_witch_speaks_both_voices() {
        // SampleMapA event 23: `122 [S0, 0x40200]` with `<<MS_VOICE_PLAY
        // /SPEED=1/VOL=100/VOICE=...>>` in each branch (line 5 Japanese,
        // line 10 English), then two messages.
        let Some(mut host) = sample_host() else {
            return;
        };
        let voice = Rc::new(SpeechLog::default());
        host.set_game_folder(voice.clone());
        let japanese = hear_the_witch(&mut host, 0);
        assert!(
            japanese[0].starts_with("こんにちは！ (Hello!)"),
            "{japanese:?}"
        );
        let english = hear_the_witch(&mut host, 1);
        assert!(english[0].starts_with("Hi there!"), "{english:?}");
        assert_eq!(
            *voice.0.borrow(),
            [
                (
                    "こんにちは！\u{3000}日本語でしゃべりまーす".to_owned(),
                    Some("Microsoft Haruka Desktop - Japanese".to_owned()),
                    Some(1),
                    false,
                ),
                (
                    "Hi there! I'm a witch who speaks English!".to_owned(),
                    Some("Microsoft Zira Desktop - English (United States)".to_owned()),
                    Some(1),
                    false,
                ),
            ]
        );
        // Spoken: S0 holds the answer "1".
        assert_eq!(host.events.world.variables.string(0), "1");
        assert!(
            host.skipped.is_empty(),
            "skipped: {:?}",
            host.skipped
                .iter()
                .map(|c| host.describe(c))
                .collect::<Vec<_>>()
        );
    }

    /// The static `Command 101` messages of the Sample Game's maps and
    /// common events with their places; the ones with variable codes are
    /// left out.
    fn static_dialogues(dir: &std::path::Path) -> Vec<(String, String)> {
        use wolf_parsers::{WolfCommonEventData, WolfMap};
        let dynamic = [
            "\\v[", "\\s[", "\\cself[", "\\cdb[", "\\udb[", "\\sdb[", "\\sys[", "\\self[",
        ];
        let mut found = Vec::new();
        let mut keep = |place: String, command: &EventCommand| {
            let raw = command.str_args.first().map_or("", |s| s.as_str());
            if command.command_type == 101 && !dynamic.iter().any(|code| raw.contains(code)) {
                found.push((place, raw.to_owned()));
            }
        };
        let mut maps: Vec<_> = std::fs::read_dir(dir.join("MapData"))
            .unwrap()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| {
                path.extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("mps"))
            })
            .collect();
        maps.sort();
        for path in maps {
            let map = WolfMap::from_bytes(&std::fs::read(&path).unwrap()).unwrap();
            let file = path.file_name().unwrap().to_string_lossy().into_owned();
            for event in &map.events {
                for (p, page) in event.pages.iter().enumerate() {
                    for (c, command) in page.commands.iter().enumerate() {
                        keep(
                            format!("{file} event {} page {p} command {c}", event.id),
                            command,
                        );
                    }
                }
            }
        }
        let common = std::fs::read(dir.join("BasicData/CommonEvent.dat")).unwrap();
        for event in WolfCommonEventData::from_bytes(&common).unwrap().events {
            for (c, command) in event.commands.iter().enumerate() {
                keep(format!("CE {} command {c}", event.id), command);
            }
        }
        found
    }

    /// Where the Sample Game's dialogue text starts (system variables 1 and
    /// 2, 20 and 172 on the 320 x 240 screen).
    const SAMPLE_MESSAGE_ORIGIN: wolf_render::MessageOrigin =
        wolf_render::MessageOrigin { x: 20, y: 172 };

    /// The first and last column of the dialogue's text (`x` in 24..616)
    /// whose pixels in rows `top..bottom` are bright text, not window.
    fn text_ink(frame: &wolf_render::FrameBuffer, top: u32, bottom: u32) -> Option<(u32, u32)> {
        let bright = |x: u32| {
            (top..bottom).any(|y| {
                frame
                    .get_pixel(x, y)
                    .is_some_and(|c| u32::from(c.r) + u32::from(c.g) + u32::from(c.b) > 3 * 200)
            })
        };
        let columns: Vec<u32> = (24..616).filter(|&x| bright(x)).collect();
        Some((*columns.first()?, *columns.last()?))
    }

    /// The one message whose lines Windows' font linking widens past the 584-pixel
    /// window: the editor's error text of common event 143 command 216, which play
    /// never shows. GDI draws the Japanese face linked to Segoe UI 4.3% larger
    /// (measured at the 16 px size), so its two lines, 570 and 573 px wide before,
    /// are 586 and 596 px now. That scale is not measured at this 24 px size; the
    /// lines must still stay within 12 px of the window.
    fn overflows_by_the_font_link_scale_only(
        fonts: &wolf_render::FontEngine,
        place: &str,
        plain: &str,
    ) -> bool {
        place == "CE 143 command 216"
            && plain
                .split('\n')
                .all(|l| fonts.text_width(0, l, 24) <= 584 + 12)
    }

    #[test]
    fn sample_game_static_dialogues_do_not_wrap_past_author_newlines() {
        // Every fixed message of the game fits the 584-pixel text
        // width without wrapping past its own line breaks, in glyphs the
        // host fonts cover, and the Voice Synth Witch's longest line ends
        // just short of the dialogue's right border.
        let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../.targets/wolf_game/Data");
        if !dir.is_dir() {
            eprintln!("skipped: {} not found", dir.display());
            return;
        }
        let mut host = desktop_host(load_from(Some(&dir)), Some(&dir));
        load_fonts(&mut host, Some(&dir));
        host.use_high_res_ui();
        let segoe = host.fonts.borrow().font_name(0) == Some("Segoe UI");
        let messages = static_dialogues(&dir);
        assert!(messages.len() > 150, "{} messages", messages.len());
        {
            let mut fonts = host.fonts.borrow_mut();
            fonts.set_base_size(12);
            let mut wrapped = Vec::new();
            let mut uncovered = Vec::new();
            for (place, raw) in &messages {
                let text = wolf_core::text_codes::expand(raw, |_, _| None);
                let layout = wolf_render::DialogLayout::anchored(
                    &fonts,
                    (640, 480),
                    &text,
                    |_| None,
                    (2, SAMPLE_MESSAGE_ORIGIN),
                )
                .unwrap_or_else(|| panic!("{place} does not fit the screen"));
                if layout.lines.len() > raw.split('\n').count()
                    && !overflows_by_the_font_link_scale_only(&fonts, place, &text.plain())
                {
                    wrapped.push(format!("{place}: {:?}", layout.lines));
                }
                if segoe {
                    uncovered.extend(fonts.uncovered_chars(&text.plain()));
                }
            }
            assert!(wrapped.is_empty(), "wrapped past a newline: {wrapped:#?}");
            assert!(uncovered.is_empty(), "no glyph for {uncovered:?}");
        }

        // The Voice Synth Witch (SampleMapA event 23, command 12 is the
        // English branch's second message).
        host.transfer(1, 15, 21).unwrap();
        settle_boot(&mut host);
        host.player.warp(23, 26);
        host.player.facing = Direction::Up;
        for _ in 0..10 {
            if host.events.interpreter.choices().is_some() {
                break;
            }
            press_action(&mut host);
        }
        type_out(&mut host);
        host.input = InputSnapshot {
            down: true,
            ..InputSnapshot::default()
        };
        host.step();
        host.input = InputSnapshot::default();
        host.step();
        let mut shown = None;
        for _ in 0..20 {
            press_action(&mut host);
            if host
                .events
                .message()
                .is_some_and(|m| m.contains("make any sound"))
            {
                shown = Some(());
                break;
            }
        }
        assert!(shown.is_some(), "the witch's second message");
        type_out(&mut host);
        host.render();
        let message = host.events.shown_message().unwrap().lines.clone();
        let fonts = host.fonts.borrow();
        let layout = wolf_render::DialogLayout::anchored(
            &fonts,
            (640, 480),
            &message,
            |_| None,
            (2, SAMPLE_MESSAGE_ORIGIN),
        )
        .unwrap();
        assert_eq!(layout.lines.len(), 3, "{:?}", layout.lines);
        let line = "make any sound. I'm sorry if you didn't hear anything.";
        assert_eq!(layout.lines[2], line);
        let width = fonts.text_width(0, line, 24);
        assert!(width <= 584, "{width}px");
        let system = wolf_host::FontLibrary::system();
        let semibold = match (
            system.find("Segoe UI"),
            system.find_with_weight("Segoe UI", wolf_host::fonts::DEFAULT_UI_FONT_WEIGHT),
        ) {
            (Some(regular), Some(semibold)) => regular.bytes != semibold.bytes,
            _ => false,
        };
        if semibold {
            assert_eq!(width, 574);
            let rows = layout.text.glyphs.iter().map(|g| g.y).max().unwrap();
            let top = u32::try_from(i64::from(layout.y) + 12 + 1 + i64::from(rows)).unwrap();
            let (first, last) =
                text_ink(host.presentation(), top, top + 24).expect("line 3 has visible ink");
            assert!((40..=44).contains(&first), "ink starts at {first}");
            assert!((610..=615).contains(&last), "ink ends at {last}");
        }
        assert!(host.missing_pictures().is_empty());
        assert!(host.missing_images().is_empty());
    }

    #[test]
    fn sample_game_allies_hp_recovers_to_full_at_boot() {
        let Some(mut host) = sample_host() else {
            return;
        };
        let hp_addr = wolf_core::database::DbAddress {
            type_name: Some("Allies"),
            type_index: 0,
            data_name: None,
            data_index: 12,
            field_name: Some("HP"),
            field_index: 6,
        };
        // In CDataBase.dat, Wolfarl (row 12) is stored with HP = 0, Max HP = 50.
        // CE 48 "Base System Auto-Init" runs on boot, queries Data Count (data_index -1)
        // of Allies DB, and recovers HP/SP to full for all characters.
        assert_eq!(
            host.events
                .world
                .databases
                .get(wolf_core::DbKind::Variable, &hp_addr),
            Some(wolf_core::DbCell::Int(0))
        );
        for _ in 0..10 {
            host.step();
        }
        // Recovered to 60 (50 base + 10 equipment bonus) by tick 6.
        assert_eq!(
            host.events
                .world
                .databases
                .get(wolf_core::DbKind::Variable, &hp_addr),
            Some(wolf_core::DbCell::Int(60))
        );
    }

    #[test]
    fn font_files_come_from_the_game_folder_by_extension() {
        let dir = std::env::temp_dir().join(format!("easywolf-fonts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Sub")).unwrap();
        for (name, bytes) in [
            ("B.TTF", &b"b"[..]),
            ("a.otf", b"a"),
            ("c.ttc", b"c"),
            ("d.fnt", b"d"),
            ("notes.txt", b"n"),
            ("Sub/e.ttf", b"e"),
        ] {
            std::fs::write(dir.join(name), bytes).unwrap();
        }
        assert_eq!(
            font_files_in(&dir),
            [b"b".to_vec(), b"a".to_vec(), b"c".to_vec()]
        );
        assert!(font_files_in(&dir.join("missing")).is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The v2 game (`.targets/v200`, WOLF v2.08, not checked in) booted
    /// headless to its title screen; `None` without the game.
    fn v200_title() -> Option<EngineHost> {
        let dir =
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.targets/v200/Data");
        if !dir.is_dir() {
            eprintln!("skipped: {} not found", dir.display());
            return None;
        }
        let loaded = load_from(Some(&dir));
        // Game.dat's tile size of 32 gives the 640 x 480 screen, and no
        // asset is a stand-in.
        assert_eq!(
            (loaded.resolution_width, loaded.resolution_height),
            (640, 480)
        );
        assert_eq!(loaded.tile_size, 32);
        assert_eq!(loaded.synthetic, Vec::<&str>::new());
        assert!(!loaded.title.is_empty());
        let mut host = desktop_host(loaded, Some(&dir));
        for _ in 0..600 {
            host.step();
            if host.events.interpreter.choices().is_some() {
                return Some(host);
            }
        }
        panic!("the title screen offers no choices");
    }

    #[test]
    fn v200_boots_to_its_title_screen() {
        let Some(host) = v200_title() else {
            return;
        };
        let pictures: Vec<_> = host
            .events
            .world
            .pictures
            .iter()
            .filter_map(|(_, picture)| picture.source.file())
            .collect();
        assert_eq!(pictures, ["SystemFile/タイトル1.png"]);
        let choices = host.events.interpreter.choices().unwrap();
        assert_eq!(choices.options, ["NEW GAME", "CONTINUE", "GALLERY"]);
        assert_eq!(host.events.map_id, 0);
        assert_eq!(host.skipped, []);
    }

    /// The UTF-8 3.x game (`.targets/v300_utf8`, UTF-8 3.x format, not checked in)
    /// booted headless: Map 0 loads, 60 ticks run, and its title screen has
    /// put pictures up. Skipped when absent.
    #[test]
    fn v300_utf8_boots_to_its_title_screen() {
        let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../.targets/v300_utf8/Data");
        if !dir.is_dir() {
            eprintln!("skipped: {} not found", dir.display());
            return;
        }
        let mut host = desktop_host(load_from(Some(&dir)), Some(&dir));
        for _ in 0..60 {
            host.step();
        }
        assert_eq!(host.tick_count, 60);
        assert_eq!(host.events.map_id, 0);
        assert!(
            host.events.world.pictures.iter().count() > 0,
            "the title screen shows no pictures"
        );
    }

    /// Picks the title's NEW GAME, then the prologue choice at `row`, and
    /// presses confirm every 20 ticks (the prologue waits for it) until
    /// the hero stands on another map. Returns the host and the ticks run.
    fn v200_new_game(row: usize) -> Option<(EngineHost, u32)> {
        let mut host = v200_title()?;
        // CE 37 sets system variable 7, so the title cursor opens on
        // CONTINUE; one Up reaches NEW GAME.
        assert_eq!(host.events.interpreter.choices().map(|c| c.cursor), Some(1));
        press_up(&mut host);
        assert_eq!(host.events.interpreter.choices().map(|c| c.cursor), Some(0));
        press_action(&mut host);
        for _ in 0..600 {
            if host
                .events
                .interpreter
                .choices()
                .is_some_and(|c| c.options.len() == 2)
            {
                break;
            }
            host.step();
        }
        for _ in 0..row {
            host.input = InputSnapshot {
                down: true,
                ..InputSnapshot::default()
            };
            host.step();
            host.input = InputSnapshot::default();
            host.step();
        }
        let options = host.events.interpreter.choices().unwrap().options.clone();
        assert_eq!(options, ["View the prologue", "Skip prologue"]);
        press_action(&mut host);
        for tick in 0..5000 {
            if host.events.message().is_some() {
                type_out(&mut host);
                press_action(&mut host);
            } else if tick % 20 == 0 {
                press_action(&mut host);
            } else {
                host.step();
            }
            if host.events.map_id != 0 {
                return Some((host, tick));
            }
        }
        panic!("the new game never left the title map");
    }

    #[test]
    fn v200_new_game_plays_the_prologue_into_the_game() {
        let Some((mut host, _)) = v200_new_game(0) else {
            return;
        };
        // The cutscene on map 1 walks the hero through blocked
        // tiles (route command 38), speaks, and hands the hero over.
        let mut ticks = 0;
        while host.events.is_busy() && ticks < 30000 {
            if host.events.message().is_some() {
                type_out(&mut host);
            }
            if ticks % 20 == 0 {
                press_action(&mut host);
            } else {
                host.step();
            }
            ticks += 1;
        }
        assert!(!host.events.is_busy(), "{:?}", host.events.message());
        // Both ways in end in the house on map 3, the hero free.
        assert_eq!(host.events.map_id, 3);
        assert_eq!(host.skipped, []);
    }

    #[test]
    fn v200_skipping_the_prologue_enters_the_house() {
        let Some((mut host, _)) = v200_new_game(1) else {
            return;
        };
        for _ in 0..300 {
            host.step();
        }
        assert_eq!(host.events.map_id, 3);
        assert_eq!((host.player.tile_x, host.player.tile_y), (9, 9));
        assert!(!host.events.is_busy());
        // Command 270 swapped the hero's sheet (`[2, 1]`).
        assert!(host.events.world.party.leader().starts_with("CharaChip/"));
        assert_eq!(host.skipped, []);
    }
}
