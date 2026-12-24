// test_support/fixtures.rs
//
// The one place where a test finds the reference-game data it reads.
//
// The data is frozen by `tools/freeze_fixtures.py` into `.targets/fixtures/<role>/...`, with a
// manifest (`MANIFEST.sha256`) and a list of sizes and times (`MANIFEST.stat`). A test asks for
// a file or a folder by its path below the fixtures folder, `fixtures::path("sample_en/Data")`:
//
//   - absent (the machine has no fixtures, or not that role): a `skipped: ...` line on stderr and
//     `None`, which `tools/test_samples.sh` reports and a plain run counts as passed;
//   - present and as frozen: `Some(path)`;
//   - present but different from the manifest: a panic, `fixture changed: <path>, run
//     tools/freeze_fixtures.py --refresh`, not a parser error somewhere below.
//
// A game run rewrites the `Save/` of a live game folder and an alias can be pointed at another
// game; neither is reachable from here. `EASYWOLF_FIXTURES` names another fixtures folder (an
// empty one makes every data test skip).
//
// Several crates include this file with `#[path]` (a crate of its own would put a dependency in
// every Cargo.toml for a hundred lines of test code), so it uses only `std` and is not shown
// in a crate's API: each includes it under `#[cfg(test)]`.
#![allow(dead_code)]

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::UNIX_EPOCH;

/// The environment variable that names another fixtures folder.
pub const FIXTURES_ENV: &str = "EASYWOLF_FIXTURES";
const MANIFEST: &str = "MANIFEST.sha256";
const STAT_LIST: &str = "MANIFEST.stat";

/// The fixtures folder: `$EASYWOLF_FIXTURES`, or `.targets/fixtures` of the workspace.
pub fn root() -> PathBuf {
    match std::env::var_os(FIXTURES_ENV) {
        Some(path) => PathBuf::from(path),
        None => Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.targets/fixtures"),
    }
}

/// The frozen file or folder `relative` (below the fixtures folder), checked against the
/// manifest; `None`, with a `skipped:` note, when it is not there.
pub fn path(relative: &str) -> Option<PathBuf> {
    path_in(&root(), relative)
}

/// The bytes of the frozen file `relative`, with the same rules as [`path`].
pub fn read(relative: &str) -> Option<Vec<u8>> {
    let path = path(relative)?;
    Some(fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display())))
}

/// The frozen file or folder `relative`, for a test that looks at it itself (an `is_dir` check
/// and its own `skipped:` note): the path below the fixtures folder, checked against the manifest
/// when it exists, and returned either way.
pub fn at(relative: &str) -> PathBuf {
    let fixtures = root();
    let _ = locate(&fixtures, relative);
    fixtures.join(relative.trim_matches('/'))
}

/// Checks a file or folder a test found by walking the fixtures folder (`path` is below
/// [`root`]): the same check as [`path`], for a path that is known to exist. A path outside the
/// fixtures folder panics: a walk must not leave it.
pub fn verify(path: &Path) {
    let fixtures = root();
    let Ok(relative) = path.strip_prefix(&fixtures) else {
        panic!(
            "{} is not below the fixtures folder {}",
            path.display(),
            fixtures.display()
        );
    };
    let relative = relative.to_string_lossy().replace('\\', "/");
    let _ = path_in(&fixtures, &relative);
}

/// [`path`] against the fixtures folder `fixtures`.
pub fn path_in(fixtures: &Path, relative: &str) -> Option<PathBuf> {
    let found = locate(fixtures, relative);
    if found.is_none() {
        // Written to the stream itself: the test harness keeps back what `eprintln!` says in a
        // passing test, and a test that returns early passes. One write, so lines stay whole.
        let note = format!(
            "skipped: fixture {} is not frozen (tools/freeze_fixtures.py makes it)\n",
            relative.trim_matches('/')
        );
        let _ = std::io::stderr().write_all(note.as_bytes());
    }
    found
}

/// [`path_in`] without the `skipped:` note, for the tests of this helper (the note would show
/// in `tools/test_samples.sh` as a test that did not run).
pub fn locate(fixtures: &Path, relative: &str) -> Option<PathBuf> {
    let relative = relative.trim_matches('/');
    let full = fixtures.join(relative);
    if !full.exists() {
        return None;
    }
    let lists = lists_of(fixtures);
    if lists.already_verified(relative) {
        return Some(full);
    }
    if full.is_dir() {
        lists.verify_folder(fixtures, relative);
    } else {
        lists.verify_file(fixtures, relative);
    }
    lists.mark_verified(relative);
    Some(full)
}

fn changed(path: &str, what: &str) -> ! {
    panic!("fixture changed: {path} ({what}), run tools/freeze_fixtures.py --refresh")
}

/// The two lists of a fixtures folder, and what this process has checked of it already.
struct Lists {
    hashes: HashMap<String, String>,
    stats: HashMap<String, (u64, i128)>,
    verified: Mutex<HashSet<String>>,
}

fn lists_of(fixtures: &Path) -> Arc<Lists> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, Arc<Lists>>>> = OnceLock::new();
    let mut cache = CACHE
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    cache
        .entry(fixtures.to_path_buf())
        .or_insert_with(|| Arc::new(Lists::load(fixtures)))
        .clone()
}

impl Lists {
    fn load(fixtures: &Path) -> Self {
        let manifest = fixtures.join(MANIFEST);
        let Ok(text) = fs::read_to_string(&manifest) else {
            changed(
                &manifest.display().to_string(),
                "the manifest is missing or unreadable",
            );
        };
        let hashes = text
            .lines()
            .filter_map(|line| line.split_once("  "))
            .map(|(hash, path)| (path.to_owned(), hash.to_owned()))
            .collect();
        // The stat list only makes the check quick: without it every file is hashed.
        let stats = fs::read_to_string(fixtures.join(STAT_LIST))
            .unwrap_or_default()
            .lines()
            .filter_map(|line| {
                let mut parts = line.splitn(3, ' ');
                let size = parts.next()?.parse().ok()?;
                let mtime = parts.next()?.parse().ok()?;
                Some((parts.next()?.to_owned(), (size, mtime)))
            })
            .collect();
        Self {
            hashes,
            stats,
            verified: Mutex::default(),
        }
    }

    fn already_verified(&self, relative: &str) -> bool {
        let verified = self.verified.lock().unwrap_or_else(|e| e.into_inner());
        relative
            .match_indices('/')
            .map(|(at, _)| &relative[..at])
            .chain(std::iter::once(relative))
            .any(|prefix| verified.contains(prefix))
    }

    fn mark_verified(&self, relative: &str) {
        self.verified
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(relative.to_owned());
    }

    /// One file: its size and time as listed, or else its hash, must be those of the freeze.
    fn verify_file(&self, fixtures: &Path, relative: &str) {
        let Some(want) = self.hashes.get(relative) else {
            changed(relative, "it is not in the manifest");
        };
        let full = fixtures.join(relative);
        let meta = fs::metadata(&full).unwrap_or_else(|e| panic!("{}: {e}", full.display()));
        let stat = meta.modified().ok().and_then(|time| {
            let nanos = time.duration_since(UNIX_EPOCH).ok()?.as_nanos();
            Some((meta.len(), i128::try_from(nanos).ok()?))
        });
        if stat.is_some() && stat == self.stats.get(relative).copied() {
            return;
        }
        let bytes = fs::read(&full).unwrap_or_else(|e| panic!("{}: {e}", full.display()));
        if sha256_hex(&bytes) != *want {
            changed(relative, "its content differs from the manifest");
        }
    }

    /// A folder: every file in it is listed and as frozen, and every listed file is there.
    fn verify_folder(&self, fixtures: &Path, relative: &str) {
        let mut seen = HashSet::new();
        let mut pending = vec![fixtures.join(relative)];
        while let Some(folder) = pending.pop() {
            let entries =
                fs::read_dir(&folder).unwrap_or_else(|e| panic!("{}: {e}", folder.display()));
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    pending.push(path);
                    continue;
                }
                let name = path
                    .strip_prefix(fixtures)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .replace('\\', "/");
                self.verify_file(fixtures, &name);
                seen.insert(name);
            }
        }
        let prefix = format!("{relative}/");
        if let Some(gone) = self
            .hashes
            .keys()
            .find(|path| path.starts_with(&prefix) && !seen.contains(*path))
        {
            changed(gone, "it is in the manifest but gone");
        }
    }
}

/// SHA-256 of `data`, as lower-case hex (FIPS 180-4).
pub fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut state: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let (blocks, rest) = data.as_chunks::<64>();
    let mut tail = rest.to_vec();
    tail.push(0x80);
    while tail.len() % 64 != 56 {
        tail.push(0);
    }
    tail.extend_from_slice(&((data.len() as u64) * 8).to_be_bytes());
    let (tail_blocks, _) = tail.as_chunks::<64>();
    for block in blocks.iter().chain(tail_blocks) {
        let mut w = [0u32; 64];
        for (i, word) in block.as_chunks::<4>().0.iter().enumerate() {
            w[i] = u32::from_be_bytes(*word);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = state;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let choose = (e & f) ^ (!e & g);
            let t1 = h
                .wrapping_add(s1)
                .wrapping_add(choose)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let majority = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(majority);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (slot, add) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *slot = slot.wrapping_add(add);
        }
    }
    state.iter().map(|word| format!("{word:08x}")).collect()
}
