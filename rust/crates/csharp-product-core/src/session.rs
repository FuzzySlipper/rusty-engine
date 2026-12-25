//! A play session as its host sees it, recorded or replayed (docs/replay.md).
//!
//! Recording writes down what the host asks before it is asked. A replay asks
//! the same at the recorded times, whoever is looking on: their input and
//! control do not reach the product.

use std::{
    collections::BTreeSet,
    time::{Duration, Instant},
};

use product_host_contracts::{ProductHostDebugCatalog, ProductHostInputResult};
use runtime_replay::{hold, hold_aside, Progress, Tape};
use serde::{Deserialize, Serialize};

use super::*;

/// The longest one host observation goes on asking what is due, so the pages
/// and commands of the people watching get their turn.
const TURN: Duration = Duration::from_millis(50);
/// Commands that steer a replay.
const REPLAY_COMMAND: &str = "engine.replay";
/// Commands about time, which change the runtime without a product call.
const TIME_COMMAND: &str = "engine.time";

/// Something the host asked of the runtime.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Asked {
    Create,
    Lifecycle(ProductHostLifecycleOperation),
    Control(ProductHostControlOperation),
    Claim { label: String, lease: Duration },
    Input(Vec<RuntimeInputEvent>),
    WindowRoute { routed: bool, controller: bool },
    WindowInput(Vec<RuntimeInputFact>),
    InputOverflow,
    Debug(String),
    Advance(u64),
    Present(u64),
}

/// How fast a replay goes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ReplayRate {
    /// Times the recorded speed; 0 holds it.
    Times(f64),
    /// As fast as the product runs.
    Fastest,
}

impl ReplayRate {
    /// `max`, or a number that is not negative.
    pub fn parse(text: &str) -> Option<Self> {
        if text == "max" {
            return Some(Self::Fastest);
        }
        let times: f64 = text.parse().ok()?;
        (times.is_finite() && times >= 0.0).then_some(Self::Times(times))
    }
}

impl std::fmt::Display for ReplayRate {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Times(times) => times.fmt(formatter),
            Self::Fastest => formatter.write_str("max"),
        }
    }
}

struct Playing {
    rate: ReplayRate,
    /// Where in the recording the replay is, and when that was so.
    position: Duration,
    observed: Option<Instant>,
    /// Runs as fast as it can to here, then holds.
    until: Option<Duration>,
    /// What has been said about it: a first difference, and its end.
    told: BTreeSet<String>,
    told_end: bool,
}

/// A runtime whose session is recorded, replayed, or neither.
pub struct SessionRuntime<O: RuntimeOutputs = ()> {
    runtime: CsharpProductRuntime<O>,
    tape: Option<Tape>,
    began: Instant,
    playing: Option<Playing>,
}

impl<O: RuntimeOutputs> SessionRuntime<O> {
    /// Loads a product with what its creation takes in on the tape.
    pub fn load<E>(
        mut tape: Option<Tape>,
        rate: ReplayRate,
        load: impl FnOnce() -> Result<CsharpProductRuntime<O>, E>,
    ) -> Result<Self, E> {
        let mut playing = None;
        if let Some(tape) = &mut tape {
            if tape.is_replay() {
                let _ = tape.next::<Asked>(Duration::ZERO);
                playing = Some(Playing {
                    rate,
                    position: Duration::ZERO,
                    observed: None,
                    until: None,
                    told: BTreeSet::new(),
                    told_end: false,
                });
            } else {
                tape.asked(Duration::ZERO, &Asked::Create, true);
            }
        }
        let held = hold(&mut tape);
        let runtime = load();
        drop(held);
        if let Some(tape) = &mut tape {
            tape.done();
        }
        Ok(Self {
            runtime: runtime?,
            tape,
            began: Instant::now(),
            playing,
        })
    }

    pub fn runtime(&self) -> &CsharpProductRuntime<O> {
        &self.runtime
    }

    pub fn runtime_mut(&mut self) -> &mut CsharpProductRuntime<O> {
        &mut self.runtime
    }

    /// Asks the product, on the tape.
    fn ask<T>(
        &mut self,
        asked: impl FnOnce() -> Asked,
        lasting: bool,
        run: impl FnOnce(&mut CsharpProductRuntime<O>) -> T,
    ) -> T {
        if let Some(tape) = &mut self.tape {
            tape.asked(self.began.elapsed(), &asked(), lasting);
        }
        let held = hold(&mut self.tape);
        let answer = run(&mut self.runtime);
        drop(held);
        if let Some(tape) = &mut self.tape {
            tape.done();
        }
        answer
    }

    /// Asks the product something that is not on the tape.
    fn aside<T>(&mut self, run: impl FnOnce(&mut CsharpProductRuntime<O>) -> T) -> T {
        let _held = hold_aside(&mut self.tape);
        run(&mut self.runtime)
    }

    /// Asks again the next thing that was asked by `until`. What the host
    /// would have sent on, or nothing when nothing is due.
    fn ask_next(&mut self, until: Duration) -> Option<Vec<RuntimePublication>> {
        let (at, asked) = self.tape.as_mut()?.next::<Asked>(until)?;
        if let Some(playing) = &mut self.playing {
            playing.position = playing.position.max(at);
        }
        let held = hold(&mut self.tape);
        let runtime = &mut self.runtime;
        let binding = runtime.binding();
        // What was refused in the recorded session is refused again.
        let outputs = match asked {
            Asked::Create => None,
            Asked::Lifecycle(operation) => {
                published(runtime.lifecycle_with_binding(operation, Some(binding)))
            }
            Asked::Control(operation) => published(runtime.control(operation, binding)),
            Asked::Claim { label, lease } => {
                published(runtime.claim_control(binding, label, lease))
            }
            Asked::Input(events) => published(runtime.input(ProductHostInputBatch::new(events))),
            Asked::WindowRoute { routed, controller } => {
                published(runtime.route_window_input(routed, controller))
            }
            Asked::WindowInput(facts) => published(runtime.window_input(facts)),
            Asked::InputOverflow => published(runtime.recover_input_overflow()),
            Asked::Debug(command) => published(runtime.execute_debug(&command)),
            Asked::Advance(observed) => {
                published(runtime.advance_realtime(CanonicalU64::new(observed)))
            }
            Asked::Present(observed) => runtime
                .present_realtime(CanonicalU64::new(observed))
                .transpose()
                .and_then(published),
        };
        drop(held);
        self.tape.as_mut()?.done();
        Some(outputs.unwrap_or_default())
    }

    /// Asks everything that is due by now.
    fn play(&mut self) -> Vec<RuntimePublication> {
        let mut outputs = Vec::new();
        let now = Instant::now();
        let Some(playing) = &mut self.playing else {
            return outputs;
        };
        let passed = playing
            .observed
            .replace(now)
            .map_or(Duration::ZERO, |observed| now - observed);
        let until = match (playing.until, playing.rate) {
            (Some(until), _) => until,
            (None, ReplayRate::Fastest) => Duration::MAX,
            (None, ReplayRate::Times(times)) => {
                playing.position += passed.mul_f64(times);
                playing.position
            }
        };
        let turn_over = loop {
            match self.ask_next(until) {
                Some(more) => outputs.extend(more),
                None => break false,
            }
            if now.elapsed() > TURN {
                break true;
            }
        };
        if let Some(playing) = &mut self.playing {
            if !turn_over && playing.until.take().is_some() {
                playing.position = until;
                playing.rate = ReplayRate::Times(0.0);
            }
        }
        self.tell();
        outputs
    }

    /// Says on the process stream, and to the diagnostics, where a replay
    /// first differs, and how it ended.
    fn tell(&mut self) {
        let Some(progress) = self.progress() else {
            return;
        };
        let Some(playing) = &mut self.playing else {
            return;
        };
        for difference in &progress.differences {
            if !playing.told.insert(difference.part.clone()) {
                continue;
            }
            let message = format!(
                "the replay differs from the recording {:.2} s in, in {} at step {} (call {}): {}",
                difference.seconds,
                difference.kind,
                difference.step,
                difference.call,
                difference.part
            );
            println!("RUSTY_REPLAY {message}");
            let _ = self.runtime.diagnostics.publish(
                ProductHostLogEvent::new(
                    ProductHostLogSeverity::Warning,
                    ProductHostLogDisposition::Accepted,
                    "csharp-runtime",
                    "REPLAY_DIFFERS",
                    message,
                )
                .with_runtime(self.runtime.binding()),
            );
        }
        if progress.finished && !std::mem::replace(&mut playing.told_end, true) {
            println!("RUSTY_REPLAY ended={}", encoded(&progress));
        }
    }

    fn progress(&self) -> Option<Progress> {
        self.tape.as_ref()?.progress()
    }

    fn steer(&mut self, command: &str) -> ProductHostDebugResult {
        let words: Vec<&str> = command.split_whitespace().collect();
        let Some(playing) = &mut self.playing else {
            return ProductHostDebugResult::new(false, "no session is replayed here".to_owned());
        };
        match words.as_slice() {
            [REPLAY_COMMAND] => {}
            ["engine.replay.rate", rate] => match ReplayRate::parse(rate) {
                Some(rate) => (playing.rate, playing.until) = (rate, None),
                None => {
                    let message = "the rate is `max` or a number that is not negative; 0 holds";
                    return ProductHostDebugResult::new(false, message.to_owned());
                }
            },
            ["engine.replay.to", seconds] => match seconds.parse().map(Duration::try_from_secs_f64)
            {
                Ok(Ok(until)) => playing.until = Some(until),
                _ => {
                    let message = "expected how many seconds into the recording to go";
                    return ProductHostDebugResult::new(false, message.to_owned());
                }
            },
            _ => {
                let message =
                    "expected engine.replay, engine.replay.rate RATE or engine.replay.to SECONDS";
                return ProductHostDebugResult::new(false, message.to_owned());
            }
        }
        let progress = self.progress().map(|progress| encoded(&progress));
        ProductHostDebugResult::new(true, progress.unwrap_or_default())
    }

    fn refuse_in_replay(&self) -> Result<(), ProductHostRuntimeError> {
        if self.playing.is_none() {
            return Ok(());
        }
        Err(ProductHostRuntimeError::new_not_applied(
            "REPLAY_INPUT",
            "a recorded session is playing; its own input drives it",
        ))
    }

    /// The answer to input that arrives while a session replays: none of it
    /// was taken.
    fn unused_input(
        &self,
    ) -> Result<ProductHostRuntimeReceipt<ProductHostInputResult>, ProductHostRuntimeError> {
        let runtime = &self.runtime;
        let next = runtime.next_input_sequence();
        let result =
            ProductHostInputResult::with_progress(0, 0, 0, None, None, next, runtime.readout());
        Ok(ProductHostRuntimeReceipt::new(result, Vec::new()))
    }
}

fn encoded(progress: &Progress) -> String {
    serde_json::to_string(progress).unwrap_or_default()
}

fn published<T>(
    receipt: Result<ProductHostRuntimeReceipt<T>, ProductHostRuntimeError>,
) -> Option<Vec<RuntimePublication>> {
    receipt.ok().map(|receipt| receipt.into_parts().1)
}

type Receipt<T> = Result<ProductHostRuntimeReceipt<T>, ProductHostRuntimeError>;

impl<O: RuntimeOutputs> ProductHostRuntime for SessionRuntime<O> {
    fn reload_content(&mut self) -> Result<(), ProductHostRuntimeError> {
        self.runtime.reload_content()
    }

    fn reload_content_files(&mut self, paths: &[String]) -> Result<(), ProductHostRuntimeError> {
        self.runtime.reload_content_files(paths)
    }

    fn take_update_attribution(&mut self) -> Option<ProductHostUpdateAttribution> {
        self.runtime.take_update_attribution()
    }

    fn serve_outputs(&mut self) {
        self.runtime.serve_outputs();
    }

    fn realtime_schedule_state(&self) -> ProductHostRuntimeScheduleState {
        match (&self.playing, self.runtime.lifecycle.state()) {
            (Some(_), RuntimeState::Created | RuntimeState::Shutdown) | (None, _) => {
                self.runtime.realtime_schedule_state()
            }
            // The recorded session decides what time passes.
            (Some(_), _) => ProductHostRuntimeScheduleState::Running,
        }
    }

    fn realtime_schedule_interval(&self) -> Duration {
        self.runtime.realtime_schedule_interval()
    }

    fn presentation_interval(&self) -> Option<Duration> {
        match self.playing {
            Some(_) => None,
            None => self.runtime.presentation_interval(),
        }
    }

    fn present_realtime(
        &mut self,
        observed: CanonicalU64,
    ) -> Result<
        Option<ProductHostRuntimeReceipt<ProductHostOperationResult>>,
        ProductHostRuntimeError,
    > {
        if self.playing.is_some() {
            return Ok(None);
        }
        let asked = || Asked::Present(observed.get());
        self.ask(asked, false, |runtime| runtime.present_realtime(observed))
    }

    fn advance_realtime(&mut self, observed: CanonicalU64) -> Receipt<ProductHostOperationResult> {
        if self.playing.is_none() {
            let asked = || Asked::Advance(observed.get());
            return self.ask(asked, true, |runtime| runtime.advance_realtime(observed));
        }
        let outputs = self.play();
        self.runtime
            .receipt(ProductHostOperationKind::AdvanceRealtime, outputs)
    }

    fn connect(&mut self) -> Receipt<ProductHostOperationResult> {
        if self.runtime.lifecycle.state() != RuntimeState::Created {
            return self.aside(CsharpProductRuntime::connect);
        }
        if self.playing.is_some() {
            while self.runtime.lifecycle.state() == RuntimeState::Created
                && self.ask_next(Duration::MAX).is_some()
            {}
            return self.aside(CsharpProductRuntime::connect);
        }
        let asked = || Asked::Lifecycle(ProductHostLifecycleOperation::Start);
        self.ask(asked, true, CsharpProductRuntime::connect)
    }

    fn lifecycle(
        &mut self,
        operation: ProductHostLifecycleOperation,
    ) -> Receipt<ProductHostOperationResult> {
        let binding = self.runtime.binding();
        self.lifecycle_with_binding(operation, Some(binding))
    }

    fn lifecycle_with_binding(
        &mut self,
        operation: ProductHostLifecycleOperation,
        binding: Option<ProductHostRuntimeBinding>,
    ) -> Receipt<ProductHostOperationResult> {
        if operation == ProductHostLifecycleOperation::Shutdown && self.playing.is_some() {
            return self.aside(|runtime| runtime.lifecycle_with_binding(operation, binding));
        }
        self.refuse_in_replay()?;
        // One that names a binding that is no longer current changes nothing.
        let lasting = binding.is_none_or(|binding| binding == self.runtime.binding());
        let asked = || Asked::Lifecycle(operation);
        self.ask(asked, lasting, |runtime| {
            runtime.lifecycle_with_binding(operation, binding)
        })
    }

    fn control(
        &mut self,
        operation: ProductHostControlOperation,
        binding: ProductHostRuntimeBinding,
    ) -> Receipt<ProductHostOperationResult> {
        self.refuse_in_replay()?;
        let lasting = binding == self.runtime.binding();
        let asked = || Asked::Control(operation);
        self.ask(asked, lasting, |runtime| {
            runtime.control(operation, binding)
        })
    }

    fn claim_control(
        &mut self,
        binding: ProductHostRuntimeBinding,
        label: String,
        lease: Duration,
    ) -> Receipt<ProductHostOperationResult> {
        self.refuse_in_replay()?;
        let lasting = binding == self.runtime.binding();
        let claimed = Asked::Claim {
            label: label.clone(),
            lease,
        };
        self.ask(
            || claimed,
            lasting,
            |runtime| runtime.claim_control(binding, label, lease),
        )
    }

    fn input(&mut self, batch: ProductHostInputBatch) -> Receipt<ProductHostInputResult> {
        if self.playing.is_some() {
            return self.unused_input();
        }
        let events = self.tape.is_some().then(|| batch.events().to_vec());
        let asked = || Asked::Input(events.unwrap_or_default());
        self.ask(asked, true, |runtime| runtime.input(batch))
    }

    fn route_window_input(
        &mut self,
        routed: bool,
        controller: bool,
    ) -> Receipt<ProductHostOperationResult> {
        self.refuse_in_replay()?;
        let asked = || Asked::WindowRoute { routed, controller };
        self.ask(asked, true, |runtime| {
            runtime.route_window_input(routed, controller)
        })
    }

    fn window_input(&mut self, facts: Vec<RuntimeInputFact>) -> Receipt<ProductHostInputResult> {
        if self.playing.is_some() {
            return self.unused_input();
        }
        let written = self.tape.is_some().then(|| facts.clone());
        let asked = || Asked::WindowInput(written.unwrap_or_default());
        self.ask(asked, true, |runtime| runtime.window_input(facts))
    }

    fn recover_input_overflow(&mut self) -> Receipt<ProductHostOperationResult> {
        self.refuse_in_replay()?;
        self.ask(
            || Asked::InputOverflow,
            true,
            CsharpProductRuntime::recover_input_overflow,
        )
    }

    fn execute_debug(&mut self, command: &str) -> Receipt<ProductHostDebugResult> {
        let name = command.split_whitespace().next().unwrap_or_default();
        if name.starts_with(REPLAY_COMMAND) {
            return Ok(ProductHostRuntimeReceipt::new(
                self.steer(command),
                Vec::new(),
            ));
        }
        if self.playing.is_some() {
            if name.starts_with(TIME_COMMAND) {
                let message =
                    "a recorded session is playing; engine.replay.rate and engine.replay.to steer it";
                let result = ProductHostDebugResult::new(false, message.to_owned());
                return Ok(ProductHostRuntimeReceipt::new(result, Vec::new()));
            }
            return self.aside(|runtime| runtime.execute_debug(command));
        }
        let lasting = name.starts_with(TIME_COMMAND);
        let asked = || Asked::Debug(command.to_owned());
        self.ask(asked, lasting, |runtime| runtime.execute_debug(command))
    }

    fn describe_debug(&mut self) -> Receipt<ProductHostDebugCatalog> {
        self.aside(ProductHostRuntime::describe_debug)
    }
}
