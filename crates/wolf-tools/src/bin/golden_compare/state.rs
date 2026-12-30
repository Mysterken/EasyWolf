//! The game state a checkpoint saw, as `--state-json` writes it.

use std::collections::BTreeMap;
use wolf_host::EngineHost;

/// The most pictures a checkpoint snapshot lists, lowest IDs first.
pub(crate) const MAX_STATE_PICTURES: usize = 256;

/// One checkpoint of `--state-json`, in the schema the native capture writes. `counter` and
/// `present` are the native run's clocks, which the engine has none of.
#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct StateCheckpoint {
    pub(crate) name: String,
    pub(crate) counter: Option<i64>,
    pub(crate) present: Option<u64>,
    pub(crate) tick: Option<u64>,
    pub(crate) map_id: Option<u32>,
    pub(crate) player: Option<PlayerState>,
    pub(crate) pictures: Option<Vec<PictureState>>,
    pub(crate) parallel_ces: Option<Vec<u32>>,
    pub(crate) vars_v0_99_fnv1a: Option<String>,
    pub(crate) vars_v0_99_nonzero: Option<BTreeMap<u32, i32>>,
    pub(crate) cdb_row_counts: Option<Vec<usize>>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct PlayerState {
    pub(crate) tile_x: i32,
    pub(crate) tile_y: i32,
    pub(crate) half_x: i32,
    pub(crate) half_y: i32,
    pub(crate) px_x: i32,
    pub(crate) px_y: i32,
    pub(crate) facing: u8,
}

#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct PictureState {
    pub(crate) id: i32,
    pub(crate) x: i32,
    pub(crate) y: i32,
    pub(crate) w: Option<i32>,
    pub(crate) h: Option<i32>,
    pub(crate) opacity: i32,
    pub(crate) visible: bool,
}

/// FNV-1a (32-bit) over the values as little-endian `i32`s.
pub(crate) fn fnv1a_i32(values: &[i32]) -> String {
    let hash = values
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .fold(0x811c_9dc5_u32, |hash, byte| {
            (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
        });
    format!("0x{hash:08x}")
}

pub(crate) fn capture_state(host: &EngineHost, name: &str, tick: u64) -> StateCheckpoint {
    let world = &host.events.world;
    let half = i32::try_from(host.tile_size() / 2).unwrap_or(0);
    let at = host.player.position();
    #[allow(
        clippy::as_conversions,
        reason = "`Direction` is `repr(u8)` and its discriminants are the numpad digits"
    )]
    let facing = host.player.facing as u8;
    let globals: Vec<i32> = (0..100_u32)
        .map(|index| world.variables.globals.get(&index).copied().unwrap_or(0))
        .collect();
    StateCheckpoint {
        name: name.to_owned(),
        counter: None,
        present: None,
        tick: Some(tick),
        map_id: Some(host.events.map_id),
        player: Some(PlayerState {
            tile_x: host.player.tile_x,
            tile_y: host.player.tile_y,
            half_x: at.x,
            half_y: at.y,
            px_x: at.x.saturating_mul(half),
            px_y: at.y.saturating_mul(half),
            facing,
        }),
        pictures: Some(
            world
                .pictures
                .iter()
                .take(MAX_STATE_PICTURES)
                .map(|(id, picture)| PictureState {
                    id,
                    x: picture.look.x,
                    y: picture.look.y,
                    w: None,
                    h: None,
                    opacity: picture.look.opacity,
                    visible: true,
                })
                .collect(),
        ),
        parallel_ces: Some(host.events.parallel.running_ids()),
        vars_v0_99_fnv1a: Some(fnv1a_i32(&globals)),
        vars_v0_99_nonzero: Some(
            (0..)
                .zip(&globals)
                .filter(|&(_, &value)| value != 0)
                .map(|(index, &value)| (index, value))
                .collect(),
        ),
        cdb_row_counts: world.databases.variable.as_ref().map(|database| {
            database
                .types
                .iter()
                .map(|table| table.data.len())
                .collect()
        }),
    }
}

/// The `--state-json` file. The `null`s and the empty hash stand for what only a native
/// executable has.
pub(crate) fn state_json(checkpoints: &[StateCheckpoint]) -> String {
    #[derive(serde::Serialize)]
    struct File<'a> {
        schema_version: u32,
        source: &'a str,
        exe_sha256_12: &'a str,
        pic_id_off: Option<&'a str>,
        pic_stride: Option<&'a str>,
        checkpoints: &'a [StateCheckpoint],
    }
    let file = File {
        schema_version: 1,
        source: "easywolf",
        exe_sha256_12: "",
        pic_id_off: None,
        pic_stride: None,
        checkpoints,
    };
    // Only strings, numbers and maps keyed by numbers: serialisation cannot fail.
    serde_json::to_string_pretty(&file).unwrap_or_default() + "\n"
}
