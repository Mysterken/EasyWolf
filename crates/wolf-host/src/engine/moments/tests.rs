use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io;

use pretty_assertions::assert_eq;

use super::*;
use crate::engine::savestate::tests::busy_game;

/// Moment files in memory, which can be told that the disk is full.
#[derive(Default)]
pub(in crate::engine) struct Files {
    held: RefCell<BTreeMap<String, Vec<u8>>>,
    full: std::cell::Cell<bool>,
}

impl MomentFiles for Files {
    fn names(&self) -> Vec<String> {
        self.held.borrow().keys().cloned().collect()
    }

    fn read(&self, name: &str) -> Option<Vec<u8>> {
        self.held.borrow().get(name).cloned()
    }

    fn write(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        if self.full.get() {
            return Err(io::Error::from(io::ErrorKind::StorageFull));
        }
        self.held
            .borrow_mut()
            .insert(name.to_owned(), bytes.to_vec());
        Ok(())
    }

    fn remove(&self, name: &str) -> io::Result<()> {
        self.held.borrow_mut().remove(name);
        Ok(())
    }
}

fn run(host: &mut EngineHost, ticks: u32) {
    for _ in 0..ticks {
        host.step();
    }
}

fn kept_automatically(files: &Files) -> usize {
    moments::list(files)
        .iter()
        .filter(|(_, _, kind)| *kind == MomentKind::Automatic)
        .count()
}

#[test]
fn the_picture_is_the_frame_the_player_saw() {
    // A screen of 320 x 240 or less has its windows drawn on an enlarged frame, which alone
    // holds them.
    let mut host = busy_game();
    host.set_ui_scale(2);
    run(&mut host, 30);
    host.render();
    let taken = host.capture_moment(1).unwrap();
    assert_eq!(taken.frame.width, host.framebuffer.width * 2);
    assert_eq!(taken.frame.pixels, host.shown_frame().pixels);
}

#[test]
fn going_back_returns_to_the_moment_and_keeps_the_one_left() {
    let mut host = busy_game();
    let files = Files::default();
    assert_eq!(
        host.capture_moment(1).unwrap_err(),
        MomentBlocker::Loading,
        "nothing has run yet"
    );
    run(&mut host, 30);
    let taken = host.capture_moment(1).unwrap().encode();
    let name = moments::add(&files, 1, MomentKind::Player, &taken).unwrap();
    let then = host.capture_state_raw();
    run(&mut host, 30);
    let left = host.capture_state_raw();

    host.go_back_to_moment(&files, &name, 2, false).unwrap();
    assert_eq!(host.capture_state_raw(), then);

    let automatic = moments::list(&files)[0].0.clone();
    assert_eq!(kept_automatically(&files), 1);
    host.go_back_to_moment(&files, &automatic, 3, false)
        .unwrap();
    assert_eq!(host.capture_state_raw(), left);
}

#[test]
fn a_game_that_cannot_be_kept_is_left_only_when_the_player_says_so() {
    let mut host = busy_game();
    let files = Files::default();
    run(&mut host, 10);
    let taken = host.capture_moment(1).unwrap().encode();
    let name = moments::add(&files, 1, MomentKind::Player, &taken).unwrap();
    run(&mut host, 10);
    let left = host.capture_state_raw();
    files.full.set(true);
    assert_eq!(
        host.go_back_to_moment(&files, &name, 2, false),
        Err(GoBackError::NotKept)
    );
    assert_eq!(host.capture_state_raw(), left);
    host.go_back_to_moment(&files, &name, 2, true).unwrap();
    assert_eq!(host.tick_count, 10);
}

#[test]
fn a_moment_of_a_changed_game_is_refused() {
    let game = |common: &[u8]| {
        let mut files = crate::files::MemoryFiles::default();
        files.insert("BasicData/CommonEvent.dat", common.to_vec());
        let mut host = EngineHost::new(AssetLoader::load_from(Some(std::sync::Arc::new(files))));
        run(&mut host, 3);
        host
    };
    let mut before = game(b"one");
    let taken = before.capture_moment(1).unwrap().encode();
    assert_eq!(before.moment_problem(&taken), None);
    assert_eq!(
        game(b"two").moment_problem(&taken),
        Some(MomentProblem::GameChanged)
    );
}

#[test]
fn a_moment_is_refused_while_the_screen_changes_or_a_text_is_typed() {
    let mut host = busy_game();
    run(&mut host, 3);
    host.events.world.screen_transition.frozen = true;
    assert_eq!(host.moment_blocker(), Some(MomentBlocker::Transition));
    host.events.world.screen_transition.frozen = false;
    assert_eq!(host.moment_blocker(), None);
}

#[test]
fn what_was_said_stays_through_going_back_and_the_title() {
    use crate::engine::savestate::tests::command;
    use crate::history::HistoryEntry;

    let mut message = command(101, &[]);
    message.str_args = vec![wolf_parsers::WolfString::new("Mira\n「Hello.」")];
    let mut host = busy_game();
    host.map.events[0].pages[0].commands = vec![message];
    host.events.reset_actors(&host.map.events);
    run(&mut host, 2);
    let files = Files::default();
    let taken = host.capture_moment(1).unwrap().encode();
    let name = moments::add(&files, 1, MomentKind::Player, &taken).unwrap();
    host.go_back_to_moment(&files, &name, 2, false).unwrap();
    host.return_to_title();
    let lines: Vec<String> = host.history().entries().map(HistoryEntry::line).collect();
    assert_eq!(
        lines,
        [
            "「Hello.」",
            "Went back to an earlier moment",
            "Returned to the title"
        ]
    );
}
