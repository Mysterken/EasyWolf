//! Save coverage: every field of the runtime state structs is either written to a native save
//! (`PERSISTED`) or deliberately left out (`TRANSIENT_NON_SAVED`), so adding a field forces a
//! decision, and every persisted picture field survives a write and a load in each decoded layout.
//!
//! "Persisted" means the field reaches a native save through [`SaveData`]; a field only the
//! engine's own savestate keeps counts as not saved here.

use std::collections::BTreeSet;
use std::rc::Rc;

use wolf_core::MemorySaves;
use wolf_core::picture::{
    Anchor, BlendMode, PictureLook, PictureSource, PictureTraits, RestoredPicture,
};
use wolf_core::picture_effect::AutoPatternState;
use wolf_core::save::{DEFAULT_SAVE_PATH, SaveWrite, Saves, StateLayout};

use crate::native_writer::{BUILDS, fresh_game};

/// How a runtime field relates to a native save.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Class {
    /// Written to a native save (the note says where it goes).
    Persisted,
    /// Not written: rebuilt on load, presentation only, or held by the engine's own savestate.
    TransientNonSaved,
}
use Class::{Persisted as P, TransientNonSaved as T};

/// One audited struct: where its source is, its fields and their classification.
struct Audited {
    name: &'static str,
    source: &'static str,
    fields: &'static [(&'static str, Class, &'static str)],
}

const PICTURE: Audited = Audited {
    name: "Picture",
    source: include_str!("../../src/picture/mod.rs"),
    fields: &[
        ("source", P, "RestoredPicture.source"),
        ("anchor", P, "RestoredPicture.traits"),
        ("blend", P, "RestoredPicture.traits"),
        ("divisions", P, "RestoredPicture.traits (sheet divisions)"),
        ("pattern", P, "RestoredPicture.pattern"),
        ("link_to_scroll", P, "RestoredPicture.traits"),
        ("nearest_scaling", T, "documented as not part of a save"),
        ("look", P, "RestoredPicture.look"),
        (
            "screen_camera_axes",
            T,
            "presentation only, documented as not saved",
        ),
        (
            "effects",
            P,
            "only AutoPatternState (RestoredPicture.auto_pattern); see PictureEffects",
        ),
        (
            "filters",
            T,
            "savestate filter section only; a native save has none",
        ),
        ("z_order", P, "RestoredPicture.z_order"),
        (
            "duration",
            T,
            "transition bookkeeping; a restored picture is at rest",
        ),
        ("mask_enabled", P, "SavedMask.pictures"),
        ("motion", T, "a restored picture is at rest"),
        (
            "erasing",
            T,
            "a picture mid-fade-out is left out of restorable()",
        ),
        ("typing", T, "typewriter text progress is not stored"),
        ("ticked_since_show", T, "per-tick bookkeeping"),
        (
            "shown_at",
            P,
            "RestoredPicture.show_order (rank among shown pictures)",
        ),
    ],
};

const PICTURE_EFFECTS: Audited = Audited {
    name: "PictureEffects",
    source: include_str!("../../src/picture_effect.rs"),
    fields: &[
        (
            "flash_color",
            T,
            "command 290 effect state is kept as undecoded words, not rebuilt",
        ),
        ("flash_remaining", T, "same"),
        ("flash_duration", T, "same"),
        (
            "color",
            T,
            "tint ease; the settled tint is PictureLook.color",
        ),
        ("shift", T, "command 290 effect state, not rebuilt"),
        ("shake", T, "same"),
        ("blink", T, "same"),
        ("auto_pattern", P, "RestoredPicture.auto_pattern"),
        ("auto_scale", T, "command 290 effect state, not rebuilt"),
        ("zoom", T, "same"),
        ("rel_pos", T, "same"),
        ("rel_zoom", T, "same"),
        ("rel_angle", T, "same"),
        ("rel_opacity", T, "same"),
        ("video", T, "documented as not saved"),
    ],
};

const EVENT_ACTOR: Audited = Audited {
    name: "EventActor",
    source: include_str!("../../src/actor/mod.rs"),
    fields: &[
        ("event_id", P, "SavedEvent.id"),
        ("body", P, "SavedEvent.position and direction"),
        ("page", P, "LiveEvent.page"),
        ("options", P, "LiveEvent.options"),
        ("animation_frequency", P, "LiveEvent.animation_frequency"),
        ("move_speed", P, "LiveEvent.move_speed"),
        ("move_frequency", P, "LiveEvent.move_frequency"),
        ("opacity", P, "LiveEvent.opacity"),
        ("pattern", P, "LiveEvent.pattern"),
        ("height", P, "LiveEvent.height"),
        ("shadow", T, "derived from the page graphic"),
        ("step_units", T, "movement bookkeeping"),
        ("route_step_units", T, "movement bookkeeping"),
        ("sprite", T, "derived from the page graphic"),
        ("route_index", P, "LiveEvent.route_index"),
        ("wait", T, "a wait in progress is not stored"),
        ("idle_frames", T, "per-tick bookkeeping"),
        ("pushing", T, "per-tick bookkeeping"),
        ("jump", T, "a jump in progress is not stored"),
        ("jump_half", T, "a jump in progress is not stored"),
        ("finished", T, "per-tick bookkeeping"),
        ("forced", T, "a forced route is not stored"),
        ("shift", T, "movement bookkeeping"),
        ("moved", T, "per-tick bookkeeping"),
        ("attempt", T, "per-tick bookkeeping"),
        ("last_direction", T, "movement bookkeeping"),
        ("plan", T, "movement bookkeeping"),
        ("host_route", T, "a running route is not stored"),
        ("turned_on_start", T, "per-tick bookkeeping"),
        ("saved_facing", T, "per-tick bookkeeping"),
        ("erase", P, "LiveEvent.erased and SavedEvent.erased"),
        ("effects", T, "character effects are not stored"),
        ("diagonal_slide", T, "movement bookkeeping"),
        ("mask_enabled", P, "SavedMask.characters"),
        ("overlay_layers", T, "derived from the page graphic"),
    ],
};

const PLAYER: Audited = Audited {
    name: "Player",
    source: include_str!("../../src/player.rs"),
    fields: &[
        ("tile_x", P, "SaveData.position / hero_half_tile"),
        ("tile_y", P, "SaveData.position / hero_half_tile"),
        ("target_x", T, "a step in progress is not stored"),
        ("target_y", T, "a step in progress is not stored"),
        ("half", P, "SaveData.hero_half_tile"),
        ("target_half", T, "a step in progress is not stored"),
        ("step_units", T, "movement bookkeeping"),
        ("full_hitbox", T, "derived from the game's settings"),
        ("pixel", T, "a step in progress is not stored"),
        ("leap", T, "a jump in progress is not stored"),
        ("walking_pose", T, "per-tick bookkeeping"),
        ("facing", P, "SaveData.direction"),
        ("is_moving", T, "a step in progress is not stored"),
        ("motion", T, "a step in progress is not stored"),
        ("step_progress", T, "a step in progress is not stored"),
        ("step_duration", T, "a step in progress is not stored"),
        ("move_speed", P, "SaveData.hero_move_speed"),
        ("speed_table", T, "derived from the game's settings"),
        ("tile_size", T, "derived from the game's settings"),
        ("followers", P, "SaveData.followers"),
        ("following", T, "the follower switch is not stored"),
        ("synchro", T, "movement bookkeeping"),
        ("step_history", T, "follower trail, rebuilt on load"),
        (
            "follower_spacing",
            T,
            "written from the party, not the player",
        ),
        ("pushed_out", T, "per-tick bookkeeping"),
        ("arrived", T, "per-tick bookkeeping"),
        ("chained_step", T, "per-tick bookkeeping"),
        ("accumulator", T, "per-tick bookkeeping"),
        ("cycle_index", T, "animation bookkeeping"),
        ("animation_frequency", T, "animation bookkeeping"),
        ("pattern_count", T, "derived from the graphic"),
        ("walk_animation", T, "animation bookkeeping"),
        ("diagonal_sprites", T, "derived from the game's settings"),
    ],
};

const EVENT_WORLD: Audited = Audited {
    name: "EventWorld",
    source: include_str!("../../src/interpreter/mod.rs"),
    fields: &[
        ("variables", P, "SaveData.variables"),
        ("databases", P, "SaveData.cdb"),
        ("common_events", T, "loaded from the game's data"),
        ("databases_at_boot", T, "loaded from the game's data"),
        ("load_copy", T, "a host's copy of the files a load read"),
        ("said", T, "queue drained into the host's message history"),
        ("common_selves", P, "SaveData.common_selves"),
        ("pictures", P, "SaveData.pictures"),
        (
            "map_info",
            P,
            "SaveData tiles, tileset, events, camera, hero and followers",
        ),
        ("playing_bgm", P, "SaveData.bgm_number"),
        ("playing_bgs", P, "SaveData.bgs"),
        ("metrics", T, "host service"),
        ("screen_tone", P, "SaveData.screen_tone"),
        ("map_zoom", P, "SaveData.map_zoom"),
        ("screen_shake", T, "a shake in progress is not stored"),
        ("party", P, "SaveData.party"),
        ("audio_requests", T, "queue drained by the host"),
        ("zero_volume_is_full", T, "derived from the game's settings"),
        ("transition", T, "a transition in progress is not stored"),
        (
            "screen_transition",
            T,
            "a transition in progress is not stored",
        ),
        ("saves", T, "host service"),
        ("move_routes", T, "a running route is not stored"),
        ("routes_running", T, "a running route is not stored"),
        ("reserved_common_event", T, "request queue"),
        ("start_requests", T, "request queue"),
        (
            "events_move_during_main",
            T,
            "derived from the game's settings",
        ),
        ("mouse_polled", T, "per-tick bookkeeping"),
        ("basic_key_reads", T, "per-tick bookkeeping"),
        ("no_clip", T, "debug switch"),
        ("strings", T, "loaded from the game's data"),
        ("text_input", T, "an input in progress is not stored"),
        ("map_event_names", T, "loaded from the map"),
        ("erase_requests", T, "request queue"),
        ("event_transfers", T, "request queue"),
        ("main_event_in_common", T, "per-tick bookkeeping"),
        ("abort_main_event", T, "per-tick bookkeeping"),
        ("follower_transfers", T, "request queue"),
        ("character_effects", T, "character effects are not stored"),
        ("character_changes", T, "request queue"),
        ("mask", P, "SaveData.mask records"),
        ("character_masks", P, "SaveData.mask characters"),
        ("key_permissions", T, "derived from the game's settings"),
        ("text_encoding", T, "derived from the game's data"),
        (
            "window_taken",
            T,
            "rebuilt from the open windows each update",
        ),
        (
            "choice_ignores_key_input",
            T,
            "derived from the game's settings",
        ),
        (
            "basic_keys_follow_key_input",
            T,
            "derived from the game's settings",
        ),
        (
            "message_showing_is_sampled",
            T,
            "derived from the game's settings",
        ),
        ("choice_hit", T, "per-tick bookkeeping"),
        ("frame_step", T, "derived from the game's settings"),
        ("close_message_request", T, "request queue"),
        ("screen_scroll", T, "a scroll in progress is not stored"),
        (
            "map_chip_overwrites",
            T,
            "map chip overwrites are not stored",
        ),
        ("click_move", T, "per-tick bookkeeping"),
        ("simulated_enter", T, "input simulation"),
        ("simulated_basic_keys", T, "input simulation"),
        ("simulated_keys", T, "input simulation"),
        ("tileset_request", T, "request queue"),
        ("tile_passability", T, "derived from the tileset"),
        (
            "loaded_save",
            T,
            "the base stream a write patches, not state",
        ),
        ("trace", T, "debug recorder"),
    ],
};

/// The names of the fields declared in `pub struct <name> { ... }` of `source`: the lines at one
/// indent step, `name: Type` or `pub name: Type`, skipping doc comments and attributes.
fn declared_fields(source: &str, name: &str) -> Vec<String> {
    let header = format!("pub struct {name} {{");
    let mut lines = source.lines().skip_while(|line| *line != header);
    assert!(lines.next().is_some(), "struct {name} not found");
    let mut fields = Vec::new();
    for line in lines {
        if line == "}" {
            break;
        }
        let Some(rest) = line.strip_prefix("    ") else {
            continue;
        };
        if rest.starts_with([' ', '/', '#']) {
            continue;
        }
        let rest = rest
            .strip_prefix("pub(crate) ")
            .or_else(|| rest.strip_prefix("pub(super) "))
            .or_else(|| rest.strip_prefix("pub "))
            .unwrap_or(rest);
        if let Some((field, _)) = rest.split_once(':') {
            fields.push(field.to_owned());
        }
    }
    fields
}

#[test]
fn every_state_field_is_classified_as_saved_or_not_saved() {
    let mut problems = Vec::new();
    for audited in [PICTURE, PICTURE_EFFECTS, EVENT_ACTOR, PLAYER, EVENT_WORLD] {
        let declared: BTreeSet<String> = declared_fields(audited.source, audited.name)
            .into_iter()
            .collect();
        let classified: BTreeSet<String> = audited
            .fields
            .iter()
            .map(|(field, _, _)| (*field).to_owned())
            .collect();
        assert_eq!(
            classified.len(),
            audited.fields.len(),
            "{}: a field is classified twice",
            audited.name
        );
        for field in declared.difference(&classified) {
            problems.push(format!(
                "{}.{field} is not classified: add it to the registry in tests/it/save_coverage.rs as \
                 persisted (and write and load it) or transient with the reason",
                audited.name
            ));
        }
        for field in classified.difference(&declared) {
            problems.push(format!(
                "{}.{field} is classified but no longer exists",
                audited.name
            ));
        }
        for (field, _, note) in audited.fields {
            if note.trim().is_empty() {
                problems.push(format!("{}.{field} has no note", audited.name));
            }
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

/// A picture with every persisted field off its default.
fn full_picture(id: i32, source: PictureSource, shown: i32) -> RestoredPicture {
    RestoredPicture {
        id,
        source,
        pattern: 3,
        look: PictureLook {
            x: 12,
            y: -34,
            opacity: 150,
            zoom_width: 120,
            zoom_height: 80,
            angle: 450,
            color: [90, 110, 130],
            free_transform: None,
        },
        z_order: 7,
        show_order: shown,
        traits: PictureTraits {
            anchor: Anchor::Center,
            blend: BlendMode::Add,
            divisions: (2, 2),
            link_to_scroll: true,
        },
        auto_pattern: Some(AutoPatternState {
            first: 1,
            last: 4,
            countdown: 5,
            interval: 5,
            mode: 1,
            current: 2,
        }),
        shift: Default::default(),
    }
}

/// Every persisted picture field survives a native write and a load in each decoded layout; a
/// field a layout cannot hold is named in the failure, never skipped silently.
#[test]
fn persisted_picture_fields_survive_a_native_save_in_every_layout() {
    let mut failures = Vec::new();
    for (layout, magic, encoding) in BUILDS {
        let name = format!("{layout:?} {magic:#x}");
        let memory = MemorySaves::new();
        let saves = Saves::new(Rc::new(memory.clone()))
            .with_encoding(encoding)
            .with_native_magic(Some(magic));
        let mut data = fresh_game();
        if layout == StateLayout::Version200 {
            // The v2 record names the 15 autotile chips of its tileset.
            data.tileset.as_mut().unwrap().autotile_chips = vec![String::new(); 15];
        }
        let sent = vec![
            full_picture(1, PictureSource::File("Pic/A.png".to_owned()), 0),
            full_picture(4, PictureSource::File("Pic/B.png".to_owned()), 1),
        ];
        data.pictures = Some(sent.clone());
        let written = saves.write_save(1, DEFAULT_SAVE_PATH, &data);
        if written != SaveWrite::NativeRebuilt {
            failures.push(format!("{name}: write gave {written:?}"));
            continue;
        }
        let loaded = saves.load(1, DEFAULT_SAVE_PATH).expect("the slot loads");
        let back = loaded.pictures.unwrap_or_default();
        for picture in &sent {
            let Some(got) = back.iter().find(|p| p.id == picture.id) else {
                failures.push(format!("{name}: picture {} lost", picture.id));
                continue;
            };
            let mut check = |field: &str, ok: bool| {
                if !ok {
                    failures.push(format!("{name}: picture {} {field} changed", picture.id));
                }
            };
            check("source", got.source == picture.source);
            check("pattern", got.pattern == picture.pattern);
            check("look", got.look == picture.look);
            // The 0x7D layout has no z-order word (`Gates::z_order`): it reads back as 0.
            let z_order = if layout == StateLayout::Version200 {
                0
            } else {
                picture.z_order
            };
            check("z_order", got.z_order == z_order);
            check("anchor", got.traits.anchor == picture.traits.anchor);
            check("blend", got.traits.blend == picture.traits.blend);
            check(
                "divisions",
                got.traits.divisions == picture.traits.divisions,
            );
            check(
                "link_to_scroll",
                got.traits.link_to_scroll == picture.traits.link_to_scroll,
            );
            check("auto_pattern", got.auto_pattern == picture.auto_pattern);
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
