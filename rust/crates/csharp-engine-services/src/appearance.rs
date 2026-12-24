mod animated_meshes;
mod animation_controllers;
mod animation_instances;
mod animation_pose;
mod billboards;
mod characters;
mod deformed;
mod ghost_plates;
mod holds;
mod lights;
mod materials;
mod model_surface;
mod overlays;
mod particles;
mod parts_rigs;
mod presentation_diagnostics;
mod resources;
mod snapshots;
mod sprite_playback;
mod sprites;
mod static_meshes;
#[cfg(test)]
mod test_counts;
#[cfg(test)]
pub(super) mod tests;
#[cfg(test)]
#[path = "tween_tests.rs"]
mod tween_tests;
mod view_resources;

pub(crate) use animation_pose::evaluate_poses;
pub(crate) use animation_pose::RagdollSource;
#[cfg(test)]
pub(crate) use animation_pose::{
    character_for_test, controls_for_test, cuts_for_test, end_call_posed, place_character_for_test,
    ragdoll_layer_for_test, release_appearance_for_test,
};
pub(crate) use characters::api as characters_api;
#[cfg(test)]
pub(crate) use characters::tests::{characters_content_for_test, portrait_for_test};
pub(crate) use deformed::DeformedShape;
#[cfg(test)]
pub(crate) use deformed::{material_for_test, show_for_test};
pub(crate) use parts_rigs::api as parts_rigs_api;

pub(crate) use animation_instances::destroy_animation_instance;
pub use animation_instances::AnimationRealizationFact;
pub use ghost_plates::GhostPlateRealizationFact;
pub(crate) use holds::{destroy_appearance, warn_released_in_use};
pub(crate) use lights::{
    create_light, destroy_light, native_light_descriptor, read_light, replace_light, update_light,
};
pub(crate) use materials::{
    create_authored_material, create_material, create_terrain_layer_material, destroy_material,
    replace_material, update_material,
};
pub(crate) use overlays::{publish_overlay_set, read_landmarks};
pub use overlays::{LandmarkPairDrawn, LandmarkPairReport, LandmarkSetReport};
pub(crate) use presentation_diagnostics::read_presentation;
pub(crate) use resources::{
    destroy_render_resource, open_render_resource, open_render_resource_from_content,
    read_resource_preparation, read_texture_info,
};
pub(crate) use snapshots::{draws_anew, publish_appearance_changes, publish_appearance_snapshot};
pub(crate) use sprite_playback::{
    advance_sprite_playback, control_sprite_playback, create_sprite_playback,
    destroy_sprite_playback, read_sprite_playback, sample_sprite_playback,
    select_sprite_playback_frame,
};
pub(crate) use sprites::{
    create_sprite_appearance, create_sprite_atlas, create_sprite_batch, create_sprite_from_atlas,
    destroy_sprite_atlas, read_sprite, set_sprite_emission, set_sprite_frame, set_sprite_viewport,
};
pub(crate) use static_meshes::{
    create_mesh_appearance, create_primitive_appearance, create_static_mesh_appearance,
    create_static_mesh_from_content_appearance, create_static_mesh_from_content_reference,
    destroy_mesh_resource, update_static_mesh_material_factors, update_static_mesh_materials,
};
#[cfg(test)]
pub(crate) use test_counts::{
    GRAPHICS_SNAPSHOT_READS, MEDIA_SNAPSHOT_READS, MODEL_SURFACE_BUILDS, RESOURCE_INVENTORY_READS,
};

use crate::composition::{borrowed_slice, borrowed_utf8, CsharpEngineServicesError};
use crate::diagnostics::warn_on_admission;
use crate::operation_diagnostics::serve;
use crate::render_resources::{
    CsharpRenderResource, CsharpRenderResourceKind, GeneratedMeshes, RenderResourceImports,
    RenderResourceRegistry,
};
use csharp_engine_abi::*;
use render_model::*;
use render_presentation::{
    BillboardHandle, BillboardProjectionOp, BillboardProjector, GhostPlateProjectionOp,
    GhostPlateProjector, ParticleEmitterHandle, ParticleProjectionOp, ParticleProjector,
    PresentationFrameDiff, PresentationOp, PresentationOpMeta,
};
use render_projection::{
    Appearance, MissingReference, RuntimeAppearanceCatalog, RuntimeAppearanceProjector,
    RuntimeLightFact,
};
use runtime_diagnostics::RuntimeDiagnosticsSink;
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet, VecDeque},
    ffi::c_void,
    sync::Arc,
};

use animated_meshes::{
    associate_animation_clip_pack, associate_animation_clip_pack_by_joint_names,
    create_animated_mesh_appearance, destroy_animated_mesh_appearance,
    fit_animation_clip_translation, mesh_clip_ids, mesh_clips, open_animated_mesh,
    open_animated_mesh_from_content, open_animation_clip_pack,
    open_animation_clip_pack_from_content, read_animated_mesh_info, read_animation_clips,
    update_animated_mesh_material_factors, update_animated_mesh_materials,
};
use animation_controllers::{
    create_animation_controller, create_animation_graph, define_animation_condition,
    define_animation_parameter, define_animation_state, define_animation_transition,
    destroy_animation_controller, destroy_animation_graph, fire_animation_trigger,
    read_animation_controller, set_animation_bool, set_animation_float, tick_animation,
    AnimationController, AnimationGraphBuilder, AnimationTransitionRef,
};
use animation_instances::{
    create_animation_instance, feedback_text, instance_mesh, read_animation,
    read_animation_realization, replace_animation_instance, set_animation_playback,
    set_instance_parameter, set_mesh_inspection, set_splat_appearance, set_splat_color_set,
    set_splat_group_tint, AnimationInstance, AnimationInstances,
};
use ghost_plates::RuntimeGhostPlatePresentation;
use holds::{
    appearance_identity, count_user, release_unshown_appearances, resource_live_owner,
    HeldResources, Holder,
};
use materials::{
    mesh_material_parameters, reap_retired_character_materials, render_material,
    retain_texture_descriptor, shader_keywords, MESH_FACTORS_PERCEIVED,
};
use presentation_diagnostics::{DiagnosticDomain, StoredPresentationDiagnostic};
use resources::{release_unowned_internal_resources, resource_set};
use snapshots::{instance_target, product_transform};
use sprite_playback::RuntimeSpritePlayback;
use sprites::{
    native_vec2, sprite_instance_descriptor, sprite_texture_descriptor, RuntimeSpriteAtlas,
};
#[cfg(test)]
use test_counts::{CHARACTER_BODY_BUILDS, GARMENTS_DYED};

/// What a request's checks perceived and went on past, each with the code
/// its one warning carries.
type Perceived = Vec<(&'static str, String)>;

impl RuntimeAppearanceState {
    pub(crate) fn output_object_handle(
        &self,
        id: u64,
    ) -> Result<RenderHandle, CsharpEngineServicesError> {
        self.projector.object_handle(id).ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_RENDER_OUTPUT_SOURCE",
                "output source object is absent from the retained appearance snapshot",
            )
        })
    }
}

/// The retained graphics state.
pub(crate) struct RuntimeAppearanceState {
    pub(crate) projector: RuntimeAppearanceProjector,
    /// The latest batch of deferred textures and meshes: one per call that
    /// opens any (`NativeResourcePreparationReadout`).
    pub(crate) preparation_batch: u64,
    appearances: BTreeMap<u64, String>,
    /// Appearances released while published objects showed them, with
    /// their identity and value: what they draw stays held, joints and all,
    /// until no object shows them (`release_unshown_appearances`).
    shown_released: BTreeMap<u64, (String, Option<Arc<Appearance>>)>,
    next_appearance: u64,
    pub(crate) generated_meshes: GeneratedMeshes,
    mesh_appearances: BTreeMap<u64, u64>,
    /// Appearances drawing each mesh resource, with how many.
    mesh_resource_appearances: BTreeMap<u64, u32>,
    lights: BTreeMap<u64, RuntimeLightFact>,
    /// The live light owning each logical light id.
    light_owners: BTreeMap<u64, u64>,
    /// Live lights whose parent object is not in the published scene: they
    /// are not projected and show once a snapshot publishes the parent.
    pending_lights: BTreeSet<u64>,
    /// Live lights by parent object.
    parented_lights: BTreeMap<u64, BTreeSet<u64>>,
    next_light: u64,
    materials: BTreeMap<u64, String>,
    appearance_materials: BTreeMap<u64, BTreeSet<u64>>,
    /// Appearances binding each material, by material handle, with how many.
    material_appearances: BTreeMap<u64, u32>,
    next_material: u64,
    pub(crate) render_resources: RenderResourceRegistry,
    /// Direct users hold exact resource handles, never projector catalog entries.
    appearance_resources: HeldResources,
    material_resources: HeldResources,
    sprite_atlas_resources: HeldResources,
    animation_graph_resources: HeldResources,
    animation_clip_pack_resources: HeldResources,
    billboard_resources: HeldResources,
    emitter_resources: HeldResources,
    parts_rig_resources: HeldResources,
    /// The garment textures each character body holds for the soft garments
    /// it handed over, so a material can draw them after the bundle closes.
    character_body_resources: HeldResources,
    sprite_atlases: BTreeMap<u64, RuntimeSpriteAtlas>,
    sprite_atlas_appearances: BTreeMap<u64, BTreeSet<u64>>,
    sprite_appearance_atlases: BTreeMap<u64, u64>,
    next_sprite_atlas: u64,
    sprite_playbacks: BTreeMap<u64, RuntimeSpritePlayback>,
    sprite_playbacks_by_atlas: BTreeMap<u64, BTreeSet<u64>>,
    sprite_playbacks_by_appearance: BTreeMap<u64, BTreeSet<u64>>,
    /// Static-mesh appearances voxel scatters grow, with how many do.
    scatter_appearances: BTreeMap<u64, u32>,
    /// Heightfields drawing with each material, by material handle: a
    /// material a heightfield draws with is not disposed under it.
    engine_surface_materials: BTreeMap<u64, u32>,
    next_sprite_playback: u64,
    animated_appearances: BTreeMap<u64, u64>,
    /// Materials an animated mesh's embedded slots take when an appearance
    /// of it is created, by resource handle: a parahuman body's wardrobe
    /// slots take its bundle's piece materials.
    animated_default_materials: BTreeMap<u64, Vec<(u16, u64)>>,
    /// Each open character bundle's shared skin & piece materials.
    character_materials: BTreeMap<characters::CharacterMaterialKey, u64>,
    /// Character materials whose bundle closed while appearances still wore
    /// them; reaped automatically once their last appearance is disposed.
    retired_character_materials: BTreeSet<u64>,
    /// Each open character bundle's staged wardrobe piece texture resource
    /// handle, keyed by `(bundle, piece_index, dye_tint_srgb)` so identical
    /// shadow-preserving dye tints share one GPU texture across crowds.
    character_piece_textures: BTreeMap<(u64, usize, Option<[u8; 3]>), u64>,
    /// Each open character bundle's staged garment texture resource handle,
    /// keyed by `(bundle, garment_index, dye_tint_srgb)` so identical
    /// shadow-preserving dye tints share one GPU texture across crowds.
    character_garment_textures: BTreeMap<(u64, usize, Option<[u8; 3]>), u64>,
    /// Built character bodies, by mesh handle.
    character_bodies: BTreeMap<u64, characters::CharacterBodyState>,
    animation_instances: AnimationInstances,
    /// What each animated render node plays, and its pose as the Engine
    /// last evaluated it for every realizer.
    pub(crate) poses: ::animation_pose::AnimatedScene,
    /// The parts rigs the Engine poses, and their players.
    pub(crate) parts_rigs: parts_rigs::PartsRigScene,
    /// The animation instance on each product object.
    animation_objects: BTreeMap<u64, u64>,
    /// Animation instances on each appearance, with how many.
    appearance_animation_instances: BTreeMap<u64, u32>,
    animation_graphs: BTreeMap<u64, AnimationGraphBuilder>,
    animation_transitions: BTreeMap<u64, AnimationTransitionRef>,
    animation_controllers: BTreeMap<u64, AnimationController>,
    next_animation_instance: u64,
    next_animation_graph: u64,
    next_animation_transition: u64,
    next_animation_controller: u64,
    billboard_projector: BillboardProjector,
    particle_projector: ParticleProjector,
    billboards: BTreeMap<u64, BillboardHandle>,
    emitters: BTreeMap<u64, ParticleEmitterHandle>,
    ghost_plate_projector: GhostPlateProjector,
    ghost_plates: BTreeMap<u64, RuntimeGhostPlatePresentation>,
    /// Ghost plates shutdown retired; the product's destroy still succeeds.
    retired_ghost_plates: BTreeSet<u64>,
    next_ghost_plate: u64,
    pub(crate) tweens: crate::tween::RuntimeTweens,
}

/// The retained appearance state with what the open call publishes.
pub(crate) struct RuntimeAppearanceCall {
    pub(crate) state: RuntimeAppearanceState,
    admitted_update: Option<NativeProductUpdateFacts>,
    /// The retained resources changed outside an object publication (a
    /// release, a deferred admission): they are reconciled, and their
    /// definitions and releases published, when the call ends.
    pub(crate) reconcile_resources: bool,
    pub(crate) release_error: Option<CsharpEngineServicesError>,
    /// Typed renderer realization work in the order the C# product invoked the
    /// owning appearance APIs. This remains call-local: it is not a general
    /// output transport and only represents this service family's existing
    /// renderer and presentation outputs.
    pub(crate) outputs: Vec<RuntimeAppearanceCallOutput>,
    /// Presentation frames emitted in this call; their sequence numbers.
    presentation_frames: u32,
    /// The presentation timeline at the call's start, which its outputs
    /// take effect at, and at its end, which its poses are evaluated at.
    clock: (f64, f64),
    /// Unscaled host seconds the call advances presentation by, whatever
    /// the gameplay rate and while gameplay time is held: an update's or
    /// the Engine's tween call's `TweenTime::host_seconds`, none otherwise.
    /// Portraits play by it.
    host_seconds: f64,
    /// This call opened a deferred resource or published a new object:
    /// `state.preparation_batch` is its.
    preparation_batched: bool,
}

impl RuntimeAppearanceCall {
    fn new(state: RuntimeAppearanceState) -> Self {
        Self {
            state,
            admitted_update: None,
            reconcile_resources: false,
            release_error: None,
            outputs: Vec::new(),
            presentation_frames: 0,
            clock: (0.0, 0.0),
            host_seconds: 0.0,
            preparation_batched: false,
        }
    }

    /// This call's work the renderer prepares on its workers forms its
    /// preparation batch.
    pub(crate) fn join_preparation_batch(&mut self) {
        if !self.preparation_batched {
            self.preparation_batched = true;
            self.state.preparation_batch += 1;
        }
    }
}

#[derive(Clone)]
pub(crate) enum RuntimeAppearanceCallOutput {
    Frame(render_model::RenderFrameDiff),
    Presentation(PresentationFrameDiff),
}

/// Engine-owned appearance admission and retained projection for trusted C# products.
/// `Create` selects the immutable resources the renderer reads. A product call changes the
/// retained state in place, and what it publishes is collected until the call settles.
pub(crate) struct RuntimeAppearanceBridge {
    /// The retained state, and what the open call makes of it.
    pub(crate) call: RuntimeAppearanceCall,
    imports: RenderResourceImports,
    /// Parahuman character bundles the product opened (`Characters`).
    characters: characters::CharacterLibrary,
    /// Backing of the latest borrowed appearance result.
    pub(crate) borrowed: crate::operation_diagnostics::BorrowedResult,
    content: Option<*const crate::content::RuntimeContentBridge>,
    camera_view: Option<*mut crate::camera_view::RuntimeCameraViewBridge>,
    presentation_diagnostics: Vec<StoredPresentationDiagnostic>,
    ghost_plate_realization: BTreeMap<u64, GhostPlateRealizationFact>,
    /// Each fact with the id it was given when it arrived.
    animation_realization_facts: VecDeque<(u64, AnimationRealizationFact)>,
    next_animation_fact_id: u64,
    animation_realization_evicted: u64,
    /// The overlay sets' landmark pairs as the renderer last measured them,
    /// and the step the measured scene showed.
    landmarks: (u64, BTreeMap<String, LandmarkSetReport>),
    authored_content: Option<*const crate::authored_content::RuntimeAuthoredContentBridge>,
    diagnostics_sink: Option<RuntimeDiagnosticsSink>,
    reported_recoverable_codes: BTreeSet<&'static str>,
    pub(crate) request_warnings: crate::diagnostics::RequestWarnings,
    /// The world time tweens last saw owed toward the next step.
    tween_owed_seconds: f64,
    /// The presentation timeline when the next call starts, and how far that
    /// call advances it (`set_presentation_clock`).
    presentation_clock: (f64, f64),
    /// How far the renderer's deferred preparation is, as it last reported;
    /// `None` while no renderer reports, when nothing waits for one.
    pub(crate) renderer_preparation: Option<crate::RendererPreparation>,
    /// Deferred mesh partitions being cut on workers.
    pub(crate) partition_cuts: Vec<crate::render_resources::PartitionCut>,
    /// Deferred mesh partitions whose cut failed.
    pub(crate) failed_partition_cuts: u64,
    /// Deferred meshes the Engine makes of others, on workers.
    pub(crate) mesh_makings: crate::render_resources::MeshMakings,
}

impl RuntimeAppearanceBridge {
    /// A bridge over content of its own, which lives as long as the process.
    #[cfg(test)]
    pub(crate) fn over_content(
        catalog: RuntimeAppearanceCatalog,
        content: impl Into<crate::StagedContent>,
    ) -> Self {
        let mut bridge = Self::new(catalog);
        bridge.bind_content(Box::leak(Box::new(
            crate::content::RuntimeContentBridge::new(content),
        )));
        bridge
    }

    pub(crate) fn new(catalog: RuntimeAppearanceCatalog) -> Self {
        let state = RuntimeAppearanceState {
            projector: RuntimeAppearanceProjector::new(catalog),
            preparation_batch: 0,
            appearances: BTreeMap::new(),
            next_appearance: 1,
            generated_meshes: GeneratedMeshes::default(),
            mesh_appearances: BTreeMap::new(),
            mesh_resource_appearances: BTreeMap::new(),
            lights: BTreeMap::new(),
            light_owners: BTreeMap::new(),
            pending_lights: BTreeSet::new(),
            parented_lights: BTreeMap::new(),
            next_light: 1,
            materials: BTreeMap::new(),
            appearance_materials: BTreeMap::new(),
            material_appearances: BTreeMap::new(),
            next_material: 1,
            render_resources: RenderResourceRegistry::default(),
            appearance_resources: HeldResources::default(),
            material_resources: HeldResources::default(),
            sprite_atlas_resources: HeldResources::default(),
            animation_graph_resources: HeldResources::default(),
            animation_clip_pack_resources: HeldResources::default(),
            billboard_resources: HeldResources::default(),
            emitter_resources: HeldResources::default(),
            parts_rig_resources: HeldResources::default(),
            character_body_resources: HeldResources::default(),
            sprite_atlases: BTreeMap::new(),
            sprite_atlas_appearances: BTreeMap::new(),
            sprite_appearance_atlases: BTreeMap::new(),
            next_sprite_atlas: 1,
            sprite_playbacks: BTreeMap::new(),
            sprite_playbacks_by_atlas: BTreeMap::new(),
            sprite_playbacks_by_appearance: BTreeMap::new(),
            scatter_appearances: BTreeMap::new(),
            shown_released: BTreeMap::new(),
            engine_surface_materials: BTreeMap::new(),
            next_sprite_playback: 1,
            animated_appearances: BTreeMap::new(),
            animated_default_materials: BTreeMap::new(),
            character_materials: BTreeMap::new(),
            retired_character_materials: BTreeSet::new(),
            character_piece_textures: BTreeMap::new(),
            character_garment_textures: BTreeMap::new(),
            character_bodies: BTreeMap::new(),
            animation_instances: AnimationInstances::default(),
            poses: Default::default(),
            parts_rigs: Default::default(),
            animation_objects: BTreeMap::new(),
            appearance_animation_instances: BTreeMap::new(),
            animation_graphs: BTreeMap::new(),
            animation_transitions: BTreeMap::new(),
            animation_controllers: BTreeMap::new(),
            next_animation_instance: 1,
            next_animation_graph: 1,
            next_animation_transition: 1,
            next_animation_controller: 1,
            billboard_projector: BillboardProjector::default(),
            particle_projector: ParticleProjector::default(),
            billboards: BTreeMap::new(),
            emitters: BTreeMap::new(),
            ghost_plate_projector: GhostPlateProjector::default(),
            ghost_plates: BTreeMap::new(),
            retired_ghost_plates: BTreeSet::new(),
            next_ghost_plate: 1,
            tweens: Default::default(),
        };
        Self {
            call: RuntimeAppearanceCall::new(state),
            imports: RenderResourceImports::default(),
            characters: Default::default(),
            borrowed: Default::default(),
            content: None,
            camera_view: None,
            presentation_diagnostics: Vec::new(),
            ghost_plate_realization: BTreeMap::new(),
            animation_realization_facts: VecDeque::new(),
            next_animation_fact_id: 1,
            animation_realization_evicted: 0,
            landmarks: (0, BTreeMap::new()),
            authored_content: None,
            diagnostics_sink: None,
            reported_recoverable_codes: BTreeSet::new(),
            request_warnings: Default::default(),
            tween_owed_seconds: 0.0,
            presentation_clock: (0.0, 0.0),
            renderer_preparation: None,
            partition_cuts: Vec::new(),
            failed_partition_cuts: 0,
            mesh_makings: Default::default(),
        }
    }

    pub(crate) fn bind_content(&mut self, content: &crate::content::RuntimeContentBridge) {
        self.content = Some(content);
    }

    pub(crate) fn bind_camera_view(
        &mut self,
        camera_view: &mut crate::camera_view::RuntimeCameraViewBridge,
    ) {
        // The composed service set owns this boxed bridge for Appearance's lifetime.
        self.camera_view = Some(camera_view);
    }

    fn content_reference(
        &self,
        reference: NativeContentReferenceHandle,
    ) -> Result<crate::content::RetainedContent, CsharpEngineServicesError> {
        // EngineServiceSet keeps the boxed content bridge alive and immobile.
        self.content
            .and_then(|content| unsafe { &*content }.retained_content(reference))
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_RENDER_CONTENT_REFERENCE",
                    "renderer content reference is not live",
                )
            })
    }

    pub(crate) fn content_path(
        &self,
        path: &str,
    ) -> Result<crate::content::RetainedContent, CsharpEngineServicesError> {
        self.content
            .and_then(|content| unsafe { &*content }.retained_path(path))
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_RENDER_RESOURCE_UNKNOWN",
                    format!("product content has no renderer resource `{path}`"),
                )
            })
    }

    pub(crate) fn bind_authored_content(
        &mut self,
        authored_content: &crate::authored_content::RuntimeAuthoredContentBridge,
    ) {
        self.authored_content = Some(authored_content);
    }

    pub(crate) fn bind_diagnostics_sink(&mut self, sink: RuntimeDiagnosticsSink) {
        self.imports.bind_diagnostics(sink.clone());
        self.request_warnings.bind(sink.clone());
        self.diagnostics_sink = Some(sink);
    }

    #[cfg(test)]
    pub(crate) fn begin_call(&mut self) {
        self.begin_call_with_update(None, None);
    }

    #[cfg(test)]
    pub(crate) fn begin_update_call(&mut self, facts: NativeProductUpdateFacts) {
        self.begin_call_with_update(
            Some(facts),
            Some(crate::tween::TweenTime::of_update(&facts)),
        );
    }

    pub(crate) fn tweens_playing(&self) -> bool {
        crate::tween::playing(&self.call.state)
    }

    /// The presentation timeline the next call starts at and how far it
    /// advances it, as the composition admits it.
    pub(crate) fn set_presentation_clock(&mut self, start: f64, advance: f64) {
        self.presentation_clock = (start, start + advance);
    }

    /// Begins a call; with a `clock` (an update, or the Engine's own tween
    /// call) its tweens advance first.
    pub(crate) fn begin_call_with_update(
        &mut self,
        admitted_update: Option<NativeProductUpdateFacts>,
        clock: Option<crate::tween::TweenTime>,
    ) {
        let call = &mut self.call;
        call.admitted_update = admitted_update;
        call.reconcile_resources = false;
        call.release_error = None;
        call.outputs.clear();
        call.presentation_frames = 0;
        call.clock = self.presentation_clock;
        call.preparation_batched = false;
        call.host_seconds = clock.map_or(0.0, |clock| clock.host_seconds);
        let state = &mut call.state;
        state.render_resources.begin_call();
        if let Some(clock) = clock {
            let admitted_seconds = admitted_update.as_ref().map_or(0.0, |facts| {
                facts.fixed_delta_seconds * f64::from(facts.admitted_step_count)
            });
            let dropped = crate::tween::advance(
                state,
                &mut self.tween_owed_seconds,
                admitted_seconds,
                clock,
                admitted_update.is_some(),
            );
            if dropped {
                self.request_warnings.warn("CSHARP_TWEEN_DEFINITION", || {
                    format!(
                        "a tween crossed more than {} iterations in one advance: only the last {} report their markers",
                        render_presentation::MAX_CROSSED_ITERATIONS,
                        render_presentation::MAX_CROSSED_ITERATIONS
                    )
                });
            }
        }
        if admitted_update.is_some() {
            parts_rigs::begin_update(state);
        }
        self.take_in_partition_cuts();
        self.take_in_made_meshes();
        self.take_in_character_bodies();
    }

    /// Makes the open call fail its end-of-call settlement, as a deferred
    /// resource-release failure does.
    #[cfg(test)]
    pub(crate) fn fail_settlement_for_test(&mut self) {
        self.call.release_error = Some(CsharpEngineServicesError::new(
            "CSHARP_RESOURCE_RELEASE",
            "injected settlement failure",
        ));
    }

    /// Settles the open call: the renderer releases for resources it let go
    /// of, its tweens and its poses. A release failure is kept on the call.
    pub(crate) fn settle_call(&mut self) {
        // A resource its product released while still held goes with the
        // call that lets go of its last holder.
        let unowned = release_unowned_internal_resources(&mut self.call.state);
        if std::mem::take(&mut self.call.reconcile_resources) || unowned {
            if let Err(error) = self.reconcile_resources_now() {
                self.call.release_error = Some(error);
            }
        }
        // After every other write of the call, so tweens show over them.
        if let Err(error) = crate::tween::settle(&mut self.call) {
            self.call.release_error.get_or_insert(error);
        }
        animation_pose::settle_poses(&mut self.call);
    }

    /// Warns of what the settled call named and does not hold.
    pub(crate) fn warn_missing_references(&mut self) {
        // What the call's projections named and did not hold draws the
        // renderer's fallback. A refused projection dropped its own notes.
        let (joints, missing): (Vec<_>, Vec<_>) = self
            .call
            .state
            .projector
            .take_missing_references()
            .into_iter()
            .partition(|missing| matches!(missing, MissingReference::Joint { .. }));
        // An object following a joint its parent does not have hangs at the
        // parent's origin.
        if let Some(joint) = joints.first() {
            self.request_warnings
                .warn("CSHARP_JOINT_ATTACHMENT", || joint.to_string());
        }
        if let (false, Some(sink)) = (missing.is_empty(), self.diagnostics_sink.as_ref()) {
            // One event per call, since a warning is a flushed write.
            let names = missing.iter().map(ToString::to_string).collect::<Vec<_>>();
            // A warning must not fail the call it describes.
            let _ = sink.publish(runtime_diagnostics::RuntimeDiagnosticEvent::new(
                runtime_diagnostics::RuntimeDiagnosticSeverity::Warning,
                runtime_diagnostics::RuntimeDiagnosticDisposition::Accepted,
                "appearance",
                "CSHARP_APPEARANCE_MISSING_REFERENCE",
                names.join("; "),
            ));
        }
    }

    /// Ends the open call.
    #[cfg(test)]
    pub(crate) fn end_call(&mut self) {
        self.settle_call();
        self.warn_missing_references();
    }

    /// Reconstructs retained non-graphics presentation state for a fresh
    /// realization. Ordinary appearance `RenderFrameDiff` state belongs to
    /// the canonical graphics world and is intentionally not regenerated
    /// here, preserving its stable renderer identities.
    ///
    /// The result contains only retained creates. Direct particle emissions
    /// and animation realization events are historical signals and are
    /// deliberately excluded.
    pub(crate) fn snapshot_presentation(&self) -> Vec<PresentationFrameDiff> {
        Self::snapshot_presentation_state(&self.call.state)
    }

    fn snapshot_presentation_state(state: &RuntimeAppearanceState) -> Vec<PresentationFrameDiff> {
        #[cfg(test)]
        GRAPHICS_SNAPSHOT_READS.with(|count| count.set(count.get() + 1));
        let mut ops = Vec::new();
        for (handle, descriptor) in state.billboard_projector.active_billboards() {
            ops.push(PresentationOp::Billboard {
                meta: PresentationOpMeta::new(ops.len() as u32),
                op: BillboardProjectionOp::Create {
                    handle,
                    descriptor: descriptor.clone(),
                },
            });
        }
        for (list, places) in state.particle_projector.places() {
            ops.push(PresentationOp::Particle {
                meta: PresentationOpMeta::new(ops.len() as u32),
                op: ParticleProjectionOp::SetPlaces {
                    list,
                    places: places.clone(),
                },
            });
        }
        for (handle, descriptor) in state.particle_projector.active_emitters() {
            ops.push(PresentationOp::Particle {
                meta: PresentationOpMeta::new(ops.len() as u32),
                op: ParticleProjectionOp::Create {
                    handle,
                    descriptor: {
                        let mut retained = descriptor.clone();
                        // Continuous emissions resume; creation bursts are historical.
                        retained.burst_count = 0;
                        retained
                    },
                },
            });
        }
        for (handle, descriptor) in state.ghost_plate_projector.active_plates() {
            ops.push(PresentationOp::GhostPlate {
                meta: PresentationOpMeta::new(ops.len() as u32),
                op: GhostPlateProjectionOp::Create {
                    handle,
                    descriptor: descriptor.clone(),
                },
            });
        }
        if ops.is_empty() {
            return Vec::new();
        }
        vec![PresentationFrameDiff::from_ops(ops)]
    }

    fn allocate_appearance(
        &mut self,
        appearance: Appearance,
    ) -> Result<NativeAppearanceHandle, CsharpEngineServicesError> {
        let call = &mut self.call;
        let handle = call.state.next_appearance;
        call.state.next_appearance = handle + 1;
        let identity = appearance_identity(handle);
        call.state
            .projector
            .insert_appearance(identity.clone(), appearance);
        call.state.appearances.insert(handle, identity);
        Ok(NativeAppearanceHandle { value: handle })
    }

    /// Warns of what a request's checks perceived, once it is applied: a
    /// refused request warns of nothing.
    fn warn_perceived(&mut self, perceived: Perceived) {
        for (code, message) in perceived {
            self.request_warnings.warn(code, || message);
        }
    }
}

pub(crate) fn push_extra_frame(
    call: &mut RuntimeAppearanceCall,
    frame: render_model::RenderFrameDiff,
) {
    call.state.poses.observe_frame(&frame);
    call.state.parts_rigs.observe_frame(&frame);
    // Joined here, as the product's call stages it, so the batch reads
    // back within the call; the frames other services stage join as the
    // call settles (`EngineServiceSet::settle_call`).
    if frame.ops.iter().any(draws_anew) {
        call.join_preparation_batch();
    }
    call.outputs.push(RuntimeAppearanceCallOutput::Frame(frame));
}

fn push_presentation_frame(call: &mut RuntimeAppearanceCall, frame: PresentationFrameDiff) {
    call.presentation_frames = call.presentation_frames.saturating_add(1);
    call.outputs
        .push(RuntimeAppearanceCallOutput::Presentation(frame));
}

pub(crate) fn animation_api(bridge: &mut RuntimeAppearanceBridge) -> NativeAnimationApi {
    NativeAnimationApi {
        context: (bridge as *mut RuntimeAppearanceBridge).cast(),
        read_mesh_info: read_animated_mesh_info,
        read_clips: read_animation_clips,
        read_joints: animation_pose::read_animation_joints,
        open_animated_mesh,
        open_animated_mesh_from_content,
        open_animation_clip_pack_from_content,
        open_animation_clip_pack,
        associate_animation_clip_pack,
        associate_animation_clip_pack_by_joint_names,
        fit_animation_clip_translation,
        create_animated_mesh_appearance,
        set_mesh_inspection,
        set_splat_appearance,
        set_splat_group_tint,
        set_splat_color_set,
        set_instance_parameter,
        update_animated_mesh_materials,
        update_animated_mesh_material_factors,
        destroy_appearance: destroy_animated_mesh_appearance,
        create_instance: create_animation_instance,
        destroy_instance: destroy_animation_instance,
        replace_instance: replace_animation_instance,
        set_playback: set_animation_playback,
        set_pose: animation_pose::set_animation_pose,
        set_layers: animation_pose::set_animation_layers,
        create_graph: create_animation_graph,
        destroy_graph: destroy_animation_graph,
        define_parameter: define_animation_parameter,
        define_state: define_animation_state,
        define_transition: define_animation_transition,
        define_condition: define_animation_condition,
        create_controller: create_animation_controller,
        destroy_controller: destroy_animation_controller,
        set_float: set_animation_float,
        set_bool: set_animation_bool,
        fire_trigger: fire_animation_trigger,
        tick: tick_animation,
        read_controller: read_animation_controller,
        read: read_animation,
        read_realization: read_animation_realization,
        read_joint_pose: animation_pose::read_animation_joint_pose,
        sample_joint_pose: animation_pose::sample_animation_joint_pose,
        sample_model_joint_pose: animation_pose::sample_animation_model_joint_pose,
        query_model_surface: model_surface::query_model_surface,
        cast_model_rays: model_surface::cast_model_rays,
        read_morph_targets: animation_pose::read_animation_morph_targets,
        set_morph_weights: animation_pose::set_animation_morph_weights,
    }
}

fn native_vec3_array(value: NativeVec3) -> [f32; 3] {
    [value.x, value.y, value.z]
}

fn native_color(value: NativeColor) -> [f32; 4] {
    [value.r, value.g, value.b, value.a]
}
