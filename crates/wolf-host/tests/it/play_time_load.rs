//! The play time (system variable 29) after a load on the official samples: a save the sample
//! writes itself holds the seconds played, the load brings them back, and the clock counts on
//! from them. The synthetic builds are in `play_time_v200`. Skipped without the samples
//! (`just setup-samples`).

use std::cell::Cell;
use std::rc::Rc;

use pretty_assertions::assert_eq;
use wolf_core::MemorySaves;
use wolf_core::play_time::MonotonicClock;
use wolf_core::save::SYSTEM_PLAY_TIME;
use wolf_host::{AssetLoader, EngineHost, open_dir_files};

use crate::support;

/// The seconds the first session plays before it saves.
const PLAYED: i32 = 754;

#[derive(Default)]
struct FakeClock(Cell<u64>);

impl FakeClock {
    fn set_seconds(&self, seconds: i32) {
        self.0
            .set(u64::try_from(seconds).expect("a time after the start") * 1000);
    }
}

impl MonotonicClock for FakeClock {
    fn now_ms(&self) -> u64 {
        self.0.get()
    }
}

fn seconds(host: &EngineHost) -> i32 {
    host.events.world.variables.system_var(SYSTEM_PLAY_TIME)
}

/// A host of the sample in `data` with the clock held still, sharing `saves`.
fn game(data: &std::path::Path, saves: Rc<MemorySaves>) -> (EngineHost, Rc<FakeClock>) {
    let mut host = EngineHost::new(AssetLoader::load_from(Some(open_dir_files(data))));
    let clock = Rc::new(FakeClock::default());
    host.set_clock(clock.clone());
    host.set_save_files(saves);
    (host, clock)
}

#[test]
fn a_load_keeps_the_saved_play_time_and_counts_on_from_it() {
    for sample in ["sample_ja", "sample_en"] {
        let Some(data) = crate::fixtures::path(&format!("{sample}/Data")) else {
            continue;
        };
        let saves = Rc::new(MemorySaves::new());
        let (mut first, clock) = game(&data, saves.clone());
        clock.set_seconds(PLAYED);
        first.step();
        assert_eq!(
            seconds(&first),
            PLAYED,
            "{sample}: the clock counts seconds"
        );
        support::save_to(&mut first, 1);
        support::assert_native_write(&first);

        let (mut second, clock) = game(&data, saves);
        second.step();
        assert_eq!(seconds(&second), 0, "{sample}: a new session starts at 0");
        support::load_from(&mut second, 1);
        assert_eq!(
            seconds(&second),
            PLAYED,
            "{sample}: the load zeroed or changed variable 29"
        );
        clock.set_seconds(3);
        second.step();
        assert_eq!(
            seconds(&second),
            PLAYED + 3,
            "{sample}: the clock did not count on"
        );
    }
}
