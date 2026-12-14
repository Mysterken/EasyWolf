//! Bytes the page keeps outside the module's linear memory. A wasm32 module addresses at most
//! 4 GiB and its memory never shrinks, so a large game is not copied into it: each file stays in
//! a `Uint8Array` on the JavaScript heap, and [`JsBytesSource`] copies out the ranges asked for.
//!
//! The arrays are kept in a table of the thread and a source only names its entry, which makes it
//! `Send + Sync` as [`ByteSource`] requires without any unsafe code: a source is readable on the
//! thread that made it, the page's only one. Off wasm32 the table holds `Vec<u8>`s, so that the
//! same code runs under `cargo test`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::io;
use std::sync::atomic::{AtomicU64, Ordering};

use wolf_parsers::ByteSource;

#[cfg(target_arch = "wasm32")]
type Buffer = js_sys::Uint8Array;
#[cfg(not(target_arch = "wasm32"))]
type Buffer = Vec<u8>;

thread_local! {
    static BUFFERS: RefCell<HashMap<u64, Buffer>> = RefCell::default();
}

/// A [`ByteSource`] over bytes held by the JavaScript heap. Dropping it lets go of them.
#[derive(Debug)]
pub struct JsBytesSource {
    id: u64,
    len: u64,
}

impl JsBytesSource {
    /// The source over `array`, which is kept as it is: nothing is copied.
    #[cfg(target_arch = "wasm32")]
    pub fn from_js(array: js_sys::Uint8Array) -> Self {
        let len = u64::from(array.length());
        Self::keep(array, len)
    }

    /// The source over a copy of `array` (off wasm32 there is no JavaScript heap to leave it on).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn from_js(array: js_sys::Uint8Array) -> Self {
        Self::from_vec(array.to_vec())
    }

    /// The source over `bytes`, moved to the JavaScript heap: the module's copy is freed.
    pub fn from_vec(bytes: Vec<u8>) -> Self {
        let len = bytes.len() as u64;
        #[cfg(target_arch = "wasm32")]
        let bytes = js_sys::Uint8Array::from(bytes.as_slice());
        Self::keep(bytes, len)
    }

    fn keep(buffer: Buffer, len: u64) -> Self {
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        BUFFERS.with_borrow_mut(|buffers| buffers.insert(id, buffer));
        Self { id, len }
    }
}

impl Drop for JsBytesSource {
    fn drop(&mut self) {
        // The table may be gone already when the thread ends.
        let _ = BUFFERS.try_with(|buffers| buffers.borrow_mut().remove(&self.id));
    }
}

fn out_of_range() -> io::Error {
    io::Error::new(
        io::ErrorKind::UnexpectedEof,
        "read past the end of the source",
    )
}

/// Fills `buf` with the bytes of `array` from `start`.
#[cfg(target_arch = "wasm32")]
fn copy_range(array: &Buffer, start: u64, buf: &mut [u8]) -> io::Result<()> {
    let start = u32::try_from(start).map_err(|_| out_of_range())?;
    let end = u32::try_from(buf.len())
        .ok()
        .and_then(|len| start.checked_add(len))
        .ok_or_else(out_of_range)?;
    let range = array.subarray(start, end);
    // Shorter when the page has taken the array's memory away; `copy_to` would panic.
    if range.length() != end - start {
        return Err(out_of_range());
    }
    range.copy_to(buf);
    Ok(())
}

/// Fills `buf` with the bytes of `bytes` from `start`.
#[cfg(not(target_arch = "wasm32"))]
fn copy_range(bytes: &Buffer, start: u64, buf: &mut [u8]) -> io::Result<()> {
    bytes.read_at(start, buf)
}

impl ByteSource for JsBytesSource {
    fn len(&self) -> u64 {
        self.len
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        offset
            .checked_add(buf.len() as u64)
            .filter(|&end| end <= self.len)
            .ok_or_else(out_of_range)?;
        BUFFERS.with_borrow(|buffers| {
            let buffer = buffers.get(&self.id).ok_or_else(out_of_range)?;
            copy_range(buffer, offset, buf)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn held() -> usize {
        BUFFERS.with_borrow(HashMap::len)
    }

    #[test]
    fn a_source_reads_ranges_and_lets_go_when_dropped() {
        let before = held();
        let source = JsBytesSource::from_vec(b"0123456789".to_vec());
        assert_eq!((source.len(), source.resident_bytes()), (10, 0));
        assert_eq!(held(), before + 1);

        let mut middle = [0; 4];
        source.read_at(3, &mut middle).unwrap();
        assert_eq!(&middle, b"3456");
        source.read_at(10, &mut []).unwrap();
        for past in [7, u64::MAX] {
            let error = source.read_at(past, &mut middle).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof, "{past}");
        }

        drop(source);
        assert_eq!(held(), before);
    }
}
