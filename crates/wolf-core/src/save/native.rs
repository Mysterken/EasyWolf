//! The native `Save*.dat` container: its base, the read memo, and building, parsing and
//! writing a `NativeSave`.

use super::*;

impl PartialEq for NativeBase {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for NativeBase {}

/// The decoded views of a [`NativeSave`]'s state that its readers share. A clone starts empty and
/// two saves compare equal whatever they hold: it is a cache, not content.
#[derive(Default)]
pub(super) struct ReadMemo {
    pub(super) layout: OnceLock<Result<VariableLayout, SaveError>>,
    pub(super) tail: OnceLock<Result<NativeTail, StateError>>,
    pub(super) play_seconds: OnceLock<Option<i32>>,
}

impl Clone for ReadMemo {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl fmt::Debug for ReadMemo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ReadMemo")
    }
}

impl PartialEq for ReadMemo {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for ReadMemo {}

impl NativeSave {
    /// A save holding `state` (the records after the header record). The
    /// variable store is located on first use.
    pub fn new(header: SaveHeaderRecord, state: Vec<u8>, keys: [u8; 3]) -> Self {
        Self {
            header,
            state,
            keys,
            container: NativeContainer::V2,
            encoding: WolfEncoding::ShiftJis,
            variable_offset: OnceLock::new(),
            memo: ReadMemo::default(),
        }
    }

    /// The save of a game that has never been saved, to patch
    /// ([`NativeStream::fresh`]): titled `title` and of `layout`'s build,
    /// in the v3 container every decoded build writes. `custom_banks` are
    /// the game's declared bank capacities, if it gave any.
    ///
    /// # Errors
    ///
    /// [`StateError::UnsupportedVersion`] for a layout without a native
    /// stream.
    pub fn fresh_base(
        layout: StateLayout,
        title: &str,
        encoding: WolfEncoding,
        custom_banks: Option<&[usize]>,
    ) -> Result<Self, StateError> {
        let stream = NativeStream::fresh(layout, encoding, custom_banks)?;
        let header = SaveHeaderRecord {
            title_raw: RawText::from_text(title, encoding).0,
            version_magic: layout.version_magic(),
        };
        Ok(Self::new(header, stream.write(), [0; 3]).with_container(layout.default_container()))
    }

    /// The same save, its header record stamped with `magic`: the build's
    /// own version magic, where it differs from the one its layout is
    /// written under ([`StateLayout::version_magic`]). When `magic` picks the
    /// same layout, the state stream is written again as that build writes
    /// it ([`NativeStream::with_version_magic`]: a v3.05 to v3.651 build
    /// leaves out fields of the `0x9E` one); a stream that does not read
    /// stays as it is. The container follows the magic too
    /// ([`NativeContainer::for_magic`]).
    #[must_use]
    pub fn with_version_magic(self, magic: u16) -> Self {
        self.with_version_magic_on(magic, DEFAULT_SCREEN.0)
    }

    /// [`Self::with_version_magic`] for a game whose screen is `screen_width` wide
    /// ([`NativeStream::with_version_magic_on`]).
    #[must_use]
    pub fn with_version_magic_on(self, magic: u16, screen_width: i32) -> Self {
        let restream = (magic != self.header.version_magic)
            .then(|| self.native_stream().ok())
            .flatten()
            .filter(|stream| StateLayout::from_magic(magic) == Some(stream.layout));
        let (container, encoding, keys) = (self.container, self.encoding, self.keys);
        let mut header = self.header;
        header.version_magic = magic;
        let state = match restream {
            Some(stream) => stream.with_version_magic_on(magic, screen_width).write(),
            None => self.state,
        };
        Self::new(header, state, keys)
            .with_container(container.for_magic(magic))
            .with_encoding(encoding)
    }

    /// The same save grown to hold `count` global strings, the new ones
    /// empty; `None` when it already does or its stream does not read.
    pub(super) fn with_strings(&self, count: usize) -> Option<Self> {
        if count == 0 || self.variable_layout().ok()?.strings.len() >= count {
            return None;
        }
        let mut stream = self.native_stream().ok()?;
        let empty = RawText::from_text("", self.encoding);
        stream.variables.strings.resize(count, empty);
        Some(
            Self::new(self.header.clone(), stream.write(), self.keys)
                .with_container(self.container)
                .with_encoding(self.encoding),
        )
    }

    /// The same save, written back as `container`.
    pub fn with_container(mut self, container: NativeContainer) -> Self {
        self.container = container;
        self
    }

    /// The same save, its strings read and written as `encoding`.
    pub fn with_encoding(mut self, encoding: WolfEncoding) -> Self {
        self.encoding = encoding;
        self
    }

    /// The plaintext after the header record.
    pub fn state(&self) -> &[u8] {
        &self.state
    }

    /// Opens `bytes` as a v2 or v3 save: decrypts it, checks the checksum and
    /// the delimiter, and reads the header record. An engine save is not one.
    pub fn parse(bytes: &[u8]) -> Result<Self, SaveCipherError> {
        if bytes.starts_with(MAGIC) {
            return Err(SaveCipherError::InvalidDelimiter {
                found: bytes.first().copied(),
            });
        }
        // Flag 0x55 with mode 0 (v3.05 to v3.303) is still the v2 cipher;
        // only a nonzero mode is the LZ4 container.
        let v3 = bytes.get(6) == Some(&V3_FLAG) && bytes.get(8) != Some(&0);
        let payload = if v3 {
            NativeSaveCipher::decrypt_v3(bytes)?
        } else {
            NativeSaveCipher::decrypt_v2(bytes)?
        };
        let (header, used) = SaveHeaderRecord::parse(&payload)?;
        let state = payload
            .get(used..)
            .ok_or(SaveCipherError::Truncated)?
            .to_vec();
        // The decrypt above accepted a 20-byte header, so these bytes exist.
        let [
            b0,
            b1,
            _,
            b3,
            _,
            b5,
            flag,
            _,
            mode,
            b9,
            _,
            b11,
            _,
            _,
            b14,
            ..,
        ] = *bytes
        else {
            return Err(SaveCipherError::TooShort { len: bytes.len() });
        };
        Ok(if v3 {
            let mode =
                V3Mode::from_byte(mode).ok_or(SaveCipherError::UnsupportedFormat { flag, mode })?;
            Self::new(header, state, [b0, b1, b5]).with_container(NativeContainer::V3 {
                mode,
                salt: b9,
                byte11: b11,
                byte14: b14,
            })
        } else if flag == V3_FLAG {
            Self::new(header, state, [b0, b3, b9]).with_container(NativeContainer::V3ThreePass)
        } else {
            Self::new(header, state, [b0, b3, b9])
        })
    }

    /// The file: header record and state, encrypted with [`Self::keys`] in
    /// [`Self::container`], as the build of the header's magic reads it
    /// ([`NativeContainer::for_magic`]).
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut payload = vec![RECORD_DELIMITER];
        payload.extend_from_slice(
            &u16::try_from(self.header.title_raw.len())
                .unwrap_or(u16::MAX)
                .to_le_bytes(),
        );
        payload.extend_from_slice(&self.header.title_raw);
        payload.extend_from_slice(&self.header.version_magic.to_le_bytes());
        payload.extend_from_slice(&self.state);
        match self.container.for_magic(self.header.version_magic) {
            NativeContainer::V2 => NativeSaveCipher::encrypt_v2(&payload, self.keys),
            NativeContainer::V3ThreePass => {
                NativeSaveCipher::encrypt_v3_three_pass(&payload, self.keys)
            }
            NativeContainer::V3 {
                mode,
                salt,
                byte11,
                byte14,
            } => NativeSaveCipher::encrypt_v3_in(mode, &payload, self.keys, salt, byte11, byte14),
        }
    }
}

impl NativeContainer {
    /// The container a save of version magic `magic`, read as `self`, is
    /// written in: `self` where the build of that magic reads it, else the
    /// one that build writes, with `self`'s entropy bytes if it has any
    ///. A magic
    /// outside the rule, the v2 ones included, keeps `self`.
    #[must_use]
    pub fn for_magic(self, magic: u16) -> Self {
        use V3Mode::{Swapped, Unswapped, V3311};
        let (own, reads): (V3Mode, &[V3Mode]) = match magic {
            0x8A..=0x8F => return Self::V3ThreePass,
            // v3.311 and v3.331 share 0x90, and only mode 1 loads in both.
            0x90 => (V3311, &[V3311, Unswapped]),
            0x91 | 0x92 => (Unswapped, &[V3311, Unswapped]),
            0x99..=0xA0 => (Swapped, &[V3311, Unswapped, Swapped]),
            _ => return self,
        };
        let (mode, salt, byte11, byte14) = match self {
            Self::V3 {
                mode,
                salt,
                byte11,
                byte14,
            } => (
                if reads.contains(&mode) { mode } else { own },
                salt,
                byte11,
                byte14,
            ),
            Self::V2 | Self::V3ThreePass => (own, 0, 0, 0),
        };
        Self::V3 {
            mode,
            salt,
            byte11,
            byte14,
        }
    }
}

/// Header byte 6 of a v3 container.
pub(super) const V3_FLAG: u8 = 0x55;
