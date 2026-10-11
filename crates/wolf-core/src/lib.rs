//! `EasyWolf` core engine runtime: platform-agnostic game state and logic.

pub mod collision;
pub mod direction;
pub mod input;
pub mod player;

#[cfg(test)]
mod test_support;

pub use collision::{CollisionWorld, MapCollision, is_empty_tile};
pub use direction::Direction;
pub use input::InputSnapshot;
pub use player::{DEFAULT_SPRINT_TICKS, DEFAULT_WALK_TICKS, Player};
