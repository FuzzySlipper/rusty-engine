//! Where a host shows and plays what product calls commit.
//!
//! The runtime decides when a call is reported to, settled, realized and
//! rebaselined; a host supplies what each of those does on its outputs. The
//! native host draws with its renderer and plays on its device; a host with
//! no outputs (`()`) publishes the calls and nothing else.

use csharp_engine_services::{EngineServiceSet, RenderOutputWork};
use product_host_contracts::{
    ProductHostDebugResult, ProductHostRendererStatistics, ProductHostRuntimeError,
    ProductHostRuntimeReceipt, RuntimePublication,
};

pub use render_host_contracts::PresentationLead;
use render_presentation::{SceneCall, SceneChange, SceneState};

use crate::{CsharpProductRuntime, CsharpProductRuntimeError};

/// The simulation step a frame shows, whether time is held, and how
/// presentation time runs on until the next call while it is not.
#[derive(Debug, Clone, Copy)]
pub struct Simulation {
    pub held: bool,
    pub step: u64,
    pub lead: Option<PresentationLead>,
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

/// A renderer's graphics device was lost.
pub enum DeviceNews {
    /// The renderer has another one and needs the whole scene; why the old
    /// one was lost.
    Another(String),
    /// Nothing is drawn any more, and why.
    Gone(String),
}

/// A host's renderer and audio outputs, as the runtime uses them. Every
/// method defaults to an output that is not there. They move between threads
/// with the runtime that owns them.
pub trait RuntimeOutputs: Sized + Send + 'static {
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

    /// Hands a finished call's renderer changes to the renderer, with the
    /// resources the services hold as the call left them.
    fn realize_frames(&mut self, _services: &EngineServiceSet, _call: SceneCall) {}

    /// Starts played audio again from the committed world.
    fn rebaseline_audio(&mut self, _services: &EngineServiceSet) {}

    /// Rebuilds the renderer from `baseline`, the committed world.
    fn rebaseline_frames(&mut self, _services: &EngineServiceSet, _baseline: SceneCall) {}

    /// What the renderer has to say of a lost graphics device, once.
    fn device_news(&self) -> Option<DeviceNews> {
        None
    }

    /// Whether there is a renderer to hand calls to. Without one, a call's
    /// renderer changes stay in its publications.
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

/// What a call hands the renderer: its changes, taken out of `outputs`, the
/// positions they follow and the state the call left the Engine in.
pub(crate) fn take_scene_call(
    services: &EngineServiceSet,
    outputs: &mut Vec<RuntimePublication>,
    simulation: Simulation,
) -> SceneCall {
    let mut changes = Vec::new();
    for publication in std::mem::take(outputs) {
        changes.push(match publication {
            RuntimePublication::Frame(frame) => SceneChange::Frame(frame),
            RuntimePublication::Presentation(frame) => SceneChange::Presentation(frame),
            RuntimePublication::ViewComposition(composition) => {
                SceneChange::ViewComposition(composition)
            }
            other => {
                outputs.push(other);
                continue;
            }
        });
    }
    let entities =
        services.followed_entity_positions(changes.iter().filter_map(|change| match change {
            SceneChange::Presentation(frame) => Some(frame),
            _ => None,
        }));
    SceneCall {
        changes,
        entities,
        state: SceneState {
            elapsed_seconds: services.presentation_elapsed_seconds(),
            world_revision: services.presentation_world_revision(),
            step: simulation.step,
            held: simulation.held,
            lead: simulation.lead,
            preparation_batch: services.preparation_batch(),
            update: services.call_number(),
        },
    }
}
