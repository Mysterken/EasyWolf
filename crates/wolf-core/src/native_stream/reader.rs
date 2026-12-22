//! The cursor over a native state stream and the stream-level read: the head, the
//! party and the blocks that follow it, in file order.

use super::*;

/// The sections up to the end of the followers: what the map, the party and
/// the hero show, and the reader's way into the rest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StreamHead {
    pub(crate) header_maps: HeaderMaps,
    pub(crate) map: MapRecord,
    pub(crate) system: SystemBlock,
    pub(crate) variables: VariableBlock,
    pub(crate) hero: Character,
    pub(crate) followers: Vec<Character>,
}

/// A cursor over a state stream: every read is bounds-checked, and a skip
/// past the end is an error, never a panic or an allocation.
pub(crate) struct StateReader<'a> {
    pub(super) rest: &'a [u8],
    pub(super) layout: StateLayout,
    /// Whether the stream is a `0x80` one (v2.20 to v2.24z), whose `0x7D`-layout
    /// system record can end in [`V200_LATE_SYSTEM_TAIL`].
    pub(super) v200_late: bool,
    /// Whether the `0x7D`-layout system record takes the bytes its version magic adds
    /// ([`Self::for_build`]).
    pub(super) v200_extra: bool,
    /// The version magic of the save's header record, which gates the fields of the layouts
    /// after `0x7D` ([`Gates`]).
    pub(super) version_magic: u16,
}

impl<'a> StateReader<'a> {
    pub(crate) fn new(state: &'a [u8], layout: StateLayout) -> Self {
        Self {
            rest: state,
            layout,
            v200_late: false,
            v200_extra: true,
            version_magic: layout.version_magic(),
        }
    }

    /// The same reader, for a stream whose header record holds `magic` rather than the
    /// layout's own version magic.
    pub(crate) fn with_version_magic(mut self, magic: u16) -> Self {
        self.version_magic = magic;
        self
    }

    /// The reader for a whole stream of the build whose header record holds `magic`.
    ///
    /// Under `0x7F` and `0x80` the `0x7D`-layout system record is longer than a `0x7D` one,
    /// but saves earlier engine builds wrote under those magics are not: when the stream does
    /// not read with the extra bytes and does without them, they are not taken.
    pub(crate) fn for_build(state: &'a [u8], layout: StateLayout, magic: u16, late: bool) -> Self {
        let make = |extra| {
            let mut reader = Self::new(state, layout)
                .with_version_magic(magic)
                .with_v200_late(late);
            reader.v200_extra = extra;
            reader
        };
        let reads = |mut reader: Self| reader.head().and_then(|head| reader.finish(head)).is_ok();
        let longer = layout == StateLayout::Version200 && (late || magic == V220_MAGIC);
        make(!longer || reads(make(true)) || !reads(make(false)))
    }

    /// The fields the stream's build writes.
    pub(super) fn gates(&self) -> Gates {
        Gates {
            layout: self.layout,
            magic: self.version_magic,
        }
    }

    /// The same reader, told whether the stream carries the version magic `0x80`
    /// ([`V200_LATE_SYSTEM_TAIL`]).
    pub(crate) fn with_v200_late(mut self, late: bool) -> Self {
        self.v200_late = late;
        self
    }

    pub(super) fn take(&mut self, n: usize) -> Result<&'a [u8], StateError> {
        let (head, rest) = self.rest.split_at_checked(n).ok_or(StateError::Truncated)?;
        self.rest = rest;
        Ok(head)
    }

    /// Passes over `n` bytes the walk does not interpret.
    pub(super) fn skip(&mut self, n: usize) -> Result<(), StateError> {
        self.take(n).map(drop)
    }

    /// Passes over `n` words of 4 bytes.
    pub(super) fn skip_words(&mut self, n: usize) -> Result<(), StateError> {
        self.skip(n.checked_mul(4).ok_or(StateError::Truncated)?)
    }

    /// The next `N` bytes.
    pub(super) fn array<const N: usize>(&mut self) -> Result<[u8; N], StateError> {
        self.take(N)?.try_into().map_err(|_| StateError::Truncated)
    }

    pub(super) fn u8(&mut self) -> Result<u8, StateError> {
        let [byte] = self.array()?;
        Ok(byte)
    }

    pub(super) fn u16(&mut self) -> Result<u16, StateError> {
        Ok(u16::from_le_bytes(self.array()?))
    }

    pub(super) fn i16(&mut self) -> Result<i16, StateError> {
        Ok(i16::from_le_bytes(self.array()?))
    }

    pub(super) fn u32(&mut self) -> Result<u32, StateError> {
        Ok(u32::from_le_bytes(self.array()?))
    }

    pub(super) fn i32(&mut self) -> Result<i32, StateError> {
        Ok(i32::from_le_bytes(self.array()?))
    }

    /// The next `i32`, without reading it.
    pub(super) fn peek_i32(&self) -> Result<i32, StateError> {
        let word = self.rest.first_chunk::<4>().ok_or(StateError::Truncated)?;
        Ok(i32::from_le_bytes(*word))
    }

    /// A count of records. Counts are written as `i32` or `u32`; a negative
    /// one is read as the huge number it is as `u32`, which the stream's
    /// length rules out when the records are read.
    pub(super) fn count(&mut self) -> Result<usize, StateError> {
        usize::try_from(self.u32()?).map_err(|_| StateError::Malformed)
    }

    /// A non-negative `i32` field.
    pub(super) fn non_negative(&mut self) -> Result<u32, StateError> {
        u32::try_from(self.i32()?).map_err(|_| StateError::Malformed)
    }

    /// `n` words.
    pub(super) fn words_vec(&mut self, n: usize) -> Result<Vec<i32>, StateError> {
        let bytes = self.take(n.checked_mul(4).ok_or(StateError::Truncated)?)?;
        Ok(bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|word| i32::from_le_bytes(*word))
            .collect())
    }

    /// `N` words.
    pub(super) fn words<const N: usize>(&mut self) -> Result<[i32; N], StateError> {
        let mut words = [0; N];
        for word in &mut words {
            *word = self.i32()?;
        }
        Ok(words)
    }

    /// `i32 n` then `n` words.
    pub(super) fn vec32(&mut self) -> Result<Vec<i32>, StateError> {
        let n = self.count()?;
        self.words_vec(n)
    }

    /// `u16 n` then `n` bytes (the terminator is among them).
    pub(super) fn text16(&mut self) -> Result<RawText, StateError> {
        let len = usize::from(self.u16()?);
        Ok(RawText(self.take(len)?.to_vec()))
    }

    /// `i32 n` then `n` bytes (the terminator is among them).
    pub(super) fn text32(&mut self) -> Result<RawText, StateError> {
        let len = self.count()?;
        Ok(RawText(self.take(len)?.to_vec()))
    }

    /// `u16 n` then `n` bytes, passed over.
    pub(super) fn skip_text16(&mut self) -> Result<(), StateError> {
        let len = usize::from(self.u16()?);
        self.skip(len)
    }

    /// `i32 n` then `n` bytes, passed over.
    pub(super) fn skip_text32(&mut self) -> Result<(), StateError> {
        let len = self.count()?;
        self.skip(len)
    }

    /// `i32 n` then `n` words, passed over.
    pub(super) fn skip_vec32(&mut self) -> Result<(), StateError> {
        let n = self.count()?;
        self.skip_words(n)
    }

    /// `i32 n` then `n` of `each` bytes, passed over.
    pub(super) fn skip_records(&mut self, each: usize) -> Result<(), StateError> {
        let n = self.count()?;
        self.skip(n.checked_mul(each).ok_or(StateError::Truncated)?)
    }

    /// `n` bytes of the stream as the run `name`.
    pub(super) fn raw(&mut self, name: &'static str, n: usize) -> Result<Raw, StateError> {
        Ok(Raw {
            name,
            bytes: self.take(n)?.to_vec(),
            text: false,
        })
    }

    /// What `walk` passes over, as the run `name`: the way a run of a
    /// structure the spec does not name is found and kept.
    pub(super) fn capture(
        &mut self,
        name: &'static str,
        text: bool,
        walk: impl FnOnce(&mut Self) -> Result<(), StateError>,
    ) -> Result<Raw, StateError> {
        let before = self.rest;
        walk(self)?;
        // `rest` is what is left of `before` once the walk has taken its bytes.
        let used = before.len().saturating_sub(self.rest.len());
        Ok(Raw {
            name,
            bytes: before.get(..used).ok_or(StateError::Malformed)?.to_vec(),
            text,
        })
    }

    /// The sections up to the end of the followers.
    pub(crate) fn head(&mut self) -> Result<StreamHead, StateError> {
        if self.layout == StateLayout::Version200 {
            return self.v200_head();
        }
        let header_maps = self.gated_header_maps()?;
        let map = self.map_record()?;
        let system = self.system_block()?;
        let variables = self.variable_block()?;
        let (hero, followers) = self.party(Self::character, |c| c.id)?;
        Ok(StreamHead {
            header_maps,
            map,
            system,
            variables,
            hero,
            followers,
        })
    }

    /// The hero (id `-2`), then the follower count and the followers (ids
    /// `-3`, `-4`, …), each read by `read`; an id out of that order means the
    /// walk went astray.
    pub(super) fn party<C>(
        &mut self,
        read: impl Fn(&mut Self) -> Result<C, StateError>,
        id: impl Fn(&C) -> i32,
    ) -> Result<(C, Vec<C>), StateError> {
        let hero = read(self)?;
        if id(&hero) != HERO_ID {
            return Err(StateError::Malformed);
        }
        let mut followers = Vec::new();
        for n in 0..self.count()? {
            let follower = read(self)?;
            if i32::try_from(n)
                .ok()
                .and_then(|n| FOLLOWER_FIRST_ID.checked_sub(n))
                != Some(id(&follower))
            {
                return Err(StateError::Malformed);
            }
            followers.push(follower);
        }
        Ok((hero, followers))
    }
}

impl<'a> StateReader<'a> {
    /// How many bytes of the stream follow the system block: the variable
    /// block's generator state and everything after it. The walk stops there.
    pub(crate) fn remaining_at_variable_block(&mut self) -> Result<usize, StateError> {
        if self.layout == StateLayout::Version200 {
            self.v200_map()?;
            self.v200_system()?;
        } else {
            self.gated_header_maps()?;
            self.map_record()?;
            self.system_block()?;
        }
        Ok(self.rest.len())
    }

    /// The rest of the hero block, the pictures, the record list, the
    /// marker, the changeable database and the closing zero.
    pub(crate) fn finish(&mut self, head: StreamHead) -> Result<NativeStream, StateError> {
        let raw_251_bc = self.raw("+0x251 +0xbc", 2)?;
        let raw_128 = self.capture("+0x128 vector", false, Self::skip_vec32)?;
        // The `0x7D` party has no pair lists.
        let raw_188_194 = if self.layout == StateLayout::Version200 {
            self.raw("+0x188 +0x194 pairs", 0)?
        } else {
            self.capture("+0x188 +0x194 pairs", false, |r| r.skip_records(8))?
        };
        let picture_count = usize::try_from(self.i16()?).map_err(|_| StateError::Malformed)?;
        let mut pictures = Vec::new();
        for _ in 0..picture_count {
            pictures.push(self.picture()?);
        }
        let mut list = Vec::new();
        // The `0x7D` magics are all below the record list's gate.
        let records = if self.gates().record_list() {
            self.count()?
        } else {
            0
        };
        for _ in 0..records {
            list.push(ListEntry {
                name: self.text32()?,
                words: self.words()?,
            });
        }
        if self.u8()? != TAIL_MARKER {
            return Err(StateError::Malformed);
        }
        let mut cdb = Vec::new();
        let types = self.count()?;
        for index in 0..types {
            cdb.push(self.cdb_type(index.checked_add(1) == Some(types))?);
        }
        if self.u8()? != 0 {
            return Err(StateError::Malformed);
        }
        Ok(NativeStream {
            layout: self.layout,
            version_magic: self.version_magic,
            header_maps: head.header_maps,
            map: head.map,
            system: head.system,
            variables: head.variables,
            hero_block: HeroBlock {
                hero: head.hero,
                followers: head.followers,
                raw_251_bc,
                raw_128,
                raw_188_194,
            },
            pictures,
            list,
            cdb,
            trailer: self.rest.to_vec(),
        })
    }
}
