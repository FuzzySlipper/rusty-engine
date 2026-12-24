use crate::model::{
    GameplayRate, GameplayTime, HostMonotonicTime, LifecycleOperation, LifecycleReceipt,
    RealtimeAdvance, RuntimeControlOperation, RuntimeControlRevision, RuntimeFault,
    RuntimeGeneration, RuntimeInstanceId, RuntimeLifecycleConfig, RuntimeLifecycleError,
    RuntimeLifecycleReadout, RuntimePhaseToken, RuntimeState, SimulationAdmission, SimulationStep,
    SimulationToken, GAMEPLAY_RATE_REALTIME_PPM, SCALED_NANOSECONDS_PER_SECOND,
};
/// Realtime debt is kept in `nanoseconds * hertz * rate ppm`, so one whole
/// step is this many units and a rate change keeps the fraction exactly.
const SCALED_STEP: u128 = SCALED_NANOSECONDS_PER_SECOND * GAMEPLAY_RATE_REALTIME_PPM as u128;
/// How little a second step may be due and still stay owed
/// ([`RuntimeLifecycle::advance_realtime`]): more than an observation comes
/// early or late, which on a busy Windows desktop is a tenth of a step.
const JUST_DUE: u128 = SCALED_STEP / 4;
/// The most [`RuntimeLifecycle::owed_steps_at`] answers. An observation leaves
/// up to one and a quarter steps owed, and the next comes a step after it, or
/// a little later.
const FURTHEST_OWED_STEPS: f64 = 2.5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RealtimeState {
    last_observed_time: Option<HostMonotonicTime>,
    scaled_remainder: u128,
}

impl RealtimeState {
    const fn new() -> Self {
        Self {
            last_observed_time: None,
            scaled_remainder: 0,
        }
    }

    fn reset(&mut self) {
        self.last_observed_time = None;
        self.scaled_remainder = 0;
    }
}

/// One instance-owned runtime lifecycle selected by an explicit configuration.
///
/// The lifecycle admits work but never performs it. A downstream product reads
/// an admission plan, gathers input, invokes named schedule/timeline/mutation
/// owners, and projects presentation itself. Re-validating one emitted token is
/// harmless correlation evidence; it is not a completion acknowledgement or
/// one-shot mutation right.
#[derive(Debug)]
pub struct RuntimeLifecycle {
    instance_id: RuntimeInstanceId,
    config: RuntimeLifecycleConfig,
    state: RuntimeState,
    generation: RuntimeGeneration,
    control_revision: RuntimeControlRevision,
    next_simulation_step: u64,
    dropped_realtime_steps: u128,
    clock_regressions: u64,
    realtime: RealtimeState,
    gameplay: GameplayTime,
    fault: Option<RuntimeFault>,
}

impl RuntimeLifecycle {
    /// Creates a stopped lifecycle from an explicit configuration.
    pub const fn new(instance_id: RuntimeInstanceId, config: RuntimeLifecycleConfig) -> Self {
        Self {
            instance_id,
            config,
            state: RuntimeState::Created,
            generation: RuntimeGeneration::ZERO,
            control_revision: RuntimeControlRevision::ZERO,
            next_simulation_step: 0,
            dropped_realtime_steps: 0,
            clock_regressions: 0,
            realtime: RealtimeState::new(),
            gameplay: GameplayTime::DEFAULT,
            fault: None,
        }
    }

    pub const fn instance_id(&self) -> RuntimeInstanceId {
        self.instance_id
    }

    pub const fn configuration(&self) -> RuntimeLifecycleConfig {
        self.config
    }

    pub const fn state(&self) -> RuntimeState {
        self.state
    }

    pub const fn generation(&self) -> RuntimeGeneration {
        self.generation
    }

    pub const fn control_revision(&self) -> RuntimeControlRevision {
        self.control_revision
    }

    /// Starts the first runtime generation. Starting twice is rejected.
    pub fn start(&mut self) -> Result<LifecycleReceipt, RuntimeLifecycleError> {
        self.require_state(LifecycleOperation::Start, &[RuntimeState::Created])?;
        self.begin_new_generation(LifecycleOperation::Start)
    }

    /// Pauses simulation admission and clears the realtime clock baseline.
    ///
    /// Presentation remains independently admissible while paused, so a
    /// downstream menu or inspector can project the last accepted facts.
    pub fn pause(&mut self) -> Result<LifecycleReceipt, RuntimeLifecycleError> {
        self.require_state(LifecycleOperation::Pause, &[RuntimeState::Running])?;
        self.advance_control_revision();
        self.state = RuntimeState::Paused;
        self.clear_realtime_baseline();
        Ok(self.receipt(LifecycleOperation::Pause))
    }

    /// Resumes simulation admission in the same runtime generation, from a
    /// pause or from a product fault the developer has inspected.
    ///
    /// Resume changes the control revision and requires a new realtime clock
    /// baseline, preventing elapsed paused wall time from becoming debt.
    pub fn resume(&mut self) -> Result<LifecycleReceipt, RuntimeLifecycleError> {
        self.require_state(
            LifecycleOperation::Resume,
            &[RuntimeState::Paused, RuntimeState::Faulted],
        )?;
        self.advance_control_revision();
        self.state = RuntimeState::Running;
        self.fault = None;
        self.clear_realtime_baseline();
        Ok(self.receipt(LifecycleOperation::Resume))
    }

    /// Starts a fresh generation after an active, paused, or faulted run.
    ///
    /// Shutdown is terminal; callers that deliberately need a new product
    /// runtime create a new `RuntimeLifecycle` instance instead.
    pub fn restart(&mut self) -> Result<LifecycleReceipt, RuntimeLifecycleError> {
        self.require_state(
            LifecycleOperation::Restart,
            &[
                RuntimeState::Running,
                RuntimeState::Paused,
                RuntimeState::Faulted,
            ],
        )?;
        self.begin_new_generation(LifecycleOperation::Restart)
    }

    /// Stops this lifecycle permanently and invalidates every prior token.
    pub fn shutdown(&mut self) -> Result<LifecycleReceipt, RuntimeLifecycleError> {
        self.require_not_state(LifecycleOperation::Shutdown, RuntimeState::Shutdown)?;
        self.advance_control_revision();
        self.state = RuntimeState::Shutdown;
        self.reset_realtime_progress();
        Ok(self.receipt(LifecycleOperation::Shutdown))
    }

    /// Records an owner-reported failure without inventing a generic error bus.
    ///
    /// Detailed diagnostics remain with the named downstream owner. A restart
    /// creates a new generation after the caller has resolved that failure.
    pub fn report_fault(
        &mut self,
        fault: RuntimeFault,
    ) -> Result<LifecycleReceipt, RuntimeLifecycleError> {
        self.require_state(
            LifecycleOperation::ReportFault,
            &[RuntimeState::Running, RuntimeState::Paused],
        )?;
        self.advance_control_revision();
        self.state = RuntimeState::Faulted;
        self.fault = Some(fault);
        self.reset_realtime_progress();
        Ok(self.receipt(LifecycleOperation::ReportFault))
    }

    /// Replaces or releases the current control binding without pausing,
    /// restarting, or otherwise changing simulation/product state. Callers
    /// rebind their named input owner to the returned revision before later
    /// product input is admitted.
    pub fn change_control(
        &mut self,
        operation: RuntimeControlOperation,
    ) -> Result<LifecycleReceipt, RuntimeLifecycleError> {
        let lifecycle_operation = operation.lifecycle_operation();
        self.require_state(
            lifecycle_operation,
            &[RuntimeState::Running, RuntimeState::Paused],
        )?;
        self.advance_control_revision();
        Ok(self.receipt(lifecycle_operation))
    }

    /// Admits due fixed simulation steps from a caller-supplied monotonic time.
    ///
    /// It uses the exact scaled accumulator `delta_ns * hertz`, admits no more
    /// than the configured catch-up cap, drops excess *whole* steps, and keeps
    /// the fractional remainder. It never admits presentation work.
    ///
    /// A second step that only the remainder made due, and only just, stays
    /// owed. A host observes about once a step and never exactly, so without
    /// this a remainder near a whole step gives no step at one observation and
    /// two at the next, for as long as it stays near (#12415).
    pub fn advance_realtime(
        &mut self,
        observed_time: HostMonotonicTime,
    ) -> Result<RealtimeAdvance, RuntimeLifecycleError> {
        let config = self.config;
        self.require_state(
            LifecycleOperation::AdvanceRealtime,
            &[RuntimeState::Running],
        )?;

        let realtime = self.realtime;
        let Some(previous) = realtime.last_observed_time else {
            self.realtime.last_observed_time = Some(observed_time);
            return Ok(RealtimeAdvance::new(
                observed_time,
                None,
                None,
                0,
                scaled_remainder_u32(realtime.scaled_remainder),
            ));
        };

        if observed_time < previous {
            self.clock_regressions += 1;
            return Err(RuntimeLifecycleError::ClockRegression {
                previous,
                observed: observed_time,
            });
        }

        let elapsed_nanoseconds = observed_time.nanoseconds() - previous.nanoseconds();
        // The gameplay rate scales host time before it becomes step debt, so
        // a held world accrues none and slow time keeps its fraction.
        let elapsed_scaled = u128::from(elapsed_nanoseconds)
            * u128::from(config.fixed_step_hz())
            * u128::from(self.gameplay.rate.parts_per_million());
        // Below 2^128: the product of a u64, a u32 and a u32 leaves more than
        // 2^96 of headroom for a remainder below two steps.
        let scaled_total = realtime.scaled_remainder + elapsed_scaled;
        let whole_steps = scaled_total / SCALED_STEP;
        let advancing = self.gameplay.advance_remaining_steps;
        let stays_owed = if self.gameplay.rate == GameplayRate::HOLD {
            // What was owed when the world was held waits for its release.
            whole_steps
        } else {
            u128::from(
                advancing == 0
                    && whole_steps >= 2
                    && whole_steps > elapsed_scaled / SCALED_STEP
                    && scaled_total % SCALED_STEP < JUST_DUE,
            )
        };
        let due_steps = whole_steps - stays_owed;
        let mut scaled_remainder = scaled_total - due_steps * SCALED_STEP;
        let mut admitted_count = due_steps.min(u128::from(config.max_catch_up_steps())) as u32;
        let mut dropped_steps = due_steps - u128::from(admitted_count);
        if advancing > 0 && admitted_count >= advancing {
            // The advance ends on its last step and the world holds. Time
            // past it belongs to the hold, so nothing more is owed.
            admitted_count = advancing;
            dropped_steps = 0;
            scaled_remainder = 0;
        }

        let simulation =
            (admitted_count > 0).then(|| self.prepare_simulation_admission(admitted_count));

        self.realtime = RealtimeState {
            last_observed_time: Some(observed_time),
            scaled_remainder,
        };
        self.dropped_realtime_steps += dropped_steps;
        if advancing > 0 {
            self.gameplay.advance_remaining_steps = advancing - admitted_count;
            if self.gameplay.advance_remaining_steps == 0 {
                self.gameplay.rate = GameplayRate::HOLD;
            }
        }
        Ok(RealtimeAdvance::new(
            observed_time,
            Some(elapsed_nanoseconds),
            simulation,
            dropped_steps,
            scaled_remainder_u32(scaled_remainder),
        ))
    }

    /// The step debt realtime admission would owe at `observed_time`, in
    /// steps, without observing: where presentation between observations
    /// stands. It goes no further than [`FURTHEST_OWED_STEPS`], or the end of a
    /// bounded advance; `None` while not running or before a first
    /// observation.
    pub fn owed_steps_at(&self, observed_time: HostMonotonicTime) -> Option<f64> {
        if self.state != RuntimeState::Running {
            return None;
        }
        let previous = self.realtime.last_observed_time?;
        let elapsed = observed_time
            .nanoseconds()
            .saturating_sub(previous.nanoseconds());
        let owed = self.realtime.scaled_remainder
            + u128::from(elapsed)
                * u128::from(self.config.fixed_step_hz())
                * u128::from(self.gameplay.rate.parts_per_million());
        let furthest = match self.gameplay.advance_remaining_steps {
            0 => FURTHEST_OWED_STEPS,
            steps => FURTHEST_OWED_STEPS.min(f64::from(steps)),
        };
        Some((owed as f64 / SCALED_STEP as f64).min(furthest))
    }

    /// Admits one explicit forward step using the configured cadence. The host
    /// must suspend its automatic scheduler before calling this operation.
    pub fn admit_manual_step(&mut self) -> Result<SimulationAdmission, RuntimeLifecycleError> {
        self.require_state(
            LifecycleOperation::AdmitManualStep,
            &[RuntimeState::Running],
        )?;
        self.clear_realtime_baseline();
        Ok(self.prepare_simulation_admission(1))
    }

    /// Selects how fast realtime admission follows host time from the next
    /// observation, ending any bounded advance. Debt already accrued keeps its
    /// fraction, so a change neither loses nor bursts time. The rate survives
    /// pause, resume and faults, and a new generation returns to realtime.
    pub fn select_gameplay_rate(
        &mut self,
        rate: GameplayRate,
    ) -> Result<GameplayTime, RuntimeLifecycleError> {
        self.require_gameplay_time()?;
        self.gameplay = GameplayTime {
            selected: true,
            rate,
            advance_remaining_steps: 0,
        };
        Ok(self.gameplay)
    }

    /// Runs the world at `rate` for exactly `steps` more admitted steps from
    /// the next observation, then holds. A later selection replaces it.
    pub fn begin_gameplay_advance(
        &mut self,
        steps: std::num::NonZeroU32,
        rate: GameplayRate,
    ) -> Result<GameplayTime, RuntimeLifecycleError> {
        self.require_gameplay_time()?;
        if rate == GameplayRate::HOLD {
            return Err(RuntimeLifecycleError::GameplayAdvanceWithoutRate);
        }
        self.gameplay = GameplayTime {
            selected: true,
            rate,
            advance_remaining_steps: steps.get(),
        };
        Ok(self.gameplay)
    }

    pub const fn gameplay_time(&self) -> GameplayTime {
        self.gameplay
    }

    fn require_gameplay_time(&self) -> Result<(), RuntimeLifecycleError> {
        self.require_not_state(
            LifecycleOperation::SelectGameplayTime,
            RuntimeState::Shutdown,
        )
    }

    /// Discards wall time accumulated while an external controller held time.
    pub fn reset_realtime_baseline(&mut self) {
        self.clear_realtime_baseline();
    }

    /// Validates a simulation token as idempotent correlation evidence.
    pub fn validate_simulation_token(
        &self,
        token: SimulationToken,
    ) -> Result<(), RuntimeLifecycleError> {
        self.require_state(
            LifecycleOperation::ValidateSimulationToken,
            &[RuntimeState::Running],
        )?;
        self.require_current_token(
            token.instance_id(),
            token.generation(),
            token.control_revision(),
            token.step(),
        )
    }

    /// Validates a phase token as its underlying simulation token.
    pub fn validate_phase_token(
        &self,
        token: RuntimePhaseToken,
        expected_phase: crate::RuntimePhase,
    ) -> Result<(), RuntimeLifecycleError> {
        if token.phase() != expected_phase {
            return Err(RuntimeLifecycleError::WrongPhaseToken {
                expected: expected_phase,
                received: token.phase(),
            });
        }
        self.validate_simulation_token(token.simulation())
    }

    /// Returns current lifecycle facts without advancing time or admitting work.
    pub fn readout(&self) -> RuntimeLifecycleReadout {
        RuntimeLifecycleReadout {
            instance_id: self.instance_id,
            state: self.state,
            generation: self.generation,
            control_revision: self.control_revision,
            admitted_simulation_steps: self.next_simulation_step,
            dropped_realtime_steps: self.dropped_realtime_steps,
            clock_regressions: self.clock_regressions,
            scaled_remainder: scaled_remainder_u32(self.realtime.scaled_remainder),
            last_observed_time: self.realtime.last_observed_time,
            fault: self.fault,
        }
    }

    fn begin_new_generation(
        &mut self,
        operation: LifecycleOperation,
    ) -> Result<LifecycleReceipt, RuntimeLifecycleError> {
        self.advance_control_revision();
        self.generation = RuntimeGeneration(self.generation.0 + 1);
        self.state = RuntimeState::Running;
        self.next_simulation_step = 0;
        self.dropped_realtime_steps = 0;
        self.clock_regressions = 0;
        self.fault = None;
        // A product may select gameplay time before its first start (while
        // created); a restart returns the new generation to realtime.
        if operation == LifecycleOperation::Restart {
            self.gameplay = GameplayTime::DEFAULT;
        }
        self.reset_realtime_progress();
        Ok(self.receipt(operation))
    }

    fn prepare_simulation_admission(&mut self, step_count: u32) -> SimulationAdmission {
        debug_assert!(step_count > 0);
        let admission = SimulationAdmission::new(
            self.instance_id,
            self.generation,
            self.control_revision,
            SimulationStep(self.next_simulation_step),
            step_count,
        );
        self.next_simulation_step += u64::from(step_count);
        admission
    }

    fn advance_control_revision(&mut self) {
        self.control_revision.0 += 1;
    }

    fn reset_realtime_progress(&mut self) {
        self.realtime.reset();
    }

    fn clear_realtime_baseline(&mut self) {
        self.realtime.last_observed_time = None;
    }

    fn receipt(&self, operation: LifecycleOperation) -> LifecycleReceipt {
        LifecycleReceipt::new(
            self.instance_id,
            operation,
            self.state,
            self.generation,
            self.control_revision,
        )
    }

    fn require_state(
        &self,
        operation: LifecycleOperation,
        allowed: &[RuntimeState],
    ) -> Result<(), RuntimeLifecycleError> {
        if allowed.contains(&self.state) {
            Ok(())
        } else {
            Err(RuntimeLifecycleError::WrongState {
                operation,
                state: self.state,
            })
        }
    }

    fn require_not_state(
        &self,
        operation: LifecycleOperation,
        prohibited: RuntimeState,
    ) -> Result<(), RuntimeLifecycleError> {
        if self.state == prohibited {
            Err(RuntimeLifecycleError::WrongState {
                operation,
                state: self.state,
            })
        } else {
            Ok(())
        }
    }

    fn require_current_token(
        &self,
        received_instance_id: RuntimeInstanceId,
        received_generation: RuntimeGeneration,
        received_control_revision: RuntimeControlRevision,
        step: SimulationStep,
    ) -> Result<(), RuntimeLifecycleError> {
        if received_instance_id != self.instance_id {
            return Err(RuntimeLifecycleError::ForeignInstance {
                expected: self.instance_id,
                received: received_instance_id,
            });
        }
        if received_generation != self.generation
            || received_control_revision != self.control_revision
        {
            return Err(RuntimeLifecycleError::StaleToken {
                expected_generation: self.generation,
                expected_control_revision: self.control_revision,
                received_generation,
                received_control_revision,
            });
        }
        if step.value() >= self.next_simulation_step {
            return Err(RuntimeLifecycleError::UnknownSimulationStep { step });
        }
        Ok(())
    }
}

/// What is owed, in the readout's `nanoseconds * hertz` units.
fn scaled_remainder_u32(value: u128) -> u32 {
    debug_assert!(value < 2 * SCALED_STEP);
    (value / u128::from(GAMEPLAY_RATE_REALTIME_PPM)) as u32
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RuntimeInstanceId;

    #[test]
    fn owed_steps_follow_host_time_between_observations_without_admitting() {
        let mut lifecycle = RuntimeLifecycle::new(
            RuntimeInstanceId::new(7),
            RuntimeLifecycleConfig::new(10, 4).unwrap(),
        );
        let at = |ms: u64| HostMonotonicTime::from_nanoseconds(ms * 1_000_000);
        assert_eq!(lifecycle.owed_steps_at(at(0)), None);
        lifecycle.start().unwrap();
        assert_eq!(lifecycle.owed_steps_at(at(0)), None);
        lifecycle.advance_realtime(at(0)).unwrap();
        let owed = |lifecycle: &RuntimeLifecycle, ms| lifecycle.owed_steps_at(at(ms)).unwrap();
        assert!((owed(&lifecycle, 25) - 0.25).abs() < 1e-9);
        // Asking admits nothing, and time that is not observed stops.
        assert!((owed(&lifecycle, 150) - 1.5).abs() < 1e-9);
        assert!((owed(&lifecycle, 900) - 2.5).abs() < 1e-9);
        let advance = lifecycle.advance_realtime(at(130)).unwrap();
        assert_eq!(advance.simulation().map(|s| s.step_count()), Some(1));
        assert!((owed(&lifecycle, 130) - 0.3).abs() < 1e-9);
        // Slow time owes in proportion; a hold owes nothing more.
        lifecycle
            .select_gameplay_rate(GameplayRate::from_parts_per_million(500_000).unwrap())
            .unwrap();
        assert!((owed(&lifecycle, 150) - 0.4).abs() < 1e-9);
        lifecycle.select_gameplay_rate(GameplayRate::HOLD).unwrap();
        assert!((owed(&lifecycle, 190) - 0.3).abs() < 1e-9);
    }

    const STEP_NS: u64 = 10_000_000;

    /// A running world of 10 ms steps that has observed time zero.
    fn running() -> RuntimeLifecycle {
        let mut lifecycle = RuntimeLifecycle::new(
            RuntimeInstanceId::new(7),
            RuntimeLifecycleConfig::new(100, 4).unwrap(),
        );
        lifecycle.start().unwrap();
        observe(&mut lifecycle, 0);
        lifecycle
    }

    /// The steps an observation at `ns` admits.
    fn observe(lifecycle: &mut RuntimeLifecycle, ns: u64) -> u32 {
        let advance = lifecycle
            .advance_realtime(HostMonotonicTime::from_nanoseconds(ns))
            .unwrap();
        advance.simulation().map_or(0, |s| s.step_count())
    }

    /// A host that wakes once a step, up to a tenth of one early or late,
    /// gets one step a wake wherever in a step its wakes fall. At most once
    /// does a wake find none due, and what waits is owed, not lost.
    #[test]
    fn uneven_wakes_admit_one_step_each_from_any_phase() {
        const LATE: [u64; 8] = [10, 0, 14, 3, 20, 7, 17, 1];
        for phase in 0..20 {
            let mut lifecycle = running();
            let mut admitted = Vec::new();
            for wake in 1..=400 {
                let at = wake * STEP_NS + phase * STEP_NS / 20;
                let late = LATE[wake as usize % LATE.len()] * STEP_NS / 100;
                admitted.push(observe(&mut lifecycle, at + late - STEP_NS / 10));
            }
            let none = admitted.iter().filter(|&&steps| steps == 0).count();
            let several = admitted[1..].iter().filter(|&&steps| steps > 1).count();
            assert!(none <= 1 && several == 0, "phase {phase}: {admitted:?}");
            let steps = u64::from(admitted.iter().sum::<u32>());
            assert!((399..=401).contains(&steps), "phase {phase}: {steps}");
        }
    }

    /// Only what the remainder made due waits. A wake that comes late admits
    /// the steps of its own time, and a second step that is well due comes.
    #[test]
    fn late_wakes_still_admit_what_is_due() {
        let mut lifecycle = running();
        assert_eq!(observe(&mut lifecycle, 2 * STEP_NS), 2);
        assert_eq!(observe(&mut lifecycle, 29 * STEP_NS / 10), 0);
        assert_eq!(observe(&mut lifecycle, 41 * STEP_NS / 10), 1);
        assert_eq!(lifecycle.readout().scaled_remainder(), 1_100_000_000);
        assert_eq!(observe(&mut lifecycle, 54 * STEP_NS / 10), 2);
        assert_eq!(lifecycle.readout().scaled_remainder(), 400_000_000);
    }

    /// A step that waits when the world is held is no step of the hold's.
    #[test]
    fn a_held_world_keeps_a_waiting_step_owed() {
        let mut lifecycle = running();
        observe(&mut lifecycle, 9 * STEP_NS / 10);
        assert_eq!(observe(&mut lifecycle, 21 * STEP_NS / 10), 1);
        lifecycle.select_gameplay_rate(GameplayRate::HOLD).unwrap();
        for step in 3..10 {
            assert_eq!(observe(&mut lifecycle, step * STEP_NS), 0);
        }
        lifecycle
            .select_gameplay_rate(GameplayRate::REALTIME)
            .unwrap();
        assert_eq!(observe(&mut lifecycle, 95 * STEP_NS / 10), 1);
        assert_eq!(lifecycle.readout().scaled_remainder(), 600_000_000);
    }
}
