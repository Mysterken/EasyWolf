// crates/wolf-core/src/character_shadow.rs
//! The shadows of the hero and the followers: the values character variable field 5 holds
//! (`9_180_005`, `9_180_015..=9_180_055`) and the shadow number each character shows.
//!
//! The hero's also lives in system variable 36 ([`crate::system_info::SYSTEM_HERO_SHADOW`]),
//! which saves keep.
//!
//! A shadow number is a row of the system database's shadow graphics; [`NO_SHADOW`] draws
//! none. A map event's shadow is its actor's ([`crate::actor::EventActor::shadow`]), not kept here.

use crate::follower::FOLLOWER_COUNT;

/// The shadow number that draws no shadow.
pub const NO_SHADOW: u8 = u8::MAX;

/// The follower value that takes the hero's shadow; every lower value draws none.
const INHERIT_HERO: i32 = -1;

/// The hero's and the followers' shadow values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CharacterShadows {
    /// The hero's shadow number, 0 at boot.
    pub hero: u8,
    /// The value written for each follower (index 0 is the first), `-1` at boot. Read it
    /// through [`Self::follower`], which resolves it to a shadow number.
    pub followers: [i32; FOLLOWER_COUNT],
}

impl Default for CharacterShadows {
    fn default() -> Self {
        Self {
            hero: 0,
            followers: [INHERIT_HERO; FOLLOWER_COUNT],
        }
    }
}

impl CharacterShadows {
    /// The shadow number follower `slot` shows (0 is the first follower); [`NO_SHADOW`]
    /// for a slot no follower has.
    pub fn follower(&self, slot: usize) -> u8 {
        self.followers.get(slot).map_or(NO_SHADOW, |&value| {
            effective_follower_shadow(value, self.hero)
        })
    }
}

/// The shadow number a follower holding `value` shows beside a hero showing `hero`: `-1`
/// takes the hero's, a lower value draws none, and any other value is its low byte.
pub const fn effective_follower_shadow(value: i32, hero: u8) -> u8 {
    match value {
        INHERIT_HERO => hero,
        ..INHERIT_HERO => NO_SHADOW,
        _ => low_byte(value),
    }
}

/// The byte of `value` a shadow field stores: its low 8 bits.
pub(crate) const fn low_byte(value: i32) -> u8 {
    value.to_le_bytes()[0]
}

/// The low 16 bits of `value`, sign-extended: what system variable 36, the hero's
/// shadow, holds.
pub(crate) fn low_word(value: i32) -> i32 {
    let [low, high, ..] = value.to_le_bytes();
    i32::from(i16::from_le_bytes([low, high]))
}

/// A shadow number as command 124 reads it: -1 for none.
pub(crate) fn shadow_info_value(shadow: u8) -> i32 {
    if shadow == NO_SHADOW {
        -1
    } else {
        i32::from(shadow)
    }
}

crate::savestate::codec::persist_struct!(CharacterShadows { hero, followers });

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn a_follower_inherits_at_minus_1_and_is_suppressed_below() {
        assert_eq!(
            [-1, -2, i32::MIN, 0, 3, 255, 256 + 4].map(|v| effective_follower_shadow(v, 7)),
            [7, NO_SHADOW, NO_SHADOW, 0, 3, NO_SHADOW, 4]
        );
    }

    #[test]
    fn the_boot_followers_show_the_heros_shadow() {
        let mut shadows = CharacterShadows::default();
        assert_eq!((shadows.hero, shadows.follower(0)), (0, 0));
        shadows.hero = 2;
        assert_eq!(shadows.follower(FOLLOWER_COUNT - 1), 2);
        assert_eq!(shadows.follower(FOLLOWER_COUNT), NO_SHADOW);
    }
}
