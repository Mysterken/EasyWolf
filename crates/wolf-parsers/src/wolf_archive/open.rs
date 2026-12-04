//! Opening an archive: the framing probe, the DXA and v8 paths, the protected entry
//! check and the legacy key candidates.

use super::*;

impl WolfArchive {
    /// Parses the header and the Table of Contents of `data`, which only the
    /// standard runtime framing opens.
    ///
    /// A v8 archive is recognised by its plain magic. Anything else is tried
    /// as a v3 or v6 archive with each standard runtime password. The
    /// candidates are those of [`ArchiveKeyConfig::platform_default`].
    ///
    /// # Errors
    ///
    /// [`WolfArchiveError::Protected`] when a v8 archive's crypt version is
    /// one of the Pro edition's (`0x3E8` and up), when its table does not
    /// decode with its version's standard framing, or when the archive holds
    /// a protected `.wolfx` entry that is not a wrapped font;
    /// [`WolfArchiveError::UnsupportedCryptVersion`] for another version this
    /// reader does not know; [`WolfArchiveError::NeedsKey`] when no standard
    /// password opens a v3 or v6 archive; another error when the bytes are not
    /// an archive or are cut short.
    pub fn open(data: &[u8]) -> Result<Self, WolfArchiveError> {
        Self::open_with(data, None)
    }

    /// Like [`WolfArchive::open`], and a v3 or v6 archive that no standard
    /// password opens is tried with `password`, the archive password its
    /// creator chose. A v8 archive is not opened with a password: its framing
    /// is the editor's own or it is protected.
    ///
    /// # Errors
    ///
    /// As [`WolfArchive::open`], and [`WolfArchiveError::WrongKey`] when
    /// `password` does not open the v3 or v6 archive either.
    pub fn open_with(data: &[u8], password: Option<&[u8]>) -> Result<Self, WolfArchiveError> {
        Self::open_source(&data, password)
    }

    /// Like [`WolfArchive::open_with`], with the framing candidates of `keys`
    /// instead of the platform default's.
    ///
    /// # Errors
    ///
    /// As [`WolfArchive::open_with`].
    pub fn open_with_config(
        data: &[u8],
        password: Option<&[u8]>,
        keys: &ArchiveKeyConfig,
    ) -> Result<Self, WolfArchiveError> {
        Self::open_source_with_config(&data, password, keys)
    }

    /// Like [`WolfArchive::open_with`], reading the archive from `src` by
    /// ranges: the header and the Table of Contents now, a file's payload
    /// when [`WolfArchive::read_source`] reads it. The archive is never held
    /// whole; the opened value keeps the file table and the key material.
    ///
    /// # Errors
    ///
    /// As [`WolfArchive::open_with`], and [`WolfArchiveError::Io`] when `src`
    /// fails. A source that is cut short or whose size fields lie is an
    /// error, never a panic, and no read is larger than `src`.
    pub fn open_source(
        src: &dyn ByteSource,
        password: Option<&[u8]>,
    ) -> Result<Self, WolfArchiveError> {
        Self::open_source_with_config(src, password, &ArchiveKeyConfig::platform_default())
    }

    /// Like [`WolfArchive::open_source`], with the framing candidates of
    /// `keys` instead of the platform default's. Every candidate of the
    /// archive's version is tried in order and the first that opens the
    /// archive is kept. With [`ArchiveKeyConfig::empty`] no standard
    /// framing is known: a v8 archive that is framed with a key is
    /// [`WolfArchiveError::Protected`], a v3 or v6 archive is
    /// [`WolfArchiveError::NeedsKey`] (or [`WolfArchiveError::WrongKey`] with
    /// a `password` that does not open it).
    ///
    /// # Errors
    ///
    /// As [`WolfArchive::open_source`].
    pub fn open_source_with_config(
        src: &dyn ByteSource,
        password: Option<&[u8]>,
        keys: &ArchiveKeyConfig,
    ) -> Result<Self, WolfArchiveError> {
        let archive = Self::open_framed(src, password, keys)?;
        archive.refuse_protected_entries()?;
        Ok(archive)
    }

    /// The archive of `src`, whatever it holds.
    pub(super) fn open_framed(
        src: &dyn ByteSource,
        password: Option<&[u8]>,
        keys: &ArchiveKeyConfig,
    ) -> Result<Self, WolfArchiveError> {
        // The first 24 bytes are a whole v3 header; a v8 header goes on to 64.
        let len = src.len();
        const HEADER: WolfArchiveError = WolfArchiveError::OutOfRange("header");
        let first = usize::try_from(len).map_or(HEADER_LEN_V3, |len| len.min(HEADER_LEN_V3));
        let mut head = [0u8; HEADER_LEN];
        let (v3_part, v8_rest) = head
            .split_first_chunk_mut::<HEADER_LEN_V3>()
            .ok_or(HEADER)?;
        let read = v3_part.get_mut(..first).ok_or(HEADER)?;
        src.read_at(0, read)?;
        if read.starts_with(&MAGIC) {
            if len < to_u64(HEADER_LEN) {
                return Err(HEADER);
            }
            src.read_at(to_u64(HEADER_LEN_V3), v8_rest)?;
            return Self::open_v8(src, &head, keys);
        }
        let raw: [u8; HEADER_LEN_V3] = (&*read).try_into().map_err(|_| HEADER)?;
        let candidates = keys
            .v3_v6_candidates
            .iter()
            .map(|candidate| Some(candidate.as_slice()));
        for candidate in candidates {
            match Self::open_dxa(src, &raw, &derive_dxa_key(candidate)) {
                Err(WolfArchiveError::InvalidMagic(_)) => {}
                opened => return opened,
            }
        }
        match password {
            None => Err(WolfArchiveError::NeedsKey),
            Some(password) => match Self::open_dxa(src, &raw, &derive_dxa_key(Some(password))) {
                Err(WolfArchiveError::InvalidMagic(_)) => Err(WolfArchiveError::WrongKey),
                opened => opened,
            },
        }
    }

    /// The Pro protection of single files: a `.wolfx` entry that is not a
    /// wrapped font refuses the whole archive.
    pub(super) fn refuse_protected_entries(&self) -> Result<(), WolfArchiveError> {
        if self.names().any(is_protected_entry_name) {
            Err(WolfArchiveError::Protected)
        } else {
            Ok(())
        }
    }

    /// Parses a v3 or a v6 archive, whichever the header says once `key` has
    /// opened it. A key that opens neither shows as
    /// [`WolfArchiveError::InvalidMagic`].
    pub(super) fn open_dxa(
        src: &dyn ByteSource,
        raw_header: &[u8; HEADER_LEN_V3],
        key: &[u8; DXA_KEY_LEN],
    ) -> Result<Self, WolfArchiveError> {
        let mut magic = [raw_header[0], raw_header[1], raw_header[2], raw_header[3]];
        dxa_xor(key, &mut magic, 0);
        if magic == MAGIC_V6 {
            read_dxa_v6(src, raw_header, key)
        } else {
            Self::open_v3(src, raw_header, key)
        }
    }

    /// Parses a `DXArchive` v3 whose stream key (from [`derive_dxa_key`]) is
    /// `key`; `raw_header` is its first 24 bytes as stored. A key that does
    /// not open it shows as [`WolfArchiveError::InvalidMagic`].
    pub(super) fn open_v3(
        src: &dyn ByteSource,
        raw_header: &[u8; HEADER_LEN_V3],
        key: &[u8; DXA_KEY_LEN],
    ) -> Result<Self, WolfArchiveError> {
        read_dxa_v3(src, raw_header, key)
    }

    pub(super) fn open_v8(
        src: &dyn ByteSource,
        header: &[u8; HEADER_LEN],
        keys: &ArchiveKeyConfig,
    ) -> Result<Self, WolfArchiveError> {
        let flags = u32::from_le_bytes([header[44], header[45], header[46], header[47]]);
        let crypt_version = flags >> 16;
        match crypt_version {
            0..CRYPT_VERSION => Self::open_v8_legacy(src, header, crypt_version, keys),
            CRYPT_VERSION => Self::open_v8_331(src, header, keys),
            CRYPT_VERSION_V35 => Self::open_v8_350(src, header, keys),
            CRYPT_VERSION_PRO_FIRST.. => Err(WolfArchiveError::Protected),
            other => Err(WolfArchiveError::UnsupportedCryptVersion(other)),
        }
    }

    /// Parses a v8 archive of crypt version `0x14B`, with the first of the
    /// 53-byte framing blocks of `keys` that opens its table.
    pub(super) fn open_v8_331(
        src: &dyn ByteSource,
        header: &[u8; HEADER_LEN],
        keys: &ArchiveKeyConfig,
    ) -> Result<Self, WolfArchiveError> {
        let pwd = header_reserve(header);
        let addresses = crypt_addresses(header);
        let huffman_encode_kb = header[48];
        first_that_opens(&keys.v8_331_keys, |block| {
            let v8 = V8Keys::v331(&pwd, huffman_encode_kb, block);
            Self::open_v8_table(src, header, addresses, v8)
        })
    }

    /// Parses a v8 archive of crypt version `0x15E`, with the first of the
    /// 3-byte framing salts of `keys` that opens its table.
    pub(super) fn open_v8_350(
        src: &dyn ByteSource,
        header: &[u8; HEADER_LEN],
        keys: &ArchiveKeyConfig,
    ) -> Result<Self, WolfArchiveError> {
        let pwd = header_reserve(header);
        let addresses = crypt_addresses_0x15e(header);
        let huffman_encode_kb = header[48];
        first_that_opens(&keys.v8_350_salts, |salt| {
            let v8 = V8Keys::v350(&pwd, huffman_encode_kb, salt);
            Self::open_v8_table(src, header, addresses, v8)
        })
    }

    /// Reads the table of a v8 archive of crypt version `0x14B` or `0x15E`
    /// with `v8`.
    ///
    /// The table is checked: it has to decode to exactly the size the header
    /// names, and to a well-formed directory tree. An archive the framing does
    /// not open in that way is framed with something else, which shows as
    /// [`WolfArchiveError::Protected`]. A source that fails is not that.
    pub(super) fn open_v8_table(
        src: &dyn ByteSource,
        header: &[u8; HEADER_LEN],
        addresses: [u64; 4],
        v8: V8Keys,
    ) -> Result<Self, WolfArchiveError> {
        let head_size = to_usize(
            u64::from(u32::from_le_bytes([
                header[4], header[5], header[6], header[7],
            ])),
            "table of contents",
        )?;
        let char_code = u32::from_le_bytes([header[40], header[41], header[42], header[43]]);
        let [data_start, name_table_at, file_table_at, dir_table_at] = addresses;
        let entries = Self::read_v8_table(
            src,
            &v8,
            [name_table_at, file_table_at, dir_table_at],
            head_size,
            char_code,
        )
        .map_err(protected_unless_io)?;
        Ok(Self {
            entries,
            data_start,
            cipher: Cipher::V8(Box::new(v8)),
        })
    }

    /// Parses a v8 archive of a version before `0x14B`: its addresses are
    /// stored as they are, and the only framing is a repeating 7-byte key or
    /// a `ChaCha20` stream, or none when the header says so. The first
    /// candidate of `keys` that opens the table is kept.
    pub(super) fn open_v8_legacy(
        src: &dyn ByteSource,
        header: &[u8; HEADER_LEN],
        crypt_version: u32,
        keys: &ArchiveKeyConfig,
    ) -> Result<Self, WolfArchiveError> {
        let candidates = legacy_candidates(crypt_version, &keys.v8_legacy_seeds)?;
        let flags = read_u32(header, 44).ok_or(WolfArchiveError::OutOfRange("header"))?;
        if flags & DXA_FLAG_NO_KEY != 0 {
            return Self::open_v8_legacy_with(src, header, None);
        }
        first_that_opens(&candidates, |&scheme| {
            Self::open_v8_legacy_with(src, header, Some(scheme))
        })
    }

    /// Reads the table of an older v8 archive with `scheme`, `None` when the
    /// archive is not framed with a key.
    pub(super) fn open_v8_legacy_with(
        src: &dyn ByteSource,
        header: &[u8; HEADER_LEN],
        scheme: Option<LegacyScheme<'_>>,
    ) -> Result<Self, WolfArchiveError> {
        const HEADER: WolfArchiveError = WolfArchiveError::OutOfRange("header");
        let huffman_encode_kb = header[48];
        let data_start = read_u64(header, 8).ok_or(HEADER)?;
        let table = LegacyTable::from_header(header, scheme)?;
        // A table that does not decode to the size the header names, in a
        // well-formed tree, is not this scheme's.
        let entries = table.read(src).map_err(protected_unless_io)?;
        let cipher = match scheme {
            Some(LegacyScheme::ChaCha20 { key, nonce }) => Cipher::ChaCha20 {
                huffman_encode_kb,
                key,
                nonce,
            },
            framed => Cipher::V8Legacy {
                framed: framed.is_some(),
                huffman_encode_kb,
            },
        };
        Ok(Self {
            entries,
            data_start,
            cipher,
        })
    }

    /// The file table of a v8 archive, decoded with the framing `keys`.
    pub(super) fn read_v8_table(
        src: &dyn ByteSource,
        keys: &V8Keys,
        [name_table_at, file_table_at, dir_table_at]: [u64; 3],
        head_size: usize,
        char_code: u32,
    ) -> Result<Vec<WolfArchiveEntry>, WolfArchiveError> {
        // The table runs to the end of the archive.
        let file_len = src.len();
        let toc_len = file_len
            .checked_sub(name_table_at)
            .filter(|&len| len > 0)
            .ok_or(WolfArchiveError::OutOfRange("file name table"))?;
        let mut toc = read_range(src, name_table_at, toc_len, "file name table")?;
        keys.strip_whole_file_layers(&mut toc, name_table_at, file_len);
        // One CTR stream: the TOC continues after the payload region's blocks.
        keys.aes.xcrypt(&mut toc, keys.toc_aes_offset(file_len));
        keys.xor(&keys.key_normal, &mut toc, 0);

        let lz_stream = huffman_decode(&toc)?;
        drop(toc);
        let head = lz_decode(&lz_stream)?;
        if head.len() != head_size {
            return Err(WolfArchiveError::SizeMismatch {
                name: "table of contents".to_owned(),
                expected: to_u64(head_size),
                actual: head.len(),
            });
        }
        read_directory_entries(
            &head,
            TocLayout::V8,
            to_usize(file_table_at, "file table")?,
            to_usize(dir_table_at, "directory table")?,
            char_code,
        )
    }
}

/// How an older v8 version keys its table and files.
#[derive(Clone, Copy)]
pub(super) enum LegacyScheme<'a> {
    /// A 7-byte key from the master seed, and one per file.
    Seed(&'a [u8]),
    /// One `ChaCha20` stream of a key and a nonce.
    ChaCha20 { key: [u8; 32], nonce: [u8; 12] },
}

/// The candidate schemes of crypt version `crypt_version` among `seeds`.
pub(super) fn legacy_candidates(
    crypt_version: u32,
    seeds: &LegacySeedSet,
) -> Result<Vec<LegacyScheme<'_>>, WolfArchiveError> {
    fn from_seeds(list: &[Vec<u8>]) -> Vec<LegacyScheme<'_>> {
        list.iter().map(|seed| LegacyScheme::Seed(seed)).collect()
    }
    Ok(match crypt_version {
        CRYPT_VERSION_V2 => from_seeds(&seeds.v2),
        CRYPT_VERSION_V300 => from_seeds(&seeds.v300),
        CRYPT_VERSION_V314 => from_seeds(&seeds.v314),
        CRYPT_VERSION_CHACHA => seeds
            .chacha
            .iter()
            .map(|&(key, nonce)| LegacyScheme::ChaCha20 { key, nonce })
            .collect(),
        other => return Err(WolfArchiveError::UnsupportedCryptVersion(other)),
    })
}

/// The first candidate `open` opens an archive with. A candidate that does
/// not open it shows as [`WolfArchiveError::Protected`] and the next is tried;
/// any other error ends the search, and no candidate at all is
/// [`WolfArchiveError::Protected`] too.
pub(super) fn first_that_opens<T>(
    candidates: &[T],
    mut open: impl FnMut(&T) -> Result<WolfArchive, WolfArchiveError>,
) -> Result<WolfArchive, WolfArchiveError> {
    for candidate in candidates {
        match open(candidate) {
            Err(WolfArchiveError::Protected) => {}
            opened => return opened,
        }
    }
    Err(WolfArchiveError::Protected)
}

/// A table that did not decode is the framing's doing ([`Protected`]); a
/// source that failed is not.
///
/// [`Protected`]: WolfArchiveError::Protected
pub(super) fn protected_unless_io(error: WolfArchiveError) -> WolfArchiveError {
    match error {
        io @ WolfArchiveError::Io(_) => io,
        _ => WolfArchiveError::Protected,
    }
}

/// Whether the payload `bytes` of the entry `name` opens with the `WOLFX`
/// magic of a protected file, and the entry is not a font (a font is the
/// player's to leave unread).
pub(super) fn is_protected_payload(name: &str, bytes: &[u8]) -> bool {
    protection::is_wolfx("", bytes) && !protection::is_font_file_name(name)
}

/// Whether the entry `name` is a protected `.wolfx` file that is not a
/// wrapped font.
pub(super) fn is_protected_entry_name(name: &str) -> bool {
    protection::is_wolfx(name, &[]) && !protection::is_wolfx_font_name(name)
}

/// Where the table of contents of an older v8 archive is and how it is kept.
pub(super) struct LegacyTable<'a> {
    /// `None` when the archive is not framed with a key.
    pub(super) scheme: Option<LegacyScheme<'a>>,
    /// Huffman and LZSS compressed (the flag for a plain one is not set).
    pub(super) compressed: bool,
    pub(super) head_size: u64,
    pub(super) name_table_at: u64,
    pub(super) file_table_at: u64,
    pub(super) dir_table_at: u64,
    pub(super) char_code: u32,
}

impl<'a> LegacyTable<'a> {
    /// The table the older v8 `header` names.
    pub(super) fn from_header(
        header: &[u8; HEADER_LEN],
        scheme: Option<LegacyScheme<'a>>,
    ) -> Result<Self, WolfArchiveError> {
        const HEADER: WolfArchiveError = WolfArchiveError::OutOfRange("header");
        let flags = read_u32(header, 44).ok_or(HEADER)?;
        Ok(Self {
            scheme,
            compressed: flags & DXA_FLAG_NO_HEAD_PRESS == 0,
            head_size: u64::from(read_u32(header, 4).ok_or(HEADER)?),
            name_table_at: read_u64(header, 16).ok_or(HEADER)?,
            file_table_at: read_u64(header, 24).ok_or(HEADER)?,
            dir_table_at: read_u64(header, 32).ok_or(HEADER)?,
            char_code: read_u32(header, 40).ok_or(HEADER)?,
        })
    }

    pub(super) fn read(
        &self,
        src: &dyn ByteSource,
    ) -> Result<Vec<WolfArchiveEntry>, WolfArchiveError> {
        // A compressed table runs to the end of the archive; a plain one is
        // `head_size` bytes.
        let len = if self.compressed {
            src.len()
                .checked_sub(self.name_table_at)
                .filter(|&len| len > 0)
                .ok_or(WolfArchiveError::OutOfRange("file name table"))?
        } else {
            self.head_size
        };
        let mut toc = read_range(src, self.name_table_at, len, "file name table")?;
        match self.scheme {
            Some(LegacyScheme::Seed(seed)) => key7_xor(&make_7byte_key(seed), &mut toc, 0),
            Some(LegacyScheme::ChaCha20 { key, nonce }) => chacha_xor(&key, &nonce, &mut toc, 0),
            None => {}
        }
        let head = if self.compressed {
            let lz_stream = huffman_decode(&toc)?;
            drop(toc);
            lz_decode(&lz_stream)?
        } else {
            toc
        };
        if to_u64(head.len()) != self.head_size {
            return Err(WolfArchiveError::SizeMismatch {
                name: "table of contents".to_owned(),
                expected: self.head_size,
                actual: head.len(),
            });
        }
        let seed = match self.scheme {
            Some(LegacyScheme::Seed(seed)) => Some(seed),
            Some(LegacyScheme::ChaCha20 { .. }) | None => None,
        };
        read_directory_entries_keyed(
            &head,
            TocLayout::V8,
            to_usize(self.file_table_at, "file table")?,
            to_usize(self.dir_table_at, "directory table")?,
            self.char_code,
            seed,
        )
    }
}
