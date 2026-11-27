// crates/wolf-tools/src/lib.rs
//! Helpers shared by the headless tools in `src/bin/`: the gold-master comparison, PNG output,
//! scenario input scripts and the verification tools' game discovery and reports.
//!
//! Each tool uses only part of these helpers; they are public so that no single binary leaves
//! the rest unused.

pub mod golden_support;
pub mod png_out;
pub mod scenario_input;
pub mod verify_support;
