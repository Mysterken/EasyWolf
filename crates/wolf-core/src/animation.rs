//! Character sheet animation of map events: the sheet column each page
//! shows on a given tick.

use wolf_parsers::map::{WolfEventPage, page_options};

use crate::player::ANIM_SEQUENCE;

/// Ticks each pattern of an idle (stepping in place) animation is shown, by
/// the page's animation frequency `0..=6`.
///
/// Provisional, not confirmed in Game.exe: the editor offers the frequency
/// scale ("0: Every Frame" .. "6: Extra Long") and "3: Standard" as default;
/// the doubling curve and the standard of 8 ticks (a 32-tick cycle, about
/// half a second at 60 FPS) are unverified.
const IDLE_PATTERN_TICKS: [u64; 7] = [1, 2, 4, 8, 16, 32, 64];

/// The sheet column `page` shows on tick `tick`: with "Idle Animation" on,
/// the walk cycle (neutral, left foot, neutral, right foot) at the page's
/// animation frequency; otherwise the page's fixed `frame`. Every event
/// shares the clock, so equal frequencies step together.
pub fn event_sheet_column(page: &WolfEventPage, tick: u64) -> usize {
    if !page.has_option(page_options::IDLE_ANIMATION) {
        return usize::from(page.frame);
    }
    let level = usize::from(page.animation_frequency()).min(IDLE_PATTERN_TICKS.len() - 1);
    let pattern = tick / IDLE_PATTERN_TICKS[level];
    let len = ANIM_SEQUENCE.len() as u64;
    // The remainder is below the sequence length, so it fits a usize.
    #[allow(clippy::cast_possible_truncation)]
    usize::from(ANIM_SEQUENCE[(pattern % len) as usize])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::test_event;
    use pretty_assertions::assert_eq;

    fn page(flags: u8, frequency: u8, frame: u8) -> WolfEventPage {
        let mut page = test_event(0, 0, 0, 0, Vec::new()).pages.remove(0);
        page.flags = flags;
        page.movement_settings[0] = frequency;
        page.frame = frame;
        page
    }

    fn columns(page: &WolfEventPage, ticks: impl Iterator<Item = u64>) -> Vec<usize> {
        ticks.map(|tick| event_sheet_column(page, tick)).collect()
    }

    #[test]
    fn idle_animation_steps_through_the_walk_cycle() {
        // Standard frequency (3): 8 ticks per pattern, neutral first.
        let npc = page(0x23, 3, 1);
        assert_eq!(columns(&npc, (0..40).step_by(8)), [1, 0, 1, 2, 1]);
        assert_eq!(columns(&npc, 0..8), [1; 8]);
        // A lower value is a shorter interval.
        let quick = page(0x23, 1, 1);
        assert_eq!(columns(&quick, (0..10).step_by(2)), [1, 0, 1, 2, 1]);
    }

    #[test]
    fn without_idle_animation_the_page_frame_holds() {
        let chest = page(0x24, 3, 1);
        assert_eq!(columns(&chest, 0..100), [1; 100]);
        let apples = page(0x24, 3, 0);
        assert_eq!(event_sheet_column(&apples, 57), 0);
        // Out-of-range frequencies clamp to the slowest.
        let odd = page(0x01, 200, 1);
        assert_eq!(
            columns(&odd, [0, 63, 64, 128, 192].into_iter()),
            [1, 1, 0, 1, 2]
        );
    }
}
