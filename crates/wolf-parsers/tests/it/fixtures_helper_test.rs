//! The test helper that locates frozen reference-game data (`test_support/fixtures.rs`): a missing
//! fixture skips, a changed one panics with a message that names it. The helper is shared by
//! `#[path]` with the other crates, so it is tested once, here, on a fixtures folder made on the
//! spot.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::fixtures::{locate as path_in, sha256_hex};

/// A fixtures folder in the temporary directory, removed when it goes out of scope.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("fixtures_helper_{}_{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn put(&self, relative: &str, bytes: &[u8]) {
        let path = self.0.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    /// Writes both lists for every file under the folder, as `tools/freeze_fixtures.py` does.
    fn freeze(&self) {
        let mut hashes = Vec::new();
        let mut stats = Vec::new();
        let mut pending = vec![self.0.clone()];
        while let Some(folder) = pending.pop() {
            for entry in fs::read_dir(&folder).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    pending.push(path);
                    continue;
                }
                let relative = path
                    .strip_prefix(&self.0)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                if relative.starts_with("MANIFEST") {
                    continue;
                }
                let meta = fs::metadata(&path).unwrap();
                let nanos = meta
                    .modified()
                    .unwrap()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_nanos();
                hashes.push(format!(
                    "{}  {relative}",
                    sha256_hex(&fs::read(&path).unwrap())
                ));
                stats.push(format!("{} {nanos} {relative}", meta.len()));
            }
        }
        fs::write(self.0.join("MANIFEST.sha256"), hashes.join("\n")).unwrap();
        fs::write(self.0.join("MANIFEST.stat"), stats.join("\n")).unwrap();
    }

    /// The panic message of asking for `relative`, if it panics.
    fn panic_of(&self, relative: &str) -> Option<String> {
        let result = std::panic::catch_unwind(|| path_in(&self.0, relative));
        result.err().map(|payload| {
            payload
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_owned()))
                .unwrap_or_default()
        })
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn touch(path: &Path, seconds: u64) {
    let file = fs::OpenOptions::new().write(true).open(path).unwrap();
    file.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(seconds))
        .unwrap();
}

#[test]
fn sha256_matches_the_published_vectors() {
    assert_eq!(
        sha256_hex(b""),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(
        sha256_hex(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    // 56 bytes: the padding spills into a second block.
    assert_eq!(
        sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
        "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
    );
    assert_eq!(
        sha256_hex(&vec![b'a'; 1_000_000]),
        "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
    );
}

#[test]
fn sha256_is_right_around_the_block_and_padding_edges() {
    // Lengths either side of 56 and 64 bytes, the edges of the padding; hashes of `a` repeated.
    for (length, expected) in [
        (
            55,
            "9f4390f8d30c2dd92ec9f095b65e2b9ae9b0a925a5258e241c9f1e910f734318",
        ),
        (
            56,
            "b35439a4ac6f0948b6d6f9e3c6af0f5f590ce20f1bde7090ef7970686ec6738a",
        ),
        (
            63,
            "7d3e74a05d7db15bce4ad9ec0658ea98e3f06eeecf16b4c6fff2da457ddc2f34",
        ),
        (
            64,
            "ffe054fe7ae0cb6dc65c3af9b61d5209f439851db43d0ba5997337df154668eb",
        ),
        (
            65,
            "635361c48bb9eab14198e76ea8ab7f1a41685d6ad62aa9146d301d4f17eb0ae0",
        ),
        (
            119,
            "31eba51c313a5c08226adf18d4a359cfdfd8d2e816b13f4af952f7ea6584dcfb",
        ),
        (
            120,
            "2f3d335432c70b580af0e8e1b3674a7c020d683aa5f73aaaedfdc55af904c21c",
        ),
        (
            1000,
            "41edece42d63e8d9bf515a9ba6932e1c20cbc9f5a5d134645adb5db1b9737ea3",
        ),
    ] {
        assert_eq!(sha256_hex(&vec![b'a'; length]), expected, "{length} bytes");
    }
}

#[test]
fn a_missing_fixture_skips_and_a_hidden_folder_skips() {
    let scratch = Scratch::new("missing");
    scratch.put("role/a.bin", b"one");
    scratch.freeze();
    assert!(path_in(&scratch.0, "role/b.bin").is_none());
    assert!(path_in(&scratch.0, "other_role").is_none());
    assert!(path_in(&scratch.0.join("hidden"), "role/a.bin").is_none());
}

#[test]
fn a_frozen_file_and_folder_are_found() {
    let scratch = Scratch::new("found");
    scratch.put("role/Data/a.bin", b"one");
    scratch.put("role/Data/sub/b.bin", b"two");
    scratch.freeze();
    assert_eq!(
        path_in(&scratch.0, "role/Data/a.bin"),
        Some(scratch.0.join("role/Data/a.bin"))
    );
    assert_eq!(
        path_in(&scratch.0, "role/Data"),
        Some(scratch.0.join("role/Data"))
    );
    assert_eq!(path_in(&scratch.0, "/role/"), Some(scratch.0.join("role")));
}

#[test]
fn an_edited_file_fails_with_the_fixture_changed_message() {
    let scratch = Scratch::new("edited");
    scratch.put("role/a.bin", b"one");
    scratch.put("role/b.bin", b"two");
    scratch.freeze();
    // The same size, a later time: the hash has to tell.
    scratch.put("role/a.bin", b"ONE");
    touch(&scratch.0.join("role/a.bin"), 1_000);
    let message = scratch
        .panic_of("role/a.bin")
        .expect("an edited fixture must fail");
    assert!(
        message.starts_with("fixture changed: role/a.bin"),
        "{message}"
    );
    assert!(
        message.contains("tools/freeze_fixtures.py --refresh"),
        "{message}"
    );
    // Only what reads the edited file fails: the folder holds it, the other file does not.
    assert!(scratch.panic_of("role").is_some());
    assert!(scratch.panic_of("role/b.bin").is_none());
}

#[test]
fn a_touched_file_with_the_same_content_passes() {
    let scratch = Scratch::new("touched");
    scratch.put("role/a.bin", b"one");
    scratch.freeze();
    touch(&scratch.0.join("role/a.bin"), 2_000);
    assert!(scratch.panic_of("role/a.bin").is_none());
}

#[test]
fn a_file_added_to_or_removed_from_a_frozen_folder_fails() {
    let scratch = Scratch::new("shape");
    scratch.put("role/Data/a.bin", b"one");
    scratch.put("role/Data/b.bin", b"two");
    scratch.freeze();
    scratch.put("role/Data/extra.bin", b"new");
    let message = scratch
        .panic_of("role/Data")
        .expect("an unlisted file must fail");
    assert!(
        message.starts_with("fixture changed: role/Data/extra.bin"),
        "{message}"
    );
    fs::remove_file(scratch.0.join("role/Data/extra.bin")).unwrap();
    fs::remove_file(scratch.0.join("role/Data/b.bin")).unwrap();
    let message = scratch
        .panic_of("role/Data")
        .expect("a gone file must fail");
    assert!(
        message.starts_with("fixture changed: role/Data/b.bin"),
        "{message}"
    );
}

#[test]
fn a_fixtures_folder_without_a_manifest_fails() {
    let scratch = Scratch::new("nomanifest");
    scratch.put("role/a.bin", b"one");
    let message = scratch
        .panic_of("role/a.bin")
        .expect("no manifest must fail");
    assert!(message.starts_with("fixture changed:"), "{message}");
}
