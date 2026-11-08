// crates/wolf-android/src/reopen.rs
//! Keeping the low-latency audio stream alive when the device changes.
//!
//! Headphones unplugged, Bluetooth off or a route change that Android reports as a disconnect
//! stop the `AAudio` stream. `AAudio` calls the error callback of the stream on a thread of its own,
//! with the stream unusable; it may not be stopped, closed or replaced from inside that callback, so
//! the callback only reports the loss ([`Event::Lost`]) to a thread that owns every stream of the
//! output ([`supervise`]), which closes it and opens the next one after a delay. A route change is
//! ready within a fraction of a second, so the first try after a stream that was working comes
//! quickly; the delays then grow and run out ([`Backoff`]): a device that cannot be opened, or that
//! drops every new stream at once, leaves the game running without sound. A stream that worked for
//! a couple of seconds starts the tries over, however short its life: a flaky link never uses them
//! up. The production schedule never ends: once the quick tries are used up the supervisor polls
//! every [`FALLBACK_RETRY_DELAY`], so earbuds that take their time to pair, or are unplugged much
//! later, still get their sound back.
//!
//! Nothing here touches `AAudio`, so the decisions are tested on any host.

#![cfg_attr(not(target_os = "android"), allow(dead_code))]

use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

/// How long to wait before each try at reopening, one entry per try. The first is for a loss that
/// follows a stream that was working: a route change is ready within that time. A try that fails
/// (or a stream that dies at once) moves on to the next entry; once they are used up the stream
/// is given up.
pub const RETRY_DELAYS: [Duration; 5] = [
    Duration::from_millis(250),
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
    Duration::from_secs(8),
];

/// How long the production [`Backoff`] waits between tries once [`RETRY_DELAYS`] are used up.
pub const FALLBACK_RETRY_DELAY: Duration = Duration::from_secs(2);

/// A stream that lived this long was working, whatever its total life: its loss starts the tries
/// and the delays over. One that died sooner counts as a failed try.
pub const GOOD_FOR: Duration = Duration::from_secs(2);

/// What the error callback of a stream reported, as far as reopening goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamError {
    /// The device went away (a route change, headphones unplugged, Bluetooth off).
    Disconnected,
    /// The audio service died.
    ServiceDied,
    /// The stream was closed under us.
    Closed,
    /// The stream broke in some other way a new one can get past.
    Broken,
    /// The request was refused (format, arguments): a new stream asked the same way is refused the
    /// same way. A sample rate is never refused for good: the next stream takes the rate of the
    /// device it opens on.
    Refused,
}

/// The `AAUDIO_ERROR_*` result codes of `AAudio`, which this module reads without the NDK's
/// headers (the same values, `aaudio_result_t`).
mod code {
    pub const DISCONNECTED: i32 = -899;
    pub const ILLEGAL_ARGUMENT: i32 = -898;
    pub const INTERNAL: i32 = -896;
    pub const INVALID_STATE: i32 = -895;
    pub const INVALID_HANDLE: i32 = -892;
    pub const UNIMPLEMENTED: i32 = -890;
    pub const UNAVAILABLE: i32 = -889;
    pub const NO_FREE_HANDLES: i32 = -888;
    pub const NO_MEMORY: i32 = -887;
    pub const NULL: i32 = -886;
    pub const TIMEOUT: i32 = -885;
    pub const WOULD_BLOCK: i32 = -884;
    pub const INVALID_FORMAT: i32 = -883;
    pub const OUT_OF_RANGE: i32 = -882;
    pub const NO_SERVICE: i32 = -881;
    pub const INVALID_RATE: i32 = -880;
}

impl StreamError {
    /// The error an `AAudio` result code (`AAUDIO_ERROR_*`) reports.
    ///
    /// A sample rate the device does not take is not a refusal: the stream is opened at the rate
    /// of the device it is opened on, and a new device has a rate of its own (earbuds that
    /// negotiated another rate than the speaker's are such a case), so the next stream is tried.
    pub fn from_aaudio(result: i32) -> Self {
        match result {
            code::DISCONNECTED => Self::Disconnected,
            code::NO_SERVICE => Self::ServiceDied,
            code::INVALID_HANDLE | code::INVALID_STATE => Self::Closed,
            code::INTERNAL | code::UNAVAILABLE | code::TIMEOUT | code::INVALID_RATE => Self::Broken,
            code::ILLEGAL_ARGUMENT
            | code::UNIMPLEMENTED
            | code::NO_FREE_HANDLES
            | code::NO_MEMORY
            | code::NULL
            | code::WOULD_BLOCK
            | code::INVALID_FORMAT
            | code::OUT_OF_RANGE => Self::Refused,
            // `AAUDIO_ERROR_BASE` and the codes a newer Android adds: not known to be refusals, so
            // a new stream is tried (the tries run out, see `RETRY_DELAYS`).
            _ => Self::Broken,
        }
    }

    /// Whether a new stream is opened after this error.
    pub fn reopens(self) -> bool {
        !matches!(self, Self::Refused)
    }
}

/// What the supervising thread is told.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// The stream numbered `generation` stopped on its own (device unplugged, route change, audio
    /// server restart). A stream can report its loss more than once, and one that was already
    /// replaced can report it late: only the loss of the stream under way counts.
    Lost { generation: u64, error: StreamError },
    /// Try again now (the app is back, or a sound is wanted): ends the wait for the next try of a
    /// stream that is down, and starts the tries over.
    Wake,
    /// The output is dropped: close the stream and end.
    Stop,
}

/// The delays between tries at reopening.
#[derive(Debug, Clone)]
pub struct Backoff {
    delays: &'static [Duration],
    /// The wait of every try after `delays` when the tries go on for as long as the output lives
    /// (production: [`FALLBACK_RETRY_DELAY`]); `None` when they end.
    fallback: Option<Duration>,
    /// Tries that failed in a row: opens that failed and streams that died within [`GOOD_FOR`].
    failed: usize,
    /// The try the last [`next_delay`](Self::next_delay) was for, counting from 1.
    tried: usize,
}

impl Default for Backoff {
    fn default() -> Self {
        Self::new()
    }
}

impl Backoff {
    /// The production schedule: [`RETRY_DELAYS`], then a try every [`FALLBACK_RETRY_DELAY`] for as
    /// long as the output lives.
    pub fn new() -> Self {
        Self {
            fallback: Some(FALLBACK_RETRY_DELAY),
            ..Self::with_delays(&RETRY_DELAYS)
        }
    }

    /// `delays` and no more: the tries run out.
    pub fn with_delays(delays: &'static [Duration]) -> Self {
        Self {
            delays,
            fallback: None,
            failed: 0,
            tried: 0,
        }
    }

    /// The tries start over, as after a stream that was working.
    pub fn reset(&mut self) {
        self.failed = 0;
        self.tried = 0;
    }

    /// Whether the quick tries are used up and the next ones are the fallback polls (or, for a
    /// bounded schedule, the end).
    pub fn exhausted(&self) -> bool {
        self.failed >= self.delays.len()
    }

    /// How many tries there are in all.
    pub fn tries(&self) -> usize {
        self.delays.len()
    }

    /// The try the last [`next_delay`](Self::next_delay) was for, counting from 1.
    pub fn attempt(&self) -> usize {
        self.tried
    }

    /// The wait before the next try, after a stream (or a try) that lasted `lived`; `None` when
    /// the tries are used up (never, for a persistent schedule). A stream that lasted [`GOOD_FOR`] was working: nothing before it
    /// counts any more. Any other is one more failed try.
    pub fn next_delay(&mut self, lived: Duration) -> Option<Duration> {
        if lived >= GOOD_FOR {
            self.failed = 0;
        } else {
            self.failed = self.failed.saturating_add(1);
        }
        self.tried = self.failed.saturating_add(1);
        self.delays.get(self.failed).copied().or(self.fallback)
    }
}

/// How [`supervise`] ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    Stopped,
    GaveUp,
}

/// Owns the stream `first` (generation 0) and every one that replaces it: waits for [`Event`]s; on
/// a loss of the stream under way that [`reopens`](StreamError::reopens) it drops the stream, waits
/// the next delay of `backoff` and calls `open` (with the generation of the stream to open: 1, 2,
/// 3 ...) until one opens or the tries are used up. Logs through the `log` crate.
pub fn supervise<S>(
    events: &Receiver<Event>,
    backoff: &mut Backoff,
    first: S,
    open: impl FnMut(u64) -> Result<S, String>,
) -> Ended {
    let started = Instant::now();
    supervise_with(
        events,
        backoff,
        first,
        open,
        &mut || started.elapsed(),
        &mut |level, line| log::log!(level, "{line}"),
    )
}

/// [`supervise`] with the clock (the time since some fixed start) and the log lines handed in, so
/// the decisions about how long a stream lived and what is said about it are tested on any host.
///
/// The waits themselves are real: a loss that arrives while the supervisor waits to reopen (the
/// same loss reported again, or one of an older stream) never cuts the wait short, so a device that
/// is still switching is not tried again and again within a millisecond.
pub fn supervise_with<S>(
    events: &Receiver<Event>,
    backoff: &mut Backoff,
    first: S,
    mut open: impl FnMut(u64) -> Result<S, String>,
    now: &mut dyn FnMut() -> Duration,
    say: &mut dyn FnMut(log::Level, String),
) -> Ended {
    let mut stream = first;
    let mut active: u64 = 0;
    let mut opened_at = now();
    loop {
        let error = match events.recv() {
            // A report of a stream that is gone already.
            Ok(Event::Lost { generation, .. }) if generation != active => continue,
            // Nothing is down.
            Ok(Event::Wake) => continue,
            Ok(Event::Lost { error, .. }) if error.reopens() => error,
            Ok(Event::Lost { error, .. }) => {
                say(
                    log::Level::Warn,
                    format!("audio stream lost ({error:?}); not reopened"),
                );
                continue;
            }
            Ok(Event::Stop) | Err(_) => return Ended::Stopped,
        };
        // The old stream is closed before the next one is asked for.
        drop(stream);
        let mut lived = now().saturating_sub(opened_at);
        let mut reason = None::<String>;
        let mut told = false;
        let mut told_exhausted = false;
        loop {
            let Some(delay) = backoff.next_delay(lived) else {
                let why = reason.map_or_else(
                    || format!("it died within {GOOD_FOR:?} of opening each time"),
                    |reason| format!("the last try: {reason}"),
                );
                say(
                    log::Level::Error,
                    format!(
                        "audio stream lost ({error:?}) and not reopened after {} tries \
                         ({why}); the game goes on without sound",
                        backoff.tries()
                    ),
                );
                return Ended::GaveUp;
            };
            if backoff.exhausted() {
                if !told_exhausted {
                    told_exhausted = true;
                    say(
                        log::Level::Error,
                        format!(
                            "audio output reopen exhausted primary retries; polling every {delay:?}"
                        ),
                    );
                }
            } else {
                // One warning for the loss; the tries after it are for a debugging session, so a
                // flaky link cannot flood the log.
                let level = if told {
                    log::Level::Debug
                } else {
                    log::Level::Warn
                };
                told = true;
                say(
                    level,
                    format!(
                        "audio stream lost ({error:?}); reopening in {delay:?} (try {} of {})",
                        backoff.attempt(),
                        backoff.tries()
                    ),
                );
            }
            match wait(events, delay) {
                Waited::Stop => return Ended::Stopped,
                Waited::Wake => backoff.reset(),
                Waited::Elapsed => {}
            }
            let next = active.wrapping_add(1);
            match open(next) {
                Ok(reopened) => {
                    stream = reopened;
                    active = next;
                    opened_at = now();
                    // What the older streams report from here on carries their generation and
                    // is ignored; what the new one reports is queued, and counts.
                    break;
                }
                Err(why) => {
                    say(
                        log::Level::Debug,
                        format!("audio stream did not reopen: {why}"),
                    );
                    reason = Some(why);
                    lived = Duration::ZERO;
                }
            }
        }
    }
}

/// How a wait for the next try ended.
enum Waited {
    /// The whole delay passed.
    Elapsed,
    /// Somebody wants the sound back now.
    Wake,
    /// The output is dropped.
    Stop,
}

/// Waits `delay` for the next try, the whole of it unless the output is dropped or woken: the
/// losses that arrive meanwhile are of streams that are not open any more.
fn wait(events: &Receiver<Event>, delay: Duration) -> Waited {
    let deadline = Instant::now() + delay;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match events.recv_timeout(left) {
            Ok(Event::Stop) | Err(RecvTimeoutError::Disconnected) => return Waited::Stop,
            Ok(Event::Wake) => return Waited::Wake,
            Ok(Event::Lost { .. }) => {}
            Err(RecvTimeoutError::Timeout) => return Waited::Elapsed,
        }
    }
}

/// What to say about a reopened stream and the rate it plays at: the stream runs at the rate of
/// its device (`got`), and the mixer goes on at its own (`mixer_rate`); where they differ the feed
/// resamples, which is worth a line because it costs a little and changes nothing audible.
pub fn rate_note(mixer_rate: u32, got: u32) -> (log::Level, String) {
    if got == 0 {
        (
            log::Level::Warn,
            format!(
                "audio stream reopened at an unknown rate; the mixer's {mixer_rate} Hz is played \
                 as it is"
            ),
        )
    } else if got == mixer_rate {
        (
            log::Level::Info,
            format!("audio stream reopened at the mixer's {mixer_rate} Hz"),
        )
    } else {
        (
            log::Level::Info,
            format!(
                "audio stream reopened at {got} Hz; the mixer's {mixer_rate} Hz is resampled to \
                 it"
            ),
        )
    }
}

/// The handle an [`Output`](crate::out_stream::Output) keeps: dropping it tells the thread
/// that owns the streams to close them and end. It does not wait for that, so a stream that is
/// in the middle of opening never holds the game up.
pub struct Reopening {
    events: Sender<Event>,
}

impl Reopening {
    pub fn new(events: Sender<Event>) -> Self {
        Self { events }
    }

    /// Asks for a new stream now if none is open: the app is back, or a sound is wanted.
    pub fn wake(&self) {
        // The thread is gone already if it gave up.
        let _ = self.events.send(Event::Wake);
    }
}

impl Drop for Reopening {
    fn drop(&mut self) {
        // The thread is gone already if it gave up.
        let _ = self.events.send(Event::Stop);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use log::Level;
    use pretty_assertions::assert_eq;
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    use std::sync::mpsc::channel;

    /// Five tries, as the real schedule has, in milliseconds.
    static FAST: [Duration; 5] = [
        Duration::from_millis(1),
        Duration::from_millis(2),
        Duration::from_millis(3),
        Duration::from_millis(4),
        Duration::from_millis(5),
    ];

    const SECOND: Duration = Duration::from_secs(1);

    /// The loss of the stream numbered `generation`.
    fn lost_at(generation: u64, error: StreamError) -> Event {
        Event::Lost { generation, error }
    }

    fn seconds(s: u64) -> Option<Duration> {
        Some(Duration::from_secs(s))
    }

    /// A stream that notes when it is dropped.
    struct Fake {
        id: u32,
        log: Rc<RefCell<Vec<String>>>,
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            self.log.borrow_mut().push(format!("closed {}", self.id));
        }
    }

    /// When the output is dropped in a [`run`].
    #[derive(Clone, Copy, PartialEq)]
    enum Dropped {
        /// Once all the losses are queued: they are all there at the start.
        Straight,
        /// As soon as a new stream opens.
        AfterOpen,
        /// After the last loss: each loss comes once the stream before it was replaced, as on a
        /// phone (a loss queued while the supervisor waits to reopen is swallowed by the wait).
        AfterLosses,
        /// Not at all: the supervisor ends by itself.
        Never,
    }

    /// What a [`run`] came to.
    struct Run {
        ended: Ended,
        /// The streams opened and closed, in order.
        log: Vec<String>,
        opens: u32,
        /// What was said, and how loudly.
        said: Vec<(Level, String)>,
    }

    impl Run {
        fn said_at(&self, level: Level) -> usize {
            self.said.iter().filter(|(l, _)| *l == level).count()
        }
    }

    /// A clock that reads out streams that live `lives` one after the other: at the start, then
    /// at each loss and at the reopen that follows it. Only for runs where every open succeeds.
    fn clock(lives: &[Duration]) -> impl FnMut() -> Duration {
        let mut times = std::collections::VecDeque::from([Duration::ZERO]);
        let mut at = Duration::ZERO;
        for life in lives {
            at += *life;
            times.extend([at, at]);
        }
        let mut last = Duration::ZERO;
        move || {
            last = times.pop_front().unwrap_or(last);
            last
        }
    }

    /// Runs the supervisor over `lost` (the losses it is told of) with an opener that fails
    /// `failures` times first, and streams that live `lives` (the first one included).
    fn run(lost: &[StreamError], failures: u32, dropped: Dropped, lives: &[Duration]) -> Run {
        run_with(Backoff::with_delays(&FAST), lost, failures, dropped, lives)
    }

    /// [`run`] with the schedule of tries handed in.
    fn run_with(
        mut backoff: Backoff,
        lost: &[StreamError],
        failures: u32,
        dropped: Dropped,
        lives: &[Duration],
    ) -> Run {
        let (sender, receiver) = channel();
        let chained = dropped == Dropped::AfterLosses;
        let upfront = if chained { &lost[..1] } else { lost };
        for error in upfront {
            sender.send(lost_at(0, *error)).unwrap();
        }
        if dropped == Dropped::Straight {
            sender.send(Event::Stop).unwrap();
        }
        let later = RefCell::new(lost.iter().skip(1));
        let stopper = sender.clone();
        let log = Rc::new(RefCell::new(Vec::new()));
        let opens = Cell::new(0);
        let next = Cell::new(1);
        let first = Fake {
            id: 0,
            log: Rc::clone(&log),
        };
        let mut said = Vec::new();
        let ended = supervise_with(
            &receiver,
            &mut backoff,
            first,
            |generation| {
                opens.set(opens.get() + 1);
                if opens.get() <= failures {
                    log.borrow_mut().push("open failed".to_owned());
                    return Err("no device".to_owned());
                }
                let id = next.get();
                assert_eq!(u64::from(id), generation, "streams are numbered in order");
                next.set(id + 1);
                log.borrow_mut().push(format!("opened {id}"));
                if dropped == Dropped::AfterOpen {
                    stopper.send(Event::Stop).unwrap();
                }
                if chained {
                    let event = later
                        .borrow_mut()
                        .next()
                        .map_or(Event::Stop, |e| lost_at(u64::from(id), *e));
                    stopper.send(event).unwrap();
                }
                Ok(Fake {
                    id,
                    log: Rc::clone(&log),
                })
            },
            &mut clock(lives),
            &mut |level, line| said.push((level, line)),
        );
        let log = log.borrow().clone();
        Run {
            ended,
            log,
            opens: opens.get(),
            said,
        }
    }

    #[test]
    fn a_disconnect_or_a_dead_stream_reopens_and_a_refused_request_does_not() {
        for (error, reopens) in [
            (StreamError::Disconnected, true),
            (StreamError::ServiceDied, true),
            (StreamError::Closed, true),
            (StreamError::Broken, true),
            (StreamError::Refused, false),
        ] {
            assert_eq!(error.reopens(), reopens, "{error:?}");
        }
    }

    #[test]
    fn invalid_rate_error_is_retryable_not_refused() {
        // The rate of a device is its own: a refused one is no reason to stop trying.
        assert_eq!(
            StreamError::from_aaudio(code::INVALID_RATE),
            StreamError::Broken
        );
        assert!(StreamError::from_aaudio(code::INVALID_RATE).reopens());
        for (result, error) in [
            (code::DISCONNECTED, StreamError::Disconnected),
            (code::NO_SERVICE, StreamError::ServiceDied),
            (code::INVALID_HANDLE, StreamError::Closed),
            (code::INVALID_STATE, StreamError::Closed),
            (code::INTERNAL, StreamError::Broken),
            (code::UNAVAILABLE, StreamError::Broken),
            (code::TIMEOUT, StreamError::Broken),
            (code::ILLEGAL_ARGUMENT, StreamError::Refused),
            (code::INVALID_FORMAT, StreamError::Refused),
            (code::OUT_OF_RANGE, StreamError::Refused),
            // `AAUDIO_ERROR_BASE`, and a code of a newer Android.
            (-900, StreamError::Broken),
            (-1, StreamError::Broken),
        ] {
            assert_eq!(StreamError::from_aaudio(result), error, "{result}");
        }
    }

    #[test]
    fn the_first_try_after_a_good_stream_is_quick_and_the_next_ones_grow_and_run_out() {
        let mut backoff = Backoff::with_delays(&RETRY_DELAYS);
        assert_eq!(backoff.tries(), 5);
        assert_eq!(backoff.attempt(), 0);
        // A route change is ready within 250 ms.
        assert_eq!(
            backoff.next_delay(Duration::from_secs(5)),
            Some(Duration::from_millis(250))
        );
        assert_eq!(backoff.attempt(), 1);
        // The try failed (a failed open lived no time at all): the steps are the longer ones.
        let seen: Vec<_> = (0..5).map(|_| backoff.next_delay(Duration::ZERO)).collect();
        assert_eq!(seen, [seconds(1), seconds(2), seconds(4), seconds(8), None]);
    }

    #[test]
    fn a_stream_that_lived_long_enough_starts_the_tries_over_and_a_short_one_does_not() {
        let mut backoff = Backoff::with_delays(&RETRY_DELAYS);
        for _ in 0..3 {
            backoff.next_delay(Duration::ZERO);
        }
        // Whatever its total life: 5 s, or just the 2 s that count.
        assert_eq!(
            backoff.next_delay(Duration::from_secs(5)),
            Some(RETRY_DELAYS[0])
        );
        assert_eq!(backoff.next_delay(Duration::ZERO), Some(RETRY_DELAYS[1]));
        assert_eq!(backoff.next_delay(GOOD_FOR), Some(RETRY_DELAYS[0]));
        assert_eq!(
            backoff.next_delay(GOOD_FOR - Duration::from_millis(1)),
            Some(RETRY_DELAYS[1])
        );
        // After the tries are used up it stays given up.
        let mut backoff = Backoff::with_delays(&FAST);
        while backoff.next_delay(Duration::ZERO).is_some() {}
        assert_eq!(backoff.next_delay(Duration::ZERO), None);
    }

    #[test]
    fn losses_five_seconds_apart_never_give_up() {
        let mut backoff = Backoff::with_delays(&RETRY_DELAYS);
        for loss in 0..50 {
            assert_eq!(
                backoff.next_delay(Duration::from_secs(5)),
                Some(Duration::from_millis(250)),
                "loss {loss}"
            );
        }
        // And through the supervisor: every stream lives 5 s, none is the last.
        let lives = [Duration::from_secs(5); 8];
        let result = run(
            &[StreamError::Disconnected; 8],
            0,
            Dropped::AfterLosses,
            &lives,
        );
        assert_eq!(result.ended, Ended::Stopped);
        assert_eq!(result.opens, 8);
        assert_eq!(result.said_at(Level::Error), 0);
    }

    #[test]
    fn five_failed_opens_in_a_row_give_up_with_one_line() {
        let result = run(
            &[StreamError::Disconnected],
            100,
            Dropped::Never,
            &[Duration::from_secs(5)],
        );
        assert_eq!(result.ended, Ended::GaveUp);
        assert_eq!(result.opens, 5);
        assert_eq!(result.said_at(Level::Error), 1);
        // The loss is said once; the failed tries do not repeat it.
        assert_eq!(result.said_at(Level::Warn), 1);
    }

    #[test]
    fn five_streams_that_die_within_two_seconds_give_up() {
        let mut backoff = Backoff::with_delays(&RETRY_DELAYS);
        let seen: Vec<_> = (0..5).map(|_| backoff.next_delay(SECOND)).collect();
        assert_eq!(seen, [seconds(1), seconds(2), seconds(4), seconds(8), None]);
        // The first stream and the three reopened after it die; the fifth loss gives up.
        let result = run(
            &[StreamError::Disconnected; 10],
            0,
            Dropped::AfterLosses,
            &[SECOND; 10],
        );
        assert_eq!(result.ended, Ended::GaveUp);
        assert_eq!(result.opens, 4);
        assert_eq!(result.said_at(Level::Error), 1);
    }

    #[test]
    fn a_flaky_link_says_one_warning_per_loss() {
        let lives = [Duration::from_secs(5); 6];
        let result = run(
            &[StreamError::Disconnected; 6],
            0,
            Dropped::AfterLosses,
            &lives,
        );
        assert_eq!(result.said_at(Level::Warn), 6);
        // A loss whose first tries fail is still one warning.
        let result = run(
            &[StreamError::Disconnected],
            3,
            Dropped::AfterOpen,
            &[Duration::from_secs(5)],
        );
        assert_eq!(result.opens, 4);
        assert_eq!(result.said_at(Level::Warn), 1);
    }

    #[test]
    fn a_reopened_stream_says_the_rate_it_got_and_what_becomes_of_the_mixers() {
        let (level, line) = rate_note(48_000, 48_000);
        assert_eq!(level, Level::Info);
        assert!(
            line.contains("48000 Hz") && !line.contains("resampled"),
            "{line}"
        );
        // Another rate is no fault: the feed resamples to it.
        let (level, line) = rate_note(48_000, 44_100);
        assert_eq!(level, Level::Info);
        assert!(
            line.contains("44100 Hz") && line.contains("48000 Hz") && line.contains("resampled"),
            "{line}"
        );
        // A stream that cannot say its rate is the one worth a warning.
        let (level, _) = rate_note(48_000, 0);
        assert_eq!(level, Level::Warn);
    }

    #[test]
    fn a_lost_stream_is_closed_and_replaced() {
        let result = run(
            &[StreamError::Disconnected],
            0,
            Dropped::AfterOpen,
            &[SECOND],
        );
        assert_eq!(result.ended, Ended::Stopped);
        assert_eq!(result.log, ["closed 0", "opened 1", "closed 1"]);
        assert_eq!(result.opens, 1);
    }

    #[test]
    fn a_refused_request_is_left_alone() {
        let result = run(&[StreamError::Refused], 0, Dropped::Straight, &[SECOND]);
        assert_eq!(result.ended, Ended::Stopped);
        assert_eq!(result.opens, 0);
        assert!(!result.log.contains(&"opened 1".to_owned()));
    }

    #[test]
    fn a_failed_open_is_tried_again_until_one_opens() {
        let result = run(
            &[StreamError::Disconnected],
            2,
            Dropped::AfterOpen,
            &[SECOND],
        );
        assert_eq!(result.ended, Ended::Stopped);
        assert_eq!(result.opens, 3);
        assert_eq!(
            result.log,
            [
                "closed 0",
                "open failed",
                "open failed",
                "opened 1",
                "closed 1"
            ]
        );
    }

    #[test]
    fn stopping_during_the_wait_ends_without_opening() {
        // A stream that lived no time at all skips the quick first try.
        static SLOW: [Duration; 2] = [Duration::from_secs(60); 2];
        let (sender, receiver) = channel();
        sender.send(lost_at(0, StreamError::Disconnected)).unwrap();
        sender.send(Event::Stop).unwrap();
        let opens = Cell::new(0);
        let started = Instant::now();
        let ended = supervise(&receiver, &mut Backoff::with_delays(&SLOW), (), |_| {
            opens.set(opens.get() + 1);
            Ok(())
        });
        assert_eq!(ended, Ended::Stopped);
        assert_eq!(opens.get(), 0);
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    /// The tries run out after five in a row, and the production schedule's do not.
    #[test]
    fn persistent_backoff_keeps_polling_until_device_returns() {
        let mut backoff = Backoff::new();
        let seen: Vec<_> = (0..9).map(|_| backoff.next_delay(Duration::ZERO)).collect();
        let fallback = Some(FALLBACK_RETRY_DELAY);
        assert_eq!(
            seen,
            [
                seconds(1),
                seconds(2),
                seconds(4),
                seconds(8),
                fallback,
                fallback,
                fallback,
                fallback,
                fallback
            ]
        );
        assert!(backoff.exhausted());
        // A stream that works starts the quick tries over.
        assert_eq!(backoff.next_delay(GOOD_FOR), Some(RETRY_DELAYS[0]));
        assert!(!backoff.exhausted());

        // Through the supervisor: the device opens at the ninth try, long after the five quick
        // ones, and the line about the polling is said once.
        let poll = Duration::from_millis(1);
        let schedule = Backoff {
            fallback: Some(poll),
            ..Backoff::with_delays(&FAST)
        };
        let result = run_with(
            schedule,
            &[StreamError::Disconnected],
            8,
            Dropped::AfterOpen,
            &[SECOND],
        );
        assert_eq!(result.ended, Ended::Stopped);
        assert_eq!(result.opens, 9);
        assert_eq!(result.log.last(), Some(&"closed 1".to_owned()));
        assert_eq!(result.said_at(Level::Error), 1);
        assert!(
            result
                .said
                .iter()
                .any(|(_, line)| line.contains("polling every")),
            "{:?}",
            result.said
        );
    }

    #[test]
    fn stale_lost_events_from_older_generation_are_ignored() {
        let (sender, receiver) = channel();
        sender.send(lost_at(0, StreamError::Disconnected)).unwrap();
        let log = Rc::new(RefCell::new(Vec::new()));
        let stopper = sender.clone();
        let opened = Rc::clone(&log);
        let first = Fake {
            id: 0,
            log: Rc::clone(&log),
        };
        let mut said = Vec::new();
        let ended = supervise_with(
            &receiver,
            &mut Backoff::with_delays(&FAST),
            first,
            |generation| {
                opened.borrow_mut().push(format!("opened {generation}"));
                // The old stream reports its loss again after the new one is open; then the
                // output is dropped.
                stopper.send(lost_at(0, StreamError::Broken)).unwrap();
                stopper.send(Event::Stop).unwrap();
                Ok(Fake {
                    id: u32::try_from(generation).unwrap(),
                    log: Rc::clone(&opened),
                })
            },
            &mut clock(&[SECOND]),
            &mut |level, line| said.push((level, line)),
        );
        assert_eq!(ended, Ended::Stopped);
        // Stream 1 lived until the output was dropped: the stale loss did not close it.
        assert_eq!(*log.borrow(), ["closed 0", "opened 1", "closed 1"]);
        assert_eq!(said.iter().filter(|(l, _)| *l == Level::Warn).count(), 1);
    }

    #[test]
    fn duplicate_lost_events_do_not_burn_through_retry_delays() {
        static SLOW: [Duration; 2] = [Duration::from_millis(60); 2];
        let (sender, receiver) = channel();
        // The disconnect is reported four times, as a callback that fires again can.
        for _ in 0..4 {
            sender.send(lost_at(0, StreamError::Disconnected)).unwrap();
        }
        let stopper = sender.clone();
        let opens = Cell::new(0);
        let started = Instant::now();
        let ended = supervise(
            &receiver,
            &mut Backoff::with_delays(&SLOW),
            (),
            |generation| {
                opens.set(opens.get() + 1);
                assert_eq!(generation, 1);
                stopper.send(Event::Stop).unwrap();
                Ok(())
            },
        );
        assert_eq!(ended, Ended::Stopped);
        // One try, after its whole delay, not four within a millisecond.
        assert_eq!(opens.get(), 1);
        assert!(started.elapsed() >= Duration::from_millis(60));
    }

    #[test]
    fn wake_event_triggers_immediate_reopen() {
        static SLOW: [Duration; 2] = [Duration::from_secs(60); 2];
        let (sender, receiver) = channel();
        sender.send(lost_at(0, StreamError::Disconnected)).unwrap();
        sender.send(Event::Wake).unwrap();
        let stopper = sender.clone();
        let opens = Cell::new(0);
        let started = Instant::now();
        let ended = supervise(&receiver, &mut Backoff::with_delays(&SLOW), (), |_| {
            opens.set(opens.get() + 1);
            stopper.send(Event::Stop).unwrap();
            Ok(())
        });
        assert_eq!(ended, Ended::Stopped);
        assert_eq!(opens.get(), 1);
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn a_wake_while_a_stream_is_open_changes_nothing() {
        let (sender, receiver) = channel();
        sender.send(Event::Wake).unwrap();
        sender.send(Event::Stop).unwrap();
        let ended = supervise(&receiver, &mut Backoff::new(), (), |_| -> Result<(), _> {
            panic!("no stream was lost")
        });
        assert_eq!(ended, Ended::Stopped);
    }

    #[test]
    fn the_handle_wakes_the_thread() {
        let (sender, receiver) = channel();
        Reopening::new(sender).wake();
        assert_eq!(receiver.recv(), Ok(Event::Wake));
    }

    #[test]
    fn dropping_the_handle_tells_the_thread_to_stop() {
        let (sender, receiver) = channel();
        drop(Reopening::new(sender));
        assert_eq!(receiver.recv(), Ok(Event::Stop));
    }
}
