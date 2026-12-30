#![no_main]

use libfuzzer_sys::fuzz_target;
use wolf_core::event::EventRunner;
use wolf_core::player::Player;
use wolf_core::savestate::StateFile;

fuzz_target!(|data: &[u8]| {
    // The header, the section table and the core's sections, against a game with nothing in it.
    if let Ok(state) = StateFile::parse(data) {
        let mut runner = EventRunner::default();
        let mut player = Player::new(0, 0);
        let _ = state.restore_core(&mut runner, &mut player, &[], &mut |_| None);
    }
});
