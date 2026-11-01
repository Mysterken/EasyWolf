// crates/wolf-host/src/file_source.rs
//! A file on disk as a [`ByteSource`]: an archive read by byte ranges, so a game's
//! `.wolf` files stay on disk instead of in memory.
//!
//! The file is opened once and read by position: no seek offset is shared between reads, and no
//! read-ahead buffer is kept (each read goes straight into the caller's buffer). A file that is
//! cut short or replaced after it was opened fails the read that reaches past its new end; it
//! never yields bytes from beyond it.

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
    /// The length when the file was opened.
    len: u64,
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
        Ok(Self {
            #[cfg(any(unix, windows))]
            file,
            #[cfg(not(any(unix, windows)))]
            file: Mutex::new(file),
            len: metadata.len(),
        })
    }
}

impl ByteSource for FileSource {
    fn len(&self) -> u64 {
        self.len
    }

    #[cfg(unix)]
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        // Repeats a read that was cut short and one that was interrupted.
        std::os::unix::fs::FileExt::read_exact_at(&self.file, buf, offset)
    }

    #[cfg(windows)]
    fn read_at(&self, offset: u64, mut buf: &mut [u8]) -> io::Result<()> {
        let mut offset = offset;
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
    fn what_is_not_a_regular_file_is_refused() {
        let dir = std::env::temp_dir();
        assert!(FileSource::open(&dir).is_err());
        assert!(FileSource::open(&dir.join("easywolf-no-such-file")).is_err());
    }
}
