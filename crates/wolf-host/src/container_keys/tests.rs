//! The extension interface of the container registry: provider priority, seeds that cross
//! threads, and key resolvers shown the container's context. Synthetic containers only (the
//! `.stub` format and a `.wolf` framed with a made-up passphrase); the "executables" are a few
//! bytes standing in for a file of that name.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use pretty_assertions::assert_eq;

use super::*;
use crate::archive_fixtures::v3_archive;
use crate::containers::{ContainerError, ContainerProvider, ContainerRegistry, RegistrySeed};
use crate::files::{GameFiles, MemoryFiles, open_memory_files_with};
use crate::stub_container;

/// A provider that claims every `.wolf` name under the built-in provider's own id, and mounts
/// any bytes as a folder holding `claimed.txt`.
struct Override;

impl ContainerProvider for Override {
    fn id(&self) -> &'static str {
        "wolf"
    }

    fn claims(&self, name: &str, _head: &[u8]) -> bool {
        name.to_ascii_lowercase().ends_with(".wolf")
    }

    fn mount(&self, _name: &str, bytes: Vec<u8>) -> Result<Arc<dyn GameFiles>, ContainerError> {
        let mut files = MemoryFiles::new();
        files.insert("claimed.txt", bytes);
        Ok(Arc::new(files))
    }
}

/// Every byte of `src`.
fn whole(src: &dyn ByteSource) -> Vec<u8> {
    let mut bytes = vec![0; usize::try_from(src.len()).unwrap()];
    src.read_at(0, &mut bytes).unwrap();
    bytes
}

/// What a resolver was shown: the container's name, location and origin, and the executable.
type Seen = Arc<std::sync::Mutex<Vec<(String, String, ContainerOrigin, &'static str)>>>;

/// A resolver that gives the bytes of the game's executable as the passphrase, and notes what
/// it was shown.
fn executable_as_passphrase(seen: Seen) -> impl ContainerKeyResolver {
    move |context: &ContainerContext, _refusal: Refusal| {
        let (exe, src) = context.game_executable()?;
        seen.lock().unwrap().push((
            context.name().to_owned(),
            context.location().to_owned(),
            context.origin(),
            exe,
        ));
        Some(ContainerKeys::passphrase(whole(&*src)))
    }
}

/// A fresh, empty folder for one test.
fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "easywolf-container-keys-{tag}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write(path: &Path, bytes: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

#[test]
fn a_prepended_provider_reads_what_it_claims_before_the_builtin_ones() {
    let first = ContainerRegistry::builtin().prepend(Box::new(Override));
    assert_eq!(first.ids()[0], "wolf");
    let files = first
        .mount("Data.wolf", b"not an archive".to_vec())
        .unwrap();
    assert_eq!(files.read("claimed.txt"), Some(b"not an archive".to_vec()));

    // Added after them, the built-in reader claims the archive first and cannot read it.
    let last = ContainerRegistry::builtin().with(Box::new(Override));
    assert_eq!(last.ids().last(), Some(&"wolf"));
    assert!(matches!(
        last.mount("Data.wolf", b"not an archive".to_vec()),
        Err(ContainerError::Unreadable(_))
    ));
}

/// The tables of a `Data` folder's archives are read by the built-in reader alone; a provider
/// put before it keeps the archives it claims, even under the same id.
#[test]
fn a_prepended_provider_keeps_the_archives_of_a_folder_on_disk() {
    let root = scratch("prepend-disk");
    let data = root.join("Data");
    write(&data.join("SE.wolf"), b"not an archive");
    let registry = ContainerRegistry::builtin().prepend(Box::new(Override));
    let files = crate::files::open_dir_files_with(&data, &registry);
    assert_eq!(files.read("claimed.txt"), Some(b"not an archive".to_vec()));
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn a_registry_and_its_seed_cross_threads_with_their_providers_and_resolvers() {
    fn shared<T: Send + Sync>() {}
    shared::<ContainerRegistry>();
    shared::<RegistrySeed>();
    shared::<ContainerContext>();

    let locked = stub_container::locked_container(&[("Step.ogg", b"OggS")], b"synthetic");
    let registry = stub_container::registry()
        .with_key_resolver(|_: &ContainerContext, _: Refusal| {
            Some(ContainerKeys::passphrase(b"synthetic".to_vec()))
        })
        .with_game_passphrase(b"held".to_vec());
    let seed = registry.seed();
    let (ids, step, has_passphrase) = std::thread::spawn(move || {
        let registry = seed.registry();
        let files = registry.mount("Data.stub", locked).unwrap();
        (
            registry.ids(),
            files.read("Step.ogg"),
            registry.has_game_passphrase(),
        )
    })
    .join()
    .unwrap();
    assert_eq!(ids, registry.ids());
    assert_eq!(ids.last(), Some(&"stub"));
    assert_eq!(step, Some(b"OggS".to_vec()));
    assert!(has_passphrase);
}

#[test]
fn a_resolver_is_asked_only_for_a_container_refused_for_want_of_a_key() {
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&calls);
    let registry =
        stub_container::registry().with_key_resolver(move |context: &ContainerContext, refusal| {
            counted.fetch_add(1, Ordering::SeqCst);
            assert_eq!(context.name(), "Data.stub");
            assert_eq!(context.location(), "Data.stub");
            assert_eq!(context.origin(), ContainerOrigin::Detached);
            assert!(context.game_executable().is_none());
            assert_eq!(refusal, Refusal::NeedsKey);
            Some(ContainerKeys::passphrase(b"synthetic".to_vec()))
        });

    let plain = stub_container::container(&[("Step.ogg", b"OggS")]);
    assert!(registry.mount("Data.stub", plain).is_ok());
    assert!(matches!(
        registry.mount("Data.stub", b"not a stub".to_vec()),
        Err(ContainerError::Unreadable(_))
    ));
    assert_eq!(calls.load(Ordering::SeqCst), 0);

    let locked = stub_container::locked_container(&[("Step.ogg", b"OggS")], b"synthetic");
    let files = registry.mount("Data.stub", locked.clone()).unwrap();
    assert_eq!(files.read("Step.ogg"), Some(b"OggS".to_vec()));
    let ranged = registry
        .mount_source("Data.stub", Arc::new(locked))
        .unwrap();
    assert_eq!(ranged.read("Step.ogg"), Some(b"OggS".to_vec()));
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

#[test]
fn resolvers_are_tried_in_order_and_the_first_refusal_stands_when_none_helps() {
    let locked = stub_container::locked_container(&[("Step.ogg", b"OggS")], b"synthetic");
    let silent = |_: &ContainerContext, _: Refusal| None;
    let wrong = |_: &ContainerContext, _: Refusal| Some(ContainerKeys::passphrase(b"other"));
    let right = |_: &ContainerContext, _: Refusal| Some(ContainerKeys::passphrase(b"synthetic"));

    let unhelped = stub_container::registry()
        .with_key_resolver(silent)
        .with_key_resolver(wrong);
    assert_eq!(
        unhelped.mount("Data.stub", locked.clone()).unwrap_err(),
        ContainerError::Refused(Refusal::NeedsKey)
    );

    let helped = stub_container::registry()
        .with_key_resolver(silent)
        .with_key_resolver(wrong)
        .with_key_resolver(right);
    let files = helped.mount("Data.stub", locked.clone()).unwrap();
    assert_eq!(files.read("Step.ogg"), Some(b"OggS".to_vec()));

    // A passphrase the player gave stays when a resolver gives none.
    let kept = stub_container::registry()
        .with_game_passphrase(b"synthetic".to_vec())
        .with_key_resolver(|_: &ContainerContext, _: Refusal| Some(ContainerKeys::default()));
    assert!(kept.mount("Data.stub", locked).is_ok());
}

#[test]
fn a_resolver_unlocks_an_editor_archive_with_the_passphrase_it_finds() {
    let archive = v3_archive(b"synthetic", &[("Step.ogg", b"OggS")]);
    let refused = ContainerRegistry::builtin()
        .mount("SE.wolf", archive.clone())
        .unwrap_err();
    let ContainerError::Refused(refusal) = refused else {
        panic!("a locked archive is refused, not {refused:?}");
    };
    assert!(is_key_refusal(refusal), "{refusal:?}");

    let registry =
        ContainerRegistry::builtin().with_key_resolver(|_: &ContainerContext, _: Refusal| {
            Some(ContainerKeys::passphrase(b"synthetic"))
        });
    let files = registry.mount("SE.wolf", archive).unwrap();
    assert_eq!(files.read("SE/Step.ogg"), Some(b"OggS".to_vec()));
}

#[test]
fn files_in_memory_show_the_resolver_the_game_executable() {
    let seen = Arc::default();
    let registry =
        stub_container::registry().with_key_resolver(executable_as_passphrase(Arc::clone(&seen)));
    let mut memory = MemoryFiles::new();
    memory.insert("BasicData/Game.dat", b"loose".to_vec());
    memory.insert(
        "SE.stub",
        stub_container::locked_container(&[("Step.ogg", b"OggS")], b"MZ synthetic"),
    );
    memory.insert_executable("GAMEPRO.EXE", b"MZ pro".to_vec());
    memory.insert_executable("Game.exe", b"MZ synthetic".to_vec());

    let files = open_memory_files_with(memory, &registry);
    assert_eq!(files.read("SE/Step.ogg"), Some(b"OggS".to_vec()));
    assert_eq!(
        whole(&*files.open_executable("gamepro.exe").unwrap()),
        b"MZ pro"
    );
    assert_eq!(
        *seen.lock().unwrap(),
        [(
            "SE.stub".to_owned(),
            "SE.stub".to_owned(),
            ContainerOrigin::Files,
            "Game.exe"
        )]
    );
}

#[test]
fn a_folder_on_disk_shows_the_resolver_the_executable_beside_its_data() {
    let root = scratch("disk");
    let data = root.join("Data");
    write(&root.join("GamePro.exe"), b"MZ synthetic");
    write(&data.join("BasicData").join("Game.dat"), b"loose");
    write(
        &data.join("SE.wolf"),
        &v3_archive(b"MZ synthetic", &[("Step.ogg", b"OggS")]),
    );
    write(
        &data.join("Sound.stub"),
        &stub_container::locked_container(&[("Jump.ogg", b"jump")], b"MZ synthetic"),
    );
    let seen = Arc::default();
    let registry =
        stub_container::registry().with_key_resolver(executable_as_passphrase(Arc::clone(&seen)));

    let files = crate::files::open_dir_files_with(&data, &registry);
    assert_eq!(files.refusal(), None);
    assert_eq!(files.read("SE/Step.ogg"), Some(b"OggS".to_vec()));
    assert_eq!(files.read("Sound/Jump.ogg"), Some(b"jump".to_vec()));
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 2);
    for (name, _, origin, exe) in seen.iter() {
        assert!(Path::new(name).starts_with(&data), "{name}");
        assert_eq!(*origin, ContainerOrigin::Folder);
        assert_eq!(*exe, "GamePro.exe");
    }
    let _ = std::fs::remove_dir_all(root);
}

/// A `Data.wolf` given alone mounts as `Data.wolf`; the resolver also sees where it was read.
#[test]
fn an_archive_given_alone_shows_the_resolver_where_it_was_found() {
    let root = scratch("alone");
    let archive = root.join("Data").join("Data.wolf");
    write(&root.join("Game.exe"), b"MZ synthetic");
    write(
        &archive,
        &v3_archive(b"MZ synthetic", &[("BasicData/Game.dat", b"packed")]),
    );
    let seen = Arc::default();
    let registry =
        ContainerRegistry::builtin().with_key_resolver(executable_as_passphrase(Arc::clone(&seen)));

    let files = crate::files::open_archive_files_with(&archive, &registry).unwrap();
    assert_eq!(files.read("BasicData/Game.dat"), Some(b"packed".to_vec()));
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 1);
    let (name, location, origin, exe) = &seen[0];
    assert_eq!(name, "Data.wolf");
    assert_eq!(Path::new(location), archive);
    assert_eq!(*origin, ContainerOrigin::Folder);
    assert_eq!(*exe, "Game.exe");
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn a_zip_package_shows_the_resolver_its_executable_read_when_asked() {
    use crate::sideload::test_support::zip;
    let root = scratch("zip");
    let locked = stub_container::locked_container(&[("Step.ogg", b"OggS")], b"MZ synthetic");
    let package = root.join("Game.zip");
    let entries: [(&[u8], &[u8], bool); 3] = [
        (b"Game/Game.exe", b"MZ synthetic", true),
        (b"Game/Data/BasicData/Game.dat", b"loose", false),
        (b"Game/Data/SE.stub", &locked, false),
    ];
    write(&package, &zip(&entries));
    let seen = Arc::default();
    let registry =
        stub_container::registry().with_key_resolver(executable_as_passphrase(Arc::clone(&seen)));

    let game = crate::zip_files::open_zip_game(&package, &registry).unwrap();
    assert_eq!(game.files.read("SE/Step.ogg"), Some(b"OggS".to_vec()));
    assert_eq!(
        whole(&*game.files.open_executable("game.EXE").unwrap()),
        b"MZ synthetic"
    );
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].2, ContainerOrigin::Files);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn an_ingested_package_keeps_its_executables_beside_the_files() {
    let items = [
        ("Game/GamePro.exe".to_owned(), b"MZ pro".to_vec()),
        ("Game/Game.exe".to_owned(), b"MZ synthetic".to_vec()),
        ("Game/Data/BasicData/Game.dat".to_owned(), b"loose".to_vec()),
    ];
    let loaded = crate::sideload::ingest(items, Ok).unwrap();
    let context = ContainerContext::new("SE.stub", ContainerOrigin::Files)
        .with_executables_of(Arc::new(loaded.files));
    let (name, src) = context.game_executable().unwrap();
    assert_eq!(name, "Game.exe");
    assert_eq!(whole(&*src), b"MZ synthetic");
    assert_eq!(
        whole(&*context.executable("GamePro.exe").unwrap()),
        b"MZ pro"
    );
}

#[test]
fn a_context_opens_executables_by_plain_name_only() {
    let root = scratch("names");
    write(&root.join("Game.exe"), b"MZ synthetic");
    write(&root.join("Data").join("secret.txt"), b"not an executable");
    let context = ContainerContext::new("SE.wolf", ContainerOrigin::Folder)
        .with_executables(Arc::new(FolderExecutables::new(vec![root.clone()])));
    assert_eq!(
        whole(&*context.executable("game.exe").unwrap()),
        b"MZ synthetic"
    );
    for name in [
        "",
        ".",
        "..",
        "Data/secret.txt",
        "Data\\secret.txt",
        "../Game.exe",
    ] {
        assert!(context.executable(name).is_none(), "{name:?}");
    }
    assert!(
        ContainerContext::detached("SE.wolf")
            .game_executable()
            .is_none()
    );
    let _ = std::fs::remove_dir_all(root);
}

/// A resolver that gives the bytes of the file `Key.bin` beside the container as the passphrase.
fn sibling_key_as_passphrase(
    context: &ContainerContext,
    _refusal: Refusal,
) -> Option<ContainerKeys> {
    context
        .read_sibling("Key.bin")
        .map(ContainerKeys::passphrase)
}

#[test]
fn files_in_memory_show_the_resolver_the_files_beside_a_container() {
    let registry = stub_container::registry().with_key_resolver(sibling_key_as_passphrase);
    let mut memory = MemoryFiles::new();
    memory.insert("BasicData/Game.dat", b"loose".to_vec());
    memory.insert(
        "Sub/SE.stub",
        stub_container::locked_container(&[("Step.ogg", b"OggS")], b"pass"),
    );
    memory.insert("Sub/Key.bin", b"pass".to_vec());
    // No key beside this one: the key one folder down is not its sibling.
    memory.insert(
        "Top.stub",
        stub_container::locked_container(&[("Jump.ogg", b"jump")], b"pass"),
    );

    let files = open_memory_files_with(memory, &registry);
    assert_eq!(files.read("SE/Step.ogg"), Some(b"OggS".to_vec()));
    assert_eq!(files.read("Top/Jump.ogg"), None);
}

#[test]
fn a_context_reads_siblings_ignoring_case() {
    let registry = stub_container::registry().with_key_resolver(sibling_key_as_passphrase);
    let mut memory = MemoryFiles::new();
    memory.insert("BasicData/Game.dat", b"loose".to_vec());
    memory.insert(
        "Sub/SE.stub",
        stub_container::locked_container(&[("Step.ogg", b"OggS")], b"pass"),
    );
    memory.insert("Sub/KEY.BIN", b"pass".to_vec());

    let files = open_memory_files_with(memory, &registry);
    assert_eq!(files.read("SE/Step.ogg"), Some(b"OggS".to_vec()));
}

#[test]
fn a_context_reads_siblings_by_plain_name_only() {
    let mut memory = MemoryFiles::new();
    memory.insert("Key.bin", b"root".to_vec());
    memory.insert("Sub/Key.bin", b"sub".to_vec());
    memory.insert("Sub/Deeper/Key.bin", b"deeper".to_vec());
    let context = ContainerContext::new("Sub/SE.stub", ContainerOrigin::Files)
        .with_siblings_of(Arc::new(memory));
    assert_eq!(context.read_sibling("key.bin"), Some(b"sub".to_vec()));
    for name in [
        "",
        ".",
        "..",
        "../Key.bin",
        "Deeper/Key.bin",
        "Deeper\\Key.bin",
    ] {
        assert!(context.read_sibling(name).is_none(), "{name:?}");
    }
    assert!(
        ContainerContext::detached("SE.stub")
            .read_sibling("Key.bin")
            .is_none()
    );
}

#[test]
fn a_folder_on_disk_shows_the_resolver_the_files_beside_its_archive() {
    let root = scratch("disk-siblings");
    let data = root.join("Data");
    write(&data.join("BasicData").join("Game.dat"), b"loose");
    write(
        &data.join("SE.stub"),
        &stub_container::locked_container(&[("Step.ogg", b"OggS")], b"pass"),
    );
    write(&data.join("key.BIN"), b"pass");
    let registry = stub_container::registry().with_key_resolver(sibling_key_as_passphrase);

    let files = crate::files::open_dir_files_with(&data, &registry);
    assert_eq!(files.refusal(), None);
    assert_eq!(files.read("SE/Step.ogg"), Some(b"OggS".to_vec()));
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn an_archive_given_alone_shows_the_resolver_the_files_beside_it() {
    let root = scratch("alone-siblings");
    let archive = root.join("Data").join("Data.wolf");
    write(
        &archive,
        &v3_archive(b"sibling pass", &[("BasicData/Game.dat", b"packed")]),
    );
    write(&root.join("Data").join("Key.bin"), b"sibling pass");
    let registry = ContainerRegistry::builtin().with_key_resolver(sibling_key_as_passphrase);

    let files = crate::files::open_archive_files_with(&archive, &registry).unwrap();
    assert_eq!(files.read("BasicData/Game.dat"), Some(b"packed".to_vec()));
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn a_zip_package_shows_the_resolver_the_files_beside_a_container() {
    use crate::sideload::test_support::zip;
    let root = scratch("zip-siblings");
    let locked = stub_container::locked_container(&[("Step.ogg", b"OggS")], b"pass");
    let package = root.join("Game.zip");
    let entries: [(&[u8], &[u8], bool); 4] = [
        (b"Game/Game.exe", b"MZ synthetic", true),
        (b"Game/Data/BasicData/Game.dat", b"loose", false),
        (b"Game/Data/SE.stub", &locked, false),
        (b"Game/Data/Key.bin", b"pass", false),
    ];
    write(&package, &zip(&entries));
    let registry = stub_container::registry().with_key_resolver(sibling_key_as_passphrase);

    let game = crate::zip_files::open_zip_game(&package, &registry).unwrap();
    assert_eq!(game.files.read("SE/Step.ogg"), Some(b"OggS".to_vec()));
    let _ = std::fs::remove_dir_all(root);
}
