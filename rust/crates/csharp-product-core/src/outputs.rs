//! Where a host shows and plays what product calls commit.
//!
//! The runtime decides when a call is reported to, settled, realized and
//! rebaselined; a host supplies what each of those does on its outputs. The
//! native host draws with its renderer and plays on its device; a host with
//! no outputs (`()`) publishes the calls and nothing else.

use csharp_engine_services::{EngineServiceSet, RenderOutputWork};
use product_host::{
    ProductHostDebugResult, ProductHostRendererStatistics, ProductHostRuntimeError,
    ProductHostRuntimeReceipt, RuntimePublication,
};

use crate::{CsharpProductRuntime, CsharpProductRuntimeError};

/// The simulation step a frame shows, whether time is held, and how
/// presentation time runs on until the next call while it is not.
#[derive(Debug, Clone, Copy)]
pub struct Simulation {
    pub held: bool,
    pub step: u64,
    pub lead: Option<PresentationLead>,
}

/// How a running world's presentation time moves between committed calls:
/// frames draw at the committed time plus what host time has owed the world
/// since, never a step or more past it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PresentationLead {
    /// World seconds realtime admission already owed when the call observed
    /// host time: below one step.
    pub owed_seconds: f64,
    /// World seconds per host second (the gameplay rate).
    pub rate: f64,
    /// One fixed step, in seconds.
    pub step_seconds: f64,
    /// The host observation `owed_seconds` was measured at (host monotonic
    /// nanoseconds).
    pub observed_ns: u64,
}

/// What played audio follows of the runtime's time.
#[derive(Clone, Copy, PartialEq)]
pub struct WorldTime {
    /// No host time is admitted (the runtime does not run, or playtest
    /// inspection owns time): every sound holds.
    pub suspended: bool,
    /// Gameplay time is held: sounds on `World` buses hold.
    pub held: bool,
    /// The gameplay rate `World` buses play at.
    pub rate: f64,
}

/// A host's renderer and audio outputs, as the runtime uses them. Every
/// method defaults to an output that is not there.
pub trait RuntimeOutputs: Sized + 'static {
    /// Once, when the Engine services exist and before `Create` runs.
    fn attach(&mut self, _services: &mut EngineServiceSet) {}

    /// Reports what played audio finished or failed since the last call.
    /// Called between product calls, before an update.
    fn report_audio(
        &mut self,
        _services: &mut EngineServiceSet,
    ) -> Result<(), CsharpProductRuntimeError> {
        Ok(())
    }

    /// Reports what the renderer observed since the last call. Called
    /// between product calls, before an update or a debug command.
    fn report_frames(&mut self, _services: &mut EngineServiceSet) {}

    /// Whether anyone watches what the frames present.
    fn watching(&self) -> bool {
        true
    }

    /// The step an update that consumed input reached.
    fn record_input_step(&mut self, _step: u64) {}

    /// Takes a finished call's settled RenderOutput jobs.
    fn submit_render_output(&self, _work: Vec<RenderOutputWork>) {}

    /// Removes the audio the host plays itself from publications a page
    /// would otherwise play as well.
    fn take_played_audio(&self, _outputs: &mut [RuntimePublication]) {}

    /// Plays a finished call's audio.
    fn realize_audio(
        &mut self,
        _services: &EngineServiceSet,
        _outputs: &mut Vec<RuntimePublication>,
    ) {
    }

    /// Hands a finished call's renderer changes to the renderer, taking them
    /// out of `outputs`.
    fn realize_frames(
        &mut self,
        _services: &EngineServiceSet,
        _outputs: &mut Vec<RuntimePublication>,
        _simulation: Simulation,
    ) {
    }

    /// Starts played audio again from the committed world.
    fn rebaseline_audio(&mut self, _services: &EngineServiceSet) {}

    /// Rebuilds the renderer from `baseline`, the committed world.
    fn rebaseline_frames(
        &mut self,
        _services: &EngineServiceSet,
        _baseline: &[RuntimePublication],
        _simulation: Simulation,
    ) {
    }

    /// Whether `rebaseline_frames` does anything; without, the runtime does
    /// not read the committed world for it.
    fn draws(&self) -> bool {
        false
    }

    /// What the renderer measured, for `engine.renderer`; none without one.
    fn renderer_statistics(&self) -> Option<ProductHostRendererStatistics> {
        None
    }

    /// How the renderer presents, for `engine.renderer.presentation`; none
    /// without one.
    fn renderer_presentation(&self, _runtime: serde_json::Value) -> Option<serde_json::Value> {
        None
    }

    /// Follows a lifecycle or time change that no product call published.
    fn follow_simulation(&self, _simulation: Simulation) {}

    /// Played audio follows the clocks Engine cursors advance on.
    fn follow_world_audio(&mut self, _time: WorldTime, _services: &EngineServiceSet) {}

    /// Ends every played voice, at shutdown.
    fn silence_audio(&mut self) {}

    /// Answers an Engine debug command that reads or drives these outputs;
    /// none for any other command, which then goes to the product.
    fn execute_debug(
        _runtime: &mut CsharpProductRuntime<Self>,
        _command: &str,
    ) -> Option<Result<ProductHostRuntimeReceipt<ProductHostDebugResult>, ProductHostRuntimeError>>
    {
        None
    }
}

impl RuntimeOutputs for () {}
