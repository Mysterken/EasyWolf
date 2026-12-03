//! Zero-toolchain repacking of a WOLF RPG game onto the released `EASYWolf` runtimes.

// Complexity gates (thresholds in the root clippy.toml). A flat table that
// cannot be split takes `#[allow(clippy::lint, reason = "...")]` on the function itself.
#![cfg_attr(
    not(test),
    deny(
        clippy::cognitive_complexity,
        clippy::too_many_lines,
        clippy::excessive_nesting,
        clippy::large_types_passed_by_value,
        clippy::large_stack_arrays
    )
)]
// Test code is outside the complexity gates, as it is outside the strict lints: the loops of a
// test over its cases read better nested than split into helpers.
#![cfg_attr(
    test,
    allow(
        clippy::excessive_nesting,
        reason = "test code is outside the complexity gates"
    )
)]
pub mod apk;
pub mod axml;
pub mod compress;
pub mod desktop;
pub mod discovery;
pub mod error;
pub mod icon;
pub mod pe_rsrc;
pub mod sanitize;
pub mod sign;
pub mod web;
pub mod zip;
