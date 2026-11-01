// crates/wolf-desktop/src/pacing_log.rs
//! The pacing CSV: rows are formatted into a buffer on the thread that plays and
//! handed to a writer thread every few seconds, so the file's latency (an
//! antivirus scan, a slow disk) never lands in a frame. The columns are those of
//! `wolf_host::pacing`.

use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use wolf_host::pacing::{CSV_HEADER, FrameRecord};

/// How often the buffered rows go to the writer thread.
pub const FLUSH_INTERVAL: Duration = Duration::from_secs(5);

/// Where the summary beside `csv` goes: `<csv>.summary.txt`.
pub fn summary_path(csv: &Path) -> PathBuf {
    let mut name = csv.as_os_str().to_owned();
    name.push(".summary.txt");
    PathBuf::from(name)
}

/// Whether a flush is due at `now`, the last one having been at `last`.
fn flush_due(last: Instant, now: Instant) -> bool {
    now.saturating_duration_since(last) >= FLUSH_INTERVAL
}

/// A CSV file written in the background.
#[derive(Debug)]
pub struct PacingLog {
    path: PathBuf,
    buffer: Vec<u8>,
    last_flush: Instant,
    sender: Option<Sender<Vec<u8>>>,
    writer: Option<JoinHandle<io::Result<()>>>,
}

impl PacingLog {
    /// Creates `path` (and the folders above it) and starts its writer.
    ///
    /// # Errors
    ///
    /// The file cannot be created.
    pub fn create(path: &Path, now: Instant) -> io::Result<Self> {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)?;
        }
        let mut file = File::create(path)?;
        let (sender, receiver) = mpsc::channel::<Vec<u8>>();
        let writer = thread::Builder::new()
            .name("pacing-log".to_owned())
            .spawn(move || {
                for chunk in receiver {
                    file.write_all(&chunk)?;
                    file.flush()?;
                }
                Ok(())
            })?;
        let mut buffer = Vec::with_capacity(64 * 1024);
        buffer.extend_from_slice(CSV_HEADER.as_bytes());
        buffer.push(b'\n');
        Ok(Self {
            path: path.to_owned(),
            buffer,
            last_flush: now,
            sender: Some(sender),
            writer: Some(writer),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Adds the row of `record`.
    pub fn push(&mut self, record: &FrameRecord) {
        // A Vec cannot fail to be written to.
        let _ = record.write_csv_row(&mut self.buffer);
    }

    /// Hands the buffered rows to the writer when [`FLUSH_INTERVAL`] has passed.
    pub fn flush_if_due(&mut self, now: Instant) {
        if flush_due(self.last_flush, now) {
            self.send_buffer();
            self.last_flush = now;
        }
    }

    fn send_buffer(&mut self) {
        if self.buffer.is_empty() {
            return;
        }
        let chunk = std::mem::replace(&mut self.buffer, Vec::with_capacity(64 * 1024));
        if let Some(sender) = &self.sender {
            // The writer only goes away after an I/O error, which `finish` reports.
            let _ = sender.send(chunk);
        }
    }

    /// Writes what is left and waits for the file to be complete.
    ///
    /// # Errors
    ///
    /// The writer's I/O error, if it had one.
    pub fn finish(&mut self) -> io::Result<()> {
        self.send_buffer();
        self.sender = None;
        match self.writer.take() {
            Some(writer) => writer
                .join()
                .unwrap_or_else(|_| Err(io::Error::other("the pacing log writer panicked"))),
            None => Ok(()),
        }
    }
}

impl Drop for PacingLog {
    fn drop(&mut self) {
        let _ = self.finish();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use wolf_host::pacing::{PacingStats, PresentTimes};

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("easywolf-pacing-log-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn record(stats: &mut PacingStats, ms: u64) -> FrameRecord {
        stats.end_frame(PresentTimes {
            at: Duration::from_millis(ms),
            acquire: Duration::from_micros(300),
            present: Duration::from_micros(200),
        })
    }

    #[test]
    fn the_summary_sits_beside_the_csv() {
        assert_eq!(
            summary_path(Path::new("logs/play-default-1.csv")),
            PathBuf::from("logs/play-default-1.csv.summary.txt")
        );
        assert_eq!(
            summary_path(Path::new("run")),
            PathBuf::from("run.summary.txt")
        );
    }

    #[test]
    fn a_flush_is_due_every_few_seconds() {
        let start = Instant::now();
        assert!(!flush_due(start, start));
        assert!(!flush_due(start, start + Duration::from_millis(4_999)));
        assert!(flush_due(start, start + FLUSH_INTERVAL));
        assert!(
            !flush_due(start + FLUSH_INTERVAL, start),
            "a clock that went back"
        );
    }

    #[test]
    fn the_file_gets_the_header_and_every_row_in_order() {
        let dir = scratch("rows");
        let path = dir.join("nested/run.csv");
        let start = Instant::now();
        let mut log = PacingLog::create(&path, start).unwrap();
        assert_eq!(log.path(), path);
        let mut stats = PacingStats::new(8);
        for n in 1..=3 {
            let record = record(&mut stats, n * 17);
            log.push(&record);
        }
        // A flush mid-run sends what there is; the rest goes at the end.
        log.flush_if_due(start + FLUSH_INTERVAL);
        let late = record(&mut stats, 60);
        log.push(&late);
        log.finish().unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], CSV_HEADER);
        assert_eq!(lines.len(), 5);
        assert!(lines[1].starts_with("17000,,"), "{}", lines[1]);
        assert!(lines[2].starts_with("34000,17000,"), "{}", lines[2]);
        assert!(lines[4].starts_with("60000,9000,"), "{}", lines[4]);
        // Finishing twice is harmless.
        log.finish().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rows_wait_in_memory_until_a_flush_is_due() {
        let dir = scratch("buffered");
        let path = dir.join("run.csv");
        let start = Instant::now();
        let mut log = PacingLog::create(&path, start).unwrap();
        let mut stats = PacingStats::new(4);
        let row = record(&mut stats, 17);
        log.push(&row);
        log.flush_if_due(start + Duration::from_secs(1));
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "",
            "nothing is written early"
        );
        log.finish().unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap().lines().count(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dropping_the_log_completes_the_file() {
        let dir = scratch("drop");
        let path = dir.join("run.csv");
        {
            let mut log = PacingLog::create(&path, Instant::now()).unwrap();
            let mut stats = PacingStats::new(4);
            let row = record(&mut stats, 17);
            log.push(&row);
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap().lines().count(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_path_that_cannot_be_created_is_an_error() {
        let dir = scratch("blocked");
        std::fs::create_dir_all(&dir).unwrap();
        // A file where a folder would have to be.
        std::fs::write(dir.join("file"), b"x").unwrap();
        assert!(PacingLog::create(&dir.join("file/run.csv"), Instant::now()).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
