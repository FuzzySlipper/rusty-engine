//! What flows in a place as the calls see it: what they hand its worker, and
//! the moment it published last.

use std::{sync::Arc, time::Duration};

use voxel_pockets::Pockets;

use super::worker::{Changes, Flows, Moment, Stream};
use crate::admitted_work::{still_pending, Absorb};

/// Worker seconds a place's smoke may owe, or its water, before admitted time
/// is dropped.
const MAX_BACKLOG_SECONDS: f64 = 1.0;

pub(super) struct Line<F: Flows> {
    stream: Arc<Stream<F>>,
    /// None until the place has been read.
    pub(super) latest: Option<Arc<Moment<F::Snapshot>>>,
    /// The number of the latest change.
    pub(super) revision: u64,
    /// What was changed since the worker was last handed anything.
    own: Changes<F::Changes>,
    /// The reading that changes are made on.
    reading: u64,
    /// Simulated seconds it was ever given to run.
    admitted: f64,
}

impl<F: Flows> Line<F> {
    pub(super) fn new(stream: Arc<Stream<F>>) -> Self {
        Self {
            stream,
            latest: None,
            revision: 0,
            own: Changes::default(),
            reading: 1,
            admitted: 0.0,
        }
    }

    /// Makes a change, in effect from the next admitted time.
    pub(super) fn change(&mut self, apply: impl FnOnce(&mut Changes<F::Changes>)) {
        self.revision += 1;
        apply(&mut self.own);
        self.own.revision = Some(self.revision);
    }

    /// Hands the worker what was changed. Before it is known which reading that
    /// goes by, the worker would do it on the one it has.
    fn hand_over(&mut self) {
        let mut own = std::mem::take(&mut self.own);
        if !own.is_empty() {
            own.reading = self.reading;
            (self.stream.lane.queue()).change(|changes| changes.absorb(own));
        }
    }

    /// Has it go by the reading of a number from here on.
    pub(super) fn go_by(&mut self, reading: u64) {
        self.reading = reading;
        self.change(|_| {});
    }

    /// Takes in what the worker published, and has `each` look at all of it that
    /// is new, in order.
    pub(super) fn read(&mut self, each: impl FnMut(&F::Snapshot)) {
        self.take(self.stream.lane.read(), each);
    }

    fn take(&mut self, moments: Vec<Arc<Moment<F::Snapshot>>>, mut each: impl FnMut(&F::Snapshot)) {
        for moment in moments {
            let was = self.of().map(Arc::as_ptr);
            if let Some(of) = moment.of.as_ref().filter(|of| was != Some(Arc::as_ptr(of))) {
                each(of);
            }
            self.latest = Some(moment);
        }
    }

    /// As [`Self::read`], once the worker has every change; says whether it
    /// does.
    pub(super) fn catch_up(&mut self, patience: Duration, each: impl FnMut(&F::Snapshot)) -> bool {
        self.hand_over();
        if self.waits() {
            let last = self.revision;
            let read = (self.stream.lane).read_until(patience, |moment| moment.revision == last);
            self.take(read, each);
        }
        !self.waits()
    }

    /// The latest change the worker has done.
    pub(super) fn done(&self) -> u64 {
        self.latest.as_ref().map_or(0, |latest| latest.revision)
    }

    /// Whether the worker has yet to do something it was given.
    pub(super) fn waits(&self) -> bool {
        self.done() != self.revision
    }

    pub(super) fn of(&self) -> Option<&Arc<F::Snapshot>> {
        self.latest.as_ref()?.of.as_ref()
    }

    /// The pockets it flows through, and what flows there.
    pub(super) fn both(&self) -> Option<(&Pockets, &F::Snapshot)> {
        let latest = self.latest.as_ref()?;
        Some((&latest.reading.pockets, latest.of.as_ref()?))
    }

    /// As a call finishes: gives it what the call changed, and the time it
    /// admitted at so many worker seconds for a simulated one, and has the
    /// worker look if there is anything to do.
    pub(super) fn settle(&mut self, seconds: Option<f64>, load: f64) {
        self.hand_over();
        if let Some(seconds) = seconds {
            let mut pending = self.stream.lane.queue();
            pending.admit(seconds, load, MAX_BACKLOG_SECONDS);
            self.admitted += seconds;
        }
        if seconds.is_some() || self.waits() {
            self.stream.lane.wake();
        }
    }

    /// Simulated seconds that wait for the worker or are being run, and those
    /// it never will.
    pub(super) fn owes(&self) -> (f64, f64) {
        let dropped = self.stream.lane.queue().dropped;
        let ran = self.latest.as_ref().map_or(0.0, |latest| latest.ran);
        (still_pending(self.admitted - ran - dropped), dropped)
    }
}
