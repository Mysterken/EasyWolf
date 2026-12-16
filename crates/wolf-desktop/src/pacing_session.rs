//! The desktop's pacing measurements: the front end's clock turned into the
//! `Duration`s `wolf_host::pacing` wants, the CSV log, the live overlay figures
//! and the summary on exit.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use wolf_host::pacing::{DEFAULT_CAPACITY, DisplayFacts, PacingStats, PresentTimes, TickBatch};
use wolf_render::PacingHud;

use crate::pacing_log::{PacingLog, summary_path};

/// How the overlay's figures are refreshed: once per this many presented frames.
const HUD_EVERY_FRAMES: u64 = 30;

/// What a presenter measured for the frame it was asked to show.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PresentTiming {
    /// False when nothing was shown (a minimized window, a lost swapchain).
    pub shown: bool,
    /// Time blocked getting the frame to draw into (the vsync wait on most backends).
    pub acquire: Duration,
    /// Time submitting the frame and presenting it.
    pub present: Duration,
    /// The swapchain took the frame but no longer matches the window well: present again,
    /// changed or not.
    pub suboptimal: bool,
}

/// Collects the pacing of one run.
#[derive(Debug)]
pub struct PacingSession {
    started: Instant,
    stats: PacingStats,
    log: Option<PacingLog>,
    facts: DisplayFacts,
    /// The frame count at the last HUD refresh; `None` while no HUD showed the figures.
    hud_frame: Option<u64>,
    finished: bool,
}

impl PacingSession {
    /// A session whose clock starts at `started`; `log_path` is the CSV to write,
    /// if any (a file that cannot be created is reported and skipped).
    pub fn new(started: Instant, log_path: Option<&Path>) -> Self {
        let log = log_path.and_then(|path| match PacingLog::create(path, started) {
            Ok(log) => Some(log),
            Err(error) => {
                eprintln!(
                    "warning: cannot write the pacing log {}: {error}",
                    path.display()
                );
                None
            }
        });
        Self {
            started,
            stats: PacingStats::new(DEFAULT_CAPACITY),
            log,
            facts: DisplayFacts::default(),
            hud_frame: None,
            finished: false,
        }
    }

    fn since_start(&self, at: Instant) -> Duration {
        at.saturating_duration_since(self.started)
    }

    /// Where the CSV goes, when there is one.
    pub fn log_path(&self) -> Option<PathBuf> {
        self.log.as_ref().map(|log| log.path().to_owned())
    }

    /// The display and schedule facts the summary starts with.
    pub fn set_facts(&mut self, facts: DisplayFacts) {
        self.facts = facts;
    }

    /// A key, mouse or touch event arrived.
    pub fn note_input(&mut self, now: Instant) {
        self.stats.note_input(self.since_start(now));
    }

    /// A wake-up ran `ticks` ticks, the first due at `due`, `interval` apart,
    /// starting at `ran_at` and taking `spent`.
    pub fn note_ticks(
        &mut self,
        due: Instant,
        interval: Duration,
        ran_at: Instant,
        ticks: u32,
        spent: Duration,
    ) {
        self.stats.note_ticks(TickBatch {
            due: self.since_start(due),
            interval,
            ran_at: self.since_start(ran_at),
            ticks,
            spent,
        });
    }

    /// `render()` took `spent`.
    pub fn note_render(&mut self, spent: Duration) {
        self.stats.note_render(spent);
    }

    /// A redraw at `now` presented nothing, the screen showing its frame already
    /// ([`PacingStats::note_skipped`]).
    pub fn frame_skipped(&mut self, now: Instant) {
        self.stats.note_skipped();
        if let Some(log) = &mut self.log {
            // Rows from before a long still scene do not wait for it to end.
            log.flush_if_due(now);
        }
    }

    /// A frame was presented and the present returned at `now`. Returns the HUD's
    /// figures when they should be refreshed, and only while `hud_needs_pacing`: the
    /// overlay is open or the detailed performance pill is showing.
    pub fn frame_presented(
        &mut self,
        now: Instant,
        timing: PresentTiming,
        hud_needs_pacing: bool,
    ) -> Option<PacingHud> {
        let record = self.stats.end_frame(PresentTimes {
            at: self.since_start(now),
            acquire: timing.acquire,
            present: timing.present,
        });
        if let Some(log) = &mut self.log {
            log.push(&record);
            log.flush_if_due(now);
        }
        if !hud_needs_pacing {
            self.hud_frame = None;
            return None;
        }
        let frames = self.stats.frames();
        let due = self
            .hud_frame
            .is_none_or(|last| frames.saturating_sub(last) >= HUD_EVERY_FRAMES);
        due.then(|| {
            self.hud_frame = Some(frames);
            self.stats.hud()
        })
    }

    /// Writes what is left of the log and, when there is one, the summary beside
    /// it and on stderr. Once only.
    pub fn finish(&mut self) {
        if std::mem::replace(&mut self.finished, true) {
            return;
        }
        let Some(mut log) = self.log.take() else {
            return;
        };
        let path = log.path().to_owned();
        if let Err(error) = log.finish() {
            eprintln!(
                "warning: the pacing log {} is incomplete: {error}",
                path.display()
            );
        }
        let text = self.stats.summary().to_text(&self.facts);
        eprintln!("\nPacing summary\n{text}");
        let summary = summary_path(&path);
        match std::fs::write(&summary, &text) {
            Ok(()) => eprintln!(
                "Pacing log:     {}\nPacing summary: {}",
                path.display(),
                summary.display()
            ),
            Err(error) => eprintln!("warning: cannot write {}: {error}", summary.display()),
        }
    }
}

impl Drop for PacingSession {
    fn drop(&mut self) {
        self.finish();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "easywolf-pacing-session-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn timing() -> PresentTiming {
        PresentTiming {
            shown: true,
            acquire: Duration::from_micros(300),
            present: Duration::from_micros(200),
            suboptimal: false,
        }
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn a_run_writes_the_csv_and_a_summary_that_starts_with_the_facts() {
        let dir = scratch("run");
        let csv = dir.join("logs/run.csv");
        let start = Instant::now();
        let mut session = PacingSession::new(start, Some(&csv));
        let mut facts = DisplayFacts::default();
        facts.push("monitor", "240.000 Hz");
        session.set_facts(facts);
        assert_eq!(session.log_path(), Some(csv.clone()));
        for n in 1..=5u64 {
            session.note_input(start + ms(n * 17 - 8));
            session.note_ticks(start + ms(n * 17 - 1), ms(17), start + ms(n * 17), 1, ms(1));
            session.note_render(Duration::from_micros(2_000));
            session.frame_presented(start + ms(n * 17 + 2), timing(), false);
        }
        session.finish();
        let rows = std::fs::read_to_string(&csv).unwrap();
        assert_eq!(rows.lines().count(), 6, "header and five frames");
        let second = rows.lines().nth(2).unwrap();
        assert_eq!(second, "36000,17000,1,1000,1000,2000,300,200,10000");
        let summary = std::fs::read_to_string(summary_path(&csv)).unwrap();
        assert!(summary.starts_with("monitor: 240.000 Hz\n"), "{summary}");
        assert!(summary.contains("frames: 5"), "{summary}");
        // A second finish changes nothing.
        session.finish();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn without_a_log_nothing_is_written_or_summarised() {
        let start = Instant::now();
        let mut session = PacingSession::new(start, None);
        assert_eq!(session.log_path(), None);
        session.frame_presented(start + ms(17), timing(), false);
        session.finish();
    }

    #[test]
    fn a_log_that_cannot_be_created_is_skipped() {
        let dir = scratch("blocked");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("file"), b"x").unwrap();
        let session = PacingSession::new(Instant::now(), Some(&dir.join("file/run.csv")));
        assert_eq!(session.log_path(), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_overlay_figures_come_when_it_opens_and_every_thirty_frames() {
        let start = Instant::now();
        let mut session = PacingSession::new(start, None);
        let mut at = 0;
        let mut frame = |session: &mut PacingSession, open: bool| {
            at += 17;
            session.frame_presented(start + ms(at), timing(), open)
        };
        // Closed: never.
        assert_eq!(frame(&mut session, false), None);
        // Opening gives figures at once, then every 30th frame.
        assert!(frame(&mut session, true).is_some());
        for _ in 0..29 {
            assert_eq!(frame(&mut session, true), None);
        }
        assert!(frame(&mut session, true).is_some());
        // Closing and opening again refreshes at once.
        assert_eq!(frame(&mut session, false), None);
        assert!(frame(&mut session, true).is_some());
    }

    #[test]
    fn the_detailed_pill_gets_the_low_figures_without_the_overlay() {
        let start = Instant::now();
        let mut session = PacingSession::new(start, None);
        assert_eq!(
            session.frame_presented(start + ms(17), timing(), false),
            None
        );
        // Detailed pill on, overlay never opened: the 1% low has its source figure.
        let hud = session
            .frame_presented(start + ms(34), timing(), true)
            .expect("figures");
        assert_eq!(hud.present_p99_us, 17_000);
        assert_eq!(
            session.frame_presented(start + ms(51), timing(), false),
            None
        );
    }

    #[test]
    fn the_overlay_counts_the_late_and_double_ticks() {
        let start = Instant::now();
        let mut session = PacingSession::new(start, None);
        // A tick 6 ms late, then a wake-up of two.
        session.note_ticks(start + ms(10), ms(17), start + ms(16), 1, ms(1));
        session.frame_presented(start + ms(20), timing(), false);
        session.note_ticks(start + ms(27), ms(17), start + ms(27), 2, ms(2));
        let hud = session
            .frame_presented(start + ms(40), timing(), true)
            .expect("figures");
        assert_eq!((hud.late_1ms, hud.late_4ms, hud.double_ticks), (1, 1, 1));
        assert_eq!(hud.present_p95_us, 20_000);
    }

    #[test]
    fn a_still_interval_is_counted_and_not_read_as_a_late_present() {
        let dir = scratch("still");
        let csv = dir.join("run.csv");
        let start = Instant::now();
        let mut session = PacingSession::new(start, Some(&csv));
        let mut at = 0;
        let mut present = |session: &mut PacingSession, after: u64| {
            at += after;
            session.frame_presented(start + ms(at), timing(), true)
        };
        for _ in 0..10 {
            present(&mut session, 17);
        }
        // Two seconds of a still screen, with a key that changed nothing.
        for n in 0..120 {
            session.note_input(start + ms(170 + n * 17));
            session.note_ticks(
                start + ms(170 + n * 17),
                ms(17),
                start + ms(170 + n * 17),
                1,
                ms(1),
            );
            session.frame_skipped(start + ms(170 + n * 17));
        }
        present(&mut session, 2_057);
        for _ in 0..40 {
            present(&mut session, 17);
        }
        let summary = session.stats.summary();
        assert_eq!(summary.frames, 51);
        assert_eq!(summary.ticks, 120, "the ticks ran");
        assert_eq!(summary.skipped_frames, 120);
        assert_eq!(
            summary.interval.count, 49,
            "neither the first nor the one after"
        );
        assert_eq!(
            (summary.interval.p99, summary.interval.max),
            (17_000, 17_000)
        );
        assert_eq!(summary.irregular_intervals, 0);
        assert_eq!(summary.input_latency.count, 0);
        session.finish();
        let rows = std::fs::read_to_string(&csv).unwrap();
        // The resumed frame carries no interval and none of the still frames' work.
        assert_eq!(rows.lines().nth(11), Some("2227000,,0,0,0,0,300,200,"));
        let text = std::fs::read_to_string(summary_path(&csv)).unwrap();
        assert!(text.contains("static frames not presented: 120"), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
