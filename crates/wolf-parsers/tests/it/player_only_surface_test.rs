//! Policy guard (R2): no example, binary target or command-line flag of the
//! workspace is named for pulling files out of a game's data. The archive
//! reader is for playing games, so a tool that lists and writes the files of
//! an archive has no place in the tree, under any name.

use std::fs;
use std::path::{Path, PathBuf};

/// The words a tool name or flag must not contain: they name tools that
/// write game files out. Built from pieces so that
/// this file does not trip the scan of itself.
fn forbidden() -> [String; 3] {
    [["un", "pack"], ["ex", "tract"], ["du", "mp"]].map(|parts| parts.concat())
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Flags of third-party build tools that CI runs; they act on the tool's own
/// `AppImage`, not on game data.
const EXTERNAL_FLAGS: [&str; 1] = ["appimage-extract-and-run"];

fn is_forbidden(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    forbidden().iter().any(|word| name.contains(word.as_str()))
}

/// Every `--flag` spelled in `text`.
fn flags(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find("--") {
        let tail = &rest[at + 2..];
        let end = tail
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
            .unwrap_or(tail.len());
        if end > 0 {
            found.push(tail[..end].to_owned());
        }
        rest = &tail[end..];
    }
    found
}

/// The `name = "..."` of every `[[bin]]` and `[[example]]` table of a manifest,
/// plus the package name when the package has a `src/main.rs` binary.
fn manifest_targets(manifest: &str, has_main: bool) -> Vec<String> {
    let mut names = Vec::new();
    let mut in_target = false;
    let mut in_package = false;
    for line in manifest.lines().map(str::trim) {
        if line.starts_with('[') {
            in_target = line == "[[bin]]" || line == "[[example]]";
            in_package = line == "[package]";
        } else if let Some(value) = line.strip_prefix("name") {
            let value = value.trim_start().trim_start_matches('=').trim();
            let value = value.trim_matches('"').to_owned();
            if in_target || (in_package && has_main) {
                names.push(value);
            }
        }
    }
    names
}

fn files_below(dir: &Path, found: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let skip = path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| {
                matches!(
                    name,
                    "target" | "pkg" | "dist" | "node_modules" | "__pycache__" | ".git"
                ) || name.starts_with(".targets")
            });
        if skip {
            continue;
        }
        if path.is_dir() {
            files_below(&path, found);
        } else {
            found.push(path);
        }
    }
}

#[test]
fn the_detector_flags_what_it_should() {
    for bad in ["unpack_wolf", "Extract-All", "hex_dump", "dump"] {
        assert!(is_forbidden(bad), "{bad}");
    }
    for fine in ["show_save", "golden_compare", "render_map", "wolf-desktop"] {
        assert!(!is_forbidden(fine), "{fine}");
    }
    assert_eq!(flags("run --ints --out PATH -- x"), ["ints", "out"]);
    let manifest =
        "[package]\nname = \"tool\"\n[[example]]\nname = \"unp\"\n[dependencies]\nname = \"x\"\n";
    assert_eq!(manifest_targets(manifest, true), ["tool", "unp"]);
    assert_eq!(manifest_targets(manifest, false), ["unp"]);
}

#[test]
fn no_example_or_binary_is_named_for_pulling_files_out() {
    let crates = workspace_root().join("crates");
    let mut offenders = Vec::new();
    for krate in fs::read_dir(&crates).expect("crates dir").flatten() {
        let dir = krate.path();
        let has_main = dir.join("src/main.rs").is_file();
        if let Ok(manifest) = fs::read_to_string(dir.join("Cargo.toml")) {
            offenders.extend(
                manifest_targets(&manifest, has_main)
                    .into_iter()
                    .filter(|name| is_forbidden(name)),
            );
        }
        // Targets found by the file layout: examples/NAME.rs, examples/NAME/,
        // src/bin/NAME.rs.
        for layout in ["examples", "src/bin"] {
            let Ok(entries) = fs::read_dir(dir.join(layout)) else {
                continue;
            };
            for entry in entries.flatten() {
                let stem = entry.path();
                let stem = stem
                    .file_stem()
                    .and_then(|name| name.to_str())
                    .unwrap_or_default()
                    .to_owned();
                if is_forbidden(&stem) {
                    offenders.push(format!("{layout}/{stem}"));
                }
            }
        }
    }
    assert!(
        offenders.is_empty(),
        "targets named for pulling files out: {offenders:?}"
    );
}

#[test]
fn no_command_line_flag_is_named_for_pulling_files_out() {
    let root = workspace_root();
    let mut files = Vec::new();
    for dir in ["crates", "tools", ".github"] {
        files_below(&root.join(dir), &mut files);
    }
    files.push(root.join("justfile"));
    let this = Path::new(file!()).file_name().map(ToOwned::to_owned);
    let mut offenders = Vec::new();
    for path in files {
        let scanned = matches!(
            path.extension().and_then(|ext| ext.to_str()),
            Some("rs" | "py" | "yml" | "yaml" | "toml" | "sh" | "js")
        ) || path.file_name().is_some_and(|name| name == "justfile");
        if !scanned || path.file_name().map(ToOwned::to_owned) == this {
            continue;
        }
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        let named = flags(&text)
            .into_iter()
            .filter(|flag| is_forbidden(flag) && !EXTERNAL_FLAGS.contains(&flag.as_str()));
        for flag in named {
            offenders.push(format!("{}: --{flag}", path.display()));
        }
    }
    assert!(
        offenders.is_empty(),
        "flags named for pulling files out: {offenders:?}"
    );
}

/// The words the public texts do not use to describe the player (R5): it
/// plays games, it does not take them apart. `LEGAL.md` is left out: it says
/// what the player does not do.
fn wording() -> [String; 3] {
    [["de", "crypt"], ["un", "pack"], ["ex", "tract"]].map(|parts| parts.concat())
}

#[test]
fn the_public_texts_describe_a_player() {
    let root = workspace_root();
    let texts = [
        "README.md",
        "RELEASE_NOTES_v0.1.0-alpha.md",
        "CONTRIBUTING.md",
        "justfile",
        "crates/wolf-web/index.html",
        "tools/zip_game.py",
        "tools/build_fixtures.py",
    ];
    let mut offenders = Vec::new();
    for text in texts {
        let content = fs::read_to_string(root.join(text))
            .unwrap_or_else(|error| panic!("{text}: {error}"))
            .to_ascii_lowercase();
        for word in wording() {
            if content.contains(word.as_str()) {
                offenders.push(format!("{text}: {word}"));
            }
        }
    }
    let issue_templates = root.join(".github/ISSUE_TEMPLATE");
    let mut templates = Vec::new();
    files_below(&issue_templates, &mut templates);
    assert!(!templates.is_empty(), "the issue templates are missing");
    for template in templates {
        let content = fs::read_to_string(&template)
            .unwrap_or_default()
            .to_ascii_lowercase();
        for word in wording() {
            if content.contains(word.as_str()) {
                offenders.push(format!("{}: {word}", template.display()));
            }
        }
    }
    assert!(offenders.is_empty(), "player wording broken: {offenders:?}");
    assert!(root.join("LEGAL.md").is_file(), "LEGAL.md is missing");
}

/// Hex numbers of address width in the confirmed executables' code, data and
/// heap ranges that are values, not addresses: command headers, a 24-bit
/// sample bound and a color.
const NOT_ADDRESSES: [u64; 4] = [0x98_2000, 0x99_2000, 0x80_0000, 0x64_6464];

/// The `0x` numbers of six to eight digits in `line` that fall where the
/// confirmed executables keep their code, data and heap.
fn executable_addresses(line: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut rest = line;
    while let Some(at) = rest.find("0x") {
        let tail = &rest[at + 2..];
        let end = tail
            .find(|c: char| !c.is_ascii_hexdigit())
            .unwrap_or(tail.len());
        let word_ends = !tail[end..].starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_');
        if (6..=8).contains(&end) && word_ends {
            let value = u64::from_str_radix(&tail[..end], 16).unwrap_or(0);
            let image = (0x40_1000..0xF6_0000).contains(&value)
                || (0x130_0000..0x150_0000).contains(&value);
            if image && !NOT_ADDRESSES.contains(&value) {
                found.push(format!("0x{}", &tail[..end]));
            }
        }
        rest = &tail[end..];
    }
    found
}

/// The files git tracks under `dirs`, or `None` outside a git checkout.
/// Files kept beside the checkout but outside the repository are not part
/// of the published tree.
fn tracked_files(root: &Path, dirs: &[&str]) -> Option<Vec<PathBuf>> {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["ls-files", "-z", "--"])
        .args(dirs)
        .output()
        .ok()
        .filter(|output| output.status.success())?;
    let listed = String::from_utf8(output.stdout).ok()?;
    Some(
        listed
            .split('\0')
            .filter(|name| !name.is_empty())
            .map(|name| root.join(name))
            .collect(),
    )
}

#[test]
fn the_sources_cite_no_executable_addresses() {
    let root = workspace_root();
    let dirs = ["crates", "tools", ".github", "justfile"];
    let files = tracked_files(&root, &dirs).unwrap_or_else(|| {
        let mut files = Vec::new();
        for dir in &dirs[..3] {
            files_below(&root.join(dir), &mut files);
        }
        files.push(root.join("justfile"));
        files
    });
    let this = Path::new(file!()).file_name().map(ToOwned::to_owned);
    let mut offenders = Vec::new();
    for path in files {
        let scanned = matches!(
            path.extension().and_then(|ext| ext.to_str()),
            Some("rs" | "py" | "js" | "toml" | "html" | "md" | "yml" | "yaml" | "sh" | "ps1")
        ) || path.file_name().is_some_and(|name| name == "justfile");
        // The boundary linter has a rule against addresses of this kind, and its tests feed that
        // rule sample ones: they are the rule's fixtures, not citations.
        let lints_addresses = path
            .file_name()
            .is_some_and(|name| name == "lint_boundaries.py" || name == "test_lint_boundaries.py");
        if !scanned || lints_addresses || path.file_name().map(ToOwned::to_owned) == this {
            continue;
        }
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        for (number, line) in text.lines().enumerate() {
            for address in executable_addresses(line) {
                offenders.push(format!("{}:{}: {address}", path.display(), number + 1));
            }
        }
    }
    assert!(
        offenders.is_empty(),
        "values that look like load addresses: {offenders:?}"
    );
}

/// A name with its letters and digits only, in lower case: `"Some Game"`,
/// `some_game` and a title broken over two comment lines compare equal.
fn letters_and_digits(text: &str) -> String {
    text.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// The titles of the games kept in `.targets/` (its folders, those of
/// `woditor_games/` and `owner_saves/`), taken from the folder names so that
/// no title is written in the repository. Folders named by format or role
/// are not titles; neither are names too short to tell from other words, or
/// plain English words.
fn local_game_titles(root: &Path) -> Vec<String> {
    let targets = root.join(".targets");
    let mut titles = Vec::new();
    for dir in [
        targets.clone(),
        targets.join("woditor_games"),
        targets.join("owner_saves"),
    ] {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            if !entry.path().is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let role = name.starts_with("wolf_game")
                || name.starts_with('v') && name[1..].starts_with(|c: char| c.is_ascii_digit())
                || matches!(
                    name.as_str(),
                    "sample"
                        | "atlas_check"
                        | "owner_saves"
                        | "woditor_games"
                        | "pre_rename_backup"
                        | "typography_calibration"
                        | "fixtures"
                        | "woditor_encryption"
                );
            let title = letters_and_digits(&name);
            let word = matches!(title.as_str(), "siblings" | "pedestal");
            if !role && !word && title.len() >= 6 && !titles.contains(&title) {
                titles.push(title);
            }
        }
    }
    titles
}

/// Reference games are named by format (`v200`, `v300_utf8`), never by title:
/// the repository says what the player reads, not which games it was tried on.
/// Runs only where the games are kept (`.targets/`), as the titles come from
/// there.
#[test]
fn the_sources_name_no_game_title() {
    let root = workspace_root();
    let titles = local_game_titles(&root);
    let Some(files) = tracked_files(&root, &[]) else {
        return;
    };
    let mut offenders = Vec::new();
    for path in files {
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        let text = letters_and_digits(&text);
        for title in &titles {
            if text.contains(title.as_str()) {
                offenders.push(format!("{}: {title}", path.display()));
            }
        }
    }
    assert!(
        offenders.is_empty(),
        "game titles in the sources: {offenders:?}"
    );
}

#[test]
fn the_address_scan_tells_addresses_from_values() {
    assert_eq!(
        executable_addresses("the map update (`0x9d8e00`)"),
        ["0x9d8e00"]
    );
    assert_eq!(
        executable_addresses("a global at 0x13de7e8."),
        ["0x13de7e8"]
    );
    assert!(executable_addresses("tone `0x281E1E`, header 0x982000").is_empty());
    assert!(executable_addresses("0x00FF_0000 and 0x0196C896").is_empty());
}

#[test]
fn no_crate_of_the_workspace_is_published() {
    let crates = workspace_root().join("crates");
    let mut manifests = 0;
    for entry in fs::read_dir(&crates).unwrap().flatten() {
        let Ok(manifest) = fs::read_to_string(entry.path().join("Cargo.toml")) else {
            continue;
        };
        manifests += 1;
        assert!(
            manifest
                .lines()
                .any(|line| line.trim() == "publish = false"),
            "{} can be published to a registry",
            entry.path().display()
        );
    }
    assert!(manifests >= 7, "the workspace crates were not found");
}
