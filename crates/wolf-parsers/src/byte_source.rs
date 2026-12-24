//! A seekable, read-only run of bytes: what an archive is read from.
//!
//! The parsers never open files (no platform access lives in this crate): a
//! front end hands them a [`ByteSource`], which may be memory or a file it
//! reads by position. Memory implements it, so the byte-slice APIs stay.

use std::io;
use std::sync::Arc;

/// A fixed-length run of bytes read by position.
///
/// A source is read through `&self`, so one open file can serve every read of
/// an archive. A read that the source cannot serve in full is an error: a
/// short read never hands back fewer bytes than asked for.
///
/// A source is `Send + Sync`: it is shared as an `Arc<dyn ByteSource>`, and several threads may
/// read it at once (the entries of an archive read and decoded in parallel). A source with a
/// single read position serializes its own reads; one that reads by position needs no lock.
pub trait ByteSource: Send + Sync {
    /// The length of the source in bytes, as of when it was opened.
    fn len(&self) -> u64;

    /// Whether the source holds no bytes.
    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Fills `buf` with the bytes starting at `offset`.
    ///
    /// # Errors
    ///
    /// The range `offset..offset + buf.len()` is not wholly inside the source
    /// ([`io::ErrorKind::UnexpectedEof`]), or the medium failed.
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()>;

    /// How many bytes of the source this value keeps in memory, for a memory
    /// report: all of them for a source that is memory, none for one that
    /// reads from storage.
    fn resident_bytes(&self) -> usize {
        0
    }
}

fn out_of_range() -> io::Error {
    io::Error::new(
        io::ErrorKind::UnexpectedEof,
        "read past the end of the source",
    )
}

impl ByteSource for [u8] {
    fn len(&self) -> u64 {
        u64::try_from(<[u8]>::len(self)).unwrap_or(u64::MAX)
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        let start = usize::try_from(offset).map_err(|_| out_of_range())?;
        let end = start.checked_add(buf.len()).ok_or_else(out_of_range)?;
        buf.copy_from_slice(self.get(start..end).ok_or_else(out_of_range)?);
        Ok(())
    }

    fn resident_bytes(&self) -> usize {
        <[u8]>::len(self)
    }
}

impl ByteSource for Vec<u8> {
    fn len(&self) -> u64 {
        // Named, so that it cannot resolve to this trait's own `len`.
        u64::try_from(Vec::len(self)).unwrap_or(u64::MAX)
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        self.as_slice().read_at(offset, buf)
    }

    fn resident_bytes(&self) -> usize {
        self.capacity()
    }
}

impl<T: ByteSource + ?Sized> ByteSource for &T {
    fn len(&self) -> u64 {
        (**self).len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        (**self).read_at(offset, buf)
    }

    fn resident_bytes(&self) -> usize {
        (**self).resident_bytes()
    }
}

impl<T: ByteSource + ?Sized> ByteSource for Box<T> {
    fn len(&self) -> u64 {
        (**self).len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        (**self).read_at(offset, buf)
    }

    fn resident_bytes(&self) -> usize {
        (**self).resident_bytes()
    }
}

impl<T: ByteSource + ?Sized> ByteSource for Arc<T> {
    fn len(&self) -> u64 {
        (**self).len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        (**self).read_at(offset, buf)
    }

    fn resident_bytes(&self) -> usize {
        (**self).resident_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_serves_exact_ranges_and_refuses_the_rest() {
        let data: Vec<u8> = (0..10).collect();
        let mut buf = [0u8; 3];
        data.read_at(4, &mut buf).unwrap();
        assert_eq!(buf, [4, 5, 6]);
        data.read_at(7, &mut buf).unwrap();
        assert_eq!(buf, [7, 8, 9]);
        for offset in [8, 10, 11, u64::MAX, u64::MAX - 1] {
            let error = data.read_at(offset, &mut buf).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof, "{offset}");
        }
        // An empty read at the end is a read of nothing.
        data.read_at(10, &mut []).unwrap();
        assert_eq!(ByteSource::len(&data), 10);
        assert!(ByteSource::is_empty(&Vec::<u8>::new()));
    }

    #[test]
    fn memory_reports_the_bytes_it_holds() {
        let data: Vec<u8> = Vec::with_capacity(64);
        assert_eq!(ByteSource::resident_bytes(&data), 64);
        assert_eq!(ByteSource::resident_bytes(&[1u8, 2, 3][..]), 3);
        let shared: Arc<dyn ByteSource> = Arc::new(data);
        assert_eq!(shared.resident_bytes(), 64);
    }

    #[test]
    fn pointers_to_a_source_are_sources() {
        let data = vec![1u8, 2, 3];
        let slice: &[u8] = &data;
        let shared: Arc<dyn ByteSource> = Arc::new(data.clone());
        let boxed: Box<dyn ByteSource> = Box::new(data.clone());
        let sources: [&dyn ByteSource; 3] = [&slice, &shared, &boxed];
        for source in sources {
            let mut buf = [0u8; 2];
            source.read_at(1, &mut buf).unwrap();
            assert_eq!((source.len(), buf), (3, [2, 3]));
        }
    }

    #[test]
    fn a_shared_source_is_read_from_several_threads_at_once() {
        let data: Vec<u8> = (0..=255).cycle().take(4096).collect();
        let shared: Arc<dyn ByteSource> = Arc::new(data.clone());
        std::thread::scope(|scope| {
            for start in [0usize, 1000, 2000, 3000] {
                let shared = Arc::clone(&shared);
                let expected = &data[start..start + 1000];
                scope.spawn(move || {
                    let mut buf = vec![0u8; 1000];
                    shared.read_at(start as u64, &mut buf).unwrap();
                    assert_eq!(buf, expected);
                });
            }
        });
    }

    /// A source on storage: it keeps nothing in memory, so it takes the default report.
    struct Storage;

    impl ByteSource for Storage {
        fn len(&self) -> u64 {
            4
        }

        fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
            buf.fill(u8::try_from(offset).unwrap_or(0));
            Ok(())
        }
    }

    #[test]
    fn boxed_and_shared_sources_answer_as_their_source() {
        let data: Vec<u8> = Vec::with_capacity(16);
        let resident = data.resident_bytes();
        let boxed: Box<dyn ByteSource> = Box::new(data);
        assert_eq!((boxed.len(), boxed.resident_bytes()), (0, resident));
        let shared: Arc<dyn ByteSource> = Arc::new(Storage);
        assert_eq!((shared.len(), shared.resident_bytes()), (4, 0));
        let by_ref = &Storage;
        assert_eq!((by_ref.len(), by_ref.resident_bytes()), (4, 0));
        let mut buf = [0u8; 2];
        Box::new(Storage).read_at(3, &mut buf).unwrap();
        assert_eq!(buf, [3, 3]);
        by_ref.read_at(1, &mut buf).unwrap();
        assert_eq!(buf, [1, 1]);
    }
}
