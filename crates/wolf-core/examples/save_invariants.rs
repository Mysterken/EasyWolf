// crates/wolf-core/examples/save_invariants.rs
//! Per layout, which bytes of a character (map events at rest, hero, followers) and of the
//! system block are equal in every native save under `.targets`, and which differ
//! (E.4: the input of the fresh stream's constants table).
//! Tooling only: it prints field names (object offsets), byte offsets inside the field and byte
//! values. Game text (names, file names) and the engine-owned position and direction words are
//! never shown, only whether they are equal.
//!
//! ```text
//! save_invariants [DIR] [--slots]
//! ```
//!
//! `DIR` defaults to the workspace's `.targets`. `--slots` keeps the `SaveDataNN.sav` slots and
//! leaves `System.sav` out. Identical streams count once. a v2.x Wolf game (layout `0x7D`) is skipped.

use std::collections::{BTreeMap, HashSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use wolf_core::native_stream::{NativeStream, Piece};
use wolf_core::save::{NativeSave, StateLayout};

/// Fields whose values are game state or map content: shown as equal or differing only.
const HIDDEN_VALUES: [&str; 5] = ["id", "half-tile x", "half-tile y", "direction", "+0xa00"];

/// The distinct values listed for a differing byte before only their count is.
const MAX_VALUES: usize = 6;

/// The equal bytes of a run listed before it is cut.
const MAX_RUN: usize = 24;

fn saves_under(dir: &Path, found: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            saves_under(&path, found);
        } else if path.extension().is_some_and(|ext| ext == "sav") {
            found.push(path);
        }
    }
}

/// What was read for one layout.
#[derive(Default)]
struct Corpus {
    files: usize,
    system_files: usize,
    seen: HashSet<Vec<u8>>,
    streams: Vec<NativeStream>,
}

/// One field of a group: the bytes it holds in every item that has it.
struct Field<'a> {
    name: &'static str,
    /// Which of the item's fields of this name it is, from 0.
    occurrence: usize,
    text: bool,
    runs: Vec<&'a [u8]>,
}

/// The pieces of every item of a group (a character or the system block), keyed by name and
/// occurrence in the item, in order of first appearance.
fn collect(items: &[Vec<Piece>]) -> Vec<Field<'_>> {
    let mut fields: Vec<Field<'_>> = Vec::new();
    let mut index: BTreeMap<(&'static str, usize), usize> = BTreeMap::new();
    for item in items {
        let mut occurrences: BTreeMap<&'static str, usize> = BTreeMap::new();
        for piece in item {
            let occurrence = occurrences.entry(piece.name).or_default();
            let key = (piece.name, *occurrence);
            *occurrence += 1;
            let at = *index.entry(key).or_insert_with(|| {
                fields.push(Field {
                    name: key.0,
                    occurrence: key.1,
                    text: piece.text,
                    runs: Vec::new(),
                });
                fields.len() - 1
            });
            fields[at].runs.push(&piece.bytes);
        }
    }
    fields
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::new();
    for (i, byte) in bytes.iter().enumerate() {
        if i == MAX_RUN {
            let _ = write!(out, " …({} bytes)", bytes.len());
            break;
        }
        if i > 0 {
            out.push(' ');
        }
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// One line per field: its bytes that are equal in every item, and those that differ.
/// Returns the byte counts (equal, differing).
fn field_report(
    out: &mut String,
    label: &str,
    text: bool,
    runs: &[&[u8]],
    items: usize,
) -> (usize, usize) {
    let presence = if runs.len() == items {
        String::new()
    } else {
        format!(" in {} of {items}", runs.len())
    };
    let shortest = runs.iter().map(|run| run.len()).min().unwrap_or(0);
    let longest = runs.iter().map(|run| run.len()).max().unwrap_or(0);
    let all_equal = runs.iter().all(|run| *run == runs[0]);
    if text {
        let verdict = if all_equal { "equal" } else { "differs" };
        let _ = writeln!(
            out,
            "  {label}{presence}: text, {verdict} ({longest} bytes at most)"
        );
        return (0, 0);
    }
    let hidden = HIDDEN_VALUES.iter().any(|name| label.starts_with(name));
    let length = if shortest == longest {
        format!("{longest} bytes")
    } else {
        format!("{shortest}..{longest} bytes, compared over the first {shortest}")
    };
    if all_equal {
        let shown = if hidden {
            String::from("value not shown")
        } else {
            hex(runs[0])
        };
        let _ = writeln!(out, "  {label}{presence}: {length}, all equal: {shown}");
        return (runs[0].len(), 0);
    }
    let _ = writeln!(out, "  {label}{presence}: {length}");
    let (mut equal, mut differ) = (0, 0);
    let mut at = 0;
    while at < shortest {
        let column = |i: usize| -> Vec<u8> { runs.iter().map(|run| run[i]).collect() };
        let is_equal = |i: usize| column(i).iter().all(|&b| b == runs[0][i]);
        if is_equal(at) {
            let start = at;
            while at < shortest && is_equal(at) {
                at += 1;
            }
            equal += at - start;
            let shown = if hidden {
                String::from("value not shown")
            } else {
                hex(&runs[0][start..at])
            };
            let _ = writeln!(out, "    +{start}..+{} equal: {shown}", at - 1);
        } else {
            let mut values = column(at);
            values.sort_unstable();
            values.dedup();
            let shown = if hidden || values.len() > MAX_VALUES {
                format!("{} distinct values", values.len())
            } else {
                values
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect::<Vec<_>>()
                    .join(" ")
            };
            let _ = writeln!(out, "    +{at} differs: {shown}");
            differ += 1;
            at += 1;
        }
    }
    (equal, differ)
}

fn group_report(out: &mut String, title: &str, items: &[Vec<Piece>]) {
    if items.is_empty() {
        let _ = writeln!(out, "\n[{title}] none");
        return;
    }
    let _ = writeln!(out, "\n[{title}] {} items", items.len());
    let (mut equal, mut differ) = (0, 0);
    for field in collect(items) {
        let label = if field.occurrence == 0 {
            field.name.to_owned()
        } else {
            format!("{} #{}", field.name, field.occurrence)
        };
        let (e, d) = field_report(out, &label, field.text, &field.runs, items.len());
        equal += e;
        differ += d;
    }
    let _ = writeln!(
        out,
        "  -- {equal} byte(s) equal in all items, {differ} byte(s) differ (text and varying-length tails not counted)"
    );
}

fn layout_report(out: &mut String, layout: StateLayout, corpus: &Corpus) {
    let _ = writeln!(
        out,
        "\n===== layout {layout:?}: {} distinct streams from {} files ({} System.sav) =====",
        corpus.streams.len(),
        corpus.files,
        corpus.system_files
    );
    let characters = |select: &dyn Fn(&NativeStream) -> Vec<Vec<Piece>>| -> Vec<Vec<Piece>> {
        corpus.streams.iter().flat_map(select).collect()
    };
    let events = characters(&|stream| {
        stream
            .map
            .events
            .iter()
            .filter(|event| event.character.at_rest())
            .map(|event| event.character.pieces())
            .collect()
    });
    let total: usize = corpus.streams.iter().map(|s| s.map.events.len()).sum();
    let (at_rest, moving) = (events.len(), total - events.len());
    let _ = writeln!(
        out,
        "map events: {at_rest} at rest (no move route, no running page), {moving} not at rest and left out"
    );
    group_report(out, "map events at rest", &events);
    group_report(
        out,
        "hero",
        &characters(&|stream| vec![stream.hero_block.hero.pieces()]),
    );
    group_report(
        out,
        "followers",
        &characters(&|stream| {
            stream
                .hero_block
                .followers
                .iter()
                .map(|follower| follower.pieces())
                .collect()
        }),
    );
    group_report(
        out,
        "system block",
        &characters(&|stream| vec![stream.system.pieces()]),
    );
}

fn main() -> ExitCode {
    let mut dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.targets");
    let mut slots_only = false;
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "--slots" => slots_only = true,
            flag if flag.starts_with("--") => {
                eprintln!("usage: save_invariants [DIR] [--slots]");
                return ExitCode::FAILURE;
            }
            path => dir = PathBuf::from(path),
        }
    }
    let mut files = Vec::new();
    saves_under(&dir, &mut files);
    files.sort();
    let mut corpora: BTreeMap<u16, (StateLayout, Corpus)> = BTreeMap::new();
    let mut skipped = 0;
    for file in &files {
        let is_system = file.file_name().is_some_and(|name| name == "System.sav");
        if slots_only && is_system {
            continue;
        }
        let Ok(bytes) = std::fs::read(file) else {
            skipped += 1;
            continue;
        };
        let Ok(save) = NativeSave::parse(&bytes) else {
            skipped += 1;
            continue;
        };
        let magic = save.header.version_magic;
        let Some(layout) =
            StateLayout::from_magic(magic).filter(|layout| layout.has_native_stream())
        else {
            skipped += 1;
            continue;
        };
        let stream = match save.native_stream() {
            Ok(stream) => stream,
            Err(error) => {
                eprintln!("{}: {error}", file.display());
                return ExitCode::FAILURE;
            }
        };
        let (_, corpus) = corpora
            .entry(magic)
            .or_insert_with(|| (layout, Corpus::default()));
        corpus.files += 1;
        corpus.system_files += usize::from(is_system);
        if corpus.seen.insert(save.state().to_vec()) {
            corpus.streams.push(stream);
        }
    }
    if corpora.is_empty() {
        eprintln!("no native stream under {}", dir.display());
        return ExitCode::FAILURE;
    }
    let mut out = String::new();
    let _ = writeln!(
        out,
        "{} .sav files read, {skipped} skipped (not native, or another layout)",
        files.len()
    );
    for (layout, corpus) in corpora.values() {
        layout_report(&mut out, *layout, corpus);
    }
    print!("{out}");
    ExitCode::SUCCESS
}
