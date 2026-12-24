//! The recorded side of a replay: what comes next, and what differs.

use std::collections::{BTreeMap, VecDeque};

use serde::Serialize;
use serde_json::Value;

use crate::{Answer, Call, Line};

/// The first call in which one part of what is published differs.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Difference {
    /// A kind of frame operation, a field of a UI projection, a door.
    pub part: String,
    /// The product call, counted from the start, its kind and its step.
    pub call: u64,
    pub kind: String,
    pub step: u64,
    /// Seconds after the recording began.
    pub seconds: f64,
    /// How many calls it differs in so far.
    pub calls: u64,
}

/// How far a replay is.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub seconds: f64,
    pub of_seconds: f64,
    pub calls: u64,
    /// Calls that published something else than the recorded ones.
    pub differing_calls: u64,
    pub finished: bool,
    /// The doors answer live: a worker did not do what the recorded one did.
    pub live: bool,
    /// Every part that differs, the earliest first.
    pub differences: Vec<Difference>,
}

pub(crate) struct Replay {
    lines: VecDeque<Line>,
    /// The calls recorded for what the host asked last.
    calls: VecDeque<Call>,
    /// The recorded call that runs.
    expected: Option<Call>,
    at: u64,
    of: u64,
    pub(crate) live: bool,
    differing: u64,
    differences: BTreeMap<String, Difference>,
}

const CALLS: &str = "calls";

impl Replay {
    pub(crate) fn new(lines: Vec<Line>) -> Self {
        let of = lines.iter().rev().find_map(|line| match line {
            Line::Asked { at, .. } => Some(*at),
            Line::Call(_) => None,
        });
        Self {
            lines: lines.into(),
            calls: VecDeque::new(),
            expected: None,
            at: 0,
            of: of.unwrap_or_default(),
            live: false,
            differing: 0,
            differences: BTreeMap::new(),
        }
    }

    pub(crate) fn next(&mut self, until: u64) -> Option<(u64, Value)> {
        match self.lines.front()? {
            Line::Asked { at, .. } if *at > until => return None,
            _ => {}
        }
        let Some(Line::Asked { at, what }) = self.lines.pop_front() else {
            return None;
        };
        self.at = at;
        self.calls.clear();
        while let Some(Line::Call(_)) = self.lines.front() {
            if let Some(Line::Call(call)) = self.lines.pop_front() {
                self.calls.push_back(call);
            }
        }
        Some((at, what))
    }

    pub(crate) fn begin(&mut self, _kind: &str, _step: u64) {
        self.expected = self.calls.pop_front();
    }

    pub(crate) fn answer(&mut self, door: &str, ask: u32) -> Option<Value> {
        let doors = &mut self.expected.as_mut()?.doors;
        let at = (doors.iter()).position(|Answer(name, of, _)| name == door && *of == ask)?;
        Some(doors.remove(at).2)
    }

    pub(crate) fn reports(&mut self, door: &str) -> Vec<Value> {
        let Some(expected) = &mut self.expected else {
            return Vec::new();
        };
        let (reports, others) = std::mem::take(&mut expected.doors)
            .into_iter()
            .partition(|Answer(name, ..)| name == door);
        expected.doors = others;
        let reports: Vec<Answer> = reports;
        reports
            .into_iter()
            .map(|Answer(.., report)| report)
            .collect()
    }

    pub(crate) fn compare(&mut self, call: &Call, number: u64) {
        let Some(expected) = self.expected.take() else {
            self.differs(CALLS, call, number);
            self.differing += 1;
            return;
        };
        let mut same = expected.kind == call.kind && expected.step == call.step;
        if !same {
            self.differs(CALLS, call, number);
        }
        // Something the recorded call took in that this one never asked for.
        if !self.live {
            for Answer(door, ..) in &expected.doors {
                same = false;
                self.live = true;
                self.differs(&format!("door {door}"), call, number);
            }
        }
        let parts = expected.out.keys().chain(call.out.keys());
        let mut parts: Vec<&String> = parts.collect();
        parts.sort_unstable();
        parts.dedup();
        for part in parts {
            if expected.out.get(part) != call.out.get(part) {
                same = false;
                self.differs(part, call, number);
            }
        }
        self.differing += u64::from(!same);
    }

    /// The host has its answer: a recorded call that did not come differs.
    pub(crate) fn done(&mut self, number: u64) {
        while let Some(missing) = self.calls.pop_front() {
            self.differs(CALLS, &missing, number);
            self.differing += 1;
        }
    }

    pub(crate) fn differs_at_door(&mut self, door: &str, number: u64) {
        self.live = true;
        let call = self.expected.take().unwrap_or_default();
        self.differs(&format!("door {door}"), &call, number);
        self.expected = Some(call);
    }

    fn differs(&mut self, part: &str, call: &Call, number: u64) {
        if let Some(known) = self.differences.get_mut(part) {
            known.calls += 1;
            return;
        }
        let difference = Difference {
            part: part.to_owned(),
            call: number,
            kind: call.kind.clone(),
            step: call.step,
            seconds: self.at as f64 / 1e9,
            calls: 1,
        };
        self.differences.insert(part.to_owned(), difference);
    }

    pub(crate) fn progress(&self, calls: u64) -> Progress {
        let mut differences: Vec<Difference> = self.differences.values().cloned().collect();
        differences.sort_by_key(|difference| difference.call);
        Progress {
            seconds: self.at as f64 / 1e9,
            of_seconds: self.of as f64 / 1e9,
            calls,
            differing_calls: self.differing,
            finished: self.lines.is_empty(),
            live: self.live,
            differences,
        }
    }
}
