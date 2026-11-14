//! The framing parameters the archive reader tries when it opens an archive,
//! and the optional local file that adds to them.
//!
//! [`ArchiveKeyConfig`] holds the candidates for every container version the
//! reader knows. [`ArchiveKeyConfig::platform_default`] starts from the
//! standard runtime parameters compiled in with the `default-framing`
//! feature (and from nothing without it); [`ArchiveKeyConfig::merge`] adds a
//! user's own candidates to them without ever taking one away.
//!
//! # The text format
//!
//! [`ArchiveKeyConfig::from_str`] reads a small subset of TOML: `#` comments,
//! one `[v8_legacy_seeds]` section, `name = value` lines, quoted strings,
//! arrays (which may span lines and end with a comma) and inline tables. A
//! hexadecimal value is a quoted string of byte pairs; spaces and colons
//! between the pairs are ignored and each group may carry a `0x` prefix, so
//! `"00 01 02"`, `"00:01:02"`, `"0x000102"` and `"0x00 0x01 0x02"` are the
//! same three bytes. A name takes one string or an array of strings.
//!
//! | Name | Value | Used for |
//! |---|---|---|
//! | `v3_v6_candidates` | hex, any length | classic `DXArchive` v3 and v6 passwords |
//! | `v8_331_keys` | hex, 53 bytes | v8 archives of crypt version `0x14B` |
//! | `v8_350_salts` | hex, 3 bytes | v8 archives of crypt version `0x15E` |
//! | `v8_legacy_seeds.v2` | hex, any length | v8 archives of crypt version `0x000` |
//! | `v8_legacy_seeds.v300` | hex, any length | v8 archives of crypt version `0x12C` |
//! | `v8_legacy_seeds.v314` | hex, any length | v8 archives of crypt version `0x13A` |
//! | `v8_legacy_seeds.chacha` | `{ key = "32 bytes", nonce = "12 bytes" }` | v8 archives of crypt version `0x064` |
//!
//! `v8_legacy_seeds.v2 = [...]` at the top level and `v2 = [...]` under
//! `[v8_legacy_seeds]` are the same entry. Placeholder bytes, as an
//! example:
//!
//! ```text
//! v3_v6_candidates = ["00 01 02 03", "AA:BB:CC"]
//! v8_350_salts = ["0x000102"]
//!
//! [v8_legacy_seeds]
//! v300 = ["00 01 02 03 04 05 06 07"]
//! chacha = [{ key = "000102030405060708090A0B0C0D0E0F101112131415161718191A1B1C1D1E1F", nonce = "000102030405060708090A0B" }]
//! ```
//!
//! An error names the line and the field it concerns and never repeats what
//! was written there.

use std::fmt;
use std::str::FromStr;

use thiserror::Error;

use super::key_config_text;

/// Why a keys file did not parse. A message names a line and a field, never
/// the bytes that were written there.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum KeyConfigError {
    /// The text is not in the format above.
    #[error("keys file, line {line}: syntax error, expected {expected}")]
    Syntax {
        /// The 1-based line.
        line: usize,
        /// What the reader expected there.
        expected: &'static str,
    },
    /// A name or section that the format does not have.
    #[error(
        "keys file, line {line}: unknown name (known: v3_v6_candidates, v8_331_keys, v8_350_salts, v8_legacy_seeds)"
    )]
    UnknownKey {
        /// The 1-based line.
        line: usize,
    },
    /// A value of the wrong shape (a table where a string belongs, say).
    #[error("keys file, line {line}: `{field}` takes {expected}")]
    WrongType {
        /// The 1-based line.
        line: usize,
        /// The field that was being read.
        field: &'static str,
        /// What the field takes.
        expected: &'static str,
    },
    /// A string that is not made of hexadecimal byte pairs.
    #[error("keys file, line {line}: a `{field}` entry is not valid hexadecimal")]
    InvalidHex {
        /// The 1-based line.
        line: usize,
        /// The field that was being read.
        field: &'static str,
    },
    /// A string without a single byte.
    #[error("keys file, line {line}: a `{field}` entry is empty")]
    Empty {
        /// The 1-based line.
        line: usize,
        /// The field that was being read.
        field: &'static str,
    },
    /// A fixed-size entry of another size.
    #[error("keys file, line {line}: a `{field}` entry has {found} bytes, {expected} are needed")]
    WrongLength {
        /// The 1-based line.
        line: usize,
        /// The field that was being read.
        field: &'static str,
        /// The size the field takes, in bytes.
        expected: usize,
        /// The size the entry has, in bytes.
        found: usize,
    },
    /// An inline table without one of its two parts.
    #[error("keys file, line {line}: a `{field}` entry lacks `{missing}`")]
    MissingField {
        /// The 1-based line.
        line: usize,
        /// The field that was being read.
        field: &'static str,
        /// The part that is missing.
        missing: &'static str,
    },
}

/// The framing candidates of the older v8 archives (crypt versions before
/// `0x14B`).
///
/// Each list holds candidate master seeds for one container version; the
/// reader tries them in order. `chacha` holds `(key, nonce)` pairs for
/// version `0x064`.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct LegacySeedSet {
    /// Candidate seeds of crypt version `0x000`.
    pub v2: Vec<Vec<u8>>,
    /// Candidate seeds of crypt version `0x12C`.
    pub v300: Vec<Vec<u8>>,
    /// Candidate seeds of crypt version `0x13A`.
    pub v314: Vec<Vec<u8>>,
    /// Candidate `(key, nonce)` pairs of crypt version `0x064`.
    pub chacha: Vec<([u8; 32], [u8; 12])>,
}

impl LegacySeedSet {
    /// How many candidates the set holds in all.
    #[must_use]
    pub fn len(&self) -> usize {
        self.v2
            .len()
            .saturating_add(self.v300.len())
            .saturating_add(self.v314.len())
            .saturating_add(self.chacha.len())
    }

    /// Whether the set holds no candidate.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn merge(&mut self, overlay: Self) {
        extend_unique(&mut self.v2, overlay.v2);
        extend_unique(&mut self.v300, overlay.v300);
        extend_unique(&mut self.v314, overlay.v314);
        extend_unique(&mut self.chacha, overlay.chacha);
    }
}

// The candidates are never printed: only how many there are.
impl fmt::Debug for LegacySeedSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LegacySeedSet")
            .field("v2", &self.v2.len())
            .field("v300", &self.v300.len())
            .field("v314", &self.v314.len())
            .field("chacha", &self.chacha.len())
            .finish()
    }
}

/// The framing candidates the archive reader tries, per container version.
///
/// The reader consults the candidates of its version in order and keeps the
/// first that opens the archive. [`ArchiveKeyConfig::platform_default`] is
/// what the plain `WolfArchive::open` functions use; a user's own entries are
/// added with [`ArchiveKeyConfig::merge`], after the standard ones, so that
/// every archive that opened before still opens.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct ArchiveKeyConfig {
    /// Passwords of classic `DXArchive` v3 and v6 archives, tried in turn.
    pub v3_v6_candidates: Vec<Vec<u8>>,
    /// 53-byte framing blocks of v8 crypt version `0x14B`.
    pub v8_331_keys: Vec<[u8; 53]>,
    /// 3-byte framing salts of v8 crypt version `0x15E`.
    pub v8_350_salts: Vec<[u8; 3]>,
    /// Candidates of the older v8 crypt versions.
    pub v8_legacy_seeds: LegacySeedSet,
}

// The candidates are never printed: only how many there are.
impl fmt::Debug for ArchiveKeyConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ArchiveKeyConfig")
            .field("v3_v6_candidates", &self.v3_v6_candidates.len())
            .field("v8_331_keys", &self.v8_331_keys.len())
            .field("v8_350_salts", &self.v8_350_salts.len())
            .field("v8_legacy_seeds", &self.v8_legacy_seeds)
            .finish()
    }
}

impl ArchiveKeyConfig {
    /// A configuration without any candidate: no standard parameter is
    /// known, and an archive opens only with what is added to it.
    #[must_use]
    pub fn empty() -> Self {
        Self::default()
    }

    /// The configuration a player starts from: the standard runtime
    /// parameters ([`ArchiveKeyConfig::builtin_defaults`]) when the
    /// `default-framing` feature is on, [`ArchiveKeyConfig::empty`] when it
    /// is not.
    #[must_use]
    pub fn platform_default() -> Self {
        #[cfg(feature = "default-framing")]
        {
            Self::builtin_defaults()
        }
        #[cfg(not(feature = "default-framing"))]
        {
            Self::empty()
        }
    }

    /// How many candidates the configuration holds in all.
    #[must_use]
    pub fn len(&self) -> usize {
        self.v3_v6_candidates
            .len()
            .saturating_add(self.v8_331_keys.len())
            .saturating_add(self.v8_350_salts.len())
            .saturating_add(self.v8_legacy_seeds.len())
    }

    /// Whether the configuration holds no candidate.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Adds the candidates of `overlay` after those already held. An entry
    /// that is already there (the same bytes) is not added twice, and none is
    /// ever removed, so a partial overlay cannot take the standard
    /// parameters away.
    pub fn merge(&mut self, overlay: Self) {
        extend_unique(&mut self.v3_v6_candidates, overlay.v3_v6_candidates);
        extend_unique(&mut self.v8_331_keys, overlay.v8_331_keys);
        extend_unique(&mut self.v8_350_salts, overlay.v8_350_salts);
        self.v8_legacy_seeds.merge(overlay.v8_legacy_seeds);
    }

    /// Reads a configuration from `text`, in the format described in the
    /// module documentation. The result holds only what the text names; it
    /// is meant to be [merged](ArchiveKeyConfig::merge) into
    /// [`ArchiveKeyConfig::platform_default`].
    ///
    /// # Errors
    ///
    /// A [`KeyConfigError`] naming the line and the field of the first
    /// problem; it never repeats the bytes written there.
    #[allow(
        clippy::should_implement_trait,
        reason = "the trait is implemented too; this one works without importing it"
    )]
    pub fn from_str(text: &str) -> Result<Self, KeyConfigError> {
        key_config_text::parse(text)
    }
}

impl FromStr for ArchiveKeyConfig {
    type Err = KeyConfigError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        key_config_text::parse(text)
    }
}

/// Appends the items of `more` that `into` does not hold yet.
fn extend_unique<T: PartialEq>(into: &mut Vec<T>, more: Vec<T>) {
    for item in more {
        if !into.contains(&item) {
            into.push(item);
        }
    }
}

/// Appends `item` unless `into` holds it already.
pub(super) fn push_unique<T: PartialEq>(into: &mut Vec<T>, item: T) {
    if !into.contains(&item) {
        into.push(item);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dummy(n: u8) -> Vec<u8> {
        vec![n, n.wrapping_add(1), n.wrapping_add(2)]
    }

    #[test]
    fn an_empty_configuration_holds_nothing() {
        let empty = ArchiveKeyConfig::empty();
        assert!(empty.is_empty());
        assert_eq!(empty, ArchiveKeyConfig::default());
        assert_eq!(empty.len(), 0);
    }

    #[test]
    fn a_merge_appends_unique_entries_and_keeps_what_was_there() {
        let mut base = ArchiveKeyConfig::empty();
        base.v3_v6_candidates.push(dummy(0x10));
        base.v8_331_keys.push([0x11; 53]);
        let mut overlay = ArchiveKeyConfig::empty();
        overlay.v3_v6_candidates.push(dummy(0x10));
        overlay.v3_v6_candidates.push(dummy(0x20));
        overlay.v8_331_keys.push([0x11; 53]);
        overlay.v8_331_keys.push([0x12; 53]);
        overlay.v8_350_salts.push([1, 2, 3]);
        overlay.v8_legacy_seeds.v2.push(dummy(0x30));
        overlay
            .v8_legacy_seeds
            .chacha
            .push(([0xAA; 32], [0xBB; 12]));
        base.merge(overlay.clone());
        assert_eq!(base.v3_v6_candidates, [dummy(0x10), dummy(0x20)]);
        assert_eq!(base.v8_331_keys, [[0x11; 53], [0x12; 53]]);
        assert_eq!(base.v8_350_salts, [[1, 2, 3]]);
        assert_eq!(base.v8_legacy_seeds.v2, [dummy(0x30)]);
        assert_eq!(base.v8_legacy_seeds.chacha, [([0xAA; 32], [0xBB; 12])]);
        // Merging the same overlay again changes nothing.
        let once = base.clone();
        base.merge(overlay);
        assert_eq!(base, once);
    }

    #[test]
    fn a_merge_of_an_empty_overlay_changes_nothing() {
        let mut config = ArchiveKeyConfig::platform_default();
        let before = config.clone();
        config.merge(ArchiveKeyConfig::empty());
        assert_eq!(config, before);
    }

    #[test]
    fn debug_prints_counts_and_never_bytes() {
        let mut config = ArchiveKeyConfig::empty();
        config.v3_v6_candidates.push(vec![0x5A, 0x5B, 0x5C]);
        config.v8_331_keys.push([0x77; 53]);
        config.v8_legacy_seeds.chacha.push(([0x66; 32], [0x44; 12]));
        let shown = format!("{config:?} {:?}", config.v8_legacy_seeds);
        assert!(shown.contains("v3_v6_candidates: 1"), "{shown}");
        for byte in ["5A", "5a", "90", "119", "0x77", "102", "68"] {
            assert!(!shown.contains(byte), "{byte} in {shown}");
        }
    }

    #[cfg(feature = "default-framing")]
    #[test]
    fn the_platform_default_is_not_empty_with_the_feature() {
        assert!(!ArchiveKeyConfig::platform_default().is_empty());
    }

    #[cfg(not(feature = "default-framing"))]
    #[test]
    fn the_platform_default_is_empty_without_the_feature() {
        assert_eq!(
            ArchiveKeyConfig::platform_default(),
            ArchiveKeyConfig::empty()
        );
    }
}
