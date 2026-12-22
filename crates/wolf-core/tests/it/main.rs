//! The integration tests of `wolf-core`, linked as one test binary: one link per file cost minutes
//! and gigabytes on a shared machine. Run one file with `just t wolf-core -E 'test(<file>::)'`.
//! Tests that need a process of their own stay beside this directory (`crash_context`,
//! `steady_state_zero_alloc`, `vm_telemetry`). Under nextest every test has a process of its own, but
//! a plain `cargo test` (the CI test job, `cargo llvm-cov`) runs all of this binary in one: a test
//! that installs a process-wide logger, hook or allocator, or that reads one, belongs beside it.
//! `opcode_branches` is the one installer of the global logger here.

mod common;
mod fixture_movement;
/// The frozen reference-game data the tests read (`tools/freeze_fixtures.py`).
#[path = "../../../../test_support/fixtures.rs"]
mod fixtures;
mod native_save_interop;
mod native_save_other_maps;
mod native_state_restore;
mod native_stream_roundtrip;
mod native_writer;
mod opcode_audio_display;
mod opcode_branches;
mod opcode_database;
mod opcode_pictures;
mod opcode_torture;
mod opcode_variables;
mod opcode_world;
mod sample_text_codes;
mod save_coverage;
mod save_load_lifecycle;
mod save_magic;
mod save_random_state;
mod v200_autotiles;
mod windows_boot_defaults;
