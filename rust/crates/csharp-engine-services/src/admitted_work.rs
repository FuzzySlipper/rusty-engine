//! A bounded queue of changes and admitted time for a worker that simulates.
//!
//! What waits is an ordered queue of segments, each a set of changes followed
//! by the admitted time that runs under them. A bridge appends to it as a call
//! makes changes and as it finishes; its worker takes the whole queue and runs
//! it in order, so a change always takes effect at the admitted boundary it
//! was made at, however late the worker gets to it.
//!
//! The queue is bounded two ways. Time whose work would pass the backlog (owed
//! seconds at the measured cost of a simulated second) is dropped from the
//! oldest segments and reported, their changes carried forward. And past
//! [`MAX_PENDING_SEGMENTS`] the oldest two segments merge into one span of
//! time, the later one's changes deferred to the end of it and counted as
//! coalesced, so pending memory stays bounded even before a first advance has
//! measured anything.

use std::collections::VecDeque;

/// Segments that may wait before the oldest merge.
pub(crate) const MAX_PENDING_SEGMENTS: usize = 16;
/// Admitted time that may be left unadvanced at the end of a batch: the last
/// step lands on the admitted boundary to within this.
pub(crate) const TIME_EPSILON: f64 = 1.0e-9;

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

    /// All that waits, for the worker to run in order.
    pub(crate) fn take(&mut self) -> VecDeque<Segment<C>> {
        std::mem::take(&mut self.segments)
    }

    pub(crate) fn seconds(&self) -> f64 {
        (self.segments.iter()).fold(0.0, |all, segment| all + segment.seconds)
    }
}
