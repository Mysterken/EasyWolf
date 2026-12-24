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

/// Marker that exempts its own line and the next one from the wording scan.
const WORDING_OPT_OUT: &str = "<!-- player-only: allow -->";

/// Phrases that deny the action: a text that says the player does not pull
/// files out is not describing a tool that does.
const DISCLAIMERS: [&str; 8] = [
    "without extracting",
    "without unpacking",
    "without decrypting",
    "no tool to extract",
    "does not extract",
    "never extracts",
    "not extract",
    "no decryption",
];

/// Phrases of the installation steps for the release archive of the player
/// itself: the player's own download is unzipped, not a game's data.
const INSTALL_CONTEXT: [&str; 3] = ["extract and drop", "easywolf-windows", "wolf-desktop.exe"];

/// The words from `wording()` that `content` uses to claim the player takes
/// files out of a game, as `line N: word`. Disclaimers, installation steps
/// for the release archive (for the extraction word only) and lines marked
/// with the opt-out comment, on the line or the line before, are skipped.
fn affirmative_claims(content: &str) -> Vec<String> {
    let lines: Vec<String> = content.lines().map(str::to_ascii_lowercase).collect();
    let extraction = wording()[2].clone();
    let mut found = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        let opted_out = line.contains(WORDING_OPT_OUT)
            || index
                .checked_sub(1)
                .is_some_and(|before| lines[before].contains(WORDING_OPT_OUT));
        if opted_out || DISCLAIMERS.iter().any(|phrase| line.contains(phrase)) {
            continue;
        }
        let installing = INSTALL_CONTEXT.iter().any(|phrase| line.contains(phrase));
        for word in wording() {
            if line.contains(word.as_str()) && !(installing && word == extraction) {
                found.push(format!("line {}: {word}", index + 1));
            }
        }
    }
    found
}

#[test]
fn the_public_texts_describe_a_player() {
    let root = workspace_root();
    let texts = [
        "README.md",
        "RELEASE_NOTES_v0.1.0.md",
        "CONTRIBUTING.md",
        "justfile",
        "crates/wolf-web/index.html",
    ];
    let mut offenders = Vec::new();
    for text in texts {
        let content =
            fs::read_to_string(root.join(text)).unwrap_or_else(|error| panic!("{text}: {error}"));
        for claim in affirmative_claims(&content) {
            offenders.push(format!("{text}: {claim}"));
        }
    }
    let issue_templates = root.join(".github/ISSUE_TEMPLATE");
    let mut templates = Vec::new();
    files_below(&issue_templates, &mut templates);
    assert!(!templates.is_empty(), "the issue templates are missing");
    for template in templates {
        let content = fs::read_to_string(&template).unwrap_or_default();
        for claim in affirmative_claims(&content) {
            offenders.push(format!("{}: {claim}", template.display()));
        }
    }
    assert!(offenders.is_empty(), "player wording broken: {offenders:?}");
    assert!(root.join("LEGAL.md").is_file(), "LEGAL.md is missing");
}

#[test]
fn the_wording_scan_tells_claims_from_disclaimers() {
    for claim in [
        "Extract game archives",
        "Decrypt .wolf files",
        "Unpack the data folder",
        "Extract and drop it, then decrypt the archive",
    ] {
        assert!(!affirmative_claims(claim).is_empty(), "missed: {claim}");
    }
    for allowed in [
        "Open games from archives without extracting files",
        "EasyWolf includes no tool to extract a game's contents.",
        "Extract and drop your game folder onto wolf-desktop.exe",
        "Extract easywolf-windows.zip anywhere",
        "<!-- player-only: allow --> Extract the sample",
    ] {
        assert!(affirmative_claims(allowed).is_empty(), "flagged: {allowed}");
    }
    let marked = "<!-- player-only: allow -->\nExtract the sample";
    assert!(affirmative_claims(marked).is_empty());
    assert_eq!(affirmative_claims("ok\nExtract it"), ["line 2: extract"]);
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

/// The files git tracks under `dirs`, or `None` when the tree is not a git
/// checkout at all (a source archive has no `.git`). Files kept beside the
/// checkout but outside the repository are not part of the published tree.
///
/// Inside a checkout, a `git` that cannot be run or that fails is an error
/// of the environment, not a reason to scan the disk: a directory walk also
/// sees untracked files, so the scans would report files nobody publishes.
/// (A `PATH` with an unbalanced double quote makes the entries after it
/// unreadable, which hides `git` on some Windows machines.)
fn tracked_files(root: &Path, dirs: &[&str]) -> Option<Vec<PathBuf>> {
    if !root.join(".git").exists() {
        return None;
    }
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["ls-files", "-z", "--"])
        .args(dirs)
        .output()
        .unwrap_or_else(|error| {
            panic!(
                "cannot run `git` to list the tracked files ({error}); check that git is on \
                 PATH and that no PATH entry holds a stray double quote"
            )
        });
    assert!(
        output.status.success(),
        "`git ls-files` failed in {}: {}",
        root.display(),
        String::from_utf8_lossy(&output.stderr)
    );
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
/// (the official samples `sample_ja` / `sample_en` and their `_raw` copies
/// among them) are not titles; neither are names too short to tell from
/// other words, or plain English words.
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
                || name.starts_with("sample_")
                || name.starts_with('v') && name[1..].starts_with(|c: char| c.is_ascii_digit())
                || matches!(
                    name.as_str(),
                    "sample"
                        | "atlas_check"
                        | "era_saves"
                        | "fixtures"
                        | "owner_saves"
                        | "woditor_games"
                        | "woditor_versions"
                        | "typography_calibration"
                        | "woditor_encryption"
                );
            let title = letters_and_digits(&name);
            // Ordinary words in code: a variable name, and `get("mouse_..")`.
            let word = matches!(title.as_str(), "siblings" | "getmouse");
            if !role && !word && title.len() >= 6 && !titles.contains(&title) {
                titles.push(title);
            }
        }
    }
    titles
}

/// The public benchmark pages and their data name the one freeware release
/// that was measured.
const BENCHMARK_FILES: [&str; 5] = [
    "docs/public/benchmarks.md",
    "docs/public/data/benchmark_results.json",
    "docs/public/explanation/bench_summary.md",
    "docs/public/explanation/bench_memory.md",
    "docs/public/explanation/bench_saves.md",
];

/// That release's title, spelled backwards so that this file does not name it.
const BENCHMARKED_TITLE_REVERSED: &str = "rehtafdam";

/// Reference games are named by format (`v200`, `v300_utf8`), never by title:
/// the repository says what the player reads, not which games it was tried on.
/// Runs only where the games are kept (`.targets/`), as the titles come from
/// there.
#[test]
fn the_sources_name_no_game_title() {
    let root = workspace_root();
    let titles = local_game_titles(&root);
    // The vendored `third_party/` crates are not the project's sources.
    let Some(files) = tracked_files(&root, &[".", ":(exclude)third_party"]) else {
        return;
    };
    let benchmarked: String = BENCHMARKED_TITLE_REVERSED.chars().rev().collect();
    let mut offenders = Vec::new();
    for path in files {
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        let text = letters_and_digits(&text);
        let benchmark_file = BENCHMARK_FILES.iter().any(|file| path == root.join(file));
        for title in &titles {
            let allowed = benchmark_file && *title == benchmarked;
            if !allowed && text.contains(title.as_str()) {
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

// ---------------------------------------------------------------------------
// The player-only archive and refusal texts (Scenario 1): the `.wolfx` rule has
// two branches, the opt-out list holds hashes only, and the repository ships
// no key file.
// ---------------------------------------------------------------------------

/// `text` with the markup that breaks up a phrase (backticks, emphasis stars)
/// removed and every run of whitespace, including the line breaks of a wrapped
/// paragraph and a CRLF, made one space.
fn flattened(text: &str) -> String {
    let plain: String = text.chars().filter(|c| !matches!(c, '`' | '*')).collect();
    plain.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `LEGAL.md` and every Markdown source below `docs/public/` (the generated
/// `book/` output is left out), as `(path, text)`.
fn public_markdown(root: &Path) -> Vec<(PathBuf, String)> {
    let mut paths = vec![root.join("LEGAL.md")];
    let public = root.join("docs/public");
    let generated = public.join("book");
    let mut below = Vec::new();
    files_below(&public, &mut below);
    paths.extend(below.into_iter().filter(|path| {
        path.extension().is_some_and(|ext| ext == "md") && !path.starts_with(&generated)
    }));
    paths
        .into_iter()
        .map(|path| {
            let text = fs::read_to_string(&path)
                .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
            (path, text)
        })
        .collect()
}

/// Phrasings that say every `.wolfx` file is passed over. The rule has two
/// branches (a keyless wrapped font is decoded in memory, any other `.wolfx`
/// stops the game), so none of them is true. Compared in lower case on [`flattened`] text.
const BLANKET_WOLFX_PHRASES: [&str; 6] = [
    "individually protected .wolfx files are skipped",
    ".wolfx files are skipped",
    "wolfx files are skipped",
    "skips .wolfx",
    "skipped .wolfx",
    "skips wolfx",
];

fn blanket_wolfx_phrases(text: &str) -> Vec<&'static str> {
    let flat = flattened(text).to_ascii_lowercase();
    BLANKET_WOLFX_PHRASES
        .into_iter()
        .filter(|phrase| flat.contains(phrase))
        .collect()
}

#[test]
fn the_blanket_wolfx_scan_catches_the_old_wording() {
    assert!(
        !blanket_wolfx_phrases("Individually protected `.wolfx` files are skipped.").is_empty()
    );
    assert!(
        !blanket_wolfx_phrases("Individually protected\r\n`.WOLFX` files are\r\nskipped.")
            .is_empty()
    );
    assert!(!blanket_wolfx_phrases("The loader skips `.wolfx` entries").is_empty());
    assert!(
        blanket_wolfx_phrases(
            "A wrapped font (`.ttf.wolfx`) is decoded in memory; any other `.wolfx` file stops the game."
        )
        .is_empty()
    );
}

#[test]
fn the_public_texts_do_not_say_wolfx_files_are_skipped() {
    let mut offenders = Vec::new();
    for (path, text) in public_markdown(&workspace_root()) {
        for phrase in blanket_wolfx_phrases(&text) {
            offenders.push(format!("{}: {phrase}", path.display()));
        }
    }
    assert!(
        offenders.is_empty(),
        "a `.wolfx` file is not skipped: a keyless wrapped font is decoded in memory, any other stops the game: {offenders:?}"
    );
}

#[test]
fn the_legal_notes_keep_the_scenario_one_wording() {
    let legal =
        flattened(&fs::read_to_string(workspace_root().join("LEGAL.md")).expect("LEGAL.md"));
    for needle in [
        "It ships no keys or passphrases chosen by a game's creator.",
        "WOLF RPG Editor Pro protection",
        "EasyWolf contains no Pro decryption or bypass logic",
        // The font exception.
        "Exception for keyless wrapped .wolfx font files:",
        ".ttf.wolfx, .otf.wolfx, .ttc.wolfx",
        "decodes it strictly in volatile memory (RAM)",
        "without extracting or writing font files to disk",
        "falls back to an open-source font when disabled (--no-default-features) or invalid",
        "Any keyed .wolfx file or any other .wolfx asset remains strictly refused.",
        // The opt-out list is a list of hashes.
        "the cryptographic hash (SHA-256) of the game's identifier",
        "The developer of this game has asked that it not be played with EasyWolf.",
    ] {
        assert!(legal.contains(needle), "LEGAL.md lost: {needle}");
    }
}

#[test]
fn the_opt_out_list_holds_hashes_and_no_titles() {
    let source = fs::read_to_string(workspace_root().join("crates/wolf-host/src/opt_out.rs"))
        .expect("opt_out.rs");
    for field in ["title_sha256", "game_dat_sha256"] {
        assert!(source.contains(field), "the opt-out list lost `{field}`");
    }
    for plaintext in ["pub title:", "pub fingerprint"] {
        assert!(
            !source.contains(plaintext),
            "the opt-out list has a readable field: `{plaintext}`"
        );
    }
}

/// Whether a file name is that of a key file in any spelling: `keys.toml`,
/// `custom_keys.toml`, `keys.toml.sample`, `keys.toml.example`.
fn is_key_file_name(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.ends_with("keys.toml") || name.contains("keys.toml.")
}

/// The longest run of hexadecimal digits in `text`.
fn longest_hex_run(text: &str) -> usize {
    let mut longest = 0;
    let mut run = 0;
    for c in text.chars() {
        if c.is_ascii_hexdigit() {
            run += 1;
            longest = longest.max(run);
        } else {
            run = 0;
        }
    }
    longest
}

#[test]
fn the_key_file_detector_flags_what_it_should() {
    for bad in [
        "keys.toml",
        "Keys.TOML",
        "my_keys.toml",
        "keys.toml.sample",
        "keys.toml.example",
    ] {
        assert!(is_key_file_name(bad), "{bad}");
    }
    for fine in [
        "Cargo.toml",
        "book.toml",
        "key_config.rs",
        "keys.md",
        "monkeys.txt",
    ] {
        assert!(!is_key_file_name(fine), "{fine}");
    }
    assert_eq!(longest_hex_run("no hex here, xyz"), 1);
    assert_eq!(longest_hex_run("abc 0123456789abcdef-g"), 16);
}

/// The repository ships no key file: not tracked, not lying in the tree, and
/// no `.toml` of the public docs carries a long run of hexadecimal digits. The
/// optional `keys.toml` of the player is something its user writes, and the
/// docs show its syntax inline with placeholder bytes only.
#[test]
fn the_repository_ships_no_key_file() {
    let root = workspace_root();
    let mut offenders = Vec::new();
    let tracked = tracked_files(&root, &[]);
    let mut on_disk = Vec::new();
    files_below(&root, &mut on_disk);
    for path in tracked.unwrap_or_default().into_iter().chain(on_disk) {
        let named = path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(is_key_file_name);
        if named {
            offenders.push(path.display().to_string());
        }
    }
    offenders.sort();
    offenders.dedup();
    assert!(
        offenders.is_empty(),
        "the repository must not hold a key file (remove it, or keep it outside the tree): {offenders:?}"
    );

    let mut docs = Vec::new();
    files_below(&root.join("docs/public"), &mut docs);
    for path in docs {
        if path.extension().is_some_and(|ext| ext == "toml") {
            let text = fs::read_to_string(&path).unwrap_or_default();
            assert!(
                longest_hex_run(&text) < 16,
                "{} holds a long hexadecimal run",
                path.display()
            );
        }
    }
}

/// The fenced code blocks of a Markdown text with their language, as
/// `(language, first line number, lines)`. A fence may be indented (inside a
/// list item).
fn fenced_blocks(text: &str) -> Vec<(String, usize, Vec<String>)> {
    let mut blocks = Vec::new();
    let mut open: Option<(String, usize, Vec<String>)> = None;
    for (index, line) in text.lines().enumerate() {
        let trimmed = line.trim_start();
        if let Some(info) = trimmed.strip_prefix("```") {
            match open.take() {
                Some(block) => blocks.push(block),
                None => {
                    let language = info.split_whitespace().next().unwrap_or_default();
                    open = Some((language.to_ascii_lowercase(), index + 2, Vec::new()));
                }
            }
        } else if let Some((_, _, lines)) = open.as_mut() {
            lines.push(line.to_owned());
        }
    }
    blocks
}

/// The bytes a hexadecimal string spells, as the keys file reads it: byte pairs,
/// with spaces, colons and `0x` prefixes between them ignored. `None` when the
/// text is not made of byte pairs.
fn hex_bytes(text: &str) -> Option<Vec<u8>> {
    let digits: String = text
        .replace("0x", "")
        .replace("0X", "")
        .chars()
        .filter(|c| !c.is_whitespace() && *c != ':')
        .collect();
    if digits.is_empty()
        || !digits.len().is_multiple_of(2)
        || !digits.chars().all(|c| c.is_ascii_hexdigit())
    {
        return None;
    }
    (0..digits.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&digits[at..at + 2], 16).ok())
        .collect()
}

/// A placeholder: at most 8 bytes that are either ascending from zero
/// (`00 01 02 03`) or all the same byte (`AA AA AA`). Anything else could be
/// somebody's real key, and the docs never show one.
fn is_placeholder(bytes: &[u8]) -> bool {
    bytes.len() <= 8
        && (bytes
            .iter()
            .enumerate()
            .all(|(at, byte)| usize::from(*byte) == at)
            || bytes.windows(2).all(|pair| pair[0] == pair[1]))
}

/// The quoted strings of a line, without the quotes. A `#` comment is skipped.
fn quoted_strings(line: &str) -> Vec<&str> {
    if line.trim_start().starts_with('#') {
        return Vec::new();
    }
    line.split('"').skip(1).step_by(2).collect()
}

#[test]
fn the_placeholder_check_tells_dummy_bytes_from_keys() {
    for dummy in [
        "00 01 02 03",
        "00:01:02",
        "0x000102",
        "0x00 0x01",
        "AA AA AA",
        "11",
        "00",
    ] {
        let bytes = hex_bytes(dummy).expect(dummy);
        assert!(is_placeholder(&bytes), "{dummy}");
    }
    for real in [
        "4C 5D 17 0D",
        "00 01 02 03 04 05 06 07 08",
        "01 02 03",
        "AA BB CC",
        "0001020304050607080910111213141516171819",
    ] {
        let bytes = hex_bytes(real).expect(real);
        assert!(!is_placeholder(&bytes), "{real}");
    }
    assert_eq!(hex_bytes("EasyWolf"), None);
    assert_eq!(hex_bytes("abc"), None);
    assert_eq!(hex_bytes(""), None);
    assert_eq!(
        quoted_strings(r#"v8 = ["00 01", "02"] # "x""#),
        ["00 01", "02", "x"]
    );
    assert!(quoted_strings(r##"# a = "00 01""##).is_empty());
    let blocks = fenced_blocks("a\n```toml\nx = \"00\"\n```\n- item\n  ```bash\n  ls\n  ```\n");
    assert_eq!(blocks.len(), 2);
    assert_eq!(blocks[0].0, "toml");
    assert_eq!(blocks[0].2, ["x = \"00\""]);
    assert_eq!(blocks[1].0, "bash");
}

/// Every quoted hexadecimal string in a `toml` fence of the public docs (the
/// `keys.toml` examples) is placeholder bytes: at most 8 bytes, ascending from
/// `00` or all the same. The check is deliberately strict; an example that needs
/// a longer value describes its length in prose instead.
#[test]
fn the_keys_file_examples_hold_placeholder_bytes_only() {
    let mut offenders = Vec::new();
    let mut examples = 0;
    for (path, text) in public_markdown(&workspace_root()) {
        for (language, first_line, lines) in fenced_blocks(&text) {
            if language != "toml" {
                continue;
            }
            // The quoted byte strings of the block, with their line.
            let byte_strings = lines.iter().enumerate().flat_map(|(offset, line)| {
                quoted_strings(line)
                    .into_iter()
                    .filter_map(hex_bytes)
                    .map(move |bytes| (offset, bytes))
            });
            for (offset, bytes) in byte_strings {
                examples += 1;
                if !is_placeholder(&bytes) {
                    offenders.push(format!("{}:{}", path.display(), first_line + offset));
                }
            }
        }
    }
    assert!(
        offenders.is_empty(),
        "a keys.toml example holds more than placeholder bytes: {offenders:?}"
    );
    assert!(examples > 0, "the docs no longer show a keys.toml example");
}
