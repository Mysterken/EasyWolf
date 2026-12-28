//! The developer input ring: the input of the last [`INPUT_RING_CAPACITY`] ticks, exported as the
//! `input.jsonl` and `mouse.jsonl` scripts the headless tools replay (`run_scenario`,
//! `replay_state`).
//!
//! The ring keeps one [`InputSnapshot`] per tick (what the front end handed the host for that
//! tick), so a script can start at any tick the ring still holds with the exact keys held then:
//! its first line presses every key held at its base tick, and its first pointer line gives the
//! whole pointer. Later lines are written only when something changed.
//!
//! The key names of `input.jsonl`:
//!
//! - the logical buttons `up`, `down`, `left`, `right`, `action`, `cancel`, `run`, `sub`;
//! - `dik:0xNN`, the `DirectInput` key `NN` of command 123's keyboard device alone (a DOM name
//!   such as `Enter` would also press a logical button, which the recording keeps apart);
//! - `pad:N`, gamepad button `N` (1 to 16) of command 123's pad device.

use std::collections::VecDeque;
use std::fmt::Write as _;

use wolf_core::{InputSnapshot, MouseState};

/// How many ticks the ring keeps: about ten seconds at 60 ticks a second.
pub const INPUT_RING_CAPACITY: usize = 600;

/// How many gamepad buttons [`InputSnapshot::pad_buttons`] holds.
const PAD_BUTTONS: u8 = 16;

/// The input of the newest [`INPUT_RING_CAPACITY`] ticks, one [`InputSnapshot`] per tick,
/// exported as `input.jsonl` ([`Self::recent_input_jsonl`]) and `mouse.jsonl`
/// ([`Self::recent_mouse_jsonl`]). Keys are the logical buttons, `dik:0xNN` (a `DirectInput` key
/// alone) and `pad:N` (gamepad button 1 to 16).
#[derive(Debug, Default, Clone)]
pub struct InputRing {
    entries: VecDeque<(u64, InputSnapshot)>,
}

impl InputRing {
    /// An empty ring.
    pub fn new() -> Self {
        Self::default()
    }

    /// Forgets every tick.
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// How many ticks the ring holds.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the ring holds no tick.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The oldest tick the ring holds.
    pub fn first_tick(&self) -> Option<u64> {
        self.entries.front().map(|&(tick, _)| tick)
    }

    /// Records `input` as the input of `tick`. A tick recorded again replaces its input; a tick
    /// before the newest one (the game was put back) starts the ring over.
    pub fn record(&mut self, tick: u64, input: &InputSnapshot) {
        match self.entries.back_mut() {
            Some((last, held)) if *last == tick => {
                *held = *input;
                return;
            }
            Some(&mut (last, _)) if last > tick => self.entries.clear(),
            _ => {}
        }
        if self.entries.len() >= INPUT_RING_CAPACITY {
            self.entries.pop_front();
        }
        self.entries.push_back((tick, *input));
    }

    /// The ticks a script starting at `since_tick` covers, with the tick each is written as:
    /// relative to `since_tick` when given, else absolute.
    fn exported(&self, since_tick: Option<u64>) -> impl Iterator<Item = (u64, &InputSnapshot)> {
        let base = since_tick.unwrap_or(0);
        self.entries
            .iter()
            .filter(move |(tick, _)| *tick >= base)
            .map(move |(tick, input)| (tick - base, input))
    }

    /// The keys as `input.jsonl` lines (`{"tick": N, "down": [...], "up": [...]}`): one line for
    /// each tick whose keys changed, the first line pressing every key held then. With
    /// `since_tick` the ticks before it are left out and the others are numbered from it (tick
    /// 0 is `since_tick`); without it the ticks are the host's own.
    pub fn recent_input_jsonl(&self, since_tick: Option<u64>) -> String {
        key_lines(self.exported(since_tick))
    }

    /// The pointer as `mouse.jsonl` lines (`{"tick": N, "x": .., "y": .., "left": .., "right":
    /// .., "middle": .., "wheel": .., "dx": .., "dy": .., "inside": ..}`): the first tick, then
    /// each tick whose pointer changed (a turn of the wheel is a change). The ticks are numbered
    /// as [`Self::recent_input_jsonl`] numbers them.
    pub fn recent_mouse_jsonl(&self, since_tick: Option<u64>) -> String {
        mouse_lines(self.exported(since_tick))
    }
}

/// The `input.jsonl` lines of `ticks`, in order, one for each tick whose keys changed.
pub(super) fn key_lines<'a>(ticks: impl Iterator<Item = (u64, &'a InputSnapshot)>) -> String {
    let mut out = String::new();
    let mut previous = InputSnapshot::default();
    for (tick, input) in ticks {
        let (down, up) = key_changes(&previous, input);
        if !down.is_empty() || !up.is_empty() {
            let _ = writeln!(
                out,
                "{{\"tick\": {tick}, \"down\": [{}], \"up\": [{}]}}",
                quoted_list(&down),
                quoted_list(&up)
            );
        }
        previous = *input;
    }
    out
}

/// The `mouse.jsonl` lines of `ticks`: the first, then each whose pointer changed.
pub(super) fn mouse_lines<'a>(ticks: impl Iterator<Item = (u64, &'a InputSnapshot)>) -> String {
    let mut out = String::new();
    let mut previous: Option<MouseState> = None;
    for (tick, input) in ticks {
        let mouse = input.mouse;
        if previous != Some(mouse) || mouse.wheel != 0 {
            let _ = writeln!(
                out,
                "{{\"tick\": {tick}, \"x\": {}, \"y\": {}, \"left\": {}, \"right\": {}, \
                 \"middle\": {}, \"wheel\": {}, \"dx\": {}, \"dy\": {}, \"inside\": {}}}",
                mouse.x,
                mouse.y,
                mouse.left,
                mouse.right,
                mouse.middle,
                mouse.wheel,
                mouse.dx,
                mouse.dy,
                mouse.inside
            );
        }
        previous = Some(mouse);
    }
    out
}

/// The logical buttons of `input`, with their script names.
fn logical_buttons(input: &InputSnapshot) -> [(&'static str, bool); 8] {
    [
        ("up", input.up),
        ("down", input.down),
        ("left", input.left),
        ("right", input.right),
        ("action", input.action),
        ("cancel", input.cancel),
        ("run", input.run),
        ("sub", input.sub),
    ]
}

/// The names of the keys pressed and released from `before` to `after`.
fn key_changes(before: &InputSnapshot, after: &InputSnapshot) -> (Vec<String>, Vec<String>) {
    let mut down = Vec::new();
    let mut up = Vec::new();
    let mut note = |name: String, was: bool, is: bool| match (was, is) {
        (false, true) => down.push(name),
        (true, false) => up.push(name),
        _ => {}
    };
    for ((name, was), (_, is)) in logical_buttons(before)
        .into_iter()
        .zip(logical_buttons(after))
    {
        note(name.to_owned(), was, is);
    }
    for code in 0..=u8::MAX {
        note(
            format!("dik:0x{code:02X}"),
            before.keys.is_held(code),
            after.keys.is_held(code),
        );
    }
    for button in 0..PAD_BUTTONS {
        let bit = 1u16 << button;
        note(
            format!("pad:{}", button + 1),
            before.pad_buttons & bit != 0,
            after.pad_buttons & bit != 0,
        );
    }
    (down, up)
}

/// `names` as a JSON list's items (the names need no escaping).
fn quoted_list(names: &[String]) -> String {
    names
        .iter()
        .map(|name| format!("\"{name}\""))
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn held(f: impl FnOnce(&mut InputSnapshot)) -> InputSnapshot {
        let mut input = InputSnapshot::default();
        f(&mut input);
        input
    }

    #[test]
    fn only_changes_become_lines_and_the_first_line_is_the_baseline() {
        let mut ring = InputRing::new();
        let right = held(|input| {
            input.right = true;
            input.keys.set(0xCD, true);
        });
        ring.record(10, &right);
        ring.record(11, &right);
        let mut right_and_z = right;
        right_and_z.keys.set(0x2C, true);
        right_and_z.pad_buttons = 0b10;
        ring.record(12, &right_and_z);
        ring.record(13, &InputSnapshot::default());
        assert_eq!(
            ring.recent_input_jsonl(None),
            "{\"tick\": 10, \"down\": [\"right\", \"dik:0xCD\"], \"up\": []}\n\
             {\"tick\": 12, \"down\": [\"dik:0x2C\", \"pad:2\"], \"up\": []}\n\
             {\"tick\": 13, \"down\": [], \"up\": [\"right\", \"dik:0x2C\", \"dik:0xCD\", \"pad:2\"]}\n"
        );
        // From tick 12 on, numbered from it: the first line holds everything held at 12.
        assert_eq!(
            ring.recent_input_jsonl(Some(12)),
            "{\"tick\": 0, \"down\": [\"right\", \"dik:0x2C\", \"dik:0xCD\", \"pad:2\"], \"up\": []}\n\
             {\"tick\": 1, \"down\": [], \"up\": [\"right\", \"dik:0x2C\", \"dik:0xCD\", \"pad:2\"]}\n"
        );
    }

    #[test]
    fn the_pointer_is_written_whole_on_change_and_for_every_wheel_turn() {
        let mut ring = InputRing::new();
        let mut input = InputSnapshot::default();
        input.mouse.inside = true;
        input.mouse.x = 5;
        ring.record(0, &input);
        ring.record(1, &input);
        input.mouse.wheel = 1;
        ring.record(2, &input);
        ring.record(3, &input);
        input.mouse.wheel = 0;
        ring.record(4, &input);
        let text = ring.recent_mouse_jsonl(Some(1));
        let ticks: Vec<&str> = text
            .lines()
            .map(|line| line.split(',').next().unwrap_or(""))
            .collect();
        assert_eq!(
            ticks,
            [
                "{\"tick\": 0",
                "{\"tick\": 1",
                "{\"tick\": 2",
                "{\"tick\": 3"
            ]
        );
        assert!(text.lines().next().unwrap().contains("\"x\": 5"));
        assert!(text.lines().nth(1).unwrap().contains("\"wheel\": 1"));
        assert!(text.lines().nth(3).unwrap().contains("\"wheel\": 0"));
    }

    #[test]
    fn the_ring_keeps_the_newest_ticks_and_starts_over_when_time_goes_back() {
        let mut ring = InputRing::new();
        let tick_count = u64::try_from(INPUT_RING_CAPACITY).unwrap();
        for tick in 0..tick_count + 50 {
            ring.record(tick, &InputSnapshot::default());
        }
        assert_eq!(ring.len(), INPUT_RING_CAPACITY);
        assert_eq!(ring.first_tick(), Some(50));
        // The same tick again replaces its input.
        ring.record(tick_count + 49, &held(|input| input.action = true));
        assert_eq!(ring.len(), INPUT_RING_CAPACITY);
        assert!(ring.recent_input_jsonl(None).contains("\"action\""));
        // A restored state took the game back: the ring starts over.
        ring.record(7, &InputSnapshot::default());
        assert_eq!((ring.len(), ring.first_tick()), (1, Some(7)));
        ring.clear();
        assert!(ring.is_empty());
        assert_eq!(ring.recent_input_jsonl(None), "");
        assert_eq!(ring.recent_mouse_jsonl(None), "");
    }
}
