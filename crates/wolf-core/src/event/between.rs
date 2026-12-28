//! What a host does to a running game between two ticks, without an event of the game's.

use wolf_parsers::EventCommand;

use super::*;
use crate::interpreter::{EventInterpreter, OPCODE_SAVE_LOAD};

/// Command 220's save and load modes.
const SAVE: i32 = 0;
const LOAD: i32 = 1;

impl EventRunner {
    /// Writes the game as it is now into save `slot`, as command 220 does.
    pub fn save_between_ticks(
        &mut self,
        player: &mut Player,
        events: &[WolfMapEvent],
        collision: &MapCollision<'_>,
        slot: i32,
    ) {
        // What command 124 and the save read of the map is brought up to date first.
        self.sync_hero_variables(player);
        let grid = self.map_grid(collision);
        self.refresh_map_info(player, events, collision, grid);
        self.run_one_command(SAVE, slot);
    }

    /// Loads save `slot` as command 220 does; the signal tells the host where the hero goes.
    pub fn load_between_ticks(&mut self, slot: i32) -> Option<InterpreterSignal> {
        self.run_one_command(LOAD, slot)
    }

    fn run_one_command(&mut self, mode: i32, slot: i32) -> Option<InterpreterSignal> {
        let command = EventCommand {
            command_type: OPCODE_SAVE_LOAD,
            int_args: vec![mode, slot],
            branch_depth: 0,
            str_args: Vec::new(),
            route: None,
        };
        let mut interpreter = EventInterpreter::new();
        let scope = crate::variables::EventScope {
            map_id: self.map_id,
            event_id: 0,
        };
        interpreter.start(scope, &[command]);
        interpreter.resume(&ControlInput::default(), &mut self.world)
    }

    /// Whether the hero, a follower or a map event is on a route command 201 gave it, which no
    /// save holds but the hero's.
    pub fn has_forced_routes(&self) -> bool {
        self.hero.has_forced_route()
            || self
                .follower_actors
                .iter()
                .any(EventActor::has_forced_route)
            || self.actors.iter().any(EventActor::has_forced_route)
    }
}
