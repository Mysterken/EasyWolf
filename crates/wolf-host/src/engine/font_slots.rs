//! The fonts an event replaces while the game runs, through the font system strings.

use wolf_core::system_info::FONT_SYSTEM_STRINGS;

use super::*;

impl EngineHost {
    /// Reloads the fonts whose system string ([`FONT_SYSTEM_STRINGS`]) changed, by an event or a
    /// loaded state: a name replaces the slot's font, an empty string gives the game's own back.
    pub(super) fn sync_font_slots(&mut self) {
        let names = FONT_SYSTEM_STRINGS.map(|n| self.events.world.variables.system_string(n));
        if names
            .iter()
            .zip(&self.font_overrides)
            .all(|(&name, old)| name == old)
        {
            return;
        }
        let names = names.map(str::to_owned);
        let slots = self
            .font_names
            .iter_mut()
            .zip(&self.default_font_names)
            .zip(names.iter().zip(&self.font_overrides));
        for (slot, ((current, default), (name, old))) in slots.enumerate() {
            if name != old {
                current.clone_from(if name.is_empty() { default } else { name });
                self.fonts.borrow_mut().unload_font(slot);
            }
        }
        self.font_overrides = names;
        self.assign_fonts();
    }
}
