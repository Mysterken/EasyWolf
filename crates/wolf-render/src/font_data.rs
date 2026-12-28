//! A font file's bytes as the faces parsed from them hold them: a vector, or a file mapped into
//! memory, shared by every face either way.

use std::fmt;
use std::ops::Deref;
use std::sync::Arc;

use crate::font_face::{FaceError, FontFace};

/// The bytes of a font file, shared rather than copied.
#[derive(Clone)]
pub struct FontData {
    bytes: Arc<dyn AsRef<[u8]> + Send + Sync>,
    /// The bytes are a file's pages, not the heap's: only those read are in memory.
    mapped: bool,
}

impl FontData {
    /// The bytes of a file mapped into memory. A face holds nothing of them on the heap, and
    /// loading one does not read the whole file.
    pub fn mapped(bytes: Arc<dyn AsRef<[u8]> + Send + Sync>) -> Self {
        Self {
            bytes,
            mapped: true,
        }
    }

    /// Whether the bytes are a mapped file's ([`Self::mapped`]).
    pub fn is_mapped(&self) -> bool {
        self.mapped
    }
}

impl From<Vec<u8>> for FontData {
    fn from(bytes: Vec<u8>) -> Self {
        Self {
            bytes: Arc::new(bytes),
            mapped: false,
        }
    }
}

impl Deref for FontData {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        (*self.bytes).as_ref()
    }
}

impl fmt::Debug for FontData {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FontData")
            .field("len", &self.len())
            .field("mapped", &self.mapped)
            .finish()
    }
}

impl PartialEq for FontData {
    fn eq(&self, other: &Self) -> bool {
        **self == **other
    }
}

impl Eq for FontData {}

/// What a font is loaded from: bytes to copy, or a [`FontData`] to share.
#[derive(Debug, Clone, Copy)]
pub struct FontInput<'a> {
    pub(crate) bytes: &'a [u8],
    pub(crate) shared: Option<&'a FontData>,
}

impl FontInput<'_> {
    /// Face `index` of these bytes, sharing them where they are shared.
    pub(crate) fn face(self, index: u32) -> Result<FontFace, FaceError> {
        match self.shared {
            Some(data) => FontFace::from_data(data.clone(), index),
            None => FontFace::from_bytes(self.bytes, index),
        }
    }
}

impl<'a> From<&'a [u8]> for FontInput<'a> {
    fn from(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            shared: None,
        }
    }
}

impl<'a> From<&'a Vec<u8>> for FontInput<'a> {
    fn from(bytes: &'a Vec<u8>) -> Self {
        Self::from(bytes.as_slice())
    }
}

impl<'a, const N: usize> From<&'a [u8; N]> for FontInput<'a> {
    fn from(bytes: &'a [u8; N]) -> Self {
        Self::from(bytes.as_slice())
    }
}

impl<'a> From<&'a FontData> for FontInput<'a> {
    fn from(data: &'a FontData) -> Self {
        Self {
            bytes: data,
            shared: Some(data),
        }
    }
}
