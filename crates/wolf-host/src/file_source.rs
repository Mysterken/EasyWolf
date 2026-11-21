//! A file on disk as a [`ByteSource`]: an archive read by byte ranges, so a game's
//! `.wolf` files stay on disk instead of in memory.
//!
//! The file is opened once and read by position: no seek offset is shared between reads, and no
//! read-ahead buffer is kept (each read goes straight into the caller's buffer). A file that is
//! cut short or replaced after it was opened fails the read that reaches past its new end; it
//! never yields bytes from beyond it.
//!
//! Reads by position (`pread` on Unix and Android, `seek_read` on Windows) take no lock, so the
//! entries of one archive are read from several threads at once, each from the system's page
//! cache. The file is not memory-mapped: a mapping is `unsafe` to create (another process may cut
//! the file short under it, which faults instead of failing a read), and a positional read
//! costs one copy the decoder needs anyway. Elsewhere the file sits behind a lock and is read
//! through a seek.

use std::fs::File;
use std::io;
use std::path::Path;
#[cfg(not(any(unix, windows)))]
use std::sync::Mutex;

use wolf_parsers::ByteSource;

/// An open file, read by position.
#[derive(Debug)]
pub struct FileSource {
    #[cfg(any(unix, windows))]
    file: File,
    /// Where there is no read by position the file is read through a seek, one reader at a time.
    #[cfg(not(any(unix, windows)))]
    file: Mutex<File>,
    /// Where the source starts in the file: 0 for a whole file, the offset of a window
    /// ([`Self::from_range`]).
    start: u64,
    /// The length when the file was opened, or of the window.
    len: u64,
    /// Whether the source is a window of the file, read up to its own end only; a whole file is
    /// read up to wherever it ends now (it fails a read past a new, shorter end).
    window: bool,
}

impl FileSource {
    /// Opens the file at `path`.
    ///
    /// # Errors
    ///
    /// The file cannot be opened, or is not a regular file.
    pub fn open(path: &Path) -> io::Result<Self> {
        Self::from_file(File::open(path)?)
    }

    /// The source of an open `file`.
    ///
    /// # Errors
    ///
    /// `file` is not a regular file, or its length is unknown.
    pub fn from_file(file: File) -> io::Result<Self> {
        let metadata = file.metadata()?;
        if !metadata.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "not a regular file",
            ));
        }
        Ok(Self::new(file, 0, metadata.len(), false))
    }

    /// The `len` bytes of `file` from byte `start` on, as a source of their own: an asset stored
    /// inside a package (an APK) that the system hands out as the package's file and the asset's
    /// place in it. Offsets of a read count from `start`; a read never reaches outside the window.
    ///
    /// # Errors
    ///
    /// `start + len` overflows.
    pub fn from_range(file: File, start: u64, len: u64) -> io::Result<Self> {
        if start.checked_add(len).is_none() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the range runs past the largest offset",
            ));
        }
        Ok(Self::new(file, start, len, true))
    }

    fn new(file: File, start: u64, len: u64, window: bool) -> Self {
        Self {
            #[cfg(any(unix, windows))]
            file,
            #[cfg(not(any(unix, windows)))]
            file: Mutex::new(file),
            start,
            len,
            window,
        }
    }

    /// Where a read of `count` bytes at `offset` (counted from the start of the source) lies in
    /// the file; an error when it reaches past the end of a window.
    fn file_offset(&self, offset: u64, count: usize) -> io::Result<u64> {
        let end = u64::try_from(count)
            .ok()
            .and_then(|count| offset.checked_add(count));
        let past_window = self.window && end.is_none_or(|end| end > self.len);
        if past_window || end.is_none() {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        self.start
            .checked_add(offset)
            .ok_or_else(|| io::ErrorKind::UnexpectedEof.into())
    }
}

impl ByteSource for FileSource {
    fn len(&self) -> u64 {
        self.len
    }

    #[cfg(unix)]
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        let offset = self.file_offset(offset, buf.len())?;
        // Repeats a read that was cut short and one that was interrupted.
        std::os::unix::fs::FileExt::read_exact_at(&self.file, buf, offset)
    }

    #[cfg(windows)]
    fn read_at(&self, offset: u64, mut buf: &mut [u8]) -> io::Result<()> {
        let mut offset = self.file_offset(offset, buf.len())?;
        while !buf.is_empty() {
            match std::os::windows::fs::FileExt::seek_read(&self.file, buf, offset) {
                Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(n) => {
                    buf = &mut buf[n..];
                    offset += n as u64;
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    #[cfg(not(any(unix, windows)))]
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        use std::io::{Read, Seek, SeekFrom};
        let offset = self.file_offset(offset, buf.len())?;
        let mut file = self
            .file
            .lock()
            .map_err(|_| io::Error::other("the file lock was poisoned"))?;
        file.seek(SeekFrom::Start(offset))?;
        file.read_exact(buf)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use std::io::Write;

    /// A scratch file under the system temp folder, removed on drop.
    struct Scratch(std::path::PathBuf);

    impl Scratch {
        fn new(tag: &str, bytes: &[u8]) -> Self {
            let path = std::env::temp_dir()
                .join(format!("easywolf-file-source-{}-{tag}", std::process::id()));
            File::create(&path).unwrap().write_all(bytes).unwrap();
            Self(path)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    #[test]
    fn a_file_reads_exact_ranges_by_position() {
        let data: Vec<u8> = (0..=255).cycle().take(100_000).collect();
        let scratch = Scratch::new("ranges", &data);
        let source = FileSource::open(&scratch.0).unwrap();
        assert_eq!(source.len(), 100_000);
        assert_eq!(source.resident_bytes(), 0);
        // Out of order, overlapping, empty and across the file's end.
        for (offset, len) in [(99_000usize, 1000usize), (0, 5), (3, 70_000), (100_000, 0)] {
            let mut buf = vec![0u8; len];
            source.read_at(offset as u64, &mut buf).unwrap();
            assert_eq!(buf, data[offset..offset + len]);
        }
        let mut buf = [0u8; 2];
        for offset in [99_999u64, 100_000] {
            let error = source.read_at(offset, &mut buf).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof, "{offset}");
        }
        // An offset no file has is an error too, of whichever kind the system gives.
        assert!(source.read_at(u64::MAX, &mut buf).is_err());
    }

    #[test]
    fn a_file_cut_short_after_it_was_opened_fails_the_read_past_its_end() {
        let scratch = Scratch::new("cut", &[7u8; 4096]);
        let source = FileSource::open(&scratch.0).unwrap();
        let mut buf = [0u8; 100];
        source.read_at(3900, &mut buf).unwrap();
        File::options()
            .write(true)
            .open(&scratch.0)
            .unwrap()
            .set_len(1000)
            .unwrap();
        // The length the source reports is the one it had; the read tells the truth.
        assert_eq!(source.len(), 4096);
        source.read_at(900, &mut buf).unwrap();
        let error = source.read_at(3900, &mut buf).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
        let error = source.read_at(950, &mut buf).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
    }

    #[test]
    fn a_window_of_a_file_reads_its_own_bytes_only() {
        let data: Vec<u8> = (0..=255).cycle().take(10_000).collect();
        let scratch = Scratch::new("window", &data);
        let file = File::open(&scratch.0).unwrap();
        let source = FileSource::from_range(file, 4000, 3000).unwrap();
        assert_eq!(source.len(), 3000);
        let mut buf = vec![0u8; 100];
        source.read_at(0, &mut buf).unwrap();
        assert_eq!(buf, data[4000..4100]);
        source.read_at(2900, &mut buf).unwrap();
        assert_eq!(buf, data[6900..7000]);
        // The file goes on past the window; the source does not.
        let error = source.read_at(2901, &mut buf).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
        assert!(source.read_at(u64::MAX, &mut buf).is_err());
        let file = File::open(&scratch.0).unwrap();
        assert!(FileSource::from_range(file, u64::MAX, 2).is_err());
    }

    #[test]
    fn several_threads_read_one_file_at_once() {
        let data: Vec<u8> = (0..=250).cycle().take(64 * 1024).collect();
        let scratch = Scratch::new("threads", &data);
        let source = std::sync::Arc::new(FileSource::open(&scratch.0).unwrap());
        std::thread::scope(|scope| {
            for worker in 0..8usize {
                let source = std::sync::Arc::clone(&source);
                let data = &data;
                scope.spawn(move || {
                    for round in 0..64usize {
                        let offset = (worker * 7919 + round * 1021) % (data.len() - 512);
                        let mut buf = [0u8; 512];
                        source.read_at(offset as u64, &mut buf).unwrap();
                        assert_eq!(buf[..], data[offset..offset + 512]);
                    }
                });
            }
        });
    }

    #[test]
    fn what_is_not_a_regular_file_is_refused() {
        let dir = std::env::temp_dir();
        assert!(FileSource::open(&dir).is_err());
        assert!(FileSource::open(&dir.join("easywolf-no-such-file")).is_err());
    }
}
