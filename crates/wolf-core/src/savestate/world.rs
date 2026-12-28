//! The [`EventWorld`]'s part of a savestate, split over the core's sections, and the databases'.
//!
//! Every field of the world is either saved in one section or kept from the live world (the
//! host's settings, the game's static data, shared services). The destructuring at the bottom
//! lists them all, so a new field must be placed before the crate compiles.

use wolf_parsers::DbDataEntry;

use super::StateError;
use super::codec::{Persist, PersistInPlace, Reader, Writer, persist_in_place};
use crate::database::{Databases, LoadedDatabase};
use crate::interpreter::EventWorld;
use crate::map_info::MapInfo;

// The pages and the grid are the map's, rebuilt from its data, and the masked characters from
// the characters (whose flags the masks section holds); the era gates are the host's.
persist_in_place!(MapInfo {
    map_id,
    size,
    hero,
    followers,
    follower_characters,
    events,
    graphics,
    tile_graphics,
    looks,
    tile_size,
    camera,
    screen,
    hero_full_hitbox,
    map_loop
} keep {
    pages,
    grid,
    masked_characters,
    compat,
    // Told again every tick from the characters' routes.
    hero_route,
    event_routes
});

/// Writes and reads a list of plain fields of the world, in order.
macro_rules! world_fields {
    ($save:ident, $load:ident: $($f:ident),+ $(,)?) => {
        fn $save(world: &EventWorld, w: &mut Writer) {
            $( world.$f.save(w); )+
        }

        fn $load(world: &mut EventWorld, r: &mut Reader<'_>) -> Result<(), StateError> {
            $( world.$f = Persist::load(r)?; )+
            Ok(())
        }
    };
}

world_fields!(save_selves, load_selves: common_selves);
world_fields!(save_party, load_party: party);
world_fields!(
    save_queues_plain,
    load_queues_plain: reserved_common_event,
    start_requests,
    events_move_during_main,
    erase_requests,
    event_transfers,
    follower_transfers,
    move_routes,
    routes_running,
    character_effects,
    character_changes,
    text_input,
    abort_main_event,
    main_event_in_common,
    close_message_request,
    click_move,
    tileset_request,
    map_chip_overwrites,
);
world_fields!(
    save_visuals_plain,
    load_visuals_plain: pictures,
    screen_tone,
    map_zoom,
    screen_shake,
    transition,
    screen_transition,
    screen_scroll,
);
world_fields!(
    save_audio_input_plain,
    load_audio_input_plain: playing_bgm,
    playing_bgs,
    audio_requests,
    key_permissions,
    basic_key_reads,
    mouse_polled,
    no_clip,
    simulated_enter,
    simulated_basic_keys,
    simulated_keys,
);

/// The variables section: the random generator's state, the variables, the common events' self
/// variables.
pub(crate) fn save_variables(world: &EventWorld, w: &mut Writer) {
    w.u32(world.random().state());
    world.variables.save_state(w);
    save_selves(world, w);
}

/// Reads what [`save_variables`] wrote; the generator's state is set through the world's handle.
pub(crate) fn load_variables(world: &mut EventWorld, r: &mut Reader<'_>) -> Result<(), StateError> {
    let state = r.u32()?;
    world.variables.load_state(r)?;
    load_selves(world, r)?;
    world.random().set_seed(state);
    Ok(())
}

/// The world's part of the characters section: the party and the map's view of its characters.
pub(crate) fn save_characters(world: &EventWorld, w: &mut Writer) {
    save_party(world, w);
    world.map_info.save_state(w);
}

/// Reads what [`save_characters`] wrote.
pub(crate) fn load_characters(
    world: &mut EventWorld,
    r: &mut Reader<'_>,
) -> Result<(), StateError> {
    load_party(world, r)?;
    world.map_info.load_state(r)
}

/// The world's part of the interpreters section: the requests the events queued.
pub(crate) fn save_queues(world: &EventWorld, w: &mut Writer) {
    save_queues_plain(world, w);
}

/// Reads what [`save_queues`] wrote.
pub(crate) fn load_queues(world: &mut EventWorld, r: &mut Reader<'_>) -> Result<(), StateError> {
    load_queues_plain(world, r)
}

/// The visuals section: the pictures, the screen's effects and the tile passability command 240
/// changed.
pub(crate) fn save_visuals(world: &EventWorld, w: &mut Writer) {
    save_visuals_plain(world, w);
    world.tile_passability.save_state(w);
}

/// Reads what [`save_visuals`] wrote.
pub(crate) fn load_visuals(world: &mut EventWorld, r: &mut Reader<'_>) -> Result<(), StateError> {
    load_visuals_plain(world, r)?;
    world.tile_passability.load_state(r)
}

/// The world's part of the audio and input section.
pub(crate) fn save_audio_input(world: &EventWorld, w: &mut Writer) {
    save_audio_input_plain(world, w);
}

/// Reads what [`save_audio_input`] wrote.
pub(crate) fn load_audio_input(
    world: &mut EventWorld,
    r: &mut Reader<'_>,
) -> Result<(), StateError> {
    load_audio_input_plain(world, r)
}

/// Writes the rows of each type of `database` (names and values): what commands change. The
/// types' fields are the game's and stay as loaded.
fn save_database(database: Option<&LoadedDatabase>, w: &mut Writer) {
    match database {
        None => w.u8(0),
        Some(database) => {
            w.u8(1);
            w.count(database.types.len());
            database.types.iter().for_each(|ty| ty.data.save(w));
        }
    }
}

/// Puts the rows [`save_database`] wrote back into `database`.
fn load_database(
    database: Option<&mut LoadedDatabase>,
    r: &mut Reader<'_>,
) -> Result<(), StateError> {
    let Some(rows) = Option::<Vec<Vec<DbDataEntry>>>::load(r)? else {
        return Ok(());
    };
    let database = database.ok_or(StateError::Corrupt("a saved database is not loaded"))?;
    if database.types.len() != rows.len() {
        return Err(StateError::Corrupt(
            "a database's types differ from the game's",
        ));
    }
    // Through `DerefMut`, which marks the name index stale.
    for (ty, data) in database.types.iter_mut().zip(rows) {
        ty.data = data;
    }
    Ok(())
}

/// The databases section.
pub(crate) fn save_databases(databases: &Databases, w: &mut Writer) {
    save_database(databases.user.as_ref(), w);
    save_database(databases.variable.as_ref(), w);
    save_database(databases.system.as_ref(), w);
    databases.variable_rows.save(w);
    databases.xy_arrays.save(w);
    databases.dynamic.save(w);
}

/// Reads what [`save_databases`] wrote.
pub(crate) fn load_databases(
    databases: &mut Databases,
    r: &mut Reader<'_>,
) -> Result<(), StateError> {
    load_database(databases.user.as_mut(), r)?;
    load_database(databases.variable.as_mut(), r)?;
    load_database(databases.system.as_mut(), r)?;
    databases.variable_rows = Persist::load(r)?;
    databases.xy_arrays = Persist::load(r)?;
    databases.dynamic = Persist::load(r)?;
    Ok(())
}

/// Every field of the world, saved or kept: a field added to [`EventWorld`] breaks this
/// destructuring until it is placed in a section or listed as kept.
const _: fn(&EventWorld) = |world| {
    let EventWorld {
        // Saved, see the sections above.
        variables: _,
        databases: _,
        common_selves: _,
        pictures: _,
        map_info: _,
        playing_bgm: _,
        playing_bgs: _,
        screen_tone: _,
        map_zoom: _,
        screen_shake: _,
        party: _,
        audio_requests: _,
        transition: _,
        screen_transition: _,
        move_routes: _,
        routes_running: _,
        reserved_common_event: _,
        start_requests: _,
        events_move_during_main: _,
        mouse_polled: _,
        basic_key_reads: _,
        no_clip: _,
        text_input: _,
        erase_requests: _,
        event_transfers: _,
        main_event_in_common: _,
        abort_main_event: _,
        follower_transfers: _,
        character_effects: _,
        character_changes: _,
        // Saved in the masks section ([`save_masks`]).
        mask: _,
        character_masks: _,
        key_permissions: _,
        close_message_request: _,
        screen_scroll: _,
        map_chip_overwrites: _,
        click_move: _,
        simulated_enter: _,
        simulated_basic_keys: _,
        simulated_keys: _,
        tileset_request: _,
        tile_passability: _,
        // Kept: the game's data, the host's settings and services, and what a restore rebuilds
        // from the map (the event names).
        common_events: _,
        databases_at_boot: _,
        load_copy: _,
        said: _,
        metrics: _,
        zero_volume_is_full: _,
        saves: _,
        strings: _,
        map_event_names: _,
        text_encoding: _,
        choice_ignores_key_input: _,
        // Only set while a tick runs.
        window_taken: _,
        basic_keys_follow_key_input: _,
        message_showing_is_sampled: _,
        choice_hit: _,
        frame_step: _,
        loaded_save: _,
        trace: _,
    } = world;
};
