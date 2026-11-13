//! The selected slot of the UTF-8 3.x game's save menu pulses, and a held `down` moves the cursor on the
//! native schedule. Both are read off the replay of
//! `tools/golden_capture/scripts/v300_utf8_load_z.toml` up to its first `z` press, at the pixel
//! the native measurement used: (120, 100 + 96 k), the sum R + G + B, for slot k = 0..3.
//!
//! Native (`.targets/v300_utf8/goldens_load_z`, the three runs): an unselected band reads 238; the
//! selected one starts at 364..374 when the cursor lands, falls to 238 in 15 ticks, rises to 384 in
//! 15 ticks and goes on (a triangle of 30 ticks; the burst's own frame counter counts presents,
//! 1.5 ticks each, so its "10 + 10" is these 15 + 15). The second move of a held `down` came 16
//! ticks after the first (it was seen down for 17 ticks). Skipped without `.targets/`.

use std::path::PathBuf;
use std::rc::Rc;

use wolf_core::{InputSnapshot, MemorySaves, RecordingAudio, SaveFiles};
use wolf_host::{AssetLoader, EngineHost, open_dir_files};

/// An unselected slot band.
const REST: i32 = 238;
/// The highest value of a selected band that native reached (the engine's is 3 lower).
const PEAK: i32 = 384;
/// Ticks of one pulse: falling to rest, then rising back.
const PERIOD: i32 = 30;
/// The most a band may be off the native triangle, in the sum of three channels: the golden
/// scorer calls two pixels equal within 2 per channel (`CHANNEL_TOLERANCE`, Direct3D 9 rounds a
/// blend one or two levels off a software blend), which is 6 in a sum of three.
const TOLERANCE: i32 = 6;
/// Ticks the engine replays before the script's clock starts (`NATIVE_SYNC_LAG_TICKS` of
/// `golden_compare`).
const PRE_TICKS: u32 = 15;
/// The first tick the key is held, after the save menu is up and quiet.
const HOLD_AT: u32 = 1000;

struct Replay {
    host: EngineHost,
    tick: u32,
}

impl Replay {
    /// The UTF-8 3.x game replay at its first `z` press's menu: the seed save loaded, the title's
    /// "つづきから", the load, the transfer to map 151 and the press at the S save point.
    fn at_save_menu() -> Option<Self> {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.targets/v300_utf8");
        let data = root.join("Data");
        let seed = root.join("load_seed/Save");
        if !data.is_dir() || !seed.is_dir() {
            eprintln!(
                "skipped: {} or {} not found",
                data.display(),
                seed.display()
            );
            return None;
        }
        let files = open_dir_files(&data);
        let mut host = EngineHost::new(AssetLoader::load_from(Some(Rc::clone(&files))));
        host.set_audio(Box::new(RecordingAudio::new()));
        host.use_high_res_ui();
        host.use_game_step_unit();
        let saves = MemorySaves::new();
        for name in ["SaveData01.sav", "System.sav"] {
            saves.write(
                &format!("Save/{name}"),
                &std::fs::read(seed.join(name)).ok()?,
            );
        }
        host.set_save_files(Rc::new(saves));
        let mut replay = Self { host, tick: 0 };
        // The script's clock starts at the first picture, plus the native start-up lag.
        for _ in 0..600 {
            replay.host.render();
            if replay.lit() {
                break;
            }
            replay.host.step();
        }
        for _ in 0..PRE_TICKS {
            replay.host.step();
        }
        // The plan of the script (45 updates a second): the title's `z`, the load's `z`, the
        // map 151 room's `z` that opens the save menu.
        replay.hold_until(405, 5, |input| input.action = true);
        replay.hold_until(680, 4, |input| input.action = true);
        replay.hold_until(817, 5, |input| input.action = true);
        Some(replay)
    }

    /// True once the frame has a picture (the mean level `golden_compare` syncs on).
    fn lit(&self) -> bool {
        let frame = self.host.presentation();
        let (mut sum, mut count) = (0u64, 0u64);
        for y in (0..frame.height).step_by(8) {
            for x in (0..frame.width).step_by(8) {
                let c = frame.pixels[(y * frame.width + x) as usize];
                sum += u64::from(c.r) + u64::from(c.g) + u64::from(c.b);
                count += 1;
            }
        }
        sum as f64 / (3 * count.max(1)) as f64 > 0.5
    }

    /// Steps with no key down, drawing nothing, until script tick `until`.
    fn advance_to(&mut self, until: u32) {
        while self.tick < until {
            self.host.input = InputSnapshot::default();
            self.host.step();
            self.tick += 1;
        }
    }

    /// Steps with no key down until script tick `at`, then holds the key `set` presses for `ticks`.
    fn hold_until(&mut self, at: u32, ticks: u32, set: impl Fn(&mut InputSnapshot)) {
        self.advance_to(at);
        let mut input = InputSnapshot::default();
        set(&mut input);
        for _ in 0..ticks {
            self.host.input = input;
            self.host.step();
            self.tick += 1;
        }
        self.host.input = InputSnapshot::default();
    }

    /// Steps to script tick `until`, with `held` down, and returns the four slot bands' sums of
    /// every tick from the one after the current.
    fn run_until(&mut self, until: u32, held: Option<&InputSnapshot>) -> Vec<(u32, [i32; 4])> {
        let mut bands = Vec::new();
        while self.tick < until {
            self.host.input = held.copied().unwrap_or_default();
            self.host.step();
            self.tick += 1;
            self.host.render();
            bands.push((self.tick, self.bands()));
        }
        bands
    }

    fn bands(&self) -> [i32; 4] {
        let frame = self.host.presentation();
        [0, 1, 2, 3].map(|k| {
            let c = frame.pixels[((100 + 96 * k) * frame.width + 120) as usize];
            i32::from(c.r) + i32::from(c.g) + i32::from(c.b)
        })
    }
}

/// The native selected band `k` ticks after its landing: the first visible tick is the 14/15
/// point of a fall from the peak (374), and the plateau of the landing tick shows `k = 1` twice.
fn native_pulse(k: i32) -> i32 {
    let phase = k.rem_euclid(PERIOD);
    REST + (PEAK - REST) * (phase - PERIOD / 2).abs() / (PERIOD / 2)
}

/// Ticks of `bands` from the first whose slot `slot` is above `REST` by 60 or more.
fn landing(bands: &[(u32, [i32; 4])], slot: usize) -> Option<u32> {
    bands
        .iter()
        .find(|(_, sums)| sums[slot] > REST + 60)
        .map(|(tick, _)| *tick)
}

#[test]
fn the_selected_slot_pulses_as_a_triangle_of_thirty_ticks() {
    let Some(mut replay) = Replay::at_save_menu() else {
        return;
    };
    replay.advance_to(900);
    let bands = replay.run_until(HOLD_AT, None);
    let quiet: Vec<_> = bands.iter().collect();
    assert!(quiet.len() >= 60, "the menu is up from tick 900");
    // Slot 1 is under the cursor; the others stay at rest.
    for (tick, sums) in &quiet {
        assert_eq!(sums[1..], [REST; 3], "tick {tick}: unselected bands");
    }
    // Some phase of the native triangle fits every tick of slot 1 within the tolerance.
    let fits = (0..PERIOD).any(|shift| {
        quiet.iter().enumerate().all(|(i, (_, sums))| {
            let k = i32::try_from(i).unwrap() + shift;
            (sums[0] - native_pulse(k)).abs() <= TOLERANCE
        })
    });
    assert!(
        fits,
        "slot 1 follows no phase of the native 30-tick triangle: {:?}",
        quiet.iter().map(|(_, sums)| sums[0]).collect::<Vec<_>>()
    );
}

#[test]
fn a_cursor_move_restarts_the_pulse_at_its_top() {
    let Some(mut replay) = Replay::at_save_menu() else {
        return;
    };
    replay.advance_to(HOLD_AT);
    let down = InputSnapshot {
        down: true,
        ..InputSnapshot::default()
    };
    // A tap: one move; the pulse of slot 2 starts where it lands.
    let mut bands = replay.run_until(HOLD_AT + 5, Some(&down));
    bands.extend(replay.run_until(HOLD_AT + 60, None));
    let landed = landing(&bands, 1).expect("the cursor lands on slot 2");
    for (tick, sums) in bands.iter().filter(|(tick, _)| *tick >= landed) {
        let k = i32::try_from(tick - landed).unwrap().max(1);
        assert!(
            (sums[1] - native_pulse(k)).abs() <= TOLERANCE,
            "tick {tick} ({} after the landing): {} against {}",
            tick - landed,
            sums[1],
            native_pulse(k)
        );
    }
}

/// The repeat of a held `down` on the confirmed schedule: the
/// counter is 0 on the press frame, so the cursor moves again `first` ticks after the press frame
/// (the `first + 1`-th held tick), then every `next`. The seed save's state stream holds system
/// variables 15 and 16 at 14 and 8, which the load restores; a game that
/// leaves them alone reads the constructor's 16 and 5.
#[test]
fn down_seen_fourteen_ticks_moves_once_fifteen_twice_fourteen_apart_then_every_eight() {
    // The ticks the cursor lands on slots 2, 3 and 4, for a key the game sees down `ticks` ticks.
    let landings = |ticks: u32| {
        let mut replay = Replay::at_save_menu()?;
        replay.advance_to(HOLD_AT);
        let down = InputSnapshot {
            down: true,
            ..InputSnapshot::default()
        };
        let mut bands = replay.run_until(HOLD_AT + ticks, Some(&down));
        bands.extend(replay.run_until(HOLD_AT + 80, None));
        Some([1, 2, 3].map(|slot| landing(&bands, slot)))
    };
    let Some([first, none, _]) = landings(14) else {
        return;
    };
    assert!(first.is_some(), "the press moves the cursor to slot 2");
    assert_eq!(none, None, "a key seen for 14 ticks repeats nothing");
    let [first, second, none] = landings(15).unwrap();
    let (first, second) = (first.expect("slot 2"), second.expect("slot 3"));
    assert_eq!(second - first, 14, "ticks between the first two moves");
    assert_eq!(none, None, "the next repeat is 8 ticks on");
    let [_, second, third] = landings(23).unwrap();
    assert_eq!(
        third.expect("slot 4") - second.expect("slot 3"),
        8,
        "ticks between the repeats"
    );
}
