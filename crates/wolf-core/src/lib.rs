//! `EasyWolf` core engine runtime: platform-agnostic game state and logic.

pub mod collision;
pub mod direction;
pub mod event;
pub mod input;
pub mod interpreter;
pub mod message;
pub mod player;
pub mod variables;

#[cfg(test)]
mod test_support;

pub use collision::{CollisionWorld, MapCollision, is_empty_tile};
pub use direction::Direction;
pub use event::{EventRunner, TRIGGER_ACTION_KEY, TRIGGER_PLAYER_TOUCH};
pub use input::InputSnapshot;
pub use interpreter::{
    ChoiceCancel, ChoicePrompt, ControlInput, EventInterpreter, InterpreterSignal,
};
pub use player::{DEFAULT_SPRINT_TICKS, DEFAULT_WALK_TICKS, Player};
pub use variables::{EventScope, VarRef, VariableStore};
