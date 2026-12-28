//! The host's options, in groups.

use super::EngineHost;

/// The developer switches that show or change the running game. All off by default.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DebugOptions {
    /// Draw the blocked tiles over the map (the "Show Collision" setting).
    pub show_collision: bool,
    /// Draw each map event's ID over it (the "Show Event IDs" setting).
    pub show_event_ids: bool,
    /// Let the hero walk through everything.
    pub no_clip: bool,
}

impl EngineHost {
    /// The developer switches as they are now.
    pub fn debug_options(&self) -> DebugOptions {
        DebugOptions {
            show_collision: self.show_collision,
            show_event_ids: self.show_event_ids,
            no_clip: self.events.world.no_clip,
        }
    }

    /// Sets every developer switch.
    pub fn set_debug_options(&mut self, options: DebugOptions) {
        self.show_collision = options.show_collision;
        self.show_event_ids = options.show_event_ids;
        self.events.world.no_clip = options.no_clip;
    }
}
