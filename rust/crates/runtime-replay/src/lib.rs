//! The tape of one play session (docs/replay.md): what the host asked of the
//! product and when, what each product call took in besides, and a digest of
//! what each call published. Recording writes it; a replay is held to it.
//!
//! The Engine takes in what it does not decide itself at named *doors*: a
//! worker's finished work, a report of the renderer, a clock. A door asks
//! here. Without a tape it gets the live answer; while recording, the live
//! answer is written down; in a replay it gets the recorded answer, and waits
//! for the worker where the recorded run already had its work.
//!
//! The tape is held by the thread that runs the product, for as long as the
//! host's request takes ([`hold`]), so doors need no handle to it.

#![forbid(unsafe_code)]

mod digest;
mod file;
mod replay;

use std::{
    cell::RefCell,
    collections::BTreeMap,
    path::Path,
    sync::mpsc::Receiver,
    time::{Duration, Instant},
};

use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::Value;

pub use replay::{Difference, Progress};

/// How long a replay waits for a worker whose answer the recording had: past
/// it, the run is another one, and its doors answer live. Long enough for a
/// machine far busier than the recording's.
pub const PATIENCE: Duration = Duration::from_secs(120);

/// A line of the tape.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Line {
    /// The host asked something, `at` nanoseconds after the recording began.
    /// The calls it led to follow.
    Asked {
        at: u64,
        what: Value,
    },
    /// What the call that runs took in. Written down at once: of a call that
    /// never ends, a crash, it is all there is.
    Door(Answer),
    Call(Call),
}

/// One product call, written down when it ends.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Call {
    kind: String,
    step: u64,
    /// A digest of what it published, by part, if the recording took one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    out: Option<BTreeMap<String, u32>>,
}

/// What a door answered to the call's `ask`-th question of it. A door that
/// said "nothing yet", or a value that is as it was, is not written down.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Answer(String, u32, Value);

/// A session being recorded or replayed.
pub struct Tape(Box<Session>);

struct Session {
    side: Side,
    /// The product call that runs, and how often each door was asked in it.
    call: Option<Call>,
    asks: BTreeMap<&'static str, u32>,
    /// What each value door last said, as written.
    values: BTreeMap<&'static str, Value>,
    /// Set aside: the product is asked something that is not on the tape.
    aside: bool,
    calls: u64,
    /// Of how many calls a recording takes the digest of one.
    compared: u64,
}

enum Side {
    Recording(file::Writer),
    Replay(replay::Replay),
}

thread_local! {
    static HELD: RefCell<Option<Tape>> = const { RefCell::new(None) };
}

/// Holds `tape` on this thread until dropped, then gives it back.
pub struct Holding<'a> {
    slot: &'a mut Option<Tape>,
}

/// Doors asked on this thread answer by `tape`.
pub fn hold(slot: &mut Option<Tape>) -> Holding<'_> {
    set_aside(slot, false)
}

/// As [`hold`], for something asked of the product that is not on the tape: a
/// replay's doors say nothing has arrived, and nothing is written or compared.
pub fn hold_aside(slot: &mut Option<Tape>) -> Holding<'_> {
    set_aside(slot, true)
}

fn set_aside(slot: &mut Option<Tape>, aside: bool) -> Holding<'_> {
    if let Some(tape) = slot {
        tape.0.aside = aside;
    }
    HELD.set(slot.take());
    Holding { slot }
}

impl Drop for Holding<'_> {
    fn drop(&mut self) {
        *self.slot = HELD.take();
    }
}

fn with<T>(run: impl FnOnce(&mut Session) -> T) -> Option<T> {
    HELD.with_borrow_mut(|held| held.as_mut().map(|tape| run(&mut tape.0)))
}

/// Whether a session is recorded or replayed on this thread.
pub fn is_held() -> bool {
    HELD.with_borrow(Option::is_some)
}

/// Whether the call that runs has a digest, so what only feeds one need not be
/// made otherwise.
pub fn digests() -> bool {
    with(|session| {
        let call = session.call.as_ref().filter(|_| !session.aside);
        call.is_some_and(|call| call.out.is_some())
    })
    .unwrap_or(false)
}

/// Whether this is a replay, which reaches nothing outside the game: no
/// network, no dialog, no tool. What those answered is on the tape.
pub fn replays() -> bool {
    with(|session| matches!(session.side, Side::Replay(_))).unwrap_or(false)
}

/// Whether doors answer from the tape: a replay that still follows it.
pub fn answers() -> bool {
    with(|session| matches!(&session.side, Side::Replay(replay) if !replay.live)).unwrap_or(false)
}

/// A worker did not give in [`PATIENCE`] what `door` said it had given.
pub fn gave_up(door: &'static str) {
    with(|session| session.differs(door));
}

/// What a door has to do.
enum Say {
    /// Ask the live world; write the answer down if the flag is set.
    Live(bool),
    Nothing,
    Recorded(Value),
}

impl Session {
    fn ask(&mut self, door: &'static str) -> Say {
        if self.aside {
            return match self.side {
                Side::Recording(_) => Say::Live(false),
                Side::Replay(_) => Say::Nothing,
            };
        }
        if self.call.is_none() {
            return Say::Live(false);
        }
        let ask = self.asks.entry(door).or_default();
        *ask += 1;
        let ask = *ask;
        match &mut self.side {
            Side::Recording(_) => Say::Live(true),
            Side::Replay(replay) if replay.live => Say::Live(false),
            Side::Replay(replay) => replay.answer(door, ask).map_or(Say::Nothing, Say::Recorded),
        }
    }

    /// Whether a live report counts, and if so whether it is written down.
    fn hears(&self) -> Option<bool> {
        match &self.side {
            Side::Recording(_) => Some(self.call.is_some() && !self.aside),
            Side::Replay(replay) => replay.live.then_some(false),
        }
    }

    fn answered(&mut self, door: &'static str, answer: Value) {
        let ask = self.asks.get(door).copied().unwrap_or_default();
        if let (Some(_), Side::Recording(writer)) = (&self.call, &mut self.side) {
            writer.write(&Line::Door(Answer(door.to_owned(), ask, answer)));
        }
    }
}

fn ask(door: &'static str) -> Say {
    with(|session| session.ask(door)).unwrap_or(Say::Live(false))
}

fn answered(door: &'static str, answer: Value) {
    with(|session| session.answered(door, answer));
}

/// Whether the work a caller would take in now has `finished`. True in a
/// replay may come before it has: the caller then waits for it, as joining
/// its thread does.
pub fn ready(door: &'static str, finished: impl FnOnce() -> bool) -> bool {
    match ask(door) {
        Say::Live(write) => {
            let finished = finished();
            if finished && write {
                answered(door, Value::Bool(true));
            }
            finished
        }
        Say::Nothing => false,
        Say::Recorded(_) => true,
    }
}

/// The numbered piece of work a caller takes in now: `finished`, the oldest
/// that has, or 0; or how many pieces it does. In a replay the recorded
/// number, which may still run.
pub fn take_in(door: &'static str, finished: u64) -> u64 {
    match ask(door) {
        Say::Live(write) => {
            if write && finished != 0 {
                answered(door, Value::from(finished));
            }
            finished
        }
        Say::Nothing => 0,
        Say::Recorded(work) => work.as_u64().unwrap_or_default(),
    }
}

/// What has arrived from workers, in the order it did; `key` names each
/// thing the same way in every run. `early` keeps what a replay's workers
/// finished sooner than the recorded run's.
pub fn arrivals<T>(
    door: &'static str,
    receiver: &Receiver<T>,
    early: &mut Vec<T>,
    key: impl Fn(&T) -> u64,
) -> Vec<T> {
    let live = |early: &mut Vec<T>| -> Vec<T> {
        let mut arrived = std::mem::take(early);
        arrived.extend(receiver.try_iter());
        arrived
    };
    let keys = match ask(door) {
        Say::Live(write) => {
            let arrived = live(early);
            if write && !arrived.is_empty() {
                answered(
                    door,
                    arrived.iter().map(|item| Value::from(key(item))).collect(),
                );
            }
            return arrived;
        }
        Say::Nothing => return Vec::new(),
        Say::Recorded(keys) => keys,
    };
    let keys: Vec<u64> = serde_json::from_value(keys).unwrap_or_default();
    let mut arrived = Vec::with_capacity(keys.len());
    let until = Instant::now() + PATIENCE;
    for wanted in keys {
        if let Some(at) = early.iter().position(|item| key(item) == wanted) {
            arrived.push(early.remove(at));
            continue;
        }
        loop {
            let left = until.saturating_duration_since(Instant::now());
            match receiver.recv_timeout(left) {
                Ok(item) if key(&item) == wanted => {
                    arrived.push(item);
                    break;
                }
                Ok(item) => early.push(item),
                Err(_) => {
                    with(|session| session.differs(door));
                    arrived.extend(live(early));
                    return arrived;
                }
            }
        }
    }
    arrived
}

/// A value that is not this process's to decide: a report of the renderer or
/// the sound device, a clock's reading. Written down when it changes; a
/// replay gets the recorded one.
pub fn value<T: Serialize + DeserializeOwned>(door: &'static str, live: T) -> T {
    let recorded = with(|session| {
        if session.aside {
            return None;
        }
        match session.ask(door) {
            Say::Live(true) => {
                let written = serde_json::to_value(&live).unwrap_or_default();
                if session.values.get(door) != Some(&written) {
                    session.values.insert(door, written.clone());
                    session.answered(door, written);
                }
                return None;
            }
            Say::Live(false) => return None,
            Say::Nothing => {}
            Say::Recorded(value) => {
                session.values.insert(door, value);
            }
        }
        session.values.get(door).cloned()
    });
    match recorded.flatten() {
        Some(value) => serde_json::from_value(value).unwrap_or(live),
        None => live,
    }
}

/// Whether to take in what the renderer or the sound device reports now,
/// which is then written down. A replay does not: it takes in what was
/// reported then ([`reported`]).
pub fn report(door: &'static str, live: &impl Serialize) -> bool {
    with(|session| {
        let live_now = session.hears();
        if let Some(true) = live_now {
            session.ask(door);
            session.answered(door, serde_json::to_value(live).unwrap_or_default());
        }
        live_now.is_some()
    })
    .unwrap_or(true)
}

/// As [`report`], for a report of how something stands: written down when it
/// changed.
pub fn report_state(door: &'static str, live: &impl Serialize) -> bool {
    with(|session| {
        let live_now = session.hears();
        if let Some(true) = live_now {
            let written = serde_json::to_value(live).unwrap_or_default();
            if session.values.get(door) != Some(&written) {
                session.ask(door);
                session.values.insert(door, written.clone());
                session.answered(door, written);
            }
        }
        live_now.is_some()
    })
    .unwrap_or(true)
}

/// What was reported at `door` in the recorded call, in order. Nothing
/// outside a replay.
pub fn reported<T: DeserializeOwned>(door: &'static str) -> Vec<T> {
    let recorded = with(|session| match &mut session.side {
        Side::Replay(replay) if session.call.is_some() && !session.aside && !replay.live => {
            replay.reports(door)
        }
        _ => Vec::new(),
    });
    (recorded.unwrap_or_default().into_iter())
        .filter_map(|report| serde_json::from_value(report).ok())
        .collect()
}

/// A product call begins: a name for it, and the simulation step it starts at.
pub fn begin_call(kind: &str, step: u64) {
    with(|session| {
        if session.aside {
            return;
        }
        session.asks.clear();
        let digests = match &mut session.side {
            Side::Recording(writer) => {
                writer.asked_now();
                kind != "update" || session.calls % session.compared == 0
            }
            Side::Replay(replay) => replay.begin(),
        };
        session.call = Some(Call {
            kind: kind.to_owned(),
            step,
            out: digests.then(BTreeMap::new),
        });
    });
}

/// Adds something the call published to the digest of `part`.
pub fn publish(part: &str, value: &impl Serialize) {
    if !digests() {
        return;
    }
    with(|session| session.publish(part, digest::digest(value).1));
}

/// As [`publish`], with the name of an enum's variant as the part.
pub fn publish_variant(value: &impl Serialize) {
    if !digests() {
        return;
    }
    with(|session| {
        let (variant, digest) = digest::digest(value);
        session.publish(variant.unwrap_or("other"), digest);
    });
}

/// As [`publish`], each field of a JSON object a part of its own, so a field
/// that shows a measured time does not hide the others.
pub fn publish_fields(part: &str, value: &Value) {
    match value {
        Value::Object(fields) => {
            for (name, field) in fields {
                publish(&format!("{part}.{name}"), field);
            }
        }
        value => publish(part, value),
    }
}

impl Session {
    fn publish(&mut self, part: &str, digest: u32) {
        let Some(out) = self.call.as_mut().and_then(|call| call.out.as_mut()) else {
            return;
        };
        match out.get_mut(part) {
            Some(held) => *held = digest::follow(*held, digest),
            None => {
                out.insert(part.to_owned(), digest);
            }
        }
    }

    fn differs(&mut self, door: &str) {
        if let Side::Replay(replay) = &mut self.side {
            let none = Call::default();
            replay.differs_at_door(door, self.call.as_ref().unwrap_or(&none), self.calls);
        }
    }
}

/// The product call is over: written down, or compared with the recorded one.
pub fn end_call() {
    with(|session| {
        let Some(call) = session.call.take().filter(|_| !session.aside) else {
            return;
        };
        match &mut session.side {
            Side::Recording(writer) => writer.write(&Line::Call(call)),
            Side::Replay(replay) => replay.compare(&call, session.calls),
        }
        session.calls += 1;
    });
}

impl Tape {
    fn new(side: Side) -> Self {
        Self(Box::new(Session {
            side,
            call: None,
            asks: BTreeMap::new(),
            values: BTreeMap::new(),
            aside: false,
            calls: 0,
            compared: 1,
        }))
    }

    /// Records into a new file.
    pub fn record(path: &Path) -> std::io::Result<Self> {
        Ok(Self::new(Side::Recording(file::Writer::create(path)?)))
    }

    /// Takes the digest of one update in so many, which is cheaper: a replay
    /// then compares only those.
    pub fn compare_one_in(&mut self, updates: u64) {
        self.0.compared = updates;
    }

    /// Replays a recorded file.
    pub fn replay(path: &Path) -> std::io::Result<Self> {
        let lines = file::read(path)?;
        Ok(Self::new(Side::Replay(replay::Replay::new(lines))))
    }

    pub fn is_replay(&self) -> bool {
        matches!(self.0.side, Side::Replay(_))
    }

    /// Writes down what the host asks. What makes no product call and is not
    /// `lasting` is forgotten again ([`Tape::done`]).
    pub fn asked(&mut self, at: Duration, what: &impl Serialize, lasting: bool) {
        if let Side::Recording(writer) = &mut self.0.side {
            let what = serde_json::to_value(what).unwrap_or_default();
            let at = at.as_nanos() as u64;
            writer.ask(Line::Asked { at, what }, lasting);
        }
    }

    /// The host has its answer.
    pub fn done(&mut self) {
        match &mut self.0.side {
            Side::Recording(writer) => writer.forget(),
            Side::Replay(replay) => replay.done(self.0.calls),
        }
    }

    /// The next thing the host asked, if it did by `until`, with its time.
    pub fn next<T: DeserializeOwned>(&mut self, until: Duration) -> Option<(Duration, T)> {
        let Side::Replay(replay) = &mut self.0.side else {
            return None;
        };
        let (at, what) = replay.next(until.as_nanos() as u64)?;
        Some((Duration::from_nanos(at), serde_json::from_value(what).ok()?))
    }

    /// How far a replay is, and where it differs.
    pub fn progress(&self) -> Option<Progress> {
        match &self.0.side {
            Side::Recording(_) => None,
            Side::Replay(replay) => Some(replay.progress(self.0.calls)),
        }
    }
}

#[cfg(test)]
mod tests;
