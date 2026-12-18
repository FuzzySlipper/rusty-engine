//! The product module's side of the renderer link.
//!
//! The desktop host hands its renderer each committed call as a value, with
//! the call's resources held for the renderer's thread. Here the renderer is
//! another Wasm module in the same worker, so a call waits in a queue as
//! bytes, its resources are held under a number, and the page's script
//! carries both across: it takes each message for the renderer after a
//! driver call returns, and the renderer reads a resource's bytes by that
//! number and identity when it applies the call. Nothing here is reached
//! through the driver's session, so the renderer may read while the driver
//! is in a call.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Mutex, MutexGuard};
use std::time::Instant;

use csharp_engine_services::{
    AnimationRealizationFact, EngineServiceSet, HeldRendererResources, RendererPreparation,
};
use csharp_product_core::audio::{take_audio_ops, AudioOutput};
use csharp_product_core::{
    native_settings_readout, CsharpProductRuntime, CsharpProductRuntimeError, Display,
    RuntimeOutputs, Simulation, WorldTime,
};
use product_host::{
    ProductHostDebugResult, ProductHostRuntimeError, ProductHostRuntimeReceipt, RuntimePublication,
};
use render_model::{RendererSettingsOverrides, RendererSettingsReadout};
use rusty_web_wire::{self as wire, Change, Message};

use crate::sound::{self, SoundModule};

/// The Engine takes animation facts in reports of this many.
const MAX_FACTS_PER_REPORT: usize = 128;

struct Link {
    /// Whether a renderer has reported: without one, calls keep their
    /// renderer publications and nothing is queued or held.
    attached: bool,
    /// Messages for the renderer, encoded, in order.
    queue: VecDeque<Vec<u8>>,
    /// The message the page is reading, until it takes the next.
    taken: Vec<u8>,
    /// Each queued call's resources, until the renderer has applied it.
    held: BTreeMap<u32, HeldRendererResources>,
    next_held: u32,
    /// What the renderer reported since the Engine last took it in.
    reports: Vec<wire::Report>,
    /// The renderer's settings as it last reported them.
    settings: Option<RendererSettingsReadout>,
    /// Whether the simulation is held and the step the scene shows, as the
    /// renderer was last told: a renderer starts held at step 0.
    simulation: (bool, u64),
    /// What was queued since the page last asked.
    sent: Sent,
}

/// What the driver's calls queued for the renderer, and what encoding it
/// cost.
#[derive(Default, Clone, Copy, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Sent {
    pub frames: usize,
    pub presentations: usize,
    pub view_compositions: usize,
    /// Calls that were the committed world complete, for a renderer that
    /// starts over.
    pub rebaselines: usize,
    pub messages: usize,
    pub bytes: usize,
    pub encode_ms: f64,
}

static LINK: Mutex<Link> = Mutex::new(Link {
    attached: false,
    queue: VecDeque::new(),
    taken: Vec::new(),
    held: BTreeMap::new(),
    next_held: 0,
    reports: Vec::new(),
    settings: None,
    simulation: (true, 0),
    sent: Sent {
        frames: 0,
        presentations: 0,
        view_compositions: 0,
        rebaselines: 0,
        messages: 0,
        bytes: 0,
        encode_ms: 0.0,
    },
});

fn link() -> MutexGuard<'static, Link> {
    LINK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// What was queued for the renderer since the last call.
pub(crate) fn take_sent() -> Sent {
    std::mem::take(&mut link().sent)
}

/// Queues a message for the renderer, encoded.
fn send(message: &Message) {
    let began = Instant::now();
    let bytes = wire::encode(message);
    let mut link = link();
    link.sent.messages += 1;
    link.sent.bytes += bytes.len();
    link.sent.encode_ms += began.elapsed().as_secs_f64() * 1_000.0;
    link.queue.push_back(bytes);
}

/// Hands the renderer the anchors of a presentation report that changed
/// them: it follows at once, without a product call.
pub(crate) fn follow_anchors(anchors: &render_host_contracts::RendererViewportAnchors) {
    if link().attached {
        send(&Message::ViewportAnchors(anchors.clone()));
    }
}

/// Gives the renderer the player's video options as a change left them.
pub(crate) fn follow_player_settings(player: RendererSettingsOverrides) {
    send(&Message::PlayerSettings(player));
}

/// The renderer's settings as it last reported them.
pub(crate) fn settings() -> Option<RendererSettingsReadout> {
    link().settings
}

/// Debug commands only a desktop host answers: its outputs' inspection,
/// frame readings, gallery and scene snapshot, and its window page's.
/// The desktop names them in product-host's debug catalog (the `with_*`
/// sections of `model.rs`) and answers them in csharp-product-runtime's
/// `execute_output_debug`; a name added there belongs here too, or a page
/// answers it with the product's "unknown command" instead of this.
const DESKTOP_DEBUG_COMMANDS: &[&str] = &[
    "engine.inspect.collision",
    "engine.inspect.landmarks",
    "engine.inspect.overlay",
    "engine.inspect.target",
    "engine.inspect.view",
    "engine.renderer.camera",
    "engine.renderer.drawing",
    "engine.renderer.frame",
    "engine.renderer.gallery",
    "engine.renderer.snapshot",
    "engine.ui.dom",
    "engine.ui.eval",
];

/// A product's outputs in a browser: the renderer module beside this one and
/// the sound module in the page's sound worker, when the page has attached
/// them.
#[derive(Default)]
pub struct WebOutputs {
    audio: Option<AudioOutput<SoundModule>>,
    acoustics_refused: bool,
}

impl RuntimeOutputs for WebOutputs {
    fn attach(&mut self, services: &mut EngineServiceSet) {
        report(services);
        self.audio = sound::attached().then(|| AudioOutput::new(SoundModule::default()));
    }

    fn report_audio(
        &mut self,
        services: &mut EngineServiceSet,
    ) -> Result<(), CsharpProductRuntimeError> {
        match &mut self.audio {
            Some(audio) => audio.report(services),
            None => Ok(()),
        }
    }

    fn take_played_audio(&self, outputs: &mut [RuntimePublication]) {
        if self.audio.is_some() {
            take_audio_ops(outputs);
        }
    }

    fn realize_audio(
        &mut self,
        services: &EngineServiceSet,
        outputs: &mut Vec<RuntimePublication>,
    ) {
        if let Some(audio) = &mut self.audio {
            audio.realize(services, outputs);
            // The world's geometry is heard through ways a thread finds, and
            // no thread starts here.
            if services.audio_acoustic_space().is_some() && !self.acoustics_refused {
                self.acoustics_refused = true;
                eprintln!(
                    "rusty: sound is not heard through the world's geometry here (no thread \
                     can start to find its ways); it plays without occlusion or reverb"
                );
            }
        }
    }

    fn rebaseline_audio(&mut self, services: &EngineServiceSet) {
        if let Some(audio) = &mut self.audio {
            audio.rebaseline(services);
        }
    }

    fn follow_world_audio(&mut self, time: WorldTime, services: &EngineServiceSet) {
        if let Some(audio) = &mut self.audio {
            audio.follow_world(time, services);
        }
    }

    fn silence_audio(&mut self) {
        if let Some(audio) = &mut self.audio {
            audio.silence();
        }
    }

    fn report_frames(&mut self, services: &mut EngineServiceSet) {
        report(services);
    }

    /// The commands a desktop host's outputs answer (`csharp-product-runtime`)
    /// and its window page (`product-host`) say that they are answered there,
    /// rather than reaching the product as unknown.
    fn execute_debug(
        _runtime: &mut CsharpProductRuntime<Self>,
        command: &str,
    ) -> Option<Result<ProductHostRuntimeReceipt<ProductHostDebugResult>, ProductHostRuntimeError>>
    {
        let name = command.split_whitespace().next()?;
        DESKTOP_DEBUG_COMMANDS.contains(&name).then(|| {
            Ok(ProductHostRuntimeReceipt::new(
                ProductHostDebugResult::new(
                    false,
                    format!(
                        "{name} is answered by a desktop host: a browser page has no inspection \
                         views, frame captures or scene snapshots, and its UI is this page"
                    ),
                ),
                Vec::new(),
            ))
        })
    }

    fn realize_frames(
        &mut self,
        services: &EngineServiceSet,
        outputs: &mut Vec<RuntimePublication>,
        simulation: Simulation,
    ) {
        if !link().attached {
            return;
        }
        let mut changes = Vec::new();
        outputs.retain_mut(|publication| match change(publication) {
            Some(change) => {
                changes.push(change);
                false
            }
            None => true,
        });
        send(&Message::Call(committed_call(
            services, changes, simulation,
        )));
    }

    fn rebaseline_frames(
        &mut self,
        services: &EngineServiceSet,
        baseline: &[RuntimePublication],
        simulation: Simulation,
    ) {
        let changes = baseline
            .iter()
            .filter_map(|publication| change(&mut publication.clone()))
            .collect();
        send(&Message::Rebaseline(committed_call(
            services, changes, simulation,
        )));
        link().sent.rebaselines += 1;
    }

    fn draws(&self) -> bool {
        link().attached
    }

    fn follow_simulation(&self, simulation: Simulation) {
        let told = {
            let mut link = link();
            let told = (simulation.held, simulation.step);
            link.attached && std::mem::replace(&mut link.simulation, told) != told
        };
        if told {
            send(&Message::Simulation {
                held: simulation.held,
                step: simulation.step,
            });
        }
    }
}

/// A renderer change a publication carries, taken out of it.
fn change(publication: &mut RuntimePublication) -> Option<Change> {
    match publication {
        RuntimePublication::Frame(frame) => Some(Change::Frame(std::mem::take(frame))),
        RuntimePublication::Presentation(frame) => {
            Some(Change::Presentation(std::mem::take(frame)))
        }
        RuntimePublication::ViewComposition(composition) => {
            Some(Change::ViewComposition(composition.clone()))
        }
        _ => None,
    }
}

/// A call's renderer changes with the state the call left, and its
/// resources held as the call left them.
fn committed_call(
    services: &EngineServiceSet,
    changes: Vec<Change>,
    simulation: Simulation,
) -> wire::Call {
    let resources = services.held_renderer_resources();
    let mut link = link();
    for change in &changes {
        match change {
            Change::Frame(_) => link.sent.frames += 1,
            Change::Presentation(_) => link.sent.presentations += 1,
            Change::ViewComposition(_) => link.sent.view_compositions += 1,
        }
    }
    link.simulation = (simulation.held, simulation.step);
    let held = link.next_held;
    link.next_held = held.wrapping_add(1);
    link.held.insert(held, resources);
    wire::Call {
        resources: held,
        changes,
        entities: services.entity_world_positions().into_iter().collect(),
        state: wire::State {
            elapsed_seconds: services.presentation_elapsed_seconds(),
            world_revision: services
                .renderer_publication_frontiers()
                .first()
                .map_or(0, |(_, revision)| *revision),
            step: simulation.step,
            held: simulation.held,
            lead: simulation.lead.map(Into::into),
            preparation_batch: services.preparation_batch(),
        },
    }
}

/// Takes in what the renderer reported since the last call.
fn report(services: &mut EngineServiceSet) {
    let reports = std::mem::take(&mut link().reports);
    for report in reports {
        if let Some(settings) = report.settings {
            services.ingest_renderer_settings(native_settings_readout(&settings, Display::Page));
        }
        if let Some(preparation) = report.preparation {
            services.ingest_renderer_preparation(Some(RendererPreparation {
                completed_batch: preparation.completed_batch,
                pending: preparation.pending,
                failed: preparation.failed,
            }));
        }
        let facts: Vec<_> = report
            .mesh_inspections
            .iter()
            .map(|fact| AnimationRealizationFact::MeshInspection {
                object_id: fact.object_id,
                generation: fact.generation,
                request: fact.request,
                bounds_min: fact.bounds.map_or([0.0; 3], |(min, _)| min),
                bounds_max: fact.bounds.map_or([0.0; 3], |(_, max)| max),
                has_bounds: fact.bounds.is_some(),
                voxel_normal_meshes: 0,
            })
            .collect();
        for chunk in facts.chunks(MAX_FACTS_PER_REPORT) {
            services.ingest_animation_realization_feedback(false, 0, chunk.iter().cloned());
        }
    }
}

/// The next message for the renderer, readable until the next call; 0 when
/// there is none.
///
/// # Safety
/// `bytes` and `len` are writable.
#[no_mangle]
pub unsafe extern "C" fn rusty_web_renderer_take(bytes: *mut *const u8, len: *mut usize) -> i32 {
    let mut link = link();
    let Some(message) = link.queue.pop_front() else {
        return 0;
    };
    link.taken = message;
    unsafe {
        *bytes = link.taken.as_ptr();
        *len = link.taken.len();
    }
    1
}

/// A resource's bytes by identity, as the call numbered `held` left them:
/// readable until that call is released. 0 when the call holds none by that
/// name.
///
/// # Safety
/// `identity` is `identity_len` readable bytes; `bytes` and `len` are
/// writable.
#[no_mangle]
pub unsafe extern "C" fn rusty_web_renderer_resource(
    held: u32,
    identity: *const u8,
    identity_len: usize,
    bytes: *mut *const u8,
    len: *mut usize,
) -> i32 {
    let identity = unsafe { std::slice::from_raw_parts(identity, identity_len) };
    let link = link();
    let found = std::str::from_utf8(identity)
        .ok()
        .and_then(|identity| link.held.get(&held)?.get(identity));
    match found {
        Some(found) => {
            let found: &[u8] = found.as_ref();
            unsafe {
                *bytes = found.as_ptr();
                *len = found.len();
            }
            1
        }
        None => 0,
    }
}

/// The renderer has applied the call numbered `held`.
#[no_mangle]
pub extern "C" fn rusty_web_renderer_release(held: u32) {
    link().held.remove(&held);
}

/// What the renderer observed (a `rusty_web_wire::Report`); none when
/// `len` is 0. The first call attaches the renderer, and belongs before the
/// product starts.
///
/// # Safety
/// `bytes` is `len` readable bytes.
#[no_mangle]
pub unsafe extern "C" fn rusty_web_renderer_report(bytes: *const u8, len: usize) -> i32 {
    let mut link = link();
    link.attached = true;
    if len == 0 {
        return 1;
    }
    match wire::decode::<wire::Report>(unsafe { std::slice::from_raw_parts(bytes, len) }) {
        Ok(report) => {
            link.settings = report.settings.or(link.settings);
            link.reports.push(report);
            1
        }
        Err(_) => 0,
    }
}
