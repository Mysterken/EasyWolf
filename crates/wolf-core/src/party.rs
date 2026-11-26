//! The party's character sprites (command 270), confirmed in Game.exe
//! (handler).
//!
//! Six slots: the leader (position 1, Game.exe) and five
//! followers (positions 2..=6), each a character
//! sheet file, empty when the slot is unused. Followers are not simulated
//! on the map; the leader's sprite is the player's.

/// Party slots: the leader, then the followers.
pub const PARTY_SLOTS: usize = 6;

/// The party's sprite files, by slot (0 the leader).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Party {
    sprites: [String; PARTY_SLOTS],
    /// The buffer "Save Party Graphics" fills, which "Load Party Graphics" copies back.
    saved: [String; PARTY_SLOTS],
}

impl Party {
    /// The party with `sprites`, by slot.
    pub fn from_sprites(sprites: [String; PARTY_SLOTS]) -> Self {
        Self {
            sprites,
            ..Self::default()
        }
    }

    /// The sprite file of slot `slot` (0 the leader), `""` when unused.
    pub fn sprite(&self, slot: usize) -> &str {
        self.sprites.get(slot).map_or("", String::as_str)
    }

    /// The leader's sprite file.
    pub fn leader(&self) -> &str {
        self.sprite(0)
    }

    /// Inserts `file` at `position` (1 the leader): the slots from there
    /// move one down, the last one dropping out.
    /// False for positions outside `1..=6`, which Game.exe reports as
    /// errors.
    pub fn insert(&mut self, position: i32, file: &str) -> bool {
        let Some(tail) = slot_of(position).and_then(|slot| self.sprites.get_mut(slot..)) else {
            return false;
        };
        tail.rotate_right(1);
        if let Some(first) = tail.first_mut() {
            *first = file.to_owned();
        }
        true
    }

    /// Sets the sprite at `position` without moving the others (the v2 game's
    /// operation 2). False outside `1..=6`.
    pub fn set(&mut self, position: i32, file: &str) -> bool {
        let Some(sprite) = slot_of(position).and_then(|slot| self.sprites.get_mut(slot)) else {
            return false;
        };
        *sprite = file.to_owned();
        true
    }

    /// Empties the slot at `position` (operation 0). False
    /// outside `1..=6`.
    pub fn remove(&mut self, position: i32) -> bool {
        self.set(position, "")
    }

    /// Empties every slot holding `file` (operation 3).
    pub fn remove_matching(&mut self, file: &str) {
        for sprite in self.sprites.iter_mut().filter(|sprite| *sprite == file) {
            sprite.clear();
        }
    }

    /// Moves the members toward the leader's slot in their order, leaving
    /// the empty slots at the end ("Push Members to Front",
    pub fn push_to_front(&mut self) {
        // A stable sort on "is empty" keeps the members' order.
        self.sprites.sort_by_key(String::is_empty);
    }

    /// Empties every slot, the leader's included ("Erase All Members").
    pub fn erase_all(&mut self) {
        self.sprites = Default::default();
    }

    /// Copies the slots to the saved buffer ("Save Party Graphics").
    pub fn save(&mut self) {
        self.saved.clone_from(&self.sprites);
    }

    /// Copies the saved buffer back to the slots ("Load Party Graphics");
    /// empty slots when nothing was saved.
    pub fn load(&mut self) {
        self.sprites.clone_from(&self.saved);
    }
}

/// The slot of 1-based `position`.
fn slot_of(position: i32) -> Option<usize> {
    let slot = usize::try_from(position).ok()?.checked_sub(1)?;
    (slot < PARTY_SLOTS).then_some(slot)
}

crate::savestate::codec::persist_struct!(Party { sprites, saved });

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn inserts_shift_the_slots_after_them() {
        let mut party = Party::default();
        assert!(party.insert(1, "CharaChip/Hero.png"));
        assert!(party.insert(1, "CharaChip/Lead.png"));
        assert!(party.insert(2, "CharaChip/Second.png"));
        let slots: Vec<&str> = (0..PARTY_SLOTS).map(|i| party.sprite(i)).collect();
        assert_eq!(
            slots,
            [
                "CharaChip/Lead.png",
                "CharaChip/Second.png",
                "CharaChip/Hero.png",
                "",
                "",
                ""
            ]
        );
        // The last slot drops out.
        for n in 0..4 {
            party.insert(1, &format!("{n}"));
        }
        assert_eq!(party.sprite(5), "CharaChip/Second.png");
        assert!(!party.insert(0, "x") && !party.insert(7, "x"));
        party.erase_all();
        assert_eq!(party, Party::default());
        assert_eq!(party.leader(), "");
    }

    #[test]
    fn save_and_load_restore_the_slots_and_survive_erase_all() {
        // The v2 game: the six slots go
        // to a buffer of their own and come back from it.
        let mut party = Party::from_sprites(["A", "B", "", "", "", "F"].map(str::to_owned));
        party.save();
        assert!(party.set(1, "Changed") && party.remove(2));
        party.erase_all();
        assert_eq!(party.leader(), "");
        party.load();
        let slots: Vec<&str> = (0..PARTY_SLOTS).map(|i| party.sprite(i)).collect();
        assert_eq!(slots, ["A", "B", "", "", "", "F"]);
        // Nothing saved: loading empties the slots.
        let mut fresh = Party::from_sprites(["X"; PARTY_SLOTS].map(str::to_owned));
        fresh.load();
        assert_eq!(fresh.leader(), "");
    }

    #[test]
    fn set_remove_and_remove_matching_keep_the_other_slots() {
        let mut party = Party::from_sprites(["A", "B", "A", "", "", ""].map(str::to_owned));
        assert!(party.set(2, "Z"));
        assert_eq!(party.sprite(1), "Z");
        assert_eq!(party.sprite(0), "A", "nothing shifts");
        assert!(party.remove(1));
        assert_eq!((party.leader(), party.sprite(2)), ("", "A"));
        party.remove_matching("A");
        assert_eq!((party.sprite(1), party.sprite(2)), ("Z", ""));
        for position in [0, 7, -1] {
            assert!(!party.set(position, "x") && !party.remove(position));
        }
    }
}
