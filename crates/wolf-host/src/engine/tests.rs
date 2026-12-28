use super::*;
use crate::files::MemoryFiles;
use pretty_assertions::assert_eq;
use wolf_parsers::{EventCommand, WolfString};

/// A 1 x 1 opaque red PNG.
const RED_PNG: [u8; 70] = [
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4,
    0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0xf8, 0xcf, 0xc0, 0xf0,
    0x1f, 0x00, 0x05, 0x00, 0x01, 0xff, 0x89, 0x99, 0x3d, 0x1d, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45,
    0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
];

fn panorama(file: &str, speed_x: i32, speed_y: i32, scroll_flag: i32) -> MapPanoramaSpec {
    MapPanoramaSpec {
        file: file.to_owned(),
        speed_x,
        speed_y,
        scroll_flag,
    }
}

/// A synthetic game whose `Data` folder holds `Fog/sky.png`.
fn host_with_fog() -> EngineHost {
    let mut files = MemoryFiles::new();
    files.insert("Fog/sky.png", RED_PNG.to_vec());
    let mut game = AssetLoader::load_from(None);
    game.files = Some(Arc::new(files));
    EngineHost::new(game)
}

#[test]
fn the_game_halts_when_it_reads_protected_data_that_is_not_a_font() {
    let mut files = MemoryFiles::new();
    files.insert("Fog/sky.png", RED_PNG.to_vec());
    files.insert("Fog/locked.png", b"WOLFX\x00\x01\x02".to_vec());
    files.insert("Fonts/locked.ttf", b"WOLFX\x00\x01\x02".to_vec());
    let mut game = AssetLoader::load_from(None);
    game.files = Some(Arc::new(files));
    let mut host = EngineHost::new(game);
    let reader = host.files.clone().unwrap();

    // A font that is wrapped does not stop the game: it is decoded only in memory for text.
    assert!(reader.read("Fonts/locked.ttf").is_some());
    assert!(reader.read("Fog/sky.png").is_some());
    host.step();
    assert!(!host.should_exit);
    assert_eq!(host.halted_by, None);

    // Protected data anywhere else is never handed to the engine, and ends the game.
    assert_eq!(reader.read("Fog/locked.png"), None);
    host.step();
    assert!(host.should_exit);
    assert_eq!(host.halted_by, Some(Refusal::Protected));
}

#[test]
fn a_new_panorama_is_loaded_and_restarts_its_scroll() {
    let mut host = host_with_fog();
    host.panorama_accum = (5.0, 5.0);
    host.apply_panorama(Some(Some(panorama("Fog/sky.png", 8, 0, 1))));
    assert_eq!(host.panorama_spec, Some(panorama("Fog/sky.png", 8, 0, 1)));
    assert_eq!(host.panorama_texture.as_ref().map(|t| t.width), Some(1));
    assert_eq!(host.panorama_accum, (0.0, 0.0));
}

#[test]
fn the_same_panorama_keeps_its_scroll() {
    let mut host = host_with_fog();
    host.apply_panorama(Some(Some(panorama("Fog/sky.png", 8, 0, 1))));
    host.panorama_accum = (5.0, 2.0);
    host.apply_panorama(Some(Some(panorama("Fog/sky.png", 8, 0, 1))));
    assert_eq!(host.panorama_accum, (5.0, 2.0));
}

#[test]
fn a_disabled_panorama_is_cleared() {
    let mut host = host_with_fog();
    host.apply_panorama(Some(Some(panorama("Fog/sky.png", 0, 0, 1))));
    host.apply_panorama(Some(None));
    assert_eq!(host.panorama_spec, None);
    assert!(host.panorama_texture.is_none());
}

#[test]
fn a_keep_leaves_the_panorama_unchanged() {
    let mut host = host_with_fog();
    host.apply_panorama(Some(Some(panorama("Fog/sky.png", 0, 0, 1))));
    host.apply_panorama(None);
    assert_eq!(host.panorama_spec, Some(panorama("Fog/sky.png", 0, 0, 1)));
    assert!(host.panorama_texture.is_some());
}

#[test]
fn a_panorama_file_that_does_not_load_draws_nothing() {
    let mut host = host_with_fog();
    host.apply_panorama(Some(Some(panorama("Fog/missing.png", 0, 0, 1))));
    assert!(host.panorama_texture.is_none());
}

#[test]
fn the_panorama_scrolls_by_an_eighth_of_its_speed_each_tick() {
    let mut host = host_with_fog();
    host.apply_panorama(Some(Some(panorama("Fog/sky.png", 4, -16, 1))));
    host.step();
    host.step();
    assert_eq!(host.panorama_accum, (1.0, -4.0));
}

#[test]
fn the_panorama_shows_where_the_ground_is_empty() {
    let mut host = host_with_fog();
    host.map.tiles.fill(u32::MAX);
    host.render();
    assert_ne!(host.framebuffer.get_pixel(0, 0), Some(Color::RED));
    host.apply_panorama(Some(Some(panorama("Fog/sky.png", 0, 0, 0))));
    host.render();
    assert_eq!(host.framebuffer.get_pixel(0, 0), Some(Color::RED));
}

/// A `width` x `height` PNG whose top-left pixel is opaque white and
/// the rest transparent.
fn fog_png(width: u32, height: u32) -> Vec<u8> {
    let mut image = image::RgbaImage::new(width, height);
    image.put_pixel(0, 0, image::Rgba([255, 255, 255, 255]));
    let mut bytes = Vec::new();
    image
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .unwrap();
    bytes
}

/// The synthetic host (a 320 x 240 screen) with `Fog/dust.png` of
/// `size` in its files and a fog list in its system database: row 0
/// names `Fog/dust.png` (speeds 20 and -30, link 0), row 1 a file that
/// is not there.
fn host_with_fog_list(size: (u32, u32)) -> EngineHost {
    use wolf_parsers::{
        DbDataEntry, DbFieldSchema, DbType, DbValueIndex, WolfDatabase, WolfString,
    };
    let mut files = MemoryFiles::new();
    files.insert("Fog/dust.png", fog_png(size.0, size.1));
    let mut game = AssetLoader::load_from(None);
    game.files = Some(Arc::new(files));
    let mut host = EngineHost::new(game);
    let field = |name: &str, value_index| DbFieldSchema {
        name: WolfString::new(name),
        field_type: 0,
        unknown1: WolfString::default(),
        string_args: Vec::new(),
        int_args: Vec::new(),
        default_value: 0,
        value_index,
    };
    let row = |file: &str, x, y, link| DbDataEntry {
        name: WolfString::default(),
        int_values: vec![x, y, link],
        string_values: vec![WolfString::new(file)],
    };
    let mut types: Vec<DbType> = (0..=wolf_core::PANORAMA_IMAGE_TYPE)
        .map(|n| DbType {
            name: WolfString::new(format!("Type {n}")),
            description: WolfString::default(),
            fields: Vec::new(),
            data: Vec::new(),
            name_source: 0,
            index_infos: Vec::new(),
        })
        .collect();
    types[wolf_core::PANORAMA_IMAGE_TYPE].fields = vec![
        field("File", DbValueIndex::String(0)),
        field("Speed X", DbValueIndex::Int(0)),
        field("Speed Y", DbValueIndex::Int(1)),
        field("Link", DbValueIndex::Int(2)),
    ];
    types[wolf_core::PANORAMA_IMAGE_TYPE].data = vec![
        row("Fog/dust.png", 20, -30, 0),
        row("Fog/gone.png", 1, 1, 0),
    ];
    host.events.world.databases.system = Some(
        WolfDatabase {
            is_utf8: true,
            types,
        }
        .into(),
    );
    host
}

fn set_fog(host: &mut EngineHost, number: i32) {
    host.events
        .world
        .variables
        .system
        .insert(wolf_core::SYSTEM_FOG_NUMBER, number);
}

#[test]
fn a_game_with_no_fog_number_draws_no_fog() {
    let mut host = host_with_fog_list((320, 240));
    host.step();
    assert!(host.fog_texture.is_none());
    assert!(!host.fog.is_drawn());
    assert!(host.faults().is_empty());
}

#[test]
fn a_fog_number_loads_its_image_and_writes_the_row_speeds() {
    let mut host = host_with_fog_list((320, 240));
    set_fog(&mut host, 0);
    host.step();
    assert_eq!(host.fog_texture.as_ref().map(|t| t.width), Some(320));
    assert!(host.fog.is_drawn());
    let variables = &host.events.world.variables;
    assert_eq!(variables.system_var(wolf_core::SYSTEM_FOG_SPEED_X), 20);
    assert_eq!(variables.system_var(wolf_core::SYSTEM_FOG_SPEED_Y), -30);
}

#[test]
fn the_fog_scrolls_each_tick_by_its_speed_variables() {
    let mut host = host_with_fog_list((320, 240));
    set_fog(&mut host, 0);
    host.step();
    host.step();
    // Two ticks of 20 eighths across: 40. Down, each tick adds 1920 - 30
    // eighths: 3780, and (3780 + 1920) mod 1920 = 1860.
    assert_eq!(host.fog.output(), (40, 1860));
    assert_eq!(host.fog.shift(), (5, 232));
}

#[test]
fn a_fog_image_that_is_not_there_is_reported_and_draws_nothing() {
    let mut host = host_with_fog_list((320, 240));
    set_fog(&mut host, 1);
    host.step();
    assert!(host.fog_texture.is_none());
    assert!(!host.fog.is_drawn());
    assert_eq!(host.faults().len(), 1, "{:?}", host.faults());
    assert_eq!(host.faults()[0].category, FaultCategory::MissingImage);
    // It does not complain every tick.
    host.step();
    assert_eq!(host.faults().len(), 1);
}

#[test]
fn a_fog_number_past_the_list_is_reported_and_draws_nothing() {
    let mut host = host_with_fog_list((320, 240));
    set_fog(&mut host, 7);
    host.step();
    assert!(!host.fog.is_drawn());
    assert_eq!(host.faults().len(), 1, "{:?}", host.faults());
}

#[test]
fn a_fog_image_smaller_than_the_screen_is_still_drawn() {
    let mut host = host_with_fog_list((319, 240));
    set_fog(&mut host, 0);
    host.step();
    assert!(host.fog_texture.is_some());
    assert!(host.fog.is_drawn());
    assert!(host.faults().is_empty(), "{:?}", host.faults());
}

#[test]
fn minus_one_takes_the_fog_away() {
    let mut host = host_with_fog_list((320, 240));
    set_fog(&mut host, 0);
    host.step();
    set_fog(&mut host, -1);
    host.step();
    assert!(host.fog_texture.is_none());
    assert!(!host.fog.is_drawn());
}

#[test]
fn the_fog_is_drawn_over_the_map_with_the_blend_and_opacity_variables() {
    let mut host = host_with_fog_list((320, 240));
    host.map.tiles.fill(u32::MAX);
    set_fog(&mut host, 0);
    // Tick 1 puts the output at (20, 1890) eighths: the image's
    // white corner lands at screen (2, 236).
    host.step();
    host.render();
    assert_eq!(host.fog.shift(), (2, 236));
    assert_eq!(host.framebuffer.get_pixel(2, 236), Some(Color::WHITE));
    // Opacity 0 draws nothing.
    host.events
        .world
        .variables
        .system
        .insert(wolf_core::SYSTEM_FOG_OPACITY, 0);
    host.render();
    assert_ne!(host.framebuffer.get_pixel(2, 236), Some(Color::WHITE));
}

#[test]
fn synthetic_games_run_without_files() {
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    assert_eq!((host.player.tile_x, host.player.tile_y), (10, 7));
    host.input.right = true;
    for _ in 0..wolf_core::DEFAULT_WALK_TICKS {
        host.step();
    }
    host.input.right = false;
    host.step(); // released: the step completes
    assert_eq!(host.player.tile_x, 11);
    host.render();
    assert_eq!(
        (host.framebuffer.width, host.framebuffer.height),
        (320, 240)
    );
    assert_eq!(host.transfer(0, 1, 1), Err(TransferError::NoDataDirectory));
}

#[test]
fn the_hero_and_its_shadow_are_not_drawn_without_a_graphic_or_when_transparent() {
    // `hero.graphic` empty or an opacity of 0 draws nothing.
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    host.render();
    let visible = host.framebuffer.pixels.clone();
    host.events.hero.opacity = 0;
    host.render();
    let transparent = host.framebuffer.pixels.clone();
    assert_ne!(visible, transparent, "the hero was drawn");
    host.events.hero.opacity = u8::MAX;
    host.player_texture = None;
    host.render();
    assert_eq!(host.framebuffer.pixels, transparent);
}

#[test]
fn the_player_texture_follows_the_party_leader() {
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    // An empty leader the party never changed keeps the starting graphic.
    host.load_leader_sprite();
    assert!(host.player_texture.is_some());
    // A leader taken away leaves the hero without one.
    host.leader_sprite = "CharaChip/Hero.png".to_owned();
    host.load_leader_sprite();
    assert!(host.player_texture.is_none());
    assert_eq!(host.leader_sprite, "");
}

#[test]
fn returning_to_the_title_restores_the_boot_graphic_and_drops_the_followers() {
    // F12: the play's leader sheet and followers must not stay on the title.
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    let boot = host.player_texture.clone();
    assert!(boot.is_some());
    let boot_layout = host.leader_layout;
    host.player_texture = Some(Texture::from_rgba(1, 1, vec![Color::RED]).unwrap());
    host.leader_sprite = "CharaChip/Hero.png".to_owned();
    host.leader_layout = SheetLayout::from_path("CharaChip/$Hero.png");
    host.follower_sprites[0] = "CharaChip/Friend.png".to_owned();
    host.follower_textures[0] = host.player_texture.clone();
    host.return_to_title();
    assert_eq!(host.player_texture, boot);
    assert_eq!(host.leader_layout, boot_layout);
    assert_eq!(host.leader_sprite, "");
    assert!(host.follower_textures.iter().all(Option::is_none));
    assert!(host.follower_sprites.iter().all(String::is_empty));
    // The party being the game's again does not blank the hero on the next frame.
    host.load_leader_sprite();
    assert_eq!(host.player_texture, boot);
}

#[test]
fn follower_textures_follow_the_party_slots() {
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    // Unused slots have no sheet.
    host.load_follower_sprites();
    assert!(host.follower_textures.iter().all(Option::is_none));
    // A slot filled with a sprite the host cannot load warns and keeps
    // none, without asking again until the slot changes.
    // (Party position 1 is the leader, 2 the first follower.)
    host.events.world.party.insert(2, "CharaChip/Friend.png");
    host.load_follower_sprites();
    assert_eq!(host.follower_sprites[0], "CharaChip/Friend.png");
    assert!(host.follower_textures[0].is_none());
    // A slot taken away is forgotten.
    host.events.world.party.remove(2);
    host.load_follower_sprites();
    assert_eq!(host.follower_sprites[0], "");
}

#[test]
fn follower_route_44_sheet_is_replaced_by_a_later_party_change_in_host() {
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    host.events.world.party.insert(2, "CharaChip/Friend.png");
    host.load_follower_sprites();
    assert_eq!(host.follower_sprites[0], "CharaChip/Friend.png");
    // Route command 44 on the follower writes its party slot.
    host.events.world.party.set(2, "CharaChip/Blank.png");
    host.load_follower_sprites();
    assert_eq!(host.follower_sprites[0], "CharaChip/Blank.png");
    // A later party command replaces it (as a game does: Blank -> Akari).
    host.events.world.party.set(2, "CharaChip/Akari.png");
    host.load_follower_sprites();
    assert_eq!(host.follower_sprites[0], "CharaChip/Akari.png");
    // And a slot taken away is forgotten.
    host.events.world.party.remove(2);
    host.load_follower_sprites();
    assert_eq!(host.follower_sprites[0], "");
}

#[test]
fn followers_are_drawn_beside_the_hero_while_it_shows() {
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    host.events.world.party.insert(2, "CharaChip/Friend.png");
    // Borrow the hero's sheet for the follower, one tile off the hero.
    host.follower_sprites[0] = "CharaChip/Friend.png".to_owned();
    host.follower_textures[0].clone_from(&host.player_texture);
    let (x, y) = (host.player.tile_x, host.player.tile_y);
    host.player.followers[0].warp(x - 1, y, host.player.facing);
    host.render();
    let with_follower = host.framebuffer.pixels.clone();
    host.follower_textures[0] = None;
    host.render();
    assert_ne!(host.framebuffer.pixels, with_follower, "follower drawn");

    // A transparent hero takes the party with it.
    host.follower_textures[0].clone_from(&host.player_texture);
    host.events.hero.opacity = 0;
    host.render();
    let hidden = host.framebuffer.pixels.clone();
    host.follower_textures[0] = None;
    host.render();
    assert_eq!(host.framebuffer.pixels, hidden);
}

#[test]
fn the_hero_is_drawn_over_a_follower_on_the_same_tile() {
    use wolf_render::{Color, Texture};
    // Two flat sheets, so which one shows is plain in the pixels.
    let flat = |color: Color| {
        let (w, h) = host_sheet_size();
        Texture::from_rgba(w, h, vec![color; (w * h) as usize]).unwrap()
    };
    fn host_sheet_size() -> (u32, u32) {
        (96, 128)
    }
    let (blue, red) = (Color::rgba(0, 0, 255, 255), Color::rgba(255, 0, 0, 255));
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    host.events.world.party.insert(2, "CharaChip/Friend.png");
    host.player_texture = Some(flat(blue));
    host.follower_sprites[0] = "CharaChip/Friend.png".to_owned();
    host.follower_textures[0] = Some(flat(red));
    host.follower_layouts[0] = host.leader_layout;
    // Standing on the hero's tile, which a load or a warp does.
    let (x, y) = (host.player.tile_x, host.player.tile_y);
    host.player.followers[0].warp(x, y, host.player.facing);
    host.render();
    let pixels = &host.framebuffer.pixels;
    assert!(pixels.contains(&blue), "the hero is drawn");
    assert!(!pixels.contains(&red), "the follower is hidden by the hero");
}

#[test]
fn a_follower_is_drawn_over_the_ones_behind_it_in_the_party() {
    use wolf_render::{Color, Texture};
    let flat = |color: Color| Texture::from_rgba(96, 128, vec![color; 96 * 128]).unwrap();
    let (red, green) = (Color::rgba(255, 0, 0, 255), Color::rgba(0, 255, 0, 255));
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    host.events.world.party.insert(2, "CharaChip/A.png");
    host.events.world.party.insert(3, "CharaChip/B.png");
    for (slot, color) in [(0, red), (1, green)] {
        host.follower_sprites[slot] = format!("CharaChip/{slot}.png");
        host.follower_textures[slot] = Some(flat(color));
        host.follower_layouts[slot] = host.leader_layout;
    }
    // Both stand together a tile off the hero: the first is the one in front.
    let (x, y) = (host.player.tile_x, host.player.tile_y);
    for slot in 0..2 {
        host.player.followers[slot].warp(x - 1, y, host.player.facing);
    }
    host.render();
    let pixels = &host.framebuffer.pixels;
    assert!(pixels.contains(&red), "the first follower is drawn");
    assert!(!pixels.contains(&green), "the second is behind the first");
}

#[test]
fn a_follower_is_drawn_at_its_own_opacity() {
    use wolf_core::actor::RouteTarget;
    use wolf_core::{CharacterChange, CharacterChangeRequest};
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    host.events.world.party.insert(2, "CharaChip/Friend.png");
    host.follower_sprites[0] = "CharaChip/Friend.png".to_owned();
    host.follower_textures[0].clone_from(&host.player_texture);
    let (x, y) = (host.player.tile_x, host.player.tile_y);
    host.player.followers[0].warp(x - 1, y, host.player.facing);
    host.render();
    let opaque = host.framebuffer.pixels.clone();

    // Command 290 on the first follower: opacity 0 hides it alone.
    host.events
        .world
        .character_changes
        .push(CharacterChangeRequest {
            target: RouteTarget::Follower(0),
            change: CharacterChange::Opacity(0),
        });
    host.step();
    let (x, y) = (host.player.tile_x, host.player.tile_y);
    host.player.followers[0].warp(x - 1, y, host.player.facing);
    host.render();
    let hidden = host.framebuffer.pixels.clone();
    host.follower_textures[0] = None;
    host.render();
    assert_eq!(host.framebuffer.pixels, hidden, "follower not drawn");
    assert_ne!(hidden, opaque);
}

#[test]
fn map_chip_overwrites_reach_the_map_and_reconnect_autotiles() {
    // Command 242 queues rectangles; the host writes them into
    // its map, where collision and drawing read them.
    use wolf_core::map_edit::ChipOverwrite;
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    let (w, h) = (host.map.width as usize, host.map.height as usize);
    let at = |layer: usize, x: usize, y: usize| (layer * h + y) * w + x;
    for y in 3..=5 {
        for x in 3..=5 {
            host.map.tiles[at(1, x, y)] = 304_444;
        }
    }
    host.events.world.map_chip_overwrites.push(ChipOverwrite {
        layer: 1,
        x: 5,
        y: 4,
        width: 1,
        height: 1,
        tile: 7,
    });
    host.step();
    assert_eq!(host.map.tiles[at(1, 5, 4)], 7);
    assert_eq!(
        host.map.tiles[at(1, 4, 4)],
        304_141,
        "an edge faces the gap"
    );
    assert!(host.events.world.map_chip_overwrites.is_empty());
}

#[test]
fn a_tileset_request_changes_the_maps_tileset() {
    // Command 241 asks; without game files only the map's ID changes.
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    let before = host.map.tileset_id;
    host.events.world.tileset_request = Some(before + 1);
    host.step();
    assert_eq!(host.map.tileset_id, before + 1);
    assert_eq!(host.events.world.tileset_request, None);
}

#[test]
fn command_240_changes_reach_the_tileset_and_the_baseline_restores_them() {
    // Command 240 rewrites the live flags in the runner; the host copies them into the
    // tileset it collides and draws with, and the reset brings the loaded flags back.
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    host.step();
    let loaded = host.tileset.passability_flags.clone();
    assert!(
        !host
            .events
            .world
            .tile_passability
            .needs_rebase(loaded.len())
    );
    host.events.world.tile_passability.change(1, 1, 0x10);
    host.step();
    assert_eq!(host.tileset.passability_flags[1], 0x10);
    host.events
        .world
        .tile_passability
        .change(-1_000_000, -1_000_000, 0);
    host.step();
    assert_eq!(host.tileset.passability_flags, loaded);
}

#[test]
fn a_new_tileset_replaces_the_baseline_command_240_restores() {
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    host.step();
    host.events.world.tile_passability.change(1, 1, 0x10);
    host.step();
    // What a map load or command 241 does with the tileset it loads.
    host.tileset.passability_flags[2] = 0x0f;
    host.rebase_tile_passability();
    let loaded = host.tileset.passability_flags.clone();
    host.events
        .world
        .tile_passability
        .change(-1_000_000, -1_000_000, 0);
    host.step();
    assert_eq!(host.tileset.passability_flags, loaded);
    assert_eq!(host.tileset.passability_flags[2], 0x0f);
}

#[test]
fn the_screen_scroll_never_takes_the_camera_past_the_map() {
    use wolf_core::screen::SCROLL_INSTANT;
    let camera_y = |loops: (bool, bool), dy: i32, tiles: (u32, u32)| {
        let mut host = EngineHost::new(AssetLoader::load_from(None));
        host.extend_aspect = None;
        host.framebuffer.width = 320;
        host.framebuffer.height = 240;
        host.map.width = tiles.0;
        host.map.height = tiles.1;
        host.events.map_loop = loops;
        host.events
            .world
            .screen_scroll
            .scroll_by(0, dy, SCROLL_INSTANT);
        host.update_camera();
        host.camera.y
    };
    // A 320x272 map under a 320x240 view: Y stays in [0, 32].
    assert_eq!(camera_y((false, false), -80, (20, 17)), 0.0);
    assert_eq!(camera_y((false, false), 100, (20, 17)), 32.0);
    // A wrapping axis is left alone; a map no bigger than the view pins the camera at 0.
    assert!(camera_y((false, true), -400, (20, 17)) < 0.0);
    assert_eq!(camera_y((false, false), -80, (20, 15)), 0.0);
}

#[test]
fn a_narrow_map_on_a_wide_screen_sits_at_the_left_edge() {
    // A 256 x 1280 map on a 1280 x 720 screen: the camera is flush left and reads back as 0.
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    host.extend_aspect = None;
    host.framebuffer.width = 1280;
    host.framebuffer.height = 720;
    host.map.width = 16;
    host.map.height = 80;
    host.update_camera();
    assert_eq!(host.camera.x, 0.0);
    assert_eq!(host.system_var(104), 0);
}

#[test]
fn the_camera_follows_the_screen_scroll() {
    use wolf_core::screen::SCROLL_INSTANT;
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    // A map bigger than the view: on one that fits it the scroll is pinned at 0.
    host.map.width = 60;
    host.map.height = 45;
    host.step();
    let still = (host.camera.x, host.camera.y);
    host.events
        .world
        .screen_scroll
        .scroll_by(16, 8, SCROLL_INSTANT);
    host.step();
    assert_eq!(
        (host.camera.x, host.camera.y),
        (still.0 + 16.0, still.1 + 8.0)
    );
    // A lock keeps it there while the hero walks.
    host.events.world.screen_scroll.lock();
    host.step();
    let locked = (host.camera.x, host.camera.y);
    host.player.warp_to(HalfPoint::of_tile(15, 10));
    host.step();
    assert_eq!((host.camera.x, host.camera.y), locked);
}

#[test]
fn extend_map_draws_more_map_around_the_games_own_frame() {
    let mut host = host_with_a_parallel_event();
    host.clear_color = Color::RED;
    host.step();
    host.render();
    assert!(host.extended_frame().is_none(), "off by default");

    // A 20:9 screen over the 320 x 240 game: 533 columns, made 534; the game's frame is in the
    // middle.
    host.set_extend_aspect(Some(20.0 / 9.0));
    host.render();
    let shown = host.presentation().clone();
    let frame = host.extended_frame().expect("an extended frame").clone();
    assert_eq!((frame.width, frame.height), (534, 240));
    for y in 0..shown.height {
        for x in 0..shown.width {
            assert_eq!(
                frame.get_pixel(x + 107, y),
                shown.get_pixel(x, y),
                "({x}, {y})"
            );
        }
    }

    // A tall screen gets rows instead.
    host.set_extend_aspect(Some(9.0 / 16.0));
    host.render();
    let tall = host.extended_frame().expect("an extended frame");
    assert_eq!((tall.width, tall.height), (320, 570));

    // Back to the game's own shape, bad shapes and off: nothing extra.
    for aspect in [Some(4.0 / 3.0), Some(0.0), Some(f32::NAN), None] {
        host.set_extend_aspect(aspect);
        host.render();
        assert!(host.extended_frame().is_none(), "{aspect:?}");
    }
}

#[test]
fn extend_map_clamps_the_widened_view_to_the_map() {
    let mut host = host_with_a_parallel_event();
    host.step();
    let tile = host.tile_size as f32;
    let map_w = host.map.width as f32 * tile;
    host.set_extend_aspect(Some(20.0 / 9.0));
    let widened_left = host.camera.x - 107.0;
    if map_w >= 534.0 {
        assert!(
            (0.0..=map_w - 534.0).contains(&widened_left),
            "the widened view stays inside the map: {widened_left}"
        );
    } else {
        assert_eq!(widened_left, 0.0, "a small map is pinned top-left");
    }
    // Nothing widens a zoomed map or one without the option: the nominal clamp is back.
    host.set_extend_aspect(None);
    let nominal_left = host.camera.x;
    if map_w >= 320.0 {
        assert!((0.0..=map_w - 320.0).contains(&nominal_left));
    }
}

#[test]
fn a_zoomed_in_map_is_followed_by_the_part_of_the_screen_the_zoom_keeps() {
    let mut host = host_with_a_parallel_event();
    host.events.world.map_zoom.change(160, 120, 300, 0);
    host.step();
    let tile = host.tile_size as f32;
    let (x, y) = host.player.render_position(tile);
    let tile_size = host.tile_size;
    let size = |tiles: u32| (tiles * tile_size) as i32;
    let expected = wolf_core::screen::follow_camera_zoomed(
        (x + tile / 2.0, y + tile / 2.0),
        (320, 240),
        (size(host.map.width), size(host.map.height)),
        (160, 120),
        300,
        (false, false),
    );
    assert_eq!((host.camera.x, host.camera.y), expected);
    // Back at actual size the plain clamp is back.
    host.events.world.map_zoom.change(160, 120, 100, 0);
    host.step();
    let plain = wolf_core::screen::follow_camera(
        (x + tile / 2.0, y + tile / 2.0),
        (320, 240),
        (size(host.map.width), size(host.map.height)),
        (false, false),
    );
    assert_eq!((host.camera.x, host.camera.y), plain);
}

#[test]
fn a_looping_zoomed_in_map_follows_the_hero_past_its_edge() {
    let mut host = host_with_a_parallel_event();
    host.events.world.map_zoom.change(160, 120, 300, 0);
    let tile = host.tile_size as f32;
    let (x, y) = host.player.render_position(tile);
    let target = (x + tile / 2.0, y + tile / 2.0);
    let size = |tiles: u32| (tiles * host.tile_size) as i32;
    let map = (size(host.map.width), size(host.map.height));
    for loops in [(true, true), (true, false), (false, true), (false, false)] {
        host.events.map_loop = loops;
        host.follow_hero();
        let expected = wolf_core::screen::follow_camera_zoomed(
            target,
            (320, 240),
            map,
            (160, 120),
            300,
            loops,
        );
        assert_eq!((host.camera.x, host.camera.y), expected, "{loops:?}");
        // A looping axis is centered on the hero, whatever the map's edges.
        if loops.0 {
            assert_eq!(host.camera.x, target.0 - 160.0, "{loops:?}");
        }
        if loops.1 {
            assert_eq!(host.camera.y, target.1 - 120.0, "{loops:?}");
        }
    }
    // At actual size too.
    host.events.world.map_zoom.change(160, 120, 100, 0);
    host.events.map_loop = (true, true);
    host.follow_hero();
    assert_eq!(
        (host.camera.x, host.camera.y),
        (target.0 - 160.0, target.1 - 120.0)
    );
}
#[test]
fn render_composes_the_extended_frame_and_the_front_end_shows_it() {
    let mut host = host_with_a_parallel_event();
    host.clear_color = Color::RED;
    host.step();
    host.render();
    assert_eq!(host.scene_size(), host.resolution());
    assert_eq!(host.resolution(), (320, 240));
    assert_eq!(host.shown_frame(), host.presentation(), "off by default");

    host.set_extend_aspect(Some(20.0 / 9.0));
    host.render();
    assert_eq!(host.scene_size(), (534, 240));
    let shown = host.shown_frame().clone();
    assert_eq!((shown.width, shown.height), (534, 240));
    let game = host.presentation();
    for y in 0..game.height {
        for x in 0..game.width {
            assert_eq!(
                shown.get_pixel(x + 107, y),
                game.get_pixel(x, y),
                "({x}, {y})"
            );
        }
    }

    // Off again, or a frame with no scene to extend: the game's own frame.
    host.set_extend_aspect(None);
    host.render();
    assert_eq!(host.shown_frame(), host.presentation());
    host.set_extend_aspect(Some(20.0 / 9.0));
    host.render();
    host.events.world.screen_transition.frozen = true;
    host.frozen_frame = Some(host.framebuffer.clone());
    host.render();
    assert_eq!(host.shown_frame(), host.presentation(), "frozen");
}

#[test]
fn the_enlarged_margins_meet_the_games_frame_without_a_seam() {
    for ui_scale in [1, 2, 3] {
        let mut host = host_with_a_parallel_event();
        host.clear_color = Color::RED;
        host.set_ui_scale(ui_scale);
        host.set_extend_aspect(Some(20.0 / 9.0));
        host.step();
        host.render();
        let factor = ui_scale.max(1);
        let scene = host.extended_scene.clone().expect("an extended scene");
        let shown = host.shown_frame().clone();
        let game = host.presentation().clone();
        let left = (shown.width - game.width) / 2;
        // The margin is a whole number of the scene's pixels on both sides.
        assert_eq!(left % factor, 0, "ui scale {factor}");
        assert_eq!(shown.width - game.width, 2 * left, "ui scale {factor}");
        // Everything outside the game's frame is the scene enlarged, to the pixel.
        for y in 0..shown.height {
            for x in 0..shown.width {
                let in_game = x >= left && x < left + game.width;
                let expected = if in_game {
                    game.get_pixel(x - left, y)
                } else {
                    scene.get_pixel(x / factor, y / factor)
                };
                assert_eq!(
                    shown.get_pixel(x, y),
                    expected,
                    "({x}, {y}) at ui scale {factor}"
                );
            }
        }
    }
}

#[test]
fn the_extended_frame_is_at_the_ui_scale_and_its_scene_is_not() {
    let mut host = host_with_a_parallel_event();
    host.set_ui_scale(2);
    host.set_extend_aspect(Some(20.0 / 9.0));
    host.step();
    host.render();
    assert_eq!(host.scene_size(), (534, 240));
    assert_eq!(
        (host.shown_frame().width, host.shown_frame().height),
        (1068, 480)
    );
}

/// The part of `scene` that starts at `(left, top)` and is `size` large.
fn middle_of(scene: &FrameBuffer, size: (u32, u32), at: (u32, u32)) -> FrameBuffer {
    let mut middle = FrameBuffer::new(size.0, size.1);
    middle.copy_region_from(scene, at.0, at.1);
    middle
}

#[test]
fn the_wide_scene_alone_gives_the_games_frame_its_middle() {
    let mut host = host_with_a_parallel_event();
    host.clear_color = Color::RED;
    host.events.world.screen_tone.change([130, 90, 120], 0);
    host.set_extend_aspect(Some(20.0 / 9.0));
    host.step();
    host.render();
    let scene = host.extended_scene.clone().expect("an extended scene");
    // One pass: the game's frame is cut out of the wide scene, tone included.
    assert_eq!(host.framebuffer, middle_of(&scene, (320, 240), (107, 0)));
    // And it is what a screen of the game's own shape draws, from the same camera.
    let wide_frame = host.framebuffer.clone();
    host.extend_aspect = None;
    host.render();
    assert_eq!(host.framebuffer, wide_frame);
}

#[test]
fn pictures_inside_the_scene_are_drawn_once_into_the_wide_scene() {
    use wolf_core::picture::{PictureAction, PictureChange, PictureCommand, PictureSource};
    for order in [PictureOrder::AfterScene, PictureOrder::Legacy] {
        for link_to_scroll in [false, true] {
            let mut host = host_with_a_parallel_event();
            host.picture_order = order;
            host.clear_color = Color::RED;
            host.events.world.screen_tone.change([130, 90, 120], 0);
            host.set_extend_aspect(Some(20.0 / 9.0));
            host.step();
            host.render();
            let bare = host.framebuffer.clone();
            for (id, x, y) in [(-1, 12, 20), (-150_000, 60, 8), (-300_000, 4, 4)] {
                host.events.world.pictures.apply(PictureCommand {
                    ids: (id, id),
                    delay: 0,
                    action: PictureAction::Show {
                        source: PictureSource::Window {
                            file: "<SQUARE>".to_owned(),
                            width: 30,
                            height: 30,
                        },
                        change: PictureChange {
                            x: Some(x),
                            y: Some(y),
                            link_to_scroll,
                            ..PictureChange::default()
                        },
                    },
                });
            }
            host.step();
            host.render();
            let wide_frame = host.framebuffer.clone();
            let scene = host.extended_scene.clone().expect("an extended scene");
            assert_eq!((scene.width, scene.height), (534, 240));
            assert_ne!(wide_frame, bare, "the pictures are in the game's frame");
            assert_eq!(
                wide_frame,
                middle_of(&scene, (320, 240), (107, 0)),
                "one pass: {order:?}, linked {link_to_scroll}"
            );
            // The game's frame is what a screen of its own shape draws, pictures and tone
            // included.
            host.extend_aspect = None;
            host.render();
            assert_eq!(
                host.framebuffer, wide_frame,
                "{order:?}, linked {link_to_scroll}"
            );
        }
    }
}

#[test]
fn the_extended_frame_is_the_scene_itself_at_ui_scale_1_and_the_output_above() {
    for ui_scale in [1, 2] {
        let mut host = host_with_a_parallel_event();
        host.clear_color = Color::RED;
        host.set_ui_scale(ui_scale);
        host.set_extend_aspect(Some(20.0 / 9.0));
        host.step();
        host.render();
        let scene = host.extended_scene.clone().expect("an extended scene");
        let game = host.presentation().clone();
        let factor = ui_scale.max(1);
        let shown = host.shown_frame().clone();
        assert_eq!(
            (shown.width, shown.height),
            (scene.width * factor, scene.height * factor),
            "ui scale {ui_scale}"
        );
        // The game's frame is in the middle, drawn over what the scene held there.
        let left = (shown.width - game.width) / 2;
        let top = (shown.height - game.height) / 2;
        assert_eq!(
            middle_of(&shown, (game.width, game.height), (left, top)),
            game,
            "ui scale {ui_scale}"
        );
        // The margins are the scene's, enlarged.
        assert_eq!(
            shown.get_pixel(0, 0),
            scene.get_pixel(0, 0),
            "ui scale {ui_scale}"
        );
        let extended = host.extended_frame().expect("an extended frame").clone();
        assert_eq!(extended, shown, "ui scale {ui_scale}");
        if ui_scale == 1 {
            // No copy at this scale: the scene is what is shown.
            assert!(std::ptr::eq(
                host.shown_frame(),
                host.extended_scene.as_ref().unwrap()
            ));
            assert!(std::ptr::eq(
                host.extended_frame().unwrap(),
                host.extended_scene.as_ref().unwrap()
            ));
        } else {
            assert!(std::ptr::eq(host.shown_frame(), &host.extended_output));
        }
    }
}

#[test]
fn the_scene_keeps_its_margins_when_the_ui_scale_changes_without_a_render() {
    let mut host = host_with_a_parallel_event();
    host.clear_color = Color::RED;
    host.set_extend_aspect(Some(20.0 / 9.0));
    host.step();
    host.render();
    let scene = host.extended_scene.clone().expect("an extended scene");
    host.set_ui_scale(2);
    let frame = host.extended_frame().expect("an extended frame").clone();
    assert_eq!(
        (frame.width, frame.height),
        (scene.width * 2, scene.height * 2)
    );
    // The margins on the left are the scene's left columns, enlarged.
    for y in [0, frame.height / 2, frame.height - 1] {
        for x in [0, 1, 100] {
            assert_eq!(
                frame.get_pixel(x, y),
                scene.get_pixel(x / 2, y / 2),
                "({x}, {y})"
            );
        }
    }
}

#[test]
fn the_tap_ring_is_drawn_on_the_extended_map_too() {
    let mut host = host_with_a_parallel_event();
    host.set_extend_aspect(Some(20.0 / 9.0));
    host.step();
    host.render();
    let before = host.extended_scene.clone().expect("an extended scene");
    host.tap_ring = Some(TapRing::at_tile((1, 1), 16));
    host.render();
    assert_ne!(host.extended_scene.as_ref(), Some(&before));
}

#[test]
fn a_two_finger_tap_is_a_cancel_unless_the_setting_is_off() {
    let mut host = script_screen();
    assert!(host.two_finger_cancel);
    host.two_finger_cancel = false;
    assert!(!host.assist_tap(Tap::Two));
    run(&mut host, 3);
    assert_eq!(pressed(&host, 0), 0, "no cancel was pressed");
    // A one-finger tap is still a confirm.
    assert!(host.assist_tap(Tap::One((100, 100))));
    run(&mut host, 3);
    assert_eq!(pressed(&host, 0), 10);
    host.two_finger_cancel = true;
    assert!(host.assist_tap(Tap::Two));
    run(&mut host, 3);
    assert_eq!(pressed(&host, 1), 11);
}

#[test]
fn the_developer_overlays_draw_only_when_asked() {
    let mut host = host_with_a_parallel_event();
    host.step();
    host.render();
    let plain = host.framebuffer.clone();
    host.show_collision = true;
    host.render();
    let collision = host.framebuffer.clone();
    assert_ne!(collision, plain, "blocked tiles are tinted");
    host.show_collision = false;
    host.show_event_ids = true;
    host.render();
    let ids = host.framebuffer.clone();
    assert_ne!(ids, plain, "event IDs are drawn");
    host.show_event_ids = false;
    host.render();
    assert_eq!(host.framebuffer, plain, "and gone with the switches");
}

#[test]
fn the_developer_overlays_follow_into_the_extended_map() {
    let mut host = host_with_a_parallel_event();
    host.set_extend_aspect(Some(20.0 / 9.0));
    host.step();
    host.render();
    let plain = host.extended_scene.clone().expect("an extended scene");
    host.show_collision = true;
    host.render();
    assert_ne!(host.extended_scene.as_ref(), Some(&plain));
}

#[test]
fn extend_map_follows_the_ui_scale_and_leaves_a_zoomed_map_alone() {
    let mut host = host_with_a_parallel_event();
    host.step();
    host.set_extend_aspect(Some(20.0 / 9.0));
    host.set_ui_scale(2);
    host.render();
    let shown = host.presentation().clone();
    let frame = host.extended_frame().expect("an extended frame").clone();
    assert_eq!((frame.width, frame.height), (1068, 480));
    assert_eq!(frame.get_pixel(214, 0), shown.get_pixel(0, 0));
    assert_eq!(frame.get_pixel(214 + 639, 479), shown.get_pixel(639, 479));

    host.events.world.map_zoom.change(0, 0, 150, 0);
    host.step();
    host.render();
    assert!(!host.events.world.map_zoom.is_neutral());
    assert!(host.extended_frame().is_none(), "a zoomed map stays inside");
}

/// A host on map 7 of a 50 x 50 tile map with one parallel event (ID 7)
/// that adds 1 to a variable and waits 5 ticks; the 320 x 240 screen.
fn host_with_a_parallel_event() -> EngineHost {
    use wolf_parsers::map::{WolfEventPage, WolfMapEvent};
    use wolf_parsers::{EventCommand, WolfString};
    let command = |command_type, int_args: &[i32]| EventCommand {
        command_type,
        int_args: int_args.to_vec(),
        branch_depth: 0,
        str_args: Vec::new(),
        route: None,
    };
    let page = WolfEventPage {
        graphic_tile_id: -1,
        graphic_name: WolfString::default(),
        direction: 2,
        frame: 1,
        opacity: 255,
        render_mode: 0,
        trigger_type: wolf_core::event::TRIGGER_PARALLEL,
        condition_operators: [0x20; 4],
        condition_variables: [0; 4],
        condition_values: [0; 4],
        movement_settings: [3; 3],
        move_type: 0,
        flags: 0x23,
        route_flags: 0,
        route: Vec::new(),
        commands: vec![command(121, &[2_000_000, 1, 0, 0x100]), command(180, &[5])],
        shadow_graphic: 0,
        contact_width: 0,
        contact_height: 0,
        extra_settings: Vec::new(),
    };
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    host.map.width = 50;
    host.map.height = 50;
    host.map.events = vec![WolfMapEvent {
        id: 7,
        name: WolfString::new("pulse"),
        x: 1,
        y: 1,
        pages: vec![page],
    }];
    host.events.map_id = 7;
    host.events.reset_actors(&host.map.events);
    host
}

#[test]
fn the_frame_generation_counts_frames_and_changes_of_the_shown_frame() {
    let mut host = host_with_a_parallel_event();
    let first = host.frame_generation();
    host.render();
    assert_eq!(host.frame_generation(), first + 1);
    host.render();
    assert_eq!(host.frame_generation(), first + 2);
    // Nothing but a tick or a read changes the frame: the generation stays.
    host.step();
    let _ = host.shown_frame();
    let _ = host.presentation();
    assert_eq!(host.frame_generation(), first + 2);
    // The frame shown changes without a render when its scale or its shape does.
    host.set_ui_scale(2);
    assert_eq!(host.frame_generation(), first + 3);
    host.set_ui_scale(2);
    assert_eq!(
        host.frame_generation(),
        first + 3,
        "the same scale is no change"
    );
    host.set_extend_aspect(Some(20.0 / 9.0));
    assert_eq!(host.frame_generation(), first + 4);
    host.set_extend_aspect(Some(20.0 / 9.0));
    assert_eq!(host.frame_generation(), first + 4);
    host.render();
    assert_eq!(host.frame_generation(), first + 5);
    // Another host counts from a number of its own: its frame 1 is not this host's.
    let mut other = host_with_a_parallel_event();
    other.render();
    assert_ne!(other.frame_generation(), host.frame_generation());
    assert_ne!(other.frame_generation(), first + 1);
}

#[test]
fn audio_telemetry_reaches_the_overlay_and_the_panel() {
    let mut host = host_with_a_parallel_event();
    assert_eq!(host.overlay_stats(false).audio_latency_ms, None);
    let telemetry = AudioTelemetry {
        latency_ms: 17.5,
        buffer_ms: 4.0,
        sample_rate: 48_000,
        burst_frames: 96,
        buffer_frames: 192,
        low_latency: true,
        xruns: 0,
        reopens: 1,
    };
    host.set_audio_telemetry(Some(telemetry));
    assert_eq!(host.overlay_stats(false).audio_latency_ms, Some(17.5));
    let seen = host.with_hud_view(|view| view.audio.telemetry);
    assert_eq!(seen, Some(telemetry));
    host.set_audio_telemetry(None);
    assert_eq!(host.overlay_stats(false).audio_latency_ms, None);
}

#[test]
fn the_scene_dependencies_are_those_of_the_map_on_screen() {
    use wolf_parsers::{EventCommand, WolfString};
    let mut host = host_with_a_parallel_event();
    host.map.events[0].pages[0].graphic_name = WolfString::new("CharaChip/Hero.png");
    host.map.events[0].pages[0].commands.push(EventCommand {
        command_type: 130,
        int_args: vec![-1, 1, 2, 4, 0],
        branch_depth: 0,
        str_args: Vec::new(),
        route: None,
    });
    let deps = host.current_scene_dependencies();
    assert_eq!(deps.transfer_map_ids, [4]);
    assert_eq!(deps.character_sheets, ["CharaChip/Hero.png"]);
    // Another map brings its own.
    host.map.events.clear();
    assert_eq!(
        host.current_scene_dependencies(),
        wolf_core::SceneDependencies::default()
    );
}

#[test]
fn a_render_publishes_the_frame_phases_and_the_ticks_before_it() {
    let mut host = host_with_a_parallel_event();
    assert_eq!(host.phase_times(), None, "nothing measured before a render");
    host.record_ui_overlay(Duration::from_micros(5));
    assert_eq!(host.phase_times(), None, "no frame to add the overlay to");
    let began = std::time::Instant::now();
    for _ in 0..3 {
        host.step();
    }
    host.render();
    let outside = duration_us(began.elapsed());
    let phases = host.phase_times().expect("the host build has a clock");
    assert!(
        phases.total_us() <= outside,
        "{phases:?} within {outside}us"
    );
    // The overlay a front end composes is the frame's UI too.
    host.record_ui_overlay(Duration::from_micros(250));
    assert_eq!(host.phase_times().unwrap().ui_us, phases.ui_us + 250);
    // The next frame counts its own ticks: none ran since.
    host.render();
    assert_eq!(host.phase_times().unwrap().vm_us, 0);
}

#[test]
fn entering_a_scene_reads_its_pictures_and_sounds_ahead() {
    use wolf_parsers::{EventCommand, WolfString};
    let mut files = MemoryFiles::new();
    files.insert("Picture/Fog.png", RED_PNG.to_vec());
    files.insert("SE/Hit.ogg", vec![1, 2, 3]);
    let mut game = AssetLoader::load_from(None);
    game.files = Some(Arc::new(files));
    let mut host = EngineHost::new(game);
    let named = |command_type, header: i32, text: &str| EventCommand {
        command_type,
        int_args: vec![header, 1],
        branch_depth: 0,
        str_args: vec![WolfString::new(text)],
        route: None,
    };
    host.map.events = host_with_a_parallel_event().map.events;
    let commands = &mut host.map.events[0].pages[0].commands;
    commands.push(named(150, 0x0000, "Picture/Fog.png"));
    commands.push(named(140, 0x0200_0020, "SE/Hit.ogg"));
    host.prefetch_scene();
    let warm = host
        .warm_files
        .clone()
        .expect("a host with files reads ahead");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !(warm.is_warm("Picture/Fog.png") && warm.is_warm("SE/Hit.ogg")) {
        assert!(
            std::time::Instant::now() < deadline,
            "nothing was read ahead"
        );
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    // The engine's own read finds the same bytes, through the guard.
    let read = host.files.as_ref().unwrap().read("SE/Hit.ogg");
    assert_eq!(read, Some(vec![1, 2, 3]));
    assert!(
        !warm.is_warm("SE/Hit.ogg"),
        "the warm bytes were handed over"
    );
}

/// A host on a streamed game whose archive holds map 7 (`Map007.mps`,
/// a blank map), not fetched yet; the `Rc` is the way to fetch it.
fn streamed_host() -> (EngineHost, Arc<crate::streaming::StreamingVfs>, Vec<u8>) {
    use crate::sideload::{read_zip_directory, test_support::zip};
    let blank = std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../wolf-parsers/tests/fixtures/blank_project/Data/MapData/Courtyard.mps"),
    )
    .unwrap();
    let archive = zip(&[
        (b"Data/BasicData/Game.dat", b"game", true),
        (b"Data/MapData/Map000.mps", &blank, true),
        (b"Data/MapData/Map007.mps", &blank, true),
    ]);
    let index = crate::streaming::StreamingIndex::new(
        read_zip_directory(&archive).unwrap(),
        archive.len() as u64,
    );
    let vfs = Arc::new(crate::streaming::StreamingVfs::new(Some(index)));
    let mut game = AssetLoader::load_from(None);
    game.files = Some(vfs.clone());
    (EngineHost::new(game), vfs, blank)
}

#[test]
fn a_transfer_to_a_map_still_downloading_waits_for_it() {
    let (mut host, vfs, blank) = streamed_host();
    let at = HalfPoint { x: 6, y: 8 };
    assert_eq!(
        host.transfer_to(7, at),
        Err(TransferError::PendingHydration { map_id: 7 })
    );
    assert_eq!(
        host.pending_transfer(),
        Some(PendingTransfer {
            target_map_id: 7,
            at
        })
    );
    // Nothing moved, and the game holds still while it waits.
    let before = host.tick_count;
    host.step();
    host.step();
    assert_eq!(host.tick_count, before);
    assert_ne!(host.events.map_id, 7);
    assert_eq!(host.resume_pending_transfer(), Ok(false), "not here yet");
    assert!(host.pending_transfer().is_some());

    vfs.insert("MapData/Map007.mps", blank);
    assert_eq!(host.resume_pending_transfer(), Ok(true));
    assert_eq!(host.events.map_id, 7);
    assert_eq!((host.player.tile_x, host.player.tile_y), (3, 4));
    assert_eq!(host.pending_transfer(), None);
    assert_eq!(host.resume_pending_transfer(), Ok(false), "nothing pending");
    host.step();
    assert_eq!(host.tick_count, before + 1, "the game runs again");
}

#[test]
fn a_map_the_archive_lacks_is_not_waited_for() {
    let (mut host, _, _) = streamed_host();
    assert_eq!(
        host.transfer_to(8, HalfPoint { x: 0, y: 0 }),
        Err(TransferError::MapNotFound { map_id: 8 })
    );
    assert_eq!(host.pending_transfer(), None);
}

#[test]
fn only_a_hero_transfer_waits_and_it_can_be_given_up() {
    let (mut host, _, _) = streamed_host();
    // A loaded save or a return to the title carries on at once.
    assert_eq!(
        host.transfer(7, 1, 1),
        Err(TransferError::PendingHydration { map_id: 7 })
    );
    assert_eq!(host.pending_transfer(), None);
    let _ = host.transfer_to(7, HalfPoint { x: 2, y: 2 });
    assert!(host.pending_transfer().is_some());
    host.cancel_pending_transfer();
    assert_eq!(host.pending_transfer(), None);
}

#[test]
fn a_pending_map_that_cannot_be_read_is_given_up() {
    let (mut host, vfs, _) = streamed_host();
    let _ = host.transfer_to(7, HalfPoint { x: 2, y: 2 });
    vfs.insert("MapData/Map007.mps", b"not a map".to_vec());
    assert_eq!(
        host.resume_pending_transfer(),
        Err(TransferError::MapNotFound { map_id: 7 })
    );
    assert_eq!(host.pending_transfer(), None);
}

#[test]
fn a_transfer_to_the_same_map_keeps_erased_events_erased() {
    let mut host = host_with_a_parallel_event();
    host.events.actors[0].erase(0);
    host.step();
    host.step();
    assert!(host.events.actors[0].is_erased());
    host.transfer_to(7, HalfPoint { x: 6, y: 8 }).unwrap();
    assert!(host.events.actors[0].is_erased(), "no reload");
}

#[test]
fn a_transfer_to_the_same_map_keeps_parallel_events_running() {
    let mut host = host_with_a_parallel_event();
    for _ in 0..3 {
        host.step();
    }
    assert!(host.events.parallel_events.is_running(7));
    let before = host.events.parallel_events.clone();
    host.transfer_to(7, HalfPoint { x: 6, y: 8 }).unwrap();
    assert_eq!(host.events.parallel_events, before, "its wait goes on");
}

#[test]
fn a_transfer_to_the_same_map_keeps_the_pictures() {
    let mut host = host_with_a_parallel_event();
    host.events
        .world
        .pictures
        .apply(wolf_core::picture::PictureCommand {
            ids: (1, 1),
            delay: 0,
            action: wolf_core::picture::PictureAction::Show {
                source: PictureSource::File("Picture/a.png".to_owned()),
                change: Default::default(),
            },
        });
    host.transfer_to(7, HalfPoint { x: 6, y: 8 }).unwrap();
    assert_eq!(host.events.world.pictures.len(), 1);
}

#[test]
fn a_transfer_to_the_same_map_recentres_the_camera_on_the_hero() {
    // The UTF-8 3.x game map 187's `130 [-1, 37, 19, -1, 1]`: hero half
    // tile (37, 19) on the 320 x 240 screen puts the camera at (144, 40).
    let mut host = host_with_a_parallel_event();
    host.transfer_to(7, HalfPoint { x: 37, y: 19 }).unwrap();
    assert_eq!((host.camera.x, host.camera.y), (144.0, 40.0));
}

#[test]
fn a_transfer_to_the_same_map_overrides_a_locked_camera_once() {
    use wolf_core::screen::SCROLL_INSTANT;
    let mut host = host_with_a_parallel_event();
    host.player.warp_to(HalfPoint { x: 20, y: 20 });
    host.step();
    host.events
        .world
        .screen_scroll
        .scroll_by(16, 8, SCROLL_INSTANT);
    host.events.world.screen_scroll.lock();
    host.step();
    host.transfer_to(7, HalfPoint { x: 37, y: 19 }).unwrap();
    assert_eq!((host.camera.x, host.camera.y), (144.0, 40.0));
    // The lock goes on from the new place.
    host.player.warp_to(HalfPoint { x: 60, y: 60 });
    host.step();
    assert_eq!((host.camera.x, host.camera.y), (144.0, 40.0));
}

#[test]
fn returning_to_the_title_restarts_the_game_state() {
    // Command 174: variables, pictures, the party and the
    // screen are reset, the hero goes back to the start; the system
    // variables stay.
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    let tile_size_variable = host.system_var(118);
    host.events.world.variables.globals.insert(5, 9);
    host.events.world.party.insert(1, "CharaChip/Other.png");
    host.events.world.screen_tone.change([200, 100, 100], 0);
    host.events
        .world
        .screen_scroll
        .scroll_by(16, 16, wolf_core::screen::SCROLL_INSTANT);
    host.player.warp_to(HalfPoint::of_tile(3, 3));
    host.return_to_title();
    assert_eq!(host.events.world.variables.globals.get(&5), None);
    assert_eq!(host.events.world.party, wolf_core::party::Party::default());
    assert!(host.events.world.screen_tone.is_neutral());
    assert_eq!(host.events.world.screen_scroll.offset(), (0, 0));
    assert_eq!(host.system_var(118), tile_size_variable);
    assert_eq!((host.player.tile_x, host.player.tile_y), (10, 7));
}

#[test]
fn warnings_reach_the_installed_sink() {
    let mut game = AssetLoader::load_from(None);
    game.files = Some(Arc::new(MemoryFiles::new()));
    let mut host = EngineHost::new(game);
    let warnings = Rc::new(RefCell::new(Vec::new()));
    let sink = warnings.clone();
    host.set_warning_sink(Box::new(move |message| {
        sink.borrow_mut().push(message.to_owned());
    }));
    assert!(host.events.world.party.insert(1, "CharaChip/Nope.png"));
    host.step();
    assert_eq!(
        *warnings.borrow(),
        ["leader sprite \"CharaChip/Nope.png\" not found"]
    );
}

/// A synthetic host with its warnings silenced.
fn quiet_host() -> EngineHost {
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    host.set_warning_sink(Box::new(|_| {}));
    host
}

/// A path for a log file no other test uses.
fn scratch_log(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("easywolf-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("scratch folder");
    dir.join("easywolf_errors.log")
}

#[test]
fn a_fault_keeps_where_and_when_it_happened() {
    let mut host = quiet_host();
    host.events.map_id = 7;
    host.player.tile_x = 3;
    host.player.tile_y = 4;
    host.tick_count = 120;
    host.record_fault(FaultCategory::MissingPicture, "picture \"a.png\" not found");
    host.tick_count = 121;
    host.record_fault(FaultCategory::Hang, "event never ended");
    assert_eq!(
        host.faults(),
        [
            EngineFault {
                tick: 120,
                map_id: 7,
                tile: (3, 4),
                category: FaultCategory::MissingPicture,
                message: "picture \"a.png\" not found".to_owned(),
            },
            EngineFault {
                tick: 121,
                map_id: 7,
                tile: (3, 4),
                category: FaultCategory::Hang,
                message: "event never ended".to_owned(),
            },
        ]
    );
}

#[test]
fn a_fault_is_also_warned_of() {
    let mut host = quiet_host();
    let warnings = Rc::new(RefCell::new(Vec::new()));
    let sink = warnings.clone();
    host.set_warning_sink(Box::new(move |message| {
        sink.borrow_mut().push(message.to_owned());
    }));
    host.record_fault(FaultCategory::ScriptError, "map transfer skipped");
    assert_eq!(*warnings.borrow(), ["map transfer skipped"]);
}

#[test]
fn the_engine_records_what_it_cannot_find() {
    let (mut host, _) = host_with_sheets(&[]);
    host.events.actors[0].sprite = Some("CharaChip/Nope.png".to_owned());
    host.step();
    let faults = host.faults();
    assert_eq!(faults.len(), 1, "{faults:?}");
    assert_eq!(faults[0].category, FaultCategory::MissingSprite);
    assert_eq!(faults[0].tick, 1);
    assert_eq!(
        faults[0].message,
        "character sprite \"CharaChip/Nope.png\" not found"
    );
    host.step();
    assert_eq!(host.faults().len(), 1, "a sheet is only looked for once");
}

#[test]
fn audio_errors_become_faults() {
    struct BrokenAudio(RefCell<Vec<String>>);
    impl AudioEngine for BrokenAudio {
        fn play_sound(&self, _sound: &wolf_core::audio::SoundEffect) {}
        fn play_bgm(&self, _bgm: &wolf_core::audio::BgmTrack) {}
        fn stop_bgm(&self) {}
        fn take_errors(&self) -> Vec<String> {
            std::mem::take(&mut *self.0.borrow_mut())
        }
    }
    let mut host = quiet_host();
    host.set_audio(Box::new(BrokenAudio(RefCell::new(vec![
        "cannot play SE/Boom.ogg: not found".to_owned(),
    ]))));
    host.step();
    host.step();
    let faults = host.faults();
    assert_eq!(faults.len(), 1, "{faults:?}");
    assert_eq!(faults[0].category, FaultCategory::MissingAudio);
    assert_eq!(faults[0].message, "cannot play SE/Boom.ogg: not found");
}

#[test]
fn faults_are_appended_to_the_error_log() {
    let path = scratch_log("append");
    drop(std::fs::remove_file(&path));
    let mut host = quiet_host();
    host.error_log_path = Some(path.clone());
    assert!(!path.exists(), "nothing is written before a fault");
    host.events.map_id = 12;
    host.player.tile_x = 5;
    host.player.tile_y = 6;
    host.tick_count = 42;
    host.record_fault(FaultCategory::SkippedOpcode, "skipped command 999");
    host.tick_count = 43;
    host.record_fault(FaultCategory::MissingAudio, "cannot play SE/Boom.ogg");
    let text = std::fs::read_to_string(&path).expect("the log was created");
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 2, "{text:?}");
    // `[YYYY-MM-DDTHH:MM:SSZ] ` precedes the rest of the line.
    let (stamp, rest) = lines[0].split_at(23);
    assert!(
        stamp.starts_with("[20") && stamp.ends_with("Z] "),
        "{stamp:?}"
    );
    assert_eq!(
        rest,
        "[Tick 42] [Map 12 at (5, 6)] [SkippedOpcode] skipped command 999"
    );
    assert!(
        lines[1].ends_with("[Tick 43] [Map 12 at (5, 6)] [MissingAudio] cannot play SE/Boom.ogg"),
        "{text:?}"
    );
    // A later run appends to the same ledger.
    let mut again = quiet_host();
    again.error_log_path = Some(path.clone());
    again.record_fault(FaultCategory::Hang, "event never ended");
    let text = std::fs::read_to_string(&path).expect("the log");
    assert_eq!(text.lines().count(), 3);
    drop(std::fs::remove_dir_all(path.parent().expect("a folder")));
}

#[test]
fn an_unwritable_error_log_is_given_up_on_with_a_warning() {
    let mut host = quiet_host();
    let warnings = Rc::new(RefCell::new(Vec::new()));
    let sink = warnings.clone();
    host.set_warning_sink(Box::new(move |message| {
        sink.borrow_mut().push(message.to_owned());
    }));
    // A folder that does not exist cannot hold the file.
    host.error_log_path = Some(scratch_log("gone").with_file_name("nowhere/x.log"));
    host.record_fault(FaultCategory::Hang, "first");
    host.record_fault(FaultCategory::Hang, "second");
    assert_eq!(host.error_log_path, None);
    let warnings = warnings.borrow();
    assert_eq!(warnings.len(), 3, "{warnings:?}");
    assert!(warnings[1].starts_with("error log "), "{warnings:?}");
    assert_eq!(host.faults().len(), 2);
}

#[test]
fn timestamps_are_utc_dates() {
    assert_eq!(utc_timestamp(0), "1970-01-01T00:00:00Z");
    assert_eq!(utc_timestamp(951_782_400), "2000-02-29T00:00:00Z");
    assert_eq!(utc_timestamp(1_761_696_000 + 3_723), "2025-10-29T01:02:03Z");
}

#[test]
fn civil_dates_split_into_the_system_variable_order() {
    assert_eq!(civil_from_seconds(0), [1970, 1, 1, 0, 0, 0]);
    assert_eq!(civil_from_seconds(951_782_400), [2000, 2, 29, 0, 0, 0]);
    assert_eq!(
        civil_from_seconds(1_761_696_000 + 3_723),
        [2025, 10, 29, 1, 2, 3]
    );
}

#[test]
fn the_date_and_time_system_variables_follow_the_clock() {
    use wolf_core::system_info::{
        SYSTEM_DAY, SYSTEM_HOUR, SYSTEM_MINUTE, SYSTEM_MONTH, SYSTEM_SECOND, SYSTEM_YEAR,
    };
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    let read = |host: &EngineHost| {
        [
            SYSTEM_YEAR,
            SYSTEM_MONTH,
            SYSTEM_DAY,
            SYSTEM_HOUR,
            SYSTEM_MINUTE,
            SYSTEM_SECOND,
        ]
        .map(|n| host.events.world.variables.system_var(n))
    };
    let valid = |[year, month, day, hour, minute, second]: [i32; 6]| {
        year >= 2020
            && (1..=12).contains(&month)
            && (1..=31).contains(&day)
            && (0..=23).contains(&hour)
            && (0..=59).contains(&minute)
            && (0..=59).contains(&second)
    };
    // Set when the host is built: a game's `Sys[77] == 0` guard must not hold.
    let built = read(&host);
    assert!(valid(built), "{built:?}");
    // A stale value does not outlive the next tick.
    for n in SYSTEM_DATE_TIME {
        host.events.world.variables.system.insert(n, 0);
    }
    host.step();
    let ticked = read(&host);
    assert!(valid(ticked), "{ticked:?}");
}

/// A host with one event and the warnings it gives, on files holding
/// `sheets` as `CharaChip` PNGs.
fn host_with_sheets(sheets: &[&str]) -> (EngineHost, Rc<RefCell<Vec<String>>>) {
    let mut files = MemoryFiles::new();
    for sheet in sheets {
        files.insert(sheet, sheet_png(96, 128));
    }
    let mut host = host_with_a_parallel_event();
    host.files = Some(Arc::new(files));
    let warnings = Rc::new(RefCell::new(Vec::new()));
    let sink = warnings.clone();
    host.set_warning_sink(Box::new(move |message| {
        sink.borrow_mut().push(message.to_owned());
    }));
    (host, warnings)
}

#[test]
fn a_sheet_set_by_route_44_on_an_event_is_loaded() {
    let (mut host, warnings) = host_with_sheets(&["CharaChip/Swapped.png"]);
    host.events.actors[0].sprite = Some("CharaChip/Swapped.png".to_owned());
    assert!(!host.event_textures.contains_key("CharaChip/Swapped.png"));
    host.step();
    assert!(host.event_textures.contains_key("CharaChip/Swapped.png"));
    assert!(host.missing_sprites().is_empty());
    assert_eq!(*warnings.borrow(), Vec::<String>::new());
}

#[test]
fn a_sheet_set_by_route_44_on_the_hero_is_loaded() {
    let (mut host, warnings) = host_with_sheets(&["CharaChip/Disguise.png"]);
    host.events.hero.sprite = Some("CharaChip/Disguise.png".to_owned());
    host.load_event_sheets();
    assert!(host.event_textures.contains_key("CharaChip/Disguise.png"));
    assert_eq!(*warnings.borrow(), Vec::<String>::new());
}

#[test]
fn the_overlay_sheets_of_the_characters_are_loaded() {
    let sheets = [
        "CharaChip/EventLayer.png",
        "CharaChip/HeroLayer.png",
        "CharaChip/FollowerLayer.png",
    ];
    let (mut host, warnings) = host_with_sheets(&sheets);
    host.events.actors[0].set_overlay_layer(-1, sheets[0]);
    host.events.hero.set_overlay_layer(2, sheets[1]);
    host.events
        .follower_actor_mut(0)
        .expect("the first follower slot")
        .set_overlay_layer(1, sheets[2]);
    host.load_event_sheets();
    for sheet in sheets {
        assert!(host.event_textures.contains_key(sheet), "{sheet}");
    }
    assert!(host.missing_sprites().is_empty());
    assert_eq!(*warnings.borrow(), Vec::<String>::new());
}

#[test]
fn a_missing_character_sheet_is_recorded_and_reported_once() {
    let (mut host, warnings) = host_with_sheets(&[]);
    host.events.actors[0].sprite = Some("CharaChip/Nope.png".to_owned());
    host.step();
    host.step();
    assert_eq!(
        *warnings.borrow(),
        ["character sprite \"CharaChip/Nope.png\" not found"]
    );
    assert!(host.missing_sprites().contains("CharaChip/Nope.png"));
    assert!(!host.event_textures.contains_key("CharaChip/Nope.png"));
}

#[test]
fn a_page_graphic_the_map_load_missed_is_reported() {
    use wolf_parsers::WolfString;
    let (mut host, warnings) = host_with_sheets(&[]);
    host.map.events[0].pages[0].graphic_name = WolfString::new("CharaChip/Gone.png");
    host.step();
    assert_eq!(
        *warnings.borrow(),
        ["character sprite \"CharaChip/Gone.png\" not found"]
    );
    assert!(host.missing_sprites().contains("CharaChip/Gone.png"));
}

#[test]
fn transfers_read_maps_from_the_files() {
    let mut files = MemoryFiles::new();
    let blank = std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../wolf-parsers/tests/fixtures/blank_project/Data/MapData/Courtyard.mps"),
    )
    .unwrap();
    files.insert("MapData/Map007.mps", blank);
    let mut game = AssetLoader::load_from(None);
    game.files = Some(Arc::new(files));
    let mut host = EngineHost::new(game);
    assert_eq!(host.transfer(7, 3, 4), Ok(()));
    assert_eq!((host.player.tile_x, host.player.tile_y), (3, 4));
    assert_eq!(host.events.map_id, 7);
    assert_eq!(
        host.transfer(8, 0, 0),
        Err(TransferError::MapNotFound { map_id: 8 })
    );
}

fn host_with_blank_map_007() -> EngineHost {
    let mut files = MemoryFiles::new();
    let blank = std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../wolf-parsers/tests/fixtures/blank_project/Data/MapData/Courtyard.mps"),
    )
    .unwrap();
    files.insert("MapData/Map007.mps", blank);
    let mut game = AssetLoader::load_from(None);
    game.files = Some(Arc::new(files));
    EngineHost::new(game)
}

#[test]
fn a_return_to_the_title_from_the_title_map_reads_that_map_again() {
    let blank = std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../wolf-parsers/tests/fixtures/blank_project/Data/MapData/Courtyard.mps"),
    )
    .unwrap();
    let mut files = MemoryFiles::new();
    files.insert("MapData/Map007.mps", blank);
    let in_the_file = AssetLoader::load_map_by_id(&files, 7).unwrap();
    let mut game = AssetLoader::load_from(None);
    game.files = Some(Arc::new(files));
    game.map_id = Some(7);
    let mut host = EngineHost::new(game);
    // The map shown is map 7 as events left it, which is not what its file holds.
    assert_eq!(host.events.map_id, 7);
    assert_ne!(host.map, in_the_file);
    host.return_to_title();
    assert_eq!(host.events.map_id, 7);
    assert_eq!(host.map, in_the_file);
    assert!(host.faults().is_empty(), "{:?}", host.faults());
}

#[test]
fn cross_map_transfer_drops_queued_chip_overwrites_and_tileset_request() {
    use wolf_core::map_edit::ChipOverwrite;
    let mut host = host_with_blank_map_007();
    assert_ne!(host.events.map_id, 7);
    host.events.world.map_chip_overwrites.push(ChipOverwrite {
        layer: 1,
        x: 1,
        y: 1,
        width: 1,
        height: 1,
        tile: 7,
    });
    host.events.world.tileset_request = Some(host.map.tileset_id + 5);
    assert_eq!(host.transfer(7, 3, 4), Ok(()));
    let before = host.map.tiles.clone();
    let tileset = host.map.tileset_id;
    assert!(host.events.world.map_chip_overwrites.is_empty());
    assert_eq!(host.events.world.tileset_request, None);
    host.step();
    assert_eq!(host.map.tiles, before, "no stale edit on the new map");
    assert_eq!(host.map.tileset_id, tileset);
}

#[test]
fn cross_map_transfer_resets_an_unlocked_screen_scroll_offset() {
    use wolf_core::screen::SCROLL_INSTANT;
    let mut host = host_with_blank_map_007();
    host.extend_aspect = None;
    host.framebuffer.width = 320;
    host.framebuffer.height = 240;
    assert_ne!(host.events.map_id, 7);
    host.events
        .world
        .screen_scroll
        .scroll_by(0, -80, SCROLL_INSTANT);
    assert!(!host.events.world.screen_scroll.is_locked());
    assert_eq!(host.transfer(7, 3, 4), Ok(()));
    assert_eq!(host.events.world.screen_scroll.offset(), (0, 0));
    assert_eq!(host.camera.y, 0.0, "no black bar above the new map");
}

#[test]
fn same_map_transfer_keeps_queued_chip_overwrites() {
    use wolf_core::map_edit::ChipOverwrite;
    let mut host = host_with_blank_map_007();
    assert_eq!(host.transfer(7, 3, 4), Ok(()));
    host.events.world.map_chip_overwrites.push(ChipOverwrite {
        layer: 1,
        x: 1,
        y: 1,
        width: 1,
        height: 1,
        tile: 7,
    });
    assert_eq!(host.transfer(7, 5, 5), Ok(()));
    assert_eq!(host.events.world.map_chip_overwrites.len(), 1);
    host.step();
    assert!(
        host.events.world.map_chip_overwrites.is_empty(),
        "applied on the same map"
    );
}

#[test]
fn fonts_of_the_data_folder_fill_the_slots_game_dat_names() {
    use crate::assets::GameFonts;
    use wolf_render::test_font::synthetic_font;
    let mut files = MemoryFiles::new();
    files.insert("Custom.ttf", synthetic_font("Custom Sans"));
    files.insert("Bold.otf", synthetic_font("Custom Bold"));
    let mut game = AssetLoader::load_from(None);
    game.files = Some(Arc::new(files));
    game.fonts = GameFonts {
        base_size: 20,
        names: ["Custom Sans", "Custom Bold", "Not Installed", ""].map(str::to_owned),
    };
    let host = EngineHost::new(game);
    let fonts = host.fonts.borrow();
    assert_eq!(fonts.base_size(), 20);
    assert_eq!(fonts.loaded_slots(), [0, 1]);
    assert_eq!(fonts.font_name(1), Some("Custom Bold"));
    assert_eq!(host.font_name(2), "Not Installed");
    assert_eq!(host.font_name(9), "");
}

#[test]
fn games_start_at_the_default_base_size_without_fonts() {
    let host = EngineHost::new(AssetLoader::load_from(None));
    assert_eq!(host.fonts.borrow().base_size(), 16);
    assert!(host.fonts.borrow().loaded_slots().is_empty());
}

#[test]
fn the_line_break_follows_system_variable_158() {
    use wolf_core::system_info::LineSpacing;
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    host.fonts
        .borrow_mut()
        .set_line_spacing(LineSpacing::GameDat {
            tile: 16,
            legacy: false,
        });
    let break_px = |host: &EngineHost| {
        let fonts = host.fonts.borrow();
        fonts.line_spacing_px(fonts.message_line_spacing(2), 2)
    };
    host.events
        .world
        .variables
        .system
        .insert(SYSTEM_LINE_SPACING, 3);
    host.step();
    assert_eq!(break_px(&host), 6, "trunc(4 * 3 / 2)");
    // Whatever sets the variable (events cannot: it is read-only to them),
    // the next break moves by the new amount.
    host.events
        .world
        .variables
        .system
        .insert(SYSTEM_LINE_SPACING, 5);
    host.render();
    assert_eq!(break_px(&host), 10, "trunc(4 * 5 / 2)");
}

#[test]
fn the_letter_spacing_follows_system_variable_157() {
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    host.events
        .world
        .variables
        .system
        .insert(SYSTEM_LETTER_SPACING, -6);
    host.step();
    assert_eq!(host.fonts.borrow().default_letter_spacing_px(2), -6);
}

/// A host with the mouse allowed on windows, two choices open.
fn mouse_choices() -> EngineHost {
    choices_open(&["Full recovery", "Do nothing"])
}

/// A host with the mouse allowed on windows and the choices `texts` open.
fn choices_open(texts: &[&str]) -> EngineHost {
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    let choices = EventCommand {
        command_type: 102,
        int_args: vec![0x10 | i32::try_from(texts.len()).unwrap()],
        branch_depth: 0,
        str_args: texts.iter().map(|text| WolfString::new(*text)).collect(),
        route: None,
    };
    let end = EventCommand {
        command_type: 499,
        int_args: Vec::new(),
        branch_depth: 0,
        str_args: Vec::new(),
        route: None,
    };
    let scope = wolf_core::EventScope {
        map_id: 1,
        event_id: wolf_core::NO_MAP_EVENT,
    };
    host.events.interpreter.start(scope, &[choices, end]);
    host.events
        .world
        .variables
        .system
        .insert(wolf_core::system_info::SYSTEM_ALLOW_MOUSE_ON_WINDOWS, 1);
    step_past_choice_opening(&mut host);
    assert!(host.events.interpreter.choices().is_some());
    host
}

/// The step that opens a choice window and the four after it, which read no input.
fn step_past_choice_opening(host: &mut EngineHost) {
    for _ in 0..5 {
        host.step();
    }
}

/// The point in the middle of shown row `row` of the choice window.
fn row_center(host: &EngineHost, row: usize) -> (i32, i32) {
    let hit = host.choice_hit_layout().expect("a choice window is open");
    let row = hit.rows[row];
    let margin_y = host.system_var(SYSTEM_CHOICE_MARGIN_Y);
    (
        hit.x + hit.width / 2,
        hit.y + margin_y + row.offset + row.height / 2,
    )
}

fn mouse_at((x, y): (i32, i32), left: bool) -> InputSnapshot {
    InputSnapshot {
        mouse: wolf_core::input::MouseState {
            x,
            y,
            left,
            ..wolf_core::input::MouseState::NONE
        },
        ..InputSnapshot::default()
    }
}

#[test]
fn the_codes_of_a_choice_are_neither_measured_nor_hit() {
    // The v2.0 game's `\c[\self[6]]GALLERY`: the window, the mouse's rows and the width they
    // hit are those of the word alone.
    let coded = choices_open(&["Start", "\\c[2]Load", "\\c[\\self[6]]GALLERY"]);
    let plain = choices_open(&["Start", "Load", "GALLERY"]);
    assert_eq!(coded.choice_hit_layout(), plain.choice_hit_layout());
    let prompt = coded.events.interpreter.choices().unwrap();
    assert_eq!(prompt.options, ["Start", "Load", "GALLERY"]);
}

#[test]
fn a_choice_row_is_drawn_in_the_color_its_code_names() {
    let red = Color::rgb(255, 0, 0);
    let mut host = choices_open(&["\\c[1]Aaa", "Bbb"]);
    host.window_skin.text_colors = vec![Color::WHITE, red];
    host.render();
    let hit = host.choice_hit_layout().unwrap();
    let margin_y = host.system_var(SYSTEM_CHOICE_MARGIN_Y);
    let fb = host.presentation();
    let count = |row: usize, color: Color| {
        let top = u32::try_from(hit.y + margin_y + hit.rows[row].offset).unwrap();
        let height = u32::try_from(hit.rows[row].height).unwrap();
        (top..top + height)
            .flat_map(|y| (0..fb.width).map(move |x| (x, y)))
            .filter(|&(x, y)| fb.get_pixel(x, y) == Some(color))
            .count()
    };
    assert!(count(0, red) > 0, "the first row is red");
    assert_eq!(count(1, red), 0, "the second row is not");
    assert!(count(1, Color::WHITE) > 0, "it is in the default color");
}

#[test]
fn the_mouse_hovers_the_choice_row_it_is_over() {
    let mut host = mouse_choices();
    let second = row_center(&host, 1);
    host.input = mouse_at(second, false);
    host.step();
    assert_eq!(host.events.interpreter.choices().map(|p| p.cursor), Some(1));
    host.input = mouse_at(row_center(&host, 0), false);
    host.step();
    assert_eq!(host.events.interpreter.choices().map(|p| p.cursor), Some(0));
}

#[test]
fn a_click_answers_the_row_under_the_mouse() {
    let mut host = mouse_choices();
    host.input = mouse_at(row_center(&host, 1), true);
    host.step();
    assert_eq!(host.events.interpreter.choices(), None);
}

#[test]
fn the_mouse_is_ignored_while_system_variable_73_is_0() {
    let mut host = mouse_choices();
    host.events
        .world
        .variables
        .system
        .insert(wolf_core::system_info::SYSTEM_ALLOW_MOUSE_ON_WINDOWS, 0);
    host.input = mouse_at(row_center(&host, 1), true);
    host.step();
    assert_eq!(host.events.interpreter.choices().map(|p| p.cursor), Some(0));
}

/// `mouse_choices` for a game that leaves variable 73 at 0, the tap
/// assist on, with a prompt that has a cancel case (`header` 0x32).
fn assisted_choices(header: i32) -> EngineHost {
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    let choices = EventCommand {
        command_type: 102,
        int_args: vec![header],
        branch_depth: 0,
        str_args: vec![
            WolfString::new("Full recovery"),
            WolfString::new("Do nothing"),
        ],
        route: None,
    };
    let end = EventCommand {
        command_type: 499,
        int_args: Vec::new(),
        branch_depth: 0,
        str_args: Vec::new(),
        route: None,
    };
    let scope = wolf_core::EventScope {
        map_id: 1,
        event_id: wolf_core::NO_MAP_EVENT,
    };
    host.events.interpreter.start(scope, &[choices, end]);
    host.tap_assist = true;
    step_past_choice_opening(&mut host);
    assert!(host.events.interpreter.choices().is_some());
    host
}

fn cursor(host: &EngineHost) -> Option<usize> {
    host.events
        .interpreter
        .choices()
        .map(|prompt| prompt.cursor)
}

/// A message open and typed out, the tap assist on.
fn assisted_message() -> EngineHost {
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    let message = EventCommand {
        command_type: 101,
        int_args: Vec::new(),
        branch_depth: 0,
        str_args: vec![WolfString::new("Welcome, traveller!")],
        route: None,
    };
    let scope = wolf_core::EventScope {
        map_id: 1,
        event_id: wolf_core::NO_MAP_EVENT,
    };
    host.events.interpreter.start(scope, &[message]);
    host.tap_assist = true;
    for _ in 0..100 {
        host.step();
    }
    assert!(host.events.shown_message().is_some_and(|m| m.is_complete()));
    host
}

fn middle_of_the_message(host: &EngineHost) -> (i32, i32) {
    let (left, top, width, height) = host.message_window_box().expect("a message is shown");
    (left + width / 2, top + height / 2)
}

#[test]
fn a_tap_on_a_choice_row_moves_the_cursor_there_and_confirms() {
    let mut host = assisted_choices(0x32);
    let row = row_center(&host, 1);
    assert!(host.assist_tap(Tap::One(row)));
    assert_eq!(cursor(&host), Some(1), "the cursor is on the tapped row");
    host.step();
    assert_eq!(host.events.interpreter.choices(), None, "answered");
}

#[test]
fn a_tap_outside_the_choice_window_does_nothing() {
    let mut host = assisted_choices(0x32);
    assert!(!host.assist_tap(Tap::One((3, 3))));
    host.step();
    assert_eq!(cursor(&host), Some(0));
}

/// `assisted_choices` with three options, so the cursor has a row above and below.
fn drag_choices(header: i32) -> EngineHost {
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    let choices = EventCommand {
        command_type: 102,
        int_args: vec![header],
        branch_depth: 0,
        str_args: vec![
            WolfString::new("First"),
            WolfString::new("Second"),
            WolfString::new("Third"),
        ],
        route: None,
    };
    let end = EventCommand {
        command_type: 499,
        int_args: Vec::new(),
        branch_depth: 0,
        str_args: Vec::new(),
        route: None,
    };
    let scope = wolf_core::EventScope {
        map_id: 1,
        event_id: wolf_core::NO_MAP_EVENT,
    };
    host.events.interpreter.start(scope, &[choices, end]);
    host.tap_assist = true;
    step_past_choice_opening(&mut host);
    assert!(host.events.interpreter.choices().is_some());
    host
}

/// A finger as a front end feeds it: 3 window pixels to the millimetre and a view that is the
/// game's own size, so a swipe step is 24 game pixels.
struct Finger {
    pointer: PointerInput,
}

impl Finger {
    fn at(host: &mut EngineHost, (x, y): (i32, i32)) -> Self {
        let mut pointer = PointerInput::new();
        pointer.set_pixels_per_mm(3.0);
        let mut finger = Self { pointer };
        finger.pointer.touch_start(1, Self::point(x, y));
        host.assist_drag(&mut finger.pointer);
        finger.frame(host);
        finger
    }

    fn point(x: i32, y: i32) -> Option<crate::pointer::MappedPoint> {
        Some(crate::pointer::MappedPoint {
            position: (x, y),
            inside: true,
        })
    }

    /// One 60 Hz frame: the clock, one tick.
    fn frame(&mut self, host: &mut EngineHost) {
        self.pointer.advance(Duration::from_micros(16_700));
        host.step();
        self.pointer.end_frame();
    }

    /// The finger moves to `to`: one move, one `assist_drag`, one frame.
    fn move_to(&mut self, host: &mut EngineHost, (x, y): (i32, i32)) {
        self.pointer.touch_move(1, Self::point(x, y));
        host.assist_drag(&mut self.pointer);
        self.frame(host);
    }

    /// The finger travels to `to` in steps of at most `px` a frame.
    fn drag_to(&mut self, host: &mut EngineHost, to: (i32, i32), px: i32) {
        let from = self.pointer.dragging().unwrap_or(to);
        let (dx, dy) = (to.0 - from.0, to.1 - from.1);
        let frames = (dx.abs().max(dy.abs()) / px).max(1);
        for frame in 1..=frames {
            self.move_to(
                host,
                (from.0 + dx * frame / frames, from.1 + dy * frame / frames),
            );
        }
    }

    fn lift(&mut self, host: &mut EngineHost) {
        self.pointer.touch_end(1);
        host.assist_drag(&mut self.pointer);
        if let Some(tap) = self.pointer.take_tap() {
            host.assist_tap(tap);
        }
        for _ in 0..8 {
            self.frame(host);
        }
    }
}

/// A point `by` pixels below the last row (negative: above the first) in the window's column.
fn off_the_rows(host: &EngineHost, below: bool, by: i32) -> (i32, i32) {
    let hit = host.choice_hit_layout().expect("a choice window is open");
    let (x, _) = row_center(host, 0);
    let last = hit.rows.last().expect("rows");
    let y = if below {
        hit.y + last.offset + last.height + by
    } else {
        hit.y + hit.rows[0].offset - by
    };
    (x, y)
}

#[test]
fn a_drag_over_the_next_row_moves_the_cursor_and_never_confirms() {
    let mut host = drag_choices(0x33);
    let from = row_center(&host, 0);
    let mut finger = Finger::at(&mut host, from);
    let to = row_center(&host, 1);
    finger.drag_to(&mut host, to, 2);
    assert_eq!(cursor(&host), Some(1), "the cursor follows the finger");
    finger.lift(&mut host);
    assert_eq!(cursor(&host), Some(1), "lifting leaves it");
    assert!(host.events.interpreter.choices().is_some(), "no Confirm");
}

/// A mouse as a desktop or browser front end feeds it: one move or button, one `assist_drag`,
/// one frame.
struct Mouse {
    pointer: PointerInput,
}

impl Mouse {
    fn new() -> Self {
        let mut pointer = PointerInput::new();
        pointer.set_pixels_per_mm(3.0);
        Self { pointer }
    }

    fn frame(&mut self, host: &mut EngineHost) {
        self.pointer.advance(Duration::from_micros(16_700));
        host.step();
        self.pointer.end_frame();
    }

    fn move_to(&mut self, host: &mut EngineHost, (x, y): (i32, i32)) {
        self.pointer.cursor(Finger::point(x, y));
        host.assist_drag(&mut self.pointer);
        self.frame(host);
    }

    fn button(&mut self, host: &mut EngineHost, bit: u16, pressed: bool, at: (i32, i32)) {
        self.pointer.button(bit, pressed, Finger::point(at.0, at.1));
        host.assist_drag(&mut self.pointer);
        if !pressed && let Some(tap) = self.pointer.take_tap() {
            host.assist_tap(tap);
        }
        self.frame(host);
    }

    fn click(&mut self, host: &mut EngineHost, at: (i32, i32)) {
        self.button(host, crate::pointer::POINTER_LEFT, true, at);
        self.button(host, crate::pointer::POINTER_LEFT, false, at);
        for _ in 0..8 {
            self.frame(host);
        }
    }
}

#[test]
fn hovering_the_mouse_over_a_row_moves_the_cursor_silently_and_clicking_confirms_it() {
    let mut host = drag_choices(0x33);
    host.events.take_sounds();
    let mut mouse = Mouse::new();
    let (second, third) = (row_center(&host, 1), row_center(&host, 2));
    mouse.move_to(&mut host, second);
    assert_eq!(cursor(&host), Some(1), "the hovered row is selected");
    mouse.move_to(&mut host, third);
    assert_eq!(cursor(&host), Some(2));
    assert_eq!(host.events.take_sounds(), Vec::new(), "a hover is silent");
    assert_eq!(
        host.take_haptics(),
        0,
        "no finger or button, no haptic tick"
    );
    assert!(host.events.interpreter.choices().is_some(), "no Confirm");
    mouse.move_to(&mut host, second);
    mouse.click(&mut host, second);
    assert_eq!(host.events.interpreter.choices(), None, "the click answers");
}

/// A settings screen no map can be built for, with the mouse hovering over it and the
/// failure recorded.
fn failed_hover() -> (EngineHost, Mouse) {
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    host.touch_navigation = true;
    host.tap_assist = true;
    host.probe_taps = true;
    let scope = wolf_core::EventScope {
        map_id: 1,
        event_id: wolf_core::NO_MAP_EVENT,
    };
    let screen = crate::probe::tests::Screen::value_screen(3);
    host.events.interpreter.start(scope, &screen.commands());
    run(&mut host, 8);
    assert!(host.script_ui_active());
    let mut mouse = Mouse::new();
    for _ in 0..40 {
        mouse.move_to(&mut host, (40, 11));
        if matches!(host.touch_map, TouchMap::Failed { .. }) {
            break;
        }
    }
    assert!(matches!(host.touch_map, TouchMap::Failed { .. }));
    assert!(host.failed_probe_root.is_some(), "the failure is noted");
    (host, mouse)
}

#[test]
fn a_drag_on_a_screen_whose_map_failed_is_a_stepped_swipe() {
    let (mut host, _) = failed_hover();
    run(&mut host, 8);
    // The settings screen's value text, which only Left and Right change.
    let value = |host: &EngineHost| {
        let text = host.events.world.pictures.get(13).expect("the value text");
        format!("{:?}", text.source)
    };
    let blank = value(&host);
    host.take_haptics();
    // Past a tap's slop, short of the first 24 pixel step.
    let mut finger = Finger::at(&mut host, (40, 100));
    finger.move_to(&mut host, (61, 100));
    for _ in 0..40 {
        finger.move_to(&mut host, (61, 100));
    }
    assert!(matches!(host.touch_map, TouchMap::Failed { .. }));
    assert_eq!(host.drag, DragMode::Ignored);
    assert_eq!((value(&host), host.take_haptics()), (blank.clone(), 0));

    finger.drag_to(&mut host, (90, 100), 2);
    run(&mut host, 8);
    let right = value(&host);
    assert_ne!(right, blank, "a drag to the right presses Right");
    assert!(host.take_haptics() > 0);
    finger.drag_to(&mut host, (30, 100), 2);
    run(&mut host, 8);
    let left = value(&host);
    assert!(left != right && left != blank, "and back, Left: {left}");
    assert!(host.take_haptics() > 0);

    // A screen with nothing to choose is not stepped.
    host.touch_map = TouchMap::NothingToChoose {
        screen: ScreenSignature::of(&host.events),
    };
    finger.drag_to(&mut host, (150, 100), 2);
    run(&mut host, 8);
    assert_eq!((value(&host), host.take_haptics()), (left, 0));
    finger.lift(&mut host);
    assert!(host.script_ui_active(), "no Confirm");
}

/// The screen's pictures change kind: the failed map is dropped, as `advance_touch_map` does.
fn drop_the_map(host: &mut EngineHost) {
    host.touch_map = TouchMap::None;
    host.drag = DragMode::Idle;
}

#[test]
fn a_hover_does_not_probe_again_while_the_cooldown_of_a_failed_probe_runs() {
    let (mut host, mut mouse) = failed_hover();
    drop_the_map(&mut host);
    for _ in 0..10 {
        mouse.move_to(&mut host, (40, 11));
        assert!(
            matches!(host.touch_map, TouchMap::None),
            "no probe was started"
        );
        drop_the_map(&mut host);
    }
    // The cooldown runs out, and the next hover probes.
    run(
        &mut host,
        usize::try_from(FAILED_PROBE_COOLDOWN_TICKS).unwrap(),
    );
    assert_eq!(host.failed_probe_root, None);
    mouse.move_to(&mut host, (40, 11));
    assert!(!matches!(host.touch_map, TouchMap::None), "probed again");
}

#[test]
fn a_tap_ends_the_cooldown_of_a_failed_probe_at_once() {
    let (mut host, mut mouse) = failed_hover();
    drop_the_map(&mut host);
    assert!(host.assist_tap(Tap::One((40, 11))));
    assert_eq!(host.failed_probe_root, None);
    mouse.move_to(&mut host, (40, 11));
    assert!(!matches!(host.touch_map, TouchMap::None));
}

#[test]
fn a_key_press_ends_the_cooldown_of_a_failed_probe_at_once() {
    let (mut host, _) = failed_hover();
    host.input.down = true;
    host.step();
    assert_eq!(host.failed_probe_root, None);
}

#[test]
fn a_hover_over_a_screen_with_an_ignored_or_waiting_drag_keeps_its_place() {
    // Not a script screen (the keys are not awaited): the drag's state is kept while the
    // screen is the same one, whichever way it was read.
    for mode in [DragMode::Waiting, DragMode::Ignored] {
        let mut host = EngineHost::new(AssetLoader::load_from(None));
        host.touch_map = TouchMap::Failed {
            screen: ScreenSignature::of(&host.events),
        };
        host.drag = mode;
        let mut mouse = Mouse::new();
        mouse.pointer.cursor(Finger::point(30, 40));
        host.assist_drag(&mut mouse.pointer);
        assert_eq!(host.drag, mode);
        assert_eq!(host.drag_at, Some((30, 40)));
    }
}

#[test]
fn hovering_outside_the_rows_presses_nothing() {
    let mut host = drag_choices(0x33);
    let mut mouse = Mouse::new();
    let first = row_center(&host, 0);
    mouse.move_to(&mut host, first);
    let below = off_the_rows(&host, true, 40);
    let settings = ChoiceHitSettings::of(&host.events.world.variables);
    let hit = host.choice_hit_layout().expect("a choice window is open");
    assert_eq!(hit.option_at(below, settings), None, "below every row");
    for frame in 0..200 {
        mouse.move_to(&mut host, (below.0, below.1 + frame % 20));
    }
    assert_eq!(cursor(&host), Some(0), "stepping by distance is a drag's");
    assert_eq!(host.take_haptics(), 0);
}

#[test]
fn a_pressed_mouse_follows_the_rows_and_a_slide_to_another_row_is_no_click() {
    let mut host = drag_choices(0x33);
    let mut mouse = Mouse::new();
    let (first, third) = (row_center(&host, 0), row_center(&host, 2));
    mouse.button(&mut host, crate::pointer::POINTER_LEFT, true, first);
    let mut at = first;
    while at != third {
        at.1 += (third.1 - at.1).clamp(-2, 2);
        mouse.move_to(&mut host, at);
    }
    assert_eq!(
        cursor(&host),
        Some(2),
        "the cursor follows the pressed mouse"
    );
    assert!(host.take_haptics() >= 1, "a button down ticks");
    mouse.button(&mut host, crate::pointer::POINTER_LEFT, false, third);
    for _ in 0..8 {
        mouse.frame(&mut host);
    }
    assert_eq!(cursor(&host), Some(2), "lifting leaves it");
    assert!(host.events.interpreter.choices().is_some(), "no Confirm");
}

#[test]
fn a_press_that_slides_from_a_row_to_the_next_inside_the_slop_selects_it_without_a_tap() {
    let mut host = drag_choices(0x33);
    let hit = host.choice_hit_layout().expect("a choice window is open");
    let margin_y = host.system_var(SYSTEM_CHOICE_MARGIN_Y);
    let x = hit.x + hit.width / 2;
    let row_top = |row: usize| hit.y + margin_y + hit.rows[row].offset;
    let bottom_of_first = (x, row_top(0) + hit.rows[0].height - 1);
    let top_of_second = (x, row_top(1));
    assert!(
        top_of_second.1 - bottom_of_first.1 <= crate::pointer::TAP_SLOP,
        "the two points are one tap's wander apart"
    );
    let mut finger = Finger::at(&mut host, bottom_of_first);
    assert_eq!(cursor(&host), Some(0));
    finger.move_to(&mut host, top_of_second);
    assert_eq!(cursor(&host), Some(1), "the slide selects the new row");
    finger.lift(&mut host);
    assert_eq!(cursor(&host), Some(1));
    assert!(
        host.events.interpreter.choices().is_some(),
        "lifting after a slide confirms nothing"
    );
}

#[test]
fn touching_down_on_a_row_selects_it_before_the_finger_has_dragged_a_slop_and_lifting_confirms() {
    let mut host = drag_choices(0x33);
    let third = row_center(&host, 2);
    let mut finger = Finger::at(&mut host, third);
    assert_eq!(cursor(&host), Some(2), "selected on touch-down");
    assert_eq!(host.take_haptics(), 1, "one tick for the move");
    finger.lift(&mut host);
    assert_eq!(
        host.events.interpreter.choices(),
        None,
        "a tap on the row answers"
    );
}

#[test]
fn a_drag_over_a_row_plays_no_cursor_sound() {
    let mut host = drag_choices(0x33);
    let from = row_center(&host, 0);
    let mut finger = Finger::at(&mut host, from);
    host.events.take_sounds();
    let to = row_center(&host, 2);
    finger.drag_to(&mut host, to, 2);
    assert_eq!(cursor(&host), Some(2));
    assert_eq!(host.events.take_sounds(), Vec::new(), "a hover is silent");
}

#[test]
fn a_drag_below_the_last_row_presses_nothing() {
    let mut host = drag_choices(0x33);
    let from = row_center(&host, 2);
    let mut finger = Finger::at(&mut host, from);
    let start = off_the_rows(&host, true, 4);
    finger.drag_to(&mut host, start, 2);
    host.take_haptics();
    // 3 s of travel straight down in empty space: a thumb there does not scroll the window.
    for frame in 1..=180 {
        finger.move_to(&mut host, (start.0, start.1 + frame));
        assert_eq!(cursor(&host), Some(2), "frame {frame}");
    }
    for _ in 0..8 {
        finger.frame(&mut host);
    }
    assert_eq!(cursor(&host), Some(2));
    assert_eq!(host.take_haptics(), 0);
}

#[test]
fn a_drag_above_the_first_row_presses_nothing() {
    let mut host = drag_choices(0x33);
    let from = row_center(&host, 0);
    let mut finger = Finger::at(&mut host, from);
    let start = off_the_rows(&host, false, 4);
    finger.drag_to(&mut host, start, 2);
    host.take_haptics();
    for frame in 1..=120 {
        finger.move_to(&mut host, (start.0, start.1 - frame));
        assert_eq!(cursor(&host), Some(0), "frame {frame}");
    }
    for _ in 0..8 {
        finger.frame(&mut host);
    }
    assert_eq!(cursor(&host), Some(0));
    assert_eq!(host.take_haptics(), 0);
}

#[test]
fn a_three_second_up_and_down_drag_never_stops_following() {
    let mut host = drag_choices(0x33);
    let from = row_center(&host, 0);
    let mut finger = Finger::at(&mut host, from);
    let top = off_the_rows(&host, false, crate::pointer::TAP_SLOP);
    let bottom = off_the_rows(&host, true, crate::pointer::TAP_SLOP);
    finger.drag_to(&mut host, top, 2);
    let mut changes = 0;
    let mut last = cursor(&host);
    // Three sweeps of the whole column and back, past 3 s at 60 Hz.
    for _ in 0..3 {
        for target in [bottom, top] {
            let from = finger.pointer.dragging().expect("still dragging");
            let frames = 40;
            for frame in 1..=frames {
                let y = from.1 + (target.1 - from.1) * frame / frames;
                finger.move_to(&mut host, (from.0, y));
                if cursor(&host) != last {
                    changes += 1;
                    last = cursor(&host);
                }
            }
        }
    }
    assert!(finger.pointer.dragging().is_some(), "not a long press");
    assert!(changes >= 12, "the cursor followed all along: {changes}");
    finger.lift(&mut host);
    assert!(host.events.interpreter.choices().is_some(), "no Confirm");
}

#[test]
fn a_drag_that_starts_outside_the_window_snaps_to_the_row_it_enters() {
    let mut host = drag_choices(0x33);
    let mut finger = Finger::at(&mut host, (2, 2));
    let to = row_center(&host, 2);
    finger.drag_to(&mut host, to, 3);
    assert_eq!(cursor(&host), Some(2));
    finger.lift(&mut host);
    assert!(host.events.interpreter.choices().is_some());
}

#[test]
fn horizontal_swipes_press_nothing_on_a_choice_window() {
    let mut host = drag_choices(0x33);
    let start = off_the_rows(&host, true, 60);
    let mut finger = Finger::at(&mut host, start);
    finger.drag_to(&mut host, (start.0 + 150, start.1), 2);
    finger.drag_to(&mut host, (start.0 - 150, start.1), 2);
    finger.lift(&mut host);
    assert_eq!(cursor(&host), Some(0));
    assert_eq!(host.take_haptics(), 0);
}

#[test]
fn the_drag_does_nothing_new_with_the_tap_assist_off_or_the_mouse_on_windows() {
    let mut host = drag_choices(0x33);
    host.tap_assist = false;
    let from = row_center(&host, 0);
    let mut finger = Finger::at(&mut host, from);
    let to = row_center(&host, 2);
    finger.drag_to(&mut host, to, 2);
    let to = off_the_rows(&host, true, 80);
    finger.drag_to(&mut host, to, 2);
    assert_eq!(cursor(&host), Some(0), "tap assist off");

    let mut host = drag_choices(0x33);
    host.events
        .world
        .variables
        .system
        .insert(wolf_core::system_info::SYSTEM_ALLOW_MOUSE_ON_WINDOWS, 1);
    let from = row_center(&host, 0);
    let mut finger = Finger::at(&mut host, from);
    let to = row_center(&host, 2);
    finger.drag_to(&mut host, to, 2);
    let to = off_the_rows(&host, true, 80);
    finger.drag_to(&mut host, to, 2);
    assert_eq!(cursor(&host), Some(0), "variable 73 is 1");
    assert_eq!(host.take_haptics(), 0);
}

#[test]
fn a_haptic_tick_for_each_cursor_change_and_none_for_a_drag_over_the_same_row() {
    let mut host = drag_choices(0x33);
    host.take_haptics();
    let center = row_center(&host, 0);
    let mut finger = Finger::at(&mut host, center);
    finger.drag_to(&mut host, (center.0 + 30, center.1), 2);
    finger.drag_to(&mut host, (center.0 - 30, center.1 + 2), 2);
    assert_eq!(cursor(&host), Some(0));
    assert_eq!(host.take_haptics(), 0, "the same row: nothing changed");
    let to = row_center(&host, 1);
    finger.drag_to(&mut host, to, 2);
    assert_eq!(host.take_haptics(), 1, "one change");
    let to = row_center(&host, 2);
    finger.drag_to(&mut host, to, 2);
    assert_eq!(host.take_haptics(), 1, "another");
}

#[test]
fn a_tap_on_a_row_and_the_two_finger_cancel_work_as_before_the_drag_existed() {
    let mut host = drag_choices(0x33);
    assert!(host.assist_tap(Tap::One(row_center(&host, 1))));
    host.step();
    assert_eq!(host.events.interpreter.choices(), None, "a tap answers");
    let mut host = drag_choices(0x33);
    assert!(host.assist_tap(Tap::Two));
    host.step();
    assert_eq!(host.events.interpreter.choices(), None, "a Cancel answers");
}

/// A corner of the screen well outside the message window.
fn far_from_the_message(host: &EngineHost) -> (i32, i32) {
    let (left, top, width, height) = host.message_window_box().expect("a message is shown");
    let far = (0, 0);
    assert!(
        !((left..left + width).contains(&far.0) && (top..top + height).contains(&far.1)),
        "the corner is off the message"
    );
    far
}

#[test]
fn a_tap_anywhere_closes_a_shown_message() {
    let mut host = assisted_message();
    assert!(host.assist_tap(Tap::One(far_from_the_message(&host))));
    host.step();
    assert_eq!(host.events.shown_message(), None, "closed by the press");
    let mut host = assisted_message();
    assert!(host.assist_tap(Tap::One(middle_of_the_message(&host))));
    host.step();
    assert_eq!(host.events.shown_message(), None, "the box still works");
}

#[test]
fn a_tap_with_no_message_shown_is_the_mouses_alone() {
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    host.tap_assist = true;
    assert!(!host.assist_tap(Tap::One((0, 0))));
    assert_eq!(host.assist_pulse, (false, false));
}

/// A host whose game has one parallel common event, running while V[9] is 0, that reads the
/// mouse's left button (command 123, device 3).
fn mouse_reading_game() -> EngineHost {
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    let read = EventCommand {
        command_type: 123,
        int_args: vec![2_000_000, 0x20310],
        branch_depth: 0,
        str_args: Vec::new(),
        route: None,
    };
    let reader = wolf_parsers::CommonEvent {
        id: 1,
        // Parallel (2), and while the variable equals the value (2).
        condition_flags: 0x22,
        condition_variable: 2_000_009,
        condition_value: 0,
        arg_num_count: 0,
        arg_str_count: 0,
        name: WolfString::new("Reader"),
        commands: vec![read],
        description: WolfString::default(),
        memo: WolfString::default(),
        arg_names: Vec::new(),
        spec_modes: Vec::new(),
        manual_option_strings: Vec::new(),
        manual_option_values: Vec::new(),
        arg_num_default_values: vec![0, 1, 2, 3, 4],
        color: 0,
        cself_names: Vec::new(),
        return_var_name: WolfString::default(),
        return_value: None,
    };
    host.events.world.common_events = wolf_core::CommonEvents::new(&[reader]);
    host
}

/// Lets the game read the mouse (`true`) or not (`false`) from the next tick on.
fn game_reads_mouse(host: &mut EngineHost, reads: bool) {
    let scope = wolf_core::EventScope {
        map_id: host.events.map_id,
        event_id: wolf_core::NO_MAP_EVENT,
    };
    host.events
        .world
        .variables
        .set_int(scope, 2_000_009, i32::from(!reads));
}

/// Presses the left button for one tick, then lets go; whether the host started a tap walk.
fn host_taps(host: &mut EngineHost) -> bool {
    host.input.mouse.left = true;
    host.step();
    let walked = host.tap_ring.take().is_some();
    host.cancel_tap_to_walk();
    host.input.mouse.left = false;
    host.step();
    walked
}

#[test]
fn a_game_that_never_reads_the_mouse_leaves_the_tap_walk_alone() {
    let mut host = mouse_reading_game();
    game_reads_mouse(&mut host, false);
    run(&mut host, 5);
    assert!(!host.events.world.mouse_polled);
    assert!(host_taps(&mut host));
}

/// The tile the tap ring shows after a press at `(x, y)` of the logical screen.
fn tapped_tile(host: &mut EngineHost, x: i32, y: i32) -> Option<(i32, i32)> {
    host.input.mouse.x = x;
    host.input.mouse.y = y;
    host.input.mouse.left = true;
    host.step();
    let ring = host.tap_ring.take();
    host.cancel_tap_to_walk();
    host.input.mouse.left = false;
    host.step();
    let size = i32::try_from(host.tile_size).unwrap();
    ring.map(|ring| {
        let (cx, cy) = ring.center();
        (cx.div_euclid(size), cy.div_euclid(size))
    })
}

#[test]
fn a_tap_over_a_fractional_camera_uses_the_origin_the_map_is_drawn_at() {
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    run(&mut host, 30);
    // The map is drawn from pixel 11; one pixel short of it, the press would fall a tile back.
    host.camera.x = 10.75;
    host.camera.y = 0.0;
    let size = i32::try_from(host.tile_size).unwrap();
    host.input.mouse.x = size * 10 - 11;
    host.input.mouse.y = 250;
    host.input.mouse.left = true;
    let input = host.input;
    host.update_tap_to_walk(&input);
    let ring = host.tap_ring.take().expect("the press starts a walk");
    assert_eq!(ring.center().0.div_euclid(size), 10);
}

#[test]
fn a_tap_walk_inverts_the_map_zoom_before_adding_the_camera() {
    // Map zoom (command 281) scales the map about a center on the screen, so a point of the screen
    // lies on the map at `center + (point - center) * 100 / percent`. At 200 % about (200, 150) the
    // press at (300, 250) is on the map pixel (250, 200) of the screen's own frame.
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    run(&mut host, 30);
    let camera = host.camera.rounded_origin();
    let size = i32::try_from(host.tile_size).unwrap();
    let tile_at = |x: i32, y: i32| {
        (
            (x + camera.0).div_euclid(size),
            (y + camera.1).div_euclid(size),
        )
    };
    assert_eq!(
        tapped_tile(&mut host, 300, 250),
        Some(tile_at(300, 250)),
        "no zoom: the press is the screen pixel"
    );
    host.events.world.map_zoom = wolf_core::screen::MapZoom::from_raw_words([
        200, 200, 150, 150, 200, 200, 0, 0, 200, 150, 200,
    ]);
    assert_eq!(host.events.world.map_zoom.percent(), 200);
    run(&mut host, 1);
    let camera = host.camera.rounded_origin();
    let tile_at = |x: i32, y: i32| {
        (
            (x + camera.0).div_euclid(size),
            (y + camera.1).div_euclid(size),
        )
    };
    assert_eq!(
        tapped_tile(&mut host, 300, 250),
        Some(tile_at(250, 200)),
        "200 % about (200, 150): half the distance from the center"
    );
    // The center itself stays where it is.
    assert_eq!(tapped_tile(&mut host, 200, 150), Some(tile_at(200, 150)));
}

#[test]
fn the_tap_walk_steps_aside_while_a_game_reads_the_mouse_and_returns_after_the_hold() {
    let mut host = mouse_reading_game();
    game_reads_mouse(&mut host, true);
    run(&mut host, 5);
    assert!(host.events.world.mouse_polled);
    assert!(!host_taps(&mut host));
    // The game stops: the hold keeps the walk out for a while...
    game_reads_mouse(&mut host, false);
    run(&mut host, 3);
    assert!(!host.events.world.mouse_polled, "the flag follows the tick");
    run(&mut host, MOUSE_OWNERSHIP_TICKS as usize / 2);
    assert!(!host_taps(&mut host), "still held");
    // ...and then the host's tap walk is back.
    run(&mut host, MOUSE_OWNERSHIP_TICKS as usize);
    assert!(host_taps(&mut host));
}

#[test]
fn a_game_that_reads_the_mouse_every_10th_tick_keeps_the_tap_walk_out() {
    let mut host = mouse_reading_game();
    for tick in 0..300 {
        game_reads_mouse(&mut host, tick % 10 == 0);
        host.step();
        if tick > 100 && tick % 25 == 0 {
            assert!(!host_taps(&mut host), "tick {tick}");
        }
    }
}

#[test]
fn the_reset_history_tells_f12_from_the_title_command() {
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    let history = |host: &EngineHost| {
        let scope = wolf_core::EventScope {
            map_id: 1,
            event_id: wolf_core::NO_MAP_EVENT,
        };
        host.events.world.variables.get_int(scope, 9_000_000 + 120)
    };
    assert_eq!(history(&host), 0, "nothing reset yet");
    host.soft_reset();
    assert_eq!(history(&host), 1, "F12");
    // The title command: command 174 in a started event.
    let scope = wolf_core::EventScope {
        map_id: 1,
        event_id: wolf_core::NO_MAP_EVENT,
    };
    host.events.interpreter.start(
        scope,
        &[EventCommand {
            command_type: wolf_core::interpreter::OPCODE_RETURN_TO_TITLE,
            int_args: Vec::new(),
            branch_depth: 0,
            str_args: Vec::new(),
            route: None,
        }],
    );
    run(&mut host, 2);
    assert_eq!(history(&host), 2, "the title command");
    host.soft_reset();
    assert_eq!(history(&host), 1, "F12 again");
}

#[test]
fn a_return_to_the_title_stops_every_sound() {
    use wolf_core::{AudioRequest, BgmChange};

    #[derive(Clone, Default)]
    struct Stops(Rc<RefCell<Vec<String>>>);
    impl AudioEngine for Stops {
        fn play_sound(&self, _sound: &wolf_core::audio::SoundEffect) {}
        fn play_bgm(&self, _bgm: &wolf_core::audio::BgmTrack) {}
        fn stop_bgm(&self) {
            self.0.borrow_mut().push("music".to_owned());
        }
        fn stop_bgs(&self, channel: i32) {
            self.0.borrow_mut().push(format!("background {channel}"));
        }
        fn stop_sounds(&self, channel: Option<i32>) {
            self.0.borrow_mut().push(format!("effects {channel:?}"));
        }
    }
    let mut host = quiet_host();
    let stops = Stops::default();
    host.set_audio(Box::new(stops.clone()));
    host.mixer.request(
        host.audio.as_ref(),
        AudioRequest::Bgs {
            channel: 1,
            change: BgmChange::Play {
                file: "BGM/Rain.ogg".to_owned(),
                volume: 100,
                pitch: 100,
                fade: 0,
                start: 0,
                loop_start: 0,
                pan: 0,
            },
        },
    );
    stops.0.borrow_mut().clear();
    host.return_to_title();
    let stops = stops.0.borrow();
    for stopped in ["background 1", "effects None"] {
        assert!(stops.iter().any(|s| s == stopped), "{stops:?}");
    }
}

#[test]
fn a_return_to_the_title_puts_the_databases_back() {
    use wolf_core::database::{DbAddress, DbCell, DbKind};
    use wolf_parsers::{DbDataEntry, DbFieldSchema, DbType, DbValueIndex, WolfDatabase};
    let flags = DbType {
        name: WolfString::new("flags"),
        description: WolfString::default(),
        fields: vec![DbFieldSchema {
            name: WolfString::new("seen"),
            field_type: 0,
            unknown1: WolfString::default(),
            string_args: Vec::new(),
            int_args: Vec::new(),
            default_value: 0,
            value_index: DbValueIndex::Int(0),
        }],
        data: vec![DbDataEntry {
            name: WolfString::default(),
            int_values: vec![1],
            string_values: Vec::new(),
        }],
        name_source: 0,
        index_infos: Vec::new(),
    };
    let mut loaded = AssetLoader::load_from(None);
    loaded.databases = wolf_core::Databases::new(
        Some(WolfDatabase {
            is_utf8: true,
            types: vec![flags],
        }),
        None,
        None,
    );
    let mut host = EngineHost::new(loaded);
    let cell = DbAddress {
        type_name: None,
        type_index: 0,
        data_name: None,
        data_index: 0,
        field_name: None,
        field_index: 0,
    };
    let boot = Some(DbCell::Int(1));
    assert_eq!(host.events.world.databases.get(DbKind::User, &cell), boot);
    // Twice: the second return finds what the first one put back.
    for _ in 0..2 {
        let databases = &mut host.events.world.databases;
        assert!(databases.set(DbKind::User, &cell, DbCell::Int(5)));
        databases.dynamic.set("made up", 0, 0, DbCell::Int(1));
        host.soft_reset();
        assert_eq!(host.events.world.databases.get(DbKind::User, &cell), boot);
        assert_eq!(
            host.events.world.databases.dynamic.row_count("made up"),
            None
        );
    }
}

#[test]
fn a_new_game_after_the_title_return_starts_without_a_hold() {
    let mut host = mouse_reading_game();
    game_reads_mouse(&mut host, true);
    run(&mut host, 5);
    host.return_to_title();
    game_reads_mouse(&mut host, false);
    run(&mut host, 3);
    assert!(host_taps(&mut host));
}

#[test]
fn a_tap_anywhere_releases_a_hold() {
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    let message = EventCommand {
        command_type: 101,
        int_args: Vec::new(),
        branch_depth: 0,
        str_args: vec![WolfString::new("Wait\\!for it")],
        route: None,
    };
    let scope = wolf_core::EventScope {
        map_id: 1,
        event_id: wolf_core::NO_MAP_EVENT,
    };
    host.events.interpreter.start(scope, &[message]);
    host.tap_assist = true;
    for _ in 0..60 {
        host.step();
    }
    let held = |host: &EngineHost| {
        host.events
            .shown_message()
            .is_some_and(wolf_core::message::ShownMessage::awaits_confirm)
    };
    assert!(held(&host));
    assert!(host.assist_tap(Tap::One(far_from_the_message(&host))));
    host.step();
    assert!(!held(&host), "released");
}

#[test]
fn a_tap_on_a_message_starts_no_walk_and_the_hero_stays() {
    let mut host = assisted_message();
    let start = (host.player.tile_x, host.player.tile_y);
    // What the front end does with a tap: the mouse press and the assist.
    host.input.mouse = wolf_core::input::MouseState {
        x: 0,
        y: 0,
        left: true,
        ..wolf_core::input::MouseState::default()
    };
    assert!(host.assist_tap(Tap::One((0, 0))));
    host.step();
    host.input.mouse.left = false;
    assert_eq!(host.events.shown_message(), None, "the tap closed it");
    assert!(!host.is_tap_walking(), "no walk from a Confirm tap");
    assert!(!host.events.hero.has_forced_route());
    assert_eq!(host.tap_ring, None);
    for _ in 0..30 {
        host.step();
    }
    assert_eq!((host.player.tile_x, host.player.tile_y), start);
}

#[test]
fn a_two_finger_tap_is_one_cancel_press() {
    let mut host = assisted_choices(0x32);
    assert!(host.assist_tap(Tap::Two));
    host.step();
    assert_eq!(host.events.interpreter.choices(), None, "the cancel case");
    // One press: the next tick has none.
    let mut host = assisted_message();
    assert!(host.assist_tap(Tap::Two));
    host.step();
    assert_eq!(host.events.shown_message(), None);
}

#[test]
fn a_tap_is_nothing_while_variable_73_lets_the_windows_read_the_mouse() {
    let mut host = assisted_choices(0x32);
    host.events
        .world
        .variables
        .system
        .insert(wolf_core::system_info::SYSTEM_ALLOW_MOUSE_ON_WINDOWS, 1);
    assert!(!host.assist_tap(Tap::One(row_center(&host, 1))));
    assert!(!host.assist_tap(Tap::Two));
    host.step();
    assert_eq!(cursor(&host), Some(0));
    let mut host = assisted_message();
    host.events
        .world
        .variables
        .system
        .insert(wolf_core::system_info::SYSTEM_ALLOW_MOUSE_ON_WINDOWS, 1);
    assert!(!host.assist_tap(Tap::One(middle_of_the_message(&host))));
    host.step();
    assert!(host.events.shown_message().is_some());
}

#[test]
fn a_tap_is_nothing_with_the_assist_off() {
    let mut host = assisted_choices(0x32);
    host.tap_assist = false;
    assert!(!host.assist_tap(Tap::One(row_center(&host, 1))));
    assert!(!host.assist_tap(Tap::Two));
    host.step();
    assert_eq!(cursor(&host), Some(0));
    let mut host = assisted_message();
    host.tap_assist = false;
    assert!(!host.assist_tap(Tap::One(middle_of_the_message(&host))));
    host.step();
    assert!(host.events.shown_message().is_some());
}

#[test]
fn a_tap_on_the_message_above_choices_only_releases_a_hold() {
    // "\!" holds the text; the choices wait for it.
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    let message = EventCommand {
        command_type: 101,
        int_args: Vec::new(),
        branch_depth: 0,
        str_args: vec![WolfString::new("Pick\\!one of the two below, please")],
        route: None,
    };
    let choices = EventCommand {
        command_type: 102,
        int_args: vec![0x12],
        branch_depth: 0,
        str_args: vec![WolfString::new("One"), WolfString::new("Two")],
        route: None,
    };
    let scope = wolf_core::EventScope {
        map_id: 1,
        event_id: wolf_core::NO_MAP_EVENT,
    };
    host.events.interpreter.start(scope, &[message, choices]);
    host.tap_assist = true;
    for _ in 0..60 {
        host.step();
    }
    let holding = |host: &EngineHost| {
        host.events
            .shown_message()
            .is_some_and(wolf_core::message::ShownMessage::awaits_confirm)
    };
    assert!(holding(&host));
    // A row is not tappable while the message holds the window.
    assert!(host.assist_tap(Tap::One(middle_of_the_message(&host))));
    host.step();
    assert!(!holding(&host), "released");
    assert!(host.events.interpreter.choices().is_some(), "not answered");
}

#[test]
fn a_drag_does_nothing_while_a_hold_is_above_the_choices() {
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    let message = EventCommand {
        command_type: 101,
        int_args: Vec::new(),
        branch_depth: 0,
        str_args: vec![WolfString::new("Pick\\!one of the three below, please")],
        route: None,
    };
    let choices = EventCommand {
        command_type: 102,
        int_args: vec![0x33],
        branch_depth: 0,
        str_args: vec![
            WolfString::new("One"),
            WolfString::new("Two"),
            WolfString::new("Three"),
        ],
        route: None,
    };
    let scope = wolf_core::EventScope {
        map_id: 1,
        event_id: wolf_core::NO_MAP_EVENT,
    };
    host.events.interpreter.start(scope, &[message, choices]);
    host.tap_assist = true;
    for _ in 0..60 {
        host.step();
    }
    assert!(host.message_awaits_confirm());
    assert!(
        host.events.shown_choices().is_none(),
        "no window at the hold"
    );
    host.take_haptics();
    let mut finger = Finger::at(&mut host, (100, 100));
    finger.drag_to(&mut host, (100, 300), 2);
    finger.lift(&mut host);
    assert!(
        host.message_awaits_confirm(),
        "a drag does not release the hold"
    );
    assert_eq!(cursor(&host), Some(0));
    assert_eq!(host.take_haptics(), 0);
}

#[test]
fn a_drag_with_a_message_and_no_choice_window_is_dropped() {
    let mut host = assisted_message();
    host.take_haptics();
    let mut finger = Finger::at(&mut host, (100, 100));
    finger.drag_to(&mut host, (100, 300), 2);
    finger.lift(&mut host);
    assert_eq!(host.take_haptics(), 0);
    assert!(
        host.events.shown_message().is_some(),
        "a drag is no tap: the message stays"
    );
}

// ---- touch navigation of script screens --------------------------------

/// Command 123 on the basic keys, waiting for a direction, confirm or
/// cancel, into variable `n` of the map's scope.
fn key_wait(n: i32) -> EventCommand {
    EventCommand {
        command_type: 123,
        int_args: vec![2_000_000 + n, 0xB1],
        branch_depth: 0,
        str_args: Vec::new(),
        route: None,
    }
}

fn pressed(host: &EngineHost, n: i32) -> i32 {
    host.events.world.variables.get_int(
        wolf_core::EventScope {
            map_id: 1,
            event_id: wolf_core::NO_MAP_EVENT,
        },
        2_000_000 + n,
    )
}

/// A script screen: eight key waits, each into its own variable, with
/// touch navigation on and one tick run so the first wait is up.
fn script_screen() -> EngineHost {
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    let scope = wolf_core::EventScope {
        map_id: 1,
        event_id: wolf_core::NO_MAP_EVENT,
    };
    let waits: Vec<_> = (0..8).map(key_wait).collect();
    host.events.interpreter.start(scope, &waits);
    host.touch_navigation = true;
    host.step();
    assert!(host.script_ui_active());
    host
}

fn run(host: &mut EngineHost, ticks: usize) {
    for _ in 0..ticks {
        host.step();
    }
}

/// A list of fourteen rows whose cursor stops at the ends, with a tap-select to row 9 made
/// with `ticks` ticks allowed to a call of `step`: the calls it took and the bar's place.
fn tap_select_row_nine(ticks: u32) -> (u32, (i32, i32)) {
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    host.touch_navigation = true;
    host.tap_assist = true;
    host.probe_taps = true;
    host.replay_ticks_per_step = ticks;
    let scope = wolf_core::EventScope {
        map_id: 1,
        event_id: wolf_core::NO_MAP_EVENT,
    };
    let screen = crate::probe::tests::Screen::new(14);
    host.events.interpreter.start(scope, &screen.commands());
    run(&mut host, 8);
    assert!(host.script_ui_active());
    let row = (40, 11 + 12 * 9);
    assert!(host.assist_tap(Tap::One(row)));
    assert!(host.is_probe_replaying(), "nine presses to make");
    let mut calls = 0;
    while host.is_probe_replaying() {
        host.step();
        calls += 1;
        assert!(calls < 1000);
    }
    run(&mut host, 20);
    let bar = host
        .events
        .world
        .pictures
        .get(10)
        .expect("the bar")
        .target();
    assert_eq!(host.take_haptics(), 1, "one tick for the whole path");
    (calls, (bar.x, bar.y))
}

#[test]
fn a_tap_select_nine_rows_down_takes_a_few_calls_and_lands_on_the_row() {
    let (walked, bar) = tap_select_row_nine(1);
    assert_eq!(bar, (40, 11 + 12 * 9));
    let (calls, bar) = tap_select_row_nine(REPLAY_TICKS_PER_STEP);
    assert_eq!(bar, (40, 11 + 12 * 9), "the cursor is on the row");
    // Nine presses are more than one batch and far fewer than one call a tick.
    assert_eq!(calls, walked.div_ceil(REPLAY_TICKS_PER_STEP));
    assert!((2..=4).contains(&calls), "{calls} calls for {walked} ticks");
}

#[test]
fn swipes_on_a_script_screen_press_their_directions_in_order() {
    let mut host = script_screen();
    assert!(host.assist_swipes(&[Swipe::Down, Swipe::Down, Swipe::Right, Swipe::Up]));
    run(&mut host, 12);
    // Numpad codes: 2 down, 6 right, 8 up. The same direction twice is
    // two presses.
    assert_eq!(
        (0..5).map(|n| pressed(&host, n)).collect::<Vec<_>>(),
        [2, 2, 6, 8, 0]
    );
}

#[test]
fn a_tap_on_a_script_screen_is_one_confirm_and_two_fingers_are_cancel() {
    let mut host = script_screen();
    assert!(host.assist_tap(Tap::One((100, 100))));
    run(&mut host, 3);
    assert!(host.assist_tap(Tap::Two));
    run(&mut host, 3);
    assert_eq!(
        (pressed(&host, 0), pressed(&host, 1), pressed(&host, 2)),
        (10, 11, 0)
    );
}

#[test]
fn a_tap_on_a_script_screen_starts_no_tap_walk() {
    let mut host = script_screen();
    host.tap_assist = true;
    host.input.mouse = wolf_core::MouseState {
        x: 120,
        y: 90,
        left: true,
        ..wolf_core::MouseState::default()
    };
    assert!(host.assist_tap(Tap::One((120, 90))));
    run(&mut host, 3);
    assert!(!host.is_tap_walking());
    assert_eq!(pressed(&host, 0), 10);
}

#[test]
fn navigation_does_nothing_with_the_option_off() {
    let mut host = script_screen();
    host.touch_navigation = false;
    host.tap_assist = true;
    assert!(!host.script_ui_active());
    assert!(!host.assist_swipes(&[Swipe::Down]));
    assert!(!host.assist_tap(Tap::One((100, 100))));
    // The two-finger Cancel belongs to the tap assist (P3), not to this
    // option.
    host.tap_assist = false;
    assert!(!host.assist_tap(Tap::Two));
    run(&mut host, 6);
    assert_eq!(pressed(&host, 0), 0, "nothing answered the wait");
}

#[test]
fn a_game_that_polls_the_mouse_keeps_its_clicks_from_the_script_screen_assist() {
    // A game that reads the basic keys and the mouse has its own buttons: a tap
    // must not become a Confirm over their clicks.
    let mut host = script_screen();
    host.tap_assist = true;
    host.events.world.mouse_polled = true;
    assert!(!host.script_ui_active());
    assert!(!host.assist_tap(Tap::One((100, 100))));
    assert_eq!(host.assist_pulse, (false, false));
    // The hold outlasts the last read...
    host.events.world.mouse_polled = false;
    host.mouse_hold = MOUSE_OWNERSHIP_TICKS;
    assert!(!host.script_ui_active());
    assert!(!host.assist_tap(Tap::One((100, 100))));
    // ...and once it is over the screen is a script screen again.
    host.mouse_hold = 0;
    assert!(host.script_ui_active());
    assert!(host.assist_tap(Tap::One((100, 100))));
}

#[test]
fn navigation_does_nothing_outside_a_script_screen() {
    // The map: no main event, only a parallel event polling the keys.
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    host.touch_navigation = true;
    host.tap_assist = true;
    host.events.world.basic_key_reads.parallel = Some(wolf_core::BasicKeyRead::Polled);
    assert!(!host.script_ui_active());
    assert!(!host.assist_swipes(&[Swipe::Down]));
    assert!(!host.assist_tap(Tap::One((100, 100))));
    host.tap_assist = false;
    assert!(!host.assist_tap(Tap::Two));
    assert_eq!(host.assist_pulse, (false, false));
    assert!(host.swipe_queue.is_empty());
}

#[test]
fn a_message_or_choice_window_is_not_a_script_screen() {
    // The rules of the windows own the tap, whatever was read last.
    let mut host = assisted_message();
    host.touch_navigation = true;
    host.events.world.basic_key_reads.main = Some(wolf_core::BasicKeyRead::Waiting);
    assert!(!host.script_ui_active());
    assert!(!host.assist_swipes(&[Swipe::Down]));
    let mut host = assisted_choices(0x32);
    host.touch_navigation = true;
    host.events.world.basic_key_reads.main = Some(wolf_core::BasicKeyRead::Waiting);
    assert!(!host.script_ui_active());
    assert!(!host.assist_swipes(&[Swipe::Down]));
}

#[test]
fn swipes_not_pressed_when_the_screen_ends_are_dropped() {
    // A press that arrived on the map would walk the hero.
    let mut host = script_screen();
    assert!(host.assist_swipes(&[Swipe::Left, Swipe::Left, Swipe::Left]));
    // The event ends at once: the first wait is answered, the rest are
    // taken away.
    host.events.interpreter = wolf_core::EventInterpreter::new();
    run(&mut host, 2);
    assert!(host.swipe_queue.is_empty());
    assert!(!host.swipe_gap);
}

#[test]
fn windows_start_their_text_at_system_variable_8() {
    // `Game.dat`'s base font size (20) is not what windows use: they
    // read system variable 8, 12 on the default 320 x 240 screen, as
    // events set it.
    let mut game = AssetLoader::load_from(None);
    game.fonts.base_size = 20;
    let mut host = EngineHost::new(game);
    assert_eq!(host.fonts.borrow().base_size(), 20);
    host.render_windows();
    assert_eq!(host.fonts.borrow().base_size(), 12);
    host.events
        .world
        .variables
        .system
        .insert(SYSTEM_BASE_FONT_SIZE, 22);
    host.render_windows();
    assert_eq!(host.fonts.borrow().base_size(), 22);
}

#[test]
fn pictures_start_their_text_at_system_variable_8_before_any_window_is_drawn() {
    // A 320 x 240 game: `Game.dat` says 16, system variable 8 says 12. The
    // pictures are drawn without `render_windows` having run first.
    let mut game = AssetLoader::load_from(None);
    game.fonts.base_size = 16;
    let mut host = EngineHost::new(game);
    assert_eq!(host.fonts.borrow().base_size(), 16);
    assert_eq!(host.system_var(SYSTEM_BASE_FONT_SIZE), 12);
    host.render_late_pictures();
    assert_eq!(host.fonts.borrow().base_size(), 12);
    host.events
        .world
        .variables
        .system
        .insert(SYSTEM_BASE_FONT_SIZE, 22);
    host.render_late_pictures();
    assert_eq!(host.fonts.borrow().base_size(), 22);
}

#[test]
fn text_picture_metrics_follow_system_variable_8_without_rendering() {
    // Headless runs step but never render: the picture metrics must still
    // measure at system variable 8, not at `Game.dat`'s base font size.
    use wolf_core::text_codes::{Align, ExpandedText, TextLine};
    let mut game = AssetLoader::load_from(None);
    game.fonts.base_size = 20;
    let mut host = EngineHost::new(game);
    host.step();
    let text = ExpandedText {
        lines: vec![TextLine::plain("Hello", Align::Left)],
        ruby_size: 0,
    };
    let metrics = host.events.world.metrics.get().expect("metrics installed");
    let _ = metrics.text_size(&text);
    assert_eq!(host.fonts.borrow().base_size(), 12);
    host.events
        .world
        .variables
        .system
        .insert(SYSTEM_BASE_FONT_SIZE, 22);
    host.step();
    let metrics = host.events.world.metrics.get().expect("metrics installed");
    let _ = metrics.text_size(&text);
    assert_eq!(host.fonts.borrow().base_size(), 22);
}

#[test]
fn a_small_games_text_picture_border_measures_in_its_2x_screen_pixels() {
    // Game.exe draws a 320 x 240 game's text on its 2x surface, where `\E` is a 1-pixel
    // border: command 124 reads 1 logical pixel more per glyph there, 2 in a 640 x 480 game
    //, however the host shows the game.
    use wolf_core::text_codes::expand;
    let widen = |(width, height): (u32, u32)| {
        let mut game = AssetLoader::load_from(None);
        (game.resolution_width, game.resolution_height) = (width, height);
        let mut host = EngineHost::new(game);
        host.step();
        let metrics = host.events.world.metrics.get().expect("metrics installed");
        let width = |raw: &str| metrics.text_size(&expand(raw, |_, _| None)).0;
        width("\\EWWWW") - width("WWWW")
    };
    assert_eq!(native_text_scale(320, 240), 2);
    assert_eq!(native_text_scale(320, 241), 1);
    assert_eq!(native_text_scale(640, 480), 1);
    assert_eq!(widen((320, 240)), 4);
    assert_eq!(widen((640, 480)), 8);
}

#[test]
fn text_picture_measures_at_system_variable_8_written_in_the_same_tick() {
    // One event writes system variable 8 (121), shows a text picture (150)
    // and reads its width and height (124) in a single tick: the metrics
    // must follow the value just written, not the one the tick began with.
    fn command(command_type: u32, int_args: Vec<i32>, text: &str) -> EventCommand {
        EventCommand {
            command_type,
            int_args,
            branch_depth: 0,
            str_args: if text.is_empty() {
                Vec::new()
            } else {
                vec![WolfString::new(text)]
            },
            route: None,
        }
    }
    let scope = wolf_core::EventScope {
        map_id: 1,
        event_id: wolf_core::NO_MAP_EVENT,
    };
    let show_and_measure = || {
        vec![
            command(150, vec![0x20, 1], "Hello World"),
            command(124, vec![2_000_000, 0x4000, 1, 2], ""),
            command(124, vec![2_000_001, 0x4000, 1, 3], ""),
        ]
    };
    let size_of = |host: &EngineHost| {
        let get = |n| host.events.world.variables.get_int(scope, 2_000_000 + n);
        (get(0), get(1))
    };
    let new_host = || {
        let mut game = AssetLoader::load_from(None);
        game.fonts.base_size = 20;
        EngineHost::new(game)
    };

    // The reference at the default size (12) and at 30, set before the tick.
    let mut small = new_host();
    small.events.interpreter.start(scope, &show_and_measure());
    small.step();
    let mut large = new_host();
    large
        .events
        .world
        .variables
        .system
        .insert(SYSTEM_BASE_FONT_SIZE, 30);
    large.events.interpreter.start(scope, &show_and_measure());
    large.step();
    assert_ne!(size_of(&small), size_of(&large), "the sizes must differ");

    // Written in the same tick, ahead of the show and the reads.
    let mut same_tick = new_host();
    let mut commands = vec![command(121, vec![9_000_008, 30, 0, 0x04], "")];
    commands.extend(show_and_measure());
    same_tick.events.interpreter.start(scope, &commands);
    same_tick.step();
    assert_eq!(size_of(&same_tick), size_of(&large));
}

#[test]
fn set_font_replaces_a_slot_and_warns_about_bad_bytes() {
    use wolf_render::test_font::synthetic_font;
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    let warnings = Rc::new(RefCell::new(Vec::new()));
    let sink = warnings.clone();
    host.set_warning_sink(Box::new(move |message| {
        sink.borrow_mut().push(message.to_owned());
    }));
    host.set_font(2, &synthetic_font("Injected"));
    assert_eq!(host.fonts.borrow().font_name(2), Some("Injected"));
    host.set_font(7, &synthetic_font("Injected"));
    host.set_font(0, b"junk");
    let warnings = warnings.borrow();
    assert_eq!(warnings.len(), 2, "{warnings:?}");
    assert!(
        warnings[0].starts_with("font slot 7 not loaded"),
        "{warnings:?}"
    );
    assert!(
        warnings[1].starts_with("font slot 0 not loaded"),
        "{warnings:?}"
    );
}

#[test]
fn the_scene_is_upscaled_and_the_ui_drawn_at_presentation_size() {
    let mut host = assisted_message();
    host.render();
    assert_eq!(
        host.presentation(),
        &host.framebuffer,
        "no upscale by default"
    );

    host.use_high_res_ui();
    host.render();
    let (left, top, width, height) = host.message_window_box().expect("a message is shown");
    let (scene, shown) = (&host.framebuffer, host.presentation());
    assert_eq!((scene.width, scene.height), (320, 240));
    assert_eq!((shown.width, shown.height), (640, 480));
    let is_enlarged = |x: u32, y: u32| {
        let pixel = scene.get_pixel(x, y);
        [(0, 0), (1, 0), (0, 1), (1, 1)]
            .iter()
            .all(|(dx, dy)| shown.get_pixel(2 * x + dx, 2 * y + dy) == pixel)
    };
    // Away from the message window the scene is enlarged 2x, nearest neighbor.
    let (right, bottom) = (left + width, top + height);
    let outside = |x: i32, y: i32| x < left || x >= right || y < top || y >= bottom;
    for (x, y) in [(0, 0), (160, 2), (319, 3), (319, 239)] {
        assert!(outside(x, y), "({x}, {y}) is under the window");
        assert!(
            is_enlarged(x.unsigned_abs(), y.unsigned_abs()),
            "({x}, {y})"
        );
    }
    // The window is drawn over the enlarged scene at presentation
    // resolution: its text is finer than 2 x 2 blocks of the scene.
    let finer = (top..bottom)
        .any(|y| (left..right).any(|x| !is_enlarged(x.unsigned_abs(), y.unsigned_abs())));
    assert!(
        finer,
        "the message window is not drawn at presentation size"
    );
}

/// Shows a 4 x 4 white square picture at (5, 5).
fn show_square(host: &mut EngineHost) {
    show_square_as(host, 1);
}

/// [`show_square`] as picture `id`.
fn show_square_as(host: &mut EngineHost, id: i32) {
    use wolf_core::picture::{PictureAction, PictureChange, PictureCommand, PictureSource};
    host.events.world.pictures.apply(PictureCommand {
        ids: (id, id),
        delay: 0,
        action: PictureAction::Show {
            source: PictureSource::Window {
                file: "<SQUARE>".to_owned(),
                width: 4,
                height: 4,
            },
            change: PictureChange {
                x: Some(5),
                y: Some(5),
                ..PictureChange::default()
            },
        },
    });
}

#[test]
fn pictures_are_drawn_on_the_presentation_at_its_scale() {
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    host.use_high_res_ui();
    show_square(&mut host);
    host.render();
    let white = Some(Color::WHITE);
    let shown = host.presentation();
    assert_eq!((shown.width, shown.height), (640, 480));
    // 10..18 on the 2x surface, not the 5..9 enlarged afterwards from a
    // scene that held them.
    assert_eq!(shown.get_pixel(10, 10), white);
    assert_eq!(shown.get_pixel(17, 17), white);
    assert_ne!(shown.get_pixel(18, 10), white);
    assert_ne!(host.framebuffer.get_pixel(6, 6), white, "not in the scene");

    let mut plain = EngineHost::new(AssetLoader::load_from(None));
    show_square(&mut plain);
    plain.render();
    assert_eq!(plain.presentation().get_pixel(5, 5), white);
    assert_ne!(plain.presentation().get_pixel(9, 5), white);
}

/// A full-screen white picture `id`.
fn show_screen_picture(host: &mut EngineHost, id: i32) {
    use wolf_core::picture::{PictureAction, PictureChange, PictureCommand, PictureSource};
    host.events.world.pictures.apply(PictureCommand {
        ids: (id, id),
        delay: 0,
        action: PictureAction::Show {
            source: PictureSource::Window {
                file: "<SQUARE>".to_owned(),
                width: 320,
                height: 240,
            },
            change: PictureChange {
                x: Some(0),
                y: Some(0),
                ..PictureChange::default()
            },
        },
    });
}

/// Whether any pixel of the frame shown is not the white picture's.
fn shows_scene_through(host: &EngineHost) -> bool {
    let shown = host.presentation();
    (0..shown.height).any(|y| (0..shown.width).any(|x| shown.get_pixel(x, y) != Some(Color::WHITE)))
}

#[test]
fn the_legacy_order_draws_negative_pictures_under_the_hero() {
    // An opaque -1 picture over the whole screen: the hero, drawn after
    // it, shows; one behind the ground is covered by the
    // opaque tiles. The default order covers it all, and so does a
    // picture at 0 or 100000 in either order.
    for (order, id, hero_shows) in [
        (PictureOrder::Legacy, -1, true),
        (PictureOrder::Legacy, -100_000, true),
        (PictureOrder::AfterScene, -1, false),
        (PictureOrder::Legacy, 0, false),
        (PictureOrder::Legacy, 100_000, false),
        // The pictures from 100,000 are drawn after the windows in the
        // Ver 2 order as well: the loading screen (799901) and the
        // battle scenes of the Basic System are made of them.
        (PictureOrder::AfterScene, 0, false),
        (PictureOrder::AfterScene, 100_000, false),
        (PictureOrder::AfterScene, 799_901, false),
    ] {
        let mut host = EngineHost::new(AssetLoader::load_from(None));
        host.picture_order = order;
        show_screen_picture(&mut host, id);
        host.render();
        assert_eq!(
            shows_scene_through(&host),
            hero_shows,
            "{order:?} picture {id}"
        );
    }
}

#[test]
fn a_game_takes_the_picture_order_of_its_target() {
    let mut loaded = AssetLoader::load_from(None);
    assert_eq!(
        EngineHost::new(loaded.clone()).picture_order,
        PictureOrder::AfterScene
    );
    let mut measured = loaded.clone();
    measured.title = crate::target::STAND_IN_TITLE.to_owned();
    assert!(!measured.system_info.legacy_windows);
    assert_eq!(
        EngineHost::new(measured).picture_order,
        PictureOrder::Legacy
    );
    let mut v2 = loaded.clone();
    // A v2.x game's `Game.dat` stops short of settings byte 35: its negative pictures are
    // under the characters (a background picture is behind the characters).
    v2.system_info.short_settings = true;
    let host = EngineHost::new(v2);
    assert_eq!(host.picture_order, PictureOrder::Legacy);
    assert_eq!(
        host.picture_order.slot_of(-100),
        wolf_render::PictureSlot::OverGround
    );
    loaded.system_info = loaded.system_info.with_legacy_windows(true);
    assert_eq!(EngineHost::new(loaded).picture_order, PictureOrder::Legacy);
}

#[test]
fn the_map_zoom_does_not_scale_pictures() {
    // 200 % around (0, 0): the 4 x 4 square at (5, 5) keeps its rect,
    // drawn after the scene or inside it.
    for (order, id) in [
        (PictureOrder::AfterScene, 1),
        (PictureOrder::Legacy, 1),
        (PictureOrder::Legacy, -1),
    ] {
        let mut host = EngineHost::new(AssetLoader::load_from(None));
        host.picture_order = order;
        host.events.world.map_zoom.change(0, 0, 200, 0);
        assert_eq!(host.events.world.map_zoom.percent(), 200);
        show_square_as(&mut host, id);
        host.render();
        let white = Some(Color::WHITE);
        let shown = host.presentation();
        assert_eq!(shown.get_pixel(5, 5), white, "{order:?} {id}");
        assert_eq!(shown.get_pixel(8, 8), white, "{order:?} {id}");
        assert_ne!(shown.get_pixel(9, 5), white, "{order:?} {id}: not enlarged");
        assert_ne!(shown.get_pixel(5, 9), white, "{order:?} {id}: not enlarged");
    }
}

/// The distinct colors of the presentation frame.
fn distinct_colors(host: &EngineHost) -> std::collections::HashSet<[u8; 4]> {
    let shown = host.presentation();
    (0..shown.height)
        .flat_map(|y| (0..shown.width).map(move |x| (x, y)))
        .filter_map(|(x, y)| shown.get_pixel(x, y))
        .map(|c| [c.r, c.g, c.b, c.a])
        .collect()
}

#[test]
fn system_variable_122_picks_the_map_zoom_filter() {
    // A hero sheet whose frames are black on the left and white on the right, zoomed 300 %
    // over a red clear color: nearest adds no color beyond the unzoomed scene's palette,
    // bilinear adds blends at the edges.
    let sheet = |_: ()| {
        let pixels = (0..96 * 128)
            .map(|i| {
                if i % 32 < 16 {
                    Color::BLACK
                } else {
                    Color::WHITE
                }
            })
            .collect();
        Texture::from_rgba(96, 128, pixels).unwrap()
    };
    let colors = |smooth: i32, percent: i32| {
        let mut host = host_with_a_parallel_event();
        host.clear_color = Color::RED;
        host.player_texture = Some(sheet(()));
        host.events
            .world
            .variables
            .system
            .insert(SYSTEM_MAP_ZOOM_SMOOTH, smooth);
        host.events.world.map_zoom.change(160, 120, percent, 0);
        host.step();
        host.render();
        distinct_colors(&host)
    };
    let baseline = colors(0, 100);
    let nearest = colors(0, 300);
    assert!(nearest.contains(&[0, 0, 0, 255]), "the hero is drawn");
    assert!(
        nearest.is_subset(&baseline),
        "nearest blends nothing: {nearest:?} vs {baseline:?}"
    );
    assert!(
        colors(1, 300).len() > nearest.len(),
        "bilinear blends the hero's edges"
    );
}

#[test]
fn system_variable_123_marks_only_the_pictures_shown_while_it_is_set() {
    use wolf_core::picture::{PictureAction, PictureCommand, PictureSource};
    use wolf_core::system_info::SYSTEM_NEXT_PICTURE_NEAREST;
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    let show = |host: &mut EngineHost, id: i32, flag: i32| {
        host.events
            .world
            .variables
            .system
            .insert(SYSTEM_NEXT_PICTURE_NEAREST, flag);
        // The `Show` picture command (150) reads the variable as the interpreter does.
        host.events.world.pictures.set_next_picture_nearest(
            host.events
                .world
                .variables
                .system_var(SYSTEM_NEXT_PICTURE_NEAREST)
                != 0,
        );
        host.events.world.pictures.apply(PictureCommand {
            ids: (id, id),
            delay: 0,
            action: PictureAction::Show {
                source: PictureSource::Window {
                    file: "<SQUARE>".to_owned(),
                    width: 4,
                    height: 4,
                },
                change: Default::default(),
            },
        });
    };
    let nearest =
        |host: &EngineHost, id: i32| host.events.world.pictures.get(id).unwrap().nearest_scaling;
    show(&mut host, 1, 0);
    show(&mut host, 2, 1);
    assert_eq!((nearest(&host, 1), nearest(&host, 2)), (false, true));
    show(&mut host, 3, 0);
    assert_eq!(
        (nearest(&host, 1), nearest(&host, 2), nearest(&host, 3)),
        (false, true, false),
        "a later show neither changes shown pictures nor keeps the flag"
    );
}

#[test]
fn the_frozen_screen_keeps_the_pictures_at_presentation_size() {
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    host.use_high_res_ui();
    show_square(&mut host);
    host.render();
    host.events.world.screen_transition.frozen = true;
    host.capture_frozen_frame();
    host.events.world.pictures = Default::default();
    host.render();
    let shown = host.presentation();
    assert_eq!((shown.width, shown.height), (640, 480));
    assert_eq!(shown.get_pixel(10, 10), Some(Color::WHITE));
}

#[test]
fn the_text_shadow_variable_darkens_the_text() {
    use wolf_render::test_font::synthetic_font;
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    host.set_font(0, &synthetic_font("Shadowed"));
    host.render();
    assert!(!host.fonts.borrow().text_shadow());
    host.events
        .world
        .variables
        .system
        .insert(SYSTEM_TEXT_SHADOW, 1);
    host.render();
    assert!(host.fonts.borrow().text_shadow());
}

fn paint_diagnostic(host: &EngineHost, width: u32, height: u32) -> Vec<Color> {
    let mut pixels = vec![Color::TRANSPARENT; width as usize * height as usize];
    host.render_diagnostic_overlay(&mut OverlayCanvas::from_slice(width, height, &mut pixels));
    pixels
}

#[test]
fn the_panel_draws_at_window_resolution_and_leaves_the_game_frame_alone() {
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    host.render();
    let plain = host.framebuffer.clone();
    let plain_presentation = host.presentation().clone();
    let blank = vec![Color::TRANSPARENT; 640 * 480];
    assert_eq!(paint_diagnostic(&host, 640, 480), blank, "closed: nothing");

    host.hud.toggle(wolf_render::HudTab::Engine);
    host.render();
    assert_eq!(host.framebuffer, plain, "the game frame stays pristine");
    assert_eq!(*host.presentation(), plain_presentation);
    assert_ne!(
        paint_diagnostic(&host, 640, 480),
        blank,
        "the overlay is drawn"
    );

    host.hud.close();
    assert_eq!(
        paint_diagnostic(&host, 640, 480),
        blank,
        "closing leaves no trace"
    );
}

#[test]
fn the_scroll_extent_follows_the_open_tab() {
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    assert_eq!(host.hud_scroll_extent(), 0, "closed");
    host.hud.toggle(wolf_render::HudTab::Engine);
    assert!(host.hud_scroll_extent() > 0);
    host.hud.toggle(wolf_render::HudTab::Pictures);
    assert_eq!(host.hud_scroll_extent(), 0, "no pictures to list");
}

#[test]
fn the_audio_tab_shows_the_levels_the_front_end_set() {
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    host.hud.toggle(wolf_render::HudTab::Audio);
    let without = paint_diagnostic(&host, 800, 600);
    host.set_audio_levels(
        Some(AudioLevels {
            master: 80,
            bgm: 70,
            se: 60,
        }),
        Some("Built-in".to_owned()),
    );
    assert_ne!(paint_diagnostic(&host, 800, 600), without);
}

#[test]
fn the_frame_rate_is_read_over_half_a_second_of_ticks() {
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    let ms = Duration::from_millis;
    host.record_ticks(ms(0), 1, ms(2));
    host.record_ticks(ms(250), 15, ms(30));
    assert_eq!(host.perf.fps, 0.0, "not yet a whole window");
    host.record_ticks(ms(500), 15, ms(30));
    assert_eq!(host.perf.fps, 62.0, "31 ticks in 0.5 s");
    assert_eq!(host.perf.tick_us, 2000);
    host.record_draw(ms(3));
    assert_eq!(host.perf.draw_us, 3000);
}

#[test]
fn the_tick_and_draw_times_are_seeded_then_averaged_over_half_a_second() {
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    let (ms, us) = (Duration::from_millis, Duration::from_micros);
    // The first samples show as they come.
    host.record_ticks(ms(0), 1, us(100));
    assert_eq!(host.perf.tick_us, 100, "the first tick seeds the reading");
    host.record_draw(us(800));
    assert_eq!(host.perf.draw_us, 800, "and the first draw");
    // Before a window has closed, a new sample still shows as it is.
    host.record_ticks(ms(100), 1, us(300));
    host.record_draw(us(400));
    assert_eq!((host.perf.tick_us, host.perf.draw_us), (300, 400));
    // The window closes: its means are published.
    host.record_ticks(ms(500), 2, us(400));
    assert_eq!(host.perf.tick_us, 200, "800 us over 4 ticks");
    assert_eq!(host.perf.draw_us, 600, "1200 us over 2 draws");
    // Within the next window the samples are only counted: the reading stays still.
    host.record_ticks(ms(600), 1, us(5000));
    host.record_draw(us(9000));
    host.record_draw(us(1000));
    assert_eq!((host.perf.tick_us, host.perf.draw_us), (200, 600));
    // Until that window closes too.
    host.record_ticks(ms(1000), 1, us(1000));
    assert_eq!(host.perf.tick_us, 3000, "6000 us over 2 ticks");
    assert_eq!(host.perf.draw_us, 5000, "10000 us over 2 draws");
    // A window without a draw keeps the last mean draw.
    host.record_ticks(ms(1500), 1, us(10));
    assert_eq!((host.perf.tick_us, host.perf.draw_us), (10, 5000));
}

#[test]
fn the_overlay_shows_the_pacing_a_front_end_measured() {
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    host.hud.toggle(wolf_render::HudTab::Engine);
    let without = paint_diagnostic(&host, 800, 600);
    host.set_pacing(Some(wolf_render::PacingHud {
        present_p95_us: 16_900,
        present_p99_us: 33_300,
        hitches: 2,
        late_1ms: 4,
        late_4ms: 1,
        double_ticks: 2,
    }));
    assert_ne!(
        paint_diagnostic(&host, 800, 600),
        without,
        "the pacing line is drawn"
    );
    assert!(host.perf.pacing.is_some());
    host.set_pacing(None);
    // Not compared to `without` pixel for pixel: the overlay's memory line shows the live
    // resident size of the process, which moves between two renders.
    assert!(host.perf.pacing.is_none(), "and goes with the measurement");
}

#[test]
fn the_overlay_stats_carry_the_game_rate_and_the_one_percent_low() {
    let mut loaded = AssetLoader::load_from(None);
    loaded.fps = 30;
    let mut host = EngineHost::new(loaded);
    let stats = host.overlay_stats(false);
    assert_eq!(stats.target_fps, 30.0, "the configured rate of the game");
    assert_eq!(stats.low_1_pct_fps, None, "no pacing samples yet");
    host.set_pacing(Some(wolf_render::PacingHud::default()));
    assert_eq!(host.overlay_stats(false).low_1_pct_fps, None, "p99 of 0");
    host.set_pacing(Some(wolf_render::PacingHud {
        present_p99_us: 40_000,
        ..wolf_render::PacingHud::default()
    }));
    assert_eq!(host.overlay_stats(false).low_1_pct_fps, Some(25.0));
    host.set_pacing(None);
    assert_eq!(host.overlay_stats(false).low_1_pct_fps, None);
}

fn sheet_png(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = Vec::new();
    image::RgbaImage::new(width, height)
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .unwrap();
    bytes
}

/// A host on a streamed game whose archive holds `paths` (of the `Data`
/// folder), none fetched yet, with the warnings it gives.
fn host_waiting_for(
    paths: &[&str],
) -> (
    EngineHost,
    Arc<crate::streaming::StreamingVfs>,
    Rc<RefCell<Vec<String>>>,
) {
    use crate::sideload::{read_zip_directory, test_support::zip};
    let mut names = vec!["Data/BasicData/Game.dat".to_owned()];
    names.extend(paths.iter().map(|path| format!("Data/{path}")));
    let entries: Vec<(&[u8], &[u8], bool)> = names
        .iter()
        .map(|name| (name.as_bytes(), b"x".as_slice(), false))
        .collect();
    let archive = zip(&entries);
    let index = crate::streaming::StreamingIndex::new(
        read_zip_directory(&archive).unwrap(),
        archive.len() as u64,
    );
    let vfs = Arc::new(crate::streaming::StreamingVfs::new(Some(index)));
    let mut game = AssetLoader::load_from(None);
    game.files = Some(vfs.clone());
    let mut host = EngineHost::new(game);
    let warnings = Rc::new(RefCell::new(Vec::new()));
    let sink = warnings.clone();
    host.set_warning_sink(Box::new(move |message| {
        sink.borrow_mut().push(message.to_owned());
    }));
    (host, vfs, warnings)
}

fn size(texture: &Option<Texture>) -> Option<(u32, u32)> {
    texture
        .as_ref()
        .map(|texture| (texture.width, texture.height))
}

#[test]
fn a_leader_sheet_still_downloading_is_waited_for() {
    let (mut host, vfs, warnings) = host_waiting_for(&["CharaChip/Late.png"]);
    host.events.world.party.insert(1, "CharaChip/Late.png");
    host.step();
    host.step();
    assert_eq!(*warnings.borrow(), Vec::<String>::new());
    // Asking for it is what gets it fetched.
    assert_eq!(vfs.take_demanded(), ["CharaChip/Late.png"]);
    vfs.insert("CharaChip/Late.png", sheet_png(96, 128));
    host.step();
    assert_eq!(size(&host.player_texture), Some((96, 128)));
    assert_eq!(*warnings.borrow(), Vec::<String>::new());
}

#[test]
fn a_leader_sheet_the_archive_lacks_is_reported_once() {
    let (mut host, _vfs, warnings) = host_waiting_for(&[]);
    host.events.world.party.insert(1, "CharaChip/Nope.png");
    host.step();
    host.step();
    assert_eq!(
        *warnings.borrow(),
        ["leader sprite \"CharaChip/Nope.png\" not found"]
    );
}

#[test]
fn a_follower_sheet_still_downloading_is_waited_for() {
    let (mut host, vfs, warnings) = host_waiting_for(&["CharaChip/Friend.png"]);
    host.events.world.party.insert(2, "CharaChip/Friend.png");
    host.step();
    host.step();
    assert_eq!(*warnings.borrow(), Vec::<String>::new());
    assert!(host.follower_textures[0].is_none());
    vfs.insert("CharaChip/Friend.png", sheet_png(48, 64));
    host.step();
    assert_eq!(size(&host.follower_textures[0]), Some((48, 64)));
}

/// A `side` x `side` PNG of one `color`.
fn flat_png(side: u32, color: [u8; 4]) -> Vec<u8> {
    let mut bytes = Vec::new();
    image::RgbaImage::from_pixel(side, side, image::Rgba(color))
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .unwrap();
    bytes
}

fn show_picture(host: &mut EngineHost, id: i32, file: &str) {
    use wolf_core::picture::{PictureAction, PictureChange, PictureCommand};
    host.events.world.pictures.apply(PictureCommand {
        ids: (id, id),
        delay: 0,
        action: PictureAction::Show {
            source: PictureSource::File(file.to_owned()),
            change: PictureChange::default(),
        },
    });
}

fn erase_picture(host: &mut EngineHost, id: i32) {
    use wolf_core::picture::{PictureAction, PictureCommand};
    host.events.world.pictures.apply(PictureCommand {
        ids: (id, id),
        delay: 0,
        action: PictureAction::Erase { duration: 0 },
    });
}

/// A host whose game folder holds the 32 x 32 pictures `Picture/A.png`, `B.png` and `C.png`
/// (4096 bytes decoded each), each of its own color.
fn host_with_pictures() -> EngineHost {
    let mut memory = crate::files::MemoryFiles::new();
    for (name, color) in [
        ("A", [255, 0, 0, 255]),
        ("B", [0, 255, 0, 255]),
        ("C", [0, 0, 255, 255]),
    ] {
        memory.insert(&format!("Picture/{name}.png"), flat_png(32, color));
    }
    let mut game = AssetLoader::load_from(None);
    game.files = Some(crate::files::open_memory_files(memory));
    EngineHost::new(game)
}

#[test]
fn a_video_picture_is_a_blank_stand_in_not_a_missing_file() {
    // Some games show movies as pictures; the engine plays none, and the file is not an image to decode.
    let mut host = host_with_pictures();
    for (id, file) in ["Movie/a.ogv", "Movie/b.MP4", "Movie/c.avi", "Movie/d.wmv"]
        .into_iter()
        .enumerate()
    {
        show_picture(&mut host, i32::try_from(id).unwrap() + 1, file);
    }
    host.step();
    assert_eq!(host.faults(), []);
    assert!(host.missing_pictures().is_empty());
    let stand_in = &host.picture_textures["Movie/a.ogv"];
    assert_eq!((stand_in.width, stand_in.height), (1, 1));
    assert!(host.picture_textures.contains_key("Movie/b.MP4"));
}

/// A host whose game folder holds the 16 x 16 Theora video `sample_file` (three frames, 100 ms)
/// as each of `names`, and a stub that is no video as `Picture/Broken.ogv`.
fn host_with_videos(names: &[&str]) -> EngineHost {
    let mut memory = crate::files::MemoryFiles::new();
    for name in names {
        memory.insert(name, wolf_video::fixtures::sample_file());
    }
    memory.insert("Picture/Broken.ogv", b"not a video".to_vec());
    let mut game = AssetLoader::load_from(None);
    game.files = Some(crate::files::open_memory_files(memory));
    EngineHost::new(game)
}

#[test]
fn an_ogv_picture_plays_one_video_frame_every_two_steps() {
    let mut host = host_with_videos(&["Picture/Noise.ogv"]);
    show_picture(&mut host, 1, "Picture/Noise.ogv");
    host.step();
    assert_eq!(host.faults(), []);
    assert!(host.missing_pictures().is_empty());
    let first = host.picture_textures["Picture/Noise.ogv"].clone();
    assert_eq!((first.width, first.height), (16, 16));
    // The 30 fps video advances on every second 60 Hz step.
    host.step();
    assert_eq!(host.picture_textures["Picture/Noise.ogv"], first);
    host.step();
    assert_ne!(host.picture_textures["Picture/Noise.ogv"], first);
}

#[test]
fn a_restored_video_goes_on_from_the_place_it_had() {
    for file in ["Picture/Noise.ogv", "Picture/Noise_loop.ogv"] {
        let mut host = host_with_videos(&[file]);
        show_picture(&mut host, 1, file);
        for _ in 0..5 {
            host.step();
        }
        let state = host.capture_state_bytes();
        // What the uninterrupted game shows over the next steps.
        let run = |host: &mut EngineHost| -> Vec<(Texture, i32)> {
            (0..6)
                .map(|_| {
                    host.step();
                    let shown = host.picture_textures[file].clone();
                    (shown, video_position(host, file))
                })
                .collect()
        };
        let uninterrupted = run(&mut host);
        run(&mut host);
        host.restore_state_bytes(&state).unwrap();
        assert_eq!(run(&mut host), uninterrupted, "{file}");
    }
}

#[test]
fn a_playing_video_decodes_into_the_buffer_of_the_frame_before() {
    let file = "Picture/Noise_loop.ogv";
    let mut host = host_with_videos(&[file]);
    show_picture(&mut host, 1, file);
    // The first frame, then the second one, which leaves the first one's buffer spare.
    for _ in 0..3 {
        host.step();
    }
    for _ in 0..8 {
        let spare = host.videos.spare_buffers();
        assert_eq!(spare.len(), 1);
        let shown = host.picture_textures[file].pixels.as_ptr();
        host.step();
        host.step();
        assert_eq!(host.picture_textures[file].pixels.as_ptr(), spare[0]);
        assert_eq!(host.videos.spare_buffers(), [shown]);
    }
    erase_picture(&mut host, 1);
    host.step();
    assert!(host.videos.spare_buffers().is_empty());
}

#[test]
fn the_frame_pool_is_bounded_and_skips_buffers_too_small() {
    let frame = |edge: u32| {
        let pixels = vec![Color::BLACK; (edge * edge) as usize];
        Texture::from_opaque_rgba(edge, edge, pixels).unwrap()
    };
    let mut pool = super::videos::FramePool::default();
    pool.recycle(frame(1));
    let large = frame(8);
    let kept = large.pixels.as_ptr();
    pool.recycle(large);
    let taken = pool.take(64);
    assert_eq!((taken.as_ptr(), taken.len()), (kept, 0));
    assert_eq!(pool.len(), 1, "the small buffer is still kept");
    for _ in 0..20 {
        pool.recycle(frame(2));
    }
    assert_eq!(pool.len(), 6, "the oldest ones are dropped");
}

#[test]
fn a_video_reports_its_size_and_timing_to_picture_info() {
    let mut host = host_with_videos(&["Picture/Noise.ogv"]);
    show_picture(&mut host, 1, "Picture/Noise.ogv");
    host.step();
    let metrics = host.events.world.metrics.get().expect("metrics installed");
    assert_eq!(metrics.image_size("Picture/Noise.ogv"), Some((16, 16)));
    assert_eq!(metrics.video_timing(1, "Picture/Noise.ogv"), Some((0, 100)));
    for _ in 0..30 {
        host.step();
    }
    let metrics = host.events.world.metrics.get().unwrap();
    assert_eq!(
        metrics.video_timing(1, "Picture/Noise.ogv"),
        Some((100, 100))
    );
    assert_eq!(metrics.video_timing(1, "Picture/A.png"), None);
    assert_eq!(metrics.image_size("Picture/Broken.ogv"), None);
}

#[test]
fn a_loaded_picture_answers_its_size_without_its_file_being_read_again() {
    let mut memory = crate::files::MemoryFiles::new();
    let mut png = Vec::new();
    image::RgbaImage::new(9, 3)
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    memory.insert("Picture/A.png", png.clone());
    memory.insert("Picture/B.png", png);
    let mut game = AssetLoader::load_from(None);
    game.files = Some(crate::files::open_memory_files(memory));
    let mut host = EngineHost::new(game);
    show_picture(&mut host, 1, "Picture/A.png");
    host.step();
    assert!(host.picture_textures.contains_key("Picture/A.png"));
    // Recorded as it loaded: the metrics answer from it.
    assert_eq!(
        host.image_dimensions.borrow().get("Picture/A.png"),
        Some(&Some((9, 3)))
    );
    let metrics = host.events.world.metrics.get().unwrap();
    assert_eq!(metrics.image_size("Picture/A.png"), Some((9, 3)));
    // Not shown: read from the header, and remembered.
    assert_eq!(metrics.image_size("Picture/B.png"), Some((9, 3)));
    assert_eq!(metrics.image_size("Picture/None.png"), None);
    assert_eq!(
        host.image_dimensions.borrow().get("Picture/None.png"),
        Some(&None)
    );
}

#[test]
fn text_pictures_are_kept_while_drawn_and_let_go_when_erased() {
    use wolf_core::picture::{PictureAction, PictureChange, PictureCommand};
    use wolf_core::text_codes::expand;
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    let show = |host: &mut EngineHost, id: i32, raw: &str| {
        host.events.world.pictures.apply(PictureCommand {
            ids: (id, id),
            delay: 0,
            action: PictureAction::Show {
                source: PictureSource::Text(expand(raw, |_, _| None)),
                change: PictureChange {
                    angle: Some(450),
                    ..PictureChange::default()
                },
            },
        });
    };
    show(&mut host, 1, "Hello");
    show(&mut host, 2, "World");
    // The first frame sets the windows' base font size after its pictures: the fonts' state
    // changes once, and the pictures are laid out again on the next frame.
    host.render();
    host.render();
    assert_eq!(host.text_cache.borrow().len(), 2);
    let kept = host.framebuffer.clone();
    host.render();
    assert!(host.framebuffer == kept, "drawn from the kept pictures");
    host.text_cache.borrow_mut().clear();
    host.render();
    assert!(host.framebuffer == kept, "laid out and drawn anew");
    erase_picture(&mut host, 2);
    host.render();
    assert_eq!(host.text_cache.borrow().len(), 1);
}

#[test]
fn the_character_list_keeps_its_allocation_between_frames() {
    let mut kept: Vec<&'static str> = Vec::with_capacity(32);
    kept.extend(["a", "b"]);
    let capacity = kept.capacity();
    let recycled: Vec<&str> = super::render::recycle(kept);
    assert!(recycled.is_empty());
    assert_eq!(recycled.capacity(), capacity);
}

#[test]
fn a_loop_video_restarts_and_a_plain_one_holds_its_last_frame() {
    let mut host = host_with_videos(&["Picture/Noise_loop.ogv", "Picture/Hold.ogv"]);
    show_picture(&mut host, 1, "Picture/Noise_loop.ogv");
    show_picture(&mut host, 2, "Picture/Hold.ogv");
    host.step();
    let start = host.picture_textures["Picture/Noise_loop.ogv"].clone();
    for _ in 0..4 {
        host.step();
    }
    let last = host.picture_textures["Picture/Hold.ogv"].clone();
    assert_ne!(last, start);
    assert_eq!(host.picture_textures["Picture/Noise_loop.ogv"], last);
    for _ in 0..2 {
        host.step();
    }
    assert_eq!(host.picture_textures["Picture/Noise_loop.ogv"], start);
    assert_eq!(host.picture_textures["Picture/Hold.ogv"], last);
}

#[test]
fn a_video_shown_anew_starts_from_its_first_frame() {
    let mut host = host_with_videos(&["Picture/Noise.ogv"]);
    show_picture(&mut host, 1, "Picture/Noise.ogv");
    host.step();
    let start = host.picture_textures["Picture/Noise.ogv"].clone();
    for _ in 0..3 {
        host.step();
    }
    assert_ne!(host.picture_textures["Picture/Noise.ogv"], start);
    erase_picture(&mut host, 1);
    host.step();
    assert!(!host.picture_textures.contains_key("Picture/Noise.ogv"));
    show_picture(&mut host, 1, "Picture/Noise.ogv");
    host.step();
    assert_eq!(host.picture_textures["Picture/Noise.ogv"], start);
}

#[test]
fn an_ogv_that_is_no_video_keeps_the_blank_stand_in() {
    let mut host = host_with_videos(&[]);
    show_picture(&mut host, 1, "Picture/Broken.ogv");
    show_picture(&mut host, 2, "Picture/Absent.ogv");
    host.step();
    host.step();
    assert_eq!(host.faults(), []);
    assert!(host.missing_pictures().is_empty());
    for file in ["Picture/Broken.ogv", "Picture/Absent.ogv"] {
        let stand_in = &host.picture_textures[file];
        assert_eq!((stand_in.width, stand_in.height), (1, 1));
    }
}

/// Steps `host` once the worker of `file` has a frame from `seq` on (or ended).
#[cfg(not(target_arch = "wasm32"))]
fn wait_for_async_frame(host: &mut EngineHost, file: &str, seq: u64) {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while !host
        .videos
        .async_player(file)
        .is_some_and(|player| player.has_frame_from(seq))
    {
        assert!(
            std::time::Instant::now() < deadline,
            "the video worker delivered no frame {seq}"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn async_video_opens_and_advances_frames_to_loop() {
    let mut host = host_with_videos(&["Picture/Noise_loop.ogv"]);
    host.set_async_video(true);
    show_picture(&mut host, 1, "Picture/Noise_loop.ogv");
    host.step();
    // Until the worker delivers frame 0 the picture is the blank stand-in.
    wait_for_async_frame(&mut host, "Picture/Noise_loop.ogv", 0);
    host.step();
    let start = host.picture_textures["Picture/Noise_loop.ogv"].clone();
    assert_eq!((start.width, start.height), (16, 16));
    // The same video decoded in the step is the reference for every tick.
    let mut reference = host_with_videos(&["Picture/Noise_loop.ogv"]);
    show_picture(&mut reference, 1, "Picture/Noise_loop.ogv");
    reference.step();
    reference.step();
    assert_eq!(reference.picture_textures["Picture/Noise_loop.ogv"], start);
    // Ticks 2..=8 of the 30 fps video: every second one shows the next frame, and
    // the loop restarts after three.
    for tick in 2..=8u64 {
        wait_for_async_frame(&mut host, "Picture/Noise_loop.ogv", tick / 2);
        host.step();
        reference.step();
        assert_eq!(
            host.picture_textures["Picture/Noise_loop.ogv"],
            reference.picture_textures["Picture/Noise_loop.ogv"],
            "tick {tick}"
        );
    }
    assert_eq!(host.faults(), []);
    assert!(host.missing_pictures().is_empty());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn async_video_erasure_cancels_worker_and_restarts_from_frame_zero() {
    let file = "Picture/Noise.ogv";
    let mut host = host_with_videos(&[file]);
    host.set_async_video(true);
    show_picture(&mut host, 1, file);
    host.step();
    wait_for_async_frame(&mut host, file, 0);
    host.step();
    let start = host.picture_textures[file].clone();
    let state = host.videos.async_player(file).unwrap().shared_handle();
    erase_picture(&mut host, 1);
    host.step();
    assert!(!host.picture_textures.contains_key(file));
    assert!(host.videos.async_player(file).is_none());
    // The worker exits on its own, and lets go of the shared state.
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while std::sync::Arc::strong_count(&state) > 1 {
        assert!(std::time::Instant::now() < deadline, "the worker lingers");
        std::thread::sleep(Duration::from_millis(1));
    }
    show_picture(&mut host, 1, file);
    host.step();
    wait_for_async_frame(&mut host, file, 0);
    host.step();
    assert_eq!(host.picture_textures[file], start);
    // An explicit cancel joins the worker.
    let player = host.videos.take_async_player(file).unwrap();
    assert!(player.cancel_and_join());
    assert_eq!(host.faults(), []);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn async_corrupt_ogv_marks_unplayable_without_faults() {
    let mut host = host_with_videos(&[]);
    host.set_async_video(true);
    show_picture(&mut host, 1, "Picture/Broken.ogv");
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while !host.videos.is_unplayable("Picture/Broken.ogv") {
        assert!(
            std::time::Instant::now() < deadline,
            "the worker never failed"
        );
        host.step();
        std::thread::sleep(Duration::from_millis(1));
    }
    host.step();
    assert!(host.videos.async_player("Picture/Broken.ogv").is_none());
    assert_eq!(host.faults(), []);
    assert!(host.missing_pictures().is_empty());
    let stand_in = &host.picture_textures["Picture/Broken.ogv"];
    assert_eq!((stand_in.width, stand_in.height), (1, 1));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn async_catch_up_skips_stale_frames_to_target() {
    let file = "Picture/Noise_loop.ogv";
    let mut host = host_with_videos(&[file]);
    host.set_async_video(true);
    show_picture(&mut host, 1, file);
    host.step();
    wait_for_async_frame(&mut host, file, 0);
    host.step();
    let start = host.picture_textures[file].clone();
    // The worker has filled its lookahead; the clock then jumps far ahead.
    wait_for_async_frame(&mut host, file, 3);
    host.videos.async_player(file).unwrap().set_ticks(1001);
    host.step();
    // Tick 1002 is sequence 501, a multiple of three: the first frame.
    wait_for_async_frame(&mut host, file, 501);
    host.step();
    assert_eq!(
        host.videos.async_player(file).unwrap().shown_seq(),
        Some(501)
    );
    assert_eq!(host.picture_textures[file], start);
    assert_eq!(host.faults(), []);
}

#[test]
fn a_picture_that_is_not_a_video_and_not_there_is_still_a_fault() {
    let mut host = host_with_pictures();
    show_picture(&mut host, 1, "Picture/Nope.png");
    host.step();
    assert_eq!(host.faults().len(), 1);
    assert_eq!(host.faults()[0].category, FaultCategory::MissingPicture);
}

#[test]
fn a_picture_with_an_empty_file_name_is_no_missing_picture_fault() {
    let mut host = host_with_pictures();
    show_picture(&mut host, 1, "");
    host.step();
    assert_eq!(host.faults(), []);
}

#[test]
fn a_map_without_size_takes_a_transfer_to_its_origin() {
    // An event-only controller map has a size of 0 x 0 and only tile (0, 0) to stand on.
    let mut host = quiet_host();
    host.map.width = 0;
    host.map.height = 0;
    let map_id = host.events.map_id;
    assert_eq!(host.transfer(map_id, 0, 0), Ok(()));
    assert!(matches!(
        host.transfer(map_id, 1, 0),
        Err(TransferError::OutOfBounds { .. })
    ));
    assert!(matches!(
        host.transfer(map_id, 0, -1),
        Err(TransferError::OutOfBounds { .. })
    ));
}

#[test]
fn only_a_missing_sprite_or_image_is_a_warning_not_a_fault_of_the_engine() {
    assert!(FaultCategory::MissingSprite.is_warning());
    assert!(FaultCategory::MissingImage.is_warning());
    for category in [
        FaultCategory::MissingPicture,
        FaultCategory::MissingAudio,
        FaultCategory::SkippedOpcode,
        FaultCategory::ScriptError,
        FaultCategory::Hang,
    ] {
        assert!(!category.is_warning(), "{category}");
    }
}

/// Shows picture `id` of `file` at `opacity`.
fn show_picture_at(host: &mut EngineHost, id: i32, file: &str, opacity: i32) {
    use wolf_core::picture::{PictureAction, PictureChange, PictureCommand};
    host.events.world.pictures.apply(PictureCommand {
        ids: (id, id),
        delay: 0,
        action: PictureAction::Show {
            source: PictureSource::File(file.to_owned()),
            change: PictureChange {
                opacity: Some(opacity),
                ..PictureChange::default()
            },
        },
    });
}

#[test]
fn an_invisible_picture_is_not_decoded_until_it_shows() {
    let mut host = host_with_pictures();
    show_picture_at(&mut host, 1, "Picture/A.png", 0);
    host.step();
    assert!(
        host.picture_textures.is_empty(),
        "opacity 0 decodes nothing"
    );
    assert!(host.missing_pictures().is_empty());
    // An opacity change that fades it in decodes it for the fade.
    {
        use wolf_core::picture::{PictureAction, PictureChange, PictureCommand};
        host.events.world.pictures.apply(PictureCommand {
            ids: (1, 1),
            delay: 0,
            action: PictureAction::Move(PictureChange {
                opacity: Some(255),
                duration: 30,
                ..PictureChange::default()
            }),
        });
    }
    host.step();
    assert!(host.picture_textures.contains_key("Picture/A.png"));
}

/// A load at boot (a game that keeps its settings in a save) brings back the scene the save was
/// written in and starts a transition from the black screen. Game.exe draws that transition over
/// the whole frame, so the pictures from 100,000, which the scene's interface and battle graphics
/// are, fade in with it; drawn over the transition they flashed at full strength for a frame.
#[test]
fn a_transition_covers_the_pictures_drawn_after_the_windows() {
    use wolf_core::transition::Transition;

    let mut host = host_with_pictures();
    show_picture(&mut host, 100_000, "Picture/B.png");
    host.step();
    host.render();
    let visible = host.presentation().get_pixel(1, 1);

    // The screen was black when the load froze it: the transition starts at its full strength.
    let mut black = host.framebuffer.clone();
    black.clear(Color::BLACK);
    let covered = black.get_pixel(1, 1);
    assert_ne!(visible, covered, "the picture shows before the transition");
    host.frozen_frame = Some(black);
    host.events
        .world
        .screen_transition
        .start_map_transfer(&Transition::default(), false);
    host.render();
    assert_eq!(
        host.presentation().get_pixel(1, 1),
        covered,
        "the transition's first frame hides the late picture"
    );
}

/// The frame of a load on the first tick is blank: the scene it restores was never on screen.
#[test]
fn the_frame_of_a_load_at_boot_is_blank() {
    let mut host = host_with_pictures();
    show_picture(&mut host, 100_000, "Picture/B.png");
    host.step();
    host.render();
    let shown = host.presentation().get_pixel(1, 1);

    host.boot_veil = true;
    host.render();
    let veiled = host.presentation().get_pixel(1, 1);
    assert_ne!(veiled, shown, "the picture does not show");
    assert_eq!(veiled, host.presentation().get_pixel(100, 100));

    host.boot_veil = false;
    host.render();
    assert_eq!(host.presentation().get_pixel(1, 1), shown);
}

/// A host whose first tick runs the autorun-like event `commands`.
fn host_running_at_boot(commands: Vec<EventCommand>) -> EngineHost {
    let mut host = host_with_pictures();
    let scope = wolf_core::EventScope {
        map_id: 1,
        event_id: wolf_core::NO_MAP_EVENT,
    };
    host.events.interpreter.start(scope, &commands);
    host
}

fn boot_command(opcode: u32, int_args: Vec<i32>, text: Option<&str>) -> EventCommand {
    EventCommand {
        command_type: opcode,
        int_args,
        branch_depth: 0,
        str_args: text.into_iter().map(WolfString::new).collect(),
        route: None,
    }
}

/// A busy autorun over no pictures keeps the frame blank until the game shows a picture.
#[test]
fn a_busy_autorun_veils_the_boot_until_a_picture_shows() {
    let mut host = host_running_at_boot(vec![boot_command(180, vec![60], None)]);
    host.step();
    assert!(host.boot_veil, "tick 1 raises the veil");
    for _ in 0..10 {
        host.step();
        assert!(host.boot_veil);
    }
    show_picture(&mut host, 1, "Picture/A.png");
    host.step();
    assert!(!host.boot_veil, "a new picture lowers it");
}

#[test]
fn a_boot_autorun_opening_a_message_lowers_the_veil() {
    let mut host = host_running_at_boot(vec![
        boot_command(180, vec![2], None),
        boot_command(101, Vec::new(), Some("Hello")),
    ]);
    host.step();
    assert!(host.boot_veil);
    for _ in 0..10 {
        host.step();
        if host.events.shown_message().is_some() {
            break;
        }
    }
    assert!(host.events.shown_message().is_some());
    assert!(!host.boot_veil, "a message lowers it");
}

#[test]
fn a_boot_autorun_that_ends_lowers_the_veil_early() {
    let mut host = host_running_at_boot(vec![boot_command(180, vec![2], None)]);
    host.step();
    assert!(host.boot_veil);
    for _ in 0..10 {
        host.step();
    }
    assert!(host.tick_count < BOOT_VEIL_MAX_TICKS);
    assert!(!host.events.is_busy());
    assert!(!host.boot_veil, "the autorun ending lowers it");
}

#[test]
fn a_boot_autorun_transfer_lowers_the_veil() {
    let mut host = host_running_at_boot(vec![boot_command(180, vec![60], None)]);
    host.step();
    assert!(host.boot_veil);
    host.tick_count += 1;
    host.update_boot_veil(false, true);
    assert!(!host.boot_veil);
}

#[test]
fn no_busy_autorun_or_an_existing_picture_leaves_no_veil() {
    let mut host = host_with_pictures();
    host.step();
    assert!(!host.boot_veil, "no autorun");

    let mut host = host_running_at_boot(vec![boot_command(180, vec![60], None)]);
    show_picture(&mut host, 1, "Picture/A.png");
    host.step();
    assert!(!host.boot_veil, "a picture was already up");
}

#[test]
fn a_boot_load_veil_is_not_lowered_by_the_autorun_ending() {
    let mut host = host_with_pictures();
    host.tick_count = 1;
    host.update_boot_veil(true, false);
    assert!(host.boot_veil);
    host.tick_count = 2;
    host.update_boot_veil(false, false);
    assert!(
        host.boot_veil,
        "only a new picture or the tick cap lowers it"
    );
}

#[test]
fn a_missing_file_behind_an_invisible_picture_is_no_fault() {
    let mut host = host_with_pictures();
    show_picture_at(&mut host, 1, "Picture/Nope.png", 0);
    host.step();
    assert!(host.missing_pictures().is_empty());
    assert_eq!(host.faults(), []);
}

#[test]
fn screenshot_pictures_bind_the_framebuffer_without_a_file() {
    let mut host = host_with_pictures();
    host.framebuffer.pixels.fill(Color::rgb(10, 20, 30));
    show_picture(&mut host, 1, "<SCREENSHOT>");
    show_picture(&mut host, 2, "<MAP_SCREENSHOT>");
    host.step();
    assert!(host.missing_pictures().is_empty());
    assert_eq!(host.faults(), []);
    for name in ["<SCREENSHOT>", "<MAP_SCREENSHOT>"] {
        let texture = &host.picture_textures[name];
        assert_eq!(
            (texture.width, texture.height),
            (host.framebuffer.width, host.framebuffer.height)
        );
    }
    // Once erased, the capture goes, and the next showing takes a new one.
    erase_picture(&mut host, 1);
    host.step();
    assert!(!host.picture_textures.contains_key("<SCREENSHOT>"));
    assert!(host.picture_textures.contains_key("<MAP_SCREENSHOT>"));
}

#[test]
fn showing_a_screenshot_again_captures_the_framebuffer_anew() {
    let mut host = host_with_pictures();
    host.framebuffer.pixels.fill(Color::rgb(10, 20, 30));
    show_picture(&mut host, -1, "<SCREENSHOT>");
    host.step();
    assert_eq!(
        host.picture_textures["<SCREENSHOT>"].pixels[0],
        Color::rgb(10, 20, 30)
    );
    // Shown again while still showing: the capture is of the screen as it is now.
    host.framebuffer.pixels.fill(Color::rgb(200, 100, 50));
    show_picture(&mut host, -1, "<SCREENSHOT>");
    host.step();
    assert_eq!(
        host.picture_textures["<SCREENSHOT>"].pixels[0],
        Color::rgb(200, 100, 50)
    );
}

#[test]
fn pictures_over_the_texture_budget_are_dropped_unless_shown() {
    let mut host = host_with_pictures();
    let mib = 1024 * 1024;
    let default = if cfg!(any(target_arch = "wasm32", target_os = "android")) {
        128 * mib
    } else {
        512 * mib
    };
    assert_eq!(host.texture_budget(), Some(default));
    host.set_texture_budget(Some(2 * 4096));
    assert_eq!(host.texture_budget(), Some(2 * 4096));
    show_picture(&mut host, 1, "Picture/A.png");
    host.step();
    erase_picture(&mut host, 1);
    show_picture(&mut host, 2, "Picture/B.png");
    host.step();
    assert_eq!(host.picture_textures.len(), 2);
    // C makes three, over the budget: A, shown longest ago, goes.
    erase_picture(&mut host, 2);
    show_picture(&mut host, 3, "Picture/C.png");
    host.step();
    let mut kept: Vec<&str> = host.picture_textures.keys().map(String::as_str).collect();
    kept.sort_unstable();
    assert_eq!(kept, ["Picture/B.png", "Picture/C.png"]);
    assert_eq!(host.texture_evictions(), 1);
    // A picture on screen stays even when the budget cannot hold it.
    host.set_texture_budget(Some(1));
    host.step();
    let kept: Vec<&str> = host.picture_textures.keys().map(String::as_str).collect();
    assert_eq!(kept, ["Picture/C.png"]);
}

#[test]
fn the_overlay_memory_figures_count_the_pictures_the_budget_and_the_glyphs() {
    const MIB: f32 = 1024.0 * 1024.0;
    let mut host = host_with_pictures();
    let none = host.hud_memory();
    assert_eq!(none.texture_used_mib, 0.0);
    let default_mib = if cfg!(any(target_arch = "wasm32", target_os = "android")) {
        128.0
    } else {
        512.0
    };
    assert_eq!(none.texture_budget_mib, Some(default_mib));
    assert_eq!(none.texture_evictions, 0);

    host.set_texture_budget(Some(2 * 4096));
    for (id, file) in [(1, "A"), (2, "B"), (3, "C")] {
        show_picture(&mut host, id, &format!("Picture/{file}.png"));
        host.step();
        erase_picture(&mut host, id);
    }
    let memory = host.hud_memory();
    assert_eq!(memory.texture_budget_mib, Some(2.0 * 4096.0 / MIB));
    assert_eq!(
        memory.texture_used_mib,
        2.0 * 4096.0 / MIB,
        "two of three kept"
    );
    assert_eq!(memory.texture_evictions, 1);
    assert_eq!(
        memory.glyph_cache_count,
        host.fonts.borrow().glyph_cache_count()
    );
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        let (rss, hwm) = (memory.vm_rss_mib.unwrap(), memory.vm_hwm_mib.unwrap());
        assert!(rss > 0.0 && hwm >= rss, "{rss} {hwm}");
    }
}

#[test]
fn a_dropped_picture_is_decoded_again_exactly_when_shown_again() {
    let mut host = host_with_pictures();
    show_picture(&mut host, 1, "Picture/A.png");
    host.step();
    let first = host.picture_textures["Picture/A.png"].clone();
    host.set_texture_budget(Some(1));
    erase_picture(&mut host, 1);
    show_picture(&mut host, 2, "Picture/B.png");
    host.step();
    assert!(!host.picture_textures.contains_key("Picture/A.png"));
    assert!(host.missing_pictures().is_empty());
    erase_picture(&mut host, 2);
    show_picture(&mut host, 1, "Picture/A.png");
    host.step();
    assert_eq!(host.picture_textures["Picture/A.png"], first);
    assert!(host.missing_pictures().is_empty());
}

#[test]
fn the_texture_budget_does_not_change_the_frame() {
    let draw = |budget: Option<usize>| {
        let mut host = host_with_pictures();
        host.set_texture_budget(budget);
        let mut frames = Vec::new();
        for (tick, file) in ["A", "B", "A", "C", "B", "A"].into_iter().enumerate() {
            if tick > 0 {
                erase_picture(&mut host, 1);
            }
            show_picture(&mut host, 1, &format!("Picture/{file}.png"));
            host.step();
            host.render();
            frames.push(host.framebuffer.clone());
        }
        (frames, host.texture_evictions())
    };
    let (unbounded, none) = draw(None);
    let (bounded, dropped) = draw(Some(1));
    assert_eq!(none, 0);
    assert!(dropped >= 4, "{dropped}");
    assert_eq!(bounded, unbounded);
}

fn kept_pictures(host: &EngineHost) -> Vec<&str> {
    let mut kept: Vec<&str> = host.picture_textures.keys().map(String::as_str).collect();
    kept.sort_unstable();
    kept
}

#[test]
fn critical_pressure_drops_every_picture_off_the_scene() {
    let mut host = host_with_pictures();
    // No budget: nothing is ever dropped but by the operating system's call.
    show_picture(&mut host, 1, "Picture/A.png");
    host.step();
    erase_picture(&mut host, 1);
    show_picture(&mut host, 2, "Picture/B.png");
    show_picture(&mut host, 3, "Picture/C.png");
    host.step();
    assert_eq!(
        kept_pictures(&host),
        ["Picture/A.png", "Picture/B.png", "Picture/C.png"]
    );
    for level in [MemoryPressureLevel::Critical, MemoryPressureLevel::Hidden] {
        let mut host = host_with_pictures();
        show_picture(&mut host, 1, "Picture/A.png");
        show_picture(&mut host, 2, "Picture/B.png");
        host.step();
        erase_picture(&mut host, 1);
        host.step();
        assert_eq!(host.trim_memory(level), 1, "{level:?}");
        assert_eq!(kept_pictures(&host), ["Picture/B.png"], "{level:?}");
        assert_eq!(host.texture_evictions(), 1);
        // Nothing more is off the scene.
        assert_eq!(host.trim_memory(level), 0, "{level:?}");
    }
}

#[test]
fn moderate_pressure_drops_only_pictures_idle_for_ten_seconds() {
    let mut host = host_with_pictures();
    show_picture(&mut host, 1, "Picture/A.png");
    host.step();
    erase_picture(&mut host, 1);
    show_picture(&mut host, 2, "Picture/B.png");
    for _ in 0..300 {
        host.step();
    }
    assert_eq!(host.trim_memory(MemoryPressureLevel::Moderate), 0);
    assert_eq!(kept_pictures(&host), ["Picture/A.png", "Picture/B.png"]);
    for _ in 0..400 {
        host.step();
    }
    // A was last on screen more than 600 ticks ago, B is on screen now.
    assert_eq!(host.trim_memory(MemoryPressureLevel::Moderate), 1);
    assert_eq!(kept_pictures(&host), ["Picture/B.png"]);
}

#[test]
fn a_steady_scene_still_refreshes_the_recency_of_its_pictures() {
    let mut host = host_with_pictures();
    show_picture(&mut host, 1, "Picture/A.png");
    host.step();
    let first = host.picture_budget.last_shown("Picture/A.png").unwrap();
    // Loaded already: the later frames take the early return, and the
    // picture is still noted as shown.
    for _ in 0..5 {
        host.step();
    }
    let later = host.picture_budget.last_shown("Picture/A.png").unwrap();
    assert!(later >= first + 5, "{first} -> {later}");
    assert!(host.missing_pictures().is_empty());
}

#[test]
fn a_trimmed_picture_comes_back_and_the_frame_does_not_change() {
    let mut host = host_with_pictures();
    show_picture(&mut host, 1, "Picture/A.png");
    host.step();
    host.render();
    let before = host.framebuffer.clone();
    let decoded = host.picture_textures["Picture/A.png"].clone();
    // The picture on screen is kept, and so is the frame.
    host.trim_memory(MemoryPressureLevel::Critical);
    host.render();
    assert_eq!(host.framebuffer, before);
    // Off the scene it goes, and when shown again it is decoded the same.
    erase_picture(&mut host, 1);
    host.step();
    host.trim_memory(MemoryPressureLevel::Hidden);
    assert!(host.picture_textures.is_empty());
    show_picture(&mut host, 1, "Picture/A.png");
    host.step();
    assert_eq!(host.picture_textures["Picture/A.png"], decoded);
    assert!(host.missing_pictures().is_empty());
    host.render();
    assert_eq!(host.framebuffer, before);
}

#[test]
fn a_picture_still_downloading_is_not_given_up_on() {
    use wolf_core::picture::{PictureAction, PictureChange, PictureCommand};
    let (mut host, vfs, warnings) = host_waiting_for(&["Picture/Late.png"]);
    host.events.world.pictures.apply(PictureCommand {
        ids: (1, 1),
        delay: 0,
        action: PictureAction::Show {
            source: PictureSource::File("Picture/Late.png".to_owned()),
            change: PictureChange::default(),
        },
    });
    host.step();
    host.step();
    assert_eq!(*warnings.borrow(), Vec::<String>::new());
    assert!(host.missing_pictures().is_empty());
    vfs.insert("Picture/Late.png", sheet_png(32, 32));
    host.step();
    assert!(host.picture_textures.contains_key("Picture/Late.png"));
}

#[test]
fn a_picture_the_archive_lacks_is_given_up_on_with_a_warning() {
    use wolf_core::picture::{PictureAction, PictureChange, PictureCommand};
    let (mut host, _vfs, warnings) = host_waiting_for(&[]);
    host.events.world.pictures.apply(PictureCommand {
        ids: (1, 1),
        delay: 0,
        action: PictureAction::Show {
            source: PictureSource::File("Picture/Nope.png".to_owned()),
            change: PictureChange::default(),
        },
    });
    host.step();
    assert_eq!(
        *warnings.borrow(),
        ["picture \"Picture/Nope.png\" not found"]
    );
    assert!(host.missing_pictures().contains("Picture/Nope.png"));
}

#[test]
fn an_icon_still_downloading_is_not_given_up_on() {
    let (mut host, vfs, warnings) = host_waiting_for(&["SystemFile/Late.png"]);
    let image = InlineImage::File("SystemFile/Late.png".to_owned());
    host.load_inline_images(vec![image.clone()]);
    host.load_inline_images(vec![image.clone()]);
    assert_eq!(*warnings.borrow(), Vec::<String>::new());
    vfs.insert("SystemFile/Late.png", sheet_png(16, 16));
    host.load_inline_images(vec![image.clone()]);
    assert!(host.inline_images.contains_key(&image));
}

#[test]
fn an_event_sheet_still_downloading_is_loaded_when_it_arrives() {
    use wolf_parsers::WolfString;
    let (_, vfs, _) = host_waiting_for(&["CharaChip/Late.png"]);
    let mut host = host_with_a_parallel_event();
    host.files = Some(vfs.clone());
    host.map.events[0].pages[0].graphic_name = WolfString::new("CharaChip/Late.png");
    host.watch_event_sheets();
    host.step();
    assert!(!host.event_textures.contains_key("CharaChip/Late.png"));
    vfs.insert("CharaChip/Late.png", sheet_png(96, 128));
    host.step();
    assert!(host.event_textures.contains_key("CharaChip/Late.png"));
    // Once it is here nothing waits for it.
    assert!(host.waiting_sheets.is_empty());
}

#[test]
fn a_loaded_game_whose_map_is_still_downloading_waits_for_it() {
    let (mut host, vfs, blank) = streamed_host();
    host.transfer_waiting(
        7,
        HalfPoint::of_tile(3, 4),
        FollowUp::LoadedGame {
            panorama: None,
            events: Vec::new(),
            tiles: None,
            direction: 4,
            hero_opacity: None,
            hero_move_speed: None,
            hero_route: None,
            hero_height: None,
            attachments: wolf_core::PictureAttachments::default(),
            followers: Vec::new(),
            masked_characters: None,
        },
    );
    assert_eq!(
        host.pending_transfer(),
        Some(PendingTransfer {
            target_map_id: 7,
            at: HalfPoint::of_tile(3, 4)
        })
    );
    // Nothing moved or turned yet, and the game holds still.
    let facing = host.player.facing;
    host.step();
    assert_ne!(host.events.map_id, 7);
    assert_eq!(host.player.facing, facing);
    vfs.insert("MapData/Map007.mps", blank);
    assert_eq!(host.resume_pending_transfer(), Ok(true));
    assert_eq!(host.events.map_id, 7);
    assert_eq!(host.player.facing, Direction::Left);
    assert_eq!(host.pending_transfer(), None);
}

#[test]
fn a_loaded_game_given_up_on_still_faces_where_it_was_saved() {
    let (mut host, _vfs, _blank) = streamed_host();
    host.transfer_waiting(
        7,
        HalfPoint::of_tile(3, 4),
        FollowUp::LoadedGame {
            panorama: None,
            events: Vec::new(),
            tiles: None,
            direction: 6,
            hero_opacity: None,
            hero_move_speed: None,
            hero_route: None,
            hero_height: None,
            attachments: wolf_core::PictureAttachments::default(),
            followers: Vec::new(),
            masked_characters: None,
        },
    );
    host.cancel_pending_transfer();
    assert_eq!(host.pending_transfer(), None);
    assert_eq!(host.player.facing, Direction::Right);
}

#[test]
fn a_loaded_game_gives_the_hero_the_opacity_it_was_saved_with() {
    let (mut host, vfs, blank) = streamed_host();
    vfs.insert("MapData/Map007.mps", blank);
    // The game over faded her out; the save held her opaque.
    host.events.hero.opacity = 0;
    host.transfer_waiting(
        7,
        HalfPoint::of_tile(3, 4),
        FollowUp::LoadedGame {
            panorama: None,
            events: Vec::new(),
            tiles: None,
            direction: 2,
            hero_opacity: Some(u8::MAX),
            hero_move_speed: None,
            hero_route: None,
            hero_height: None,
            attachments: wolf_core::PictureAttachments::default(),
            followers: Vec::new(),
            masked_characters: None,
        },
    );
    assert_eq!(host.events.hero.opacity, u8::MAX);
    // A save made while she was half faded gives that back, and an engine save (no
    // opacity) leaves her as she is.
    for (saved, shown, want) in [(Some(40), 0, 40), (None, 90, 90)] {
        host.events.hero.opacity = shown;
        host.transfer_waiting(
            7,
            HalfPoint::of_tile(3, 4),
            FollowUp::LoadedGame {
                panorama: None,
                events: Vec::new(),
                tiles: None,
                direction: 2,
                hero_opacity: saved,
                hero_move_speed: None,
                hero_route: None,
                hero_height: None,
                attachments: wolf_core::PictureAttachments::default(),
                followers: Vec::new(),
                masked_characters: None,
            },
        );
        assert_eq!(host.events.hero.opacity, want, "saved {saved:?}");
    }
}

#[test]
fn a_loaded_game_clears_the_effects_a_title_map_left_on_the_hero() {
    let (mut host, vfs, blank) = streamed_host();
    vfs.insert("MapData/Map007.mps", blank);
    // The title map hid the hero with command 290 type 4 (an opacity offset of -255), and
    // flashed her.
    host.events
        .hero
        .effects
        .apply(wolf_core::CharacterEffect::Opacity {
            offset: -255,
            frames: 0,
        });
    host.events
        .hero
        .effects
        .apply(wolf_core::CharacterEffect::Flash {
            color: [100, 0, 0],
            frames: 30,
        });
    host.events.hero.effects.tick();
    assert_eq!(host.events.hero.effects.opacity_offset(), -255);
    assert!(host.events.hero.effects.flash_tint().is_some());
    host.transfer_waiting(
        7,
        HalfPoint::of_tile(3, 4),
        FollowUp::LoadedGame {
            panorama: None,
            events: Vec::new(),
            tiles: None,
            direction: 2,
            hero_opacity: Some(u8::MAX),
            hero_move_speed: None,
            hero_route: None,
            hero_height: None,
            attachments: wolf_core::PictureAttachments::default(),
            followers: Vec::new(),
            masked_characters: None,
        },
    );
    assert_eq!(
        host.events.hero.effects,
        wolf_core::CharacterEffects::default()
    );
    assert_eq!(host.events.hero.effects.opacity_offset(), 0);
}

#[test]
fn a_load_of_the_map_already_shown_gives_its_events_back_their_pages() {
    let mut host = host_with_a_parallel_event();
    let opacity = |host: &EngineHost| {
        host.events
            .actors
            .iter()
            .find(|actor| actor.event_id == Some(7))
            .map(|actor| actor.opacity)
    };
    assert_eq!(opacity(&host), Some(u8::MAX));
    // The game that ended in the load had a route fade the event out.
    for actor in &mut host.events.actors {
        actor.opacity = 0;
    }
    host.finish_transfer(
        FollowUp::LoadedGame {
            panorama: None,
            events: Vec::new(),
            tiles: None,
            direction: 2,
            hero_opacity: None,
            hero_move_speed: None,
            hero_route: None,
            hero_height: None,
            attachments: wolf_core::PictureAttachments::default(),
            followers: Vec::new(),
            masked_characters: None,
        },
        true,
    );
    assert_eq!(opacity(&host), Some(u8::MAX));
}

#[test]
fn a_loaded_game_gives_the_hero_and_the_map_events_their_saved_heights() {
    let mut host = host_with_a_parallel_event();
    let load = |hero_height, events| FollowUp::LoadedGame {
        panorama: None,
        events,
        tiles: None,
        direction: 2,
        hero_opacity: None,
        hero_move_speed: None,
        hero_route: None,
        hero_height,
        attachments: wolf_core::PictureAttachments::default(),
        followers: Vec::new(),
        masked_characters: None,
    };
    let saved_event = |height| wolf_core::SavedEvent {
        tile: None,
        forced_route: None,
        id: 7,
        position: (2, 2),
        graphic: String::new(),
        direction: 2,
        erased: false,
        live: None,
        route_index: None,
        move_speed: None,
        height,
    };
    let heights = |host: &EngineHost| {
        let event = host
            .events
            .actors
            .iter()
            .find(|actor| actor.event_id == Some(7))
            .map(|actor| actor.height);
        (host.events.hero.height, event)
    };
    // The game that ended in the load had left both at other heights.
    host.events.hero.height = 99;
    for actor in &mut host.events.actors {
        actor.height = 99;
    }
    host.finish_transfer(load(Some(24), vec![saved_event(12)]), true);
    assert_eq!(heights(&host), (24, Some(12)));
    // A save that says nothing of the hero's height leaves it.
    host.finish_transfer(load(None, vec![saved_event(-8)]), true);
    assert_eq!(heights(&host), (24, Some(-8)));
}

#[test]
fn a_loaded_game_waiting_for_its_map_gives_the_hero_her_opacity_when_it_arrives() {
    let (mut host, vfs, blank) = streamed_host();
    host.events.hero.opacity = 0;
    host.transfer_waiting(
        7,
        HalfPoint::of_tile(3, 4),
        FollowUp::LoadedGame {
            panorama: None,
            events: Vec::new(),
            tiles: None,
            direction: 2,
            hero_opacity: Some(u8::MAX),
            hero_move_speed: None,
            hero_route: None,
            hero_height: None,
            attachments: wolf_core::PictureAttachments::default(),
            followers: Vec::new(),
            masked_characters: None,
        },
    );
    assert_eq!(host.events.hero.opacity, 0, "not before the map is there");
    vfs.insert("MapData/Map007.mps", blank);
    assert_eq!(host.resume_pending_transfer(), Ok(true));
    assert_eq!(host.events.hero.opacity, u8::MAX);
}

#[test]
fn a_loaded_game_whose_map_the_archive_lacks_is_skipped_at_once() {
    let (mut host, _vfs, _blank) = streamed_host();
    let warnings = Rc::new(RefCell::new(Vec::new()));
    let sink = warnings.clone();
    host.set_warning_sink(Box::new(move |message| {
        sink.borrow_mut().push(message.to_owned());
    }));
    host.transfer_waiting(
        40,
        HalfPoint::of_tile(3, 4),
        FollowUp::LoadedGame {
            panorama: None,
            events: Vec::new(),
            tiles: None,
            direction: 8,
            hero_opacity: None,
            hero_move_speed: None,
            hero_route: None,
            hero_height: None,
            attachments: wolf_core::PictureAttachments::default(),
            followers: Vec::new(),
            masked_characters: None,
        },
    );
    assert_eq!(host.pending_transfer(), None);
    assert_eq!(
        *warnings.borrow(),
        ["loaded position skipped: MapNotFound { map_id: 40 }"]
    );
    assert_eq!(host.player.facing, Direction::Up);
}

#[test]
fn a_return_to_the_title_waits_for_the_start_map() {
    let (mut host, vfs, blank) = streamed_host();
    host.start.map_id = Some(7);
    host.start.at = (2, 2);
    host.player.facing = Direction::Left;
    host.return_to_title();
    assert_eq!(
        host.pending_transfer(),
        Some(PendingTransfer {
            target_map_id: 7,
            at: HalfPoint::of_tile(2, 2)
        })
    );
    // The start map is not on screen until it is here.
    assert_ne!(host.events.map_id, 7);
    vfs.insert("MapData/Map007.mps", blank);
    assert_eq!(host.resume_pending_transfer(), Ok(true));
    assert_eq!(host.events.map_id, 7);
    assert_eq!(host.player.facing, Direction::Down);
}

/// A start off its map (a title that hides the hero): the boot takes it as it is, so the
/// return to the title does too, whether Map 0 is at hand or still downloading. Command 130
/// stays bounds-checked.
#[test]
fn a_soft_reset_loads_a_start_map_whose_start_is_off_the_map() {
    for downloading in [false, true] {
        let (_, vfs, blank) = streamed_host();
        let mut host = host_running_at_boot(vec![boot_command(101, Vec::new(), Some("Hello"))]);
        host.files = Some(vfs.clone());
        host.events.map_id = 1;
        host.start.map_id = Some(0);
        host.start.at = (-1, 0);
        for _ in 0..10 {
            host.step();
        }
        assert!(
            host.events.shown_message().is_some(),
            "Map 1 is mid-message"
        );
        host.choice_touch_row = Some(Some(1));
        host.swipe_queue.push_back(Swipe::Down);
        host.swipe_gap = true;
        host.assist_pulse = (true, true);
        host.drag_at = Some((3, 4));
        host.failed_probe_root = Some((Some(1), 2));
        let warnings = Rc::new(RefCell::new(Vec::new()));
        let sink = warnings.clone();
        host.set_warning_sink(Box::new(move |message| {
            sink.borrow_mut().push(message.to_owned());
        }));
        if !downloading {
            vfs.insert("MapData/Map000.mps", blank.clone());
        }

        host.soft_reset();

        assert_eq!(host.choice_touch_row, None);
        assert!(host.swipe_queue.is_empty() && !host.swipe_gap);
        assert_eq!(host.assist_pulse, (false, false));
        assert_eq!((host.drag_at, host.failed_probe_root), (None, None));
        if downloading {
            assert!(host.pending_transfer().is_some());
            vfs.insert("MapData/Map000.mps", blank.clone());
            assert_eq!(host.resume_pending_transfer(), Ok(true));
        }
        assert_eq!(host.pending_transfer(), None);
        assert_eq!(host.events.map_id, 0);
        assert_eq!(
            (host.player.tile_x, host.player.tile_y, host.player.facing),
            (-1, 0, Direction::Down)
        );
        host.step();
        assert!(host.events.shown_message().is_none());
        assert!(host.events.shown_choices().is_none());
        assert_eq!(*warnings.borrow(), Vec::<String>::new());

        vfs.insert("MapData/Map007.mps", blank);
        assert_eq!(
            host.transfer_to(7, HalfPoint::of_tile(-1, 0)),
            Err(TransferError::OutOfBounds {
                map_id: 7,
                x: -1,
                y: 0
            })
        );
    }
}

/// A transfer still waiting for its map does not outlive the game that asked for it.
#[test]
fn a_return_to_the_title_drops_a_transfer_still_waiting() {
    let (mut host, vfs, blank) = streamed_host();
    host.start.map_id = Some(host.events.map_id);
    assert!(host.transfer_to(7, HalfPoint::of_tile(3, 4)).is_err());
    host.return_to_title();
    assert_eq!(host.pending_transfer(), None);
    vfs.insert("MapData/Map007.mps", blank);
    assert_eq!(host.resume_pending_transfer(), Ok(false));
}

/// A clock the test moves by hand.
#[derive(Default)]
struct FakeClock(std::cell::Cell<u64>);

impl wolf_core::play_time::MonotonicClock for FakeClock {
    fn now_ms(&self) -> u64 {
        self.0.get()
    }
}

fn host_with_clock() -> (EngineHost, Rc<FakeClock>) {
    let clock = Rc::new(FakeClock::default());
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    host.set_clock(clock.clone());
    (host, clock)
}

fn system(host: &EngineHost, n: u32) -> i32 {
    host.events.world.variables.system_var(n)
}

const FRAMES: u32 = 28;
const SECONDS: u32 = 29;
const MILLIS: u32 = 30;

#[test]
fn the_play_time_follows_the_clock_whatever_the_tick_count() {
    let (mut host, clock) = host_with_clock();
    for _ in 0..100 {
        host.step();
    }
    assert_eq!((system(&host, FRAMES), system(&host, SECONDS)), (100, 0));
    clock.0.set(1000);
    host.step();
    assert_eq!((system(&host, FRAMES), system(&host, SECONDS)), (101, 1));
    assert_eq!(system(&host, MILLIS), 0);
    // Ten seconds in a single tick: a slow device does not slow the time.
    clock.0.set(11_000);
    host.step();
    assert_eq!((system(&host, FRAMES), system(&host, SECONDS)), (102, 11));
    // The milliseconds are those inside the second.
    clock.0.set(11_250);
    host.step();
    assert_eq!((system(&host, SECONDS), system(&host, MILLIS)), (11, 250));
}

#[test]
fn an_event_write_to_the_play_time_is_counted_on_from() {
    let (mut host, clock) = host_with_clock();
    clock.0.set(1000);
    host.step();
    let scope = wolf_core::variables::EventScope {
        map_id: 0,
        event_id: 0,
    };
    assert!(host.events.world.variables.set_int(scope, 9_000_029, 3600));
    clock.0.set(3000);
    host.step();
    assert_eq!(system(&host, SECONDS), 3602);
}

#[test]
fn a_window_that_is_not_active_does_not_count() {
    let (mut host, clock) = host_with_clock();
    clock.0.set(2000);
    host.step();
    host.set_window_active(false);
    clock.0.set(600_000);
    host.step();
    assert_eq!(system(&host, SECONDS), 2);
    host.set_window_active(true);
    clock.0.set(601_000);
    host.step();
    assert_eq!(system(&host, SECONDS), 3);
}

#[test]
fn returning_to_the_title_keeps_the_play_time() {
    let (mut host, clock) = host_with_clock();
    clock.0.set(5000);
    host.step();
    host.return_to_title();
    assert_eq!(system(&host, SECONDS), 5);
    clock.0.set(6000);
    host.step();
    assert_eq!(system(&host, SECONDS), 6);
}

#[test]
fn the_standing_hero_is_drawn_on_the_column_its_route_commands_left() {
    // Route commands 50 to 52 on the hero (a game's own attack or fright pose) pick the sheet
    // column it stands on; walking brings back the walk cycle.
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    host.render();
    let neutral = host.framebuffer.pixels.clone();
    host.events.hero.pattern = 0;
    host.render();
    assert_ne!(host.framebuffer.pixels, neutral, "the left foot column");
    host.events.hero.pattern = 1;
    host.render();
    assert_eq!(host.framebuffer.pixels, neutral, "back on the neutral one");
}

#[test]
fn a_tap_walk_does_not_start_while_a_direction_key_is_switched_off() {
    // Command 126 locks the hero (a button-mashing escape a parallel event runs): Game.exe's hero
    // stays put, so the host's tap walk, a run of those key presses, must not move it either.
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    for _ in 0..30 {
        host.step();
    }
    let tile = (host.player.tile_x + 2, host.player.tile_y);
    assert!(host.events.world.key_permissions.apply(0x1F0));
    assert!(!host.start_tap_to_walk(tile), "locked: no walk");
    assert!(!host.is_tap_walking());
    // Back on, it starts, and a lock that comes mid-walk ends it.
    assert!(host.events.world.key_permissions.apply(0xF0));
    assert!(host.start_tap_to_walk(tile));
    assert!(host.is_tap_walking());
    assert!(host.events.world.key_permissions.apply(0x1F0));
    host.step();
    assert!(!host.is_tap_walking(), "locked mid-walk: the walk ends");
}

#[test]
fn a_five_pattern_hero_is_drawn_on_the_neutral_column_2() {
    // A sheet of 5 patterns stands on its middle column (2), not on column 1 of the
    // three-pattern layout.
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    host.events
        .set_character_settings(wolf_core::actor::CharacterSettings {
            pattern_count: 5,
            ..Default::default()
        });
    host.player.set_pattern_count(5);
    assert_eq!(host.events.hero.pattern, 2);
    host.render();
    let neutral = host.framebuffer.pixels.clone();
    host.events.hero.pattern = 1;
    host.render();
    assert_ne!(
        host.framebuffer.pixels, neutral,
        "column 1 is not the neutral one"
    );
    host.events.hero.pattern = 2;
    host.render();
    assert_eq!(host.framebuffer.pixels, neutral);
}

/// Asks the host's bilinear cache often enough for `file` stretched to 40 x 30 to cache it.
fn cache_a_stretch(host: &mut EngineHost, file: &str) {
    let texture = host.picture_textures[file].clone();
    let cell = wolf_render::Rect::new(0, 0, texture.width, texture.height);
    let cache = host.bilinear_cache.get_mut();
    for _ in 0..wolf_render::BUILD_AFTER_REQUESTS {
        cache.get(file, &texture, cell, (40, 30), (false, false));
    }
}

#[test]
fn a_filtered_picture_is_filtered_once_and_again_only_for_a_new_texture() {
    use wolf_core::picture::{PictureAction, PictureCommand};
    use wolf_core::picture_effect::{PictureEffect, PictureFilter};
    let filter = |host: &mut EngineHost, id: i32| {
        host.events.world.pictures.apply(PictureCommand {
            ids: (id, id),
            delay: 0,
            action: PictureAction::Effect(PictureEffect::Filter(PictureFilter::Invert)),
        });
    };
    let mut host = host_with_pictures();
    show_picture(&mut host, 1, "Picture/A.png");
    filter(&mut host, 1);
    host.step();
    host.render();
    host.render();
    assert_eq!(host.filtered_pictures.builds(), 1);
    // A is red: inverted, it is cyan on the frame.
    assert_eq!(host.shown_frame().pixels[0], Color::rgb(0, 255, 255));
    // The budget drops A once nothing shows it, and its filtered image with it.
    erase_picture(&mut host, 1);
    show_picture(&mut host, 2, "Picture/B.png");
    host.set_texture_budget(Some(1));
    host.step();
    assert!(host.filtered_pictures.is_empty());
    // A screenshot recaptured is a new texture under the same name.
    for builds in [2, 3] {
        show_picture(&mut host, 3, "<SCREENSHOT>");
        filter(&mut host, 3);
        host.step();
        host.render();
        assert_eq!(host.filtered_pictures.builds(), builds);
        assert_eq!(host.filtered_pictures.len(), 1);
    }
    // Memory pressure empties it, shown pictures included.
    host.trim_memory(MemoryPressureLevel::Critical);
    assert!(host.filtered_pictures.is_empty());
}

#[test]
fn the_bilinear_cache_forgets_a_picture_whose_texture_is_replaced_or_dropped() {
    let mut host = host_with_pictures();
    show_picture(&mut host, 1, "Picture/A.png");
    show_picture(&mut host, 2, "Picture/B.png");
    host.step();
    cache_a_stretch(&mut host, "Picture/A.png");
    cache_a_stretch(&mut host, "Picture/B.png");
    assert_eq!(host.bilinear_cache.borrow().len(), 2);
    // A stays while its texture does: a step changes nothing.
    host.step();
    assert_eq!(host.bilinear_cache.borrow().len(), 2);
    // The budget drops A once nothing shows it, and its stretch with it.
    erase_picture(&mut host, 1);
    host.set_texture_budget(Some(1));
    host.step();
    assert_eq!(kept_pictures(&host), ["Picture/B.png"]);
    assert_eq!(host.bilinear_cache.borrow().len(), 1);
    // A screenshot recaptured is a new texture under the same name.
    host.framebuffer.pixels.fill(Color::rgb(10, 20, 30));
    show_picture(&mut host, 3, "<SCREENSHOT>");
    host.step();
    cache_a_stretch(&mut host, "<SCREENSHOT>");
    assert_eq!(host.bilinear_cache.borrow().len(), 2);
    show_picture(&mut host, 3, "<SCREENSHOT>");
    host.step();
    assert_eq!(host.bilinear_cache.borrow().len(), 1, "recaptured");
    // Memory pressure empties it, shown pictures included.
    host.trim_memory(MemoryPressureLevel::Critical);
    assert!(host.bilinear_cache.borrow().is_empty());
    assert_eq!(host.bilinear_cache.borrow().bytes(), 0);
}

#[test]
fn the_trace_ring_records_while_on_and_leaves_a_foreign_sink_alone() {
    let mut host = quiet_host();
    host.set_trace_ring_enabled(true);
    assert!(host.events.world.trace.is_on());
    host.events.world.trace.command(&wolf_core::CommandTrace {
        event: 1,
        page: 0,
        common_event: None,
        code: 121,
        ip: 0,
        args: &[],
    });
    assert_eq!(host.recent_trace().len(), 1);
    host.set_trace_ring_enabled(false);
    assert!(!host.events.world.trace.is_on());
    assert!(host.recent_trace().is_empty());
    // A sink a tool attached stays attached through both switches.
    let foreign = wolf_core::TraceHandle::new(Rc::new(RefCell::new(wolf_core::NoopTraceSink)));
    host.events.world.trace = foreign.clone();
    host.set_trace_ring_enabled(true);
    assert!(host.events.world.trace.shares(&foreign));
    host.set_trace_ring_enabled(false);
    assert!(host.events.world.trace.shares(&foreign));
}

/// A host whose `Picture/red.png` is one red pixel, showing it 4 x 4 as picture 5 at `(0, 0)`
/// with its image loaded.
fn host_with_red_picture() -> EngineHost {
    use wolf_core::picture::{PictureAction, PictureChange, PictureCommand, PictureSource};
    let mut files = MemoryFiles::new();
    files.insert("Picture/red.png", RED_PNG.to_vec());
    let mut game = AssetLoader::load_from(None);
    game.files = Some(Arc::new(files));
    let mut host = EngineHost::new(game);
    host.picture_bilinear = false;
    host.events.world.pictures.apply(PictureCommand {
        ids: (5, 5),
        delay: 0,
        action: PictureAction::Show {
            source: PictureSource::File("Picture/red.png".to_owned()),
            change: PictureChange {
                x: Some(0),
                y: Some(0),
                zoom_width: Some(400),
                zoom_height: Some(400),
                ..PictureChange::default()
            },
        },
    });
    host.step();
    host.render();
    host
}

fn attach_to_hero(host: &mut EngineHost, layer: i32, no_map_zoom: bool) {
    use wolf_core::actor::RouteTarget;
    use wolf_core::picture::{AttachOp, PictureAttach};
    host.events.world.pictures.attachments_mut().apply(
        RouteTarget::Hero,
        PictureAttach {
            picture: 5,
            op: AttachOp::from_layer(layer),
            no_map_zoom,
        },
    );
}

/// The hero's screen anchor in the frame drawn: the middle of its tile's bottom edge.
fn hero_anchor(host: &EngineHost) -> (i32, i32) {
    let tile = host.tile_size;
    let (x, y) = host.player.render_position(tile as f32);
    let (camera, _) = host.scene_cameras();
    let (x, y) = camera.world_to_screen(x, y);
    let tile = i32::try_from(tile).unwrap();
    (x + tile / 2, y + tile)
}

fn is_red(host: &EngineHost, (x, y): (i32, i32)) -> bool {
    let pixel = host
        .framebuffer
        .get_pixel(u32::try_from(x).unwrap(), u32::try_from(y).unwrap());
    pixel.is_some_and(|p| p.r > 200 && p.g < 50 && p.b < 50)
}

#[test]
fn a_picture_attached_to_the_hero_is_drawn_from_its_feet() {
    let mut host = host_with_red_picture();
    assert!(is_red(&host, (1, 1)), "shown at its own place");
    attach_to_hero(&mut host, 2, false);
    host.step();
    host.render();
    let (x, y) = hero_anchor(&host);
    assert!(x > 8 && y > 8, "the hero stands away from the corner");
    assert!(!is_red(&host, (1, 1)), "no longer at its own place");
    assert!(is_red(&host, (x + 1, y + 1)));
    assert!(is_red(&host, (x + 3, y + 3)));
    assert!(!is_red(&host, (x + 5, y + 5)));
    // In front of the hero (the character pass) it is still drawn there.
    attach_to_hero(&mut host, 1, false);
    host.step();
    host.render();
    assert!(is_red(&host, (x + 1, y + 1)));
    // Taken off the hero: back at its own place.
    attach_to_hero(&mut host, -99, false);
    host.step();
    host.render();
    assert!(is_red(&host, (1, 1)));
    assert!(!is_red(&host, (x + 1, y + 1)));
}

#[test]
fn a_picture_attached_to_the_hero_scales_with_the_map_zoom_unless_told_not_to() {
    let mut host = host_with_red_picture();
    attach_to_hero(&mut host, 2, false);
    let (x, y) = hero_anchor(&host);
    // Centered 10 pixels up and left of the hero's feet.
    let (cx, cy) = (x - 10, y - 10);
    host.events.world.map_zoom.change(cx, cy, 200, 0);
    host.step();
    host.render();
    // The zoomed camera may clamp elsewhere: the anchor is read again.
    let (x, y) = hero_anchor(&host);
    // The anchor moves with the zoom (`a + (a - c)`) and the picture doubles: 8 x 8.
    let (px, py) = (x + (x - cx), y + (y - cy));
    assert!(is_red(&host, (px + 1, py + 1)));
    assert!(is_red(&host, (px + 6, py + 6)));
    attach_to_hero(&mut host, 2, true);
    host.step();
    host.render();
    assert!(is_red(&host, (px + 1, py + 1)));
    assert!(!is_red(&host, (px + 6, py + 6)), "4 x 4 whatever the zoom");
}

/// `assisted_choices` in a window 20 pixels wider than its text on each side.
fn wide_assisted_choices() -> EngineHost {
    let mut host = assisted_choices(0x32);
    host.events
        .world
        .variables
        .system
        .insert(wolf_core::system_info::SYSTEM_CHOICE_MARGIN_X, 20);
    host.step();
    host
}

/// A point of row `row`'s height, in the window's box but past what Game.exe's mouse hits.
fn beside_the_text(host: &EngineHost, row: usize) -> (i32, i32) {
    let hit = host.choice_hit_layout().expect("a choice window is open");
    let point = (hit.x + hit.width + 15, row_center(host, row).1);
    let settings = ChoiceHitSettings::of(&host.events.world.variables);
    assert!(point.0 <= hit.window_left + hit.window_width, "{hit:?}");
    assert_eq!(hit.option_at(point, settings), None, "past the native box");
    point
}

#[test]
fn a_tap_beside_a_choices_text_inside_the_window_answers_that_row() {
    let mut host = wide_assisted_choices();
    let beside = beside_the_text(&host, 1);
    assert!(host.assist_tap(Tap::One(beside)));
    assert_eq!(cursor(&host), Some(1));
    host.step();
    assert_eq!(host.events.interpreter.choices(), None, "answered");
}

#[test]
fn a_hover_beside_a_choices_text_moves_the_cursor_to_that_row() {
    let mut host = wide_assisted_choices();
    let mut mouse = Mouse::new();
    let beside = beside_the_text(&host, 1);
    mouse.move_to(&mut host, beside);
    assert_eq!(cursor(&host), Some(1));
    assert!(host.events.interpreter.choices().is_some(), "no Confirm");
}

#[test]
fn the_window_that_reads_the_mouse_itself_keeps_the_native_hit_box() {
    let mut host = mouse_choices();
    host.events
        .world
        .variables
        .system
        .insert(wolf_core::system_info::SYSTEM_CHOICE_MARGIN_X, 20);
    host.step();
    let beside = beside_the_text(&host, 1);
    host.input = mouse_at(beside, false);
    host.step();
    assert_eq!(cursor(&host), Some(0));
}

/// A script screen of `rows` rows, with tap probing on and the cursor on the first.
fn probed_list(rows: i32) -> EngineHost {
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    host.touch_navigation = true;
    host.tap_assist = true;
    host.probe_taps = true;
    let scope = wolf_core::EventScope {
        map_id: 1,
        event_id: wolf_core::NO_MAP_EVENT,
    };
    let screen = crate::probe::tests::Screen::new(rows);
    host.events.interpreter.start(scope, &screen.commands());
    run(&mut host, 8);
    assert!(host.script_ui_active());
    host
}

fn list_row(row: i32) -> (i32, i32) {
    (40, 11 + 12 * row)
}

fn bar_at(host: &EngineHost) -> (i32, i32) {
    let bar = host
        .events
        .world
        .pictures
        .get(10)
        .expect("the bar")
        .target();
    (bar.x, bar.y)
}

/// Runs until the presses of a probe are made and the screen reads the keys again.
fn finish_the_path(host: &mut EngineHost) {
    for _ in 0..1000 {
        host.step();
        if !host.is_probe_replaying() {
            break;
        }
    }
    run(host, 8);
}

#[test]
fn a_list_too_long_to_explore_keeps_its_partial_map_for_hover_and_tap() {
    // Forty presses deep is as far as a map goes.
    let mut host = probed_list(50);
    let mut mouse = Mouse::new();
    for _ in 0..600 {
        mouse.move_to(&mut host, list_row(3));
        if !matches!(host.touch_map, TouchMap::Building { .. } | TouchMap::None)
            && bar_at(&host) == list_row(3)
        {
            break;
        }
    }
    let TouchMap::Ready { map, .. } = &host.touch_map else {
        panic!("the partial map was dropped");
    };
    assert!(!map.is_complete());
    assert_eq!(map.len(), 41);
    assert_eq!(bar_at(&host), list_row(3), "the hover selects");
    // The mouse goes: a hover left on a row would pull the cursor back to it after each tap.
    host.drag = DragMode::Idle;
    host.drag_at = None;
    run(&mut host, 8);
    // To the last row found, whose own keys were never tried, and back from it by the map.
    let probes = host.probe_log().runs;
    for row in [40, 2] {
        assert!(host.assist_tap(Tap::One(list_row(row))));
        finish_the_path(&mut host);
        assert_eq!(bar_at(&host), list_row(row));
    }
    assert_eq!(host.probe_log().runs, probes, "the map served the taps");
    assert_eq!(host.probe_log().replays_diverged, 0);
    // A row past the map is left to a probe of its own, which is near enough from row 38.
    assert!(host.assist_tap(Tap::One(list_row(38))));
    finish_the_path(&mut host);
    assert!(host.assist_tap(Tap::One(list_row(43))));
    assert_eq!(host.probe_log().runs, probes + 1);
    finish_the_path(&mut host);
    assert_eq!(bar_at(&host), list_row(43));
}

#[test]
fn a_confirming_tap_is_not_dropped_in_the_gap_after_a_press() {
    let mut host = probed_list(4);
    host.swipe_gap = true;
    assert!(host.assist_tap(Tap::One(list_row(0))));
    assert_eq!(host.assist_pulse, (true, false), "on the cursor: Confirm");

    // The same with nothing to choose.
    let mut host = probed_list(1);
    host.swipe_gap = true;
    assert!(host.assist_tap(Tap::One((200, 200))));
    assert_eq!(host.assist_pulse, (true, false));

    // A path found in the gap waits it out and is pressed in full.
    let mut host = probed_list(4);
    host.swipe_gap = true;
    assert!(host.assist_tap(Tap::One(list_row(2))));
    finish_the_path(&mut host);
    assert_eq!(bar_at(&host), list_row(2));
}

#[test]
fn a_tap_adds_nothing_while_a_press_or_a_confirm_is_still_to_be_made() {
    let mut host = probed_list(4);
    host.swipe_queue.push_back(Swipe::Down);
    assert!(host.assist_tap(Tap::One(list_row(0))));
    assert_eq!(host.assist_pulse, (false, false));
    host.swipe_queue.clear();
    host.assist_pulse = (false, true);
    assert!(host.assist_tap(Tap::One(list_row(0))));
    assert_eq!(host.assist_pulse, (false, true));
    assert_eq!(host.probe_log().runs, 0);
}

/// Whether margin tap pressed nothing: no pulse, no walk.
fn margin_tap_does_nothing(host: &mut EngineHost) -> bool {
    !host.assist_tap(Tap::Margin)
        && host.assist_pulse == (false, false)
        && !host.is_tap_walking()
        && host.tap_ring.is_none()
}

#[test]
fn a_margin_tap_advances_a_message_and_starts_no_walk() {
    let mut host = assisted_message();
    let start = (host.player.tile_x, host.player.tile_y);
    assert!(host.assist_tap(Tap::Margin));
    assert_eq!(host.assist_pulse, (true, false));
    host.step();
    assert_eq!(host.events.shown_message(), None, "closed by the press");
    run(&mut host, 30);
    assert!(!host.is_tap_walking());
    assert_eq!(host.tap_ring, None);
    assert_eq!((host.player.tile_x, host.player.tile_y), start);
}

#[test]
fn the_margin_tap_setting_off_leaves_the_message_shown() {
    let mut host = assisted_message();
    assert!(host.margin_taps, "on by default");
    host.margin_taps = false;
    assert!(margin_tap_does_nothing(&mut host));
    host.step();
    assert!(host.events.shown_message().is_some(), "still shown");
    host.margin_taps = true;
    assert!(host.assist_tap(Tap::Margin));
    assert_eq!(host.assist_pulse, (true, false));
}

#[test]
fn a_margin_tap_with_no_message_or_no_assist_does_nothing() {
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    host.tap_assist = true;
    run(&mut host, 30);
    assert!(margin_tap_does_nothing(&mut host), "on the map");

    let mut host = assisted_message();
    host.tap_assist = false;
    assert!(margin_tap_does_nothing(&mut host), "the assist is off");
    host.tap_assist = true;
    host.events
        .world
        .variables
        .system
        .insert(wolf_core::system_info::SYSTEM_ALLOW_MOUSE_ON_WINDOWS, 1);
    assert!(
        margin_tap_does_nothing(&mut host),
        "the windows read the mouse"
    );
    host.step();
    assert!(host.events.shown_message().is_some());
}

#[test]
fn a_margin_tap_never_confirms_a_choice() {
    let mut host = assisted_choices(0x32);
    assert!(margin_tap_does_nothing(&mut host));
    host.step();
    assert_eq!(cursor(&host), Some(0), "still waiting for an answer");
}

#[test]
fn a_margin_tap_never_works_a_script_screen() {
    let mut host = script_screen();
    host.tap_assist = true;
    assert!(margin_tap_does_nothing(&mut host));
    run(&mut host, 3);
    assert_eq!(pressed(&host, 0), 0);
}

#[test]
fn a_press_with_a_direction_held_starts_no_walk() {
    let (mut host, _) = dashing_game(TapDashMode::Off);
    let mut input = InputSnapshot {
        mouse: wolf_core::MouseState {
            x: 240,
            y: 130,
            left: true,
            ..wolf_core::MouseState::NONE
        },
        down: true,
        ..InputSnapshot::default()
    };
    host.update_tap_to_walk(&input);
    assert!(!host.is_tap_walking());
    assert_eq!(host.tap_ring, None);
    // The same press without the direction walks.
    input.down = false;
    input.mouse.left = false;
    host.update_tap_to_walk(&input);
    input.mouse.left = true;
    host.update_tap_to_walk(&input);
    assert!(host.is_tap_walking());
}

/// A synthetic game at rest whose tap walks run as `mode` says, and the hero's tile.
fn dashing_game(mode: TapDashMode) -> (EngineHost, (i32, i32)) {
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    run(&mut host, 30);
    host.tap_dash_mode = mode;
    let hero = (host.player.tile_x, host.player.tile_y);
    (host, hero)
}

/// Whether the game would be given Sub by the next tick.
fn feeds_sub(host: &mut EngineHost) -> bool {
    host.tick_input().0.sub
}

#[test]
fn a_double_tap_on_the_same_or_the_next_tile_runs_the_walk() {
    for beside in [0, 1] {
        let (mut host, (x, y)) = dashing_game(TapDashMode::DoubleTap);
        assert!(host.start_tap_to_walk((x + 5, y)));
        assert!(!feeds_sub(&mut host), "one tap walks");
        run(&mut host, 8);
        assert!(host.start_tap_to_walk((x + 5 + beside, y)));
        assert!(feeds_sub(&mut host), "{beside} tiles apart");
        run(&mut host, 3);
        assert!(feeds_sub(&mut host), "held for as long as the walk lasts");
    }
}

#[test]
fn a_second_tap_that_is_late_or_far_walks() {
    for (late, aside, runs) in [(30, 0, true), (31, 0, false), (0, 2, false)] {
        let (mut host, (x, y)) = dashing_game(TapDashMode::DoubleTap);
        assert!(host.start_tap_to_walk((x + 5, y)));
        host.tick_count += late;
        assert!(host.start_tap_to_walk((x + 5 + aside, y)));
        assert_eq!(
            feeds_sub(&mut host),
            runs,
            "{late} ticks, {aside} tiles apart"
        );
    }
}

#[test]
fn a_running_walk_lets_go_of_sub_on_arrival() {
    let (mut host, (x, y)) = dashing_game(TapDashMode::DoubleTap);
    assert!(host.start_tap_to_walk((x + 2, y)));
    assert!(host.start_tap_to_walk((x + 2, y)));
    assert!(feeds_sub(&mut host));
    run(&mut host, 120);
    assert_eq!((host.player.tile_x, host.player.tile_y), (x + 2, y));
    assert!(!host.is_tap_walking());
    assert!(!host.tap_dashing);
    assert!(!feeds_sub(&mut host));
}

#[test]
fn a_cancelled_run_lets_go_of_sub_and_the_next_walk_does_not_run() {
    let (mut host, (x, y)) = dashing_game(TapDashMode::AutoFar);
    assert!(host.start_tap_to_walk((x + 6, y)));
    assert!(feeds_sub(&mut host));
    host.cancel_tap_to_walk();
    assert!(!host.tap_dashing);
    assert!(!feeds_sub(&mut host));
    assert!(host.start_tap_to_walk((x + 1, y)));
    assert!(!feeds_sub(&mut host));
}

#[test]
fn a_far_tap_runs_on_its_own_in_the_auto_mode() {
    for (offset, runs) in [((3, 0), false), ((4, 0), true), ((2, 2), true)] {
        let (mut host, (x, y)) = dashing_game(TapDashMode::AutoFar);
        assert!(host.start_tap_to_walk((x + offset.0, y + offset.1)));
        assert_eq!(feeds_sub(&mut host), runs, "{offset:?}");
    }
}

#[test]
fn no_tap_walk_runs_with_the_dash_off() {
    let (mut host, (x, y)) = dashing_game(TapDashMode::Off);
    assert!(host.start_tap_to_walk((x + 8, y)));
    assert!(host.start_tap_to_walk((x + 8, y)));
    assert!(!feeds_sub(&mut host));
}

#[test]
fn a_run_holds_sub_on_no_tick_that_ends_the_walk() {
    let (mut host, (x, y)) = dashing_game(TapDashMode::AutoFar);
    assert!(host.start_tap_to_walk((x + 6, y)));
    for key in [
        InputSnapshot {
            up: true,
            ..InputSnapshot::NONE
        },
        InputSnapshot {
            cancel: true,
            ..InputSnapshot::NONE
        },
    ] {
        host.input = key;
        assert!(!feeds_sub(&mut host), "{key:?}");
    }
    host.input = InputSnapshot::NONE;
    assert!(feeds_sub(&mut host));
    // A message that starts on the way ends the walk in this tick: Sub is not its to read.
    let scope = wolf_core::EventScope {
        map_id: host.events.map_id,
        event_id: wolf_core::NO_MAP_EVENT,
    };
    let message = EventCommand {
        command_type: 101,
        int_args: Vec::new(),
        branch_depth: 0,
        str_args: vec![WolfString::new("Halt!")],
        route: None,
    };
    host.events.interpreter.start(scope, &[message]);
    assert!(!feeds_sub(&mut host));
    host.step();
    assert!(!host.is_tap_walking());
    assert!(!host.tap_dashing);
}

/// A way off the map as it was, given the hero's tile.
type Leave = fn(&mut EngineHost, (i32, i32));

#[test]
fn a_tap_before_a_transfer_or_a_title_return_is_no_half_of_a_double_tap() {
    let leave: [Leave; 2] = [
        |host, (x, y)| {
            let map_id = host.events.map_id;
            host.transfer(map_id, x, y).expect("within the map");
        },
        |host, _| host.return_to_title(),
    ];
    for leave in leave {
        let (mut host, (x, y)) = dashing_game(TapDashMode::DoubleTap);
        assert!(host.start_tap_to_walk((x + 3, y)));
        leave(&mut host, (x, y));
        run(&mut host, 2);
        assert!(host.start_tap_to_walk((x + 3, y)));
        assert!(!feeds_sub(&mut host));
    }
}

/// A game with maps 1 to 3 and the panorama list `Fog/a.png`, `Fog/b.png`: map 1 shows row 0,
/// map 2 keeps the current panorama (-2), and map 3 names row 9, which the list does not have.
fn host_with_panorama_maps() -> EngineHost {
    use wolf_parsers::{DbDataEntry, DbFieldSchema, DbType, DbValueIndex, WolfDatabase};
    let field = |name: &str, value_index| DbFieldSchema {
        name: WolfString::new(name),
        field_type: 0,
        unknown1: WolfString::default(),
        string_args: Vec::new(),
        int_args: Vec::new(),
        default_value: 0,
        value_index,
    };
    let row = |int_values: Vec<i32>, strings: &[&str]| DbDataEntry {
        name: WolfString::default(),
        int_values,
        string_values: strings.iter().map(|s| WolfString::new(*s)).collect(),
    };
    let db_type = |name: &str, fields, data| DbType {
        name: WolfString::new(name),
        description: WolfString::default(),
        fields,
        data,
        name_source: 0,
        index_infos: Vec::new(),
    };
    let blank = std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../wolf-parsers/tests/fixtures/blank_project/Data/MapData/Courtyard.mps"),
    )
    .unwrap();
    let mut files = MemoryFiles::new();
    files.insert("Fog/a.png", RED_PNG.to_vec());
    files.insert("Fog/b.png", RED_PNG.to_vec());
    for map in 1..=3 {
        files.insert(&format!("MapData/Map{map:03}.mps"), blank.clone());
    }
    let mut game = AssetLoader::load_from(None);
    game.files = Some(Arc::new(files));
    let mut host = EngineHost::new(game);
    let map_row = |panorama: i32| row(vec![0, 0, 0, panorama, 0], &["", "", ""]);
    let mut types: Vec<_> = (0..=wolf_core::PANORAMA_IMAGE_TYPE)
        .map(|n| db_type(&format!("Type {n}"), Vec::new(), Vec::new()))
        .collect();
    types[0] = db_type(
        "Map Settings",
        vec![
            field("Map Filename", DbValueIndex::String(0)),
            field("BGM", DbValueIndex::Int(0)),
            field("BGS", DbValueIndex::Int(1)),
            field("Loop", DbValueIndex::Int(2)),
            field("Panorama Number", DbValueIndex::Int(3)),
            field("BGM File", DbValueIndex::String(1)),
            field("Unused", DbValueIndex::Int(4)),
            field("Panorama File", DbValueIndex::String(2)),
        ],
        vec![map_row(-1), map_row(0), map_row(-2), map_row(9)],
    );
    types[wolf_core::PANORAMA_IMAGE_TYPE] = db_type(
        "Panorama",
        vec![
            field("File", DbValueIndex::String(0)),
            field("Speed X", DbValueIndex::Int(0)),
            field("Speed Y", DbValueIndex::Int(1)),
            field("Scroll", DbValueIndex::Int(2)),
        ],
        vec![
            row(vec![0, 0, 1], &["Fog/a.png"]),
            row(vec![0, 0, 1], &["Fog/b.png"]),
        ],
    );
    host.events.world.databases.system = Some(
        WolfDatabase {
            is_utf8: true,
            types,
        }
        .into(),
    );
    host
}

fn panorama_variable(host: &EngineHost) -> i32 {
    host.system_var(SYSTEM_PANORAMA_NUMBER)
}

fn panorama_file(host: &EngineHost) -> Option<&str> {
    host.panorama_spec.as_ref().map(|spec| spec.file.as_str())
}

#[test]
fn a_transfer_writes_the_panorama_number_into_system_variable_66() {
    let mut host = host_with_panorama_maps();
    host.transfer_to(1, HalfPoint::of_tile(0, 0)).unwrap();
    assert_eq!(panorama_file(&host), Some("Fog/a.png"));
    assert_eq!(panorama_variable(&host), 0);
    // A map that keeps the panorama leaves the variable too.
    host.transfer_to(2, HalfPoint::of_tile(0, 0)).unwrap();
    assert_eq!(panorama_file(&host), Some("Fog/a.png"));
    assert_eq!(panorama_variable(&host), 0);
    // A row the list does not have clears it: the screen behind the map is black.
    host.transfer_to(3, HalfPoint::of_tile(0, 0)).unwrap();
    assert_eq!(panorama_file(&host), None);
    assert!(host.panorama_texture.is_none());
    assert_eq!(panorama_variable(&host), PANORAMA_NONE);
}

#[test]
fn a_loaded_game_that_records_no_panorama_clears_it_on_a_map_that_keeps_it() {
    let mut host = host_with_panorama_maps();
    host.transfer_to(1, HalfPoint::of_tile(0, 0)).unwrap();
    assert_eq!(panorama_file(&host), Some("Fog/a.png"));
    // The save itself records variable 66 as -1 (the signal carries what the save held).
    host.handle_signal(InterpreterSignal::GameLoaded {
        map_id: 2,
        x: 0,
        y: 0,
        direction: 2,
        events: Vec::new(),
        tiles: None,
        hero_opacity: None,
        hero_move_speed: None,
        hero_route: None,
        hero_height: None,
        attachments: wolf_core::PictureAttachments::default(),
        hero_half_tile: None,
        followers: Vec::new(),
        masked_characters: None,
        panorama: Some(PANORAMA_NONE),
    });
    assert_eq!(host.events.map_id, 2);
    assert_eq!(panorama_file(&host), None);
    assert!(host.panorama_texture.is_none());
    assert_eq!(panorama_variable(&host), PANORAMA_NONE);
}

#[test]
fn a_loaded_game_gives_its_characters_the_saved_mask_flags() {
    let mut host = host_with_panorama_maps();
    host.transfer_to(1, HalfPoint::of_tile(0, 0)).unwrap();
    let load = |masked_characters| FollowUp::LoadedGame {
        panorama: None,
        events: Vec::new(),
        tiles: None,
        direction: 2,
        hero_opacity: None,
        hero_move_speed: None,
        hero_route: None,
        hero_height: None,
        attachments: wolf_core::PictureAttachments::default(),
        followers: Vec::new(),
        masked_characters,
    };
    host.finish_transfer(load(Some([-2].into())), true);
    assert!(host.events.hero.mask_enabled);
    // A save that says nothing leaves the flag; one that flags no one clears it.
    host.finish_transfer(load(None), true);
    assert!(host.events.hero.mask_enabled);
    host.finish_transfer(load(Some([].into())), true);
    assert!(!host.events.hero.mask_enabled);
}

#[test]
fn a_loaded_game_shows_the_panorama_row_its_variable_names() {
    let mut host = host_with_panorama_maps();
    host.transfer_to(1, HalfPoint::of_tile(0, 0)).unwrap();
    host.handle_signal(InterpreterSignal::GameLoaded {
        map_id: 1,
        x: 0,
        y: 0,
        direction: 2,
        events: Vec::new(),
        tiles: None,
        hero_opacity: None,
        hero_move_speed: None,
        hero_route: None,
        hero_height: None,
        attachments: wolf_core::PictureAttachments::default(),
        hero_half_tile: None,
        followers: Vec::new(),
        masked_characters: None,
        panorama: Some(1),
    });
    // Map 1's settings pick row 0; the save's row 1 wins.
    assert_eq!(panorama_file(&host), Some("Fog/b.png"));
    assert_eq!(panorama_variable(&host), 1);
}

#[test]
fn a_loaded_save_without_variable_66_keeps_the_panorama_its_map_picks() {
    // A save made before variable 66 was kept holds no value for it: the loaded map's own
    // panorama stands, not the -1 the running game's variable (merged into the save's) reads.
    let mut host = host_with_panorama_maps();
    host.events
        .world
        .variables
        .system
        .insert(SYSTEM_PANORAMA_NUMBER, PANORAMA_NONE);
    host.handle_signal(InterpreterSignal::GameLoaded {
        map_id: 1,
        x: 0,
        y: 0,
        direction: 2,
        events: Vec::new(),
        tiles: None,
        hero_opacity: None,
        hero_move_speed: None,
        hero_route: None,
        hero_height: None,
        attachments: wolf_core::PictureAttachments::default(),
        hero_half_tile: None,
        followers: Vec::new(),
        masked_characters: None,
        panorama: None,
    });
    assert_eq!(panorama_file(&host), Some("Fog/a.png"));
    assert_eq!(panorama_variable(&host), 0);
}

#[test]
fn a_loaded_save_without_variable_66_leaves_the_panorama_on_a_map_that_keeps_it() {
    let mut host = host_with_panorama_maps();
    host.transfer_to(1, HalfPoint::of_tile(0, 0)).unwrap();
    assert_eq!(panorama_file(&host), Some("Fog/a.png"));
    // The running game's variable reads -1, but the save held none: nothing clears the panorama.
    host.events
        .world
        .variables
        .system
        .insert(SYSTEM_PANORAMA_NUMBER, PANORAMA_NONE);
    host.handle_signal(InterpreterSignal::GameLoaded {
        map_id: 2,
        x: 0,
        y: 0,
        direction: 2,
        events: Vec::new(),
        tiles: None,
        hero_opacity: None,
        hero_move_speed: None,
        hero_route: None,
        hero_height: None,
        attachments: wolf_core::PictureAttachments::default(),
        hero_half_tile: None,
        followers: Vec::new(),
        masked_characters: None,
        panorama: None,
    });
    assert_eq!(host.events.map_id, 2);
    assert_eq!(panorama_file(&host), Some("Fog/a.png"));
    assert!(host.panorama_texture.is_some());
    assert_eq!(panorama_variable(&host), PANORAMA_NONE);
}

#[test]
fn a_script_write_to_system_variable_66_switches_or_clears_the_panorama() {
    let mut host = host_with_panorama_maps();
    host.transfer_to(1, HalfPoint::of_tile(0, 0)).unwrap();
    let set = |host: &mut EngineHost, number| {
        host.events
            .world
            .variables
            .system
            .insert(SYSTEM_PANORAMA_NUMBER, number);
    };
    set(&mut host, 1);
    host.step();
    assert_eq!(panorama_file(&host), Some("Fog/b.png"));
    assert!(host.panorama_texture.is_some());
    set(&mut host, PANORAMA_NONE);
    host.step();
    assert_eq!(panorama_file(&host), None);
    assert!(host.panorama_texture.is_none());
    // A row the list does not have shows nothing either.
    set(&mut host, 0);
    host.step();
    assert_eq!(panorama_file(&host), Some("Fog/a.png"));
    set(&mut host, 9);
    host.step();
    assert_eq!(panorama_file(&host), None);
}

#[test]
fn a_two_finger_tap_is_no_cancel_key_while_the_game_reads_the_mouse_with_no_window() {
    let mut host = mouse_reading_game();
    host.tap_assist = true;
    game_reads_mouse(&mut host, true);
    run(&mut host, 3);
    assert!(host.events.world.mouse_polled);
    // The pointer's right click is the game's Cancel: no key press on top of it.
    assert!(!host.assist_tap(Tap::Two));
    assert_eq!(host.assist_pulse, (false, false));
    // Still owned for a while after the last read.
    game_reads_mouse(&mut host, false);
    run(&mut host, 3);
    assert!(!host.events.world.mouse_polled);
    assert!(host.mouse_hold > 0);
    assert!(!host.assist_tap(Tap::Two));
    assert_eq!(host.assist_pulse, (false, false));
    // Once the game has let go of the mouse, the tap is the Cancel key again.
    host.mouse_hold = 0;
    assert!(host.assist_tap(Tap::Two));
    assert_eq!(host.assist_pulse, (false, true));
}

#[test]
fn a_two_finger_tap_cancels_a_native_window_even_while_the_game_reads_the_mouse() {
    let mut host = assisted_message();
    host.events.world.mouse_polled = true;
    host.mouse_hold = MOUSE_OWNERSHIP_TICKS;
    assert!(host.assist_tap(Tap::Two));
    assert_eq!(host.assist_pulse, (false, true), "a message is open");

    let mut host = drag_choices(0x33);
    host.events.world.mouse_polled = true;
    host.mouse_hold = MOUSE_OWNERSHIP_TICKS;
    assert!(host.assist_tap(Tap::Two));
    host.step();
    assert_eq!(host.events.interpreter.choices(), None, "a Cancel answers");
}

// ---- video pictures driven by commands 150, 124 and 290, with their sound ----------------------

/// An event command with `int_args` and an optional string argument.
fn video_command(command_type: u32, int_args: Vec<i32>, text: &str) -> EventCommand {
    EventCommand {
        command_type,
        int_args,
        branch_depth: 0,
        str_args: if text.is_empty() {
            Vec::new()
        } else {
            vec![WolfString::new(text)]
        },
        route: None,
    }
}

/// The scope the video tests run their commands in, and where their command 124 results land.
const VIDEO_SCOPE: wolf_core::EventScope = wolf_core::EventScope {
    map_id: 1,
    event_id: wolf_core::NO_MAP_EVENT,
};

/// Variable `n` of the block command 124's results are written to in these tests.
fn video_result(host: &EngineHost, n: i32) -> i32 {
    host.events
        .world
        .variables
        .get_int(VIDEO_SCOPE, 2_000_000 + n)
}

/// Runs `commands` as one event for one engine step.
fn run_video_commands(host: &mut EngineHost, commands: &[EventCommand]) {
    host.events.interpreter.start(VIDEO_SCOPE, commands);
    host.step();
}

/// Command 150 showing the file picture `file` as picture 1.
fn show_video_command(file: &str) -> EventCommand {
    video_command(150, vec![0x00, 1], file)
}

/// Command 290 of effect `kind` (18 speed, 19 seek, 20 volume) with `value`, on picture 1.
fn video_control(kind: i32, value: i32) -> EventCommand {
    video_command(290, vec![kind << 4, 0, 1, 1, value, 0, 0], "")
}

/// Command 124 reading picture 1's `field` into result variable `n`.
fn read_picture_field(n: i32, field: i32) -> EventCommand {
    video_command(124, vec![2_000_000 + n, 0x4000, 1, field], "")
}

/// A host on a game folder holding `files`, with a [`RecordingAudio`] as its audio and a sound
/// effect volume of `se_percent` (system variable 102).
fn video_host(
    files: &[(&str, Vec<u8>)],
    se_percent: i32,
) -> (EngineHost, wolf_core::RecordingAudio) {
    let mut memory = MemoryFiles::new();
    for (name, bytes) in files {
        memory.insert(name, bytes.clone());
    }
    let mut game = AssetLoader::load_from(None);
    game.files = Some(Arc::new(memory));
    let mut host = EngineHost::new(game);
    host.events.world.variables.system.insert(102, se_percent);
    let audio = wolf_core::RecordingAudio::new();
    host.set_audio(Box::new(audio.clone()));
    (host, audio)
}

/// The position in milliseconds of the video `file`, as the player reports it.
fn video_position(host: &EngineHost, file: &str) -> i32 {
    host.videos.positions.borrow()[file]
}

#[test]
fn an_avi_shown_by_command_150_decodes_frames_and_reports_its_timing_to_command_124() {
    let file = "Picture/Clip.avi";
    let (mut host, audio) = video_host(&[(file, wolf_video::fixtures::sample_avi())], 100);
    run_video_commands(&mut host, &[show_video_command(file)]);
    assert_eq!(host.faults(), []);
    let first = host.picture_textures[file].clone();
    assert_eq!((first.width, first.height), (3, 2));
    // 10 fps video on the 60 Hz clock: a new frame every sixth step.
    for _ in 0..6 {
        host.step();
    }
    assert_ne!(
        host.picture_textures[file], first,
        "the next frame is shown"
    );
    assert_eq!(video_position(&host, file), 100);

    run_video_commands(
        &mut host,
        &[read_picture_field(0, 21), read_picture_field(1, 22)],
    );
    // The position is the one the player had when the reads ran; the length is the whole video.
    assert!((100..=video_position(&host, file)).contains(&video_result(&host, 0)));
    assert_eq!(video_result(&host, 1), 1000);
    // The AVI has no sound track: the audio engine is never asked for one.
    assert_eq!(audio.log().video_audio, vec![]);
}

#[test]
fn an_mp4_shown_by_command_150_decodes_frames_and_starts_its_sound() {
    let file = "Picture/Clip.mp4";
    let (mut host, audio) = video_host(&[(file, wolf_video::fixtures::sample_mp4())], 100);
    run_video_commands(&mut host, &[show_video_command(file)]);
    assert_eq!(host.faults(), []);
    let first = host.picture_textures[file].clone();
    assert_eq!((first.width, first.height), (32, 32));
    // 30 fps on the 60 Hz clock: a new frame every second step.
    host.step();
    host.step();
    assert_ne!(host.picture_textures[file], first);

    run_video_commands(
        &mut host,
        &[read_picture_field(0, 21), read_picture_field(1, 22)],
    );
    assert_eq!(video_result(&host, 1), 266);
    assert!(video_result(&host, 0) > 0);

    let log = audio.log();
    let [wolf_core::VideoAudioEvent::Play(played)] = log.video_audio.as_slice() else {
        panic!("one track started: {:?}", log.video_audio);
    };
    assert_eq!(played.file, file);
    assert_eq!((played.clip.sample_rate, played.clip.channels), (44_100, 1));
    assert_eq!(played.clip.samples.len(), 5 * 1024);
    assert!(!played.looping);
    assert_eq!(played.start_ms, 0);
    assert_eq!(played.state, wolf_core::VideoAudioState::default());
}

#[test]
fn command_290_pause_speed_seek_and_volume_reach_the_player_and_the_audio_engine() {
    use wolf_core::{VideoAudioEvent, VideoAudioState};
    let file = "Picture/Clip.mp4";
    // The sound effect volume is 50 %: the video's own volume is scaled by it.
    let (mut host, audio) = video_host(&[(file, wolf_video::fixtures::sample_mp4())], 50);
    run_video_commands(&mut host, &[show_video_command(file)]);
    let started = VideoAudioState {
        volume: 0.5,
        ..VideoAudioState::default()
    };
    assert_eq!(
        audio.log().video_audio.len(),
        1,
        "{:?}",
        audio.log().video_audio
    );
    let VideoAudioEvent::Play(played) = audio.log().video_audio[0].clone() else {
        panic!("the first event starts the track");
    };
    assert_eq!(played.state, started);

    // Speed 0 pauses the picture and holds the sound; the position stays.
    run_video_commands(&mut host, &[video_control(18, 0)]);
    let held = video_position(&host, file);
    for _ in 0..8 {
        host.step();
    }
    assert_eq!(video_position(&host, file), held, "a paused video holds");
    let paused = VideoAudioState {
        paused: true,
        ..started
    };
    assert_eq!(
        audio.log().video_audio.last(),
        Some(&VideoAudioEvent::State {
            file: file.to_owned(),
            state: paused
        })
    );

    // Speed 200 resumes at twice the rate, and tells the audio engine so.
    run_video_commands(&mut host, &[video_control(18, 200)]);
    let fast = VideoAudioState {
        speed: 2.0,
        ..started
    };
    assert_eq!(
        audio.log().video_audio.last(),
        Some(&VideoAudioEvent::State {
            file: file.to_owned(),
            state: fast
        })
    );
    let before = video_position(&host, file);
    for _ in 0..4 {
        host.step();
    }
    let moved = video_position(&host, file) - before;
    assert!(moved >= 100, "twice as fast: {moved} ms in 4 steps");

    // Volume 40 % of the sound effect volume 50 %.
    run_video_commands(&mut host, &[video_control(20, 40)]);
    let quiet = VideoAudioState {
        volume: 0.4 * 0.5,
        ..fast
    };
    assert_eq!(
        audio.log().video_audio.last(),
        Some(&VideoAudioEvent::State {
            file: file.to_owned(),
            state: quiet
        })
    );

    // A seek moves the player and the sound to the same position, once.
    let events = audio.log().video_audio.len();
    run_video_commands(&mut host, &[video_control(19, 100)]);
    assert!(video_position(&host, file) >= 100);
    assert_eq!(
        audio.log().video_audio[events..],
        [VideoAudioEvent::Seek {
            file: file.to_owned(),
            ms: 100
        }]
    );
    host.step();
    assert_eq!(
        audio.log().video_audio.len(),
        events + 1,
        "the seek is carried out once"
    );

    // Erasing the picture stops the sound.
    erase_picture(&mut host, 1);
    host.step();
    assert_eq!(
        audio.log().video_audio.last(),
        Some(&VideoAudioEvent::Stop {
            file: file.to_owned()
        })
    );
    assert!(!host.picture_textures.contains_key(file));
}

#[test]
fn a_replaced_audio_engine_gets_the_track_of_a_playing_video_again() {
    let file = "Picture/Clip.mp4";
    let (mut host, first) = video_host(&[(file, wolf_video::fixtures::sample_mp4())], 100);
    run_video_commands(&mut host, &[show_video_command(file)]);
    assert_eq!(first.log().video_audio.len(), 1);
    let second = wolf_core::RecordingAudio::new();
    host.set_audio(Box::new(second.clone()));
    host.step();
    assert_eq!(
        first.log().video_audio.last(),
        Some(&wolf_core::VideoAudioEvent::Stop {
            file: file.to_owned()
        }),
        "the old engine is silenced"
    );
    assert!(
        matches!(
            second.log().video_audio.as_slice(),
            [wolf_core::VideoAudioEvent::Play(_)]
        ),
        "the new one starts the track: {:?}",
        second.log().video_audio
    );
}

#[test]
fn command_130_places_the_hero_off_the_left_edge_of_its_map() {
    use wolf_parsers::EventCommand;
    let mut host = host_with_a_parallel_event();
    let map_id = i32::try_from(host.events.map_id).expect("map id");
    let command = |command_type, int_args: &[i32]| EventCommand {
        command_type,
        int_args: int_args.to_vec(),
        branch_depth: 0,
        str_args: Vec::new(),
        route: None,
    };
    // The hero's screen X (character -2, field 6) is read after the transfer.
    host.map.events[0].pages[0].commands = vec![
        command(130, &[-1, -1, 0, map_id, 0]),
        command(124, &[2_000_000, 0x1000, -2, 6]),
        command(180, &[600]),
    ];
    for _ in 0..10 {
        host.step();
    }
    assert_eq!((host.player.tile_x, host.player.tile_y), (-1, 0));
    assert_eq!(host.faults(), []);
    let tile = i32::try_from(host.tile_size).expect("tile size");
    let scope = wolf_core::variables::EventScope {
        map_id: host.events.map_id,
        event_id: host.map.events[0].id,
    };
    assert_eq!(
        host.events.world.variables.get_int(scope, 2_000_000),
        -tile / 2
    );
}

#[test]
fn command_130_caps_only_past_the_right_or_bottom_edge() {
    let place = |x, y| gameplay::runtime_position(HalfPoint { x, y }, 20, 15).map(|p| (p.x, p.y));
    assert_eq!(place(-2, 0), Some((-2, 0)));
    assert_eq!(place(-83, -61), Some((-3, -1)));
    assert_eq!(place(39, 29), Some((39, 29)));
    // Past an edge, both are capped at the size in tiles less one.
    assert_eq!(place(40, 29), Some((19, 14)));
    assert_eq!(place(-2, 30), Some((-2, 14)));
    assert_eq!(
        gameplay::runtime_position(HalfPoint { x: 0, y: 0 }, 0, 0),
        None
    );
}

/// A synthetic host on a room three screens wide, so that its camera scrolls.
fn wide_host() -> EngineHost {
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    host.map = AssetLoader::create_synthetic_map(60, 15);
    host.step();
    host
}

/// [`wide_host`] a few ticks into walking right, the camera scrolling with the hero.
fn walking_host() -> EngineHost {
    let mut host = wide_host();
    host.input.right = true;
    for _ in 0..3 {
        host.step();
    }
    host
}

/// Where the frame being drawn has the hero.
fn drawn_hero(host: &EngineHost) -> (f32, f32) {
    let (mut entities, mut owners) = (Vec::new(), Vec::new());
    host.collect_presented_entities(&mut entities, &mut owners);
    let at = owners
        .iter()
        .position(|owner| *owner == RouteTarget::Hero)
        .expect("the hero is drawn");
    (entities[at].world_x, entities[at].world_y)
}

/// Runs what a tick does to the motion state around `change`.
fn tick_that(host: &mut EngineHost, change: impl FnOnce(&mut EngineHost)) {
    host.begin_motion_tick();
    host.tick_count += 1;
    change(host);
    host.update_camera();
    host.end_motion_tick();
}

#[test]
fn a_frame_between_two_ticks_shows_the_camera_and_hero_part_of_the_way() {
    let mut host = walking_host();
    let before = (host.camera.x, drawn_hero(&host).0);
    host.step();
    let after = (host.camera.x, drawn_hero(&host).0);
    assert!(after.0 > before.0 && after.1 > before.1, "both move");
    for (alpha, share) in [
        (0.0, 0.0),
        (0.25, 0.25),
        (0.5, 0.5),
        (1.0, 1.0),
        (7.0, 1.0),
        (f32::NAN, 1.0),
    ] {
        host.prepare_presentation(alpha, Duration::ZERO, None);
        let between = |from: f32, to: f32| from + (to - from) * share;
        assert!((host.view_camera().x - between(before.0, after.0)).abs() < 1e-3);
        assert!((drawn_hero(&host).0 - between(before.1, after.1)).abs() < 1e-3);
        host.finish_presentation();
    }
    assert_eq!(host.camera.x, after.0);
}

#[test]
fn drawing_between_ticks_changes_the_frame_and_not_the_game() {
    let mut host = walking_host();
    host.step();
    host.render();
    let full = host.framebuffer.clone();
    let camera = host.camera.clone();
    let state = host.capture_state_raw();

    host.render_frame_at(0.0, Duration::from_millis(8), Some((1280, 720)));
    assert_ne!(host.framebuffer, full);
    assert_eq!(host.output_size(), Some((1280, 720)));
    assert_eq!(host.camera, camera);
    assert_eq!(host.capture_state_raw(), state);

    host.render();
    assert_eq!(host.framebuffer, full);
}

#[test]
fn without_interpolation_every_frame_is_the_last_tick() {
    let mut host = walking_host();
    host.frame_interpolation = false;
    host.step();
    host.prepare_presentation(0.0, Duration::ZERO, None);
    assert_eq!(*host.view_camera(), host.camera);
    host.finish_presentation();
    assert!(!host.has_visual_motion());
}

#[test]
fn there_is_visual_motion_only_while_something_moves() {
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    host.step();
    host.step();
    assert!(!host.has_visual_motion());
    host.input.right = true;
    host.step();
    host.step();
    assert!(host.has_visual_motion());
    host.input.right = false;
    for _ in 0..=wolf_core::DEFAULT_WALK_TICKS {
        host.step();
    }
    assert!(!host.has_visual_motion());
}

/// What changes on game ticks alone asks for no frame between them: it would be the last one.
#[test]
fn a_still_screen_asks_for_no_frame_between_ticks() {
    let mut video = host_with_videos(&["Picture/Noise.ogv"]);
    show_picture(&mut video, 1, "Picture/Noise.ogv");
    let mut ring = EngineHost::new(AssetLoader::load_from(None));
    ring.tap_ring = Some(TapRing::at_tile((1, 1), 16));
    let mut fade = EngineHost::new(AssetLoader::load_from(None));
    let transition = &mut fade.events.world.screen_transition;
    transition.start_map_transfer(&wolf_core::transition::Transition::default(), false);
    let choosing = choices_open(&["Yes", "No"]);
    for (name, mut host) in [
        ("video", video),
        ("tap ring", ring),
        ("transition", fade),
        ("choices", choosing),
    ] {
        for _ in 0..4 {
            host.step();
            assert!(!host.has_visual_motion(), "{name}");
            host.render_frame_at(0.0, Duration::ZERO, None);
            let early = host.framebuffer.pixels.clone();
            host.render_frame_at(0.9, Duration::from_millis(4), None);
            assert_eq!(host.framebuffer.pixels, early, "{name}");
        }
    }
}

#[test]
fn a_warp_is_drawn_at_once() {
    let mut host = walking_host();
    tick_that(&mut host, |host| {
        host.player.warp_to(HalfPoint::of_tile(2, 2));
    });
    let hero = drawn_hero(&host);
    host.prepare_presentation(0.0, Duration::ZERO, None);
    assert_eq!(*host.view_camera(), host.camera);
    assert_eq!(drawn_hero(&host), hero);
    host.finish_presentation();
    assert!(!host.has_visual_motion());
}

#[test]
fn a_transfer_between_ticks_is_drawn_at_once() {
    let mut host = walking_host();
    host.transfer(host.events.map_id, 11, 7).unwrap();
    host.prepare_presentation(0.0, Duration::ZERO, None);
    assert_eq!(*host.view_camera(), host.camera);
    host.finish_presentation();
    assert!(!host.has_visual_motion());
}

#[test]
fn a_loaded_state_is_drawn_at_once() {
    let mut host = walking_host();
    let state = host.capture_state_bytes();
    host.step();
    host.step();
    host.restore_state_bytes(&state).unwrap();
    let hero = drawn_hero(&host);
    host.prepare_presentation(0.0, Duration::ZERO, None);
    assert_eq!(*host.view_camera(), host.camera);
    assert_eq!(drawn_hero(&host), hero);
    host.finish_presentation();
}

#[test]
fn a_looping_seam_is_crossed_without_whipping_back() {
    let mut host = wide_host();
    host.events.map_loop = (true, false);
    host.player.warp_to(HalfPoint::of_tile(59, 7));
    host.update_camera();
    let before = host.camera.x;
    // A step off the last column of a looping room lands on the first.
    tick_that(&mut host, |host| {
        host.player.warp_to(HalfPoint::of_tile(0, 7));
    });
    assert!(before - host.camera.x > 900.0, "the camera wrapped");
    host.prepare_presentation(0.5, Duration::ZERO, None);
    // Half a tile short of the landing, not half the room back.
    assert_eq!(host.view_camera().x, host.camera.x - 8.0);
    assert_eq!(drawn_hero(&host).0 - host.view_camera().x, 152.0);
    host.finish_presentation();
}

#[test]
fn camera_smoothing_eases_the_drawn_camera_and_leaves_the_games() {
    let frame = Duration::from_secs(1) / 60;
    let run = |smoothing| {
        let mut host = wide_host();
        host.camera_smoothing = smoothing;
        host.input.right = true;
        for _ in 0..30 {
            host.step();
            host.render_frame_at(1.0, frame, None);
        }
        host
    };
    let plain = run(CameraSmoothing::Off);
    let mut host = run(CameraSmoothing::Smooth);
    assert_eq!(host.camera, plain.camera);
    assert_ne!(host.framebuffer, plain.framebuffer, "the camera trails");
    host.prepare_presentation(1.0, Duration::ZERO, None);
    let trail = host.camera.x - host.view_camera().x;
    assert!(trail > 4.0, "{trail}");
    host.finish_presentation();

    host.input.right = false;
    for _ in 0..=wolf_core::DEFAULT_WALK_TICKS {
        host.step();
    }
    // Standing still, the drawn camera still has to arrive.
    assert!(host.has_visual_motion());
    for _ in 0..240 {
        host.render_frame_at(1.0, frame, None);
    }
    assert!(!host.has_visual_motion());
    host.prepare_presentation(1.0, frame, None);
    assert_eq!(*host.view_camera(), host.camera);
    host.finish_presentation();
}

#[test]
fn a_picture_placed_on_a_character_stays_on_it_on_the_eased_camera() {
    let frame = Duration::from_secs(1) / 60;
    let mut host = wide_host();
    host.camera_smoothing = CameraSmoothing::Smooth;
    host.input.right = true;
    for _ in 0..30 {
        host.step();
        host.render_frame_at(1.0, frame, None);
    }
    // The game's camera comes to rest; the drawn one still trails.
    host.input.right = false;
    for _ in 0..=wolf_core::DEFAULT_WALK_TICKS {
        host.step();
    }
    let scope = wolf_core::EventScope {
        map_id: host.events.map_id,
        event_id: wolf_core::NO_MAP_EVENT,
    };
    let show = |id, x, y| {
        let args = vec![0, id, 0, 1, 1, 1, 255, x, y, 100, 0];
        boot_command(150, args, Some("Picture/A.png"))
    };
    let (x, y) = (2_000_000, 2_000_001);
    host.events.interpreter.start(
        scope,
        &[
            // The hero's screen position, less an offset as a head overlay has.
            boot_command(124, vec![x, 0x1000, -2, 6], None),
            boot_command(124, vec![y, 0x1000, -2, 7], None),
            boot_command(121, vec![x, x, 34, 0x1000], None),
            show(1, x, y),
            show(2, 0, 0),
        ],
    );
    host.step();
    let at = |host: &EngineHost, id| {
        let pictures = host.motion.pictures(&host.events.world.pictures);
        let look = pictures.get(id).expect("shown").look;
        (look.x, look.y)
    };
    let (sim_x, sim_y) = at(&host, 1);

    host.prepare_presentation(1.0, Duration::ZERO, None);
    let (seen_x, seen_y) = host.view_camera().rounded_origin();
    let (own_x, own_y) = host.camera.rounded_origin();
    assert!(own_x - seen_x > 4, "the drawn camera trails");
    assert_eq!(
        at(&host, 1),
        (sim_x + own_x - seen_x, sim_y + own_y - seen_y)
    );
    assert_eq!(at(&host, 2), (0, 0), "a screen-fixed picture stays");
    host.finish_presentation();
    assert_eq!(
        at(&host, 1),
        (sim_x, sim_y),
        "the game's picture is as it was"
    );
}

#[test]
fn the_eased_camera_never_looks_past_the_maps_edge() {
    let mut host = wide_host();
    host.camera_smoothing = CameraSmoothing::Smooth;
    host.input.left = true;
    for _ in 0..90 {
        host.step();
        host.prepare_presentation(1.0, Duration::from_millis(16), None);
        assert!(host.view_camera().x >= 0.0, "{}", host.view_camera().x);
        host.finish_presentation();
    }
    assert_eq!(host.camera.x, 0.0);
}

#[test]
fn a_tap_goes_to_the_tile_under_it_on_the_eased_camera() {
    let mut host = wide_host();
    host.camera_smoothing = CameraSmoothing::Smooth;
    host.input.right = true;
    for _ in 0..30 {
        host.step();
        host.render_frame_at(1.0, Duration::from_millis(16), None);
    }
    host.input.right = false;
    host.prepare_presentation(1.0, Duration::ZERO, None);
    let (shown, _) = host.view_camera().rounded_origin();
    host.finish_presentation();
    let (sim, _) = host.camera.rounded_origin();
    assert!(sim > shown, "the drawn camera trails");

    // The first pixel of a tile on the game's camera is still the tile before on screen.
    let column = (sim + 256) / 16;
    let x = column * 16 - sim;
    host.input.mouse.x = x;
    host.input.mouse.y = 120;
    host.input.mouse.left = true;
    host.step();
    let (tile, _) = host.last_tap_walk.expect("the tap starts a walk");
    assert_eq!(tile.0, (x + shown) / 16);
    assert_ne!(tile.0, column);
}

#[test]
fn a_moving_picture_is_drawn_part_of_the_way() {
    use wolf_core::picture::{PictureAction, PictureChange, PictureCommand, PictureSource};
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    let command = |action| PictureCommand {
        ids: (1, 1),
        delay: 0,
        action,
    };
    host.events
        .world
        .pictures
        .apply(command(PictureAction::Show {
            source: PictureSource::Window {
                file: "<SQUARE>".to_owned(),
                width: 30,
                height: 30,
            },
            change: PictureChange {
                x: Some(10),
                y: Some(20),
                opacity: Some(0),
                ..PictureChange::default()
            },
        }));
    host.events
        .world
        .pictures
        .apply(command(PictureAction::Move(PictureChange {
            x: Some(110),
            opacity: Some(200),
            zoom_width: Some(150),
            duration: 10,
            ..PictureChange::default()
        })));
    host.step();
    let look = |host: &EngineHost| host.events.world.pictures.get(1).unwrap().look;
    let before = look(&host);
    host.step();
    let after = look(&host);
    assert!(after.x > before.x);

    host.prepare_presentation(0.5, Duration::ZERO, None);
    let drawn = host
        .motion
        .pictures(&host.events.world.pictures)
        .get(1)
        .unwrap()
        .look;
    assert_eq!(drawn.x, (before.x + after.x) / 2);
    assert_eq!(drawn.y, after.y);
    assert_eq!(drawn.opacity, (before.opacity + after.opacity) / 2);
    assert_eq!(drawn.zoom_width, (before.zoom_width + after.zoom_width) / 2);
    host.finish_presentation();
    assert_eq!(look(&host), after);
    assert!(host.has_visual_motion());
}

#[test]
fn the_panorama_and_fog_scroll_part_of_the_way() {
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    host.step();
    let from = host.panorama_accum;
    tick_that(&mut host, |host| host.panorama_accum.0 += 4.0);
    host.prepare_presentation(0.5, Duration::ZERO, None);
    assert_eq!(host.view_panorama_accum(), (from.0 + 2.0, from.1));
    host.finish_presentation();
    assert_eq!(host.view_panorama_accum(), host.panorama_accum);
    assert!(host.has_visual_motion());
}

#[test]
fn entering_a_scene_reads_its_character_sheets_ahead() {
    let mut files = MemoryFiles::new();
    files.insert("CharaChip/Npc.png", RED_PNG.to_vec());
    let mut game = AssetLoader::load_from(None);
    game.files = Some(Arc::new(files));
    let mut host = EngineHost::new(game);
    host.map.events = host_with_a_parallel_event().map.events;
    let page = &mut host.map.events[0].pages[0];
    page.graphic_tile_id = -1;
    page.graphic_name = wolf_parsers::WolfString::new("CharaChip/Npc.png");
    host.prefetch_scene();
    let warm = host
        .warm_files
        .clone()
        .expect("a host with files reads ahead");
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while warm.decoded_bytes() == 0 {
        assert!(std::time::Instant::now() < deadline, "not decoded ahead");
        std::thread::sleep(Duration::from_millis(1));
    }
    host.load_event_sheets();
    assert!(host.event_textures.contains_key("CharaChip/Npc.png"));
    assert_eq!(warm.decoded_bytes(), 0, "the decoded sheet was taken");
}

#[test]
fn a_route_that_sets_pass_through_and_above_characters_draws_the_hero_and_follower_in_front() {
    use wolf_parsers::map::page_options;
    use wolf_parsers::map::{WolfEventPage, WolfMapEvent};
    use wolf_parsers::{EventCommand, MovementRoute, RouteCommand, WolfString};
    use wolf_render::{Color, Texture};
    // Tall sheets (32 x 64 frames) so a character one row up overlaps the one below it.
    let flat = |color: Color| Texture::from_rgba(96, 256, vec![color; 96 * 256]).unwrap();
    let (blue, red, green) = (
        Color::rgba(0, 0, 255, 255),
        Color::rgba(255, 0, 0, 255),
        Color::rgba(0, 255, 0, 255),
    );
    let route = |target: i32| EventCommand {
        command_type: 201,
        int_args: vec![target],
        branch_depth: 0,
        str_args: Vec::new(),
        // 38 sets "Pass Through", 40 sets "Above Characters".
        route: Some(MovementRoute {
            unknown: [3, 3, 3, 0, 3],
            flags: 0,
            commands: [38, 40]
                .map(|id| RouteCommand {
                    id,
                    args: Vec::new(),
                })
                .to_vec(),
        }),
    };
    let mut host = host_with_a_parallel_event();
    host.map.width = 50;
    host.map.height = 50;
    let page = WolfEventPage {
        graphic_name: WolfString::new("CharaChip/Npc.png"),
        graphic_tile_id: -1,
        commands: vec![route(-2), route(-3)],
        ..host.map.events[0].pages[0].clone()
    };
    host.events.world.party.insert(2, "CharaChip/Friend.png");
    host.player_texture = Some(flat(blue));
    host.follower_sprites[0] = "CharaChip/Friend.png".to_owned();
    host.follower_textures[0] = Some(flat(red));
    host.follower_layouts[0] = host.leader_layout;
    host.event_textures
        .insert("CharaChip/Npc.png".to_owned(), flat(green));
    // The hero and its follower stand side by side a row above the event.
    let (x, y) = (host.player.tile_x, host.player.tile_y);
    let idle = WolfEventPage {
        commands: Vec::new(),
        ..page.clone()
    };
    host.map.events = vec![
        WolfMapEvent {
            id: 9,
            name: WolfString::new("npc"),
            x,
            y: y + 1,
            pages: vec![page],
        },
        WolfMapEvent {
            id: 10,
            name: WolfString::new("npc2"),
            x: x - 1,
            y: y + 1,
            pages: vec![idle],
        },
    ];
    host.events.reset_actors(&host.map.events);
    host.player.followers[0].warp(x - 1, y, host.player.facing);
    host.render();
    let before = host.framebuffer.pixels.clone();
    assert!(before.contains(&green), "the event is drawn");
    let count = |pixels: &[Color], color: Color| pixels.iter().filter(|&&c| c == color).count();
    let (blue_before, red_before) = (count(&before, blue), count(&before, red));

    host.step();
    assert!(host.events.hero.has_option(page_options::PASS_THROUGH));
    assert!(host.events.hero.has_option(page_options::ABOVE_CHARACTERS));
    host.render();
    let pixels = &host.framebuffer.pixels;
    assert!(
        count(pixels, blue) > blue_before,
        "the hero is drawn in front of the lower event"
    );
    assert!(
        count(pixels, red) > red_before,
        "the follower is drawn in front of the lower event"
    );
    assert!(pixels.contains(&green), "the event stays visible");
}

#[test]
fn a_page_activated_mid_tick_is_never_drawn_with_the_actors_stale_facing() {
    use wolf_parsers::map::{WolfEventPage, WolfMapEvent};
    use wolf_render::{Color, Texture};
    let mut host = host_with_a_parallel_event();
    // One colour per direction row, so the drawn pixels say which way the sheet faces.
    let (down, up) = (Color::rgba(255, 0, 0, 255), Color::rgba(0, 255, 0, 255));
    let mut sheet = vec![down; 96 * 128];
    sheet[96 * 96..].fill(up);
    host.event_textures.insert(
        "CharaChip/Statue.png".to_owned(),
        Texture::from_rgba(96, 128, sheet).unwrap(),
    );
    // The statue's only page waits on a variable the parallel event sets; it faces up.
    let statue = WolfEventPage {
        graphic_name: wolf_parsers::WolfString::new("CharaChip/Statue.png"),
        direction: 8,
        trigger_type: 0,
        condition_operators: [0x21, 0x20, 0x20, 0x20],
        condition_variables: [2_000_000, 0, 0, 0],
        condition_values: [1, 0, 0, 0],
        commands: Vec::new(),
        ..host.map.events[0].pages[0].clone()
    };
    let (x, y) = (host.player.tile_x + 2, host.player.tile_y);
    host.map.events.push(WolfMapEvent {
        id: 8,
        name: wolf_parsers::WolfString::new("statue"),
        x,
        y,
        pages: vec![statue],
    });
    host.events.reset_actors(&host.map.events);
    let drawn = |host: &mut EngineHost| {
        host.render();
        let pixels = &host.framebuffer.pixels;
        (pixels.contains(&down), pixels.contains(&up))
    };
    assert_eq!(drawn(&mut host), (false, false), "no page holds yet");

    host.step();
    assert_eq!(
        host.events.shown_page_index_at(1, &host.map.events[1]),
        Some(0),
        "the variable changed during the tick"
    );
    assert!(!drawn(&mut host).0, "the new page never faces the old way");

    host.step();
    assert_eq!(drawn(&mut host), (false, true));
}

/// A host with a blue hero, a red follower a tile to its left, and a green
/// event on each of their tiles with the page option bits `flags`.
fn host_with_events_on_the_party(flags: u8) -> EngineHost {
    use wolf_parsers::WolfString;
    use wolf_parsers::map::WolfMapEvent;
    use wolf_render::{Color, Texture};
    let flat = |color: Color| Texture::from_rgba(96, 128, vec![color; 96 * 128]).unwrap();
    let mut host = host_with_a_parallel_event();
    let page = wolf_parsers::map::WolfEventPage {
        graphic_name: WolfString::new("CharaChip/Npc.png"),
        flags,
        commands: Vec::new(),
        ..host.map.events[0].pages[0].clone()
    };
    host.events.world.party.insert(2, "CharaChip/Friend.png");
    host.player_texture = Some(flat(Color::rgba(0, 0, 255, 255)));
    host.follower_sprites[0] = "CharaChip/Friend.png".to_owned();
    host.follower_textures[0] = Some(flat(Color::rgba(255, 0, 0, 255)));
    host.follower_layouts[0] = host.leader_layout;
    host.event_textures.insert(
        "CharaChip/Npc.png".to_owned(),
        flat(Color::rgba(0, 255, 0, 255)),
    );
    let (x, y) = (host.player.tile_x, host.player.tile_y);
    host.map.events = [(9, x), (10, x - 1)]
        .map(|(id, x)| WolfMapEvent {
            id,
            name: WolfString::new("npc"),
            x,
            y,
            pages: vec![page.clone()],
        })
        .to_vec();
    host.events.reset_actors(&host.map.events);
    host.player.followers[0].warp(x - 1, y, host.player.facing);
    host
}

#[test]
fn above_characters_events_are_drawn_over_a_hero_that_also_has_the_option() {
    use wolf_parsers::map::page_options::ABOVE_CHARACTERS;
    use wolf_render::Color;
    let mut host = host_with_events_on_the_party(ABOVE_CHARACTERS);
    host.events.hero.options |= ABOVE_CHARACTERS;
    host.events
        .follower_actor_mut(0)
        .expect("follower actor")
        .options |= ABOVE_CHARACTERS;
    host.render();
    let pixels = &host.framebuffer.pixels;
    assert!(pixels.contains(&Color::rgba(0, 255, 0, 255)));
    assert!(
        !pixels.contains(&Color::rgba(0, 0, 255, 255)),
        "hero under the event"
    );
    assert!(
        !pixels.contains(&Color::rgba(255, 0, 0, 255)),
        "follower under the event"
    );
}

#[test]
fn an_event_without_the_option_stays_under_the_party_on_its_tile() {
    use wolf_render::Color;
    let mut host = host_with_events_on_the_party(0);
    host.render();
    let pixels = &host.framebuffer.pixels;
    assert!(pixels.contains(&Color::rgba(0, 0, 255, 255)), "hero");
    assert!(pixels.contains(&Color::rgba(255, 0, 0, 255)), "follower");
    assert!(
        !pixels.contains(&Color::rgba(0, 255, 0, 255)),
        "events hidden"
    );
}

#[test]
fn font_system_strings_replace_the_slot_fonts_until_emptied() {
    use crate::assets::GameFonts;
    use wolf_render::test_font::synthetic_font;
    let mut files = MemoryFiles::new();
    files.insert("Main.ttf", synthetic_font("Main Face"));
    files.insert("Sub.ttf", synthetic_font("Sub Face"));
    files.insert("Other.ttf", synthetic_font("Other Face"));
    let mut game = AssetLoader::load_from(None);
    game.files = Some(Arc::new(files));
    game.fonts = GameFonts {
        base_size: 20,
        names: ["Main Face", "Sub Face", "", ""].map(str::to_owned),
    };
    let mut host = EngineHost::new(game);
    let replace = |host: &mut EngineHost, n: u32, name: &str| {
        host.events
            .world
            .variables
            .set_system_string(n, name.to_owned());
        host.sync_font_slots();
    };
    let face =
        |host: &EngineHost, slot: usize| host.fonts.borrow().font_name(slot).map(str::to_owned);

    replace(&mut host, 63, "Other Face");
    replace(&mut host, 64, "Other Face");
    assert_eq!(face(&host, 0).as_deref(), Some("Main Face"));
    assert_eq!(face(&host, 1).as_deref(), Some("Other Face"));
    assert_eq!(face(&host, 2).as_deref(), Some("Other Face"));
    let state = host.capture_state_bytes();

    // Emptied: the font `Game.dat` names comes back, or none where it names none.
    replace(&mut host, 63, "");
    replace(&mut host, 64, "");
    assert_eq!(face(&host, 1).as_deref(), Some("Sub Face"));
    assert_eq!(host.fonts.borrow().loaded_slots(), [0, 1]);

    // A loaded state brings its fonts back.
    host.restore_state_bytes(&state).unwrap();
    assert_eq!(face(&host, 1).as_deref(), Some("Other Face"));
    assert_eq!(face(&host, 2).as_deref(), Some("Other Face"));
}

#[test]
fn a_loaded_game_replaces_the_attached_pictures_with_the_saves() {
    use wolf_core::actor::RouteTarget;
    use wolf_core::{AttachLayer, AttachOp, PictureAttach, PictureAttachments};
    let (mut host, vfs, blank) = streamed_host();
    vfs.insert("MapData/Map007.mps", blank);
    let attach = |picture| PictureAttach {
        picture,
        op: AttachOp::Attach(AttachLayer::PictureLayer),
        no_map_zoom: false,
    };
    host.events
        .world
        .pictures
        .attachments_mut()
        .apply(RouteTarget::Hero, attach(1));
    let mut attachments = PictureAttachments::default();
    attachments.apply(RouteTarget::Hero, attach(4975));
    host.transfer_waiting(
        7,
        HalfPoint::of_tile(3, 4),
        FollowUp::LoadedGame {
            panorama: None,
            events: Vec::new(),
            tiles: None,
            direction: 2,
            hero_opacity: None,
            hero_move_speed: None,
            hero_route: None,
            hero_height: None,
            attachments: attachments.clone(),
            followers: Vec::new(),
            masked_characters: None,
        },
    );
    assert_eq!(*host.events.world.pictures.attachments(), attachments);
}

#[test]
fn a_loaded_game_goes_on_with_the_route_the_save_held_the_hero_on() {
    // A repeating route with one command that never steps: how a game's menu keeps the hero
    // from walking while it is open, and what a save made from that menu holds.
    let saved = wolf_core::SavedRoute {
        route: wolf_parsers::MovementRoute {
            unknown: [3, 3, 3, 0, 3],
            flags: 1,
            commands: vec![wolf_parsers::RouteCommand {
                id: 36,
                args: Vec::new(),
            }],
        },
        index: 0,
    };
    for hero_route in [Some(saved), None] {
        let (mut host, vfs, blank) = streamed_host();
        vfs.insert("MapData/Map007.mps", blank);
        let held = hero_route.is_some();
        host.transfer_waiting(
            7,
            HalfPoint::of_tile(3, 4),
            FollowUp::LoadedGame {
                panorama: None,
                events: Vec::new(),
                tiles: None,
                direction: 4,
                hero_opacity: None,
                hero_move_speed: None,
                hero_route: hero_route.map(Box::new),
                hero_height: None,
                attachments: wolf_core::PictureAttachments::default(),
                followers: Vec::new(),
                masked_characters: None,
            },
        );
        host.input.right = true;
        for _ in 0..30 {
            host.step();
        }
        assert_eq!(host.events.hero.has_forced_route(), held);
        // Held, she neither steps nor turns to the arrow that is down.
        let facing = if held {
            Direction::Left
        } else {
            Direction::Right
        };
        assert_eq!(host.player.facing, facing);
    }
}

/// Every setting a front end can make on a host, by name. A restart or a return to the title
/// must not lose one.
fn host_settings(host: &EngineHost) -> Vec<(&'static str, String)> {
    macro_rules! list {
        ($($name:literal => $value:expr,)*) => {
            vec![$(($name, format!("{:?}", $value)),)*]
        };
    }
    list![
        "input" => host.input,
        "interactive text input" => host.interactive_text_input,
        "tap to walk" => host.tap_to_walk,
        "tap to interact" => host.tap_interact,
        "tap dash mode" => host.tap_dash_mode,
        "tap assist" => host.tap_assist,
        "two-finger cancel" => host.two_finger_cancel,
        "long press time" => host.long_press_ms,
        "swipe step" => host.swipe_step_mm,
        "margin taps" => host.margin_taps,
        "touch navigation" => host.touch_navigation,
        "probe taps" => host.probe_taps,
        "replay ticks per step" => host.replay_ticks_per_step,
        "frame interpolation" => host.frame_interpolation,
        "subpixel scrolling" => host.subpixel_scrolling,
        "camera smoothing" => host.camera_smoothing,
        "show collision" => host.debug_options().show_collision,
        "show event ids" => host.debug_options().show_event_ids,
        "no clip" => host.debug_options().no_clip,
        "interface scale" => host.ui_scale,
        "extended map" => host.extend_aspect,
        "step unit" => host.events.step_unit,
        "host locale" => host.host_locale(),
        "system language" => host.events.world.variables.system_language,
        "error log" => host.error_log_path,
        "sound font name" => host.soundfont_name,
        "audio levels" => host.audio_levels,
        "audio telemetry" => host.audio_telemetry,
        "stream progress" => host.stream,
        "clock" => host.clock.is_some(),
        "video decoding" => host.videos.mode,
        "texture budget" => host.texture_budget(),
        "repeated frame detection" => host.motion.repeated.is_some(),
        "trace ring" => host.trace_ring.is_some(),
        "developer recording" => host.developer_recording_enabled(),
        "window in front" => host.system_var(SYSTEM_WINDOW_ACTIVE),
        "open panel" => host.hud.tab(),
    ]
}

/// A host with every setting of [`host_settings`] away from its default.
fn host_with_settings_changed() -> EngineHost {
    let mut game = AssetLoader::load_from(None);
    game.files = Some(Arc::new(MemoryFiles::new()));
    let mut host = EngineHost::new(game);
    host.set_warning_sink(Box::new(|_| {}));
    let defaults = host_settings(&host);
    host.input.action = true;
    host.interactive_text_input = true;
    host.tap_to_walk = false;
    host.tap_interact = false;
    host.tap_dash_mode = TapDashMode::AutoFar;
    host.tap_assist = true;
    host.two_finger_cancel = false;
    host.long_press_ms += 100;
    host.swipe_step_mm += 1.0;
    host.margin_taps = false;
    host.touch_navigation = true;
    host.probe_taps = true;
    host.replay_ticks_per_step += 1;
    host.frame_interpolation = false;
    host.subpixel_scrolling = false;
    host.camera_smoothing = CameraSmoothing::Smooth;
    host.set_debug_options(DebugOptions {
        show_collision: true,
        show_event_ids: true,
        no_clip: true,
    });
    host.set_ui_scale(HIGH_RES_UI_SCALE);
    host.set_extend_aspect(Some(2.0));
    host.events.step_unit = match host.events.step_unit {
        StepUnit::Half => StepUnit::Whole,
        StepUnit::Whole => StepUnit::Half,
    };
    host.set_host_locale(wolf_core::HostLocale::English);
    host.set_system_language(wolf_core::SystemLanguage::English);
    host.error_log_path = Some(PathBuf::from("errors.log"));
    host.set_audio_levels(Some(Default::default()), Some("a sound font".to_owned()));
    host.set_audio_telemetry(Some(Default::default()));
    host.set_stream_progress(Some(wolf_render::StreamProgress {
        cached_bytes: 1,
        total_bytes: 2,
        state: wolf_render::StreamState::Downloading,
    }));
    host.set_clock(Rc::new(crate::InstantClock::new()));
    host.set_async_video(true);
    host.set_texture_budget(Some(1 << 20));
    host.set_repeated_frames_detected(true);
    host.set_trace_ring_enabled(true);
    host.set_developer_recording_enabled(true);
    host.set_window_active(false);
    host.hud.toggle(wolf_render::HudTab::Engine);
    for (changed, default) in host_settings(&host).iter().zip(&defaults) {
        assert_ne!(changed, default, "the test leaves a setting at its default");
    }
    host
}

/// The settings of `before` that `after` no longer holds.
fn lost_settings(before: &[(&'static str, String)], after: &EngineHost) -> Vec<&'static str> {
    before
        .iter()
        .zip(host_settings(after))
        .filter(|(before, after)| before.1 != after.1)
        .map(|(before, _)| before.0)
        .collect()
}

#[test]
fn a_return_to_the_title_keeps_every_host_setting() {
    let mut host = host_with_settings_changed();
    let settings = host_settings(&host);
    host.return_to_title();
    assert_eq!(lost_settings(&settings, &host), Vec::<&str>::new());
}

#[test]
fn a_restart_keeps_every_host_setting() {
    let mut host = host_with_settings_changed();
    let settings = host_settings(&host);
    let returns = host.title_returns;
    host.pending_restart = Some(String::new());
    host.step();
    assert_eq!(host.title_returns, returns + 1, "the game did not restart");
    assert_eq!(lost_settings(&settings, &host), Vec::<&str>::new());
}
