//! The party's character sprites (command 270), confirmed in Game.exe.
//!
//! Six slots: the leader (position 1, Game.exe) and five
//! followers (positions 2..=6, + i × 0x250`), each a character
//! sheet file, empty when the slot is unused. Followers are not simulated
//! on the map; the leader's sprite is the player's.

/// Party slots: the leader, then the followers.
pub const PARTY_SLOTS: usize = 6;

/// The party's sprite files, by slot (0 the leader).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Party {
    sprites: [String; PARTY_SLOTS],
}

impl Party {
    /// The party with `sprites`, by slot.
    pub fn from_sprites(sprites: [String; PARTY_SLOTS]) -> Self {
        Self { sprites }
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
    /// move one down, the last one dropping out (Game.exe).
    /// False for positions outside `1..=6`, which Game.exe reports as
    /// errors.
    pub fn insert(&mut self, position: i32, file: &str) -> bool {
        let Some(slot) = slot_of(position) else {
            return false;
        };
        self.sprites[slot..].rotate_right(1);
        self.sprites[slot] = file.to_owned();
        true
    }

    /// Empties every slot, the leader's included ("Erase All Members").
    pub fn erase_all(&mut self) {
        self.sprites = Default::default();
    }
}

/// The slot of 1-based `position`.
fn slot_of(position: i32) -> Option<usize> {
    let slot = usize::try_from(position).ok()?.checked_sub(1)?;
    (slot < PARTY_SLOTS).then_some(slot)
}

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
}
