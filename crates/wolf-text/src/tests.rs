use super::*;
use pretty_assertions::assert_eq;
use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

/// Literals a `.slint` file may hold itself: names, key caps and units that read the same in
/// every language.
const NOT_TRANSLATED: &[&str] = &[
    // Names.
    // The languages, each by its own name.
    "English",
    "日本語",
    "EasyWolf UI",
    "EasyWolf",
    "EASYWOLF",
    "WOLF RPG Editor",
    "github.com/Mysterken/EasyWolf",
    "Windows",
    "Linux / Steam Deck",
    "macOS",
    "Android",
    "Web / PWA",
    "SoundFont",
    // Formats and technical terms.
    "ZIP",
    "VRR",
    "VSync / VRR",
    "CRT",
    "LCD",
    // Key caps.
    "[ESC]",
    "[B]",
    "Enter",
    "F2",
    "Del",
    "Ctrl+F",
    "A",
    "B",
    "X",
    "Y",
    "Z",
    "C",
    "Start",
    // Units and factors.
    "x",
    "ms",
    "mm",
    "0.6x",
    "1.5x",
    "1x",
    "2x",
    "3x",
    "4x",
    "10x",
    // A value the host sends, compared and never shown.
    "Archive",
];

fn english() -> Table {
    Table::parse(ENGLISH).expect("the English table")
}

/// The menus' `.slint` files, without the developer HUD, which stays English.
fn menu_sources() -> Vec<(PathBuf, String)> {
    let ui = Path::new(env!("CARGO_MANIFEST_DIR")).join("../wolf-ui/ui");
    let mut found = Vec::new();
    let mut folders = vec![ui];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).expect("the UI folder") {
            let path = entry.expect("an entry").path();
            if path.is_dir() {
                if path.file_name().is_some_and(|name| name != "hud") {
                    folders.push(path);
                }
            } else if path
                .extension()
                .is_some_and(|extension| extension == "slint")
            {
                let source = std::fs::read_to_string(&path).expect("a .slint file");
                found.push((path, source));
            }
        }
    }
    assert!(!found.is_empty());
    found
}

/// The string literals of `source` outside comments and the paths of `import` and `export` lines.
fn literals(source: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut chars = source.chars().peekable();
    let mut line = String::new();
    while let Some(c) = chars.next() {
        match c {
            '/' if chars.peek() == Some(&'/') => {
                for c in chars.by_ref() {
                    if c == '\n' {
                        break;
                    }
                }
                line.clear();
            }
            '/' if chars.peek() == Some(&'*') => {
                let mut last = ' ';
                for c in chars.by_ref() {
                    if last == '*' && c == '/' {
                        break;
                    }
                    last = c;
                }
            }
            '"' => {
                let mut literal = String::new();
                while let Some(c) = chars.next() {
                    match c {
                        '"' => break,
                        '\\' => {
                            literal.push(c);
                            literal.extend(chars.next());
                        }
                        c => literal.push(c),
                    }
                }
                let start = line.trim_start();
                if !["import ", "export ", "} from "]
                    .iter()
                    .any(|path| start.starts_with(path))
                {
                    found.push(literal);
                }
            }
            '\n' => line.clear(),
            c => line.push(c),
        }
    }
    found
}

/// Whether `literal` reads as words: it has a letter once escapes are left out, and is not the
/// commands of a drawn path.
fn is_text(literal: &str) -> bool {
    let mut plain = String::new();
    let mut chars = literal.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            plain.push(c);
        } else if chars.next() == Some('u') {
            chars.by_ref().take_while(|&c| c != '}').for_each(drop);
        }
    }
    let path = plain
        .chars()
        .all(|c| "MmLlHhVvCcSsQqAaZz0123456789 .,-".contains(c))
        && plain.chars().any(|c| c.is_ascii_digit());
    plain.chars().any(char::is_alphabetic) && !path
}

#[test]
fn every_language_has_the_keys_and_placeholders_of_english() {
    let english = english();
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("lang");
    for entry in std::fs::read_dir(folder).expect("the language folder") {
        let path = entry.expect("an entry").path();
        let source = std::fs::read_to_string(&path).expect("a table");
        let table = Table::parse(&source).expect("a table that reads");
        assert_eq!(english.problems(&table), Vec::<String>::new(), "{path:?}");
    }
}

#[test]
fn a_translation_that_differs_from_english_is_reported() {
    let english = Table::parse("[a]\none = \"{n} of {m}\"\ntwo = \"Two\"").unwrap();
    let other = Table::parse("[a]\none = \"{n}\"\nthree = \"3\"").unwrap();
    assert_eq!(
        english.problems(&other),
        [
            "a-one: the placeholders differ",
            "a-two: missing",
            "a-three: not a key of the English table",
        ]
    );
    let reordered = Table::parse("[a]\none = \"{m}: {n}\"\ntwo = \"2\"").unwrap();
    assert_eq!(english.problems(&reordered), Vec::<String>::new());
}

#[test]
fn a_brace_outside_a_placeholder_is_refused() {
    for value in ["{", "}", "{}", "{Name}", "a { b }"] {
        assert!(
            Table::parse(&format!("[a]\nk = \"{value}\"")).is_err(),
            "{value}"
        );
    }
}

#[test]
fn the_global_holds_a_property_or_a_function_for_every_entry() {
    let table =
        Table::parse("[a]\nplain = 'say \"hi\"\\'\nfilled = \"Remove {title} from {title}?\"")
            .unwrap();
    assert_eq!(
        table.slint_global(&Table::parse(JAPANESE).expect("reads")),
        "export global Tr {\n    in property <bool> japanese;\n    public pure function a-filled(title: string) -> string \
         { return \"Remove \" + title + \" from \" + title + \"?\"; }\n    \
         out property <string> a-plain: \"say \\\"hi\\\"\\\\\";\n}\n"
    );
}

/// The functions the workspace's Rust calls: the names after `tr::`.
fn called(folder: &Path, names: &mut BTreeSet<String>) {
    for entry in std::fs::read_dir(folder).expect("a source folder") {
        let path = entry.expect("an entry").path();
        if path.is_dir() {
            called(&path, names);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            let source = std::fs::read_to_string(&path).expect("a source");
            for (at, _) in source.match_indices("tr::") {
                // `str::from` is not a call of ours.
                if source[..at].ends_with(|c: char| c.is_alphanumeric() || c == '_') {
                    continue;
                }
                let rest = &source[at + "tr::".len()..];
                let end = rest
                    .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                    .unwrap_or(rest.len());
                names.insert(rest[..end].to_owned());
            }
        }
    }
}

#[test]
fn every_key_is_used_by_a_menu() {
    let sources = menu_sources();
    let used: BTreeSet<&str> = sources
        .iter()
        .flat_map(|(_, source)| source.split("Tr.").skip(1))
        .map(|rest| {
            let end = rest
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
                .unwrap_or(rest.len());
            &rest[..end]
        })
        .collect();
    let mut names = BTreeSet::new();
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    for entry in std::fs::read_dir(crates).expect("the crates") {
        let entry = entry.expect("a crate");
        let source = entry.path().join("src");
        if entry.file_name() != "wolf-text" && source.is_dir() {
            called(&source, &mut names);
        }
    }
    let in_rust = |key: &str| {
        // A counted pair is called by the name the two share.
        let shared = key
            .strip_suffix("-one")
            .or_else(|| key.strip_suffix("-many"))
            .unwrap_or(key);
        names.contains(&key.replace('-', "_")) || names.contains(&shared.replace('-', "_"))
    };
    // The web page's script names an entry, or the name a counted pair shares.
    let page = web_page();
    let (before, rest) = page.split_once("// text: begin").expect("the block");
    let (_, after) = rest.split_once("// text: end").expect("its end");
    let page = format!("{before}{after}");
    let in_page = |key: &str| {
        let shared = key
            .strip_suffix("-one")
            .or_else(|| key.strip_suffix("-many"))
            .unwrap_or(key);
        page.contains(&format!("\"{key}\"")) || page.contains(&format!("\"{shared}\""))
    };
    let unused: Vec<String> = english()
        .keys()
        .filter(|key| !used.contains(key) && !in_rust(key) && !in_page(key))
        .map(str::to_owned)
        .collect();
    assert_eq!(unused, Vec::<String>::new());
}

#[test]
fn no_menu_holds_text_of_its_own() {
    let mut held = Vec::new();
    for (path, source) in menu_sources() {
        for literal in literals(&source) {
            if is_text(&literal) && !NOT_TRANSLATED.contains(&literal.as_str()) {
                held.push(format!("{}: {literal:?}", path.display()));
            }
        }
    }
    assert!(
        held.is_empty(),
        "text of a menu goes in crates/wolf-text/lang/en.toml and is read from `Tr`; a name, a \
         key cap or a unit goes in NOT_TRANSLATED:\n{}",
        held.join("\n")
    );
}

fn web_page() -> String {
    let page = Path::new(env!("CARGO_MANIFEST_DIR")).join("../wolf-web/index.html");
    std::fs::read_to_string(page)
        .expect("the web page")
        .replace("\r\n", "\n")
}

/// The script's block of one language's words, as `name`.
fn web_words(table: &Table, name: &str) -> String {
    let mut expected = format!("    const {name} = {{\n");
    let mut keys: Vec<&str> = table.keys().filter(|key| key.starts_with("web-")).collect();
    keys.sort_unstable();
    for key in keys {
        let value = table.get(key).expect("an entry");
        let value = value.replace('\\', "\\\\").replace('"', "\\\"");
        let _ = writeln!(expected, "      \"{key}\": \"{value}\",");
    }
    expected.push_str("    };\n");
    expected
}

#[test]
fn the_web_pages_script_holds_the_web_tables_words() {
    let table = english();
    let expected = web_words(&table, "TEXT");
    let japanese = web_words(&Table::parse(JAPANESE).expect("reads"), "TEXT_JA");
    let page = web_page();
    // And the script asks for nothing the block does not hold.
    for (call, one) in [("phrase(\"", false), ("counted(\"", true)] {
        for rest in page.split(call).skip(1) {
            let key = rest.split('"').next().expect("a key");
            let key = if one {
                format!("{key}-one")
            } else {
                key.to_owned()
            };
            assert!(table.get(&key).is_some(), "{key}: not an entry");
        }
    }
    assert!(
        page.contains(&expected),
        "index.html's block between `text: begin` and `text: end` should hold:\n{expected}"
    );
    assert!(
        page.contains(&japanese),
        "index.html's block between `text: begin` and `text: end` should hold:\n{japanese}"
    );
}

#[test]
fn the_web_pages_elements_hold_the_web_tables_words() {
    let table = english();
    let page = web_page();
    let words = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
    // `data-text` names an element's content, `data-text-title` its title, and so on.
    let marks = [
        ("data-text=\"", None),
        ("data-text-title=\"", Some("title")),
        ("data-text-label=\"", Some("aria-label")),
        ("data-text-placeholder=\"", Some("placeholder")),
    ];
    let mut found = 0;
    for (mark, attribute) in marks {
        for (at, _) in page.match_indices(mark) {
            let rest = &page[at + mark.len()..];
            let (key, rest) = rest.split_once('"').expect("a key");
            let shown = match attribute {
                Some(attribute) => rest
                    .split_once(&format!("{attribute}=\""))
                    .and_then(|(_, value)| value.split_once('"')),
                None => rest
                    .split_once('>')
                    .and_then(|(_, content)| content.split_once('<')),
            };
            let shown = shown.expect("its words").0;
            assert_eq!(Some(words(shown).as_str()), table.get(key), "{key}");
            found += 1;
        }
    }
    assert!(found > 0, "the page marks none of its words");
}

#[test]
fn a_word_japanese_lacks_or_leaves_empty_is_english() {
    let english = Table::parse("[a]\none = \"One\"\ntwo = \"Two\"\nsum = \"{n} items\"").unwrap();
    let japanese = Table::parse("[a]\ntwo = \"\"\nsum = \" \"").unwrap();
    let slint = english.slint_global(&japanese);
    assert!(!slint.contains("root.japanese ?"), "{slint}");
    let rust = english.rust_functions(&japanese);
    assert!(!rust.contains("is_japanese"), "{rust}");
}
