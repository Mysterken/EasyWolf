use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;

use pretty_assertions::assert_eq;

use super::*;

/// Moment files in memory, which can be told that the disk is full.
#[derive(Default)]
struct Files {
    held: RefCell<BTreeMap<String, Vec<u8>>>,
    full: Cell<bool>,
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

fn header() -> MomentHeader {
    MomentHeader {
        engine: "0.2.0".to_owned(),
        state_version: FORMAT_VERSION,
        created_ms: 5,
        play_ms: 7,
        game: GameFingerprint {
            base: 9,
            maps: vec![(1, 2)],
        },
    }
}

fn kinds(files: &Files, kind: MomentKind) -> Vec<u64> {
    list(files)
        .into_iter()
        .filter(|(_, _, of)| *of == kind)
        .map(|(_, at, _)| at)
        .collect()
}

#[test]
fn a_moment_reads_back_as_written() {
    let bytes = encode(&header(), b"png", b"state");
    let moment = parse(&bytes).unwrap();
    assert_eq!(moment.header, header());
    assert_eq!((moment.picture, moment.state), (&b"png"[..], &b"state"[..]));
}

#[test]
fn damaged_and_newer_files_say_which_they_are() {
    let bytes = encode(&header(), b"png", b"state");
    for cut in [0, 5, 9, 12, 30, bytes.len() - 5] {
        assert_eq!(
            parse(&bytes[..cut]),
            Err(MomentProblem::Unreadable),
            "{cut}"
        );
    }
    let mut newer = bytes.clone();
    newer[MAGIC.len()] = 2;
    assert_eq!(parse(&newer), Err(MomentProblem::OtherVersion));
    let newer_state = MomentHeader {
        state_version: FORMAT_VERSION + 1,
        ..header()
    };
    assert_eq!(
        parse(&encode(&newer_state, b"png", b"state")),
        Err(MomentProblem::OtherVersion)
    );
}

#[test]
fn the_eleventh_removes_the_oldest_and_automatic_ones_never_remove_the_players() {
    let files = Files::default();
    for at in 1..=11 {
        add(&files, at, MomentKind::Player, b"x").unwrap();
    }
    assert_eq!(
        kinds(&files, MomentKind::Player),
        (2..=11).rev().collect::<Vec<_>>()
    );
    for at in 20..25 {
        add(&files, at, MomentKind::Automatic, b"x").unwrap();
    }
    assert_eq!(kinds(&files, MomentKind::Automatic), [24, 23, 22]);
    assert_eq!(kinds(&files, MomentKind::Player).len(), MOMENTS_KEPT);
}

#[test]
fn a_full_disk_leaves_every_older_moment() {
    let files = Files::default();
    for at in 1..=10 {
        add(&files, at, MomentKind::Player, b"x").unwrap();
    }
    let before = files.names();
    files.full.set(true);
    assert!(add(&files, 11, MomentKind::Player, b"y").is_err());
    assert_eq!(files.names(), before);
}

#[test]
fn a_clock_set_back_writes_over_nothing() {
    let files = Files::default();
    add(&files, 100, MomentKind::Player, b"first").unwrap();
    let second = add(&files, 3, MomentKind::Player, b"second").unwrap();
    assert_eq!(list(&files)[0].0, second, "the newest made is listed first");
    assert_eq!(files.names().len(), 2);
}

#[test]
fn a_folder_keeps_moments_beside_the_saves_and_ignores_other_files() {
    let temporary = std::env::temp_dir().join(format!("ew-moments-{}", std::process::id()));
    let folder = MomentFolder::beside(&temporary.join("Save"));
    assert_eq!(folder.folder(), temporary.join("Save.easywolf-moments"));
    assert_eq!(list(&folder), []);
    let name = add(&folder, 1, MomentKind::Player, b"x").unwrap();
    folder.write("notes.txt", b"?").unwrap();
    assert_eq!(list(&folder), [(name.clone(), 1, MomentKind::Player)]);
    assert_eq!(folder.read(&name), Some(b"x".to_vec()));
    std::fs::remove_dir_all(temporary).unwrap();
}
