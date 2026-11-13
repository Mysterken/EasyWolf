//! The integration tests of `wolf-core`, linked as one test binary: one link per file cost minutes
//! and gigabytes on a shared machine. Run one file with `just t wolf-core -E 'test(<file>::)'`.
//! Tests that need a process of their own stay beside this directory (`crash_context`, `steady_state_zero_alloc`).

mod common;
mod fixture_movement;
mod native_save_interop;
mod native_save_other_maps;
mod native_state_restore;
mod native_stream_roundtrip;
mod native_writer;
mod opcode_audio_display;
mod opcode_branches;
mod opcode_database;
mod opcode_pictures;
mod opcode_variables;
mod opcode_world;
mod sample_text_codes;
mod save_load_lifecycle;
mod v200_autotiles;
mod vm_telemetry;
