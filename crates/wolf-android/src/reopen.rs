// crates/wolf-android/src/reopen.rs
//! Keeping the low-latency audio stream alive when the device changes.
//!
//! Headphones unplugged, Bluetooth off or a route change that Android reports as a disconnect
//! stop the Oboe stream and close it. Oboe calls the error callback of the stream on a thread of
//! its own, with the stream already closed; it may not be reopened from inside that callback, so
//! the callback only reports the loss ([`Event::Lost`]) to a thread that owns every stream of the
//! output ([`supervise`]), which opens the next one after a delay. The delays grow and run out
//! ([`Backoff`]): a device that cannot be opened leaves the game running without sound.
//!
//! Nothing here touches Oboe, so the decisions are tested on any host.

#![cfg_attr(not(target_os = "android"), allow(dead_code))]

use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

/// How long to wait before each try at reopening, one entry per try. Once they are used up the
/// stream is given up.
pub const RETRY_DELAYS: [Duration; 5] = [
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
    Duration::from_secs(8),
    Duration::from_secs(16),
];

/// A stream that lived this long was working: its loss starts the delays over.
pub const STABLE_FOR: Duration = Duration::from_secs(30);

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
    /// This rate, whatever the device runs at, converted by Oboe where they differ.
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
    failures: usize,
}

impl Backoff {
    pub fn new(delays: &'static [Duration]) -> Self {
        Self {
            delays,
            failures: 0,
        }
    }

    /// How many tries there are in all.
    pub fn tries(&self) -> usize {
        self.delays.len()
    }

    /// The try the last [`next_delay`](Self::next_delay) was for, counting from 1.
    pub fn attempt(&self) -> usize {
        self.failures
    }

    /// The wait before the next try, after a stream (or a try) that lasted `lived`; `None` when
    /// the tries are used up.
    pub fn next_delay(&mut self, lived: Duration) -> Option<Duration> {
        if lived >= STABLE_FOR {
            self.failures = 0;
        }
        let delay = self.delays.get(self.failures).copied();
        self.failures = self.failures.saturating_add(1);
        delay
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
/// calls `open` until one opens or the tries are used up.
pub fn supervise<S>(
    events: &Receiver<Event>,
    backoff: &mut Backoff,
    first: S,
    mut open: impl FnMut() -> Result<S, String>,
) -> Ended {
    let mut stream = first;
    let mut opened_at = Instant::now();
    loop {
        match events.recv() {
            Ok(Event::Lost(error)) if error.reopens() => {
                // The old stream is closed before the next one is asked for.
                drop(stream);
                let mut lived = opened_at.elapsed();
                loop {
                    let Some(delay) = backoff.next_delay(lived) else {
                        log::error!(
                            "audio stream lost ({error:?}) and not reopened after {} tries; \
                             the game goes on without sound",
                            backoff.tries()
                        );
                        return Ended::GaveUp;
                    };
                    log::warn!(
                        "audio stream lost ({error:?}); reopening in {delay:?} (try {} of {})",
                        backoff.attempt(),
                        backoff.tries()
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
                            opened_at = Instant::now();
                            break;
                        }
                        Err(reason) => {
                            log::warn!("audio stream did not reopen: {reason}");
                            lived = Duration::ZERO;
                        }
                    }
                }
            }
            Ok(Event::Lost(error)) => {
                log::warn!("audio stream lost ({error:?}); not reopened");
            }
            Ok(Event::Stop) | Err(_) => return Ended::Stopped,
        }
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
    use pretty_assertions::assert_eq;
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    use std::sync::mpsc::channel;

    const FAST: [Duration; 3] = [
        Duration::from_millis(1),
        Duration::from_millis(2),
        Duration::from_millis(3),
    ];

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
        /// Once the losses are queued.
        Straight,
        /// As soon as a new stream opens.
        AfterOpen,
        /// Not at all: the supervisor ends by itself.
        Never,
    }

    /// Runs the supervisor over `lost` (the losses it is told of) with an opener that fails
    /// `failures` times first.
    fn run(lost: &[StreamError], failures: u32, dropped: Dropped) -> (Ended, Vec<String>, u32) {
        let (sender, receiver) = channel();
        for error in lost {
            sender.send(Event::Lost(*error)).unwrap();
        }
        if dropped == Dropped::Straight {
            sender.send(Event::Stop).unwrap();
        }
        let stopper = sender.clone();
        let log = Rc::new(RefCell::new(Vec::new()));
        let opens = Cell::new(0);
        let next = Cell::new(1);
        let first = Fake {
            id: 0,
            log: Rc::clone(&log),
        };
        let ended = supervise(&receiver, &mut Backoff::new(&FAST), first, || {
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
            Ok(Fake {
                id,
                log: Rc::clone(&log),
            })
        });
        let log = log.borrow().clone();
        (ended, log, opens.get())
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
    fn the_delays_start_at_a_second_grow_and_run_out() {
        let mut backoff = Backoff::new(&RETRY_DELAYS);
        assert_eq!(backoff.tries(), 5);
        assert_eq!(backoff.attempt(), 0);
        let seen: Vec<_> = (0..6).map(|_| backoff.next_delay(Duration::ZERO)).collect();
        assert_eq!(backoff.attempt(), 6);
        let seconds = |s| Some(Duration::from_secs(s));
        assert_eq!(
            seen,
            [
                seconds(1),
                seconds(2),
                seconds(4),
                seconds(8),
                seconds(16),
                None
            ]
        );
    }

    #[test]
    fn a_stream_that_lived_long_starts_the_delays_over_and_a_short_one_does_not() {
        let mut backoff = Backoff::new(&RETRY_DELAYS);
        assert_eq!(backoff.next_delay(Duration::ZERO), Some(RETRY_DELAYS[0]));
        assert_eq!(
            backoff.next_delay(STABLE_FOR - Duration::from_millis(1)),
            Some(RETRY_DELAYS[1])
        );
        assert_eq!(backoff.next_delay(STABLE_FOR), Some(RETRY_DELAYS[0]));
        // After the tries are used up it stays given up.
        let mut backoff = Backoff::new(&FAST);
        while backoff.next_delay(Duration::ZERO).is_some() {}
        assert_eq!(backoff.next_delay(Duration::ZERO), None);
    }

    #[test]
    fn the_first_stream_takes_the_devices_rate_and_a_reopened_one_the_mixers() {
        assert_eq!(rate_request(None), RateRequest::Native);
        // Whatever the new device runs at, Oboe is asked for the rate the mixer plays at.
        assert_eq!(rate_request(Some(48_000)), RateRequest::Converted(48_000));
        assert_eq!(rate_request(Some(44_100)), RateRequest::Converted(44_100));
    }

    #[test]
    fn a_lost_stream_is_closed_and_replaced() {
        let (ended, log, opens) = run(&[StreamError::Disconnected], 0, Dropped::AfterOpen);
        assert_eq!(ended, Ended::Stopped);
        assert_eq!(log, ["closed 0", "opened 1", "closed 1"]);
        assert_eq!(opens, 1);
    }

    #[test]
    fn a_refused_request_is_left_alone() {
        let (ended, log, opens) = run(&[StreamError::Refused], 0, Dropped::Straight);
        assert_eq!(ended, Ended::Stopped);
        assert_eq!(opens, 0);
        assert!(!log.contains(&"opened 1".to_owned()));
    }

    #[test]
    fn a_failed_open_is_tried_again_until_one_opens() {
        let (ended, log, opens) = run(&[StreamError::Disconnected], 2, Dropped::AfterOpen);
        assert_eq!(ended, Ended::Stopped);
        assert_eq!(opens, 3);
        assert_eq!(
            log,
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
    fn when_every_try_fails_it_gives_up_once_and_does_not_loop() {
        let (ended, log, opens) = run(&[StreamError::Disconnected], 100, Dropped::Never);
        assert_eq!(ended, Ended::GaveUp);
        assert_eq!(opens, 3);
        assert_eq!(log.iter().filter(|l| *l == "open failed").count(), 3);
    }

    #[test]
    fn a_device_that_keeps_dropping_the_new_stream_is_given_up_too() {
        let (ended, _, opens) = run(&[StreamError::Disconnected; 10], 0, Dropped::AfterOpen);
        assert_eq!(ended, Ended::GaveUp);
        assert_eq!(opens, 3);
    }

    #[test]
    fn stopping_during_the_wait_ends_without_opening() {
        static SLOW: [Duration; 1] = [Duration::from_secs(60)];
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
