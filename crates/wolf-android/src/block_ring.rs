// crates/wolf-android/src/block_ring.rs
//! A ring of blocks rendered ahead of the audio callback.
//!
//! The device's callback asks for as few as a hundred frames at a time, much less than the block a
//! synthesizer renders in one go, and it must not wait for one. A [`BlockProducer`] runs on its own
//! thread and keeps the ring full; the callback only takes finished blocks out of it, reads them in
//! pieces of any size, and gives them back for reuse.
//!
//! The end of the source is announced through the ring itself ([`Item::End`], sent after the last
//! block), never inferred from the producer's thread being gone: the reader knows the end the
//! moment it takes the last block out, and mistakes it for a late block only while the producer is
//! still working out that it has ended.

use std::sync::mpsc::{Receiver, SyncSender, TryRecvError, sync_channel};

/// What a [`BlockRing`] does when the callback needs a block that is not there yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Starved {
    /// Plays a short silence and counts an underrun: the callback never waits.
    Silence,
    /// Waits for the block: for offline use, where nothing is real-time.
    Wait,
}

/// Renders the blocks, one after the other, on the ring's thread.
pub trait BlockProducer: Send + 'static {
    /// Renders the next block into `block` (cleared first, any length); `false` once there are
    /// no more blocks.
    fn render(&mut self, block: &mut Vec<f32>) -> bool;
}

/// What the producer's thread hands to the reader.
enum Item {
    /// A rendered block.
    Block(Vec<f32>),
    /// The producer ended: no block follows.
    End,
}

/// Renders blocks into `ready` until the producer ends or the reader is gone. The end is sent
/// before the producer is dropped and the thread exits. A thread that dies without sending it
/// (a panic) closes the channel, which ends the reader too.
fn produce(
    mut producer: impl BlockProducer,
    ready: &SyncSender<Item>,
    reusable: &Receiver<Vec<f32>>,
) {
    loop {
        let mut block = reusable.try_recv().unwrap_or_default();
        if !producer.render(&mut block) {
            // A reader that is gone needs no end.
            let _ = ready.send(Item::End);
            return;
        }
        if ready.send(Item::Block(block)).is_err() {
            return;
        }
    }
}

/// The samples read from the ring: blocks rendered ahead, read in pieces of any size.
pub struct BlockRing {
    blocks: Receiver<Item>,
    spare: SyncSender<Vec<f32>>,
    starved: Starved,
    current: Vec<f32>,
    position: usize,
    underruns: u32,
    ended: bool,
}

impl BlockRing {
    /// Samples of silence played for a block that is late.
    pub const SILENCE_SAMPLES: usize = 128;

    /// Starts `producer` on its own thread, `capacity` blocks ahead of the reader.
    ///
    /// # Errors
    ///
    /// The thread cannot be started.
    pub fn spawn(
        producer: impl BlockProducer,
        capacity: usize,
        starved: Starved,
    ) -> std::io::Result<Self> {
        // One more than `capacity`, for the end: it never waits for the reader to make room, and
        // the ring still holds `capacity` blocks ahead.
        let (ready, blocks) = sync_channel::<Item>(capacity + 1);
        let (spare, reusable) = sync_channel::<Vec<f32>>(capacity + 2);
        std::thread::Builder::new()
            .name("block-ring".to_owned())
            .spawn(move || produce(producer, &ready, &reusable))?;
        Ok(Self {
            blocks,
            spare,
            starved,
            current: Vec::new(),
            position: 0,
            underruns: 0,
            ended: false,
        })
    }

    /// The next sample, or `None` once the producer ended and every block was read.
    pub fn next_sample(&mut self) -> Option<f32> {
        if self.position >= self.current.len() && !self.advance() {
            return None;
        }
        let sample = self.current.get(self.position).copied();
        self.position += 1;
        sample
    }

    /// Moves on to the next block; `false` when there will be none.
    fn advance(&mut self) -> bool {
        if self.ended {
            return false;
        }
        let item = match self.blocks.try_recv() {
            Ok(item) => Some(item),
            Err(TryRecvError::Disconnected) => None,
            Err(TryRecvError::Empty) => match self.starved {
                Starved::Silence => {
                    self.underruns += 1;
                    self.current.clear();
                    self.current.resize(Self::SILENCE_SAMPLES, 0.0);
                    self.position = 0;
                    return true;
                }
                Starved::Wait => self.blocks.recv().ok(),
            },
        };
        let Some(Item::Block(block)) = item else {
            // The end was announced, or the thread is gone without announcing it.
            self.ended = true;
            return false;
        };
        let spent = std::mem::replace(&mut self.current, block);
        // A full spare queue only means the producer has enough to reuse.
        let _ = self.spare.try_send(spent);
        self.position = 0;
        true
    }

    /// How many times a block was late.
    pub fn underruns(&self) -> u32 {
        self.underruns
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    const BLOCK: usize = 8;

    /// Blocks of a rising count, `total` of them, then it ends. `done` is set when the ring's
    /// thread lets go of the producer, which it does only after it announced the end.
    struct Counting {
        next: f32,
        left: usize,
        done: Arc<AtomicBool>,
    }

    impl Drop for Counting {
        fn drop(&mut self) {
            self.done.store(true, Ordering::SeqCst);
        }
    }

    impl BlockProducer for Counting {
        fn render(&mut self, block: &mut Vec<f32>) -> bool {
            if self.left == 0 {
                return false;
            }
            self.left -= 1;
            block.clear();
            for _ in 0..BLOCK {
                block.push(self.next);
                self.next += 1.0;
            }
            true
        }
    }

    fn counting(total: usize) -> (Counting, Arc<AtomicBool>) {
        let done = Arc::new(AtomicBool::new(false));
        let producer = Counting {
            next: 0.0,
            left: total,
            done: Arc::clone(&done),
        };
        (producer, done)
    }

    /// Reads `count` samples in pieces of `piece`.
    fn read_in_pieces(ring: &mut BlockRing, count: usize, piece: usize) -> Vec<f32> {
        let mut out = Vec::new();
        while out.len() < count {
            for _ in 0..piece.min(count - out.len()) {
                out.push(ring.next_sample().expect("the ring ended early"));
            }
        }
        out
    }

    fn wait_until_rendered(done: &AtomicBool) {
        wait_for(done);
    }

    fn wait_for(flag: &AtomicBool) {
        while !flag.load(Ordering::SeqCst) {
            std::thread::yield_now();
        }
    }

    /// Sets its flag when dropped, so a test that fails never leaves a thread held.
    struct Release(Arc<AtomicBool>);

    impl Drop for Release {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    /// Spins until `flag` is set, without taking a core all to itself.
    fn hold_until(flag: &AtomicBool) {
        while !flag.load(Ordering::SeqCst) {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    #[test]
    fn the_samples_are_continuous_whatever_the_size_of_the_pieces_read() {
        // Smaller than a block, not a divisor of it, a block, and larger than a block.
        for piece in [1, 3, BLOCK - 1, BLOCK, BLOCK + 1, BLOCK * 3 + 5] {
            let (producer, done) = counting(6);
            let mut ring = BlockRing::spawn(producer, 6, Starved::Silence).unwrap();
            wait_until_rendered(&done);
            let samples = read_in_pieces(&mut ring, BLOCK * 6, piece);
            let expected: Vec<f32> = (0..BLOCK * 6).map(|n| n as f32).collect();
            assert_eq!(samples, expected, "pieces of {piece}");
            assert_eq!(ring.underruns(), 0, "pieces of {piece}");
        }
    }

    #[test]
    fn the_ring_ends_when_the_producer_ends_and_the_blocks_are_read() {
        let (producer, done) = counting(2);
        let mut ring = BlockRing::spawn(producer, 4, Starved::Silence).unwrap();
        wait_until_rendered(&done);
        assert_eq!(read_in_pieces(&mut ring, BLOCK * 2, 5).len(), BLOCK * 2);
        assert_eq!(ring.next_sample(), None);
        assert_eq!(ring.next_sample(), None);
    }

    /// Delegates to `inner`, and holds the thread when the ring lets go of it: by then the end has
    /// been announced, but the thread has not exited and its channel is not closed.
    struct HeldAtExit {
        inner: Counting,
        entered: Arc<AtomicBool>,
        release: Arc<AtomicBool>,
    }

    impl BlockProducer for HeldAtExit {
        fn render(&mut self, block: &mut Vec<f32>) -> bool {
            self.inner.render(block)
        }
    }

    impl Drop for HeldAtExit {
        fn drop(&mut self) {
            self.entered.store(true, Ordering::SeqCst);
            hold_until(&self.release);
        }
    }

    #[test]
    fn the_end_is_known_when_announced_and_not_when_the_thread_has_exited() {
        let (inner, _) = counting(2);
        let entered = Arc::new(AtomicBool::new(false));
        let release = Arc::new(AtomicBool::new(false));
        let _release = Release(Arc::clone(&release));
        let producer = HeldAtExit {
            inner,
            entered: Arc::clone(&entered),
            release,
        };
        let mut ring = BlockRing::spawn(producer, 4, Starved::Silence).unwrap();
        wait_for(&entered);
        // The thread is still alive and holds the sender: only the announcement ends the ring.
        assert_eq!(read_in_pieces(&mut ring, BLOCK * 2, 3).len(), BLOCK * 2);
        assert_eq!(ring.next_sample(), None);
        assert_eq!(ring.underruns(), 0);
    }

    /// Renders `total` blocks, then holds in the render that ends the source until released.
    struct Stalled {
        inner: Counting,
        stalled: Arc<AtomicBool>,
        release: Arc<AtomicBool>,
    }

    impl BlockProducer for Stalled {
        fn render(&mut self, block: &mut Vec<f32>) -> bool {
            if self.inner.left == 0 {
                self.stalled.store(true, Ordering::SeqCst);
                hold_until(&self.release);
            }
            self.inner.render(block)
        }
    }

    #[test]
    fn a_late_end_is_a_late_block_until_the_end_arrives_and_then_none() {
        let (inner, exited) = counting(2);
        let stalled = Arc::new(AtomicBool::new(false));
        let release = Arc::new(AtomicBool::new(false));
        let _release = Release(Arc::clone(&release));
        let producer = Stalled {
            inner,
            stalled: Arc::clone(&stalled),
            release: Arc::clone(&release),
        };
        let mut ring = BlockRing::spawn(producer, 4, Starved::Silence).unwrap();
        wait_for(&stalled);
        // Every block is read while the end has not been sent: the next one is simply late.
        assert_eq!(read_in_pieces(&mut ring, BLOCK * 2, 5).len(), BLOCK * 2);
        for _ in 0..BlockRing::SILENCE_SAMPLES {
            assert_eq!(ring.next_sample(), Some(0.0));
        }
        assert_eq!(ring.underruns(), 1);
        release.store(true, Ordering::SeqCst);
        wait_for(&exited);
        assert_eq!(ring.next_sample(), None);
        assert_eq!(ring.next_sample(), None);
        assert_eq!(ring.underruns(), 1);
    }

    #[test]
    fn a_source_that_ends_promptly_counts_no_underrun_whatever_the_size_of_the_pieces() {
        for piece in [
            1,
            2,
            3,
            7,
            BLOCK - 1,
            BLOCK,
            BLOCK + 1,
            BLOCK * 3,
            100,
            1000,
        ] {
            let (producer, done) = counting(5);
            let mut ring = BlockRing::spawn(producer, 8, Starved::Silence).unwrap();
            wait_until_rendered(&done);
            let samples = read_in_pieces(&mut ring, BLOCK * 5, piece);
            let expected: Vec<f32> = (0..BLOCK * 5).map(|n| n as f32).collect();
            assert_eq!(samples, expected, "pieces of {piece}");
            assert_eq!(ring.next_sample(), None, "pieces of {piece}");
            assert_eq!(ring.underruns(), 0, "pieces of {piece}");
        }
    }

    #[test]
    fn a_producer_that_panics_ends_the_ring_once_its_blocks_are_read() {
        struct Panics(bool);
        impl BlockProducer for Panics {
            fn render(&mut self, block: &mut Vec<f32>) -> bool {
                assert!(!self.0, "the producer fails on purpose");
                self.0 = true;
                block.clear();
                block.resize(BLOCK, 1.0);
                true
            }
        }
        let mut ring = BlockRing::spawn(Panics(false), 4, Starved::Wait).unwrap();
        assert_eq!(read_in_pieces(&mut ring, BLOCK, 4), vec![1.0; BLOCK]);
        assert_eq!(ring.next_sample(), None);
        assert_eq!(ring.underruns(), 0);
    }

    #[test]
    fn a_late_block_plays_silence_and_is_counted_when_the_reader_must_not_wait() {
        /// Renders nothing until released.
        struct Held(Arc<AtomicBool>);
        impl BlockProducer for Held {
            fn render(&mut self, block: &mut Vec<f32>) -> bool {
                while !self.0.load(Ordering::SeqCst) {
                    std::thread::yield_now();
                }
                block.clear();
                block.resize(BLOCK, 1.0);
                false
            }
        }
        let release = Arc::new(AtomicBool::new(false));
        let mut ring = BlockRing::spawn(Held(Arc::clone(&release)), 2, Starved::Silence).unwrap();
        assert_eq!(ring.next_sample(), Some(0.0));
        assert_eq!(ring.underruns(), 1);
        release.store(true, Ordering::SeqCst);
    }

    #[test]
    fn a_reader_that_may_wait_gets_every_block_in_order() {
        let (producer, _) = counting(50);
        // A ring of two blocks: the reader outruns the producer all the time.
        let mut ring = BlockRing::spawn(producer, 2, Starved::Wait).unwrap();
        let samples = read_in_pieces(&mut ring, BLOCK * 50, 3);
        let expected: Vec<f32> = (0..BLOCK * 50).map(|n| n as f32).collect();
        assert_eq!(samples, expected);
        assert_eq!(ring.underruns(), 0);
        assert_eq!(ring.next_sample(), None);
    }

    #[test]
    fn dropping_the_ring_stops_the_producer() {
        struct Endless(Arc<AtomicBool>);
        impl BlockProducer for Endless {
            fn render(&mut self, block: &mut Vec<f32>) -> bool {
                block.clear();
                block.resize(BLOCK, 0.0);
                true
            }
        }
        impl Drop for Endless {
            fn drop(&mut self) {
                self.0.store(true, Ordering::SeqCst);
            }
        }
        let gone = Arc::new(AtomicBool::new(false));
        let ring = BlockRing::spawn(Endless(Arc::clone(&gone)), 2, Starved::Silence).unwrap();
        drop(ring);
        wait_until_rendered(&gone);
    }
}
