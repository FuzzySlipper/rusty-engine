//! What a host does with one product runtime, the same on every host.
//!
//! [`observe_and_publish`] is one observation of a host's clock: what is done
//! follows the runtime's schedule state, never the host.
//! [`input_page_outputs`] and [`operation_page_outputs`] are what an attached
//! page is shown of one call, in order. The desktop host's scheduler thread
//! and routes use both, and so does the browser's host, which a page's frames
//! drive. A host owns when it observes, its input mailbox and where the
//! outputs go.

use crate::{
    model::wire_outputs,
    session::{runtime_poisoned, ProductHostOperationOwner},
    CanonicalU64, ProductHostDebugResult, ProductHostInputResult, ProductHostOperationKind,
    ProductHostOperationResult, ProductHostQueuedInput, ProductHostRuntime,
    ProductHostRuntimeError, ProductHostRuntimeOutput, ProductHostRuntimeReadout,
    ProductHostRuntimeReceipt, ProductHostRuntimeScheduleState, ProductHostUpdateAttribution,
    RuntimePublication,
};

/// What one observation found the runtime doing, and did with it.
#[derive(Debug)]
pub enum ProductHostObservation {
    /// A running product took its queued input and realtime advanced.
    Advanced {
        /// Input the runtime refused, which the advance went on past.
        input_errors: Vec<ProductHostRuntimeError>,
        update: Result<Option<ProductHostUpdateAttribution>, ProductHostRuntimeError>,
    },
    /// A running product's next observation is not due yet.
    NotDue,
    /// A paused product took the input its UI queued, with no step.
    Delivered {
        input_errors: Vec<ProductHostRuntimeError>,
    },
    /// Nothing to do until a call changes it: the product is not started, is
    /// paused with no input waiting, or its playtest time is held (queued
    /// input then waits for the command that steps it).
    Waiting,
    /// The product faulted. It takes no input and no step until a call
    /// resumes or restarts it.
    Faulted,
    Shutdown,
}

/// One observation of the host's clock. `due` answers the clock's time, or
/// `None` while a running product's next observation is not due. Queued input
/// reaches the product before the advance, and each receipt publishes in the
/// order of the calls. An input the runtime refuses is an observation, and
/// the advance goes on. Everything runs inside one runtime owner scope, so no
/// lifecycle or control operation falls between the runtime's state and what
/// is done about it, or between a call and its publication. `begin` and
/// `finish` surround the calls when there are any.
///
/// The error is a poisoned runtime lock: nothing more can be observed.
pub fn observe_and_publish<R, T, F, I, P, B, E>(
    owner: &ProductHostOperationOwner<R>,
    due: T,
    drain: F,
    mut publish_input: I,
    mut publish: P,
    begin: B,
    finish: E,
) -> Result<ProductHostObservation, ProductHostRuntimeError>
where
    R: ProductHostRuntime,
    T: FnOnce() -> Option<CanonicalU64>,
    F: FnOnce() -> (Vec<ProductHostQueuedInput>, bool),
    I: FnMut(ProductHostRuntimeReceipt<ProductHostInputResult>),
    P: FnMut(ProductHostRuntimeReceipt<ProductHostOperationResult>),
    B: FnOnce(ProductHostOperationKind),
    E: FnOnce(),
{
    owner
        .session()
        .with_locked(|runtime| {
            runtime.serve_outputs();
            match runtime.realtime_schedule_state() {
                ProductHostRuntimeScheduleState::Running => {
                    let Some(observed_time_ns) = due() else {
                        return ProductHostObservation::NotDue;
                    };
                    begin(ProductHostOperationKind::AdvanceRealtime);
                    let input_errors =
                        deliver_queued_input(runtime, drain(), &mut publish_input, &mut publish);
                    let advanced = runtime.advance_realtime(observed_time_ns);
                    let attribution = runtime.take_update_attribution();
                    let update = advanced.map(|receipt| {
                        publish(receipt);
                        attribution
                    });
                    finish();
                    ProductHostObservation::Advanced {
                        input_errors,
                        update,
                    }
                }
                // A paused runtime admits no step, but the claims its UI makes
                // reach the product now rather than waiting for the resume.
                ProductHostRuntimeScheduleState::Paused => {
                    let queued = drain();
                    if queued.0.is_empty() && !queued.1 {
                        return ProductHostObservation::Waiting;
                    }
                    begin(ProductHostOperationKind::Input);
                    let input_errors =
                        deliver_queued_input(runtime, queued, &mut publish_input, &mut publish);
                    finish();
                    ProductHostObservation::Delivered { input_errors }
                }
                ProductHostRuntimeScheduleState::Created
                | ProductHostRuntimeScheduleState::Held => ProductHostObservation::Waiting,
                ProductHostRuntimeScheduleState::Faulted => ProductHostObservation::Faulted,
                ProductHostRuntimeScheduleState::Shutdown => ProductHostObservation::Shutdown,
            }
        })
        .map_err(|_| runtime_poisoned())
}

/// What an attached page is shown of one input call: its result, which
/// carries the input cursor and what became of the batch, then what the call
/// published.
pub fn input_page_outputs(
    result: ProductHostInputResult,
    published: Vec<RuntimePublication>,
) -> Vec<ProductHostRuntimeOutput> {
    let mut outputs = vec![ProductHostRuntimeOutput::runtime_input_result(result)];
    outputs.extend(wire_outputs(published));
    outputs
}

/// What an attached page is shown of one operation or debug command: what the
/// call published, then its readout when that changes what a page shows.
/// `shown` is the readout the pages were last sent, and follows.
pub fn operation_page_outputs(
    readout: Option<&ProductHostRuntimeReadout>,
    published: Vec<RuntimePublication>,
    shown: &mut Option<ProductHostRuntimeReadout>,
) -> Vec<ProductHostRuntimeOutput> {
    let mut outputs = wire_outputs(published);
    let changed = readout.filter(|readout| {
        shown
            .as_ref()
            .is_none_or(|shown| readout.changes_browser_view(shown))
    });
    if let Some(readout) = changed {
        *shown = Some(readout.clone());
        outputs.push(ProductHostRuntimeOutput::runtime_readout(readout.clone()));
    }
    outputs
}

/// What a debug command run after the queued input answers: the input
/// errors, which the command goes on past, and the command's own answer.
pub type ProductHostDebugAfterInput = (
    Vec<ProductHostRuntimeError>,
    Result<ProductHostRuntimeReceipt<ProductHostDebugResult>, ProductHostRuntimeError>,
);

/// Drains one host-mailbox snapshot through the runtime input owner, then
/// runs one debug command, in one runtime owner scope: the desktop host's
/// `debug/execute` route does this, and so does a host with no routes.
pub fn execute_debug_with_input_and_publish<R, F, I, P>(
    owner: &ProductHostOperationOwner<R>,
    drain: F,
    command: &str,
    mut publish_input: I,
    mut publish: P,
) -> Result<ProductHostDebugAfterInput, ProductHostRuntimeError>
where
    R: ProductHostRuntime,
    F: FnOnce() -> (Vec<ProductHostQueuedInput>, bool),
    I: FnMut(ProductHostRuntimeReceipt<ProductHostInputResult>),
    P: FnMut(ProductHostRuntimeReceipt<ProductHostOperationResult>),
{
    owner
        .session()
        .with_locked(|runtime| {
            execute_debug_after_input(runtime, drain(), command, &mut publish_input, &mut publish)
        })
        .map_err(|_| runtime_poisoned())
}

/// Input accepted before a debug command reaches the runtime first, inside
/// the caller's runtime owner scope: held playtest time advances only through
/// debug commands (`engine.time.advance`), so that input must reach the steps
/// the command runs.
pub fn execute_debug_after_input<R, I, P>(
    runtime: &mut R,
    queued: (Vec<ProductHostQueuedInput>, bool),
    command: &str,
    publish_input: &mut I,
    publish: &mut P,
) -> ProductHostDebugAfterInput
where
    R: ProductHostRuntime,
    I: FnMut(ProductHostRuntimeReceipt<ProductHostInputResult>),
    P: FnMut(ProductHostRuntimeReceipt<ProductHostOperationResult>),
{
    let errors = deliver_queued_input(runtime, queued, publish_input, publish);
    (errors, runtime.execute_debug(command))
}

/// Hands one host-mailbox snapshot to the runtime input owner in arrival
/// order, inside the caller's runtime owner scope. A realtime advance does this
/// first, and so does a debug command: held playtest time advances only through
/// debug commands, so input accepted before one must reach the steps it runs.
pub(crate) fn deliver_queued_input<R, I, P>(
    runtime: &mut R,
    (entries, overflowed): (Vec<ProductHostQueuedInput>, bool),
    publish_input: &mut I,
    publish: &mut P,
) -> Vec<ProductHostRuntimeError>
where
    R: ProductHostRuntime,
    I: FnMut(ProductHostRuntimeReceipt<ProductHostInputResult>),
    P: FnMut(ProductHostRuntimeReceipt<ProductHostOperationResult>),
{
    let mut input_errors = Vec::new();
    if overflowed {
        let result = runtime.recover_input_overflow();
        match result {
            Ok(receipt) => publish(receipt),
            Err(error) => input_errors.push(error),
        }
    }
    for entry in entries {
        let result = match entry {
            ProductHostQueuedInput::Page(batch) => runtime.input(batch),
            ProductHostQueuedInput::WindowFacts(facts) => runtime.window_input(facts),
            ProductHostQueuedInput::WindowRoute { routed, controller } => {
                match runtime.route_window_input(routed, controller) {
                    Ok(receipt) => publish(receipt),
                    Err(error) => input_errors.push(error),
                }
                continue;
            }
        };
        match result {
            Ok(receipt) => publish_input(receipt),
            Err(error) => input_errors.push(error),
        }
    }
    input_errors
}

#[cfg(test)]
mod tests {
    use std::{
        cell::RefCell,
        sync::{mpsc, Arc, Mutex},
        thread,
        time::Duration,
    };

    use super::*;
    use crate::{
        ProductHostInputBatch, ProductHostLifecycleOperation, ProductHostRuntimeBinding,
        ProductHostRuntimeState,
    };
    use runtime_input::RuntimeInputBinding;
    use runtime_lifecycle::{RuntimeControlRevision, RuntimeGeneration, RuntimeInstanceId};

    /// A runtime in one schedule state, whose every call publishes a binding.
    struct FixtureRuntime {
        schedule: ProductHostRuntimeScheduleState,
        /// Whether its advance fails, and its input with it.
        fails: bool,
        served: usize,
    }

    fn binding() -> ProductHostRuntimeBinding {
        ProductHostRuntimeBinding {
            instance_id: CanonicalU64::new(1),
            generation: CanonicalU64::new(1),
            control_revision: CanonicalU64::new(1),
        }
    }

    fn readout(state: ProductHostRuntimeState) -> ProductHostRuntimeReadout {
        ProductHostRuntimeReadout::new(binding(), state)
    }

    fn published() -> Vec<RuntimePublication> {
        vec![RuntimePublication::binding(
            RuntimeInputBinding::new(
                RuntimeInstanceId::new(1),
                RuntimeGeneration::new(1),
                RuntimeControlRevision::new(1),
            ),
            0,
        )]
    }

    impl FixtureRuntime {
        fn owner(
            schedule: ProductHostRuntimeScheduleState,
            fails: bool,
        ) -> ProductHostOperationOwner<Self> {
            ProductHostOperationOwner::new(Self {
                schedule,
                fails,
                served: 0,
            })
        }

        fn operation(
            operation: ProductHostOperationKind,
        ) -> ProductHostRuntimeReceipt<ProductHostOperationResult> {
            ProductHostRuntimeReceipt::new(
                ProductHostOperationResult::rejected(operation, "fixture"),
                published(),
            )
        }
    }

    impl ProductHostRuntime for FixtureRuntime {
        fn serve_outputs(&mut self) {
            self.served += 1;
        }

        fn realtime_schedule_state(&self) -> ProductHostRuntimeScheduleState {
            self.schedule
        }

        fn realtime_schedule_interval(&self) -> Duration {
            Duration::from_millis(1)
        }

        fn lifecycle(
            &mut self,
            operation: ProductHostLifecycleOperation,
        ) -> Result<ProductHostRuntimeReceipt<ProductHostOperationResult>, ProductHostRuntimeError>
        {
            Ok(Self::operation(operation.operation_kind()))
        }

        fn input(
            &mut self,
            batch: ProductHostInputBatch,
        ) -> Result<ProductHostRuntimeReceipt<ProductHostInputResult>, ProductHostRuntimeError>
        {
            if self.fails {
                return Err(ProductHostRuntimeError::new("FIXTURE_INPUT", "refused"));
            }
            Ok(ProductHostRuntimeReceipt::new(
                ProductHostInputResult::accepted(
                    batch.events().len(),
                    readout(ProductHostRuntimeState::Running),
                ),
                published(),
            ))
        }

        fn recover_input_overflow(
            &mut self,
        ) -> Result<ProductHostRuntimeReceipt<ProductHostOperationResult>, ProductHostRuntimeError>
        {
            Ok(Self::operation(ProductHostOperationKind::ReplaceControl))
        }

        fn advance_realtime(
            &mut self,
            _observed_time_ns: CanonicalU64,
        ) -> Result<ProductHostRuntimeReceipt<ProductHostOperationResult>, ProductHostRuntimeError>
        {
            if self.fails {
                return Err(ProductHostRuntimeError::new("FIXTURE_ADVANCE", "failed"));
            }
            Ok(Self::operation(ProductHostOperationKind::AdvanceRealtime))
        }
    }

    fn page_batch() -> ProductHostQueuedInput {
        ProductHostQueuedInput::Page(ProductHostInputBatch::new(Vec::new()))
    }

    /// Observes `owner` once with `mailbox` waiting: what the observation
    /// was, what was called and published in order, and whether the mailbox
    /// was taken.
    fn observe(
        owner: &ProductHostOperationOwner<FixtureRuntime>,
        due: bool,
        mailbox: (Vec<ProductHostQueuedInput>, bool),
    ) -> (ProductHostObservation, Vec<String>, bool) {
        let calls = RefCell::new(Vec::new());
        let taken = RefCell::new(false);
        let observation = observe_and_publish(
            owner,
            || due.then_some(CanonicalU64::new(1)),
            || {
                *taken.borrow_mut() = true;
                mailbox
            },
            |_| calls.borrow_mut().push("input".to_owned()),
            |receipt| {
                let result = serde_json::to_value(receipt.result()).unwrap();
                calls
                    .borrow_mut()
                    .push(result["operation"].as_str().unwrap().to_owned());
            },
            |operation| calls.borrow_mut().push(format!("begin {operation:?}")),
            || calls.borrow_mut().push("finish".to_owned()),
        )
        .expect("the runtime is not poisoned");
        let served = owner.session().with_locked(|runtime| runtime.served);
        assert_eq!(
            served.ok(),
            Some(1),
            "the outputs are served in every state"
        );
        (observation, calls.into_inner(), taken.into_inner())
    }

    #[test]
    fn an_observation_follows_the_runtimes_schedule_state() {
        use ProductHostRuntimeScheduleState as State;
        let owner = |schedule| FixtureRuntime::owner(schedule, false);

        let (observation, calls, _) = observe(
            &owner(State::Running),
            true,
            (vec![page_batch(), page_batch()], false),
        );
        assert!(matches!(
            observation,
            ProductHostObservation::Advanced { input_errors, update: Ok(None) }
                if input_errors.is_empty()
        ));
        assert_eq!(
            calls,
            [
                "begin AdvanceRealtime",
                "input",
                "input",
                "advance-realtime",
                "finish"
            ],
            "input reaches the product, and is published, before the advance"
        );

        let (observation, calls, taken) =
            observe(&owner(State::Running), false, (vec![page_batch()], false));
        assert!(matches!(observation, ProductHostObservation::NotDue));
        assert!(calls.is_empty() && !taken, "input waits for the due step");

        // Paused: the UI's input reaches the product with no step, and a
        // mailbox that overflowed is recovered even when nothing is left in it.
        let (observation, calls, _) =
            observe(&owner(State::Paused), true, (vec![page_batch()], false));
        assert!(matches!(
            observation,
            ProductHostObservation::Delivered { .. }
        ));
        assert_eq!(calls, ["begin Input", "input", "finish"]);
        let (observation, calls, _) = observe(&owner(State::Paused), true, (Vec::new(), true));
        assert!(matches!(
            observation,
            ProductHostObservation::Delivered { .. }
        ));
        assert_eq!(calls, ["begin Input", "replace-control", "finish"]);
        let (observation, calls, _) = observe(&owner(State::Paused), true, (Vec::new(), false));
        assert!(matches!(observation, ProductHostObservation::Waiting));
        assert!(calls.is_empty());

        for state in [State::Created, State::Held, State::Faulted, State::Shutdown] {
            let (observation, calls, taken) =
                observe(&owner(state), true, (vec![page_batch()], false));
            assert!(
                matches!(
                    (state, &observation),
                    (
                        State::Created | State::Held,
                        ProductHostObservation::Waiting
                    ) | (State::Faulted, ProductHostObservation::Faulted)
                        | (State::Shutdown, ProductHostObservation::Shutdown)
                ),
                "{state:?}: {observation:?}"
            );
            assert!(calls.is_empty() && !taken, "{state:?} is left alone");
        }
    }

    #[test]
    fn a_refused_input_and_a_failed_advance_are_both_reported() {
        let owner = FixtureRuntime::owner(ProductHostRuntimeScheduleState::Running, true);
        let (observation, calls, _) = observe(&owner, true, (vec![page_batch()], false));
        let ProductHostObservation::Advanced {
            input_errors,
            update: Err(error),
        } = observation
        else {
            panic!("a failed advance: {observation:?}");
        };
        assert_eq!(input_errors[0].code(), "FIXTURE_INPUT");
        assert_eq!(error.code(), "FIXTURE_ADVANCE");
        assert_eq!(calls, ["begin AdvanceRealtime", "finish"]);
    }

    /// The kinds of `outputs`, in order.
    fn kinds(outputs: &[ProductHostRuntimeOutput]) -> Vec<String> {
        outputs
            .iter()
            .map(|output| {
                serde_json::to_value(output).unwrap()["kind"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect()
    }

    #[test]
    fn a_page_is_shown_an_inputs_result_first_and_a_changed_readout_last() {
        let running = readout(ProductHostRuntimeState::Running);
        let input = input_page_outputs(
            ProductHostInputResult::accepted(1, running.clone()),
            published(),
        );
        assert_eq!(kinds(&input), ["runtime-input-result", "binding"]);

        let mut shown = None;
        let mut shows = |readout| kinds(&operation_page_outputs(readout, published(), &mut shown));
        assert_eq!(shows(Some(&running)), ["binding", "runtime-readout"]);
        let stepped = running.clone().with_counters(1, 0, 0);
        assert_eq!(
            shows(Some(&stepped)),
            ["binding"],
            "a step shows nothing new"
        );
        assert_eq!(shows(None), ["binding"]);
        let paused = readout(ProductHostRuntimeState::Paused);
        assert_eq!(shows(Some(&paused)), ["binding", "runtime-readout"]);
        assert_eq!(shows(Some(&running)), ["binding", "runtime-readout"]);
    }

    #[test]
    fn scheduled_publication_stays_inside_owner_serialization() {
        let session = Arc::new(FixtureRuntime::owner(
            ProductHostRuntimeScheduleState::Running,
            false,
        ));
        let (published, published_ready) = mpsc::channel();
        let (release, release_publication) = mpsc::channel();
        let order = Arc::new(Mutex::new(Vec::new()));
        let input_order = Arc::clone(&order);
        let update_order = Arc::clone(&order);
        let scheduled_session = Arc::clone(&session);
        let scheduled = thread::spawn(move || {
            observe_and_publish(
                &scheduled_session,
                || Some(CanonicalU64::new(1)),
                || (vec![page_batch()], false),
                |_| input_order.lock().expect("input order lock").push("input"),
                |_| {
                    update_order
                        .lock()
                        .expect("update order lock")
                        .push("advance");
                    published.send(()).expect("publication marker");
                    release_publication
                        .recv_timeout(Duration::from_secs(1))
                        .expect("publication release");
                },
                |_| {},
                || {},
            )
            .expect("scheduled fixture advance");
        });
        published_ready
            .recv_timeout(Duration::from_secs(1))
            .expect("scheduled publication started");

        let competing_session = Arc::clone(&session);
        let (finished, competing_finished) = mpsc::channel();
        let competing = thread::spawn(move || {
            let result = competing_session.lifecycle(ProductHostLifecycleOperation::Start);
            finished.send(result).expect("competing result");
        });
        assert!(
            competing_finished
                .recv_timeout(Duration::from_millis(25))
                .is_err(),
            "a later runtime operation overtook scheduled output publication"
        );
        release.send(()).expect("release scheduled publication");
        scheduled.join().expect("scheduled worker");
        competing.join().expect("competing worker");
        assert_eq!(
            *order.lock().expect("final order lock"),
            vec!["input", "advance"],
            "runtime input receipts must publish before the scheduled advance receipt"
        );
    }
}
