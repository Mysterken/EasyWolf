//! The byte codec of a savestate: a little-endian [`Writer`] and [`Reader`], the [`Persist`] and
//! [`PersistInPlace`] traits every saved value implements, and the macros that implement them
//! field by field.
//!
//! The macros destructure the whole value (`let Self { a, b, .. }` is never written), so a field
//! added to a saved type without saying whether it is saved or skipped is a compile error at the
//! type's `persist_*!` line, not a silent gap in the snapshot.
//!
//! Every length is a `u32`, every `usize` a `u64`, every float its IEEE bits; a reader that meets
//! a length past its end, an unknown tag or a malformed string returns a [`StateError`] instead of
//! panicking.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::hash::{BuildHasher, Hash};
use std::rc::Rc;
use std::sync::Arc;

use super::{FORMAT_VERSION, FrameResolver, StateError};
use crate::command_list::CommandList;
use crate::interpreter::FrameSource;

/// The bytes of a savestate being written.
#[derive(Debug, Default)]
pub struct Writer {
    bytes: Vec<u8>,
    maps: BTreeSet<u32>,
}

impl Writer {
    /// An empty writer.
    pub fn new() -> Self {
        Self::default()
    }

    pub(crate) fn maps(&self) -> impl Iterator<Item = u32> + '_ {
        self.maps.iter().copied()
    }

    /// The bytes written so far.
    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }

    /// Appends `raw` as it is, without a length.
    pub fn raw(&mut self, raw: &[u8]) {
        self.bytes.extend_from_slice(raw);
    }

    /// Appends one byte.
    pub fn u8(&mut self, value: u8) {
        self.bytes.push(value);
    }

    /// Appends a little-endian `u16`.
    pub fn u16(&mut self, value: u16) {
        self.raw(&value.to_le_bytes());
    }

    /// Appends a little-endian `u32`.
    pub fn u32(&mut self, value: u32) {
        self.raw(&value.to_le_bytes());
    }

    /// Appends a little-endian `u64`.
    pub fn u64(&mut self, value: u64) {
        self.raw(&value.to_le_bytes());
    }

    /// Appends a length or an element count as a `u32` (no runtime list comes near 2^32).
    pub fn count(&mut self, len: usize) {
        self.u32(u32::try_from(len).unwrap_or(u32::MAX));
    }

    /// Appends `value` ([`Persist::save`]).
    pub fn save<T: Persist>(&mut self, value: &T) {
        value.save(self);
    }

    /// Appends a tagged section: `tag`, the length of its body, then the body `fill` writes.
    pub fn section(&mut self, tag: u16, fill: impl FnOnce(&mut Self)) {
        let mut body = Self::new();
        fill(&mut body);
        self.u16(tag);
        self.count(body.bytes.len());
        self.raw(&body.bytes);
        self.maps.extend(body.maps);
    }

    /// Notes that what is written reads the commands of map `map_id`.
    pub(crate) fn note_map(&mut self, map_id: u32) {
        self.maps.insert(map_id);
    }
}

/// The bytes of a savestate being read, and the [`FrameResolver`] that binds the command lists of
/// the interpreter frames it holds.
pub struct Reader<'a> {
    bytes: &'a [u8],
    resolver: Option<&'a mut dyn FrameResolver>,
    /// The format version of the state the bytes are from.
    version: u16,
}

impl std::fmt::Debug for Reader<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Reader")
            .field("remaining", &self.bytes.len())
            .field("resolver", &self.resolver.is_some())
            .finish()
    }
}

impl<'a> Reader<'a> {
    /// A reader of `bytes` that cannot read interpreter frames.
    pub const fn new(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            resolver: None,
            version: FORMAT_VERSION,
        }
    }

    /// A reader of `bytes` whose interpreter frames take their command lists from `resolver`.
    pub fn with_resolver(bytes: &'a [u8], resolver: &'a mut dyn FrameResolver) -> Self {
        Self {
            bytes,
            resolver: Some(resolver),
            version: FORMAT_VERSION,
        }
    }

    /// Reads the bytes as `version` of the format wrote them.
    pub(crate) const fn set_version(&mut self, version: u16) {
        self.version = version;
    }

    /// The format version of the state the bytes are from.
    pub(crate) const fn version(&self) -> u16 {
        self.version
    }

    /// The bytes not read yet.
    pub const fn remaining(&self) -> usize {
        self.bytes.len()
    }

    /// The next `len` bytes.
    ///
    /// # Errors
    ///
    /// [`StateError::Truncated`] when fewer are left.
    pub fn take(&mut self, len: usize) -> Result<&'a [u8], StateError> {
        let (head, rest) = self
            .bytes
            .split_at_checked(len)
            .ok_or(StateError::Truncated)?;
        self.bytes = rest;
        Ok(head)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], StateError> {
        self.take(N)?.try_into().map_err(|_| StateError::Truncated)
    }

    /// The next byte.
    ///
    /// # Errors
    ///
    /// [`StateError::Truncated`] at the end.
    pub fn u8(&mut self) -> Result<u8, StateError> {
        Ok(u8::from_le_bytes(self.array()?))
    }

    /// The next little-endian `u16`.
    ///
    /// # Errors
    ///
    /// [`StateError::Truncated`] past the end.
    pub fn u16(&mut self) -> Result<u16, StateError> {
        Ok(u16::from_le_bytes(self.array()?))
    }

    /// The next little-endian `u32`.
    ///
    /// # Errors
    ///
    /// [`StateError::Truncated`] past the end.
    pub fn u32(&mut self) -> Result<u32, StateError> {
        Ok(u32::from_le_bytes(self.array()?))
    }

    /// The next little-endian `u64`.
    ///
    /// # Errors
    ///
    /// [`StateError::Truncated`] past the end.
    pub fn u64(&mut self) -> Result<u64, StateError> {
        Ok(u64::from_le_bytes(self.array()?))
    }

    /// The next element count. Each element takes at least one byte, so a count past the bytes
    /// left is a cut or corrupt state, refused before anything is allocated for it.
    ///
    /// # Errors
    ///
    /// [`StateError::Truncated`] past the end or for a count larger than the bytes left.
    pub fn count(&mut self) -> Result<usize, StateError> {
        let len = usize::try_from(self.u32()?).map_err(|_| StateError::Truncated)?;
        if len > self.bytes.len() {
            return Err(StateError::Truncated);
        }
        Ok(len)
    }

    /// The next value ([`Persist::load`]).
    ///
    /// # Errors
    ///
    /// The value's own.
    pub fn load<T: Persist>(&mut self) -> Result<T, StateError> {
        T::load(self)
    }

    /// Checks that everything was read.
    ///
    /// # Errors
    ///
    /// [`StateError::Corrupt`] when bytes are left over.
    pub fn finish(&self) -> Result<(), StateError> {
        if self.bytes.is_empty() {
            Ok(())
        } else {
            Err(StateError::Corrupt("trailing bytes in a section"))
        }
    }

    /// The command list `source` names, from the reader's [`FrameResolver`].
    pub(crate) fn resolve(&mut self, source: FrameSource) -> Result<Arc<CommandList>, StateError> {
        self.resolver
            .as_deref_mut()
            .and_then(|resolver| resolver.resolve(source))
            .ok_or(StateError::MissingFrame(source))
    }
}

/// A value a savestate holds whole: written by [`Self::save`], read back as a new value.
pub trait Persist: Sized {
    /// Writes the value.
    fn save(&self, w: &mut Writer);

    /// Reads a value [`Self::save`] wrote.
    ///
    /// # Errors
    ///
    /// The bytes end early or do not hold such a value.
    fn load(r: &mut Reader<'_>) -> Result<Self, StateError>;
}

/// A value a savestate restores in place: the parts it saves are replaced, the parts the host
/// sets up (settings, caches, shared handles) are kept as they are.
pub trait PersistInPlace {
    /// Writes the saved parts.
    fn save_state(&self, w: &mut Writer);

    /// Replaces the saved parts with the ones [`Self::save_state`] wrote.
    ///
    /// # Errors
    ///
    /// The bytes end early or do not hold such a value.
    fn load_state(&mut self, r: &mut Reader<'_>) -> Result<(), StateError>;
}

/// Implements [`Persist`] for a struct with named fields: every field listed is saved in order,
/// the `skip` ones are left out and read back as their `Default`.
macro_rules! persist_struct {
    ($ty:ty { $($f:ident),* $(,)? } $(skip { $($s:ident),* $(,)? })?) => {
        impl $crate::savestate::codec::Persist for $ty {
            fn save(&self, w: &mut $crate::savestate::codec::Writer) {
                let Self { $($f,)* $($($s: _,)*)? } = self;
                $( $crate::savestate::codec::Persist::save($f, w); )*
            }

            fn load(
                r: &mut $crate::savestate::codec::Reader<'_>,
            ) -> Result<Self, $crate::savestate::StateError> {
                $( let $f = $crate::savestate::codec::Persist::load(r)?; )*
                Ok(Self { $($f,)* $($($s: Default::default(),)*)? })
            }
        }
    };
}
pub(crate) use persist_struct;

/// Implements [`Persist`] for a tuple struct, every field saved in order.
macro_rules! persist_tuple {
    ($ty:ident ( $($f:ident),* $(,)? )) => {
        impl $crate::savestate::codec::Persist for $ty {
            fn save(&self, w: &mut $crate::savestate::codec::Writer) {
                let Self($($f),*) = self;
                $( $crate::savestate::codec::Persist::save($f, w); )*
            }

            fn load(
                r: &mut $crate::savestate::codec::Reader<'_>,
            ) -> Result<Self, $crate::savestate::StateError> {
                $( let $f = $crate::savestate::codec::Persist::load(r)?; )*
                Ok(Self($($f),*))
            }
        }
    };
}
pub(crate) use persist_tuple;

/// Implements [`PersistInPlace`] for a struct: the listed fields are saved and replaced, the
/// `keep` ones stay as the live value has them.
macro_rules! persist_in_place {
    ($ty:ty { $($f:ident),* $(,)? } keep { $($k:ident),* $(,)? }) => {
        impl $crate::savestate::codec::PersistInPlace for $ty {
            fn save_state(&self, w: &mut $crate::savestate::codec::Writer) {
                let Self { $($f,)* $($k: _,)* } = self;
                $( $crate::savestate::codec::Persist::save($f, w); )*
            }

            fn load_state(
                &mut self,
                r: &mut $crate::savestate::codec::Reader<'_>,
            ) -> Result<(), $crate::savestate::StateError> {
                $( self.$f = $crate::savestate::codec::Persist::load(r)?; )*
                Ok(())
            }
        }
    };
}
pub(crate) use persist_in_place;

/// Implements [`Persist`] for an enum: each variant is written as its one-byte tag, then its
/// fields in order. Every variant is listed with its fields in braces (`{}` for a unit variant)
/// or parentheses (a tuple variant), and the save's `match` is exhaustive.
macro_rules! persist_enum {
    ($ty:ty { $($tag:literal => $v:ident $shape:tt),* $(,)? }) => {
        impl $crate::savestate::codec::Persist for $ty {
            fn save(&self, w: &mut $crate::savestate::codec::Writer) {
                match self {
                    $(
                        $crate::savestate::codec::variant_pattern!($v $shape) => {
                            w.u8($tag);
                            $crate::savestate::codec::variant_save!(w, $shape);
                        }
                    )*
                }
            }

            fn load(
                r: &mut $crate::savestate::codec::Reader<'_>,
            ) -> Result<Self, $crate::savestate::StateError> {
                Ok(match r.u8()? {
                    $( $tag => $crate::savestate::codec::variant_load!(r, $v $shape), )*
                    _ => {
                        return Err($crate::savestate::StateError::Corrupt(concat!(
                            "unknown variant of ",
                            stringify!($ty)
                        )));
                    }
                })
            }
        }
    };
}
pub(crate) use persist_enum;

/// The pattern of one variant of [`persist_enum`].
macro_rules! variant_pattern {
    ($v:ident {}) => {
        Self::$v
    };
    ($v:ident { $($f:ident),+ $(,)? }) => {
        Self::$v { $($f),+ }
    };
    ($v:ident ( $($f:ident),+ $(,)? )) => {
        Self::$v($($f),+)
    };
}
pub(crate) use variant_pattern;

/// The writes of one variant's fields of [`persist_enum`].
macro_rules! variant_save {
    ($w:ident, {}) => {};
    ($w:ident, { $($f:ident),+ $(,)? }) => {
        $( $crate::savestate::codec::Persist::save($f, $w); )+
    };
    ($w:ident, ( $($f:ident),+ $(,)? )) => {
        $( $crate::savestate::codec::Persist::save($f, $w); )+
    };
}
pub(crate) use variant_save;

/// The read of one variant of [`persist_enum`].
macro_rules! variant_load {
    ($r:ident, $v:ident {}) => {
        Self::$v
    };
    ($r:ident, $v:ident { $($f:ident),+ $(,)? }) => {
        Self::$v { $($f: $crate::savestate::codec::Persist::load($r)?),+ }
    };
    ($r:ident, $v:ident ( $($f:ident),+ $(,)? )) => {
        Self::$v($({
            let $f = $crate::savestate::codec::Persist::load($r)?;
            $f
        }),+)
    };
}
pub(crate) use variant_load;

macro_rules! persist_le {
    ($($ty:ty),*) => {$(
        impl Persist for $ty {
            fn save(&self, w: &mut Writer) {
                w.raw(&self.to_le_bytes());
            }

            fn load(r: &mut Reader<'_>) -> Result<Self, StateError> {
                Ok(<$ty>::from_le_bytes(r.array()?))
            }
        }
    )*};
}
persist_le!(u8, u16, u32, u64, i8, i16, i32, i64);

impl Persist for usize {
    fn save(&self, w: &mut Writer) {
        w.u64(u64::try_from(*self).unwrap_or(u64::MAX));
    }

    fn load(r: &mut Reader<'_>) -> Result<Self, StateError> {
        Self::try_from(r.u64()?).map_err(|_| StateError::Corrupt("index too large"))
    }
}

impl Persist for bool {
    fn save(&self, w: &mut Writer) {
        w.u8(u8::from(*self));
    }

    fn load(r: &mut Reader<'_>) -> Result<Self, StateError> {
        match r.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(StateError::Corrupt("bool")),
        }
    }
}

impl Persist for f32 {
    fn save(&self, w: &mut Writer) {
        w.u32(self.to_bits());
    }

    fn load(r: &mut Reader<'_>) -> Result<Self, StateError> {
        Ok(Self::from_bits(r.u32()?))
    }
}

impl Persist for f64 {
    fn save(&self, w: &mut Writer) {
        w.u64(self.to_bits());
    }

    fn load(r: &mut Reader<'_>) -> Result<Self, StateError> {
        Ok(Self::from_bits(r.u64()?))
    }
}

impl Persist for String {
    fn save(&self, w: &mut Writer) {
        w.count(self.len());
        w.raw(self.as_bytes());
    }

    fn load(r: &mut Reader<'_>) -> Result<Self, StateError> {
        let len = r.count()?;
        let bytes = r.take(len)?;
        Self::from_utf8(bytes.to_vec()).map_err(|_| StateError::Corrupt("string"))
    }
}

impl<T: Persist> Persist for Option<T> {
    fn save(&self, w: &mut Writer) {
        match self {
            None => w.u8(0),
            Some(value) => {
                w.u8(1);
                value.save(w);
            }
        }
    }

    fn load(r: &mut Reader<'_>) -> Result<Self, StateError> {
        match r.u8()? {
            0 => Ok(None),
            1 => Ok(Some(T::load(r)?)),
            _ => Err(StateError::Corrupt("option")),
        }
    }
}

/// Writes the length of `items`, then each.
fn save_all<'a, T: Persist + 'a>(w: &mut Writer, len: usize, items: impl Iterator<Item = &'a T>) {
    w.count(len);
    items.for_each(|item| item.save(w));
}

/// Reads what [`save_all`] wrote into any collection.
fn load_all<T: Persist, C: FromIterator<T>>(r: &mut Reader<'_>) -> Result<C, StateError> {
    let len = r.count()?;
    (0..len).map(|_| T::load(r)).collect()
}

impl<T: Persist> Persist for Vec<T> {
    fn save(&self, w: &mut Writer) {
        save_all(w, self.len(), self.iter());
    }

    fn load(r: &mut Reader<'_>) -> Result<Self, StateError> {
        load_all(r)
    }
}

impl<T: Persist> Persist for VecDeque<T> {
    fn save(&self, w: &mut Writer) {
        save_all(w, self.len(), self.iter());
    }

    fn load(r: &mut Reader<'_>) -> Result<Self, StateError> {
        load_all(r)
    }
}

impl<T: Persist, const N: usize> Persist for [T; N] {
    fn save(&self, w: &mut Writer) {
        save_all(w, N, self.iter());
    }

    fn load(r: &mut Reader<'_>) -> Result<Self, StateError> {
        let items: Vec<T> = load_all(r)?;
        items
            .try_into()
            .map_err(|_| StateError::Corrupt("array length"))
    }
}

impl<T: Persist> Persist for Box<T> {
    fn save(&self, w: &mut Writer) {
        T::save(self, w);
    }

    fn load(r: &mut Reader<'_>) -> Result<Self, StateError> {
        T::load(r).map(Self::new)
    }
}

impl<T: Persist> Persist for Rc<T> {
    fn save(&self, w: &mut Writer) {
        T::save(self, w);
    }

    fn load(r: &mut Reader<'_>) -> Result<Self, StateError> {
        T::load(r).map(Self::new)
    }
}

impl<T: Persist + Copy> Persist for Cell<T> {
    fn save(&self, w: &mut Writer) {
        self.get().save(w);
    }

    fn load(r: &mut Reader<'_>) -> Result<Self, StateError> {
        T::load(r).map(Self::new)
    }
}

impl<A: Persist, B: Persist> Persist for (A, B) {
    fn save(&self, w: &mut Writer) {
        self.0.save(w);
        self.1.save(w);
    }

    fn load(r: &mut Reader<'_>) -> Result<Self, StateError> {
        Ok((A::load(r)?, B::load(r)?))
    }
}

impl<A: Persist, B: Persist, C: Persist> Persist for (A, B, C) {
    fn save(&self, w: &mut Writer) {
        self.0.save(w);
        self.1.save(w);
        self.2.save(w);
    }

    fn load(r: &mut Reader<'_>) -> Result<Self, StateError> {
        Ok((A::load(r)?, B::load(r)?, C::load(r)?))
    }
}

impl<K: Persist + Ord, V: Persist> Persist for BTreeMap<K, V> {
    fn save(&self, w: &mut Writer) {
        w.count(self.len());
        for (key, value) in self {
            key.save(w);
            value.save(w);
        }
    }

    fn load(r: &mut Reader<'_>) -> Result<Self, StateError> {
        load_all::<(K, V), _>(r)
    }
}

impl<T: Persist + Ord> Persist for BTreeSet<T> {
    fn save(&self, w: &mut Writer) {
        w.count(self.len());
        for value in self {
            value.save(w);
        }
    }

    fn load(r: &mut Reader<'_>) -> Result<Self, StateError> {
        load_all::<T, _>(r)
    }
}

/// A hash map is written in key order, so the same map always gives the same bytes.
impl<K, V, S> Persist for HashMap<K, V, S>
where
    K: Persist + Ord + Hash,
    V: Persist,
    S: BuildHasher + Default,
{
    fn save(&self, w: &mut Writer) {
        let mut entries: Vec<_> = self.iter().collect();
        entries.sort_unstable_by(|a, b| a.0.cmp(b.0));
        w.count(entries.len());
        for (key, value) in entries {
            key.save(w);
            value.save(w);
        }
    }

    fn load(r: &mut Reader<'_>) -> Result<Self, StateError> {
        load_all::<(K, V), _>(r)
    }
}

/// A variable table is written in key order, as a hash map is.
impl<V: Persist> Persist for crate::var_table::VarTable<V> {
    fn save(&self, w: &mut Writer) {
        let mut entries: Vec<_> = self.iter().collect();
        entries.sort_unstable_by_key(|&(key, _)| key);
        w.count(entries.len());
        for (key, value) in entries {
            key.save(w);
            value.save(w);
        }
    }

    fn load(r: &mut Reader<'_>) -> Result<Self, StateError> {
        load_all::<(u32, V), _>(r)
    }
}
