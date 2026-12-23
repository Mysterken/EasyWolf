//! The play-time and frame counters, system variables 28 to 31.

use crate::save::SYSTEM_PLAY_TIME;
use crate::variables::VariableStore;

/// System variable 28 "Elapsed Frames" (`Editor.Lang.SystemValue.txt`).
pub const SYSTEM_ELAPSED_FRAMES: u32 = 28;
/// System variable 30 "`RO` Playtime (ms)": the milliseconds inside the current second of play.
pub const SYSTEM_PLAY_TIME_MS: u32 = 30;
/// System variable 31 "`RO` Inner FPS (each second)".
pub const SYSTEM_INNER_FPS: u32 = 31;
/// The value at which variable 28 loops back to 0.
pub const ELAPSED_FRAMES_LOOP: i32 = 10_000_000;

/// A monotonic clock the host provides; the core crates never read one.
pub trait MonotonicClock {
    /// Milliseconds since any fixed point, never decreasing.
    fn now_ms(&self) -> u64;
}

/// Whether a new game (command 174) starts the counters over. NOT CONFIRMED in
/// `Game.exe`: the simplest behaviour is kept, the counters run on. This is
/// the one place to change it.
const NEW_GAME_RESETS: bool = false;

/// Milliseconds in the window variable 31 counts ticks over.
const FPS_WINDOW_MS: u64 = 1000;

/// The counters behind system variables 28 to 31.
///
/// The values live in the [`VariableStore`] like any system variable, so a
/// read, a save and a load see them without a special case. This keeps the
/// clock side: each tick it takes the store's variables 28 and 29 as they
/// are (an event write or a save load replaced them if they differ from what
/// it stored last), counts on from there, and stores the new values.
///
/// What is verified: the editor's names for the four
/// variables, and that variable 29 follows a wall-clock timer, not the frame
/// count. NOT CONFIRMED, simplest behaviour taken: counting on the title screen
/// and in menus (it counts whenever the engine ticks), a New Game
/// (`NEW_GAME_RESETS`). Variable 30 is the milliseconds inside the current second of play
/// (0 to 999), refreshed once per tick (the original reads the clock at each read);
/// games that predate it keep a stored value there ([`crate::compat::CompatProfile::stored_play_millis`]).
///
/// Deliberate deviation: the clock does not count while the app is paused or
/// in the background ([`Self::set_active`]); `Game.exe` is not known to stop.
#[derive(Debug, Clone)]
pub struct PlayTime {
    /// False while the app is paused or in the background.
    active: bool,
    /// The clock at the last tick or change of `active`.
    last_ms: Option<u64>,
    /// The play time in milliseconds, replaced when an event writes
    /// variable 29 or a load restores it.
    play_ms: u64,
    /// The time counted since the start, never replaced; times variable 31's
    /// window.
    counted_ms: u64,
    /// What the store holds for variables 28 and 29 as of the last tick.
    frames: i32,
    seconds: i32,
    /// Variable 31's reading, and the ticks and window start of the next.
    fps: i32,
    window_ticks: u32,
    window_start_ms: u64,
}

impl PlayTime {
    /// The play time in milliseconds.
    pub const fn play_ms(&self) -> u64 {
        self.play_ms
    }

    /// Creates a counter at zero, running.
    pub fn new() -> Self {
        Self {
            active: true,
            last_ms: None,
            play_ms: 0,
            counted_ms: 0,
            frames: 0,
            seconds: 0,
            fps: 0,
            window_ticks: 0,
            window_start_ms: 0,
        }
    }

    /// Starts the clock at `now_ms`: time before it is not counted.
    pub fn start(&mut self, now_ms: u64) {
        self.last_ms = Some(now_ms);
    }

    /// The app was paused or backgrounded (`false`) or came back (`true`),
    /// with the clock at `now_ms` if the host has one. The time up to a pause
    /// counts; the time paused does not.
    pub fn set_active(&mut self, active: bool, now_ms: Option<u64>) {
        if let Some(now) = now_ms {
            self.advance_clock(now);
        }
        self.active = active;
    }

    /// One engine tick with the clock at `now_ms` (`None` without a clock:
    /// then only variable 28 counts).
    pub fn tick(&mut self, now_ms: Option<u64>, vars: &mut VariableStore) {
        // Variable 28: one a tick, from whatever the store holds.
        let stored = vars.system_var(SYSTEM_ELAPSED_FRAMES);
        let base = if stored == self.frames {
            self.frames
        } else {
            stored
        };
        self.frames = match base.wrapping_add(1) {
            next if next >= ELAPSED_FRAMES_LOOP => 0,
            next => next,
        };
        vars.system.insert(SYSTEM_ELAPSED_FRAMES, self.frames);
        let Some(now) = now_ms else {
            return;
        };
        // Variable 29: an event write or a load replaced it.
        let stored = vars.system_var(SYSTEM_PLAY_TIME);
        if stored != self.seconds {
            self.play_ms = u64::from(stored.max(0).unsigned_abs()) * 1000;
        }
        if self.active {
            self.window_ticks = self.window_ticks.saturating_add(1);
        }
        self.advance_clock(now);
        // `window_start_ms` is a past value of `counted_ms`, which never decreases.
        let window = self.counted_ms.saturating_sub(self.window_start_ms);
        if window >= FPS_WINDOW_MS {
            let ticks = u64::from(self.window_ticks);
            #[allow(
                clippy::arithmetic_side_effects,
                reason = "`ticks` is a u32 widened to u64, so `ticks * 1000` stays under 2^44 and adding `window / 2` (at most 2^63) cannot reach 2^64"
            )]
            let rounded = (ticks * 1000 + window / 2) / window;
            self.fps = i32::try_from(rounded).unwrap_or(i32::MAX);
            self.window_ticks = 0;
            self.window_start_ms = self.counted_ms;
        }
        self.write_clock_variables(vars);
    }

    /// A new game cleared the variables: puts the counters back as
    /// `NEW_GAME_RESETS` says.
    pub fn new_game(&mut self, vars: &mut VariableStore) {
        if NEW_GAME_RESETS {
            *self = Self {
                last_ms: self.last_ms,
                active: self.active,
                ..Self::new()
            };
        }
        vars.system.insert(SYSTEM_ELAPSED_FRAMES, self.frames);
        self.write_clock_variables(vars);
    }

    /// Adds the time since the last reading to the counts while active.
    fn advance_clock(&mut self, now_ms: u64) {
        if let Some(last) = self.last_ms
            && self.active
        {
            let delta = now_ms.saturating_sub(last);
            self.play_ms = self.play_ms.saturating_add(delta);
            self.counted_ms = self.counted_ms.saturating_add(delta);
        }
        self.last_ms = Some(now_ms);
    }

    /// Stores variables 29, 30 and 31.
    fn write_clock_variables(&mut self, vars: &mut VariableStore) {
        self.seconds = i32::try_from(self.play_ms / 1000).unwrap_or(i32::MAX);
        vars.system.insert(SYSTEM_PLAY_TIME, self.seconds);
        // The milliseconds inside the current second of play (0 to 999), counted from the start
        // whatever an event wrote to variable 29. Games that predate the clock reading keep a
        // plain stored value there.
        if !vars.stored_play_millis {
            let millis = i32::try_from(self.counted_ms % 1000).unwrap_or(0);
            vars.system.insert(SYSTEM_PLAY_TIME_MS, millis);
        }
        vars.system.insert(SYSTEM_INNER_FPS, self.fps);
    }
}

impl Default for PlayTime {
    fn default() -> Self {
        Self::new()
    }
}

// The clock reading stays the host's: a reading of another run's clock would count the time
// between the two runs as play.
crate::savestate::codec::persist_in_place!(PlayTime {
    active,
    play_ms,
    counted_ms,
    frames,
    seconds,
    fps,
    window_ticks,
    window_start_ms
} keep { last_ms });

#[cfg(test)]
mod tests {
    use super::*;
    use crate::variables::EventScope;

    const MS_PER_TICK: u64 = 16;

    fn seconds(vars: &VariableStore) -> i32 {
        vars.system_var(SYSTEM_PLAY_TIME)
    }

    /// Runs `ticks` ticks `MS_PER_TICK` apart from `*now`, which it advances.
    fn run(play: &mut PlayTime, vars: &mut VariableStore, now: &mut u64, ticks: u32) {
        for _ in 0..ticks {
            *now += MS_PER_TICK;
            play.tick(Some(*now), vars);
        }
    }

    fn started() -> (PlayTime, VariableStore, u64) {
        let mut play = PlayTime::new();
        play.start(0);
        (play, VariableStore::new(), 0)
    }

    #[test]
    fn seconds_follow_the_clock_not_the_tick_count() {
        // 100 ticks of 16 ms are 1.6 s; 10 ticks of 1000 ms are 10 s.
        let (mut play, mut vars, mut now) = started();
        run(&mut play, &mut vars, &mut now, 100);
        assert_eq!(seconds(&vars), 1);
        let (mut play, mut vars, _) = started();
        for n in 1..=10 {
            play.tick(Some(n * 1000), &mut vars);
            assert_eq!(seconds(&vars), i32::try_from(n).unwrap());
        }
    }

    #[test]
    fn one_second_is_a_thousand_milliseconds() {
        let (mut play, mut vars, _) = started();
        play.tick(Some(999), &mut vars);
        assert_eq!(seconds(&vars), 0);
        assert_eq!(vars.system_var(SYSTEM_PLAY_TIME_MS), 999);
        play.tick(Some(1000), &mut vars);
        assert_eq!(seconds(&vars), 1);
        assert_eq!(vars.system_var(SYSTEM_PLAY_TIME_MS), 0);
        play.tick(Some(2750), &mut vars);
        assert_eq!(vars.system_var(SYSTEM_PLAY_TIME_MS), 750);
    }

    #[test]
    fn the_milliseconds_ignore_an_event_write_to_the_seconds() {
        let (mut play, mut vars, _) = started();
        play.tick(Some(2250), &mut vars);
        let scope = EventScope {
            map_id: 0,
            event_id: 0,
        };
        let raw = 9_000_000 + i32::try_from(SYSTEM_PLAY_TIME).unwrap();
        assert!(vars.set_int(scope, raw, 3600));
        play.tick(Some(2300), &mut vars);
        assert_eq!(vars.system_var(SYSTEM_PLAY_TIME_MS), 300);
    }

    #[test]
    fn an_early_game_keeps_a_stored_value_in_variable_30() {
        let (mut play, mut vars, _) = started();
        vars.stored_play_millis = true;
        vars.system.insert(SYSTEM_PLAY_TIME_MS, 42);
        play.tick(Some(2250), &mut vars);
        assert_eq!(vars.system_var(SYSTEM_PLAY_TIME_MS), 42);
        assert_eq!(seconds(&vars), 2);
    }

    #[test]
    fn frames_count_one_per_tick_and_loop_at_ten_million() {
        let (mut play, mut vars, mut now) = started();
        run(&mut play, &mut vars, &mut now, 3);
        assert_eq!(vars.system_var(SYSTEM_ELAPSED_FRAMES), 3);
        vars.system
            .insert(SYSTEM_ELAPSED_FRAMES, ELAPSED_FRAMES_LOOP - 2);
        run(&mut play, &mut vars, &mut now, 1);
        assert_eq!(
            vars.system_var(SYSTEM_ELAPSED_FRAMES),
            ELAPSED_FRAMES_LOOP - 1
        );
        run(&mut play, &mut vars, &mut now, 1);
        assert_eq!(vars.system_var(SYSTEM_ELAPSED_FRAMES), 0);
        run(&mut play, &mut vars, &mut now, 1);
        assert_eq!(vars.system_var(SYSTEM_ELAPSED_FRAMES), 1);
    }

    #[test]
    fn frames_count_without_a_clock() {
        let mut play = PlayTime::new();
        let mut vars = VariableStore::new();
        play.tick(None, &mut vars);
        play.tick(None, &mut vars);
        assert_eq!(vars.system_var(SYSTEM_ELAPSED_FRAMES), 2);
        assert_eq!(seconds(&vars), 0);
    }

    #[test]
    fn an_event_write_to_the_play_time_is_counted_on_from() {
        let (mut play, mut vars, mut now) = started();
        run(&mut play, &mut vars, &mut now, 100);
        assert_eq!(seconds(&vars), 1);
        let scope = EventScope {
            map_id: 0,
            event_id: 0,
        };
        let raw = 9_000_000 + i32::try_from(SYSTEM_PLAY_TIME).unwrap();
        assert!(vars.set_int(scope, raw, 3600));
        // Reads back at once; the counting goes on from it.
        assert_eq!(seconds(&vars), 3600);
        run(&mut play, &mut vars, &mut now, 1);
        assert_eq!(seconds(&vars), 3600);
        now += 2000;
        play.tick(Some(now), &mut vars);
        assert_eq!(seconds(&vars), 3602);
    }

    #[test]
    fn the_milliseconds_and_fps_are_read_only_to_events() {
        let mut vars = VariableStore::new();
        let scope = EventScope {
            map_id: 0,
            event_id: 0,
        };
        for n in [SYSTEM_PLAY_TIME_MS, SYSTEM_INNER_FPS] {
            let raw = 9_000_000 + i32::try_from(n).unwrap();
            assert!(!vars.set_int(scope, raw, 5), "variable {n}");
            assert_eq!(vars.system_var(n), 0);
        }
    }

    #[test]
    fn a_paused_app_does_not_count() {
        let (mut play, mut vars, _) = started();
        play.tick(Some(1000), &mut vars);
        assert_eq!(seconds(&vars), 1);
        // Paused at 1500 ms: the half second before counts, nothing after.
        play.set_active(false, Some(1500));
        let mut now = 61_500;
        play.tick(Some(now), &mut vars);
        assert_eq!(seconds(&vars), 1);
        play.set_active(true, Some(now));
        now += 400;
        play.tick(Some(now), &mut vars);
        assert_eq!(vars.system_var(SYSTEM_PLAY_TIME_MS), 900);
        now += 100;
        play.tick(Some(now), &mut vars);
        assert_eq!(seconds(&vars), 2);
    }

    #[test]
    fn a_load_that_sets_the_play_time_is_counted_on_from() {
        let (mut play, mut vars, mut now) = started();
        run(&mut play, &mut vars, &mut now, 200);
        // What a save load does: the store gets the saved seconds.
        vars.system.insert(SYSTEM_PLAY_TIME, 7321);
        run(&mut play, &mut vars, &mut now, 1);
        assert_eq!(seconds(&vars), 7321);
        now += 1000;
        play.tick(Some(now), &mut vars);
        assert_eq!(seconds(&vars), 7322);
    }

    #[test]
    fn fps_is_the_ticks_of_the_last_whole_second() {
        let (mut play, mut vars, _) = started();
        assert_eq!(vars.system_var(SYSTEM_INNER_FPS), 0);
        // 50 ticks a second: the reading appears when the second is full.
        for n in 1..=49u64 {
            play.tick(Some(n * 20), &mut vars);
        }
        assert_eq!(vars.system_var(SYSTEM_INNER_FPS), 0);
        play.tick(Some(1000), &mut vars);
        assert_eq!(vars.system_var(SYSTEM_INNER_FPS), 50);
        // A slower second: 25 ticks, and the reading follows only at its end.
        for n in 1..=24u64 {
            play.tick(Some(1000 + n * 40), &mut vars);
        }
        assert_eq!(vars.system_var(SYSTEM_INNER_FPS), 50);
        play.tick(Some(2000), &mut vars);
        assert_eq!(vars.system_var(SYSTEM_INNER_FPS), 25);
    }

    #[test]
    fn a_new_game_keeps_the_counters() {
        let (mut play, mut vars, mut now) = started();
        run(&mut play, &mut vars, &mut now, 100);
        let (frames, secs) = (vars.system_var(SYSTEM_ELAPSED_FRAMES), seconds(&vars));
        // The game restart clears every variable.
        vars.system.clear();
        play.new_game(&mut vars);
        assert_eq!(vars.system_var(SYSTEM_ELAPSED_FRAMES), frames);
        assert_eq!(seconds(&vars), secs);
        run(&mut play, &mut vars, &mut now, 1);
        assert_eq!(seconds(&vars), secs);
    }
}
