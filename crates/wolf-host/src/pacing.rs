//! Frame pacing statistics: when ticks run and frames are presented, measured
//! by a front end and reduced here. Pure: no clock, no I/O of its own. The
//! front end reads its monotonic clock and passes [`Duration`]s measured from
//! one fixed start, so the collector is tested with invented times.
//!
//! The collector keeps one [`FrameRecord`] per presented frame in a bounded
//! ring (the last [`DEFAULT_CAPACITY`] frames by default), allocated once; the
//! counters (`late_ticks_*`, `double_tick_wakes`, ...) are cumulative over the
//! whole run, the percentiles and the irregular-interval count cover the ring.
//!
//! # How a front end feeds it
//!
//! * [`PacingStats::note_input`] when a key or mouse event arrives;
//! * [`PacingStats::note_ticks`] after each wake-up that ran ticks;
//! * [`PacingStats::note_render`] after `render()`;
//! * [`PacingStats::end_frame`] when a present returns.
//!
//! # CSV schema
//!
//! One row per presented frame, after the header line [`CSV_HEADER`]. Every
//! value is an integer count of microseconds unless stated; an empty field
//! means "not applicable".
//!
//! | column             | meaning                                                                 |
//! |--------------------|-------------------------------------------------------------------------|
//! | `t_us`             | when the present returned, µs since the front end's start                |
//! | `interval_us`      | µs since the previous present returned (empty on the first frame)        |
//! | `ticks`            | simulation ticks run since the previous present (0, 1, 2, ...)           |
//! | `tick_late_us`     | how late the first of those ticks ran: actual minus scheduled (0 if none)|
//! | `tick_us`          | time spent running those ticks                                           |
//! | `render_us`        | time spent in `render()` for this frame                                  |
//! | `acquire_us`       | time blocked in `get_current_texture` (the vsync wait on most backends)  |
//! | `present_us`       | time spent submitting and in `present()`                                 |
//! | `input_latency_us` | last key/mouse event consumed by a tick since the previous present, to   |
//! |                    | this present returning (empty when no input was consumed)                |
//!
//! # Summary text
//!
//! [`Summary::to_text`] prints the display facts first (`key: value` lines),
//! then the run totals (frames, ticks, run time), then one line per measured
//! quantity with `p50 / p95 / p99 / max` in milliseconds over the ring, then
//! the counters: late ticks (more than 1 ms and more than 4 ms after their
//! scheduled time), wake-ups that ran two or more ticks, presented frames with
//! no tick, and presents whose interval differs from the median by more than
//! 25 %.

use std::io::{self, Write};
use std::time::Duration;

use wolf_render::PacingHud;

/// Frames kept by [`PacingStats::new`].
pub const DEFAULT_CAPACITY: usize = 10_000;

/// The CSV header line, without the line break.
pub const CSV_HEADER: &str =
    "t_us,interval_us,ticks,tick_late_us,tick_us,render_us,acquire_us,present_us,input_latency_us";

/// "No value" in a [`FrameRecord`]'s microsecond fields.
const NONE: u32 = u32::MAX;

/// A tick that runs later than this after its scheduled time counts as late.
const LATE_SHORT: Duration = Duration::from_millis(1);
/// The second, coarser lateness threshold.
const LATE_LONG: Duration = Duration::from_millis(4);

/// Microseconds of `duration`, clamped below the [`NONE`] marker.
fn micros(duration: Duration) -> u32 {
    u32::try_from(duration.as_micros()).map_or(NONE - 1, |us| us.min(NONE - 1))
}

/// What was measured for one presented frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameRecord {
    /// When the present returned, µs since the start.
    pub at_us: u64,
    /// µs since the previous present returned; [`NONE`] on the first frame.
    interval_us: u32,
    /// Ticks run since the previous present.
    pub ticks: u32,
    /// How late the first of those ticks ran, µs.
    pub tick_late_us: u32,
    /// Time spent in those ticks, µs.
    pub tick_us: u32,
    /// Time spent drawing the frame, µs.
    pub render_us: u32,
    /// Time spent acquiring the display surface, µs.
    pub acquire_us: u32,
    /// Time spent presenting the frame, µs.
    pub present_us: u32,
    /// [`NONE`] when no input was consumed.
    input_latency_us: u32,
}

impl FrameRecord {
    /// µs since the previous present returned; `None` on the first frame.
    pub fn interval_us(&self) -> Option<u32> {
        (self.interval_us != NONE).then_some(self.interval_us)
    }

    /// Input-to-present latency, µs; `None` when no input was consumed.
    pub fn input_latency_us(&self) -> Option<u32> {
        (self.input_latency_us != NONE).then_some(self.input_latency_us)
    }

    /// Writes the row for [`CSV_HEADER`], with its line break.
    ///
    /// # Errors
    ///
    /// The writer's.
    pub fn write_csv_row(&self, out: &mut impl Write) -> io::Result<()> {
        write!(out, "{},", self.at_us)?;
        if let Some(interval) = self.interval_us() {
            write!(out, "{interval}")?;
        }
        write!(
            out,
            ",{},{},{},{},{},{},",
            self.ticks,
            self.tick_late_us,
            self.tick_us,
            self.render_us,
            self.acquire_us,
            self.present_us
        )?;
        if let Some(latency) = self.input_latency_us() {
            write!(out, "{latency}")?;
        }
        writeln!(out)
    }
}

/// Ticks one wake-up of the front end ran.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TickBatch {
    /// When the first of the ticks was scheduled.
    pub due: Duration,
    /// The schedule's step between ticks; tick `i` was due at `due + i * interval`.
    pub interval: Duration,
    /// When the ticks started to run.
    pub ran_at: Duration,
    /// Number of ticks run in the batch.
    pub ticks: u32,
    /// Time spent running all of them.
    pub spent: Duration,
}

/// What the front end measured for the frame it just presented.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PresentTimes {
    /// When the present returned.
    pub at: Duration,
    /// Time spent acquiring the display surface.
    pub acquire: Duration,
    /// Time spent presenting the frame.
    pub present: Duration,
}

/// Percentiles of one measured quantity, in microseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Percentiles {
    /// Number of samples the percentiles cover.
    pub count: usize,
    /// The median, µs.
    pub p50: u64,
    /// The 95th percentile, µs.
    pub p95: u64,
    /// The 99th percentile, µs.
    pub p99: u64,
    /// The largest sample, µs.
    pub max: u64,
}

/// Nearest-rank percentiles of `values` (reordered). All zero if empty.
fn percentiles(values: &mut [u32]) -> Percentiles {
    if values.is_empty() {
        return Percentiles::default();
    }
    values.sort_unstable();
    let rank = |percent: usize| {
        // ceil(percent / 100 * n), 1-based, as an index.
        let n = values.len();
        (n * percent).div_ceil(100).clamp(1, n) - 1
    };
    Percentiles {
        count: values.len(),
        p50: u64::from(values[rank(50)]),
        p95: u64::from(values[rank(95)]),
        p99: u64::from(values[rank(99)]),
        max: u64::from(values[values.len() - 1]),
    }
}

/// The statistics of a run, as [`PacingStats::summary`] reduces them.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Summary {
    /// Frames presented over the whole run.
    pub frames: u64,
    /// Frames the percentiles cover (the ring).
    pub window: usize,
    /// Ticks run over the whole run.
    pub ticks: u64,
    /// Time from the first frame to the last one.
    pub run_time: Duration,
    /// Time between two presents.
    pub interval: Percentiles,
    /// How late the first tick of a frame ran.
    pub tick_late: Percentiles,
    /// Time spent running the ticks of a frame.
    pub tick_work: Percentiles,
    /// Time spent drawing a frame.
    pub render: Percentiles,
    /// Time spent acquiring the display surface.
    pub acquire: Percentiles,
    /// Time spent presenting a frame.
    pub present: Percentiles,
    /// Time from an input event to the frame that shows it.
    pub input_latency: Percentiles,
    /// The median interval between presents, µs.
    pub median_interval_us: u64,
    /// Frames whose first tick ran more than 1 ms late.
    pub late_ticks_1ms: u64,
    /// Frames whose first tick ran more than 4 ms late.
    pub late_ticks_4ms: u64,
    /// Wake-ups that ran two ticks in one frame.
    pub double_tick_wakes: u64,
    /// Frames presented with no tick run since the previous present.
    pub zero_tick_frames: u64,
    /// Frame intervals far from the median interval.
    pub irregular_intervals: u64,
    /// Redraws that presented nothing, the screen showing their frame already.
    pub skipped_frames: u64,
}

/// What a front end knows about the display and the schedule, printed above
/// the statistics: `(label, value)` lines.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DisplayFacts {
    /// The `(label, value)` lines, in the order they were pushed.
    pub entries: Vec<(String, String)>,
}

impl DisplayFacts {
    /// Appends a `label`, `value` line.
    pub fn push(&mut self, label: &str, value: impl Into<String>) {
        self.entries.push((label.to_owned(), value.into()));
    }

    /// One `label: value` line per entry.
    pub fn to_text(&self) -> String {
        self.entries
            .iter()
            .map(|(label, value)| format!("{label}: {value}\n"))
            .collect()
    }
}

/// `us` microseconds as milliseconds with three decimals.
fn ms3(us: u64) -> String {
    format!("{}.{:03}", us / 1000, us % 1000)
}

impl Summary {
    /// The text written beside the CSV and to stderr on exit.
    pub fn to_text(&self, facts: &DisplayFacts) -> String {
        use std::fmt::Write as _;
        let mut text = facts.to_text();
        if !facts.entries.is_empty() {
            text.push('\n');
        }
        let _ = writeln!(
            text,
            "frames: {} (statistics over the last {})",
            self.frames, self.window
        );
        let _ = writeln!(text, "ticks: {}", self.ticks);
        let _ = writeln!(text, "run time: {:.3} s", self.run_time.as_secs_f64());
        let _ = writeln!(
            text,
            "\n{:<34}{:>10}{:>10}{:>10}{:>10}",
            "(ms)", "p50", "p95", "p99", "max"
        );
        let row = |text: &mut String, label: &str, p: &Percentiles| {
            let _ = writeln!(
                text,
                "{:<34}{:>10}{:>10}{:>10}{:>10}",
                label,
                ms3(p.p50),
                ms3(p.p95),
                ms3(p.p99),
                ms3(p.max)
            );
        };
        row(&mut text, "present interval", &self.interval);
        row(&mut text, "tick lateness (per frame)", &self.tick_late);
        row(&mut text, "tick work (per frame)", &self.tick_work);
        row(&mut text, "render", &self.render);
        row(&mut text, "get_current_texture (vsync)", &self.acquire);
        row(&mut text, "submit + present", &self.present);
        if self.input_latency.count > 0 {
            row(
                &mut text,
                &format!("input-to-present ({} frames)", self.input_latency.count),
                &self.input_latency,
            );
        } else {
            let _ = writeln!(text, "input-to-present: no input was consumed");
        }
        let _ = writeln!(text, "\nlate ticks >1 ms: {}", self.late_ticks_1ms);
        let _ = writeln!(text, "late ticks >4 ms: {}", self.late_ticks_4ms);
        let _ = writeln!(text, "double-tick wake-ups: {}", self.double_tick_wakes);
        let _ = writeln!(text, "frames with no tick: {}", self.zero_tick_frames);
        let _ = writeln!(
            text,
            "irregular present intervals (more than 25% from the median {} ms): {}",
            ms3(self.median_interval_us),
            self.irregular_intervals
        );
        let _ = writeln!(text, "static frames not presented: {}", self.skipped_frames);
        text
    }
}

/// Work noted since the previous present.
#[derive(Debug, Clone, Copy, Default)]
struct Pending {
    ticks: u32,
    late_us: u32,
    tick_us: u64,
    render_us: u64,
    /// The last input event a tick consumed.
    input: Option<Duration>,
}

/// How many of `batch`'s ticks ran more than `threshold` after their due time.
fn late_ticks(batch: &TickBatch, threshold: Duration) -> u64 {
    let Some(slack) = batch
        .ran_at
        .saturating_sub(batch.due)
        .checked_sub(threshold)
        .filter(|slack| !slack.is_zero())
    else {
        return 0;
    };
    let ticks = u64::from(batch.ticks);
    if batch.interval.is_zero() {
        return ticks;
    }
    // Tick `i` is late while `i * interval < slack`.
    let count = slack.as_nanos().div_ceil(batch.interval.as_nanos());
    u64::try_from(count).map_or(ticks, |count| count.min(ticks))
}

/// Collects [`FrameRecord`]s and the run's counters.
#[derive(Debug)]
pub struct PacingStats {
    capacity: usize,
    /// The ring: grows to `capacity` once, then `next` overwrites the oldest.
    records: Vec<FrameRecord>,
    next: usize,
    frames: u64,
    last_present: Option<Duration>,
    /// Redraws presented nothing since [`Self::last_present`].
    idle_gap: bool,
    skipped: u64,
    /// The newest input event not yet consumed by a tick.
    unconsumed_input: Option<Duration>,
    pending: Pending,
    ticks: u64,
    late_1ms: u64,
    late_4ms: u64,
    double_tick_wakes: u64,
    zero_tick_frames: u64,
    /// Reused by the percentile computations.
    scratch: Vec<u32>,
}

impl PacingStats {
    /// A collector keeping the last `capacity` frames (at least 1).
    pub fn new(capacity: usize) -> Self {
        let capacity = capacity.max(1);
        Self {
            capacity,
            records: Vec::with_capacity(capacity),
            next: 0,
            frames: 0,
            last_present: None,
            idle_gap: false,
            skipped: 0,
            unconsumed_input: None,
            pending: Pending::default(),
            ticks: 0,
            late_1ms: 0,
            late_4ms: 0,
            double_tick_wakes: 0,
            zero_tick_frames: 0,
            scratch: Vec::with_capacity(capacity),
        }
    }

    /// A key or mouse event arrived at `at`.
    pub fn note_input(&mut self, at: Duration) {
        self.unconsumed_input = Some(at);
    }

    /// A wake-up ran `batch.ticks` ticks (none: nothing is noted).
    pub fn note_ticks(&mut self, batch: TickBatch) {
        if batch.ticks == 0 {
            return;
        }
        self.ticks = self.ticks.saturating_add(u64::from(batch.ticks));
        self.late_1ms = self.late_1ms.saturating_add(late_ticks(&batch, LATE_SHORT));
        self.late_4ms = self.late_4ms.saturating_add(late_ticks(&batch, LATE_LONG));
        if batch.ticks >= 2 {
            self.double_tick_wakes += 1;
        }
        let pending = &mut self.pending;
        pending.ticks = pending.ticks.saturating_add(batch.ticks);
        // The first tick of a batch is the latest one: the worst of its lateness.
        pending.late_us = pending
            .late_us
            .max(micros(batch.ran_at.saturating_sub(batch.due)));
        pending.tick_us = pending
            .tick_us
            .saturating_add(u64::from(micros(batch.spent)));
        if let Some(input) = self.unconsumed_input.take() {
            pending.input = Some(input);
        }
    }

    /// `render()` took `spent`.
    pub fn note_render(&mut self, spent: Duration) {
        self.pending.render_us = self
            .pending
            .render_us
            .saturating_add(u64::from(micros(spent)));
    }

    /// A redraw presented nothing, the screen showing its frame already. The work noted for it
    /// is dropped with it (an input that changed nothing on screen has no latency to measure),
    /// and the next presented frame has no interval: the time the screen stood still is not a
    /// present that came late.
    pub fn note_skipped(&mut self) {
        self.skipped = self.skipped.saturating_add(1);
        self.pending = Pending::default();
        self.idle_gap = true;
    }

    /// Closes the frame whose present returned at `times.at` and returns its record.
    pub fn end_frame(&mut self, times: PresentTimes) -> FrameRecord {
        let pending = std::mem::take(&mut self.pending);
        let clamp = |us: u64| u32::try_from(us).map_or(NONE - 1, |us| us.min(NONE - 1));
        let idle_gap = std::mem::take(&mut self.idle_gap);
        let record = FrameRecord {
            at_us: u64::try_from(times.at.as_micros()).unwrap_or(u64::MAX),
            interval_us: self
                .last_present
                .filter(|_| !idle_gap)
                .map_or(NONE, |last| micros(times.at.saturating_sub(last))),
            ticks: pending.ticks,
            tick_late_us: pending.late_us,
            tick_us: clamp(pending.tick_us),
            render_us: clamp(pending.render_us),
            acquire_us: micros(times.acquire),
            present_us: micros(times.present),
            input_latency_us: pending
                .input
                .map_or(NONE, |input| micros(times.at.saturating_sub(input))),
        };
        if pending.ticks == 0 {
            self.zero_tick_frames += 1;
        }
        self.last_present = Some(times.at);
        self.frames += 1;
        if self.records.len() < self.capacity {
            self.records.push(record);
        } else {
            self.records[self.next] = record;
            self.next = (self.next + 1) % self.capacity;
        }
        record
    }

    /// Frames presented so far.
    pub fn frames(&self) -> u64 {
        self.frames
    }

    /// Frames held (at most the capacity).
    pub fn len(&self) -> usize {
        self.records.len()
    }

    /// Returns whether no frame is held.
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    /// The kept frames, oldest first.
    pub fn records(&self) -> Vec<FrameRecord> {
        let (newer, older) = self.records.split_at(self.next);
        older.iter().chain(newer).copied().collect()
    }

    /// Percentiles of `field` over the kept frames, skipping the frames without one.
    fn percentiles_of(&mut self, field: impl Fn(&FrameRecord) -> u32) -> Percentiles {
        self.scratch.clear();
        self.scratch
            .extend(self.records.iter().map(field).filter(|&us| us != NONE));
        percentiles(&mut self.scratch)
    }

    /// Reduces the kept frames to the run's statistics.
    pub fn summary(&mut self) -> Summary {
        let interval = self.percentiles_of(|r| r.interval_us);
        // `percentiles` ordered the intervals in `scratch`: the median and the
        // irregular count come from them.
        let median = u32::try_from(interval.p50).unwrap_or(NONE);
        let irregular = self
            .scratch
            .iter()
            .filter(|&&us| u64::from(us.abs_diff(median)) * 4 > u64::from(median))
            .count() as u64;
        Summary {
            frames: self.frames,
            window: self.records.len(),
            ticks: self.ticks,
            run_time: self.last_present.unwrap_or_default(),
            interval,
            tick_late: self.percentiles_of(|r| r.tick_late_us),
            tick_work: self.percentiles_of(|r| r.tick_us),
            render: self.percentiles_of(|r| r.render_us),
            acquire: self.percentiles_of(|r| r.acquire_us),
            present: self.percentiles_of(|r| r.present_us),
            input_latency: self.percentiles_of(|r| r.input_latency_us),
            median_interval_us: interval.p50,
            late_ticks_1ms: self.late_1ms,
            late_ticks_4ms: self.late_4ms,
            double_tick_wakes: self.double_tick_wakes,
            zero_tick_frames: self.zero_tick_frames,
            irregular_intervals: irregular,
            skipped_frames: self.skipped,
        }
    }

    /// The figures of the HUD's pacing line.
    pub fn hud(&mut self) -> PacingHud {
        let interval = self.percentiles_of(|r| r.interval_us);
        // Still the intervals, which `percentiles_of` left in `scratch`.
        let hitches = self
            .scratch
            .iter()
            .filter(|&&us| u64::from(us) * 2 > interval.p50 * 3)
            .count() as u64;
        PacingHud {
            present_p95_us: interval.p95,
            present_p99_us: interval.p99,
            hitches,
            late_1ms: self.late_1ms,
            late_4ms: self.late_4ms,
            double_ticks: self.double_tick_wakes,
        }
    }

    #[cfg(test)]
    fn records_ptr(&self) -> *const FrameRecord {
        self.records.as_ptr()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn us(n: u64) -> Duration {
        Duration::from_micros(n)
    }

    /// A tick batch of `ticks` due at `due` ms, run at `ran` ms, 16.667 ms apart.
    fn batch(due: u64, ran: u64, ticks: u32) -> TickBatch {
        TickBatch {
            due: ms(due),
            interval: us(16_667),
            ran_at: ms(ran),
            ticks,
            spent: ms(1),
        }
    }

    fn frame(stats: &mut PacingStats, at: Duration) -> FrameRecord {
        stats.end_frame(PresentTimes {
            at,
            acquire: us(300),
            present: us(200),
        })
    }

    #[test]
    fn percentiles_use_the_nearest_rank() {
        let mut values: Vec<u32> = (1..=100).rev().collect();
        assert_eq!(
            percentiles(&mut values),
            Percentiles {
                count: 100,
                p50: 50,
                p95: 95,
                p99: 99,
                max: 100
            }
        );
        let mut one = [7];
        assert_eq!(
            percentiles(&mut one),
            Percentiles {
                count: 1,
                p50: 7,
                p95: 7,
                p99: 7,
                max: 7
            }
        );
        assert_eq!(percentiles(&mut []), Percentiles::default());
    }

    #[test]
    fn a_frame_records_what_was_noted_since_the_last_present() {
        let mut stats = PacingStats::new(16);
        stats.note_ticks(batch(16, 17, 1));
        stats.note_render(us(2_500));
        let first = frame(&mut stats, ms(20));
        assert_eq!(first.interval_us(), None, "no previous present");
        assert_eq!(first.at_us, 20_000);
        assert_eq!(first.ticks, 1);
        assert_eq!(first.tick_late_us, 1_000);
        assert_eq!(first.tick_us, 1_000);
        assert_eq!(first.render_us, 2_500);
        assert_eq!((first.acquire_us, first.present_us), (300, 200));
        assert_eq!(first.input_latency_us(), None);

        stats.note_ticks(batch(33, 33, 1));
        let second = frame(&mut stats, ms(37));
        assert_eq!(second.interval_us(), Some(17_000));
        assert_eq!(second.tick_late_us, 0);
        assert_eq!(second.render_us, 0, "the accumulators start over");
        assert_eq!(stats.frames(), 2);
    }

    #[test]
    fn a_tick_batch_counts_each_ticks_own_lateness() {
        let mut stats = PacingStats::new(16);
        // Two ticks due at 0 and 16.667 ms, run together at 5 ms: the first is
        // 5 ms late (both thresholds), the second is early.
        stats.note_ticks(batch(0, 5, 2));
        // One tick due at 100 ms run at 101.5: late by more than 1 ms only.
        stats.note_ticks(TickBatch {
            ran_at: us(101_500),
            ..batch(100, 0, 1)
        });
        // Exactly 1 ms late is not late; exactly 4 ms late is late by more than
        // 1 ms but not by more than 4 ms.
        stats.note_ticks(batch(200, 201, 1));
        stats.note_ticks(batch(300, 304, 1));
        let record = frame(&mut stats, ms(310));
        assert_eq!(record.ticks, 5);
        assert_eq!(record.tick_late_us, 5_000, "the worst of the first ticks");
        let summary = stats.summary();
        assert_eq!(summary.ticks, 5);
        assert_eq!(summary.late_ticks_1ms, 3);
        assert_eq!(summary.late_ticks_4ms, 1);
        assert_eq!(summary.double_tick_wakes, 1);
    }

    #[test]
    fn a_late_second_tick_of_a_batch_is_late_too() {
        let mut stats = PacingStats::new(4);
        // Due at 0 and 16.667, run at 30: 30 ms and 13.3 ms late.
        stats.note_ticks(batch(0, 30, 2));
        let summary = {
            frame(&mut stats, ms(31));
            stats.summary()
        };
        assert_eq!((summary.late_ticks_1ms, summary.late_ticks_4ms), (2, 2));
    }

    #[test]
    fn frames_without_ticks_and_with_several_are_counted() {
        let mut stats = PacingStats::new(16);
        frame(&mut stats, ms(0));
        stats.note_ticks(batch(16, 16, 1));
        frame(&mut stats, ms(17));
        frame(&mut stats, ms(30));
        stats.note_ticks(batch(33, 50, 3));
        let record = frame(&mut stats, ms(51));
        assert_eq!(record.ticks, 3);
        let summary = stats.summary();
        assert_eq!(summary.frames, 4);
        assert_eq!(summary.zero_tick_frames, 2);
        assert_eq!(summary.double_tick_wakes, 1);
    }

    #[test]
    fn input_latency_runs_from_the_last_consumed_event_to_the_present() {
        let mut stats = PacingStats::new(16);
        // An event with no tick yet is not consumed: it does not count.
        stats.note_input(ms(1));
        frame(&mut stats, ms(5));
        // Two events, then a tick takes both; the last one starts the clock.
        stats.note_input(ms(10));
        stats.note_input(ms(12));
        stats.note_ticks(batch(16, 16, 1));
        let record = frame(&mut stats, ms(30));
        assert_eq!(record.input_latency_us(), Some(18_000));
        // Consumed once: the next frame has none.
        let next = frame(&mut stats, ms(47));
        assert_eq!(next.input_latency_us(), None);
    }

    #[test]
    fn input_latency_measures_to_the_first_present_after_the_tick() {
        let mut stats = PacingStats::new(16);
        stats.note_input(ms(10));
        stats.note_ticks(batch(16, 16, 1));
        // Another event before the present is consumed by a later tick batch.
        stats.note_input(ms(20));
        stats.note_ticks(batch(33, 33, 1));
        let record = frame(&mut stats, ms(40));
        assert_eq!(record.input_latency_us(), Some(20_000));
    }

    #[test]
    fn the_ring_keeps_the_newest_frames_and_never_grows() {
        let mut stats = PacingStats::new(4);
        for n in 0..10 {
            frame(&mut stats, ms(n * 10));
        }
        assert_eq!(stats.frames(), 10);
        assert_eq!(stats.len(), 4);
        let times: Vec<u64> = stats.records().iter().map(|r| r.at_us).collect();
        assert_eq!(times, vec![60_000, 70_000, 80_000, 90_000]);
        assert_eq!(stats.summary().window, 4);
        assert_eq!(stats.summary().frames, 10);
    }

    #[test]
    fn the_ring_does_not_reallocate_in_steady_state() {
        let mut stats = PacingStats::new(64);
        for n in 0..64 {
            frame(&mut stats, ms(n));
        }
        let pointer = stats.records_ptr();
        for n in 64..1_000 {
            stats.note_ticks(batch(n, n, 1));
            frame(&mut stats, ms(n));
        }
        assert_eq!(stats.records_ptr(), pointer);
        assert_eq!(stats.len(), 64);
    }

    #[test]
    fn irregular_intervals_differ_from_the_median_by_more_than_a_quarter() {
        let mut stats = PacingStats::new(64);
        // 20 presents 16.0 ms apart, then 20.1 ms (more than 25 % over), 12.0
        // (exactly 25 % under: regular), 11.9 (irregular), 20.0 (regular).
        let mut at = 0u64;
        let mut push = |stats: &mut PacingStats, step_us: u64| {
            at += step_us;
            frame(stats, us(at));
        };
        for _ in 0..21 {
            push(&mut stats, 16_000);
        }
        for step in [20_100, 12_000, 11_900, 20_000] {
            push(&mut stats, step);
        }
        let summary = stats.summary();
        assert_eq!(summary.median_interval_us, 16_000);
        assert_eq!(summary.irregular_intervals, 2);
    }

    #[test]
    fn huge_times_saturate_instead_of_overflowing() {
        let mut stats = PacingStats::new(4);
        let huge = Duration::from_secs(u64::MAX / 4);
        stats.note_input(Duration::ZERO);
        stats.note_ticks(TickBatch {
            due: Duration::ZERO,
            interval: huge,
            ran_at: huge,
            ticks: u32::MAX,
            spent: huge,
        });
        stats.note_render(huge);
        let record = stats.end_frame(PresentTimes {
            at: huge,
            acquire: huge,
            present: huge,
        });
        assert_eq!(record.ticks, u32::MAX);
        assert!(record.render_us < NONE);
        assert!(record.input_latency_us.saturating_add(1) > 0);
        let _ = stats.summary().to_text(&DisplayFacts::default());
    }

    #[test]
    fn the_csv_row_matches_the_header() {
        let mut stats = PacingStats::new(4);
        stats.note_input(ms(2));
        stats.note_ticks(batch(16, 17, 1));
        stats.note_render(us(2_500));
        let first = frame(&mut stats, ms(20));
        let second = frame(&mut stats, ms(37));
        let mut out = Vec::new();
        first.write_csv_row(&mut out).unwrap();
        second.write_csv_row(&mut out).unwrap();
        let text = String::from_utf8(out).unwrap();
        let rows: Vec<&str> = text.lines().collect();
        assert_eq!(rows[0], "20000,,1,1000,1000,2500,300,200,18000");
        assert_eq!(rows[1], "37000,17000,0,0,0,0,300,200,");
        assert_eq!(rows[0].split(',').count(), CSV_HEADER.split(',').count());
        assert_eq!(rows[1].split(',').count(), CSV_HEADER.split(',').count());
    }

    #[test]
    fn the_summary_text_lists_the_facts_then_the_statistics() {
        let mut stats = PacingStats::new(64);
        for n in 1..=30 {
            stats.note_ticks(batch(n * 16, n * 16 + 2, 1));
            frame(&mut stats, ms(n * 17));
        }
        let mut facts = DisplayFacts::default();
        facts.push("monitor", "240.0 Hz");
        facts.push("present mode", "AutoVsync");
        let text = stats.summary().to_text(&facts);
        let monitor = text.find("monitor: 240.0 Hz").expect("facts");
        let frames = text.find("frames: 30").expect("totals");
        assert!(monitor < frames, "{text}");
        for needle in [
            "present interval",
            "tick lateness",
            "render",
            "late ticks >1 ms: 30",
            "late ticks >4 ms: 0",
            "double-tick wake-ups: 0",
            "frames with no tick: 0",
            "irregular present intervals",
        ] {
            assert!(text.contains(needle), "{needle} missing from\n{text}");
        }
        assert!(text.contains("p50"), "{text}");
    }

    #[test]
    fn the_hud_figures_follow_the_statistics() {
        let mut stats = PacingStats::new(64);
        assert_eq!(stats.hud(), PacingHud::default());
        for n in 1..=20u64 {
            stats.note_ticks(batch(n * 16, n * 16 + if n == 5 { 6 } else { 0 }, 1));
            frame(&mut stats, ms(n * 17));
        }
        let hud = stats.hud();
        assert_eq!(hud.present_p95_us, 17_000);
        assert_eq!((hud.late_1ms, hud.late_4ms, hud.double_ticks), (1, 1, 0));
        assert_eq!((hud.present_p99_us, hud.hitches), (17_000, 0));
    }

    #[test]
    fn a_hitch_is_an_interval_over_one_and_a_half_medians() {
        let mut stats = PacingStats::new(64);
        let mut now = 0;
        // Twenty steady frames, one exactly at the limit, and two over it.
        for interval in std::iter::repeat_n(10, 20).chain([15, 16, 40]) {
            now += interval;
            frame(&mut stats, ms(now));
        }
        let hud = stats.hud();
        assert_eq!(hud.hitches, 2);
        assert_eq!(hud.present_p99_us, 40_000);
    }
}
