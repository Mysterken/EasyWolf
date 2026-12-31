//! The integration tests of `wolf-host`, linked as one test binary: one link per file cost minutes
//! and gigabytes on a shared machine. Run one file with `just t wolf-host -E 'test(<file>::)'`.
//! Tests that need a process of their own stay beside this directory (`crash_hook`).

mod bgs_map_load;
mod choice_drag;
mod click_move;
mod common_event_names;
mod erased_after_load;
/// The frozen reference-game data the tests read (`tools/freeze_fixtures.py`).
#[path = "../../../../test_support/fixtures.rs"]
mod fixtures;
mod fog_load;
mod game_over_continue;
#[cfg(feature = "gpu")]
mod gpu_frames;
mod load_camera;
mod message_bar_after_early_confirm;
mod message_text;
mod movie_stand_in_wait;
mod multi_target_smoke;
mod native_save_other_map;
mod native_save_pictures;
mod native_save_roundtrip;
mod native_save_writer;
mod native_tiles;
mod other_maps_self_variables;
mod parallel_choice_window;
mod parallel_events_and_the_hero;
mod play_time_load;
mod play_time_v200;
mod probe_taps;
mod ring_follows_hero;
mod save_menu_pulse;
mod save_text;
mod split_archive_boot;
mod support;
mod tap_interact;
mod tap_to_walk;
mod tap_walk_barrier;
mod tap_walk_bump;
mod tap_walk_cancel;
mod tap_walk_key_feed;
mod texture_budget;
mod tiles_past_the_set;
mod touch_navigation;
mod unassigned_autotile_walk;
