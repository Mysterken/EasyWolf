//! The stream writer and the named runs (`Piece`s) it records, with the helpers that
//! compare two streams run by run.

use super::*;

/// The little-endian `i32` at `at` of `bytes`.
pub(super) fn i32_at(bytes: &[u8], at: usize) -> Option<i32> {
    Some(i32::from_le_bytes(*bytes.get(at..)?.first_chunk()?))
}

/// The names of the runs in which two lists of pieces differ.
pub(super) fn piece_differences(what: &str, a: &[Piece], b: &[Piece], out: &mut Vec<String>) {
    if a.len() != b.len() {
        out.push(format!("{what}: {} runs against {}", a.len(), b.len()));
        return;
    }
    for (x, y) in a.iter().zip(b) {
        if x.bytes != y.bytes {
            out.push(format!("{what}: {}", x.name));
        }
    }
}

/// The runs `write` emits, named.
pub(super) fn pieces(write: impl FnOnce(&mut StreamWriter)) -> Vec<Piece> {
    let mut w = StreamWriter::new(true);
    write(&mut w);
    let out = w.out;
    w.pieces
        .unwrap_or_default()
        .into_iter()
        .map(|(name, text, range)| Piece {
            name,
            text,
            bytes: out.get(range).map(<[u8]>::to_vec).unwrap_or_default(),
        })
        .collect()
}

/// The stream's bytes, appended field by field; with `recording` it also
/// notes where each named run lies.
pub(super) struct StreamWriter {
    pub(super) out: Vec<u8>,
    pub(super) pieces: Option<Vec<(&'static str, bool, std::ops::Range<usize>)>>,
    /// The fields of the build the stream is written for ([`Gates`]); `None` writes every field
    /// and every run as it is held (a report's pieces).
    pub(super) gates: Option<Gates>,
}

impl StreamWriter {
    pub(super) fn new(recording: bool) -> Self {
        Self {
            out: Vec::new(),
            pieces: recording.then(Vec::new),
            gates: None,
        }
    }

    /// The same writer, writing the fields of the build `gates` names.
    pub(super) fn with_gates(mut self, gates: Gates) -> Self {
        self.gates = Some(gates);
        self
    }

    /// Whether the build written for holds the field `gate` tells of; always for a writer
    /// without gates.
    pub(super) fn holds(&self, gate: impl FnOnce(Gates) -> bool) -> bool {
        self.gates.is_none_or(gate)
    }

    /// `raw`, cut at its end or padded with zeros to the length `len` gives for the build written
    /// for; as held for a writer without gates.
    pub(super) fn raw_len(&mut self, raw: &Raw, len: impl FnOnce(Gates) -> usize) {
        let Some(gates) = self.gates else {
            return self.raw(raw);
        };
        let len = len(gates);
        if raw.bytes.len() == len {
            return self.raw(raw);
        }
        let mut bytes = raw.bytes.clone();
        bytes.resize(len, 0);
        self.mark(raw.name, raw.text, |w| w.bytes(&bytes));
    }

    /// A trailing flag run (a flag byte, and the words it sets): left out when the build written
    /// for has none (`gate`), and a clear flag when it has one but `raw` is empty; as held for a
    /// writer without gates.
    pub(super) fn flag_run(&mut self, raw: &Raw, gate: impl FnOnce(Gates) -> bool) {
        match self.gates {
            None => self.raw(raw),
            Some(gates) if !gate(gates) => {}
            Some(_) if raw.bytes.is_empty() => self.mark(raw.name, raw.text, |w| w.u8(0)),
            Some(_) => self.raw(raw),
        }
    }

    /// Runs `write` and notes what it appended under `name`.
    pub(super) fn mark(&mut self, name: &'static str, text: bool, write: impl FnOnce(&mut Self)) {
        let start = self.out.len();
        write(self);
        let end = self.out.len();
        if let Some(pieces) = &mut self.pieces
            && end > start
        {
            pieces.push((name, text, start..end));
        }
    }

    pub(super) fn raw(&mut self, raw: &Raw) {
        self.mark(raw.name, raw.text, |w| w.bytes(&raw.bytes));
    }

    pub(super) fn bytes(&mut self, bytes: &[u8]) {
        self.out.extend_from_slice(bytes);
    }

    pub(super) fn u8(&mut self, value: u8) {
        self.out.push(value);
    }

    pub(super) fn u16(&mut self, value: u16) {
        self.bytes(&value.to_le_bytes());
    }

    pub(super) fn i16(&mut self, value: i16) {
        self.bytes(&value.to_le_bytes());
    }

    pub(super) fn u32(&mut self, value: u32) {
        self.bytes(&value.to_le_bytes());
    }

    pub(super) fn i32(&mut self, value: i32) {
        self.bytes(&value.to_le_bytes());
    }

    /// A count of records, as the `i32` the stream stores.
    pub(super) fn count(&mut self, count: usize) {
        self.u32(u32::try_from(count).unwrap_or(u32::MAX));
    }

    pub(super) fn words(&mut self, words: &[i32]) {
        for &word in words {
            self.i32(word);
        }
    }

    /// `i32 n` then `n` words.
    pub(super) fn vec32(&mut self, words: &[i32]) {
        self.count(words.len());
        self.words(words);
    }

    /// `u16 n` then `n` bytes.
    pub(super) fn text16(&mut self, text: &RawText) {
        self.u16(u16::try_from(text.0.len()).unwrap_or(u16::MAX));
        self.bytes(&text.0);
    }

    /// `i32 n` then `n` bytes.
    pub(super) fn text32(&mut self, text: &RawText) {
        self.count(text.0.len());
        self.bytes(&text.0);
    }
}
