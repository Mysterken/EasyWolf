//! Shows and diffs the state stream of a native `Game.exe` save (`NativeSave::parse`).
//! Tooling only: it prints bytes and offsets and interprets nothing.
//!
//! ```text
//! show_save FILE.sav [--ints] [--out PATH]   container, header record, stream length, hex dump
//! show_save A.sav B.sav --diff               differing runs of the two state streams
//! ```
//!
//! `--ints` adds the stream as little-endian i32 words. `--out PATH` writes the raw stream (no
//! header). The state stream is what follows the header record (`NativeSave::state`).

use std::fmt::Write as _;
use std::io::Write as _;
use std::process::ExitCode;

use wolf_core::save::NativeSave;

/// A maximal run of consecutive offsets at which two streams differ.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Run {
    offset: usize,
    old: Vec<u8>,
    new: Vec<u8>,
}

/// 16 bytes per line: offset, hex, ASCII column (`.` for non-printable).
fn hex_dump(bytes: &[u8]) -> String {
    let mut out = String::new();
    for (line, chunk) in bytes.chunks(16).enumerate() {
        let _ = write!(out, "{:08x} ", line * 16);
        for i in 0..16 {
            match chunk.get(i) {
                Some(b) => {
                    let _ = write!(out, " {b:02x}");
                }
                None => out.push_str("   "),
            }
            if i == 7 {
                out.push(' ');
            }
        }
        out.push_str("  |");
        out.extend(chunk.iter().map(|&b| ascii(b)));
        out.push_str("|\n");
    }
    out
}

fn ascii(b: u8) -> char {
    if (0x20..0x7f).contains(&b) {
        char::from(b)
    } else {
        '.'
    }
}

/// The stream as little-endian i32 words, 4 per line, each with its offset; trailing bytes that
/// do not fill a word are listed as such.
fn int_words(bytes: &[u8]) -> String {
    let mut out = String::new();
    let (words, tail) = bytes.as_chunks::<4>();
    for (line, row) in words.chunks(4).enumerate() {
        let _ = write!(out, "{:08x} ", line * 16);
        for word in row {
            let value = i32::from_le_bytes(*word);
            let _ = write!(out, " {value:>12}");
        }
        out.push('\n');
    }
    if !tail.is_empty() {
        let _ = writeln!(
            out,
            "{:08x}  trailing bytes {tail:02x?}",
            bytes.len() - tail.len()
        );
    }
    out
}

/// The runs of differing offsets within the common length of `a` and `b`.
fn diff_runs(a: &[u8], b: &[u8]) -> Vec<Run> {
    let mut runs: Vec<Run> = Vec::new();
    for (offset, (&x, &y)) in a.iter().zip(b).enumerate() {
        if x == y {
            continue;
        }
        match runs.last_mut() {
            Some(run) if run.offset + run.old.len() == offset => {
                run.old.push(x);
                run.new.push(y);
            }
            _ => runs.push(Run {
                offset,
                old: vec![x],
                new: vec![y],
            }),
        }
    }
    runs
}

fn le_i32(bytes: &[u8]) -> Option<i32> {
    <[u8; 4]>::try_from(bytes).ok().map(i32::from_le_bytes)
}

/// The report of `diff`: lengths, where the streams first differ, then one line per run.
fn diff_report(a: &[u8], b: &[u8]) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "length a: {} (0x{:x})", a.len(), a.len());
    let _ = writeln!(out, "length b: {} (0x{:x})", b.len(), b.len());
    let runs = diff_runs(a, b);
    let common = a.len().min(b.len());
    if a.len() != b.len() {
        let first = runs.first().map_or(common, |run| run.offset);
        let _ = writeln!(
            out,
            "lengths differ by {}; the streams start to differ at offset 0x{first:x} ({first})",
            a.len().abs_diff(b.len())
        );
    }
    let changed: usize = runs.iter().map(|run| run.old.len()).sum();
    let _ = writeln!(
        out,
        "{} run(s), {changed} differing byte(s) within the first {common} bytes",
        runs.len()
    );
    for run in &runs {
        let _ = write!(
            out,
            "{:08x}  len {:>4}  a {:02x?}  b {:02x?}",
            run.offset,
            run.old.len(),
            run.old,
            run.new
        );
        if let (Some(old), Some(new)) = (le_i32(&run.old), le_i32(&run.new)) {
            let _ = write!(out, "  i32 {old} -> {new}");
        }
        out.push('\n');
    }
    if a.len() != b.len() {
        let (name, longer) = if a.len() > b.len() {
            ("a", a)
        } else {
            ("b", b)
        };
        let _ = writeln!(
            out,
            "only in {name}: {} byte(s) from offset 0x{common:x}, starting {:02x?}",
            longer.len() - common,
            &longer[common..longer.len().min(common + 16)]
        );
    }
    out
}

/// The header of a dump: container kind, header record and the stream length.
fn summary(save: &NativeSave) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "container: {:?}", save.container);
    let _ = writeln!(
        out,
        "header record: title {:?} (raw {:02x?}), version magic 0x{:04x}",
        save.header.title(),
        save.header.title_raw,
        save.header.version_magic
    );
    let len = save.state().len();
    let _ = writeln!(out, "state stream: {len} bytes (0x{len:x})");
    out
}

fn load(path: &str) -> Result<NativeSave, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    NativeSave::parse(&bytes).map_err(|e| format!("{path}: cannot parse as a native save: {e}"))
}

/// The report for `args`; `--out` is written as a side effect.
fn run(args: &[String]) -> Result<String, String> {
    let mut files = Vec::new();
    let (mut diff, mut ints, mut out_path) = (false, false, None);
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--diff" => diff = true,
            "--ints" => ints = true,
            "--out" => out_path = Some(iter.next().ok_or("--out needs a path")?),
            flag if flag.starts_with("--") => return Err(format!("unknown option {flag}")),
            file => files.push(file),
        }
    }
    match (diff, files.as_slice()) {
        (true, [a, b]) => Ok(diff_report(load(a)?.state(), load(b)?.state())),
        (true, _) => Err("--diff takes exactly two files".into()),
        (false, [file]) => {
            let save = load(file)?;
            let mut out = summary(&save);
            let _ = write!(out, "\n{}", hex_dump(save.state()));
            if ints {
                let _ = write!(out, "\n{}", int_words(save.state()));
            }
            if let Some(path) = out_path {
                std::fs::write(path, save.state()).map_err(|e| format!("{path}: {e}"))?;
                let _ = writeln!(out, "\nwrote {} bytes to {path}", save.state().len());
            }
            Ok(out)
        }
        (false, _) => Err("usage: show_save FILE [--ints] [--out PATH] | A B --diff".into()),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(report) => {
            // A closed pipe (`| head`) is not an error of the tool.
            let _ = std::io::stdout().write_all(report.as_bytes());
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;
    use wolf_core::save::NativeContainer;
    use wolf_parsers::save_cipher::{SaveHeaderRecord, V3Lz4Mode};

    use super::*;

    fn synthetic(state: Vec<u8>, container: NativeContainer) -> NativeSave {
        NativeSave::new(
            SaveHeaderRecord {
                title_raw: b"Dump\0".to_vec(),
                version_magic: 0x7D,
            },
            state,
            [1, 2, 3],
        )
        .with_container(container)
    }

    #[test]
    fn a_built_save_parses_back_to_its_stream() {
        let state: Vec<u8> = (0..40u8).map(|i| i.wrapping_mul(7)).collect();
        for container in [
            NativeContainer::V2,
            NativeContainer::V3 {
                mode: V3Lz4Mode::Swapped,
                salt: 0x4F,
                byte11: 0,
                byte14: 0,
            },
        ] {
            let bytes = synthetic(state.clone(), container).to_bytes();
            let parsed = NativeSave::parse(&bytes).unwrap();
            assert_eq!(parsed.state().len(), 40);
            assert_eq!(&parsed.state()[..4], &[0, 7, 14, 21]);
            assert_eq!(parsed.container, container);
            let text = summary(&parsed);
            assert!(text.contains("state stream: 40 bytes"), "{text}");
            assert!(text.contains("\"Dump\""), "{text}");
        }
    }

    #[test]
    fn hex_dump_has_offsets_sixteen_per_line_and_an_ascii_column() {
        let mut bytes = b"Wolf RPG".to_vec();
        bytes.extend_from_slice(&[0, 1, 2, 3, 4, 5, 6, 7, 0xff]);
        let dump = hex_dump(&bytes);
        let lines: Vec<&str> = dump.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].starts_with("00000000  57 6f 6c 66 20 52 50 47  00 01"));
        assert!(lines[0].ends_with("|Wolf RPG........|"));
        assert!(lines[1].starts_with("00000010  ff "));
        assert!(lines[1].ends_with("|.|"));
    }

    #[test]
    fn int_words_are_little_endian_with_offsets() {
        let mut bytes = Vec::new();
        for v in [1i32, -2, 300, 0, 7] {
            bytes.extend_from_slice(&v.to_le_bytes());
        }
        bytes.push(0xAB);
        let text = int_words(&bytes);
        let lines: Vec<Vec<&str>> = text
            .lines()
            .map(|l| l.split_whitespace().collect())
            .collect();
        assert_eq!(lines[0], ["00000000", "1", "-2", "300", "0"]);
        assert_eq!(lines[1], ["00000010", "7"]);
        assert_eq!(lines[2][..3], ["00000014", "trailing", "bytes"]);
    }

    #[test]
    fn diff_groups_adjacent_offsets_into_runs() {
        let a = [0u8, 1, 2, 3, 4, 5, 6, 7, 8, 9];
        let mut b = a;
        b[1] = 0xAA;
        b[2] = 0xBB;
        b[6..10].copy_from_slice(&[10, 0, 0, 0]);
        let runs = diff_runs(&a, &b);
        assert_eq!(
            runs,
            [
                Run {
                    offset: 1,
                    old: vec![1, 2],
                    new: vec![0xAA, 0xBB]
                },
                Run {
                    offset: 6,
                    old: vec![6, 7, 8, 9],
                    new: vec![10, 0, 0, 0]
                },
            ]
        );
        let report = diff_report(&a, &b);
        assert!(report.contains("2 run(s), 6 differing byte(s)"), "{report}");
        assert!(report.contains("i32 151521030 -> 10"), "{report}");
        assert!(!report.contains("lengths differ"), "{report}");
    }

    #[test]
    fn diff_notes_a_length_difference_and_where_the_streams_part() {
        let a = [1u8, 2, 3, 4];
        let b = [1u8, 2, 9, 4, 5, 6];
        let report = diff_report(&a, &b);
        assert!(
            report.contains("lengths differ by 2; the streams start to differ at offset 0x2 (2)"),
            "{report}"
        );
        assert!(
            report.contains("only in b: 2 byte(s) from offset 0x4"),
            "{report}"
        );
        // An equal prefix parts at the end of the shorter stream.
        let report = diff_report(&[1, 2], &[1, 2, 3]);
        assert!(
            report.contains("start to differ at offset 0x2 (2)"),
            "{report}"
        );
        assert_eq!(diff_runs(&[1, 2], &[1, 2, 3]), []);
    }

    #[test]
    fn a_file_that_is_not_a_save_is_an_error_not_a_panic() {
        let path = std::env::temp_dir().join("show_save_test_not_a_save.sav");
        std::fs::write(&path, b"nope").unwrap();
        let error = load(path.to_str().unwrap()).unwrap_err();
        assert!(error.contains("cannot parse as a native save"), "{error}");
        let _ = std::fs::remove_file(&path);
    }
}
