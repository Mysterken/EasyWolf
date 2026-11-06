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
//! up.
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
    /// The request was refused (format, rate, arguments): a new stream asked the same way is
    /// refused the same way.
    Refused,
}

impl StreamError {
    /// Whether a new stream is opened after this error.
    pub fn reopens(self) -> bool {
        !matches!(self, Self::Refused)
    }
}

/// What the supervising thread is told.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// The stream under way is closed.
    Lost(StreamError),
    /// The output is dropped: close the stream and end.
    Stop,
}

/// How a new stream asks for its sample rate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RateRequest {
    /// The device's own rate: nothing resamples it.
    Native,
    /// This rate, whatever the device runs at, converted by `AAudio` where they differ.
    Converted(u32),
}

/// The rate to ask for: `mixer_rate` is `None` while the first stream is opened (the mixer takes
/// its rate from it), and the rate of the mixer from then on, which cannot change.
pub fn rate_request(mixer_rate: Option<u32>) -> RateRequest {
    mixer_rate.map_or(RateRequest::Native, RateRequest::Converted)
}

/// The delays between tries at reopening.
#[derive(Debug, Clone)]
pub struct Backoff {
    delays: &'static [Duration],
    /// Tries that failed in a row: opens that failed and streams that died within [`GOOD_FOR`].
    failed: usize,
    /// The try the last [`next_delay`](Self::next_delay) was for, counting from 1.
    tried: usize,
}

impl Backoff {
    pub fn new(delays: &'static [Duration]) -> Self {
        Self {
            delays,
            failed: 0,
            tried: 0,
        }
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
    /// the tries are used up. A stream that lasted [`GOOD_FOR`] was working: nothing before it
    /// counts any more. Any other is one more failed try.
    pub fn next_delay(&mut self, lived: Duration) -> Option<Duration> {
        if lived >= GOOD_FOR {
            self.failed = 0;
        } else {
            self.failed = self.failed.saturating_add(1);
        }
        self.tried = self.failed.saturating_add(1);
        self.delays.get(self.failed).copied()
    }
}

/// How [`supervise`] ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    Stopped,
    GaveUp,
}

/// Owns the stream `first` and every one that replaces it: waits for [`Event`]s; on a loss that
/// [`reopens`](StreamError::reopens) it drops the stream, waits the next delay of `backoff` and
/// calls `open` until one opens or the tries are used up. Logs through the `log` crate.
pub fn supervise<S>(
    events: &Receiver<Event>,
    backoff: &mut Backoff,
    first: S,
    open: impl FnMut() -> Result<S, String>,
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
pub fn supervise_with<S>(
    events: &Receiver<Event>,
    backoff: &mut Backoff,
    first: S,
    mut open: impl FnMut() -> Result<S, String>,
    now: &mut dyn FnMut() -> Duration,
    say: &mut dyn FnMut(log::Level, String),
) -> Ended {
    let mut stream = first;
    let mut opened_at = now();
    loop {
        match events.recv() {
            Ok(Event::Lost(error)) if error.reopens() => {
                // The old stream is closed before the next one is asked for.
                drop(stream);
                let mut lived = now().saturating_sub(opened_at);
                let mut reason = None::<String>;
                let mut told = false;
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
                    // One warning for the loss; the tries after it are for a debugging session, so
                    // a flaky link cannot flood the log.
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
                    match events.recv_timeout(delay) {
                        Ok(Event::Stop) | Err(RecvTimeoutError::Disconnected) => {
                            return Ended::Stopped;
                        }
                        // Nothing is open to be lost: waited out all the same.
                        Ok(Event::Lost(_)) | Err(RecvTimeoutError::Timeout) => {}
                    }
                    match open() {
                        Ok(reopened) => {
                            stream = reopened;
                            opened_at = now();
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
            Ok(Event::Lost(error)) => {
                say(
                    log::Level::Warn,
                    format!("audio stream lost ({error:?}); not reopened"),
                );
            }
            Ok(Event::Stop) | Err(_) => return Ended::Stopped,
        }
    }
}

/// What to say about a reopened stream and the rate it plays at: the mixer's rate is always asked
/// for by conversion, so it is the stream's own report (`got`) that tells whether `AAudio` could
/// give it.
pub fn rate_note(mixer_rate: u32, got: i32) -> (log::Level, String) {
    if u32::try_from(got) == Ok(mixer_rate) {
        (
            log::Level::Info,
            format!(
                "audio stream reopened at the mixer's {mixer_rate} Hz, asked for by conversion \
                 (`AAudio` converts when the new device runs at another rate)"
            ),
        )
    } else {
        (
            log::Level::Warn,
            format!(
                "audio stream reopened at {got} Hz although the mixer's {mixer_rate} Hz was asked \
                 for by conversion; sounds play at the wrong speed"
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
        let (sender, receiver) = channel();
        let chained = dropped == Dropped::AfterLosses;
        let upfront = if chained { &lost[..1] } else { lost };
        for error in upfront {
            sender.send(Event::Lost(*error)).unwrap();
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
            &mut Backoff::new(&FAST),
            first,
            || {
                opens.set(opens.get() + 1);
                if opens.get() <= failures {
                    log.borrow_mut().push("open failed".to_owned());
                    return Err("no device".to_owned());
                }
                let id = next.get();
                next.set(id + 1);
                log.borrow_mut().push(format!("opened {id}"));
                if dropped == Dropped::AfterOpen {
                    stopper.send(Event::Stop).unwrap();
                }
                if chained {
                    let event = later
                        .borrow_mut()
                        .next()
                        .map_or(Event::Stop, |e| Event::Lost(*e));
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
    fn the_first_try_after_a_good_stream_is_quick_and_the_next_ones_grow_and_run_out() {
        let mut backoff = Backoff::new(&RETRY_DELAYS);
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
        let mut backoff = Backoff::new(&RETRY_DELAYS);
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
        let mut backoff = Backoff::new(&FAST);
        while backoff.next_delay(Duration::ZERO).is_some() {}
        assert_eq!(backoff.next_delay(Duration::ZERO), None);
    }

    #[test]
    fn losses_five_seconds_apart_never_give_up() {
        let mut backoff = Backoff::new(&RETRY_DELAYS);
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
        let mut backoff = Backoff::new(&RETRY_DELAYS);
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
    fn the_first_stream_takes_the_devices_rate_and_a_reopened_one_the_mixers() {
        assert_eq!(rate_request(None), RateRequest::Native);
        // Whatever the new device runs at, `AAudio` is asked for the rate the mixer plays at.
        assert_eq!(rate_request(Some(48_000)), RateRequest::Converted(48_000));
        assert_eq!(rate_request(Some(44_100)), RateRequest::Converted(44_100));
    }

    #[test]
    fn a_reopened_stream_says_the_rate_it_was_asked_for_and_the_one_it_got() {
        let (level, line) = rate_note(48_000, 48_000);
        assert_eq!(level, Level::Info);
        assert!(line.contains("48000 Hz"), "{line}");
        assert!(line.contains("conversion"), "{line}");
        // `AAudio` gave another rate: the mixer plays at the wrong pitch, which is worth a warning.
        let (level, line) = rate_note(48_000, 44_100);
        assert_eq!(level, Level::Warn);
        assert!(
            line.contains("44100 Hz") && line.contains("48000 Hz"),
            "{line}"
        );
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
        sender.send(Event::Lost(StreamError::Disconnected)).unwrap();
        sender.send(Event::Stop).unwrap();
        let opens = Cell::new(0);
        let started = Instant::now();
        let ended = supervise(&receiver, &mut Backoff::new(&SLOW), (), || {
            opens.set(opens.get() + 1);
            Ok(())
        });
        assert_eq!(ended, Ended::Stopped);
        assert_eq!(opens.get(), 0);
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn dropping_the_handle_tells_the_thread_to_stop() {
        let (sender, receiver) = channel();
        drop(Reopening::new(sender));
        assert_eq!(receiver.recv(), Ok(Event::Stop));
    }
}
