//! The developer key "Start a test here": a normal save of the game as it is now, held in memory,
//! loaded at once, so that the long recording starts from exactly what a save can hold. Many
//! games save only at fixed places, so there may be no save close to a bug.
//!
//! A save does not hold everything a running game has. The key refuses the moments where what
//! would be lost matters (see [`EngineHost::test_start_refusal`]). What is still lost without a
//! word: where each parallel event stood in its commands and waits (they start over), a map
//! event's walk between two tiles, a screen shake or scroll, the flashes and blinking of
//! characters, map chips command 242 is about to write, and sounds still playing.

use super::*;
use wolf_core::SaveWrite;

/// The slot the save is written to, in memory only: `Save/SaveData01.sav`.
const SLOT: i32 = 1;

/// What the key did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestStart {
    /// What the save could not hold, as the save writer names it; usually empty.
    pub lost: Vec<String>,
}

impl EngineHost {
    /// Why a save cannot carry the game as it is now, `None` when it can.
    pub fn test_start_refusal(&self) -> Option<&'static str> {
        let world = &self.events.world;
        let reason = if self.developer_recording.is_none() {
            "Developer Mode is off"
        } else if self.pending_transfer.is_some()
            || self.pending_restart.is_some()
            || self.boot_veil
        {
            "the game is still loading"
        } else if self.text_entry.is_some()
            || self.events.shown_message().is_some()
            || self.events.shown_choices().is_some()
            || self.events.interpreter.has_prompt()
        {
            "a message, choice or input box is open"
        } else if self.events.is_busy() {
            "an event is running"
        } else if world.screen_transition.is_running() {
            "a screen transition is running"
        } else if self.events.has_forced_routes() {
            "a character is on a route"
        } else if self.player.is_moving {
            "the hero is between two tiles"
        } else if self.movement_locked() {
            "the hero cannot move (a menu or a scene)"
        } else if Some(self.events.map_id) == self.start.map_id && self.events.hero.opacity == 0 {
            "this looks like the title screen"
        } else {
            return None;
        };
        Some(reason)
    }

    /// Writes a save of the game now, in memory only, and loads it, as a player who saved
    /// here and continued would. The long recording starts from that load.
    ///
    /// # Errors
    ///
    /// Why not ([`Self::test_start_refusal`], or the game's saves cannot be written); the game
    /// is then as it was.
    pub fn start_test_here(&mut self) -> Result<TestStart, &'static str> {
        if let Some(reason) = self.test_start_refusal() {
            return Err(reason);
        }
        let real = self.events.world.saves.clone();
        self.events.world.saves = real.scratch();
        let started = self.save_and_load_here();
        self.events.world.saves = real;
        started
    }

    /// [`Self::start_test_here`] with the saves in memory.
    fn save_and_load_here(&mut self) -> Result<TestStart, &'static str> {
        self.sync_metrics_base_font_size();
        let collision = MapCollision::new(&self.map, &self.tileset);
        self.events
            .save_between_ticks(&mut self.player, &self.map.events, &collision, SLOT);
        let lost = match self.events.world.saves.last_write() {
            // Only variables that have no room in the save are a loss; the rest of the report is
            // how the map's characters were written.
            Some((SaveWrite::Native | SaveWrite::NativeRebuilt, report)) => report
                .differences()
                .into_iter()
                .filter(|line| line.starts_with("variables"))
                .collect(),
            _ => return Err("this game's saves cannot be written in its own format"),
        };
        // As a load from the game: what the save holds replaces the running game's.
        let Some(signal @ InterpreterSignal::GameLoaded { .. }) =
            self.events.load_between_ticks(SLOT)
        else {
            return Err("the save does not load back");
        };
        self.handle_signal(signal);
        self.sync_metrics_base_font_size();
        self.sync_font_slots();
        self.mark_test_start();
        Ok(TestStart { lost })
    }
}

#[cfg(test)]
mod tests;
