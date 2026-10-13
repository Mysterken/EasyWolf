//! Character sheet animation of map events: the sheet column each page
//! shows on a given tick.

use wolf_parsers::map::{WolfEventPage, page_options};

use crate::player::ANIM_SEQUENCE;

/// Ticks each pattern of an idle (stepping in place) animation is shown, by
/// the page's animation frequency `0..=6`.
///
/// Observed in Game.exe, not confirmed: lower values step faster (the
/// Inn Cat, 1, outpaces the Professor, 3), and a standard NPC (3) takes
/// about one foot step per second, so 30 ticks per pattern and a 2-second
/// cycle. The doubling between levels is unverified.
const IDLE_PATTERN_TICKS: [u64; 7] = [4, 8, 15, 30, 60, 120, 240];

/// The sheet column `page` shows on tick `tick`: with "Idle Animation" on,
/// the walk cycle (neutral, left foot, neutral, right foot) at the page's
/// animation frequency; otherwise the page's fixed `frame`. Every event
/// shares the clock, so equal frequencies step together.
pub fn event_sheet_column(page: &WolfEventPage, tick: u64) -> usize {
    if !page.has_option(page_options::IDLE_ANIMATION) {
        return usize::from(page.frame);
    }
    idle_column(page.animation_frequency(), tick)
}

/// The idle cycle's column on tick `tick` at animation frequency
/// `frequency` (clamped to `0..=6`).
pub(crate) fn idle_column(frequency: u8, tick: u64) -> usize {
    let level = usize::from(frequency).min(IDLE_PATTERN_TICKS.len() - 1);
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
        // Standard frequency (3): 30 ticks per pattern, neutral first, so
        // one foot step per second at 60 FPS.
        let npc = page(0x23, 3, 1);
        assert_eq!(columns(&npc, (0..150).step_by(30)), [1, 0, 1, 2, 1]);
        assert_eq!(columns(&npc, 0..30), [1; 30]);
        // Frequency 1 (the Inn Cat): a shorter interval, 8 ticks.
        let quick = page(0x23, 1, 1);
        assert_eq!(columns(&quick, (0..40).step_by(8)), [1, 0, 1, 2, 1]);
    }

    #[test]
    fn lower_frequencies_step_faster() {
        assert!(IDLE_PATTERN_TICKS.windows(2).all(|w| w[0] < w[1]));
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
            columns(&odd, [0, 239, 240, 480, 720].into_iter()),
            [1, 1, 0, 1, 2]
        );
    }
}
