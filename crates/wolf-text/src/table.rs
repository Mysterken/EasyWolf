//! Reading a table, and writing what the programs read it through.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

/// The name of the Slint global holding the text.
pub const GLOBAL: &str = "Tr";

/// The entries of one language, by key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Table(BTreeMap<String, String>);

impl Table {
    /// Reads a table.
    ///
    /// # Errors
    ///
    /// If `source` is not TOML made of sections of strings, or a placeholder is not a name
    /// between braces.
    pub fn parse(source: &str) -> Result<Self, String> {
        let sections: BTreeMap<String, BTreeMap<String, String>> =
            toml::from_str(source).map_err(|error| error.to_string())?;
        let mut entries = BTreeMap::new();
        for (section, names) in sections {
            for (name, value) in names {
                let key = format!("{section}-{name}");
                pieces(&value).map_err(|error| format!("{key}: {error}"))?;
                if entries.insert(key.clone(), value).is_some() {
                    return Err(format!("{key}: two entries give this key"));
                }
            }
        }
        Ok(Self(entries))
    }

    /// The keys, in order.
    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.0.keys().map(String::as_str)
    }

    /// The text of `key`.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&str> {
        self.0.get(key).map(String::as_str)
    }

    /// The text of `key` where the table has words for it: an entry left empty counts as none, so
    /// that the English shows and never an empty label.
    fn said(&self, key: &str) -> Option<&str> {
        self.get(key).filter(|text| !text.trim().is_empty())
    }

    /// What is wrong with `other` as a translation of this table: a key it lacks, a key this one
    /// does not have, or placeholders that are not the same.
    #[must_use]
    pub fn problems(&self, other: &Self) -> Vec<String> {
        let mut problems = Vec::new();
        for (key, value) in &self.0 {
            match other.0.get(key) {
                None => problems.push(format!("{key}: missing")),
                Some(translated) if names(value) != names(translated) => {
                    problems.push(format!("{key}: the placeholders differ"));
                }
                Some(_) => {}
            }
        }
        for key in other.0.keys().filter(|key| !self.0.contains_key(*key)) {
            problems.push(format!("{key}: not a key of the English table"));
        }
        problems
    }

    /// The `.slint` source of the global [`GLOBAL`]: a property for every entry, and for one with
    /// placeholders a function that takes a string for each, in the order this table first names
    /// them. Its `japanese` property picks the text of `japanese`.
    #[must_use]
    pub fn slint_global(&self, japanese: &Self) -> String {
        let mut out = format!("export global {GLOBAL} {{\n    in property <bool> japanese;\n");
        // The web page's words are its own: the menus never read them.
        for (key, value) in self.0.iter().filter(|(key, _)| !key.starts_with("web-")) {
            let parameters = names_in_order(&pieces(value).unwrap_or_default());
            let english = expression(value);
            let text = match japanese.said(key).map(expression) {
                Some(japanese) if japanese != english => {
                    format!("root.japanese ? {japanese} : {english}")
                }
                _ => english,
            };
            if parameters.is_empty() {
                let _ = writeln!(out, "    out property <string> {key}: {text};");
            } else {
                let parameters: Vec<String> = parameters
                    .iter()
                    .map(|name| format!("{name}: string"))
                    .collect();
                let _ = writeln!(
                    out,
                    "    public pure function {key}({}) -> string {{ return {text}; }}",
                    parameters.join(", ")
                );
            }
        }
        out.push_str("}\n");
        out
    }
}

impl Table {
    /// The Rust source of a function for every entry, named as its key with `_` for `-`: one
    /// with placeholders takes a value for each, in the order this table first names them, and
    /// each gives the text of `japanese` while `is_japanese()`. A
    /// pair of entries `x-one` and `x-many` also has a function `x(count)` that picks one.
    #[must_use]
    pub fn rust_functions(&self, japanese: &Self) -> String {
        let mut out = String::new();
        for (key, value) in &self.0 {
            let pieces = pieces(value).unwrap_or_default();
            let name = function(key);
            let parameters = names_in_order(&pieces);
            let _ = writeln!(out, "/// {}", value.replace('\n', " "));
            let japanese = japanese.said(key).unwrap_or(value);
            if parameters.is_empty() {
                let text = if japanese == value {
                    format!("{value:?}")
                } else {
                    format!("if is_japanese() {{ {japanese:?} }} else {{ {value:?} }}")
                };
                let _ = writeln!(
                    out,
                    "#[must_use]\npub fn {name}() -> &'static str {{ {text} }}"
                );
            } else {
                let arguments: Vec<String> = parameters
                    .iter()
                    .map(|name| format!("{name}: impl std::fmt::Display"))
                    .collect();
                let english = format!("format!({:?})", pattern(value));
                let text = if japanese == value {
                    english
                } else {
                    format!(
                        "if is_japanese() {{ format!({:?}) }} else {{ {english} }}",
                        pattern(japanese)
                    )
                };
                let _ = writeln!(
                    out,
                    "#[must_use]\npub fn {name}({}) -> String {{ {text} }}",
                    arguments.join(", ")
                );
            }
        }
        for (key, value) in &self.0 {
            let Some(base) = key.strip_suffix("-one") else {
                continue;
            };
            let many = format!("{base}-many");
            let (Some(many_value), false) = (self.0.get(&many), self.0.contains_key(base)) else {
                continue;
            };
            // A pair that fills in more than the count is picked by whoever fills it in.
            if names(value)
                .union(&names(many_value))
                .any(|&name| name != "count")
            {
                continue;
            }
            let call = |key: &str, value: &str| {
                if names(value).is_empty() {
                    format!("{}().to_owned()", function(key))
                } else {
                    format!("{}(count)", function(key))
                }
            };
            let _ = writeln!(
                out,
                "/// {value} or {many_value}\n#[must_use]\npub fn {}(count: usize) -> String {{ \
                 if count == 1 {{ {} }} else {{ {} }} }}",
                function(base),
                call(key, value),
                call(&many, many_value)
            );
        }
        out
    }
}

/// The name of the Rust function of `key`.
fn function(key: &str) -> String {
    key.replace('-', "_")
}

/// `value` as a format string.
fn pattern(value: &str) -> String {
    pieces(value)
        .unwrap_or_default()
        .iter()
        .map(|piece| match piece {
            Piece::Text(text) => (*text).to_owned(),
            Piece::Name(name) => format!("{{{name}}}"),
        })
        .collect()
}

/// `value` as a Slint expression, its placeholders being the names of strings.
fn expression(value: &str) -> String {
    let parts: Vec<String> = pieces(value)
        .unwrap_or_default()
        .iter()
        .map(|piece| match piece {
            Piece::Text(text) => quoted(text),
            Piece::Name(name) => (*name).to_owned(),
        })
        .collect();
    if parts.is_empty() {
        quoted("")
    } else {
        parts.join(" + ")
    }
}

/// A part of a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Piece<'a> {
    Text(&'a str),
    Name(&'a str),
}

/// `value` cut at its placeholders.
fn pieces(value: &str) -> Result<Vec<Piece<'_>>, String> {
    let mut pieces = Vec::new();
    let mut rest = value;
    while let Some(open) = rest.find(['{', '}']) {
        let (before, after) = rest.split_at(open);
        let name = after
            .strip_prefix('{')
            .and_then(|after| after.split_once('}'))
            .filter(|(name, _)| !name.is_empty() && name.chars().all(|c| c.is_ascii_lowercase()));
        let Some((name, after)) = name else {
            return Err("a brace that is not part of a {name}".to_owned());
        };
        if !before.is_empty() {
            pieces.push(Piece::Text(before));
        }
        pieces.push(Piece::Name(name));
        rest = after;
    }
    if !rest.is_empty() {
        pieces.push(Piece::Text(rest));
    }
    Ok(pieces)
}

/// The placeholders of `value`.
fn names(value: &str) -> BTreeSet<&str> {
    names_in_order(&pieces(value).unwrap_or_default())
        .into_iter()
        .collect()
}

/// The placeholders among `pieces`, each once, in the order they first come.
fn names_in_order<'a>(pieces: &[Piece<'a>]) -> Vec<&'a str> {
    let mut found = Vec::new();
    for piece in pieces {
        if let Piece::Name(name) = *piece
            && !found.contains(&name)
        {
            found.push(name);
        }
    }
    found
}

/// `text` as a Slint string literal.
fn quoted(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}
