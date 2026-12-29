//! The text of `EasyWolf`'s menus: one table per language in `lang/`, and the Slint global the
//! menus read it from.
//!
//! A table is TOML, a section for each part of the interface. The key of an entry is its section
//! and its name, `library-add-game`. A value may hold placeholders, `{count}`, for what the menu
//! fills in.

#![deny(missing_docs)]

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

/// The English table. Every other language is checked against it.
pub const ENGLISH: &str = include_str!("../lang/en.toml");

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
    /// placeholders a function that takes a string for each, in the order the value first names
    /// them.
    #[must_use]
    pub fn slint_global(&self) -> String {
        let mut out = format!("export global {GLOBAL} {{\n");
        for (key, value) in &self.0 {
            let pieces = pieces(value).unwrap_or_default();
            let parameters = names_in_order(&pieces);
            let text: Vec<String> = pieces
                .iter()
                .map(|piece| match piece {
                    Piece::Text(text) => quoted(text),
                    Piece::Name(name) => (*name).to_owned(),
                })
                .collect();
            let text = if text.is_empty() {
                quoted("")
            } else {
                text.join(" + ")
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

#[cfg(test)]
mod tests;
