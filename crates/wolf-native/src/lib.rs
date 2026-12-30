//! What the native front ends (desktop and Android) share. The browser front end plays through
//! Web Audio and does not use it.
//!
//! - [`sound`]: the one sound player; a front end adds its output stream, its files and where its
//!   SoundFont comes from.

#![forbid(unsafe_code)]
#![cfg_attr(not(test), deny(missing_docs))]
// Complexity gates (thresholds in the root clippy.toml).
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

pub mod sound;

#[doc(hidden)]
pub use wolf_core;
