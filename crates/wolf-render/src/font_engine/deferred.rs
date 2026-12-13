//! Fallback fonts that are read the first time a glyph reaches them.
//!
//! A symbol or Hangul fallback font is several megabytes that most games never draw from. The
//! engine is given a [`FontReader`] for it instead of its bytes, and only a lookup that misses
//! every font searched before it calls the reader and parses the face; until then no byte of the
//! font is held.

use std::cell::{OnceCell, RefCell};
use std::fmt;
use std::sync::Arc;

use super::FontSource;
use crate::bitmap_strike::BitmapStrikes;
use crate::font_face::FontFace;

/// The function a [`FontReader`] runs: it calls the function it is given once with the font
/// file's bytes and the face's index in them (0 for a single font), or not at all when it cannot
/// get the file.
type ReadFont = Box<dyn FnOnce(&mut dyn FnMut(&[u8], u32)) + Send>;

/// How a fallback font's bytes are got when a glyph first needs them
/// ([`super::FontEngine::defer_symbol_fallback`]).
pub struct FontReader {
    /// What the reader reads: two readers of the same key read the same face, so registering
    /// the same one again keeps what the first has read.
    key: String,
    read: ReadFont,
}

impl FontReader {
    /// A reader known by `key` (the same key for the same face, such as its file and index)
    /// that runs `read` when the font is first needed. `read` calls the function it is given
    /// with the font file's bytes and the face's index, or does not call it when it cannot get
    /// the file, which leaves the font missing.
    pub fn new(
        key: impl Into<String>,
        read: impl FnOnce(&mut dyn FnMut(&[u8], u32)) + Send + 'static,
    ) -> Self {
        Self {
            key: key.into(),
            read: Box::new(read),
        }
    }

    /// A reader of face `index` of the font file `bytes`, already in memory.
    pub fn from_vec(bytes: Vec<u8>, index: u32) -> Self {
        let source = FontSource::of(&bytes, index);
        let key = format!("{}:{:x}:{}", source.len, source.hash, source.index);
        Self::new(key, move |load| load(&bytes, index))
    }

    /// What the reader reads ([`Self::new`]).
    pub fn key(&self) -> &str {
        &self.key
    }
}

impl fmt::Debug for FontReader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FontReader")
            .field("key", &self.key)
            .finish_non_exhaustive()
    }
}

/// A face parsed, with its bitmap strikes and what it was parsed from.
pub(super) struct Parsed {
    pub(super) face: Arc<FontFace>,
    pub(super) strikes: Option<Arc<BitmapStrikes>>,
    pub(super) source: FontSource,
}

/// A face already parsed for another place, which a place of the same source shares.
pub(super) type Shared = (Arc<FontFace>, Option<Arc<BitmapStrikes>>);

/// A font place whose face is read at its first use; empty when nothing is registered.
#[derive(Default)]
pub(super) struct Deferred {
    /// The registered reader's key, kept after it has run.
    key: Option<String>,
    /// The reader, until it runs.
    reader: RefCell<Option<ReadFont>>,
    /// The face, once the reader has run: `None` when it could not be read or parsed.
    parsed: OnceCell<Option<Parsed>>,
}

impl Deferred {
    /// A place to be read by `reader`.
    pub(super) fn new(reader: FontReader) -> Self {
        Self {
            key: Some(reader.key),
            reader: RefCell::new(Some(reader.read)),
            parsed: OnceCell::new(),
        }
    }

    /// The registered reader's key.
    pub(super) fn key(&self) -> Option<&str> {
        self.key.as_deref()
    }

    /// Whether a reader is registered that has not failed: the face is read, or will be.
    pub(super) fn is_registered(&self) -> bool {
        match self.parsed.get() {
            Some(parsed) => parsed.is_some(),
            None => self.reader.borrow().is_some(),
        }
    }

    /// Whether a reader is registered and has not run yet.
    pub(super) fn is_pending(&self) -> bool {
        self.parsed.get().is_none() && self.reader.borrow().is_some()
    }

    /// The face if it was read already; never reads it.
    pub(super) fn peek(&self) -> Option<&Parsed> {
        self.parsed.get()?.as_ref()
    }

    /// The face, read and parsed at the first call. `shared` gives the face another place
    /// already parsed from the same source, which is taken instead of a second parse.
    pub(super) fn get(&self, shared: impl Fn(FontSource) -> Option<Shared>) -> Option<&Parsed> {
        self.parsed
            .get_or_init(|| {
                let read = self.reader.borrow_mut().take()?;
                let mut parsed = None;
                read(&mut |bytes, index| parsed = parse(bytes, index, &shared));
                parsed
            })
            .as_ref()
    }
}

/// Face `index` of `bytes`, shared with another place where one holds the same source.
fn parse(
    bytes: &[u8],
    index: u32,
    shared: &impl Fn(FontSource) -> Option<Shared>,
) -> Option<Parsed> {
    let source = FontSource::of(bytes, index);
    let (face, strikes) = match shared(source) {
        Some(shared) => shared,
        None => (
            Arc::new(FontFace::from_bytes(bytes, index).ok()?),
            BitmapStrikes::parse(bytes, index).map(Arc::new),
        ),
    };
    Some(Parsed {
        face,
        strikes,
        source,
    })
}
