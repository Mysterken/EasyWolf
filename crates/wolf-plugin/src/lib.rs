//! The container readers the player front ends use (`wolf-desktop`, `wolf-web`,
//! `wolf-android`).
//!
//! This crate is a swap point. Built as it is, it gives the built-in readers. A plugin is a
//! crate of the same name in `plugins/<name>/`, offering the same function; `just plug <name>`
//! points every build of this checkout at it, and `just unplug` points them back here.

/// The container readers of this build: the built-in ones
/// ([`wolf_host::ContainerRegistry::builtin`]).
#[must_use]
pub fn container_registry() -> wolf_host::ContainerRegistry {
    wolf_host::ContainerRegistry::builtin()
}
