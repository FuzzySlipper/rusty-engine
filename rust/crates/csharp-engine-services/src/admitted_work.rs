//! A bounded queue of changes and admitted time for a worker that simulates.
//!
//! What waits is an ordered queue of segments, each a set of changes followed
//! by the admitted time that runs under them. A bridge appends to it as a call
//! makes changes and as it finishes; its worker takes it from the front and runs
//! it in order, so a change always takes effect at the admitted boundary it
//! was made at, however late the worker gets to it.
//!
//! A worker that keeps up takes all that waits. One that is behind takes a
//! batch of [`BATCH_WORK`], so that what it publishes comes evenly and does not
//! stand still for as long as all of its backlog takes.
//!
//! The queue is bounded two ways. Time whose work would pass the backlog (owed
//! seconds at the measured cost of a simulated second) is dropped from the
//! oldest segments and reported, their changes carried forward. And past
//! [`MAX_PENDING_SEGMENTS`] the oldest two segments merge into one span of
//! time, the later one's changes deferred to the end of it and counted as
//! coalesced, so pending memory stays bounded even before a first advance has
//! measured anything.
//!
//! What a worker does depends on where it cuts the queue into batches, and
//! what a call reads on which batches were finished by then. Both pass a door
//! of the session's tape (docs/replay.md) on the update's side: a replayed
//! session cuts the queue where the recorded worker took it, and waits for
//! the batches the recorded call had.

use std::{
    collections::VecDeque,
    sync::{Arc, Condvar, Mutex, MutexGuard},
    time::{Duration, Instant},
};

/// Segments that may wait before the oldest merge.
pub(crate) const MAX_PENDING_SEGMENTS: usize = 16;
/// Admitted time that may be left unadvanced at the end of a batch: the last
/// step lands on the admitted boundary to within this.
pub(crate) const TIME_EPSILON: f64 = 1.0e-9;

/// Seconds that a call's sums may miss the worker's by, which ran the same time
/// cut into batches.
const SUMS_MISS: f64 = 1.0e-6;

/// Admitted seconds that wait for a worker or are being run, of those neither
/// run nor dropped by both sums: 0 once it has all.
pub(crate) fn still_pending(seconds: f64) -> f64 {
    if seconds > SUMS_MISS {
        seconds
    } else {
        0.0
    }
}

/// Worker seconds of a batch, at the measured cost of a simulated second. Less
/// would have a worker that just keeps up fall behind over what it publishes.
const BATCH_WORK: f64 = 0.1;
/// Seconds of the shortest batch, for a simulation whose steps are no longer.
pub(crate) const FRAME: f64 = 1.0 / 60.0;

/// Changes that keep only the latest value of each thing they change, so
/// merging two never grows past one of everything.
pub(crate) trait Absorb: Default {
    /// These changes followed by `later` ones.
    fn absorb(&mut self, later: Self);
    fn is_empty(&self) -> bool;
}

/// Changes, then the admitted time that runs under them.
#[derive(Debug, Default)]
pub(crate) struct Segment<C> {
    pub(crate) changes: C,
    pub(crate) seconds: f64,
}

/// One thing's work waiting for its worker.
#[derive(Debug, Default)]
pub(crate) struct Pending<C> {
    pub(crate) segments: VecDeque<Segment<C>>,
    /// Admitted seconds dropped here for the backlog, and changes deferred
    /// by merging segments.
    pub(crate) dropped: f64,
    pub(crate) coalesced: u64,
}

impl<C: Absorb> Pending<C> {
    /// Changes made now, in effect from the next admitted time.
    pub(crate) fn change(&mut self, apply: impl FnOnce(&mut C)) {
        match self.segments.back_mut() {
            Some(last) if last.seconds == 0.0 => apply(&mut last.changes),
            _ => {
                let mut segment = Segment::default();
                apply(&mut segment.changes);
                self.segments.push_back(segment);
            }
        }
    }

    /// Admitted time, run under every change made before it. Then the queue
    /// is held to `max_backlog` worker seconds at `load` worker seconds per
    /// simulated second, and to [`MAX_PENDING_SEGMENTS`].
    pub(crate) fn admit(&mut self, seconds: f64, load: f64, max_backlog: f64) {
        match self.segments.back_mut() {
            Some(last) => last.seconds += seconds,
            None => self.segments.push_back(Segment {
                changes: C::default(),
                seconds,
            }),
        }
        if load > 0.0 {
            let mut over = self.seconds() - max_backlog / load;
            while over > TIME_EPSILON {
                let alone = self.segments.len() == 1;
                let first = self.segments.front_mut().expect("time is pending");
                if first.seconds > over || alone {
                    let cut = over.min(first.seconds);
                    first.seconds -= cut;
                    self.dropped += cut;
                    break;
                }
                let first = self.segments.pop_front().expect("time is pending");
                over -= first.seconds;
                self.dropped += first.seconds;
                let next = self.segments.front_mut().expect("more than one segment");
                let mut changes = first.changes;
                changes.absorb(std::mem::take(&mut next.changes));
                next.changes = changes;
            }
        }
        while self.segments.len() > MAX_PENDING_SEGMENTS {
            let first = self.segments.pop_front().expect("segments are pending");
            let second = self.segments.pop_front().expect("segments are pending");
            let deferred = second.changes;
            match self.segments.front_mut() {
                Some(next) => {
                    let mut changes = deferred;
                    changes.absorb(std::mem::take(&mut next.changes));
                    next.changes = changes;
                }
                None => self.segments.push_front(Segment {
                    changes: deferred,
                    seconds: 0.0,
                }),
            }
            self.segments.push_front(Segment {
                changes: first.changes,
                seconds: first.seconds + second.seconds,
            });
            self.coalesced += 1;
        }
    }

    /// What waits, up to `most` seconds of it, for the worker to run in order.
    fn take(&mut self, most: f64) -> VecDeque<Segment<C>> {
        let mut piece = VecDeque::new();
        let mut left = most;
        while let Some(mut first) = self.segments.pop_front() {
            let over = first.seconds - left;
            if over > TIME_EPSILON {
                first.seconds = left;
                self.segments.push_front(Segment {
                    changes: C::default(),
                    seconds: over,
                });
            }
            left -= first.seconds;
            piece.push_back(first);
            if left <= TIME_EPSILON {
                break;
            }
        }
        piece
    }

    /// Whether there is anything to run.
    fn waits(&self) -> bool {
        (self.segments.iter()).any(|part| part.seconds > 0.0 || !part.changes.is_empty())
    }

    pub(crate) fn seconds(&self) -> f64 {
        (self.segments.iter()).fold(0.0, |all, segment| all + segment.seconds)
    }
}

/// Wakes a worker thread, and stops it.
#[derive(Debug, Default)]
pub(crate) struct Bell {
    rung: Mutex<Rung>,
    signal: Condvar,
}

#[derive(Debug, Default)]
struct Rung {
    called: bool,
    stop: bool,
}

impl Bell {
    fn rung(&self) -> MutexGuard<'_, Rung> {
        self.rung.lock().expect("worker bell")
    }

    pub(crate) fn ring(&self) {
        self.rung().called = true;
        self.signal.notify_one();
    }

    /// The worker ends once it hears it: what it is in finishes and is thrown
    /// away.
    pub(crate) fn stop(&self) {
        self.rung().stop = true;
        self.signal.notify_one();
    }

    pub(crate) fn stopped(&self) -> bool {
        self.rung().stop
    }

    /// Waits to be rung; false once the worker is to stop.
    pub(crate) fn wait(&self) -> bool {
        let mut rung = self.rung();
        while !(rung.called || rung.stop) {
            rung = self.signal.wait(rung).expect("worker bell");
        }
        rung.called = false;
        !rung.stop
    }
}

/// One thing a worker simulates, between the update and the worker: the queue
/// of its work, and what each batch of it published.
#[derive(Debug)]
pub(crate) struct Lane<C, S> {
    bell: Arc<Bell>,
    queue: Mutex<Queue<C>>,
    published: Mutex<VecDeque<S>>,
    publishes: Condvar,
}

#[derive(Debug)]
pub(crate) struct Queue<C> {
    pending: Pending<C>,
    /// The seconds a batch may be held to, and those it is held to now.
    bounds: [f64; 2],
    batch: f64,
    /// Batches the worker took that the update has yet to tell the tape of.
    taken: u64,
    /// In a replay the update cuts the batches, and the worker takes those.
    cut_by_tape: bool,
    batches: VecDeque<VecDeque<Segment<C>>>,
    /// Batches cut here that no call has read, and those a call read before
    /// the tape told of their cut.
    unread: u64,
    ahead: u64,
}

impl<C> std::ops::Deref for Queue<C> {
    type Target = Pending<C>;

    fn deref(&self) -> &Pending<C> {
        &self.pending
    }
}

impl<C> std::ops::DerefMut for Queue<C> {
    fn deref_mut(&mut self) -> &mut Pending<C> {
        &mut self.pending
    }
}

impl<C: Absorb> Queue<C> {
    /// As [`Pending::admit`], and holds batches to their work at this load.
    pub(crate) fn admit(&mut self, seconds: f64, load: f64, max_backlog: f64) {
        self.pending.admit(seconds, load, max_backlog);
        let [least, most] = self.bounds;
        self.batch = (BATCH_WORK / load).clamp(least, most);
    }

    fn cut(&mut self) {
        self.unread += 1;
        self.batches.push_back(self.pending.take(self.batch));
    }
}

impl<C: Absorb, S> Lane<C, S> {
    /// One whose batches are of so much work, and no shorter than `least`
    /// seconds: a step of its simulation, without which it has nothing new.
    pub(crate) fn new(bell: Arc<Bell>, least: f64) -> Self {
        Self::held_to(bell, [least, f64::INFINITY])
    }

    /// One whose batches are `seconds` whatever they cost, for a load that
    /// changes faster than it is measured.
    pub(crate) fn in_pieces(bell: Arc<Bell>, seconds: f64) -> Self {
        Self::held_to(bell, [seconds; 2])
    }

    fn held_to(bell: Arc<Bell>, bounds: [f64; 2]) -> Self {
        Self {
            bell,
            queue: Mutex::new(Queue {
                pending: Pending {
                    segments: VecDeque::new(),
                    dropped: 0.0,
                    coalesced: 0,
                },
                bounds,
                batch: bounds[1],
                taken: 0,
                cut_by_tape: false,
                batches: VecDeque::new(),
                unread: 0,
                ahead: 0,
            }),
            published: Mutex::new(VecDeque::new()),
            publishes: Condvar::new(),
        }
    }

    /// The queue, for the update to add to or to read.
    pub(crate) fn queue(&self) -> MutexGuard<'_, Queue<C>> {
        let mut queue = self.queue.lock().expect("a worker's queue");
        queue.cut_by_tape = runtime_replay::answers();
        let taken = std::mem::take(&mut queue.taken);
        let taken = runtime_replay::take_in("batch taken", taken);
        if queue.cut_by_tape {
            for _ in 0..taken {
                if queue.ahead > 0 {
                    queue.ahead -= 1;
                } else {
                    queue.cut();
                    self.bell.ring();
                }
            }
        }
        queue
    }

    /// Changes that are a batch of their own, whatever else waits. Where the
    /// worker takes it depends on nothing, so the tape does not tell of it.
    pub(crate) fn hand(&self, changes: C) {
        self.hand_batch(VecDeque::from([Segment {
            changes,
            seconds: 0.0,
        }]));
    }

    /// As [`Self::hand`], for changes with the time that runs under them.
    pub(crate) fn hand_batch(&self, batch: VecDeque<Segment<C>>) {
        let mut queue = self.queue.lock().expect("a worker's queue");
        queue.unread += 1;
        queue.batches.push_back(batch);
        drop(queue);
        self.bell.ring();
    }

    pub(crate) fn wake(&self) {
        self.bell.ring();
    }

    /// What the batches finished since the last look published, in order.
    pub(crate) fn read(&self) -> Vec<S> {
        let finished = self.published.lock().expect("a worker's slot").len();
        self.read_first(finished)
    }

    /// As [`Self::read`], once the latest that was published is `enough`, or
    /// `patience` ran out.
    pub(crate) fn read_until(&self, patience: Duration, enough: impl Fn(&S) -> bool) -> Vec<S> {
        let mut finished = 0;
        if !runtime_replay::answers() {
            self.bell.ring();
            let published = self.published.lock().expect("a worker's slot");
            let (published, _) = (self.publishes)
                .wait_timeout_while(published, patience, |published| {
                    !published.back().is_some_and(&enough)
                })
                .expect("a worker's slot");
            finished = published.len();
        }
        self.read_first(finished)
    }

    /// The first `finished` publications; in a replay, as many as the
    /// recorded call read.
    fn read_first(&self, finished: usize) -> Vec<S> {
        let count = runtime_replay::take_in("batches read", finished as u64);
        if !runtime_replay::answers() {
            let mut published = self.published.lock().expect("a worker's slot");
            return published.drain(..count as usize).collect();
        }
        if count == 0 {
            return Vec::new();
        }
        // The last of them may have been taken since the queue was last added
        // to.
        let mut queue = self.queue.lock().expect("a worker's queue");
        while queue.unread < count {
            queue.cut();
            queue.ahead += 1;
        }
        queue.unread -= count;
        drop(queue);
        self.bell.ring();
        let count = count as usize;
        let until = Instant::now() + runtime_replay::PATIENCE;
        let published = self.published.lock().expect("a worker's slot");
        let left = until.saturating_duration_since(Instant::now());
        let (mut published, late) = (self.publishes)
            .wait_timeout_while(published, left, |published| published.len() < count)
            .expect("a worker's slot");
        if late.timed_out() {
            runtime_replay::gave_up("batches read");
        }
        let count = count.min(published.len());
        published.drain(..count).collect()
    }

    /// What waits, or the first batch of it, for the worker to run in order;
    /// nothing when there is none.
    pub(crate) fn take(&self) -> Option<VecDeque<Segment<C>>> {
        let mut queue = self.queue.lock().expect("a worker's queue");
        if let Some(batch) = queue.batches.pop_front() {
            if !queue.batches.is_empty() {
                self.bell.ring();
            }
            return Some(batch);
        }
        if queue.cut_by_tape || !queue.pending.waits() {
            return None;
        }
        queue.taken += 1;
        let seconds = queue.batch;
        let batch = queue.pending.take(seconds);
        if queue.pending.waits() {
            self.bell.ring();
        }
        Some(batch)
    }

    /// The worker publishes what a batch came to.
    pub(crate) fn publish(&self, result: S) {
        let mut published = self.published.lock().expect("a worker's slot");
        published.push_back(result);
        self.publishes.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use runtime_replay::{begin_call, end_call, hold, publish, Tape};

    use super::*;

    #[derive(Debug, Default)]
    struct Notes(Vec<u32>);

    impl Absorb for Notes {
        fn absorb(&mut self, later: Self) {
            self.0.extend(later.0);
        }

        fn is_empty(&self) -> bool {
            self.0.is_empty()
        }
    }

    const CALLS: u64 = 120;

    /// Calls that note something and admit time, over a worker that takes
    /// `slow(batch)` for each batch, held to `bounds` at `load`. What each call
    /// read: the notes up to the end of each batch, and its time.
    fn run(
        mut tape: Tape,
        (bounds, load): ([f64; 2], f64),
        slow: fn(usize) -> u64,
    ) -> Vec<Vec<(usize, u64)>> {
        let bell = Arc::new(Bell::default());
        let lane = Arc::new(Lane::<Notes, (usize, u64)>::held_to(bell.clone(), bounds));
        let worker = std::thread::spawn({
            let (lane, bell) = (lane.clone(), bell.clone());
            move || {
                let (mut batches, mut notes) = (0, 0);
                while bell.wait() {
                    let Some(batch) = lane.take() else { continue };
                    batches += 1;
                    std::thread::sleep(Duration::from_micros(slow(batches)));
                    let milliseconds = batch.iter().map(|part| part.seconds * 1000.0);
                    let time = milliseconds.sum::<f64>().round() as u64;
                    for note in batch.into_iter().flat_map(|part| part.changes.0) {
                        assert_eq!(note, notes as u32, "in order, each once");
                        notes += 1;
                    }
                    lane.publish((notes, time));
                }
            }
        });
        let mut reads = Vec::new();
        let replays = tape.is_replay();
        for call in 0..CALLS {
            if replays {
                assert_eq!(tape.next(Duration::MAX).map(|(_, call)| call), Some(call));
            } else {
                tape.asked(Duration::from_millis(call), &call, false);
            }
            let mut slot = Some(tape);
            let held = hold(&mut slot);
            begin_call("update", call);
            // Every so often a call waits for all it knows of, as a save does.
            let read = match call % 40 {
                39 => lane.read_until(Duration::from_secs(20), |(notes, _)| {
                    *notes == call as usize
                }),
                _ => lane.read(),
            };
            publish("read", &read);
            reads.push(read);
            lane.queue().change(|notes| notes.0.push(call as u32));
            lane.queue().admit(0.016, load, 1.0);
            bell.ring();
            end_call();
            drop(held);
            tape = slot.expect("given back");
            tape.done();
            std::thread::sleep(Duration::from_micros(300));
        }
        bell.stop();
        worker.join().unwrap();
        if let Some(progress) = tape.progress() {
            assert!(progress.differences.is_empty(), "{progress:?}");
        }
        reads
    }

    #[test]
    fn a_replayed_worker_gets_the_recorded_batches_and_each_call_reads_what_it_did() {
        // All that waits, as nothing is measured; pieces that are less than a
        // call admits; and batches of a worker that drops time.
        let whole = [0.001, f64::INFINITY];
        for (held, most) in [
            ((whole, 0.0), None),
            (([0.006; 2], 0.0), Some(6)),
            ((whole, 20.0), Some(5)),
        ] {
            let directory = tempfile::tempdir().unwrap();
            let path: &Path = &directory.path().join("session.jsonl.zst");
            let recorded = run(Tape::record(path).unwrap(), held, |batch| {
                [100, 2500, 0, 700][batch % 4]
            });
            let batches: Vec<_> = recorded.iter().flatten().collect();
            let longest = batches.iter().map(|(_, time)| *time).max().unwrap();
            assert!(most.map_or(longest > 16, |most| longest == most));
            for slow in [|_| 0, |batch: usize| [900, 0][batch % 2]] {
                assert_eq!(run(Tape::replay(path).unwrap(), held, slow), recorded);
            }
        }
    }
}
