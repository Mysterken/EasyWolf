//! System information queries (124): the info sources and flags, the system fields,
//! and the mouse state readers.

use super::*;
use crate::camera_axes::{CameraAxes, NO_AXES, SCREEN_X_AXES, SCREEN_Y_AXES};
use crate::map_info::{FieldEffects, character_field};

/// What command 124 reads from besides variables.
pub(super) struct InfoSources<'a> {
    pub(super) map: &'a MapInfo,
    /// The map event whose scope the command runs in (Game.exe's
    /// interpreter; `None` for a common event a trigger started).
    pub(super) this_event: Option<u32>,
    /// The common event the command is in.
    pub(super) common_event: Option<u32>,
    pub(super) playing_bgm: Option<i32>,
    /// The background sounds playing, by channel (fields 2 and 6 read
    /// channel 0).
    pub(super) playing_bgs: &'a BTreeMap<i32, SavedBgs>,
    pub(super) pictures: &'a Pictures,
    pub(super) metrics: Option<&'a dyn PictureMetrics>,
    /// The camera, tile size and zoom the screen conversions read.
    pub(super) screen: ScreenSpace,
    /// The pointer as the frame's input holds it.
    pub(super) mouse: MouseState,
    /// The pointer as the frame before held it, for the click that began
    /// this frame ([`mouse_button_state`]).
    pub(super) mouse_before: MouseState,
    /// The behavior anomalies the read noticed ([`BehaviorAnomaly`]).
    pub(super) anomalies: Cell<AnomalyCounters>,
}

impl InfoSources<'_> {
    /// Counts one `anomaly` of the read in progress.
    fn note(&self, anomaly: BehaviorAnomaly) {
        let mut counters = self.anomalies.get();
        counters.record(anomaly);
        self.anomalies.set(counters);
    }
}

/// Command 124 header bits other than the source (bits 12..16) and the assignment (bits 8..12).
/// Game.exe reads no others and does not reject them (games set `0x40` on map ID / size and
/// character reads), so any other bit is ignored.
pub(super) mod info_flags {
    /// Limit the result to ±999,999.
    pub const CLAMP: i32 = 0x01;
    /// Store into the variable whose reference `dest` holds.
    pub const DEST_INDIRECT: i32 = 0x10;
    /// Coordinates are in half tiles.
    pub const HALF_UNIT: i32 = 0x20;
    /// Character source (3.739): "get the value without effect correction" checked.
    pub const WITHOUT_EFFECTS: i32 = 0x08;
    /// Character source (3.739): the option unchecked, which wins over
    /// [`WITHOUT_EFFECTS`].
    pub const WITH_EFFECTS: i32 = 0x80;
    /// What the map coordinate source reads, bits 16..24: the source is `(header >> 16) & 0xFF`,
    /// valid 0..=30 and 150..=162
    pub const SUB_MODE_MASK: i32 = 0x00FF_0000;
}

/// An indirect 124 destination below the references names `V[n]`.
pub(super) const NORMAL_VARIABLE_BASE: i32 = 2_000_000;

/// Command 124, `[dest, header, ..]`, as in Game.exe. Bits 12..16 of the header pick what is read
/// ([`info_value`]); bits 8..12 apply it to `dest` with [`assign_variable`] (the same nine
/// operators as 121's, saturating, dividing by 1 for 0); `0x01` limits the result to ±999,999;
/// `0x10` makes `dest` hold the reference to write (a value below 1,000,000 is `V[n]`). CE 63
/// halves a picture's size with `/=` (header `0x4400`).
///
/// Sources other than 1..4 write nothing. Game.exe pre-initializes the value to `0`
/// (`v3.691`) and ignores header bits it does not read, so a source 1..=4 whose
/// sub-field [`info_value`] does not answer (out of range, or state the core does not keep)
/// still runs the assignment with `0`; the command counts as run (`true`). Skipped (false): a
/// command without its two arguments, and an assignment operator that is not one of the nine.
pub(super) fn apply_info_operation(
    command: &EventCommand,
    scope: &mut Scope<'_>,
    sources: &InfoSources<'_>,
) -> bool {
    let Some((&[dest, header], rest)) = command.int_args.split_first_chunk::<2>() else {
        return false;
    };
    let source = (header >> 12) & 0x0F;
    // Sources 0 and 5..15 write nothing.
    if !(1..=4).contains(&source) {
        return true;
    }
    // A runtime without the picture-at-a-pixel reads leaves the destination as it was: no
    // value would store 0.
    if source == 2 && is_picture_at_mode(header) && !sources.map.compat.picture_at_pixel_reads {
        return true;
    }
    let value = info_value(header, rest, scope, sources).unwrap_or_else(|| {
        // Game.exe stores 0 for a sub-field it has no value for; here it may also be state the
        // core does not keep, so it is counted.
        sources.note(BehaviorAnomaly::SilentGuardDrop);
        0
    });
    let target = if header & info_flags::DEST_INDIRECT != 0 {
        let reference = scope.get_int(dest);
        if reference < FIRST_REFERENCE {
            reference.saturating_add(NORMAL_VARIABLE_BASE)
        } else {
            reference
        }
    } else {
        dest
    };
    let Some(mut result) = assign_variable((header >> 8) & 0x0F, scope.get_int(target), value)
    else {
        return false;
    };
    if header & info_flags::CLAMP != 0 {
        result = result.clamp(-VARIABLE_CLAMP_LIMIT, VARIABLE_CLAMP_LIMIT);
    }
    let axes = assigned_axes(
        (header >> 8) & 0x0F,
        scope.camera_axes(target),
        info_axes(header, rest),
    );
    scope.set_int(target, result);
    scope.set_camera_axes(target, axes);
    true
}

/// The camera axes of what [`info_value`] reads: a character's or a tile's screen position
/// moves with the camera.
fn info_axes(header: i32, args: &[i32]) -> CameraAxes {
    match ((header >> 12) & 0x0F, args) {
        (1, &[_, character_field::SCREEN_X, ..]) => SCREEN_X_AXES,
        (1, &[_, character_field::SCREEN_Y, ..]) => SCREEN_Y_AXES,
        (2, _) => match SubMode::from_code((header & info_flags::SUB_MODE_MASK) >> 16) {
            Some(SubMode::TileToScreenX) => SCREEN_X_AXES,
            Some(SubMode::TileToScreenY) => SCREEN_Y_AXES,
            _ => NO_AXES,
        },
        _ => NO_AXES,
    }
}

/// Whether the map-position sub-mode in `header` is one of the picture-at-a-pixel reads.
fn is_picture_at_mode(header: i32) -> bool {
    matches!((header & info_flags::SUB_MODE_MASK) >> 16, 0x9c | 0x9d)
}

/// Command 124 source 2 (map and screen positions) with the sub-mode in `header`; the
/// coordinates `raw_x` / `raw_y` are read as references.
fn map_position_info(
    header: i32,
    raw_x: i32,
    raw_y: i32,
    scope: &Scope<'_>,
    sources: &InfoSources<'_>,
) -> Option<i32> {
    let map = sources.map;
    if is_picture_at_mode(header) {
        // The topmost picture at a screen pixel: `0x9c` by Z order (ties to the higher
        // ID), `0x9d` by ID alone. The coordinates are pixels, so the half-unit flag
        // does not apply.
        let point = (scope.get_int(raw_x), scope.get_int(raw_y));
        let by_z_order = (header & info_flags::SUB_MODE_MASK) >> 16 == 0x9c;
        return Some(
            sources
                .pictures
                .top_picture_at(point, sources.metrics, by_z_order),
        );
    }
    let (mut x, mut y) = (scope.get_int(raw_x), scope.get_int(raw_y));
    let sub_mode = (header & info_flags::SUB_MODE_MASK) >> 16;
    // The screen conversions (spec section 6): the
    // half-tile flag only changes the units of the tile-to-screen
    // pair, and the screen-point reads ignore it.
    if let Some(mode) = SubMode::from_code(sub_mode) {
        return match mode {
            SubMode::TileToScreenX | SubMode::TileToScreenY => {
                let half = header & info_flags::HALF_UNIT != 0;
                let (sx, sy) = sources.screen.tile_to_screen(half, x, y);
                Some(if mode == SubMode::TileToScreenX {
                    sx
                } else {
                    sy
                })
            }
            _ => sources.screen.read_screen_point(mode, x, y),
        };
    }
    if header & info_flags::HALF_UNIT != 0 {
        (x, y) = (x.div_euclid(2), y.div_euclid(2));
    }
    match sub_mode {
        0 => Some(map.terrain_tag(x, y)),
        1 => Some(
            map.event_at(x, y)
                .map_or(-1, |id| i32::try_from(id).unwrap_or(-1)),
        ),
        2 => Some(i32::from(!map.is_raw_tile_passable(x, y))),
        3 => Some(i32::from(!map.is_tile_passable(x, y))),
        // A tile off the map reads 0 like the terrain tag: Game.exe's
        // range check of the coordinates logs and does not stop the
        // command (provisional: what it then writes is not confirmed).
        4 => Some(map.top_tile_id(x, y).unwrap_or(0)),
        layer @ 5..=7 => {
            let layer = usize::try_from(layer.saturating_sub(5)).ok()?;
            (layer < map.grid.layers).then(|| map.tile_id(x, y, layer).unwrap_or(0))
        }
        layer @ 8..=10 => {
            let layer = usize::try_from(layer.saturating_sub(8)).ok()?;
            (layer < map.grid.layers).then(|| map.tile_tag_layer(x, y, layer).unwrap_or(0))
        }
        _ => None,
    }
}

/// The value command 124 reads for the source in `header` (bits 12..16,
/// Game.exe table) from arguments `args` (those after the
/// header; the field is read as is):
///
/// - `1` character `[char, field]`: `char` is read as a reference twice (by the command, then by
///   the lookup), see [`MapInfo::character`]; no such character reads -1, else
///   [`MapInfo::character_field`];
/// - `3` system information `[field]` (table): `0`
///   "Current Map ID", `1` "Playing BGM Number (Only BGM
///   Selected from `SysDB`)" (the list row playing or -1), `14`
///   "This Map Event ID (In Common, Caller's ID)" (the interpreter's, -1 outside a map event's scope), `15` / `16` the map's width
///   / height, `17` "This Common Event ID" (-1 outside a common
///   event); fields above 35 (and below 0) read 0;
/// - `2` map coordinates `[x, y]`, both read as references, halved when
///   the header has [`info_flags::HALF_UNIT`] (except the passability reads, sub-modes `2` and
///   `3`, which then take the half tile as it is, see
///   [`MapInfo::is_half_tile_raw_passable`]); the
///   sub-mode in bits 16..24 (table): `0` the terrain tag, `1`
///   the ID of the map event on the tile (-1 for none), `2` the passability
///   of the tiles alone and `3` of the tiles and the solid map events
///   (0 open, 1 blocked), `4` the ID of the top chip (the highest layer's
///   that is not 0), `5..=7` the chip ID of layer 0..2, `8..=10` the tag of
///   layer 0..2. `0x9c` / `0x9d` read the ID of the topmost shown picture at the screen
///   pixel `[x, y]` (by Z order, ties to the higher ID; by ID alone), or
///   [`crate::picture::NO_PICTURE_AT`]; the half-unit flag does not apply. The screen
///   conversions of [`SubMode`] (`0x16` / `0x17` tile to screen, `0x98..=0x9b`,
///   `0xa1`, `0xa2` screen point to tile, half tile and world pixel) read
///   the camera and zoom ([`ScreenSpace`]). A tile ID off the map or its
///   layers, and the other sub-modes, read nothing;
/// - `4` picture `[id, field]`, the ID read as a reference: [`Pictures::info`].
///
/// `None` for the fields that need state the core does not keep (BGS, sound positions and
/// lengths, the mouse, the main event's ID and line, memory).
pub(super) fn info_value(
    header: i32,
    args: &[i32],
    scope: &Scope<'_>,
    sources: &InfoSources<'_>,
) -> Option<i32> {
    let map = sources.map;
    match ((header >> 12) & 0x0F, args) {
        (1, &[character, field, ..]) => {
            let id = scope.get_int(scope.get_int(character));
            // Field 10 reads a follower's own ID (-3..=-7), whether the map
            // keeps a character for it or not.
            if field == CHARACTER_ID_FIELD && crate::map_info::character_id::FOLLOWERS.contains(&id)
            {
                return Some(id);
            }
            match map.character(id, sources.this_event) {
                CharacterLookup::Found(found) => {
                    map.character_field_with(found, field, field_effects(header, map))
                }
                CharacterLookup::Missing => {
                    sources.note(BehaviorAnomaly::UnresolvedTarget);
                    Some(-1)
                }
                // The followers are not kept on the map: their other fields read as absent.
                CharacterLookup::Follower => {
                    sources.note(BehaviorAnomaly::UnresolvedTarget);
                    Some(-1)
                }
            }
        }
        (3, &[field, ..]) => system_info(field, scope, sources),
        (2, &[raw_x, raw_y, ..]) => {
            if is_picture_at_mode(header) {
                map_position_info(header, raw_x, raw_y, scope, sources)
            } else {
                map_coordinate_info(header, raw_x, raw_y, scope, sources)
            }
        }
        (4, &[id, field, ..]) => {
            let id = scope.get_int(id);
            if field == MOUSE_OVER_FIELD {
                let screen = scope.vars.known_screen_size();
                let camera = sources.screen.camera;
                if sources.pictures.get(id).is_some_and(|picture| {
                    picture.is_offscreen(
                        screen,
                        sources.metrics,
                        (camera, sources.map.compat.picture_box),
                    )
                }) {
                    sources.note(BehaviorAnomaly::OffscreenInteractivePicture);
                }
            }
            sources.pictures.info(
                id,
                field,
                sources.metrics,
                (scope.get_int(MOUSE_X_REF), scope.get_int(MOUSE_Y_REF)),
            )
        }
        _ => None,
    }
}

/// What a character read's header says about effects. A runtime before 3.739 reads neither
/// bit.
fn field_effects(header: i32, map: &MapInfo) -> FieldEffects {
    if !map.compat.info_effect_option {
        FieldEffects::ScreenOnly
    } else if header & info_flags::WITH_EFFECTS != 0 {
        FieldEffects::Included
    } else if header & info_flags::WITHOUT_EFFECTS != 0 {
        FieldEffects::Excluded
    } else {
        FieldEffects::ScreenOnly
    }
}

/// Command 124 source 2, the map coordinates (see [`info_value`]).
fn map_coordinate_info(
    header: i32,
    raw_x: i32,
    raw_y: i32,
    scope: &Scope<'_>,
    sources: &InfoSources<'_>,
) -> Option<i32> {
    let map = sources.map;
    let (mut x, mut y) = (scope.get_int(raw_x), scope.get_int(raw_y));
    let sub_mode = (header & info_flags::SUB_MODE_MASK) >> 16;
    // The screen conversions (spec section 6): the
    // half-tile flag only changes the units of the tile-to-screen
    // pair, and the screen-point reads ignore it.
    if let Some(mode) = SubMode::from_code(sub_mode) {
        return match mode {
            SubMode::TileToScreenX | SubMode::TileToScreenY => {
                let half = header & info_flags::HALF_UNIT != 0;
                let (sx, sy) = sources.screen.tile_to_screen(half, x, y);
                Some(if mode == SubMode::TileToScreenX {
                    sx
                } else {
                    sy
                })
            }
            _ => sources.screen.read_screen_point(mode, x, y),
        };
    }
    if header & info_flags::HALF_UNIT != 0 {
        // The passability reads take half tiles as they are: the quarter of a tile
        // a half tile falls in matters to them.
        match sub_mode {
            2 => return Some(i32::from(!map.is_half_tile_raw_passable(x, y))),
            3 => return Some(i32::from(!map.is_half_tile_passable(x, y))),
            _ => {}
        }
        (x, y) = (x.div_euclid(2), y.div_euclid(2));
    }
    match sub_mode {
        0 => Some(map.terrain_tag(x, y)),
        1 => Some(
            map.event_at(x, y)
                .map_or(-1, |id| i32::try_from(id).unwrap_or(-1)),
        ),
        2 => Some(i32::from(!map.is_raw_tile_passable(x, y))),
        3 => Some(i32::from(!map.is_tile_passable(x, y))),
        // A tile off the map reads 0 like the terrain tag: Game.exe's
        // range check of the coordinates logs and does not stop the
        // command (provisional: what it then writes is not confirmed).
        4 => Some(map.top_tile_id(x, y).unwrap_or(0)),
        layer @ 5..=7 => {
            let layer = usize::try_from(layer.saturating_sub(5)).ok()?;
            (layer < map.grid.layers).then(|| map.tile_id(x, y, layer).unwrap_or(0))
        }
        layer @ 8..=10 => {
            let layer = usize::try_from(layer.saturating_sub(8)).ok()?;
            (layer < map.grid.layers).then(|| map.tile_tag_layer(x, y, layer).unwrap_or(0))
        }
        _ => None,
    }
}

/// Command 124 source 3, the system fields (see [`info_value`]).
// lint-complexity: allow(reason = "flat table: one arm per command 124 system field")
pub(super) fn system_info(field: i32, scope: &Scope<'_>, sources: &InfoSources<'_>) -> Option<i32> {
    let map = sources.map;
    let or_none = |id: Option<u32>| id.map_or(Some(-1), |id| i32::try_from(id).ok());
    match field {
        system_field::MAP_ID => i32::try_from(map.map_id).ok(),
        system_field::PLAYING_BGM => Some(sources.playing_bgm.unwrap_or(-1)),
        // The row of channel 0's list sound if it still names a row.
        system_field::PLAYING_BGS => Some(
            sources
                .playing_bgs
                .get(&0)
                .and_then(|bgs| bgs.number)
                .filter(|&row| list_entry(scope.databases(), BGS_LIST_TYPE, row).is_some())
                .unwrap_or(-1),
        ),
        // No playback position is known (Game.exe leaves 0 when nothing
        // plays).
        system_field::BGM_POSITION | system_field::BGS_POSITION => Some(0),
        // The track's real length is not known to the core: any sound
        // playing, by list row or by file name, reads a positive
        // placeholder, a stopped channel -1 (games test `>= 1`).
        system_field::BGM_LENGTH => {
            let playing = sources.playing_bgm.is_some()
                || !scope
                    .vars
                    .system_string(SYSTEM_STRING_PLAYING_BGM)
                    .is_empty();
            Some(if playing { PLAYING_LENGTH_MS } else { -1 })
        }
        system_field::BGS_LENGTH => Some(if sources.playing_bgs.contains_key(&0) {
            PLAYING_LENGTH_MS
        } else {
            -1
        }),
        system_field::MAP_ZOOM_PERCENT => Some(sources.screen.zoom_percent),
        system_field::MAP_ZOOM_X => Some(sources.screen.zoom_center.0),
        system_field::MAP_ZOOM_Y => Some(sources.screen.zoom_center.1),
        system_field::THIS_EVENT => or_none(sources.this_event),
        system_field::MAP_WIDTH => Some(map.size.0),
        system_field::MAP_HEIGHT => Some(map.size.1),
        system_field::THIS_COMMON_EVENT => or_none(sources.common_event),
        system_field::MOUSE_LEFT => Some(mouse_button_state(
            sources.mouse.left,
            sources.mouse_before.left,
        )),
        system_field::MOUSE_RIGHT => Some(mouse_button_state(
            sources.mouse.right,
            sources.mouse_before.right,
        )),
        system_field::MOUSE_MIDDLE => Some(mouse_button_state(
            sources.mouse.middle,
            sources.mouse_before.middle,
        )),
        system_field::MOUSE_WHEEL => Some(sources.mouse.wheel),
        system_field::MOUSE_DX => Some(sources.mouse.dx),
        system_field::MOUSE_DY => Some(sources.mouse.dy),
        system_field::MOUSE_EVENT => Some(event_under_mouse(sources)),
        system_field::MOUSE_X => Some(mouse_in_screen(
            sources.mouse.x,
            scope.vars.known_screen_size().0,
        )),
        system_field::MOUSE_Y => Some(mouse_in_screen(
            sources.mouse.y,
            scope.vars.known_screen_size().1,
        )),
        system_field::MOUSE_INSIDE => Some(i32::from(sources.mouse.inside)),
        // The length of the map's dense event list, whatever the IDs.
        system_field::MAP_EVENT_COUNT => i32::try_from(map.events.len()).ok(),
        // The other cases of the table (0..=35) and the
        // fields past it read 0.
        _ => Some(0),
    }
}

/// Command 124 source 1 field 10: the character's ID.
const CHARACTER_ID_FIELD: i32 = 10;

/// Command 124 source 4 field 8: whether the mouse is over the picture.
const MOUSE_OVER_FIELD: i32 = 8;

/// The variable holding the mouse's X position.
pub(super) const MOUSE_X_REF: i32 = SYSTEM_VARIABLE_REF + SYSTEM_MOUSE_X.cast_signed();

/// The variable holding the mouse's Y position.
pub(super) const MOUSE_Y_REF: i32 = SYSTEM_VARIABLE_REF + SYSTEM_MOUSE_Y.cast_signed();

/// A mouse button as command 124 reads it (Game.exe's system information
/// fields 7..=9): 2 on the frame the button goes down, 1 while it stays down
/// and 0 up. Game.exe checks the press of this frame first, then the held
/// state, so a game that tells a click from a hold tests for 2.
pub(super) fn mouse_button_state(now: bool, before: bool) -> i32 {
    match (now, before) {
        (true, false) => 2,
        (true, true) => 1,
        (false, _) => 0,
    }
}

/// Whether command 124 `command` reads a picture (source 4): the only source that
/// measures one, with the host's [`PictureMetrics`].
pub(super) fn reads_picture_info(command: &EventCommand) -> bool {
    command
        .int_args
        .get(1)
        .is_some_and(|header| (header >> 12) & 0x0F == 4)
}

/// Whether command 124 `command` reads the pointer (system information
/// fields 7..=13, 20, 21 and 29): the game then handles the mouse itself.
pub(super) fn reads_mouse_info(command: &EventCommand) -> bool {
    use system_field as f;
    let source = command.int_args.get(1).map(|header| (header >> 12) & 0x0F);
    let field = command.int_args.get(2).copied();
    source == Some(3)
        && field.is_some_and(|field| {
            (f::MOUSE_LEFT..=f::MOUSE_EVENT).contains(&field)
                || [f::MOUSE_X, f::MOUSE_Y, f::MOUSE_INSIDE].contains(&field)
        })
}

/// The ID of the map event on the tile under the pointer, 0 for the hero when no
/// event stands there, -1 for no one (the pointer off the map included).
///
/// Provisional: the event is looked for before the hero, on the tile the
/// screen point lands on ([`ScreenSpace`], so the camera and zoom count).
pub(super) fn event_under_mouse(sources: &InfoSources<'_>) -> i32 {
    let (x, y) = (sources.mouse.x, sources.mouse.y);
    let tile = |mode| sources.screen.read_screen_point(mode, x, y);
    let (Some(tile_x), Some(tile_y)) = (tile(SubMode::TileX), tile(SubMode::TileY)) else {
        return -1;
    };
    if let Some(id) = sources.map.event_at(tile_x, tile_y) {
        return i32::try_from(id).unwrap_or(-1);
    }
    let hero = sources.map.hero.position;
    if (hero.x.div_euclid(2), hero.y.div_euclid(2)) == (tile_x, tile_y) {
        0
    } else {
        -1
    }
}

/// `position` held to `0..size` pixels (`size` unknown, 0 or less: as it is).
pub(super) fn mouse_in_screen(position: i32, size: i32) -> i32 {
    if size > 0 {
        position.clamp(0, size.saturating_sub(1))
    } else {
        position
    }
}

/// Command 124 system information fields, in the editor's order ("Current
/// Map ID; Playing BGM Number; Playing BGS Number; BGM Playback Position;
/// BGS Playback Position; Current BGM Length; Current BGS Length; Mouse
/// Left / Right / Middle Click; Mouse Wheel / X / Y Delta; Event ID at Mouse
/// Position; This Map Event ID; Map Width; Map Height; This Common Event
/// ID; Active Event ID; Active Event Line; ...").
pub(super) mod system_field {
    pub const MAP_ID: i32 = 0;
    pub const PLAYING_BGM: i32 = 1;
    pub const PLAYING_BGS: i32 = 2;
    pub const BGM_POSITION: i32 = 3;
    pub const BGS_POSITION: i32 = 4;
    pub const BGM_LENGTH: i32 = 5;
    pub const BGS_LENGTH: i32 = 6;
    /// The buttons held (1) or not (0).
    pub const MOUSE_LEFT: i32 = 7;
    pub const MOUSE_RIGHT: i32 = 8;
    pub const MOUSE_MIDDLE: i32 = 9;
    /// The wheel notches this frame, positive up.
    pub const MOUSE_WHEEL: i32 = 10;
    /// How far the pointer moved this frame.
    pub const MOUSE_DX: i32 = 11;
    pub const MOUSE_DY: i32 = 12;
    /// The ID of the map event under the pointer.
    pub const MOUSE_EVENT: i32 = 13;
    pub const THIS_EVENT: i32 = 14;
    pub const MAP_WIDTH: i32 = 15;
    pub const MAP_HEIGHT: i32 = 16;
    pub const THIS_COMMON_EVENT: i32 = 17;
    /// The pointer's position in the game's pixels.
    pub const MOUSE_X: i32 = 20;
    pub const MOUSE_Y: i32 = 21;
    /// How many events the current map holds (not the highest ID).
    pub const MAP_EVENT_COUNT: i32 = 26;
    /// 1 while the pointer is over the game's window.
    pub const MOUSE_INSIDE: i32 = 29;
    /// The map zoom's percent and center.
    pub const MAP_ZOOM_PERCENT: i32 = 31;
    pub const MAP_ZOOM_X: i32 = 32;
    pub const MAP_ZOOM_Y: i32 = 33;
}

/// What fields 5 and 6 read for a sound that is playing: the engine does not
/// know the track's length, and games only test it against 1.
pub(super) const PLAYING_LENGTH_MS: i32 = 1000;
