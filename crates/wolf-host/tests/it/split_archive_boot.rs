//! A game whose data is split into several containers inside its `Data` folder boots to its title
//! screen: each container mounts as the folder of its name (`MapData.pack` is `MapData/...`,
//! `Data.pack` the root), a loose file shadows the same file inside one, and a container that
//! cannot be read is skipped without stopping the boot. The start map checks switch off two
//! function keys (command 126, device mode) and move the hero to the title map, which only a
//! container holds. The containers are a test format (`*.pack`, below) read through the
//! registry's provider interface, as the editor's own archives are.
//!
//! The same boot on the real split-archive games runs in the private corpus tests.

use std::sync::Arc;

use pretty_assertions::assert_eq;
use wolf_core::interpreter::{OPCODE_KEY_PERMISSIONS, OPCODE_TRANSFER, TRANSFER_TARGET_HERO};
use wolf_host::{
    AssetLoader, ContainerError, ContainerProvider, ContainerRegistry, EngineHost, GameFiles,
    MemoryFiles, open_memory_files_with,
};

use crate::support::map_file::map_file;
use crate::support::{self, autorun_event, command};

/// The map of the title screen, which only a container holds.
const TITLE_MAP: u32 = 2;
/// The same, as command 130 names it.
const TITLE_MAP_ARG: i32 = 2;
/// The title map's size in tiles, which the synthetic start map does not have.
const TITLE_SIZE: (u32, u32) = (7, 5);
/// More than a boot takes.
const BOOT_TICKS: u32 = 1200;
/// Command 126's device mode, "disable" bit, and the key codes of F7 and F9 (`DirectInput` 65 and 67,
/// plus the 100 the command adds).
const DEVICE_MODE_DISABLE: i32 = 0x1000_0100;
const F7: i32 = 165;
const F9: i32 = 167;
/// The version each container's `Version.txt` holds.
const VERSION: &[u8] = b"330";

/// A container format of the test: `[name length: u16][name][data length: u32][data]` per file.
struct Pack;

impl Pack {
    fn bytes(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        for (name, data) in files {
            out.extend(
                u16::try_from(name.len())
                    .expect("a short name")
                    .to_le_bytes(),
            );
            out.extend(name.as_bytes());
            out.extend(
                u32::try_from(data.len())
                    .expect("a short file")
                    .to_le_bytes(),
            );
            out.extend(*data);
        }
        out
    }
}

/// The `n` bytes at the front of `bytes`, which move past them.
fn take<'a>(bytes: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
    let (head, rest) = bytes.split_at_checked(n)?;
    *bytes = rest;
    Some(head)
}

impl ContainerProvider for Pack {
    fn id(&self) -> &'static str {
        "pack"
    }

    fn claims(&self, name: &str, _head: &[u8]) -> bool {
        name.to_ascii_lowercase().ends_with(".pack")
    }

    fn mount(&self, name: &str, bytes: Vec<u8>) -> Result<Arc<dyn GameFiles>, ContainerError> {
        let unreadable = || ContainerError::Unreadable(format!("{name}: not a pack"));
        // `Data.pack` is the `Data` folder itself; any other mounts as the folder of its name.
        let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
        let prefix = if stem.eq_ignore_ascii_case("Data") {
            String::new()
        } else {
            format!("{stem}/")
        };
        let mut rest = bytes.as_slice();
        let mut files = MemoryFiles::new();
        while !rest.is_empty() {
            let name_len = take(&mut rest, 2).ok_or_else(unreadable)?;
            let name_len = usize::from(u16::from_le_bytes([name_len[0], name_len[1]]));
            let file = take(&mut rest, name_len).ok_or_else(unreadable)?;
            let file = String::from_utf8(file.to_vec()).map_err(|_| unreadable())?;
            let len = take(&mut rest, 4).ok_or_else(unreadable)?;
            let len = u32::from_le_bytes([len[0], len[1], len[2], len[3]]);
            let data = take(&mut rest, usize::try_from(len).map_err(|_| unreadable())?)
                .ok_or_else(unreadable)?;
            files.insert(&format!("{prefix}{file}"), data.to_vec());
        }
        Ok(Arc::new(files))
    }
}

/// The folder of the split game: four containers, each holding a `Version.txt`, and the title map
/// in `MapData.pack`, less the containers named in `without`. `extra` is added loose.
fn data_folder(without: &[&str], extra: &[(&str, Vec<u8>)]) -> MemoryFiles {
    let title = map_file(TITLE_SIZE.0, TITLE_SIZE.1, &[]);
    let containers = [
        ("Data.pack", Pack::bytes(&[("Version.txt", VERSION)])),
        ("BasicData.pack", Pack::bytes(&[("Version.txt", VERSION)])),
        (
            "MapData.pack",
            Pack::bytes(&[("Version.txt", VERSION), ("Map002.mps", &title)]),
        ),
        ("CharaChip.pack", Pack::bytes(&[("Version.txt", VERSION)])),
    ];
    let mut files = MemoryFiles::new();
    for (name, bytes) in containers {
        if !without.contains(&name) {
            files.insert(name, bytes);
        }
    }
    for (path, bytes) in extra {
        files.insert(path, bytes.clone());
    }
    files
}

/// The game on its start map, whose autorun event switches off F7 and F9 and goes to the title.
fn boot(files: MemoryFiles) -> EngineHost {
    let registry = ContainerRegistry::builtin().with(Box::new(Pack));
    let mut game = AssetLoader::load_from(None);
    game.files = Some(open_memory_files_with(files, &registry));
    game.map_id = Some(support::START_MAP);
    let mut host = EngineHost::new(game);
    host.events.map_id = support::START_MAP;
    support::place_events(
        &mut host,
        vec![autorun_event(
            1,
            (3, 3),
            vec![
                command(OPCODE_KEY_PERMISSIONS, &[DEVICE_MODE_DISABLE, F7]),
                command(OPCODE_KEY_PERMISSIONS, &[DEVICE_MODE_DISABLE, F9]),
                command(
                    OPCODE_TRANSFER,
                    &[TRANSFER_TARGET_HERO, 3, 2, TITLE_MAP_ARG, 0],
                ),
            ],
        )],
    );
    host
}

fn read(host: &EngineHost, path: &str) -> Option<Vec<u8>> {
    host.files.as_ref().and_then(|files| files.read(path))
}

/// Steps until the title map is shown.
fn boot_to_the_title(host: &mut EngineHost) {
    let mut reached = false;
    for _ in 0..BOOT_TICKS {
        host.step();
        if host.events.map_id == TITLE_MAP {
            reached = true;
            break;
        }
    }
    let skipped: Vec<String> = host
        .skipped()
        .iter()
        .map(|command| host.describe(command))
        .collect();
    assert!(
        reached,
        "the title screen was not reached; skipped {skipped:?}"
    );
    assert_eq!(skipped, Vec::<String>::new(), "unsupported commands");
    assert_eq!(host.faults().len(), 0, "faults: {:?}", host.faults());
}

#[test]
fn each_container_mounts_as_the_folder_of_its_name() {
    let host = boot(data_folder(&[], &[]));
    for path in [
        "Version.txt",
        "BasicData/Version.txt",
        "MapData/Version.txt",
        "CharaChip/Version.txt",
    ] {
        assert_eq!(read(&host, path).as_deref(), Some(VERSION), "{path}");
    }
    assert!(read(&host, "MapData/Map002.mps").is_some(), "the title map");
    assert_eq!(read(&host, "Sound/Version.txt"), None, "no such container");
}

#[test]
fn the_start_map_checks_pass_and_the_game_reaches_its_title_screen() {
    let mut host = boot(data_folder(&[], &[]));
    assert_eq!(host.events.map_id, support::START_MAP, "the start map");
    boot_to_the_title(&mut host);
    // The title map came out of the container.
    assert_eq!(
        (host.map.width, host.map.height),
        TITLE_SIZE,
        "the map is the container's"
    );
    // Command 126 switched off F7 and F9 (DirectInput 65 and 67), and no other key.
    let keys = host.events.world.key_permissions.key_input;
    assert!(!keys.dik[65] && !keys.dik[67], "F7 and F9 are off");
    assert!(keys.dik[66], "F8 is still on");
}

#[test]
fn the_title_map_is_only_there_while_its_container_is() {
    let with = boot(data_folder(&[], &[]));
    let without = boot(data_folder(&["MapData.pack"], &[]));
    let title = |host: &EngineHost| {
        let files = host.files.as_deref().expect("the game's files");
        AssetLoader::load_map_by_id(files, TITLE_MAP).map(|map| (map.width, map.height))
    };
    assert_eq!(title(&with), Some(TITLE_SIZE));
    assert_eq!(title(&without), None, "no container, no map");
    // The other containers are still read.
    assert_eq!(
        read(&without, "BasicData/Version.txt").as_deref(),
        Some(VERSION)
    );
    assert_eq!(read(&without, "MapData/Version.txt"), None);
}

#[test]
fn a_loose_file_shadows_the_same_file_inside_a_container() {
    let mut host = boot(data_folder(
        &[],
        &[("MapData/Version.txt", b"331".to_vec())],
    ));
    assert_eq!(
        read(&host, "MapData/Version.txt").as_deref(),
        Some(&b"331"[..])
    );
    assert_eq!(
        read(&host, "BasicData/Version.txt").as_deref(),
        Some(VERSION)
    );
    // The container's map is still the title.
    boot_to_the_title(&mut host);
}

#[test]
fn a_container_that_cannot_be_read_is_skipped_and_the_boot_goes_on() {
    let mut host = boot(data_folder(
        &[],
        &[
            ("Broken.pack", b"not a pack".to_vec()),
            ("Extra.wolf", b"not an archive".to_vec()),
        ],
    ));
    boot_to_the_title(&mut host);
    assert_eq!(
        read(&host, "BasicData/Version.txt").as_deref(),
        Some(VERSION)
    );
}
