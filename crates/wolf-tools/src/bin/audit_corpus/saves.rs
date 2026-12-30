//! The saves each game keeps: finding, checking and rendering them.

use crate::{SAVE_BATCH, Settings, number, tool_path};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// One save of a version, kept as its example.
#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct SaveExample {
    /// Below the folder searched, `/`-separated.
    pub(crate) path: String,
    pub(crate) size: u64,
    #[serde(skip)]
    pub(crate) absolute: PathBuf,
}

#[derive(Debug, Clone, Default, serde::Serialize)]
pub(crate) struct SaveVersion {
    pub(crate) count: usize,
    pub(crate) loaded: usize,
    /// The first save of the version that loaded.
    pub(crate) example: Option<SaveExample>,
    /// Up to three saves of the version that did not.
    pub(crate) failures: Vec<Value>,
}

/// The native saves found, by `<container>/<version magic>`.
#[derive(Debug, Clone, Default, serde::Serialize)]
pub(crate) struct SaveReport {
    pub(crate) files: usize,
    pub(crate) versions: BTreeMap<String, SaveVersion>,
}

/// Every `.sav` file at or below `dir`, in name order.
pub(crate) fn find_saves(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(std::fs::DirEntry::file_name);
    for entry in entries {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if kind.is_dir() {
            find_saves(&path, out);
        } else if kind.is_file()
            && path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("sav"))
        {
            out.push(path);
        }
    }
}

/// `path` below the first of `roots` that holds it, `/`-separated.
pub(crate) fn below_roots(path: &Path, roots: &[PathBuf]) -> String {
    let relative = roots
        .iter()
        .find_map(|root| path.strip_prefix(root).ok())
        .unwrap_or(path);
    relative.to_string_lossy().replace('\\', "/")
}

/// Groups the lines `check_saves` printed by save version.
pub(crate) fn summarize_saves(lines: &[Value], roots: &[PathBuf]) -> SaveReport {
    let mut report = SaveReport {
        files: lines.len(),
        ..SaveReport::default()
    };
    for line in lines {
        let text = |key: &str, default: &str| {
            line.get(key).map_or_else(
                || default.to_owned(),
                |v| match v.as_str() {
                    Some(text) => text.to_owned(),
                    None => v.to_string(),
                },
            )
        };
        let key = format!(
            "{}/{}",
            text("container", "unreadable"),
            text("version_magic", "-")
        );
        let entry = report.versions.entry(key).or_default();
        entry.count += 1;
        let file = PathBuf::from(text("file", ""));
        if line.get("ok").and_then(Value::as_bool) == Some(true) {
            entry.loaded += 1;
            if entry.example.is_none() {
                entry.example = Some(SaveExample {
                    path: below_roots(&file, roots),
                    size: number(line, "size"),
                    absolute: file,
                });
            }
        } else if entry.failures.len() < 3 {
            entry.failures.push(serde_json::json!({
                "file": below_roots(&file, roots),
                "error": text("error", "round trip differs"),
            }));
        }
    }
    report
}

/// Loads every `.sav` file under `roots` with `check_saves`.
pub(crate) fn check_saves(settings: &Settings, roots: &[PathBuf]) -> SaveReport {
    let mut files = Vec::new();
    for root in roots {
        find_saves(root, &mut files);
    }
    let mut lines = Vec::new();
    for batch in files.chunks(SAVE_BATCH) {
        let output = Command::new(tool_path(settings, "check_saves"))
            .args(batch)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output();
        if let Ok(output) = output {
            lines.extend(
                String::from_utf8_lossy(&output.stdout)
                    .lines()
                    .filter_map(|line| serde_json::from_str::<Value>(line).ok()),
            );
        }
    }
    summarize_saves(&lines, roots)
}

/// Copies one loadable save of each version into `dir`, named after the version.
pub(crate) fn freeze_saves(report: &SaveReport, dir: &Path) -> Result<usize, String> {
    std::fs::create_dir_all(dir).map_err(|error| format!("{}: {error}", dir.display()))?;
    let mut copied = 0;
    for (key, version) in &report.versions {
        if let Some(example) = &version.example {
            let name = format!("{}.sav", key.replace('/', "_"));
            std::fs::copy(&example.absolute, dir.join(name))
                .map_err(|error| format!("{}: {error}", example.absolute.display()))?;
            copied += 1;
        }
    }
    Ok(copied)
}

/// The one-line summary of the saves.
pub(crate) fn render_saves(report: &SaveReport) -> String {
    let versions: Vec<String> = report
        .versions
        .iter()
        .map(|(key, v)| format!("{key} x{} ({} load)", v.count, v.loaded))
        .collect();
    format!(
        "saves: {} file(s), {}",
        report.files,
        if versions.is_empty() {
            "none".to_owned()
        } else {
            versions.join(", ")
        }
    )
}

// ---------------------------------------------------------------------------
// Output
// ---------------------------------------------------------------------------
