//! The text of `EasyWolf`'s menus: one table per language in `lang/`, and what the menus read it
//! through: the functions of [`tr`] for Rust, and for Slint a global `wolf-ui` writes.
//!
//! A table is TOML, a section for each part of the interface. The key of an entry is its section
//! and its name, `library-add-game`. A value may hold placeholders, `{count}`, for what the menu
//! fills in.

#![deny(missing_docs)]

#[cfg(any(test, feature = "table"))]
mod table;
#[cfg(any(test, feature = "table"))]
pub use table::{GLOBAL, Table};

/// The English table. Every other language is checked against it.
#[cfg(any(test, feature = "table"))]
pub const ENGLISH: &str = include_str!("../lang/en.toml");

/// A function for every entry of the table.
#[allow(clippy::doc_markdown)]
pub mod tr {
    include!(concat!(env!("OUT_DIR"), "/tr.rs"));
}

#[cfg(test)]
mod tests;
