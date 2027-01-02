//! Retained renderer projection for canonical Spatial voxel scenes.
//!
//! The product selects live Appearance materials and a Spatial session.  The
//! Engine resolves the current `VoxelCollisionScene`, projects it through the
//! normal incremental voxel projector, and stages renderer work.  No mesh or
//! renderer object is ever admitted from C#.

use runtime_diagnostics::{RuntimeDiagnosticsSink, RuntimeUpdateAttribution};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::c_void,
    sync::Arc,
    time::Instant,
};

use crate::operation_diagnostics::serve;
use core_space::Direction6;
use csharp_engine_abi::*;
use engine_spatial::VoxelCollisionScene;
use render_model::{
    RenderDiff, RenderFrameDiff, RenderMaterialDescriptor, TextureDescriptor, Transform,
};
use render_projection::{
    voxel_material_id, VoxelLevelOfDetail, VoxelMaterialSlotMapping, VoxelProjectionInstance,
    VoxelRenderProjector, VoxelScatter, VoxelScatterExclusion, VoxelScatterField, Zoom,
};

use crate::{
    appearance::RuntimeAppearanceBridge, composition::borrowed_slice, debris::Face,
    spatial::SpatialCollisionSource, CsharpEngineServicesError,
};

#[derive(Debug, Clone)]
struct RetainedVoxelScenePresentation {
    session: NativeSpatialSessionHandle,
    base_materials: BTreeMap<u16, RenderMaterialDescriptor>,
    face_materials: BTreeMap<(u16, u16, Direction6), RenderMaterialDescriptor>,
    textures: BTreeMap<String, TextureDescriptor>,
    shaders: BTreeMap<String, render_model::ShaderDescriptor>,
    base_renderer_slots: BTreeMap<u16, u16>,
    face_renderer_slots: BTreeMap<(u16, u16, Direction6), u16>,
    base_material_provenance: BTreeMap<u16, u64>,
    face_material_provenance: BTreeMap<(u16, u16, Direction6), u64>,
    base_material_count: u32,
    /// Process-unique identity of the materials and renderer slots above,
    /// taken whenever they are assigned: the renderer materials derived
    /// from them are kept until it changes (`RendererMaterials`).
    materials_revision: u64,
    /// Chunks farther than this from the viewer are drawn coarse; zero or
    /// less draws every chunk at full resolution.
    coarse_distance: f64,
    /// What grows on the ground around the viewer, by the product's key.
    scatters: BTreeMap<u32, RetainedScatter>,
    /// Boxes none of the scatters grow in, rebase-stable
    /// (`VoxelScatterExclusion`).
    scatter_exclusions: Arc<[VoxelScatterExclusion]>,
    /// The scene's layer or the backdrop's.
    layer: render_model::RenderLayer,
    /// Its session's origin as the viewer was last taken, whose place is from
    /// there.
    viewer_origin: [i64; 3],
    /// Source slots its chunks drew without a material binding, each
    /// warned of once.
    unbound_warned: BTreeSet<u16>,
}

/// One scatter: the appearance it grows and its placement request. Its
/// material is a copy defined when the scatter was set, so the product's
/// material may change or go without changing what grows.
#[derive(Debug, Clone)]
struct RetainedScatter {
    appearance: u64,
    scatter: VoxelScatter,
}

#[derive(Clone, Default)]
struct VoxelScenePresentationState {
    presentations: BTreeMap<u64, RetainedVoxelScenePresentation>,
    projector: VoxelRenderProjector,
    next_presentation: u64,
    /// The camera of the lowest-ordered primary view when a call last
    /// settled, which levels of detail are measured from.
    viewer: Option<PresentationViewer>,
    /// How small the cubes of a presentation may get on the screen, in
    /// pixels; zero draws every one.
    smallest_cube: f64,
    /// Whether cubes near the viewer have their relief.
    relief: bool,
    /// The renderer materials the last projection derived: a refresh
    /// derives them again only when a presentation's materials or a scene's
    /// non-occluding slots changed.
    renderer_materials: Option<RendererMaterials>,
    /// Wall time of the last projection.
    projection_microseconds: u64,
    /// Where an unbound slot's warning goes.
    diagnostics: Option<RuntimeDiagnosticsSink>,
}

#[derive(Debug, Clone)]
struct RendererMaterials {
    /// Each presentation's handle, materials revision and its scene's
    /// non-occluding slots.
    key: Vec<(u64, u64, BTreeSet<u16>)>,
    materials: BTreeMap<u16, RenderMaterialDescriptor>,
}

/// A process-unique materials revision.
fn next_materials_revision() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// Where levels of detail and scatters are measured from: the camera of the
/// lowest-ordered primary view in the world, and where it stands in the
/// backdrop under its link (`CameraView.SetBackdrop`), if it has one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PresentationViewer {
    pub world: [f64; 3],
    pub backdrop: Option<[f64; 3]>,
    pub sight: Sight,
}

/// How large that view draws things.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Sight {
    /// The pixels of the surface that a metre takes: a metre away, or for an
    /// orthographic camera anywhere.
    pub pixels_a_metre: f64,
    pub orthographic: bool,
    /// The pixels of the surface that one drawn at the render scale takes.
    pub drawn_pixel: f64,
    /// What it sees larger than an ordinary view, which is what
    /// `pixels_a_metre` is of then.
    pub zoom: Option<Zoom>,
}

impl Sight {
    /// How far off an orthographic camera is taken to stand: from there a
    /// perspective one draws all of a scene as large as it does.
    const STANDS_OFF: f64 = 1.0e6;

    /// How many pixels across the half cubes of relief are at least.
    const SMALLEST_HALF: f64 = 2.0;

    /// From how far away what is `size` wide is `pixels` across.
    fn up_to(&self, size: f64, pixels: f64) -> f64 {
        size * self.pixels_a_metre / pixels.max(self.drawn_pixel)
    }

    /// Up to where cubes of `size` have their relief: where the half ones are
    /// as wide as cubes may get, `pixels`, or as [`Self::SMALLEST_HALF`].
    pub fn relief(&self, size: f64, pixels: f64) -> f64 {
        self.up_to(0.5 * size, pixels.max(Self::SMALLEST_HALF))
    }

    /// From where, and from what distance, cubes of `size` seen from `viewer`
    /// are drawn wider to stay `pixels` across: none at all for 0.
    fn cubes(&self, viewer: [f64; 3], size: f64, pixels: f64) -> VoxelLevelOfDetail {
        let distance = match pixels {
            0.0 => f64::INFINITY,
            pixels => self.up_to(size, pixels),
        };
        let relief = self.relief(size, pixels);
        let [x, y, z] = viewer;
        if self.orthographic {
            VoxelLevelOfDetail {
                viewer: [x, y + Self::STANDS_OFF, z],
                coarse_distance: distance * Self::STANDS_OFF,
                relief_distance: relief * Self::STANDS_OFF,
                zoom: None,
            }
        } else {
            VoxelLevelOfDetail {
                viewer,
                coarse_distance: distance,
                relief_distance: relief,
                zoom: self.zoom,
            }
        }
    }
}

/// The Engine retains only presentation identity and copied material
/// descriptors.  The canonical scene stays owned by Spatial and is resolved
/// synchronously for each explicit projection update.
pub(crate) struct RuntimeVoxelScenePresentationBridge {
    spatial: SpatialCollisionSource,
    state: VoxelScenePresentationState,
    /// What the call draws, applied after its Graphics work.
    pub(crate) frames: Vec<RenderFrameDiff>,
    appearance: Option<*mut RuntimeAppearanceBridge>,
    /// The sibling Spatial owner, which keeps a session's coarse meshes
    /// while a presentation draws its distant chunks coarse.
    spatial_owner: Option<*mut crate::spatial::RuntimeSpatialBridge>,
    update_attribution: RuntimeUpdateAttribution,
    borrowed: crate::operation_diagnostics::BorrowedResult,
    warnings: crate::diagnostics::RequestWarnings,
}

impl RuntimeVoxelScenePresentationBridge {
    pub(crate) fn new(spatial: SpatialCollisionSource) -> Self {
        Self {
            spatial,
            state: VoxelScenePresentationState {
                presentations: BTreeMap::new(),
                projector: VoxelRenderProjector::new(),
                next_presentation: 1,
                viewer: None,
                smallest_cube: f64::from(
                    render_model::RendererSettingsDescriptor::DEFAULT.smallest_cube,
                ),
                relief: render_model::RendererSettingsDescriptor::DEFAULT.surface_relief,
                renderer_materials: None,
                projection_microseconds: 0,
                diagnostics: None,
            },
            frames: Vec::new(),
            appearance: None,
            spatial_owner: None,
            update_attribution: RuntimeUpdateAttribution::default(),
            borrowed: Default::default(),
            warnings: Default::default(),
        }
    }

    pub(crate) fn bind_diagnostics_sink(&mut self, sink: RuntimeDiagnosticsSink) {
        self.warnings.bind(sink.clone());
        self.state.diagnostics = Some(sink);
    }

    pub(crate) fn bind_appearance(&mut self, appearance: &mut RuntimeAppearanceBridge) {
        // The sibling bridge is retained by EngineServiceSet.  This pointer is
        // refreshed while assembling the call table and used only during the
        // synchronous generated callback.
        self.appearance = Some(appearance as *mut RuntimeAppearanceBridge);
    }

    pub(crate) fn bind_spatial(&mut self, spatial: &mut crate::spatial::RuntimeSpatialBridge) {
        // Retained by EngineServiceSet like the appearance sibling, and used
        // only during a synchronous generated callback.
        self.spatial_owner = Some(spatial as *mut crate::spatial::RuntimeSpatialBridge);
    }

    /// Tell `session` which of the materials it is drawn with glow, for its
    /// far cubes, and which have relief, for its near ones.
    fn tell_of_materials(
        &mut self,
        session: NativeSpatialSessionHandle,
    ) -> Result<(), CsharpEngineServicesError> {
        let of_session = (self.state.presentations.values())
            .filter(|presentation| presentation.session.value == session.value);
        let glowing = of_session
            .flat_map(|presentation| {
                let own = presentation.base_materials.iter();
                let faces = presentation.face_materials.iter();
                (own.map(|(slot, material)| (*slot, material)))
                    .chain(faces.map(|((slot, _, _), material)| (*slot, material)))
            })
            .filter(|(_, material)| material.glows())
            .map(|(slot, _)| slot)
            .collect();
        let Some(spatial) = self.spatial_owner else {
            return Ok(());
        };
        // Where two presentations of a session differ, the first says.
        let mut slots = BTreeMap::new();
        for shown in self.state.presentations.values() {
            if shown.session.value == session.value {
                for (&slot, &material) in &shown.base_material_provenance {
                    slots.entry(slot).or_insert(material);
                }
            }
        }
        let reliefs = Arc::new(self.appearance_mut()?.cube_reliefs(slots));
        // SAFETY: as in `keep_coarse_meshes`.
        let spatial = unsafe { &mut *spatial };
        spatial.set_glowing_materials(session, glowing)?;
        spatial.set_reliefs(session, reliefs)
    }

    /// Keep `session`'s coarse meshes while a presentation of it draws
    /// distant chunks coarse, and drop them once none does.
    fn keep_coarse_meshes(
        &mut self,
        session: NativeSpatialSessionHandle,
    ) -> Result<(), CsharpEngineServicesError> {
        let of_session = || {
            (self.state.presentations.values())
                .filter(|presentation| presentation.session.value == session.value)
        };
        let smooth = of_session().any(|presentation| presentation.coarse_distance > 0.0);
        let cubes = of_session().next().is_some();
        let Some(spatial) = self.spatial_owner else {
            return Ok(());
        };
        // SAFETY: bind_spatial points at the sibling owner retained by
        // EngineServiceSet. Callbacks do not retain it beyond this call.
        unsafe { &mut *spatial }.keep_coarse_meshes(session, smooth, cubes)
    }

    pub(crate) fn reset_update_attribution(&mut self) {
        self.update_attribution = RuntimeUpdateAttribution::default();
    }

    pub(crate) fn update_attribution(&self) -> RuntimeUpdateAttribution {
        self.update_attribution
    }

    fn record_presentation_attribution(&mut self, duration_us: u64) {
        self.update_attribution.voxel_scene_presentation_calls = self
            .update_attribution
            .voxel_scene_presentation_calls
            .saturating_add(1);
        self.update_attribution.voxel_scene_presentation_duration_us = self
            .update_attribution
            .voxel_scene_presentation_duration_us
            .saturating_add(duration_us);
    }

    pub(crate) fn begin_call(&mut self) {
        self.frames.clear();
    }

    fn appearance_mut(
        &mut self,
    ) -> Result<&mut RuntimeAppearanceBridge, CsharpEngineServicesError> {
        let appearance = self.appearance.ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_VOXEL_SCENE_PRESENTATION_APPEARANCE",
                "voxel scene presentation has no Engine appearance owner",
            )
        })?;
        // SAFETY: bind_appearance points at the sibling owner retained by
        // EngineServiceSet. Callbacks do not retain it beyond this call.
        Ok(unsafe { &mut *appearance })
    }

    fn project_scene(
        &mut self,
        request: NativeProjectVoxelSceneRequest,
    ) -> Result<NativeVoxelScenePresentationHandle, CsharpEngineServicesError> {
        self.project_scene_directional(NativeProjectVoxelSceneDirectionalRequest {
            session: request.session,
            materials: request.materials,
            materials_len: request.materials_len,
            face_materials: std::ptr::null(),
            face_materials_len: 0,
        })
    }

    fn project_scene_directional(
        &mut self,
        request: NativeProjectVoxelSceneDirectionalRequest,
    ) -> Result<NativeVoxelScenePresentationHandle, CsharpEngineServicesError> {
        let resolved = self.materials_for_scene(
            request.materials,
            request.materials_len,
            request.face_materials,
            request.face_materials_len,
        )?;
        let value = self.state.next_presentation;
        self.state.next_presentation = value + 1;
        let renderer_slots = allocate_renderer_slots(
            resolved.base_materials.keys().map(|slot| (*slot, *slot)),
            self.state.presentations.values().flat_map(|presentation| {
                presentation
                    .base_renderer_slots
                    .values()
                    .chain(presentation.face_renderer_slots.values())
                    .copied()
            }),
        )?;
        let face_renderer_slots = allocate_renderer_slots(
            resolved
                .face_materials
                .keys()
                .map(|(slot, variant, direction)| ((*slot, *variant, *direction), *slot)),
            self.state
                .presentations
                .values()
                .flat_map(|presentation| {
                    presentation
                        .base_renderer_slots
                        .values()
                        .chain(presentation.face_renderer_slots.values())
                        .copied()
                })
                .chain(renderer_slots.values().copied()),
        )?;
        let viewer_origin = (self.spatial.scene(request.session))
            .map_or([0; 3], |scene| scene.world_origin().cell());
        self.state.presentations.insert(
            value,
            RetainedVoxelScenePresentation {
                session: request.session,
                base_materials: resolved.base_materials,
                face_materials: resolved.face_materials,
                textures: resolved.textures,
                shaders: resolved.shaders,
                base_renderer_slots: renderer_slots,
                face_renderer_slots,
                base_material_provenance: resolved.base_material_provenance,
                face_material_provenance: resolved.face_material_provenance,
                base_material_count: resolved.base_material_count,
                materials_revision: next_materials_revision(),
                coarse_distance: 0.0,
                scatters: BTreeMap::new(),
                scatter_exclusions: Arc::default(),
                layer: render_model::RenderLayer::Scene,
                viewer_origin,
                unbound_warned: BTreeSet::new(),
            },
        );
        // First, so that far cubes are never projected in full. The refresh
        // reports a session that is not there.
        let _ = self.tell_of_materials(request.session);
        let _ = self.keep_coarse_meshes(request.session);
        if let Err(error) = self.refresh(NativeVoxelScenePresentationHandle { value }) {
            self.state.presentations.remove(&value);
            self.state.next_presentation = value;
            return Err(error);
        }
        Ok(NativeVoxelScenePresentationHandle { value })
    }

    fn refresh(
        &mut self,
        handle: NativeVoxelScenePresentationHandle,
    ) -> Result<NativeVoxelScenePresentationReadout, CsharpEngineServicesError> {
        let spatial = self.spatial.clone();
        let presentation = self.state.presentations.get(&handle.value).ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_VOXEL_SCENE_PRESENTATION_HANDLE",
                "voxel scene presentation handle is not retained",
            )
        })?;
        let session = presentation.session;
        let frame = project_all_presentations(&mut self.state, &spatial)?;
        self.frames.push(frame);
        presentation_readout(handle, session, &self.state, &spatial)
    }

    fn set_level_of_detail(
        &mut self,
        request: NativeVoxelSceneLevelOfDetailRequest,
    ) -> Result<NativeVoxelScenePresentationReadout, CsharpEngineServicesError> {
        let spatial = self.spatial.clone();
        let presentation = self
            .state
            .presentations
            .get_mut(&request.presentation.value)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_VOXEL_SCENE_PRESENTATION_HANDLE",
                    "voxel scene presentation handle is not retained",
                )
            })?;
        let session = presentation.session;
        // A product may set the distance whenever its view changes, even every
        // update: only chunks that change level are projected again.
        presentation.coarse_distance = request.coarse_distance;
        self.keep_coarse_meshes(session)?;
        if let Some(frame) = project_level_changes(&mut self.state, &spatial)? {
            self.frames.push(frame);
        }
        presentation_readout(request.presentation, session, &self.state, &spatial)
    }

    /// Draw a presentation in the scene's layer or the backdrop's
    /// (`CameraView.SetBackdrop`): a change recreates its nodes there.
    fn set_layer(
        &mut self,
        request: NativeVoxelSceneLayerRequest,
    ) -> Result<NativeVoxelScenePresentationReadout, CsharpEngineServicesError> {
        let layer = match request.layer {
            NativeRenderLayer::Scene => render_model::RenderLayer::Scene,
            NativeRenderLayer::Backdrop => render_model::RenderLayer::Backdrop,
            _ => {
                return Err(CsharpEngineServicesError::new(
                    "CSHARP_VOXEL_SCENE_LAYER",
                    "a voxel scene presentation draws in the Scene or the Backdrop layer",
                ))
            }
        };
        let spatial = self.spatial.clone();
        let presentation = self
            .state
            .presentations
            .get_mut(&request.presentation.value)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_VOXEL_SCENE_PRESENTATION_HANDLE",
                    "voxel scene presentation handle is not retained",
                )
            })?;
        let session = presentation.session;
        if presentation.layer != layer {
            presentation.layer = layer;
            let frame = project_all_presentations(&mut self.state, &spatial)?;
            self.frames.push(frame);
        }
        presentation_readout(request.presentation, session, &self.state, &spatial)
    }

    /// Draws each presentation's chunks at the level of detail the camera
    /// of the lowest-ordered primary view (`viewer`, if the product composed
    /// one) now calls for, projecting only when a chunk changes level.
    /// Project every presentation again: the scenes' chunk distance fields
    /// were built or dropped (`RendererSettings`), and the projector
    /// republishes the chunks whose fields changed.
    pub(crate) fn refresh_all(&mut self) -> Result<(), CsharpEngineServicesError> {
        if self.state.presentations.is_empty() {
            return Ok(());
        }
        let frame = project_all_presentations(&mut self.state, &self.spatial)?;
        self.frames.push(frame);
        Ok(())
    }

    /// Where levels of detail were last measured from.
    #[cfg(test)]
    pub(crate) fn viewer(&self) -> Option<PresentationViewer> {
        self.state.viewer
    }

    /// Keep the cubes of scenes of cubes from getting smaller on the screen,
    /// as the renderer's `smallest_cube` says, and those near the viewer with
    /// their `relief` or without.
    pub(crate) fn set_smallest_cube(
        &mut self,
        pixels: f64,
        relief: bool,
    ) -> Result<(), CsharpEngineServicesError> {
        if (self.state.smallest_cube, self.state.relief) == (pixels, relief) {
            return Ok(());
        }
        (self.state.smallest_cube, self.state.relief) = (pixels, relief);
        if let Some(frame) = project_level_changes(&mut self.state, &self.spatial)? {
            self.frames.push(frame);
        }
        Ok(())
    }

    /// Keep the coarse meshes of every session drawn: one's materials may
    /// have become cubes, or no longer be, since it was first shown.
    fn keep_presented_meshes(&mut self) {
        let sessions: BTreeSet<u64> = (self.state.presentations.values())
            .map(|presentation| presentation.session.value)
            .collect();
        for value in sessions {
            // The session may already be gone.
            let _ = self.keep_coarse_meshes(NativeSpatialSessionHandle { value });
        }
    }

    pub(crate) fn settle_level_of_detail(
        &mut self,
        viewer: Option<PresentationViewer>,
    ) -> Result<(), CsharpEngineServicesError> {
        self.keep_presented_meshes();
        let state = &mut self.state;
        if viewer.is_some() {
            state.viewer = viewer;
            for presentation in state.presentations.values_mut() {
                if let Ok(scene) = self.spatial.scene(presentation.session) {
                    presentation.viewer_origin = scene.world_origin().cell();
                }
            }
        }
        if !state.presentations.values().any(|presentation| {
            presentation.coarse_distance > 0.0
                || (self.spatial.scene(presentation.session).ok())
                    .is_some_and(|scene| scene.cube_levels().is_some())
                || !presentation.scatters.is_empty()
        }) {
            return Ok(());
        }
        let started = Instant::now();
        if let Some(frame) = project_level_changes(state, &self.spatial)? {
            self.frames.push(frame);
        }
        let duration_us = started.elapsed().as_micros().min(u128::from(u64::MAX)) as u64;
        self.record_presentation_attribution(duration_us);
        Ok(())
    }

    /// Grow (or regrow) one scatter on a presentation's ground (#9546).
    fn set_scatter(
        &mut self,
        request: &NativeVoxelSceneScatterRequest,
    ) -> Result<NativeVoxelScenePresentationReadout, CsharpEngineServicesError> {
        let refusal =
            |message: String| CsharpEngineServicesError::new("CSHARP_VOXEL_SCENE_SCATTER", message);
        self.retained_session(request.presentation)?;
        // SAFETY: generated C# pins this bounded typed array for the direct
        // callback; the slots are copied before returning.
        let named = unsafe { borrowed_slice(request.slots, request.slots_len, "scatter slots")? };
        // A slot past the limit is no material's: it is dropped, and a
        // scatter that named only such slots grows nothing.
        let slots: BTreeSet<u16> = named
            .iter()
            .filter_map(|slot| u16::try_from(*slot).ok())
            .collect();
        let unmatched = named.iter().find(|slot| u16::try_from(**slot).is_err());
        let nowhere = slots.is_empty() && !named.is_empty();
        let appearance = self.appearance_mut()?;
        let (mesh, mesh_slots, _) = appearance.scatter_mesh(request.appearance)?;
        let (material, textures, shader) =
            appearance.voxel_material_projection(request.material)?;
        let id = scatter_material_id(request.presentation.value, request.scatter);
        let material = material.copied_as(id);
        let scatter = VoxelScatter {
            mesh,
            material_overrides: mesh_slots
                .into_iter()
                .map(|slot| render_model::MeshMaterialSlot {
                    slot,
                    material: material.id.clone(),
                })
                .collect(),
            slots,
            density: if nowhere { 0.0 } else { request.density },
            radius: request.radius,
            fade: request.fade,
            scale: [request.scale_min, request.scale_max],
            tints: [
                [request.tint_low.x, request.tint_low.y, request.tint_low.z],
                [
                    request.tint_high.x,
                    request.tint_high.y,
                    request.tint_high.z,
                ],
            ],
            slope_limit_degrees: request.slope_limit_degrees,
            align: request.align,
            shadow_casting: if request.casts_shadows {
                render_model::ShadowCasting::Cast
            } else {
                render_model::ShadowCasting::None
            },
            maximum_instances: request.maximum_instances,
            seed: (u64::from(request.seed) << 32) | u64::from(request.scatter),
        };
        let perceived = scatter
            .validate()
            .map_err(|error| refusal(format!("scatter request is invalid: {error:?}")))?
            .map(|error| format!("scatter request is taken as given: {error:?}"));
        let perceived = unmatched
            .map(|slot| {
                format!("scatter slot {slot} exceeds the slot limit: no ground of it grows")
            })
            .or(perceived);
        let appearance = self.appearance_mut()?;
        appearance.hold_for_scatter(request.appearance.value, true)?;
        let spatial = self.spatial.clone();
        let presentation = self
            .state
            .presentations
            .get_mut(&request.presentation.value)
            .expect("presentation existence was checked above");
        let mut operations: Vec<RenderDiff> = textures
            .iter()
            .cloned()
            .map(|texture| RenderDiff::DefineTexture { texture })
            .chain(
                shader
                    .iter()
                    .cloned()
                    .map(|shader| RenderDiff::DefineShader { shader }),
            )
            .collect();
        operations.push(RenderDiff::DefineMaterial { material });
        let replaced = presentation.scatters.insert(
            request.scatter,
            RetainedScatter {
                appearance: request.appearance.value,
                scatter,
            },
        );
        let session = presentation.session;
        self.frames.push(RenderFrameDiff::from_ops(operations));
        let frame = project_all_presentations(&mut self.state, &spatial)?;
        self.frames.push(frame);
        let readout = presentation_readout(request.presentation, session, &self.state, &spatial)?;
        if let Some(replaced) = replaced {
            self.appearance_mut()?
                .hold_for_scatter(replaced.appearance, false)?;
        }
        if let Some(message) = perceived {
            self.warnings.warn("CSHARP_VOXEL_SCENE_SCATTER", || message);
        }
        Ok(readout)
    }

    /// Stop growing one scatter: its copies are removed.
    fn remove_scatter(
        &mut self,
        request: &NativeVoxelSceneScatterRemoval,
    ) -> Result<NativeVoxelScenePresentationReadout, CsharpEngineServicesError> {
        let session = self.retained_session(request.presentation)?;
        let spatial = self.spatial.clone();
        let removed = self
            .state
            .presentations
            .get_mut(&request.presentation.value)
            .expect("presentation existence was checked above")
            .scatters
            .remove(&request.scatter);
        let frame = project_all_presentations(&mut self.state, &spatial)?;
        self.frames.push(frame);
        let readout = presentation_readout(request.presentation, session, &self.state, &spatial)?;
        if let Some(removed) = removed {
            self.appearance_mut()?
                .hold_for_scatter(removed.appearance, false)?;
        }
        Ok(readout)
    }

    /// Replace the boxes a presentation's scatters do not grow in.
    fn set_scatter_exclusions(
        &mut self,
        request: &NativeVoxelSceneScatterExclusionRequest,
    ) -> Result<NativeVoxelScenePresentationReadout, CsharpEngineServicesError> {
        let session = self.retained_session(request.presentation)?;
        // SAFETY: generated C# pins this bounded typed array for the direct
        // callback; the boxes are copied before returning.
        let boxes = unsafe {
            borrowed_slice(
                request.exclusions,
                request.exclusions_len,
                "scatter exclusions",
            )?
        };
        // The scene-space boxes are kept in the frame of the chunks' absolute
        // cells, which a rebase does not move.
        let origin = self.spatial.scene(session)?.world_origin().cell();
        let absolute = |corner: NativeVec3| -> [f64; 3] {
            let [x, y, z] = origin.map(|cell| cell as f64);
            [
                x + f64::from(corner.x),
                y + f64::from(corner.y),
                z + f64::from(corner.z),
            ]
        };
        let exclusions: Arc<[VoxelScatterExclusion]> = boxes
            .iter()
            .map(|exclusion| VoxelScatterExclusion {
                min: absolute(exclusion.min),
                max: absolute(exclusion.max),
            })
            .collect();
        let spatial = self.spatial.clone();
        let presentation = self
            .state
            .presentations
            .get_mut(&request.presentation.value)
            .expect("presentation existence was checked above");
        presentation.scatter_exclusions = exclusions;
        if !presentation.scatters.is_empty() {
            let frame = project_all_presentations(&mut self.state, &spatial)?;
            self.frames.push(frame);
        }
        presentation_readout(request.presentation, session, &self.state, &spatial)
    }

    /// What draws a session in the scene; where several do, the first.
    fn drawn_in_scene(
        &self,
        session: NativeSpatialSessionHandle,
    ) -> Option<&RetainedVoxelScenePresentation> {
        (self.state.presentations.values()).find(|presentation| {
            presentation.session == session
                && presentation.layer == render_model::RenderLayer::Scene
        })
    }

    /// Whether a session is something to be in: not one that is seen in the
    /// backdrop alone.
    pub(crate) fn stands_in_scene(&self, session: NativeSpatialSessionHandle) -> bool {
        let mut drawn = self.state.presentations.values();
        self.drawn_in_scene(session).is_some()
            || drawn.all(|presentation| presentation.session != session)
    }

    /// The materials of a cube of `slot` toward each of the directions, which
    /// `face` gives as the voxel was authored, and whether it has relief.
    pub(crate) fn debris_faces(
        &self,
        session: NativeSpatialSessionHandle,
        slot: u16,
        state: u16,
        face: impl Fn(Direction6) -> Direction6,
    ) -> Option<([Face; 6], bool)> {
        let drawn = self.drawn_in_scene(session)?;
        let base = *drawn.base_renderer_slots.get(&slot)?;
        let faces = Direction6::ALL.map(|direction| {
            let own = [state >> 2, 0].map(|variant| (slot, variant, face(direction)));
            let own = (own.iter()).find(|key| drawn.face_renderer_slots.contains_key(key));
            let (renderer, material) = match own {
                Some(key) => (
                    drawn.face_renderer_slots[key],
                    drawn.face_materials.get(key),
                ),
                None => (base, drawn.base_materials.get(&slot)),
            };
            Face {
                material: voxel_material_id(renderer).into(),
                period: material.and_then(RenderMaterialDescriptor::voxel_tile_period),
            }
        });
        let relief = (drawn.base_material_provenance.get(&slot).copied())
            .zip(crate::voxel_bodies::sibling(self.appearance))
            .is_some_and(|(material, appearance)| {
                !appearance.cube_reliefs([(slot, material)]).is_empty()
            });
        Some((faces, relief))
    }

    fn retained_session(
        &mut self,
        presentation: NativeVoxelScenePresentationHandle,
    ) -> Result<NativeSpatialSessionHandle, CsharpEngineServicesError> {
        self.state
            .presentations
            .get(&presentation.value)
            .map(|retained| retained.session)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_VOXEL_SCENE_PRESENTATION_HANDLE",
                    "voxel scene presentation handle is not retained",
                )
            })
    }

    /// Let go of the appearances the scatters of removed presentations grew.
    fn release_scatters(
        &mut self,
        removed: impl IntoIterator<Item = RetainedVoxelScenePresentation>,
    ) -> Result<(), CsharpEngineServicesError> {
        let held: Vec<u64> = removed
            .into_iter()
            .flat_map(|presentation| presentation.scatters.into_values())
            .map(|scatter| scatter.appearance)
            .collect();
        if held.is_empty() {
            return Ok(());
        }
        let appearance = self.appearance_mut()?;
        for value in held {
            appearance.hold_for_scatter(value, false)?;
        }
        Ok(())
    }

    fn update_directional(
        &mut self,
        request: NativeUpdateVoxelScenePresentationDirectionalRequest,
    ) -> Result<NativeVoxelScenePresentationReadout, CsharpEngineServicesError> {
        if !self
            .state
            .presentations
            .contains_key(&request.presentation.value)
        {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_VOXEL_SCENE_PRESENTATION_HANDLE",
                "voxel scene presentation handle is not retained",
            ));
        }
        let resolved = self.materials_for_scene(
            request.materials,
            request.materials_len,
            request.face_materials,
            request.face_materials_len,
        )?;
        let retained_base_slots = self
            .state
            .presentations
            .get(&request.presentation.value)
            .expect("presentation existence was checked before material resolution")
            .base_renderer_slots
            .iter()
            .filter(|(source_slot, _)| resolved.base_materials.contains_key(source_slot))
            .map(|(source_slot, renderer_slot)| (*source_slot, *renderer_slot))
            .collect::<BTreeMap<_, _>>();
        let missing_base_slots = resolved
            .base_materials
            .keys()
            .copied()
            .filter(|slot| !retained_base_slots.contains_key(slot))
            .collect::<Vec<_>>();
        let retained_face_slots = self
            .state
            .presentations
            .get(&request.presentation.value)
            .expect("presentation existence was checked before material resolution")
            .face_renderer_slots
            .iter()
            .filter(|(key, _)| resolved.face_materials.contains_key(key))
            .map(|(key, renderer_slot)| (*key, *renderer_slot))
            .collect::<BTreeMap<_, _>>();
        let occupied = self
            .state
            .presentations
            .iter()
            .filter(|(handle, _)| **handle != request.presentation.value)
            .flat_map(|(_, presentation)| {
                presentation
                    .base_renderer_slots
                    .values()
                    .chain(presentation.face_renderer_slots.values())
                    .copied()
            })
            .chain(retained_base_slots.values().copied())
            .chain(retained_face_slots.values().copied())
            .collect::<Vec<_>>();
        let new_base_slots = allocate_renderer_slots(
            missing_base_slots.into_iter().map(|slot| (slot, slot)),
            occupied,
        )?;
        let missing_face_slots = resolved
            .face_materials
            .keys()
            .copied()
            .filter(|key| !retained_face_slots.contains_key(key));
        let occupied_faces = self
            .state
            .presentations
            .iter()
            .filter(|(handle, _)| **handle != request.presentation.value)
            .flat_map(|(_, presentation)| {
                presentation
                    .base_renderer_slots
                    .values()
                    .chain(presentation.face_renderer_slots.values())
                    .copied()
            })
            .chain(retained_base_slots.values().copied())
            .chain(new_base_slots.values().copied())
            .chain(retained_face_slots.values().copied());
        let new_face_slots = allocate_renderer_slots(
            missing_face_slots.map(|(slot, variant, direction)| ((slot, variant, direction), slot)),
            occupied_faces,
        )?;
        let presentation = self
            .state
            .presentations
            .get_mut(&request.presentation.value)
            .expect("presentation existence was checked before material resolution");
        let previous = presentation.clone();
        presentation.base_materials = resolved.base_materials;
        presentation.face_materials = resolved.face_materials;
        presentation.textures = resolved.textures;
        presentation.shaders = resolved.shaders;
        presentation.base_renderer_slots = retained_base_slots;
        presentation.base_renderer_slots.extend(new_base_slots);
        presentation.face_renderer_slots = retained_face_slots;
        presentation.face_renderer_slots.extend(new_face_slots);
        presentation.materials_revision = next_materials_revision();
        presentation.base_material_provenance = resolved.base_material_provenance;
        presentation.face_material_provenance = resolved.face_material_provenance;
        presentation.base_material_count = resolved.base_material_count;
        let session = presentation.session;
        // The refresh reports a session that is not there.
        let _ = self.tell_of_materials(session);
        match self.refresh(request.presentation) {
            Ok(readout) => Ok(readout),
            Err(error) => {
                self.state
                    .presentations
                    .insert(request.presentation.value, previous);
                let _ = self.tell_of_materials(session);
                Err(error)
            }
        }
    }

    fn destroy(
        &mut self,
        handle: NativeVoxelScenePresentationHandle,
    ) -> Result<(), CsharpEngineServicesError> {
        let spatial = self.spatial.clone();
        let removed = self
            .state
            .presentations
            .remove(&handle.value)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_VOXEL_SCENE_PRESENTATION_HANDLE",
                    "voxel scene presentation handle is not retained",
                )
            })?;
        let frame = project_all_presentations(&mut self.state, &spatial)?;
        self.frames.push(frame);
        // The session may already be gone.
        let _ = self.keep_coarse_meshes(removed.session);
        let _ = self.tell_of_materials(removed.session);
        self.release_scatters([removed])
    }

    fn read_material_mapping(
        &mut self,
        handle: NativeVoxelScenePresentationHandle,
    ) -> Result<NativeVoxelSceneMaterialMappingResult, CsharpEngineServicesError> {
        let spatial = self.spatial.clone();
        let presentation = self.state.presentations.get(&handle.value).ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_VOXEL_SCENE_PRESENTATION_HANDLE",
                "voxel scene presentation handle is not retained",
            )
        })?;
        let scene = spatial.scene(presentation.session)?;
        let mut keys = BTreeSet::new();
        for source_slot in presentation.base_materials.keys() {
            for direction in Direction6::ALL {
                keys.insert((*source_slot, 0, direction));
            }
        }
        keys.extend(presentation.face_materials.keys().copied());
        let meshes = scene.mesh_chunks().flat_map(|chunk| chunk.parts());
        for group in meshes.flat_map(|mesh| mesh.groups.iter()) {
            if let Some(direction) = group.direction {
                keys.insert((group.material_slot, group.state >> 2, direction));
            }
        }
        // A slot a scene's chunks use without a binding draws as the
        // renderer slot of the same number and has no selection: its rows
        // are left out.
        let rows = keys
            .into_iter()
            .filter_map(|(source_slot, variant, direction)| {
                let exact_key = (source_slot, variant, direction);
                let fallback_key = (source_slot, 0, direction);
                let key = if presentation.face_materials.contains_key(&exact_key) {
                    exact_key
                } else {
                    fallback_key
                };
                let overridden = presentation.face_materials.contains_key(&key);
                let (material_value, renderer_slot) = if overridden {
                    (
                        presentation.face_material_provenance.get(&key)?,
                        presentation.face_renderer_slots.get(&key)?,
                    )
                } else {
                    (
                        presentation.base_material_provenance.get(&source_slot)?,
                        presentation.base_renderer_slots.get(&source_slot)?,
                    )
                };
                Some(NativeVoxelSceneMaterialMappingRow {
                    variant: u32::from(variant),
                    source_slot: u32::from(source_slot),
                    face: native_face(direction),
                    material_value: *material_value,
                    renderer_slot: u32::from(*renderer_slot),
                    overridden,
                })
            })
            .collect::<Vec<_>>()
            .into_boxed_slice();
        let result = NativeVoxelSceneMaterialMappingResult {
            mappings: rows.as_ptr(),
            mappings_len: rows.len(),
            source_revision: scene.source_revision().raw(),
            mesh_revision: scene.projection_revisions().mesh().raw(),
        };
        self.borrowed.hold(rows);
        Ok(result)
    }

    fn clear(
        &mut self,
    ) -> Result<NativeVoxelScenePresentationClearReceipt, CsharpEngineServicesError> {
        let spatial = self.spatial.clone();
        let cleared_count = self.state.presentations.len() as u32;
        let removed = std::mem::take(&mut self.state.presentations);
        self.frames
            .push(project_all_presentations(&mut self.state, &spatial)?);
        for presentation in removed.values() {
            let _ = self.keep_coarse_meshes(presentation.session);
        }
        self.release_scatters(removed.into_values())?;
        Ok(NativeVoxelScenePresentationClearReceipt {
            cleared_count,
            retained_count: 0,
        })
    }

    /// The product's bindings, one per source slot (a repeated slot takes
    /// its last binding). Whether they cover the slots the scene uses is
    /// resolved when its chunks are projected.
    fn materials_for_scene(
        &mut self,
        pointer: *const NativeVoxelSceneMaterialBinding,
        len: usize,
        face_pointer: *const NativeVoxelSceneFaceMaterialBinding,
        face_len: usize,
    ) -> Result<ResolvedSceneMaterials, CsharpEngineServicesError> {
        // SAFETY: generated C# pins this bounded typed array for the direct
        // callback. Resolved descriptors are copied before returning.
        let bindings = unsafe { borrowed_slice(pointer, len, "voxel scene material bindings")? };
        let face_bindings = unsafe {
            borrowed_slice(face_pointer, face_len, "voxel scene face material bindings")?
        };
        let (slots, overrides) = material_bindings(bindings, face_bindings)?;
        let appearance = self.appearance_mut()?;
        let mut resolved_by_handle = BTreeMap::new();
        for material in slots.values().copied().chain(overrides.values().copied()) {
            if let std::collections::btree_map::Entry::Vacant(entry) =
                resolved_by_handle.entry(material.value)
            {
                entry.insert(appearance.voxel_material_projection(material)?);
            }
        }
        let base_materials = slots
            .iter()
            .map(|(slot, material)| {
                let (descriptor, _, _) = resolved_by_handle
                    .get(&material.value)
                    .expect("all admitted material handles were resolved");
                (*slot, descriptor.clone())
            })
            .collect();
        let face_materials = overrides
            .iter()
            .map(|(key, material)| {
                let (descriptor, _, _) = resolved_by_handle
                    .get(&material.value)
                    .expect("all admitted material handles were resolved");
                (*key, descriptor.clone())
            })
            .collect();
        let mut textures = BTreeMap::new();
        let mut shaders = BTreeMap::new();
        for (_, used_textures, shader) in resolved_by_handle.into_values() {
            for texture in used_textures {
                textures.insert(texture.id.clone(), texture);
            }
            if let Some(shader) = shader {
                shaders.insert(shader.id.clone(), shader);
            }
        }
        let base_material_count = slots.len() as u32;
        Ok(ResolvedSceneMaterials {
            base_materials,
            face_materials,
            textures,
            shaders,
            base_material_provenance: slots
                .into_iter()
                .map(|(slot, material)| (slot, material.value))
                .collect(),
            face_material_provenance: overrides
                .into_iter()
                .map(|(key, material)| (key, material.value))
                .collect(),
            base_material_count,
        })
    }
}

/// A product's material bindings, by slot, and by slot, variant and face.
#[allow(clippy::type_complexity)]
pub(crate) fn material_bindings(
    bindings: &[NativeVoxelSceneMaterialBinding],
    face_bindings: &[NativeVoxelSceneFaceMaterialBinding],
) -> Result<
    (
        BTreeMap<u16, NativeMaterialHandle>,
        BTreeMap<(u16, u16, Direction6), NativeMaterialHandle>,
    ),
    CsharpEngineServicesError,
> {
    let slots = bindings
        .iter()
        .map(|binding| {
            u16::try_from(binding.material_slot)
                .map(|slot| (slot, binding.material))
                .map_err(|_| CsharpEngineServicesError::new(
                    "CSHARP_VOXEL_SCENE_PRESENTATION_MATERIALS",
                    format!("material binding source slot {} (material {}) exceeds source slot limit {}; capacity is {} slots", binding.material_slot, binding.material.value, u16::MAX, usize::from(u16::MAX) + 1),
                ))
        })
        .collect::<Result<BTreeMap<_, _>, _>>()?;
    // Reconstructed groups carry the face of their box projection, so
    // face overrides select materials on smooth surfaces as on cubes.
    let mut overrides = BTreeMap::new();
    for binding in face_bindings {
        let slot = u16::try_from(binding.material_slot).map_err(|_| {
            CsharpEngineServicesError::new(
                "CSHARP_VOXEL_SCENE_PRESENTATION_MATERIALS",
                format!("face material binding source slot {} (material {}) exceeds source slot limit {}", binding.material_slot, binding.material.value, u16::MAX),
            )
        })?;
        let direction = native_direction(binding.face)?;
        // The slot's other faces and its reconstructed surfaces draw
        // with the base binding.
        if !slots.contains_key(&slot) {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_VOXEL_SCENE_PRESENTATION_DIRECTIONAL",
                "face material override requires a base binding for its source slot",
            ));
        }
        let variant = u16::try_from(binding.variant)
            .ok()
            .filter(|v| *v <= 8191)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_VOXEL_STATE",
                    "variant must fit thirteen bits",
                )
            })?;
        overrides.insert((slot, variant, direction), binding.material);
    }
    Ok((slots, overrides))
}

struct ResolvedSceneMaterials {
    base_materials: BTreeMap<u16, RenderMaterialDescriptor>,
    face_materials: BTreeMap<(u16, u16, Direction6), RenderMaterialDescriptor>,
    textures: BTreeMap<String, TextureDescriptor>,
    shaders: BTreeMap<String, render_model::ShaderDescriptor>,
    base_material_provenance: BTreeMap<u16, u64>,
    face_material_provenance: BTreeMap<(u16, u16, Direction6), u64>,
    base_material_count: u32,
}

fn native_direction(value: NativeSpatialFace) -> Result<Direction6, CsharpEngineServicesError> {
    match value {
        NativeSpatialFace::PosX => Ok(Direction6::PosX),
        NativeSpatialFace::NegX => Ok(Direction6::NegX),
        NativeSpatialFace::PosY => Ok(Direction6::PosY),
        NativeSpatialFace::NegY => Ok(Direction6::NegY),
        NativeSpatialFace::PosZ => Ok(Direction6::PosZ),
        NativeSpatialFace::NegZ => Ok(Direction6::NegZ),
        NativeSpatialFace::None => Err(CsharpEngineServicesError::new(
            "CSHARP_VOXEL_SCENE_PRESENTATION_DIRECTIONAL",
            "face material override must name one cube face",
        )),
    }
}

fn native_face(value: Direction6) -> NativeSpatialFace {
    match value {
        Direction6::PosX => NativeSpatialFace::PosX,
        Direction6::NegX => NativeSpatialFace::NegX,
        Direction6::PosY => NativeSpatialFace::PosY,
        Direction6::NegY => NativeSpatialFace::NegY,
        Direction6::PosZ => NativeSpatialFace::PosZ,
        Direction6::NegZ => NativeSpatialFace::NegZ,
    }
}

type PresentationScene = (u64, NativeSpatialSessionHandle, Arc<VoxelCollisionScene>);

fn presentation_scenes(
    state: &VoxelScenePresentationState,
    spatial: &SpatialCollisionSource,
) -> Result<Vec<PresentationScene>, CsharpEngineServicesError> {
    state
        .presentations
        .iter()
        .map(|(handle, presentation)| {
            spatial
                .scene(presentation.session)
                .map(|scene| (*handle, presentation.session, scene))
        })
        .collect()
}

fn presentation_instances(scenes: &[PresentationScene]) -> Vec<VoxelProjectionInstance<'_>> {
    scenes
        .iter()
        .map(|(handle, session, scene)| VoxelProjectionInstance {
            instance_id: presentation_instance_id(*handle),
            asset_id: format!("spatial-session-{}", session.value),
            transform: Transform::IDENTITY,
            scene,
        })
        .collect()
}

/// Give the projector each presentation's level of detail at the last
/// known viewer.
/// A scene of cubes in no more chunks than this is drawn whole until a camera
/// looks at it.
const SMALL_SCENE_CHUNKS: usize = 64;

fn set_levels_of_detail(state: &mut VoxelScenePresentationState, spatial: &SpatialCollisionSource) {
    for (handle, presentation) in &state.presentations {
        state
            .projector
            .set_layer(&presentation_instance_id(*handle), presentation.layer);
        let scene = spatial.scene(presentation.session).ok();
        // The viewer is from the end of the call before, and this one may have
        // moved the session's origin since.
        let moved = scene.as_ref().map_or([0.0; 3], |scene| {
            let (now, then) = (scene.world_origin().cell(), presentation.viewer_origin);
            std::array::from_fn(|axis| (i128::from(then[axis]) - i128::from(now[axis])) as f64)
        });
        // A backdrop presentation measures from the backdrop's eye; without
        // a link it draws at full resolution and grows nothing.
        let viewer = (state.viewer)
            .and_then(|viewer| match presentation.layer {
                render_model::RenderLayer::Backdrop => viewer.backdrop,
                _ => Some(viewer.world),
            })
            .map(|viewer| std::array::from_fn(|axis| viewer[axis] + moved[axis]));
        let cubes = scene
            .filter(|scene| scene.cube_levels().is_some())
            .map(|scene| (scene.voxel_size(), scene.mesh_chunks().len()));
        // Reconstructed surfaces, and cubes that carry terrain layers.
        let smooth = viewer
            .filter(|_| presentation.coarse_distance > 0.0)
            .map(|viewer| VoxelLevelOfDetail {
                viewer,
                coarse_distance: presentation.coarse_distance,
                relief_distance: 0.0,
                zoom: None,
            });
        let level = if let Some((size, chunks)) = cubes {
            match (viewer, state.viewer) {
                (Some(viewer), Some(PresentationViewer { sight, .. })) => {
                    let mut level = sight.cubes(viewer, size, state.smallest_cube);
                    if !state.relief {
                        level.relief_distance = 0.0;
                    }
                    Some(level)
                }
                // Cubes nobody looks at yet are drawn from their widest
                // level: projected in full, a wide scene of small ones is
                // gigabytes.
                (_, None)
                    if chunks > SMALL_SCENE_CHUNKS
                        && presentation.layer != render_model::RenderLayer::Backdrop =>
                {
                    Some(VoxelLevelOfDetail::FAR)
                }
                _ => None,
            }
        } else {
            smooth
        };
        let instance = presentation_instance_id(*handle);
        state.projector.set_level_of_detail(&instance, level);
        state
            .projector
            .set_smooth_level_of_detail(&instance, smooth);
        let field = viewer
            .filter(|_| !presentation.scatters.is_empty())
            .map(|viewer| VoxelScatterField {
                viewer,
                scatters: presentation
                    .scatters
                    .values()
                    .map(|retained| retained.scatter.clone())
                    .collect(),
                exclusions: presentation.scatter_exclusions.clone(),
            });
        state.projector.set_scatter(&instance, field);
    }
}

/// Project every presentation if any of its chunks now belongs at another
/// level of detail.
fn project_level_changes(
    state: &mut VoxelScenePresentationState,
    spatial: &SpatialCollisionSource,
) -> Result<Option<RenderFrameDiff>, CsharpEngineServicesError> {
    set_levels_of_detail(state, spatial);
    let scenes = presentation_scenes(state, spatial)?;
    let instances = presentation_instances(&scenes);
    if !state.projector.level_of_detail_changed(&instances)
        && !state.projector.scatter_changed(&instances)
    {
        return Ok(None);
    }
    project_all_presentations(state, spatial).map(Some)
}

fn project_all_presentations(
    state: &mut VoxelScenePresentationState,
    spatial: &SpatialCollisionSource,
) -> Result<RenderFrameDiff, CsharpEngineServicesError> {
    let started = Instant::now();
    let frame = project_presentations(state, spatial);
    state.projection_microseconds = started.elapsed().as_micros().min(u128::from(u64::MAX)) as u64;
    frame
}

fn project_presentations(
    state: &mut VoxelScenePresentationState,
    spatial: &SpatialCollisionSource,
) -> Result<RenderFrameDiff, CsharpEngineServicesError> {
    set_levels_of_detail(state, spatial);
    let scenes = presentation_scenes(state, spatial)?;
    let instances = presentation_instances(&scenes);
    let material_slots = state
        .presentations
        .iter()
        .map(|(handle, presentation)| {
            (
                presentation_instance_id(*handle),
                VoxelMaterialSlotMapping {
                    base: presentation.base_renderer_slots.clone(),
                    directional: presentation.face_renderer_slots.clone(),
                },
            )
        })
        .collect::<BTreeMap<_, _>>();
    let key: Vec<_> = scenes
        .iter()
        .filter_map(|(handle, _, scene)| {
            let presentation = state.presentations.get(handle)?;
            Some((
                *handle,
                presentation.materials_revision,
                scene.mesh_options().non_occluding.clone(),
            ))
        })
        .collect();
    if state
        .renderer_materials
        .as_ref()
        .is_none_or(|derived| derived.key != key)
    {
        state.renderer_materials = Some(RendererMaterials {
            materials: renderer_materials(&state.presentations, &scenes)?,
            key,
        });
    }
    let materials = &state
        .renderer_materials
        .as_ref()
        .expect("derived above")
        .materials;
    let result = state
        .projector
        .project_mapped_directional(&instances, materials, &material_slots);
    // The projection found these where it looked each group's slot up.
    for (instance, slots) in &result.readout.unbound_slots {
        let Some(presentation) = state
            .presentations
            .iter_mut()
            .find(|(handle, _)| presentation_instance_id(**handle) == *instance)
            .map(|(_, presentation)| presentation)
        else {
            continue;
        };
        for slot in slots {
            if presentation.unbound_warned.insert(*slot) {
                crate::diagnostics::warn_on_admission(
                    state.diagnostics.as_ref(),
                    "CSHARP_VOXEL_SCENE_PRESENTATION_UNBOUND_SLOT",
                    format!(
                        "{instance} draws source slot {slot} without a material binding, \
                         with renderer slot {slot}'s material or the fallback colour"
                    ),
                );
            }
        }
    }
    let mut frame = result.frame;
    let defined = frame.ops.iter().filter_map(|operation| match operation {
        RenderDiff::DefineMaterial { material } => Some(material),
        _ => None,
    });
    let used_textures = defined
        .clone()
        .flat_map(|material| material.textures().cloned())
        .collect::<BTreeSet<_>>();
    let used_shaders = defined
        .filter_map(|material| material.shader.as_ref().map(|used| used.shader.clone()))
        .collect::<BTreeSet<_>>();
    if !used_textures.is_empty() || !used_shaders.is_empty() {
        let shaders = state
            .presentations
            .values()
            .flat_map(|presentation| presentation.shaders.iter())
            .collect::<BTreeMap<_, _>>();
        let mut operations = used_textures
            .into_iter()
            .map(|identity| {
                state
                    .presentations
                    .values()
                    .find_map(|presentation| presentation.textures.get(&identity))
                    .cloned()
                    .map(|texture| RenderDiff::DefineTexture { texture })
                    .ok_or_else(|| {
                        CsharpEngineServicesError::new(
                            "CSHARP_VOXEL_SCENE_PRESENTATION_TEXTURE",
                            "projected voxel material referenced an unavailable texture descriptor",
                        )
                    })
            })
            .chain(used_shaders.into_iter().map(|identity| {
                shaders
                    .get(&identity)
                    .map(|shader| RenderDiff::DefineShader {
                        shader: (*shader).clone(),
                    })
                    .ok_or_else(|| {
                        CsharpEngineServicesError::new(
                            "CSHARP_VOXEL_SCENE_PRESENTATION_SHADER",
                            "projected voxel material referenced an unavailable shader",
                        )
                    })
            }))
            .collect::<Result<Vec<_>, _>>()?;
        // The definitions go ahead of the projected operations.
        operations.append(&mut frame.ops);
        frame.ops = operations;
    }
    Ok(frame)
}

fn presentation_readout(
    handle: NativeVoxelScenePresentationHandle,
    session: NativeSpatialSessionHandle,
    state: &VoxelScenePresentationState,
    spatial: &SpatialCollisionSource,
) -> Result<NativeVoxelScenePresentationReadout, CsharpEngineServicesError> {
    let presentation = state.presentations.get(&handle.value).ok_or_else(|| {
        CsharpEngineServicesError::new(
            "CSHARP_VOXEL_SCENE_PRESENTATION_HANDLE",
            "voxel scene presentation handle is not retained",
        )
    })?;
    let scene = spatial.scene(session)?;
    let chunk_count = scene.mesh_chunks().len();
    let scatter = state
        .projector
        .scatter_readout(&presentation_instance_id(handle.value));
    let projection = state
        .projector
        .instance_projection(&presentation_instance_id(handle.value));
    Ok(NativeVoxelScenePresentationReadout {
        present: true,
        source_revision: scene.source_revision().raw(),
        mesh_revision: scene.projection_revisions().mesh().raw(),
        chunk_count: chunk_count as u64,
        material_count: presentation.base_material_count,
        coarse_chunk_count: state
            .projector
            .coarse_chunk_count(&presentation_instance_id(handle.value))
            as u64,
        scatter_patch_count: scatter.patches,
        scatter_instance_count: scatter.instances,
        scatter_over_budget_count: scatter.over_budget,
        projected_every_chunk: projection.compared_every_chunk,
        projected_chunk_count: projection.visited_chunks,
        published_mesh_count: projection.published_meshes,
        coarse_planned_count: projection.coarse_planned,
        projection_microseconds: state.projection_microseconds,
        scatter_microseconds: projection.scatter_microseconds,
    })
}

/// The id of a scatter's copy of its material.
fn scatter_material_id(presentation: u64, scatter: u32) -> String {
    format!("material/voxel-scatter-{presentation}-{scatter}")
}

fn presentation_instance_id(handle: u64) -> String {
    format!("csharp-voxel-scene-presentation-{handle}")
}

/// Each presentation's renderer materials. Water in a non-occluding slot draws
/// both sides of its faces, so its surface is seen from inside the water too.
/// Any other material keeps its own `double_sided`: a pane of glass has a face
/// on each side already, and would tint twice.
fn renderer_materials(
    presentations: &BTreeMap<u64, RetainedVoxelScenePresentation>,
    scenes: &[(u64, NativeSpatialSessionHandle, Arc<VoxelCollisionScene>)],
) -> Result<BTreeMap<u16, RenderMaterialDescriptor>, CsharpEngineServicesError> {
    presentations
        .iter()
        .flat_map(|(handle, presentation)| {
            let non_occluding = scenes
                .iter()
                .find(|(scene_handle, _, _)| scene_handle == handle)
                .map(|(_, _, scene)| &scene.mesh_options().non_occluding);
            let see_through =
                move |slot: &u16| non_occluding.is_some_and(|slots| slots.contains(slot));
            presentation
                .base_materials
                .iter()
                .map(move |(source_slot, descriptor)| {
                    (
                        presentation.base_renderer_slots.get(source_slot).copied(),
                        descriptor,
                        see_through(source_slot),
                    )
                })
                .chain(
                    presentation
                        .face_materials
                        .iter()
                        .map(move |(source_slot, descriptor)| {
                            (
                                presentation.face_renderer_slots.get(source_slot).copied(),
                                descriptor,
                                see_through(&source_slot.0),
                            )
                        }),
                )
        })
        .map(|(renderer_slot, descriptor, see_through)| {
            let slot = renderer_slot.ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_VOXEL_SCENE_PRESENTATION_MATERIAL_SLOTS",
                    "voxel scene material had no retained renderer slot",
                )
            })?;
            let mut descriptor = descriptor.clone().copied_as(voxel_material_id(slot));
            descriptor.double_sided |= see_through && descriptor.water.is_some();
            Ok((slot, descriptor))
        })
        .collect()
}

fn allocate_renderer_slots<K: Ord + Copy + std::fmt::Debug>(
    source_slots: impl IntoIterator<Item = (K, u16)>,
    occupied_slots: impl IntoIterator<Item = u16>,
) -> Result<BTreeMap<K, u16>, CsharpEngineServicesError> {
    let mut occupied = occupied_slots.into_iter().collect::<BTreeSet<_>>();
    let mut mappings = BTreeMap::new();
    for (source_slot, preferred_slot) in source_slots {
        if mappings.contains_key(&source_slot) {
            continue;
        }
        let renderer_slot = (!occupied.contains(&preferred_slot))
            .then_some(preferred_slot)
            .or_else(|| (0..=u16::MAX).find(|candidate| !occupied.contains(candidate)))
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_VOXEL_SCENE_PRESENTATION_MATERIAL_SLOTS",
                    format!("material binding {source_slot:?} cannot allocate a renderer slot: capacity {} slots is exhausted across retained base and face bindings", usize::from(u16::MAX) + 1),
                )
            })?;
        occupied.insert(renderer_slot);
        mappings.insert(source_slot, renderer_slot);
    }
    Ok(mappings)
}

pub(crate) fn api(
    bridge: &mut RuntimeVoxelScenePresentationBridge,
    appearance: &mut RuntimeAppearanceBridge,
) -> NativeVoxelScenePresentationApi {
    bridge.bind_appearance(appearance);
    NativeVoxelScenePresentationApi {
        context: (bridge as *mut RuntimeVoxelScenePresentationBridge).cast(),
        project_scene,
        refresh_scene,
        destroy_scene,
        clear,
        project_scene_directional,
        update_scene_directional,
        read_material_mapping,
        set_level_of_detail,
        set_scatter,
        remove_scatter,
        set_scatter_exclusions,
        set_layer,
    }
}

unsafe extern "C" fn set_layer(
    context: *mut c_void,
    request: *const NativeVoxelSceneLayerRequest,
    output: *mut NativeVoxelScenePresentationReadout,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        output,
        error,
        |bridge: &mut RuntimeVoxelScenePresentationBridge| bridge.set_layer(*request),
    )
}

/// `serve`, with the call's time added to the voxel presentation attribution.
unsafe fn timed<Output>(
    context: *mut c_void,
    output: *mut Output,
    receipt: *mut NativeOperationErrorReceipt,
    operation: impl FnOnce(
        &mut RuntimeVoxelScenePresentationBridge,
    ) -> Result<Output, CsharpEngineServicesError>,
) -> i32 {
    serve(
        context,
        output,
        receipt,
        |bridge: &mut RuntimeVoxelScenePresentationBridge| {
            let started = Instant::now();
            let result = operation(bridge);
            let duration_us = started.elapsed().as_micros().min(u128::from(u64::MAX)) as u64;
            bridge.record_presentation_attribution(duration_us);
            result
        },
    )
}

unsafe extern "C" fn set_scatter(
    context: *mut c_void,
    request: *const NativeVoxelSceneScatterRequest,
    output: *mut NativeVoxelScenePresentationReadout,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    timed(context, output, error, |bridge| {
        bridge.set_scatter(&*request)
    })
}

unsafe extern "C" fn set_scatter_exclusions(
    context: *mut c_void,
    request: *const NativeVoxelSceneScatterExclusionRequest,
    output: *mut NativeVoxelScenePresentationReadout,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    timed(context, output, error, |bridge| {
        bridge.set_scatter_exclusions(&*request)
    })
}

unsafe extern "C" fn remove_scatter(
    context: *mut c_void,
    request: *const NativeVoxelSceneScatterRemoval,
    output: *mut NativeVoxelScenePresentationReadout,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    timed(context, output, error, |bridge| {
        bridge.remove_scatter(&*request)
    })
}

unsafe extern "C" fn set_level_of_detail(
    context: *mut c_void,
    request: *const NativeVoxelSceneLevelOfDetailRequest,
    output: *mut NativeVoxelScenePresentationReadout,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    timed(context, output, error, |bridge| {
        bridge.set_level_of_detail(*request)
    })
}

unsafe extern "C" fn project_scene(
    context: *mut c_void,
    request: *const NativeProjectVoxelSceneRequest,
    output: *mut NativeVoxelScenePresentationHandle,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    timed(context, output, error, |bridge| {
        bridge.project_scene(*request)
    })
}

unsafe extern "C" fn project_scene_directional(
    context: *mut c_void,
    request: *const NativeProjectVoxelSceneDirectionalRequest,
    output: *mut NativeVoxelScenePresentationHandle,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    timed(context, output, error, |bridge| {
        bridge.project_scene_directional(*request)
    })
}

unsafe extern "C" fn refresh_scene(
    context: *mut c_void,
    handle: NativeVoxelScenePresentationHandle,
    output: *mut NativeVoxelScenePresentationReadout,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    timed(context, output, error, |bridge| bridge.refresh(handle))
}

unsafe extern "C" fn update_scene_directional(
    context: *mut c_void,
    request: *const NativeUpdateVoxelScenePresentationDirectionalRequest,
    output: *mut NativeVoxelScenePresentationReadout,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    timed(context, output, error, |bridge| {
        bridge.update_directional(*request)
    })
}

unsafe extern "C" fn read_material_mapping(
    context: *mut c_void,
    handle: NativeVoxelScenePresentationHandle,
    output: *mut NativeVoxelSceneMaterialMappingResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        output,
        error,
        |bridge: &mut RuntimeVoxelScenePresentationBridge| bridge.read_material_mapping(handle),
    )
}

unsafe extern "C" fn destroy_scene(
    context: *mut c_void,
    handle: NativeVoxelScenePresentationHandle,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimeVoxelScenePresentationBridge| bridge.destroy(handle),
    )
}

unsafe extern "C" fn clear(
    context: *mut c_void,
    output: *mut NativeVoxelScenePresentationClearReceipt,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        output,
        error,
        |bridge: &mut RuntimeVoxelScenePresentationBridge| bridge.clear(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::composition::ABI_OK;
    use crate::{appearance::RuntimeAppearanceBridge, spatial::RuntimeSpatialBridge};
    use render_model::{MeshMaterialSlot, RenderDiff, ScatterFade, ScatterPatchDescriptor};
    use render_projection::RuntimeAppearanceCatalog;

    fn session_with_voxel(spatial: &mut RuntimeSpatialBridge) -> NativeSpatialSessionHandle {
        session_with_voxel_mode(spatial, NativeVoxelSurfaceMode::GreedyCubes)
    }

    fn session_with_voxel_mode(
        spatial: &mut RuntimeSpatialBridge,
        surface_mode: NativeVoxelSurfaceMode,
    ) -> NativeSpatialSessionHandle {
        let spatial_api = crate::spatial::api(spatial);
        let mut session = NativeSpatialSessionHandle::default();
        assert_eq!(
            unsafe {
                (spatial_api.create_session)(
                    spatial_api.context,
                    NativeSpatialSessionConfig {
                        collision_voxel_size: 1.0,
                        collision_chunk_size: 8,
                        voxel_surface_mode: surface_mode,
                    },
                    &mut session,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let voxel_api = crate::voxel::api(spatial);
        let edits = [NativeVoxelEdit {
            state: 0,
            kind: NativeVoxelEditKind::Set,
            address: NativeVoxelAddress { x: 0, y: 0, z: 0 },
            material_slot: 1,
        }];
        let mut receipt = NativeVoxelEditReceipt::default();
        let mut error = unsafe { std::mem::zeroed::<NativeOperationErrorReceipt>() };
        assert_eq!(
            unsafe {
                (voxel_api.apply_edits)(
                    voxel_api.context,
                    &NativeVoxelEditTransaction {
                        session,
                        edits: edits.as_ptr(),
                        edits_len: edits.len(),
                        ..Default::default()
                    },
                    &mut receipt,
                    &mut error,
                )
            },
            ABI_OK
        );
        assert_eq!(receipt.changed_voxels, 1);
        session
    }

    fn material(appearance: &mut RuntimeAppearanceBridge) -> NativeMaterialHandle {
        material_with_color(
            appearance,
            NativeColor {
                r: 0.25,
                g: 0.5,
                b: 0.75,
                a: 1.0,
            },
        )
    }

    fn material_with_color(
        appearance: &mut RuntimeAppearanceBridge,
        color: NativeColor,
    ) -> NativeMaterialHandle {
        material_with_glow(appearance, color, 0.0)
    }

    fn material_with_glow(
        appearance: &mut RuntimeAppearanceBridge,
        color: NativeColor,
        glow: f32,
    ) -> NativeMaterialHandle {
        created_material(appearance, material_request(color, glow))
    }

    fn material_request(color: NativeColor, glow: f32) -> NativeMaterialRequest {
        NativeMaterialRequest {
            texture_scale: NativeVec2::default(),
            texture_offset: NativeVec2::default(),
            stochastic_tiling: 0.0,
            shader: Default::default(),
            triplanar_sharpness: 0.0,
            color,
            texture: NativeRenderResourceReference::default(),
            roughness: 1.0,
            metalness: 0.0,
            normal_map: NativeRenderResourceReference::default(),
            normal_scale: 1.0,
            texture_tint: NativeColor {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: 1.0,
            },
            emission_color: NativeVec3 {
                x: 1.0,
                y: 0.5,
                z: 0.0,
            },
            emission_intensity: glow,
            double_sided: false,
            alpha_mode: NativeMaterialAlphaMode::Opaque,
            alpha_cutoff: 0.5,
            emission_map: Default::default(),
            occlusion_map: Default::default(),
            orm_map: Default::default(),
            occlusion_strength: 0.0,
            unlit: false,
            flat_shading: false,
            keep_dry: false,
            sinks_under_snow: false,
            billboard: Default::default(),
            wind_bend: 0.0,
            wind_flutter: 0.0,
            wind_bow: 0.0,
            water: Default::default(),
            translucent_shadow: false,
            screen_reflection: 0.0,
            foliage: Default::default(),
            refraction: 0.0,
            shadow_transmission: Default::default(),
        }
    }

    fn created_material(
        appearance: &mut RuntimeAppearanceBridge,
        request: NativeMaterialRequest,
    ) -> NativeMaterialHandle {
        let mut handle = NativeMaterialHandle::default();
        assert_eq!(
            unsafe {
                crate::appearance::create_material(
                    (appearance as *mut RuntimeAppearanceBridge).cast(),
                    request,
                    &mut handle,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        handle
    }

    /// A dual-contoured session holding a floor across four chunks of 8
    /// along x.
    fn four_chunk_floor(spatial: &mut RuntimeSpatialBridge) -> NativeSpatialSessionHandle {
        let session = session_with_voxel_mode(spatial, NativeVoxelSurfaceMode::DualContouring);
        lay_floor(spatial, session);
        session
    }

    /// A floor across four chunks of 8 along x.
    fn lay_floor(spatial: &mut RuntimeSpatialBridge, session: NativeSpatialSessionHandle) {
        let edits: Vec<_> = (0..32)
            .flat_map(|x| {
                (0..8).flat_map(move |z| {
                    (0..2).map(move |y| NativeVoxelEdit {
                        state: 0,
                        kind: NativeVoxelEditKind::Set,
                        address: NativeVoxelAddress { x, y, z },
                        material_slot: 1,
                    })
                })
            })
            .collect();
        apply_edits(spatial, session, &edits);
    }

    fn apply_edits(
        spatial: &mut RuntimeSpatialBridge,
        session: NativeSpatialSessionHandle,
        edits: &[NativeVoxelEdit],
    ) {
        let voxel = crate::voxel::api(spatial);
        let mut receipt = NativeVoxelEditReceipt::default();
        let mut error = unsafe { std::mem::zeroed::<NativeOperationErrorReceipt>() };
        assert_eq!(
            unsafe {
                (voxel.apply_edits)(
                    voxel.context,
                    &NativeVoxelEditTransaction {
                        session,
                        edits: edits.as_ptr(),
                        edits_len: edits.len(),
                        ..Default::default()
                    },
                    &mut receipt,
                    &mut error,
                )
            },
            ABI_OK
        );
    }

    #[test]
    fn far_cubes_know_which_of_their_materials_glow() {
        let mut spatial = RuntimeSpatialBridge::new();
        let session = session_with_voxel_mode(&mut spatial, NativeVoxelSurfaceMode::GreedyCubes);
        let mut appearance = RuntimeAppearanceBridge::over_content(
            RuntimeAppearanceCatalog::default(),
            BTreeMap::new(),
        );
        appearance.begin_call();
        let dark = material(&mut appearance);
        let lit = material_with_glow(&mut appearance, NativeColor::default(), 2.0);
        let mut bridge = RuntimeVoxelScenePresentationBridge::new(spatial.collision_source());
        bridge.bind_appearance(&mut appearance);
        bridge.bind_spatial(&mut spatial);
        bridge.begin_call();
        let bound = |materials: [NativeMaterialHandle; 3]| {
            let mut slot = 0;
            materials.map(|material| {
                slot += 1;
                NativeVoxelSceneMaterialBinding {
                    material_slot: slot,
                    material,
                }
            })
        };
        let bindings = bound([dark, lit, dark]);
        let presentation = bridge
            .project_scene(NativeProjectVoxelSceneRequest {
                session,
                materials: bindings.as_ptr(),
                materials_len: bindings.len(),
            })
            .unwrap();
        let source = spatial.collision_source();
        let glowing = || {
            let scene = source.scene(session).unwrap();
            scene.mesh_options().glowing.clone()
        };
        assert_eq!(glowing(), [2].into());
        // Another is lit and the first goes out.
        let bindings = bound([dark, dark, lit]);
        bridge
            .update_directional(NativeUpdateVoxelScenePresentationDirectionalRequest {
                presentation,
                materials: bindings.as_ptr(),
                materials_len: bindings.len(),
                face_materials: std::ptr::null(),
                face_materials_len: 0,
            })
            .unwrap();
        assert_eq!(glowing(), [3].into());
        // What a second presentation lights is lit until that goes.
        let bindings = bound([lit, dark, dark]);
        let other = bridge
            .project_scene(NativeProjectVoxelSceneRequest {
                session,
                materials: bindings.as_ptr(),
                materials_len: bindings.len(),
            })
            .unwrap();
        assert_eq!(glowing(), [1, 3].into());
        bridge.destroy(other).unwrap();
        assert_eq!(glowing(), [3].into());
    }

    /// What a product says of its material by its id, as of ground it has
    /// made soft, goes for the copies a scene and its scatter draw with.
    #[test]
    fn a_scene_says_whose_material_each_of_its_own_copies() {
        let mut spatial = RuntimeSpatialBridge::new();
        let session = session_with_voxel(&mut spatial);
        let mut appearance = RuntimeAppearanceBridge::over_content(
            RuntimeAppearanceCatalog::default(),
            BTreeMap::new(),
        );
        appearance.begin_call();
        let (mud, top) = (material(&mut appearance), material(&mut appearance));
        let id = |material: NativeMaterialHandle| {
            (appearance.call.state.material_id(material.value)).map(str::to_owned)
        };
        let expected = BTreeSet::from([id(mud), id(top)]);
        assert_eq!(expected.len(), 2);
        let mut bridge = RuntimeVoxelScenePresentationBridge::new(spatial.collision_source());
        bridge.bind_appearance(&mut appearance);
        bridge.bind_spatial(&mut spatial);
        bridge.begin_call();
        let materials = [NativeVoxelSceneMaterialBinding {
            material_slot: 1,
            material: mud,
        }];
        let faces = [NativeVoxelSceneFaceMaterialBinding {
            material_slot: 1,
            variant: 0,
            face: NativeSpatialFace::PosY,
            material: top,
        }];
        bridge
            .project_scene_directional(NativeProjectVoxelSceneDirectionalRequest {
                session,
                materials: materials.as_ptr(),
                materials_len: materials.len(),
                face_materials: faces.as_ptr(),
                face_materials_len: faces.len(),
            })
            .unwrap();
        let ops = bridge.frames.iter().flat_map(|frame| &frame.ops);
        let copied: BTreeSet<_> = ops
            .filter_map(|op| match op {
                RenderDiff::DefineMaterial { material } => Some(material.copy_of.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(copied, expected);
    }

    #[test]
    fn near_cubes_have_the_relief_of_their_material_until_it_is_switched_off() {
        let mut spatial = RuntimeSpatialBridge::new();
        let session = session_with_voxel_mode(&mut spatial, NativeVoxelSurfaceMode::GreedyCubes);
        lay_floor(&mut spatial, session);
        let mut appearance = RuntimeAppearanceBridge::over_content(
            RuntimeAppearanceCatalog::default(),
            BTreeMap::new(),
        );
        appearance.begin_call();
        let stone = material(&mut appearance);
        let picture = "#.\n..";
        let relief = NativeCubeReliefRequest {
            material: stone,
            picture: NativeUtf8Slice {
                bytes: picture.as_ptr(),
                len: picture.len(),
            },
            border: 0,
            wear: 0.0,
        };
        let context = (&mut appearance as *mut RuntimeAppearanceBridge).cast();
        let set = |relief| unsafe {
            crate::appearance::set_cube_relief(context, &relief, std::ptr::null_mut())
        };
        assert_eq!(set(relief), ABI_OK);
        // Of a material that is not there it is refused.
        let gone = NativeMaterialHandle { value: 9_999 };
        assert_ne!(
            set(NativeCubeReliefRequest {
                material: gone,
                ..relief
            }),
            ABI_OK
        );
        let mut bridge = RuntimeVoxelScenePresentationBridge::new(spatial.collision_source());
        bridge.bind_appearance(&mut appearance);
        bridge.bind_spatial(&mut spatial);
        bridge.begin_call();
        let bindings = [NativeVoxelSceneMaterialBinding {
            material_slot: 1,
            material: stone,
        }];
        bridge
            .project_scene(NativeProjectVoxelSceneRequest {
                session,
                materials: bindings.as_ptr(),
                materials_len: bindings.len(),
            })
            .unwrap();
        // A half cube takes the two pixels of the smallest cube up to 2.5 m.
        bridge.set_smallest_cube(0.0, true).unwrap();
        let source = spatial.collision_source();
        let faces = |bridge: &mut RuntimeVoxelScenePresentationBridge, done: bool| {
            for _ in 0..2_000 {
                bridge.begin_call();
                bridge
                    .settle_level_of_detail(standing([4.0, 4.0, 4.0]))
                    .unwrap();
                let ops = bridge.frames.iter().flat_map(|frame| &frame.ops);
                let meshed: Vec<_> = ops
                    .filter_map(|op| match op {
                        RenderDiff::ReplaceMeshPayload { payload, .. } => {
                            Some(payload.layout.index_count)
                        }
                        _ => None,
                    })
                    .collect();
                if !meshed.is_empty() || done {
                    return meshed;
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            panic!("nothing was drawn anew");
        };
        let whole = {
            let scene = source.scene(session).unwrap();
            scene.mesh_chunk([0, 0, 0]).expect("a chunk").index_count()
        };
        let carved = faces(&mut bridge, false);
        assert_eq!(carved.len(), 2, "a chunk and its seam: {carved:?}");
        assert!(carved[0] > 4 * whole, "{carved:?} of {whole}");
        assert!(faces(&mut bridge, true).is_empty());
        bridge.begin_call();
        bridge.set_smallest_cube(0.0, false).unwrap();
        assert_eq!(faces(&mut bridge, false), [whole]);
    }

    /// A game draws its land again in the call that moves the origin, before
    /// its camera has followed: the pieces stay and only move.
    #[test]
    fn far_cubes_stay_as_the_origin_moves_before_the_camera_does() {
        let mut spatial = RuntimeSpatialBridge::new();
        let session = session_with_voxel_mode(&mut spatial, NativeVoxelSurfaceMode::GreedyCubes);
        let mut appearance = RuntimeAppearanceBridge::over_content(
            RuntimeAppearanceCatalog::default(),
            BTreeMap::new(),
        );
        appearance.begin_call();
        let stone = material(&mut appearance);
        let mut bridge = RuntimeVoxelScenePresentationBridge::new(spatial.collision_source());
        bridge.bind_appearance(&mut appearance);
        bridge.bind_spatial(&mut spatial);
        bridge.begin_call();
        let bindings = [NativeVoxelSceneMaterialBinding {
            material_slot: 1,
            material: stone,
        }];
        let presentation = bridge
            .project_scene(NativeProjectVoxelSceneRequest {
                session,
                materials: bindings.as_ptr(),
                materials_len: bindings.len(),
            })
            .unwrap();
        bridge.set_smallest_cube(1.0, true).unwrap();
        lay_floor(&mut spatial, session);
        for _ in 0..2_000 {
            spatial.settle_deferred_residency();
            let scene = spatial.collision_source().scene(session).unwrap();
            if scene.chunks_ahead_of_levels().count() == 0 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        // Seen from either end of the floor, the other end is a wide piece.
        let mut origin_x = 0;
        for (target_cell_x, at) in [(64, 0.0), (-128, 32.0)] {
            for _ in 0..20 {
                bridge.begin_call();
                bridge.refresh(presentation).unwrap();
                bridge
                    .settle_level_of_detail(standing([at - origin_x as f64, 4.0, 4.0]))
                    .unwrap();
            }
            assert_eq!(bridge.refresh(presentation).unwrap().coarse_chunk_count, 1);

            bridge.begin_call();
            let world_origin = crate::world_origin::api(&mut spatial);
            let request = NativeWorldOriginPrepareRequest {
                session,
                target_cell_x,
                target_cell_y: 0,
                target_cell_z: 0,
                entities: std::ptr::null(),
                entities_len: 0,
                exclude_outside_envelope: false,
            };
            let mut prepared = NativeWorldOriginPreparedHandle::default();
            let mut receipt = NativeWorldOriginCommitReceipt::default();
            let none = std::ptr::null_mut();
            // SAFETY: the bridge outlives both calls.
            unsafe {
                let context = world_origin.context;
                assert_eq!(
                    (world_origin.prepare)(context, &request, &mut prepared, none),
                    ABI_OK
                );
                let commit = NativeWorldOriginCommitRequest { prepared };
                assert_eq!(
                    (world_origin.commit)(context, commit, &mut receipt, none),
                    ABI_OK
                );
            }
            origin_x = target_cell_x;
            bridge.refresh(presentation).unwrap();
            bridge
                .settle_level_of_detail(standing([at - origin_x as f64, 4.0, 4.0]))
                .unwrap();
            let ops: Vec<_> = (bridge.frames.iter().flat_map(|frame| &frame.ops)).collect();
            assert!(ops.len() >= 3, "{ops:?}");
            let moves = |op: &&RenderDiff| matches!(op, RenderDiff::Update { .. });
            assert!(ops.iter().all(moves), "{ops:?}");
        }
    }

    #[test]
    fn far_cubes_draw_from_their_levels_which_follow_an_edit_by_themselves() {
        let mut spatial = RuntimeSpatialBridge::new();
        let session = session_with_voxel_mode(&mut spatial, NativeVoxelSurfaceMode::GreedyCubes);
        let mut appearance = RuntimeAppearanceBridge::over_content(
            RuntimeAppearanceCatalog::default(),
            BTreeMap::new(),
        );
        appearance.begin_call();
        let stone = material(&mut appearance);
        let mut bridge = RuntimeVoxelScenePresentationBridge::new(spatial.collision_source());
        bridge.bind_appearance(&mut appearance);
        bridge.bind_spatial(&mut spatial);
        bridge.begin_call();
        let bindings = [NativeVoxelSceneMaterialBinding {
            material_slot: 1,
            material: stone,
        }];
        let presentation = bridge
            .project_scene(NativeProjectVoxelSceneRequest {
                session,
                materials: bindings.as_ptr(),
                materials_len: bindings.len(),
            })
            .unwrap();
        // Set before the world is there, and before anyone looks at it.
        bridge.set_smallest_cube(1.0, true).unwrap();
        lay_floor(&mut spatial, session);
        let source = spatial.collision_source();
        let settled = |spatial: &mut RuntimeSpatialBridge| {
            for _ in 0..2_000 {
                spatial.settle_deferred_residency();
                let scene = source.scene(session).unwrap();
                if scene.chunks_ahead_of_levels().count() == 0 {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            panic!("the levels never took the floor in");
        };
        settled(&mut spatial);
        bridge.begin_call();
        bridge.refresh(presentation).unwrap();
        bridge.settle_level_of_detail(None).unwrap();
        // Nobody looks yet, and it is small: every chunk is sent.
        let in_full = |bridge: &RuntimeVoxelScenePresentationBridge, chunk| {
            let instance = presentation_instance_id(presentation.value);
            let projector = &bridge.state.projector;
            projector.chunk_handle(&instance, [chunk, 0, 0]).is_some()
        };
        assert!((0..4).all(|chunk| in_full(&bridge, chunk)));

        // A cube a metre wide takes a pixel at 10 m: chunks 0 and 1 are near,
        // and the section over 2 and 3 beyond 10 x 1.1.
        bridge.begin_call();
        bridge
            .settle_level_of_detail(standing([0.0, 4.0, 4.0]))
            .unwrap();
        assert!(!bridge.frames.is_empty());
        assert_eq!(
            [0, 1, 2, 3].map(|chunk| in_full(&bridge, chunk)),
            [true, true, false, false]
        );
        assert_eq!(bridge.refresh(presentation).unwrap().coarse_chunk_count, 1);
        bridge.begin_call();
        bridge
            .settle_level_of_detail(standing([0.0, 4.0, 4.0]))
            .unwrap();
        assert!(bridge.frames.is_empty());

        // Every cube, and back: what takes the other's place is told from what
        // is new, so that the renderer changes them over a moment.
        for (pixels, coarse) in [(0.0, 0), (1.0, 1)] {
            bridge.begin_call();
            bridge.set_smallest_cube(pixels, true).unwrap();
            for _ in 0..20 {
                if !bridge.frames.is_empty() {
                    break;
                }
                bridge
                    .settle_level_of_detail(standing([0.0, 4.0, 4.0]))
                    .unwrap();
            }
            let ops = || bridge.frames.iter().flat_map(|frame| &frame.ops);
            let ops_of = |kind: fn(&RenderDiff) -> bool| ops().filter(|op| kind(op)).count();
            assert!(ops_of(|op| matches!(op, RenderDiff::Create { .. })) > 0);
            assert!(ops_of(|op| matches!(op, RenderDiff::Destroy { .. })) > 0);
            assert_eq!(
                ops_of(|op| matches!(op, RenderDiff::ChangeDetail { .. })),
                1,
                "{pixels}"
            );
            assert_eq!(
                bridge.refresh(presentation).unwrap().coarse_chunk_count,
                coarse
            );
        }

        // The far half goes; nobody refreshes, and it is drawn no longer.
        let edits: Vec<_> = (16..32)
            .flat_map(|x| (0..8).flat_map(move |z| (0..2).map(move |y| [x, y, z])))
            .map(|[x, y, z]| NativeVoxelEdit {
                state: 0,
                kind: NativeVoxelEditKind::Clear,
                address: NativeVoxelAddress { x, y, z },
                material_slot: 0,
            })
            .collect();
        apply_edits(&mut spatial, session, &edits);
        settled(&mut spatial);
        // Its seams are made over some updates.
        for _ in 0..20 {
            bridge.begin_call();
            bridge
                .settle_level_of_detail(standing([0.0, 4.0, 4.0]))
                .unwrap();
            if !bridge.frames.is_empty() {
                break;
            }
        }
        assert!(!bridge.frames.is_empty());
        assert_eq!(bridge.refresh(presentation).unwrap().coarse_chunk_count, 0);

        // Of a wide scene nobody looks at, no chunk is sent in full.
        let row: Vec<_> = (0..SMALL_SCENE_CHUNKS as i64)
            .map(|chunk| NativeVoxelEdit {
                state: 0,
                kind: NativeVoxelEditKind::Set,
                address: NativeVoxelAddress {
                    x: 0,
                    y: 0,
                    z: 8 * (chunk + 1),
                },
                material_slot: 1,
            })
            .collect();
        apply_edits(&mut spatial, session, &row);
        settled(&mut spatial);
        bridge.state.viewer = None;
        for _ in 0..40 {
            bridge.begin_call();
            bridge.settle_level_of_detail(None).unwrap();
        }
        assert!((0..2).all(|chunk| !in_full(&bridge, chunk)));
    }

    #[test]
    fn distant_chunks_draw_coarse_from_the_primary_camera_until_turned_off() {
        let mut spatial = RuntimeSpatialBridge::new();
        let session = four_chunk_floor(&mut spatial);
        let mut appearance = RuntimeAppearanceBridge::over_content(
            RuntimeAppearanceCatalog::default(),
            BTreeMap::new(),
        );
        appearance.begin_call();
        let stone = material(&mut appearance);
        let mut bridge = RuntimeVoxelScenePresentationBridge::new(spatial.collision_source());
        bridge.bind_appearance(&mut appearance);
        bridge.bind_spatial(&mut spatial);
        bridge.begin_call();
        let bindings = [NativeVoxelSceneMaterialBinding {
            material_slot: 1,
            material: stone,
        }];
        let presentation = bridge
            .project_scene(NativeProjectVoxelSceneRequest {
                session,
                materials: bindings.as_ptr(),
                materials_len: bindings.len(),
            })
            .unwrap();
        let lod = |coarse_distance| NativeVoxelSceneLevelOfDetailRequest {
            presentation,
            coarse_distance,
        };
        // No camera has been seen yet, so nothing is coarse; the scene
        // keeps its coarse meshes from now on.
        assert_eq!(
            bridge
                .set_level_of_detail(lod(10.0))
                .unwrap()
                .coarse_chunk_count,
            0
        );
        assert!(spatial
            .collision_source()
            .scene(session)
            .unwrap()
            .keeps_coarse_meshes());
        let replaced = |frames: &[RenderFrameDiff]| {
            frames
                .iter()
                .flat_map(|frame| &frame.ops)
                .filter(|operation| matches!(operation, RenderDiff::ReplaceMeshPayload { .. }))
                .count()
        };
        let before = bridge.frames.len();
        bridge
            .settle_level_of_detail(standing([0.0, 4.0, 4.0]))
            .unwrap();
        // Chunks 2 and 3 lie beyond 10 × 1.1.
        assert_eq!(replaced(&bridge.frames[before..]), 2);

        // The same viewer, or a call without a primary camera, changes nothing.
        for viewer in [standing([0.0, 4.0, 4.0]), None] {
            bridge.begin_call();
            bridge.settle_level_of_detail(viewer).unwrap();
            assert!(bridge.frames.is_empty());
        }

        bridge.begin_call();
        assert_eq!(bridge.refresh(presentation).unwrap().coarse_chunk_count, 2);
        // Setting the distance again, or to one that moves no chunk, projects
        // nothing.
        bridge.begin_call();
        for distance in [10.0, 10.5] {
            assert_eq!(
                bridge
                    .set_level_of_detail(lod(distance))
                    .unwrap()
                    .coarse_chunk_count,
                2
            );
        }
        assert!(bridge.frames.is_empty());
        bridge.begin_call();
        let off = bridge.set_level_of_detail(lod(0.0)).unwrap();
        assert_eq!(off.coarse_chunk_count, 0);
        assert_eq!(replaced(&bridge.frames), 2);
        // The scene keeps coarse meshes only while a presentation draws
        // them.
        assert!(!spatial
            .collision_source()
            .scene(session)
            .unwrap()
            .keeps_coarse_meshes());
    }

    #[test]
    fn a_refresh_after_several_edits_projects_only_their_chunks() {
        let mut spatial = RuntimeSpatialBridge::new();
        let session = four_chunk_floor(&mut spatial);
        let mut appearance = RuntimeAppearanceBridge::over_content(
            RuntimeAppearanceCatalog::default(),
            BTreeMap::new(),
        );
        appearance.begin_call();
        let stone = material(&mut appearance);
        let mut bridge = RuntimeVoxelScenePresentationBridge::new(spatial.collision_source());
        bridge.bind_appearance(&mut appearance);
        bridge.begin_call();
        let bindings = [NativeVoxelSceneMaterialBinding {
            material_slot: 1,
            material: stone,
        }];
        let presentation = bridge
            .project_scene(NativeProjectVoxelSceneRequest {
                session,
                materials: bindings.as_ptr(),
                materials_len: bindings.len(),
            })
            .unwrap();
        // Projecting the scene compared every chunk; a refresh without a
        // change compares none.
        let unchanged = bridge.refresh(presentation).unwrap();
        assert!(!unchanged.projected_every_chunk);
        assert_eq!(unchanged.projected_chunk_count, 0);

        // Two edits inside chunk 0 before the next refresh.
        let voxel = crate::voxel::api(&mut spatial);
        for x in [2, 4] {
            let edit = NativeVoxelEdit {
                state: 0,
                kind: NativeVoxelEditKind::Clear,
                address: NativeVoxelAddress { x, y: 1, z: 4 },
                material_slot: 0,
            };
            let mut receipt = NativeVoxelEditReceipt::default();
            let mut error = unsafe { std::mem::zeroed::<NativeOperationErrorReceipt>() };
            assert_eq!(
                unsafe {
                    (voxel.apply_edits)(
                        voxel.context,
                        &NativeVoxelEditTransaction {
                            session,
                            edits: &edit,
                            edits_len: 1,
                            ..Default::default()
                        },
                        &mut receipt,
                        &mut error,
                    )
                },
                ABI_OK
            );
            assert_eq!(receipt.rebuilt_mesh_chunks, 1);
        }
        bridge.begin_call();
        let edited = bridge.refresh(presentation).unwrap();
        assert!(!edited.projected_every_chunk);
        assert_eq!(edited.projected_chunk_count, 1);
        assert_eq!(edited.published_mesh_count, 1);
        assert_eq!(edited.coarse_planned_count, 0);
    }

    /// A primary camera at `world`, with no backdrop link.
    fn standing(world: [f64; 3]) -> Option<PresentationViewer> {
        Some(PresentationViewer {
            world,
            backdrop: None,
            sight: SIGHT,
        })
    }

    /// A metre takes a pixel 10 m away.
    const SIGHT: Sight = Sight {
        pixels_a_metre: 10.0,
        orthographic: false,
        drawn_pixel: 1.0,
        zoom: None,
    };

    #[test]
    fn cubes_keep_their_size_on_the_screen_at_any_angle_and_scale() {
        let eye = [3.0, 4.0, 5.0];
        let near = SIGHT.cubes(eye, 0.5, 2.0);
        assert_eq!((near.viewer, near.coarse_distance), (eye, 2.5));
        // None smaller than a pixel drawn, and no change to larger ones.
        let coarse = Sight {
            drawn_pixel: 4.0,
            ..SIGHT
        };
        assert_eq!(coarse.cubes(eye, 0.5, 2.0).coarse_distance, 1.25);
        assert_eq!(
            coarse.cubes(eye, 0.5, 5.0),
            SIGHT.cubes(eye, 0.5, 5.0),
            "larger than that"
        );
        // Seen without perspective, a cube takes 5 pixels wherever it is: all
        // of a scene is near, or none is.
        let flat = Sight {
            orthographic: true,
            ..SIGHT
        };
        let far_corner = |level: VoxelLevelOfDetail| level.viewer[1] - 1000.0;
        let wide = flat.cubes(eye, 0.5, 6.0);
        assert!(far_corner(wide) > wide.coarse_distance * 1.1);
        let full = flat.cubes(eye, 0.5, 4.0);
        assert!(full.viewer[1] + 1000.0 < full.coarse_distance);
    }

    #[test]
    fn a_backdrop_presentation_draws_coarse_by_distance_from_the_backdrop_eye() {
        let mut spatial = RuntimeSpatialBridge::new();
        let session = four_chunk_floor(&mut spatial);
        let mut appearance = RuntimeAppearanceBridge::over_content(
            RuntimeAppearanceCatalog::default(),
            BTreeMap::new(),
        );
        appearance.begin_call();
        let stone = material(&mut appearance);
        let mut bridge = RuntimeVoxelScenePresentationBridge::new(spatial.collision_source());
        bridge.bind_appearance(&mut appearance);
        bridge.bind_spatial(&mut spatial);
        bridge.begin_call();
        let bindings = [NativeVoxelSceneMaterialBinding {
            material_slot: 1,
            material: stone,
        }];
        let presentation = bridge
            .project_scene(NativeProjectVoxelSceneRequest {
                session,
                materials: bindings.as_ptr(),
                materials_len: bindings.len(),
            })
            .unwrap();
        bridge
            .set_layer(NativeVoxelSceneLayerRequest {
                presentation,
                layer: NativeRenderLayer::Backdrop,
            })
            .unwrap();
        bridge
            .set_level_of_detail(NativeVoxelSceneLevelOfDetailRequest {
                presentation,
                coarse_distance: 10.0,
            })
            .unwrap();
        // The chunks a settle projects again, and how many are coarse after.
        let settle = |bridge: &mut RuntimeVoxelScenePresentationBridge, viewer| {
            bridge.begin_call();
            bridge.settle_level_of_detail(viewer).unwrap();
            let replaced = bridge
                .frames
                .iter()
                .flat_map(|frame| &frame.ops)
                .filter(|operation| matches!(operation, RenderDiff::ReplaceMeshPayload { .. }))
                .count();
            bridge.begin_call();
            let coarse = bridge.refresh(presentation).unwrap().coarse_chunk_count;
            (replaced, coarse)
        };
        // Without a link the world camera's place says nothing about the
        // backdrop: however far away, every chunk stays full.
        assert_eq!(settle(&mut bridge, standing([5000.0, 4.0, 4.0])), (0, 0));
        // Linked, the backdrop's eye at the floor's near end: chunks 2 and 3
        // lie beyond 10 × 1.1 backdrop units.
        let linked = |eye| {
            Some(PresentationViewer {
                world: [5000.0, 4.0, 4.0],
                backdrop: Some(eye),
                sight: SIGHT,
            })
        };
        assert_eq!(settle(&mut bridge, linked([0.0, 4.0, 4.0])), (2, 2));
        // The link moves the eye to the far end: chunks 0 and 1 go coarse,
        // 2 and 3 full.
        assert_eq!(settle(&mut bridge, linked([32.0, 4.0, 4.0])), (4, 2));
        // Clearing the link draws it full again.
        assert_eq!(settle(&mut bridge, standing([5000.0, 4.0, 4.0])), (2, 0));
    }

    /// A card mesh (a 0.2 × 0.5 m quad) as a static mesh appearance.
    fn card_appearance(
        appearance: &mut RuntimeAppearanceBridge,
        material: NativeMaterialHandle,
    ) -> NativeAppearanceHandle {
        let positions = [
            NativeVec3 {
                x: -0.1,
                y: 0.0,
                z: 0.0,
            },
            NativeVec3 {
                x: 0.1,
                y: 0.0,
                z: 0.0,
            },
            NativeVec3 {
                x: 0.1,
                y: 0.5,
                z: 0.0,
            },
            NativeVec3 {
                x: -0.1,
                y: 0.5,
                z: 0.0,
            },
        ];
        let normals = [NativeVec3 {
            x: 0.0,
            y: 0.0,
            z: 1.0,
        }; 4];
        let indices = [0u32, 1, 2, 0, 2, 3];
        let groups = [NativeMeshGroup {
            material_slot: 0,
            start: 0,
            count: 6,
        }];
        let bindings = [NativeMeshMaterialBinding {
            material_slot: 0,
            material,
        }];
        let request = NativeMeshResourceCreateRequest {
            positions: positions.as_ptr(),
            positions_len: positions.len(),
            normals: normals.as_ptr(),
            normals_len: normals.len(),
            uvs: std::ptr::null(),
            uvs_len: 0,
            colors: std::ptr::null(),
            colors_len: 0,
            indices: indices.as_ptr(),
            indices_len: indices.len(),
            groups: groups.as_ptr(),
            groups_len: groups.len(),
            bindings: bindings.as_ptr(),
            bindings_len: bindings.len(),
            layer_weights: std::ptr::null(),
            layer_weights_len: 0,
            layer_palette: std::ptr::null(),
            layer_palette_len: 0,
            billboard: false,
            deferred: false,
            product_data: std::ptr::null(),
            product_data_len: 0,
        };
        let resource =
            unsafe { crate::render_resources::create_generated_mesh(appearance, &request) }
                .unwrap();
        let mut handle = NativeAppearanceHandle::default();
        let mut error = unsafe { std::mem::zeroed::<NativeOperationErrorReceipt>() };
        assert_eq!(
            unsafe {
                crate::appearance::create_mesh_appearance(
                    (appearance as *mut RuntimeAppearanceBridge).cast(),
                    resource,
                    &mut handle,
                    &mut error,
                )
            },
            ABI_OK
        );
        handle
    }

    #[test]
    fn a_scatter_grows_copies_around_the_primary_camera_and_holds_its_appearance() {
        let mut spatial = RuntimeSpatialBridge::new();
        let session = session_with_voxel_mode(&mut spatial, NativeVoxelSurfaceMode::DualContouring);
        // A floor across four chunks of 8 along x, its top 2 m up.
        let edits: Vec<_> = (0..32)
            .flat_map(|x| {
                (0..8).flat_map(move |z| {
                    (0..2).map(move |y| NativeVoxelEdit {
                        state: 0,
                        kind: NativeVoxelEditKind::Set,
                        address: NativeVoxelAddress { x, y, z },
                        material_slot: 1,
                    })
                })
            })
            .collect();
        let voxel = crate::voxel::api(&mut spatial);
        let mut receipt = NativeVoxelEditReceipt::default();
        let mut error = unsafe { std::mem::zeroed::<NativeOperationErrorReceipt>() };
        assert_eq!(
            unsafe {
                (voxel.apply_edits)(
                    voxel.context,
                    &NativeVoxelEditTransaction {
                        session,
                        edits: edits.as_ptr(),
                        edits_len: edits.len(),
                        ..Default::default()
                    },
                    &mut receipt,
                    &mut error,
                )
            },
            ABI_OK
        );
        let mut appearance = RuntimeAppearanceBridge::over_content(
            RuntimeAppearanceCatalog::default(),
            BTreeMap::new(),
        );
        appearance.begin_call();
        let stone = material(&mut appearance);
        let blades = material(&mut appearance);
        let card = card_appearance(&mut appearance, blades);
        let mut bridge = RuntimeVoxelScenePresentationBridge::new(spatial.collision_source());
        bridge.bind_appearance(&mut appearance);
        bridge.begin_call();
        let bindings = [NativeVoxelSceneMaterialBinding {
            material_slot: 1,
            material: stone,
        }];
        let presentation = bridge
            .project_scene(NativeProjectVoxelSceneRequest {
                session,
                materials: bindings.as_ptr(),
                materials_len: bindings.len(),
            })
            .unwrap();
        let slots = [1u32];
        let request = NativeVoxelSceneScatterRequest {
            presentation,
            scatter: 3,
            appearance: card,
            material: blades,
            slots: slots.as_ptr(),
            slots_len: slots.len(),
            density: 2.0,
            radius: 10.0,
            fade: 3.0,
            scale_min: 0.8,
            scale_max: 1.2,
            tint_low: NativeVec3 {
                x: 0.8,
                y: 0.9,
                z: 0.7,
            },
            tint_high: NativeVec3 {
                x: 1.0,
                y: 1.0,
                z: 1.0,
            },
            slope_limit_degrees: 40.0,
            align: 0.3,
            casts_shadows: false,
            maximum_instances: 100_000,
            seed: 5,
        };
        // No camera has been seen yet, so nothing grows; the mesh the copies
        // will draw is defined with this call.
        let readout = bridge.set_scatter(&request).unwrap();
        assert_eq!(readout.scatter_patch_count, 0);
        appearance.settle_call();
        assert!(appearance
            .call
            .render_ops()
            .iter()
            .any(|operation| matches!(
                operation,
                RenderDiff::DefineStaticMesh { asset } if asset.payload.groups.len() == 1
            )));
        appearance.warn_missing_references();
        appearance.begin_call();
        let patches = |frames: &[RenderFrameDiff]| -> Vec<ScatterPatchDescriptor> {
            frames
                .iter()
                .flat_map(|frame| &frame.ops)
                .filter_map(|operation| match operation {
                    RenderDiff::CreateScatterPatch { patch, .. } => Some(patch.clone()),
                    _ => None,
                })
                .collect()
        };
        assert!(bridge.frames.iter().flat_map(|frame| &frame.ops).any(|operation| matches!(
            operation,
            RenderDiff::DefineMaterial { material } if material.id == "material/voxel-scatter-1-3"
        )));
        let before = bridge.frames.len();
        bridge
            .settle_level_of_detail(standing([4.0, 3.0, 4.0]))
            .unwrap();
        let grown = patches(&bridge.frames[before..]);
        // Chunks 0 and 1 lie within 10 m.
        assert_eq!(grown.len(), 2);
        assert!(grown.iter().all(|patch| patch.material_overrides
            == [MeshMaterialSlot {
                slot: 0,
                material: "material/voxel-scatter-1-3".into(),
            }]
            && patch.fade
                == ScatterFade {
                    start: 7.0,
                    end: 10.0,
                    ..ScatterFade::default()
                }
            && patch.shadow_casting == render_model::ShadowCasting::None
            && !patch.instances.is_empty()));

        // The readout counts them; the appearance is held while they grow.
        bridge.begin_call();
        let readout = bridge.refresh(presentation).unwrap();
        assert_eq!(readout.scatter_patch_count, 2);
        assert_eq!(
            readout.scatter_instance_count,
            grown
                .iter()
                .map(|patch| patch.instances.len() as u64)
                .sum::<u64>()
        );

        // A box over chunk 0's ground keeps it bare; clearing it grows it
        // again.
        let total = readout.scatter_instance_count;
        let exclude = |bridge: &mut RuntimeVoxelScenePresentationBridge,
                       boxes: &[NativeVoxelSceneScatterExclusion]| {
            bridge.begin_call();
            let readout = bridge
                .set_scatter_exclusions(&NativeVoxelSceneScatterExclusionRequest {
                    presentation,
                    exclusions: boxes.as_ptr(),
                    exclusions_len: boxes.len(),
                })
                .unwrap();
            readout.scatter_instance_count
        };
        let floor = NativeVoxelSceneScatterExclusion {
            min: NativeVec3 {
                x: 0.0,
                y: 1.0,
                z: 0.0,
            },
            max: NativeVec3 {
                x: 8.0,
                y: 3.0,
                z: 8.0,
            },
        };
        let excluded = exclude(&mut bridge, &[floor]);
        assert!(
            grown
                .iter()
                .any(|patch| patch.instances.len() as u64 == excluded),
            "only chunk 1 grows: {excluded} of {total}"
        );
        assert_eq!(exclude(&mut bridge, &[]), total);

        // Walking to the far end places ahead and removes behind.
        bridge.begin_call();
        bridge
            .settle_level_of_detail(standing([28.0, 3.0, 4.0]))
            .unwrap();
        assert_eq!(patches(&bridge.frames).len(), 2);

        // Removing the scatter removes its copies and lets the appearance go.
        bridge.begin_call();
        let readout = bridge
            .remove_scatter(&NativeVoxelSceneScatterRemoval {
                presentation,
                scatter: 3,
            })
            .unwrap();
        assert_eq!(readout.scatter_patch_count, 0);
        assert_eq!(
            bridge
                .frames
                .iter()
                .flat_map(|frame| &frame.ops)
                .filter(|operation| matches!(operation, RenderDiff::Destroy { .. }))
                .count(),
            2
        );

        // A scatter naming only slots past the limit grows nothing, and is
        // warned of once.
        let sink = runtime_diagnostics::RuntimeDiagnosticsSink::new(Default::default())
            .expect("diagnostics sink");
        bridge.bind_diagnostics_sink(sink.clone());
        let nowhere = [70_000u32];
        let nowhere = NativeVoxelSceneScatterRequest {
            slots: nowhere.as_ptr(),
            slots_len: nowhere.len(),
            ..request
        };
        bridge.begin_call();
        for _ in 0..2 {
            bridge.set_scatter(&nowhere).unwrap();
        }
        bridge
            .settle_level_of_detail(standing([28.0, 3.0, 4.0]))
            .unwrap();
        assert!(patches(&bridge.frames).is_empty());
        bridge.begin_call();
        bridge
            .remove_scatter(&NativeVoxelSceneScatterRemoval {
                presentation,
                scatter: 3,
            })
            .unwrap();
        assert_eq!(
            sink.snapshot()
                .events
                .iter()
                .filter(|event| event.code() == "CSHARP_VOXEL_SCENE_SCATTER")
                .count(),
            1
        );
        assert_eq!(
            unsafe {
                crate::appearance::destroy_appearance(
                    (&mut appearance as *mut RuntimeAppearanceBridge).cast(),
                    card,
                    &mut error,
                )
            },
            ABI_OK
        );
    }

    #[test]
    fn palette_can_precede_voxels_and_survive_removal_and_reintroduction() {
        let mut spatial = RuntimeSpatialBridge::new();
        let session = session_with_voxel(&mut spatial);
        let mut appearance = RuntimeAppearanceBridge::over_content(
            RuntimeAppearanceCatalog::default(),
            BTreeMap::new(),
        );
        appearance.begin_call();
        let first = material(&mut appearance);
        let second = material_with_color(
            &mut appearance,
            NativeColor {
                r: 1.0,
                g: 0.0,
                b: 0.0,
                a: 1.0,
            },
        );
        let mut bridge = RuntimeVoxelScenePresentationBridge::new(spatial.collision_source());
        bridge.bind_appearance(&mut appearance);
        bridge.begin_call();
        let bindings = [
            NativeVoxelSceneMaterialBinding {
                material_slot: 1,
                material: first,
            },
            NativeVoxelSceneMaterialBinding {
                material_slot: 2,
                material: second,
            },
        ];
        let faces = [NativeVoxelSceneFaceMaterialBinding {
            variant: 0,
            material_slot: 2,
            face: NativeSpatialFace::PosY,
            material: first,
        }];
        let presentation = bridge
            .project_scene_directional(NativeProjectVoxelSceneDirectionalRequest {
                session,
                materials: bindings.as_ptr(),
                materials_len: bindings.len(),
                face_materials: faces.as_ptr(),
                face_materials_len: faces.len(),
            })
            .expect("unused palette entry and override are retained");
        let voxel = crate::voxel::api(&mut spatial);
        for kind in [
            NativeVoxelEditKind::Set,
            NativeVoxelEditKind::Clear,
            NativeVoxelEditKind::Set,
        ] {
            let edits = [NativeVoxelEdit {
                state: 0,
                kind,
                address: NativeVoxelAddress { x: 2, y: 0, z: 0 },
                material_slot: 2,
            }];
            let mut receipt = NativeVoxelEditReceipt::default();
            let mut error = unsafe { std::mem::zeroed::<NativeOperationErrorReceipt>() };
            assert_eq!(
                unsafe {
                    (voxel.apply_edits)(
                        voxel.context,
                        &NativeVoxelEditTransaction {
                            session,
                            edits: edits.as_ptr(),
                            edits_len: edits.len(),
                            ..Default::default()
                        },
                        &mut receipt,
                        &mut error,
                    )
                },
                ABI_OK
            );
            assert_eq!(bridge.refresh(presentation).unwrap().material_count, 2);
        }
        let mapping = bridge.read_material_mapping(presentation).unwrap();
        let rows = unsafe { std::slice::from_raw_parts(mapping.mappings, mapping.mappings_len) };
        assert!(rows
            .iter()
            .any(|r| r.source_slot == 2 && r.overridden && r.material_value == first.value));
    }

    #[test]
    fn rejected_binding_diagnostics_are_copied_releasable_and_leave_projection_usable() {
        let mut spatial = RuntimeSpatialBridge::new();
        let session = session_with_voxel(&mut spatial);
        let mut appearance = RuntimeAppearanceBridge::over_content(
            RuntimeAppearanceCatalog::default(),
            BTreeMap::new(),
        );
        appearance.begin_call();
        let material = material(&mut appearance);
        let mut bridge = RuntimeVoxelScenePresentationBridge::new(spatial.collision_source());
        bridge.begin_call();
        let api = super::api(&mut bridge, &mut appearance);
        let mut rejected = NativeVoxelScenePresentationHandle::default();
        let past_limit = [NativeVoxelSceneMaterialBinding {
            material_slot: u32::from(u16::MAX) + 1,
            material,
        }];
        for _ in 0..32 {
            let mut error = unsafe { std::mem::zeroed::<NativeOperationErrorReceipt>() };
            assert_eq!(
                unsafe {
                    (api.project_scene)(
                        api.context,
                        &NativeProjectVoxelSceneRequest {
                            session,
                            materials: past_limit.as_ptr(),
                            materials_len: past_limit.len(),
                        },
                        &mut rejected,
                        &mut error,
                    )
                },
                0
            );
            // Each refusal is readable until the next call on this bridge.
            let diagnostic = unsafe { &*error.diagnostics };
            let message = unsafe {
                std::slice::from_raw_parts(diagnostic.message.bytes, diagnostic.message.len)
            };
            assert_eq!(
                std::str::from_utf8(message).unwrap(),
                "material binding source slot 65536 (material 1) exceeds source slot limit 65535; capacity is 65536 slots"
            );
        }
        assert_eq!(rejected.value, 0);
        assert!(bridge.state.presentations.is_empty());
        let bindings = [NativeVoxelSceneMaterialBinding {
            material_slot: 1,
            material,
        }];
        let projection = bridge
            .project_scene(NativeProjectVoxelSceneRequest {
                session,
                materials: bindings.as_ptr(),
                materials_len: bindings.len(),
            })
            .unwrap();
        assert_eq!(projection.value, 1);
        assert!(bridge
            .update_directional(NativeUpdateVoxelScenePresentationDirectionalRequest {
                presentation: projection,
                materials: past_limit.as_ptr(),
                materials_len: past_limit.len(),
                face_materials: std::ptr::null(),
                face_materials_len: 0,
            })
            .is_err());
        assert_eq!(bridge.refresh(projection).unwrap().material_count, 1);
    }

    #[test]
    fn an_unbound_slot_draws_with_one_warning_and_no_mapping_row() {
        let mut spatial = RuntimeSpatialBridge::new();
        // The scene's voxel uses slot 1; only slot 2 is bound.
        let session = session_with_voxel(&mut spatial);
        let mut appearance = RuntimeAppearanceBridge::over_content(
            RuntimeAppearanceCatalog::default(),
            BTreeMap::new(),
        );
        appearance.begin_call();
        let material = material(&mut appearance);
        let sink = RuntimeDiagnosticsSink::new(Default::default()).expect("diagnostics sink");
        let warnings = |sink: &RuntimeDiagnosticsSink| {
            sink.snapshot()
                .events
                .iter()
                .filter(|event| event.code() == "CSHARP_VOXEL_SCENE_PRESENTATION_UNBOUND_SLOT")
                .map(|event| event.message().to_owned())
                .collect::<Vec<_>>()
        };
        let mut bridge = RuntimeVoxelScenePresentationBridge::new(spatial.collision_source());
        bridge.bind_diagnostics_sink(sink.clone());
        bridge.bind_appearance(&mut appearance);
        bridge.begin_call();
        let bindings = [NativeVoxelSceneMaterialBinding {
            material_slot: 2,
            material,
        }];
        let presentation = bridge
            .project_scene(NativeProjectVoxelSceneRequest {
                session,
                materials: bindings.as_ptr(),
                materials_len: bindings.len(),
            })
            .expect("a scene using an unbound slot is presented");
        assert_eq!(
            warnings(&sink),
            [
                "csharp-voxel-scene-presentation-1 draws source slot 1 without a material \
              binding, with renderer slot 1's material or the fallback colour"
            ]
        );
        // Rebuilding a chunk with the slot does not warn again.
        let voxel = crate::voxel::api(&mut spatial);
        let edits = [NativeVoxelEdit {
            state: 0,
            kind: NativeVoxelEditKind::Set,
            address: NativeVoxelAddress { x: 1, y: 0, z: 0 },
            material_slot: 1,
        }];
        let mut receipt = NativeVoxelEditReceipt::default();
        let mut error = unsafe { std::mem::zeroed::<NativeOperationErrorReceipt>() };
        assert_eq!(
            unsafe {
                (voxel.apply_edits)(
                    voxel.context,
                    &NativeVoxelEditTransaction {
                        session,
                        edits: edits.as_ptr(),
                        edits_len: edits.len(),
                        ..Default::default()
                    },
                    &mut receipt,
                    &mut error,
                )
            },
            ABI_OK
        );
        assert_eq!(
            bridge.refresh(presentation).unwrap().published_mesh_count,
            1
        );
        assert_eq!(warnings(&sink).len(), 1);
        // The readout lists the bound slot's selections and none for slot 1.
        let mapping = bridge.read_material_mapping(presentation).unwrap();
        let rows = unsafe { std::slice::from_raw_parts(mapping.mappings, mapping.mappings_len) };
        assert_eq!(rows.len(), 6);
        assert!(rows.iter().all(|row| row.source_slot == 2));
    }

    /// Whether a non-occluding slot of this blended material is drawn from
    /// both sides.
    fn see_through_slot_draws_both_sides(double_sided: bool, water: NativeMaterialWater) -> bool {
        let mut spatial = RuntimeSpatialBridge::new();
        let session = session_with_voxel(&mut spatial);
        let voxel_api = crate::voxel::api(&mut spatial);
        let occlusion = [NativeVoxelMaterialOcclusion {
            material_slot: 1,
            occludes: false,
        }];
        assert_eq!(
            unsafe {
                (voxel_api.configure_material_occlusion)(
                    voxel_api.context,
                    &NativeVoxelMaterialOcclusionRequest {
                        session,
                        materials: occlusion.as_ptr(),
                        materials_len: occlusion.len(),
                    },
                    &mut std::mem::zeroed::<NativeOperationErrorReceipt>(),
                )
            },
            ABI_OK
        );
        let mut bridge = RuntimeVoxelScenePresentationBridge::new(spatial.collision_source());
        let mut appearance = RuntimeAppearanceBridge::over_content(
            RuntimeAppearanceCatalog::default(),
            BTreeMap::new(),
        );
        appearance.begin_call();
        bridge.begin_call();
        let glass = NativeColor {
            r: 0.5,
            g: 0.7,
            b: 0.7,
            a: 0.3,
        };
        let material = created_material(
            &mut appearance,
            NativeMaterialRequest {
                alpha_mode: NativeMaterialAlphaMode::Blend,
                double_sided,
                water,
                ..material_request(glass, 0.0)
            },
        );
        let api = super::api(&mut bridge, &mut appearance);
        let bindings = [NativeVoxelSceneMaterialBinding {
            material_slot: 1,
            material,
        }];
        assert_eq!(
            unsafe {
                (api.project_scene)(
                    api.context,
                    &NativeProjectVoxelSceneRequest {
                        session,
                        materials: bindings.as_ptr(),
                        materials_len: bindings.len(),
                    },
                    &mut NativeVoxelScenePresentationHandle::default(),
                    &mut std::mem::zeroed::<NativeOperationErrorReceipt>(),
                )
            },
            ABI_OK
        );
        let defined = bridge
            .frames
            .iter()
            .flat_map(|frame| frame.ops.iter())
            .filter_map(|operation| match operation {
                RenderDiff::DefineMaterial { material } => Some(material.double_sided),
                _ => None,
            })
            .collect::<Vec<_>>();
        let [drawn] = defined[..] else {
            panic!("one material is defined, not {defined:?}");
        };
        drawn
    }

    #[test]
    fn water_draws_both_sides_of_its_faces_and_glass_those_it_asks_for() {
        let glass = NativeMaterialWater::default();
        let water = NativeMaterialWater {
            depth_scale: 1.0,
            wave_scale: 1.0,
            ..Default::default()
        };
        assert!(see_through_slot_draws_both_sides(false, water));
        assert!(!see_through_slot_draws_both_sides(false, glass));
        assert!(see_through_slot_draws_both_sides(true, glass));
    }

    #[test]
    fn projects_the_canonical_spatial_scene_incrementally_and_disposes_its_renderer_identity() {
        let mut spatial = RuntimeSpatialBridge::new();
        let session = session_with_voxel(&mut spatial);
        let mut bridge = RuntimeVoxelScenePresentationBridge::new(spatial.collision_source());
        let mut appearance = RuntimeAppearanceBridge::over_content(
            RuntimeAppearanceCatalog::default(),
            BTreeMap::new(),
        );

        appearance.begin_call();
        bridge.begin_call();
        let material = material(&mut appearance);
        let api = super::api(&mut bridge, &mut appearance);
        let bindings = [NativeVoxelSceneMaterialBinding {
            material_slot: 1,
            material,
        }];
        let mut presentation = NativeVoxelScenePresentationHandle::default();
        assert_eq!(
            unsafe {
                (api.project_scene)(
                    api.context,
                    &NativeProjectVoxelSceneRequest {
                        session,
                        materials: bindings.as_ptr(),
                        materials_len: bindings.len(),
                    },
                    &mut presentation,
                    &mut std::mem::zeroed::<NativeOperationErrorReceipt>(),
                )
            },
            ABI_OK
        );
        let attribution = bridge.update_attribution();
        assert_eq!(attribution.voxel_scene_presentation_calls, 1);
        assert!(bridge.frames.iter().any(|frame| {
            frame
                .ops
                .iter()
                .any(|operation| matches!(operation, RenderDiff::DefineMaterial { .. }))
                && frame
                    .ops
                    .iter()
                    .any(|operation| matches!(operation, RenderDiff::ReplaceMeshPayload { .. }))
        }));
        assert_eq!(
            bridge
                .frames
                .iter()
                .flat_map(|frame| frame.ops.iter())
                .filter(|operation| matches!(operation, RenderDiff::DefineMaterial { .. }))
                .count(),
            1,
            "base-only projection retains one material definition"
        );
        appearance.end_call();

        appearance.begin_call();
        bridge.begin_call();
        let api = super::api(&mut bridge, &mut appearance);
        let mut readout = NativeVoxelScenePresentationReadout::default();
        assert_eq!(
            unsafe {
                (api.refresh_scene)(
                    api.context,
                    presentation,
                    &mut readout,
                    &mut std::mem::zeroed::<NativeOperationErrorReceipt>(),
                )
            },
            ABI_OK
        );
        assert!(readout.present);
        assert_eq!(readout.material_count, 1);
        assert!(bridge.frames.iter().all(|frame| frame.ops.is_empty()));
        appearance.end_call();

        appearance.begin_call();
        bridge.begin_call();
        let api = super::api(&mut bridge, &mut appearance);
        assert_eq!(
            unsafe { (api.destroy_scene)(api.context, presentation, std::ptr::null_mut()) },
            ABI_OK
        );
        assert!(bridge.frames.iter().any(|frame| {
            frame
                .ops
                .iter()
                .any(|operation| matches!(operation, RenderDiff::Destroy { .. }))
        }));
    }

    #[test]
    fn directional_materials_keep_complete_defaults_and_copy_effective_mapping() {
        let mut spatial = RuntimeSpatialBridge::new();
        let session = session_with_voxel(&mut spatial);
        let mut bridge = RuntimeVoxelScenePresentationBridge::new(spatial.collision_source());
        let mut appearance = RuntimeAppearanceBridge::over_content(
            RuntimeAppearanceCatalog::default(),
            BTreeMap::new(),
        );
        appearance.begin_call();
        bridge.begin_call();
        let side = material(&mut appearance);
        let top = material_with_color(
            &mut appearance,
            NativeColor {
                r: 0.1,
                g: 0.9,
                b: 0.2,
                a: 1.0,
            },
        );
        let zero = material_with_color(
            &mut appearance,
            NativeColor {
                r: 0.8,
                g: 0.3,
                b: 0.1,
                a: 1.0,
            },
        );
        let api = super::api(&mut bridge, &mut appearance);
        let bases = [NativeVoxelSceneMaterialBinding {
            material_slot: 1,
            material: side,
        }];
        let overrides = [NativeVoxelSceneFaceMaterialBinding {
            variant: 0,
            material_slot: 1,
            face: NativeSpatialFace::PosY,
            material: top,
        }];
        let mut presentation = NativeVoxelScenePresentationHandle::default();
        assert_eq!(
            unsafe {
                (api.project_scene_directional)(
                    api.context,
                    &NativeProjectVoxelSceneDirectionalRequest {
                        session,
                        materials: bases.as_ptr(),
                        materials_len: bases.len(),
                        face_materials: overrides.as_ptr(),
                        face_materials_len: overrides.len(),
                    },
                    &mut presentation,
                    &mut std::mem::zeroed::<NativeOperationErrorReceipt>(),
                )
            },
            ABI_OK
        );
        let directional_material_count = bridge
            .frames
            .iter()
            .flat_map(|frame| frame.ops.iter())
            .filter(|operation| matches!(operation, RenderDiff::DefineMaterial { .. }))
            .count();
        assert_eq!(
            directional_material_count, 2,
            "one base material plus one +Y override are realized"
        );
        let mut mapping = NativeVoxelSceneMaterialMappingResult {
            mappings: std::ptr::null(),
            mappings_len: 0,
            source_revision: 0,
            mesh_revision: 0,
        };
        assert_eq!(
            unsafe {
                (api.read_material_mapping)(
                    api.context,
                    presentation,
                    &mut mapping,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let rows = unsafe { std::slice::from_raw_parts(mapping.mappings, mapping.mappings_len) };
        assert_eq!(rows.len(), 6);
        let top_row = rows
            .iter()
            .find(|row| row.face == NativeSpatialFace::PosY)
            .unwrap();
        let side_row = rows
            .iter()
            .find(|row| row.face == NativeSpatialFace::PosX)
            .unwrap();
        assert!(top_row.overridden);
        assert!(!side_row.overridden);
        assert_eq!(top_row.material_value, top.value);
        assert_eq!(side_row.material_value, side.value);
        assert_ne!(top_row.renderer_slot, side_row.renderer_slot);

        // Reserve a retained +Y face slot that matches the preferred renderer
        // slot of a newly used, valid source slot. This exercises the update
        // allocator's base-before-face collision path directly.
        bridge
            .state
            .presentations
            .get_mut(&presentation.value)
            .unwrap()
            .face_renderer_slots
            .insert((1, 0, Direction6::PosY), 2);
        let voxel_api = crate::voxel::api(&mut spatial);
        let add_slot = [NativeVoxelEdit {
            state: 0,
            kind: NativeVoxelEditKind::Set,
            address: NativeVoxelAddress { x: 2, y: 0, z: 0 },
            material_slot: 2,
        }];
        let mut voxel_receipt = NativeVoxelEditReceipt::default();
        let mut error = unsafe { std::mem::zeroed::<NativeOperationErrorReceipt>() };
        assert_eq!(
            unsafe {
                (voxel_api.apply_edits)(
                    voxel_api.context,
                    &NativeVoxelEditTransaction {
                        session,
                        edits: add_slot.as_ptr(),
                        edits_len: add_slot.len(),
                        ..Default::default()
                    },
                    &mut voxel_receipt,
                    &mut error,
                )
            },
            ABI_OK
        );
        let updated_bases = [
            NativeVoxelSceneMaterialBinding {
                material_slot: 1,
                material: side,
            },
            NativeVoxelSceneMaterialBinding {
                material_slot: 2,
                material: zero,
            },
        ];
        let mut updated_readout = NativeVoxelScenePresentationReadout::default();
        assert_eq!(
            unsafe {
                (api.update_scene_directional)(
                    api.context,
                    &NativeUpdateVoxelScenePresentationDirectionalRequest {
                        presentation,
                        materials: updated_bases.as_ptr(),
                        materials_len: updated_bases.len(),
                        face_materials: overrides.as_ptr(),
                        face_materials_len: overrides.len(),
                    },
                    &mut updated_readout,
                    &mut std::mem::zeroed::<NativeOperationErrorReceipt>(),
                )
            },
            ABI_OK
        );
        let mut updated_mapping = NativeVoxelSceneMaterialMappingResult {
            mappings: std::ptr::null(),
            mappings_len: 0,
            source_revision: 0,
            mesh_revision: 0,
        };
        assert_eq!(
            unsafe {
                (api.read_material_mapping)(
                    api.context,
                    presentation,
                    &mut updated_mapping,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let updated_rows = unsafe {
            std::slice::from_raw_parts(updated_mapping.mappings, updated_mapping.mappings_len)
        };
        let retained_top = updated_rows
            .iter()
            .find(|row| row.source_slot == 1 && row.face == NativeSpatialFace::PosY)
            .unwrap();
        let new_base = updated_rows
            .iter()
            .find(|row| row.source_slot == 2 && row.face == NativeSpatialFace::PosX)
            .unwrap();
        assert_ne!(
            retained_top.renderer_slot, new_base.renderer_slot,
            "new base allocation must reserve the retained face override slot"
        );
        assert_eq!(new_base.material_value, zero.value);
        assert!(bridge
            .frames
            .iter()
            .flat_map(|frame| frame.ops.iter())
            .any(|operation| matches!(
                operation,
                RenderDiff::DefineMaterial { material }
                    if material.id == voxel_material_id(u16::try_from(new_base.renderer_slot).unwrap())
            )));

        // A repeated face override takes its last material.
        let duplicate = [
            NativeVoxelSceneFaceMaterialBinding {
                material: zero,
                ..overrides[0]
            },
            overrides[0],
        ];
        let mut readout = NativeVoxelScenePresentationReadout::default();
        assert_eq!(
            unsafe {
                (api.update_scene_directional)(
                    api.context,
                    &NativeUpdateVoxelScenePresentationDirectionalRequest {
                        presentation,
                        materials: updated_bases.as_ptr(),
                        materials_len: updated_bases.len(),
                        face_materials: duplicate.as_ptr(),
                        face_materials_len: duplicate.len(),
                    },
                    &mut readout,
                    &mut std::mem::zeroed::<NativeOperationErrorReceipt>(),
                )
            },
            ABI_OK
        );
        let none = [NativeVoxelSceneFaceMaterialBinding {
            variant: 0,
            material_slot: 1,
            face: NativeSpatialFace::None,
            material: top,
        }];
        assert_eq!(
            unsafe {
                (api.update_scene_directional)(
                    api.context,
                    &NativeUpdateVoxelScenePresentationDirectionalRequest {
                        presentation,
                        materials: updated_bases.as_ptr(),
                        materials_len: updated_bases.len(),
                        face_materials: none.as_ptr(),
                        face_materials_len: none.len(),
                    },
                    &mut readout,
                    &mut std::mem::zeroed::<NativeOperationErrorReceipt>(),
                )
            },
            0
        );
        let unknown = [NativeVoxelSceneFaceMaterialBinding {
            variant: 0,
            material_slot: 3,
            face: NativeSpatialFace::PosY,
            material: top,
        }];
        assert_eq!(
            unsafe {
                (api.update_scene_directional)(
                    api.context,
                    &NativeUpdateVoxelScenePresentationDirectionalRequest {
                        presentation,
                        materials: updated_bases.as_ptr(),
                        materials_len: updated_bases.len(),
                        face_materials: unknown.as_ptr(),
                        face_materials_len: unknown.len(),
                    },
                    &mut readout,
                    &mut std::mem::zeroed::<NativeOperationErrorReceipt>(),
                )
            },
            0
        );
        let mut after = NativeVoxelSceneMaterialMappingResult {
            mappings: std::ptr::null(),
            mappings_len: 0,
            source_revision: 0,
            mesh_revision: 0,
        };
        assert_eq!(
            unsafe {
                (api.read_material_mapping)(
                    api.context,
                    presentation,
                    &mut after,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let after_rows = unsafe { std::slice::from_raw_parts(after.mappings, after.mappings_len) };
        assert_eq!(
            after_rows
                .iter()
                .find(|row| row.face == NativeSpatialFace::PosY)
                .unwrap()
                .material_value,
            top.value
        );
    }

    #[test]
    fn reconstructed_groups_use_base_renderer_slots_and_accept_face_overrides() {
        let mut spatial = RuntimeSpatialBridge::new();
        let first_session =
            session_with_voxel_mode(&mut spatial, NativeVoxelSurfaceMode::MarchingCubes);
        let second_session =
            session_with_voxel_mode(&mut spatial, NativeVoxelSurfaceMode::MarchingCubes);
        let mut bridge = RuntimeVoxelScenePresentationBridge::new(spatial.collision_source());
        let mut appearance = RuntimeAppearanceBridge::over_content(
            RuntimeAppearanceCatalog::default(),
            BTreeMap::new(),
        );
        appearance.begin_call();
        bridge.begin_call();
        let first_material = material(&mut appearance);
        let second_material = material_with_color(
            &mut appearance,
            NativeColor {
                r: 0.8,
                g: 0.1,
                b: 0.2,
                a: 1.0,
            },
        );
        let api = super::api(&mut bridge, &mut appearance);
        let first = [NativeVoxelSceneMaterialBinding {
            material_slot: 1,
            material: first_material,
        }];
        let second = [NativeVoxelSceneMaterialBinding {
            material_slot: 1,
            material: second_material,
        }];
        let mut first_presentation = NativeVoxelScenePresentationHandle::default();
        let mut second_presentation = NativeVoxelScenePresentationHandle::default();
        for (session, bindings, output) in [
            (first_session, &first[..], &mut first_presentation),
            (second_session, &second[..], &mut second_presentation),
        ] {
            assert_eq!(
                unsafe {
                    (api.project_scene)(
                        api.context,
                        &NativeProjectVoxelSceneRequest {
                            session,
                            materials: bindings.as_ptr(),
                            materials_len: bindings.len(),
                        },
                        output,
                        &mut std::mem::zeroed::<NativeOperationErrorReceipt>(),
                    )
                },
                ABI_OK
            );
        }
        let slots = bridge
            .frames
            .iter()
            .flat_map(|frame| frame.ops.iter())
            .filter_map(|operation| match operation {
                RenderDiff::ReplaceMeshPayload { payload, .. } => {
                    payload.groups.first().map(|group| group.material_slot)
                }
                _ => None,
            })
            .collect::<BTreeSet<_>>();
        assert_eq!(
            slots,
            BTreeSet::from([0, 1]),
            "groups without an override keep their per-presentation base renderer remaps"
        );

        let face = [NativeVoxelSceneFaceMaterialBinding {
            variant: 0,
            material_slot: 1,
            face: NativeSpatialFace::PosY,
            material: first_material,
        }];
        // Reconstructed groups carry their box-projection face, so a face
        // override selects a material on the smooth surface too.
        let mut directional = NativeVoxelScenePresentationHandle::default();
        assert_eq!(
            unsafe {
                (api.project_scene_directional)(
                    api.context,
                    &NativeProjectVoxelSceneDirectionalRequest {
                        session: first_session,
                        materials: first.as_ptr(),
                        materials_len: first.len(),
                        face_materials: face.as_ptr(),
                        face_materials_len: face.len(),
                    },
                    &mut directional,
                    &mut std::mem::zeroed::<NativeOperationErrorReceipt>(),
                )
            },
            ABI_OK
        );
    }

    #[test]
    fn overlapping_presentations_keep_renderer_handles_and_material_slots_distinct() {
        let mut spatial = RuntimeSpatialBridge::new();
        let first_session = session_with_voxel(&mut spatial);
        let second_session = session_with_voxel(&mut spatial);
        let mut bridge = RuntimeVoxelScenePresentationBridge::new(spatial.collision_source());
        let mut appearance = RuntimeAppearanceBridge::over_content(
            RuntimeAppearanceCatalog::default(),
            BTreeMap::new(),
        );

        appearance.begin_call();
        bridge.begin_call();
        let first_material = material_with_color(
            &mut appearance,
            NativeColor {
                r: 0.9,
                g: 0.1,
                b: 0.1,
                a: 1.0,
            },
        );
        let second_material = material_with_color(
            &mut appearance,
            NativeColor {
                r: 0.1,
                g: 0.9,
                b: 0.1,
                a: 1.0,
            },
        );
        let api = super::api(&mut bridge, &mut appearance);
        let first_bindings = [NativeVoxelSceneMaterialBinding {
            material_slot: 1,
            material: first_material,
        }];
        let second_bindings = [NativeVoxelSceneMaterialBinding {
            material_slot: 1,
            material: second_material,
        }];
        let mut first = NativeVoxelScenePresentationHandle::default();
        let mut second = NativeVoxelScenePresentationHandle::default();
        for (session, bindings, output) in [
            (first_session, &first_bindings[..], &mut first),
            (second_session, &second_bindings[..], &mut second),
        ] {
            assert_eq!(
                unsafe {
                    (api.project_scene)(
                        api.context,
                        &NativeProjectVoxelSceneRequest {
                            session,
                            materials: bindings.as_ptr(),
                            materials_len: bindings.len(),
                        },
                        output,
                        &mut std::mem::zeroed::<NativeOperationErrorReceipt>(),
                    )
                },
                ABI_OK
            );
        }
        let create_handles = bridge
            .frames
            .iter()
            .flat_map(|frame| frame.ops.iter())
            .filter_map(|operation| match operation {
                RenderDiff::Create { handle, .. } => Some(*handle),
                _ => None,
            })
            .collect::<BTreeSet<_>>();
        assert_eq!(
            create_handles.len(),
            4,
            "two roots and two chunks are distinct"
        );
        let material_ids = bridge
            .frames
            .iter()
            .flat_map(|frame| frame.ops.iter())
            .filter_map(|operation| match operation {
                RenderDiff::DefineMaterial { material } => Some(material.id.clone()),
                _ => None,
            })
            .collect::<BTreeSet<_>>();
        assert_eq!(
            material_ids.len(),
            2,
            "base-only presentations retain one renderer material per source slot"
        );
        let payload_slots = bridge
            .frames
            .iter()
            .flat_map(|frame| frame.ops.iter())
            .filter_map(|operation| match operation {
                RenderDiff::ReplaceMeshPayload { payload, .. } => {
                    payload.groups.first().map(|group| group.material_slot)
                }
                _ => None,
            })
            .collect::<BTreeSet<_>>();
        assert_eq!(payload_slots, BTreeSet::from([0, 1]));
        appearance.end_call();

        let first_root = bridge
            .state
            .projector
            .root_handle(&presentation_instance_id(first.value))
            .expect("first root");
        let second_root = bridge
            .state
            .projector
            .root_handle(&presentation_instance_id(second.value))
            .expect("second root");

        appearance.begin_call();
        bridge.begin_call();
        let api = super::api(&mut bridge, &mut appearance);
        assert_eq!(
            unsafe { (api.destroy_scene)(api.context, first, std::ptr::null_mut()) },
            ABI_OK
        );
        let destroyed = bridge.frames[0]
            .ops
            .iter()
            .filter_map(|operation| match operation {
                RenderDiff::Destroy { handle } => Some(*handle),
                _ => None,
            })
            .collect::<BTreeSet<_>>();
        assert!(destroyed.contains(&first_root));
        assert!(!destroyed.contains(&second_root));
        appearance.end_call();

        appearance.begin_call();
        bridge.begin_call();
        let api = super::api(&mut bridge, &mut appearance);
        let mut readout = NativeVoxelScenePresentationReadout::default();
        assert_eq!(
            unsafe {
                (api.refresh_scene)(
                    api.context,
                    second,
                    &mut readout,
                    &mut std::mem::zeroed::<NativeOperationErrorReceipt>(),
                )
            },
            ABI_OK
        );
        assert!(bridge.frames[0].ops.is_empty());
        appearance.end_call();

        appearance.begin_call();
        bridge.begin_call();
        let api = super::api(&mut bridge, &mut appearance);
        assert_eq!(
            unsafe { (api.destroy_scene)(api.context, second, std::ptr::null_mut()) },
            ABI_OK
        );
        assert!(bridge.frames[0]
            .ops
            .iter()
            .any(|operation| matches!(operation, RenderDiff::Destroy { handle } if *handle == second_root)));
    }

    #[test]
    fn renderer_slot_exhaustion_is_an_explicit_admission_error() {
        let error = allocate_renderer_slots([(17, 17)], 0..=u16::MAX).unwrap_err();
        assert!(error.detail().contains("17"));
        assert!(error.detail().contains("capacity 65536"));
    }

    #[test]
    fn open_texture_material_projects_through_voxel_scene_presentation() {
        // Keep this test independent from any product-specific rendering
        // fixture. The bridge only needs a valid PNG resource to exercise the
        // normal appearance/material path.
        const TEXTURE: &[u8] = &[
            137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 2, 0, 0, 0, 1,
            8, 6, 0, 0, 0, 244, 34, 127, 138, 0, 0, 0, 15, 73, 68, 65, 84, 120, 156, 99, 248, 207,
            0, 68, 255, 25, 26, 0, 16, 121, 3, 126, 153, 113, 48, 89, 0, 0, 0, 0, 73, 69, 78, 68,
            174, 66, 96, 130,
        ];
        let mut spatial = RuntimeSpatialBridge::new();
        let session = session_with_voxel(&mut spatial);
        let reconstructed =
            session_with_voxel_mode(&mut spatial, NativeVoxelSurfaceMode::MarchingCubes);
        let mut bridge = RuntimeVoxelScenePresentationBridge::new(spatial.collision_source());
        let mut resources = BTreeMap::new();
        resources.insert("surface.png".to_owned(), crate::ContentBytes::from(TEXTURE));
        resources.insert(
            "shaders/tint.wgsl".to_owned(),
            crate::ContentBytes::from(
                "#import rusty::types::Surface\n#import rusty::shade::standard_shade\n\
                 fn shade(surface: Surface) -> vec4<f32> { return standard_shade(surface); }\n"
                    .as_bytes(),
            ),
        );
        let mut appearance =
            RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), resources);

        appearance.begin_call();
        bridge.begin_call();
        let path = b"surface.png";
        let mut resource = NativeRenderResourceInfo::default();
        assert_eq!(
            unsafe {
                crate::appearance::open_render_resource(
                    (&mut appearance as *mut RuntimeAppearanceBridge).cast(),
                    &NativeRenderResourceRequest {
                        shader_keywords: csharp_engine_abi::NativeUtf8Slice {
                            bytes: std::ptr::null(),
                            len: 0,
                        },
                        path: NativeUtf8Slice {
                            bytes: path.as_ptr(),
                            len: path.len(),
                        },
                        filter: csharp_engine_abi::NativeTextureFilter::Nearest,
                        wrap: csharp_engine_abi::NativeTextureWrap::Clamp,
                        color_space: NativeTextureColorSpace::Srgb,
                    },
                    &mut resource,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        // The same image opened as data is a normal map, and a product
        // shader shades the material: both reach the voxel frame with it.
        let open = |appearance: &mut RuntimeAppearanceBridge,
                    path: &[u8],
                    color_space: NativeTextureColorSpace| {
            let mut opened = NativeRenderResourceInfo::default();
            assert_eq!(
                unsafe {
                    crate::appearance::open_render_resource(
                        (appearance as *mut RuntimeAppearanceBridge).cast(),
                        &NativeRenderResourceRequest {
                            shader_keywords: csharp_engine_abi::NativeUtf8Slice {
                                bytes: std::ptr::null(),
                                len: 0,
                            },
                            path: NativeUtf8Slice {
                                bytes: path.as_ptr(),
                                len: path.len(),
                            },
                            filter: csharp_engine_abi::NativeTextureFilter::Nearest,
                            wrap: csharp_engine_abi::NativeTextureWrap::Clamp,
                            color_space,
                        },
                        &mut opened,
                        std::ptr::null_mut(),
                    )
                },
                ABI_OK
            );
            opened.handle.value
        };
        let normal = open(
            &mut appearance,
            b"surface.png",
            NativeTextureColorSpace::Linear,
        );
        let tint = open(
            &mut appearance,
            b"shaders/tint.wgsl",
            NativeTextureColorSpace::Srgb,
        );
        let mut material = NativeMaterialHandle::default();
        assert_eq!(
            unsafe {
                crate::appearance::create_material(
                    (&mut appearance as *mut RuntimeAppearanceBridge).cast(),
                    NativeMaterialRequest {
                        texture_scale: NativeVec2::default(),
                        texture_offset: NativeVec2::default(),
                        stochastic_tiling: 0.0,
                        shader: csharp_engine_abi::NativeMaterialShader {
                            shader: NativeRenderResourceReference { value: tint },
                            ..Default::default()
                        },
                        triplanar_sharpness: 0.0,
                        color: NativeColor {
                            r: 1.0,
                            g: 1.0,
                            b: 1.0,
                            a: 1.0,
                        },
                        texture: NativeRenderResourceReference {
                            value: resource.handle.value,
                        },
                        roughness: 1.0,
                        metalness: 0.0,
                        normal_map: NativeRenderResourceReference { value: normal },
                        normal_scale: 1.0,
                        texture_tint: NativeColor {
                            r: 1.0,
                            g: 1.0,
                            b: 1.0,
                            a: 1.0,
                        },
                        emission_color: NativeVec3::default(),
                        emission_intensity: 0.0,
                        double_sided: false,
                        alpha_mode: NativeMaterialAlphaMode::Opaque,
                        alpha_cutoff: 0.5,
                        emission_map: Default::default(),
                        occlusion_map: Default::default(),
                        orm_map: Default::default(),
                        occlusion_strength: 0.0,
                        unlit: false,
                        flat_shading: false,
                        keep_dry: false,
                        sinks_under_snow: false,
                        billboard: Default::default(),
                        wind_bend: 0.0,
                        wind_flutter: 0.0,
                        wind_bow: 0.0,
                        water: Default::default(),
                        translucent_shadow: false,
                        screen_reflection: 0.0,
                        foliage: Default::default(),
                        refraction: 0.0,
                        shadow_transmission: Default::default(),
                    },
                    &mut material,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );

        bridge.bind_appearance(&mut appearance);
        let textured = [NativeVoxelSceneMaterialBinding {
            material_slot: 1,
            material,
        }];
        let request = NativeProjectVoxelSceneRequest {
            session: reconstructed,
            materials: textured.as_ptr(),
            materials_len: 1,
        };
        // A reconstructed surface carries box-projected uvs, so a textured
        // material projects onto it as onto cubes.
        let retained = bridge.project_scene(request).unwrap();
        let plain = [NativeVoxelSceneMaterialBinding {
            material_slot: 1,
            material: super::tests::material(&mut appearance),
        }];
        bridge
            .update_directional(NativeUpdateVoxelScenePresentationDirectionalRequest {
                presentation: retained,
                materials: plain.as_ptr(),
                materials_len: 1,
                face_materials: std::ptr::null(),
                face_materials_len: 0,
            })
            .unwrap();
        bridge.refresh(retained).unwrap();
        bridge.destroy(retained).unwrap();

        let api = super::api(&mut bridge, &mut appearance);
        let bindings = [NativeVoxelSceneMaterialBinding {
            material_slot: 1,
            material,
        }];
        let mut presentation = NativeVoxelScenePresentationHandle::default();
        assert_eq!(
            unsafe {
                (api.project_scene)(
                    api.context,
                    &NativeProjectVoxelSceneRequest {
                        session,
                        materials: bindings.as_ptr(),
                        materials_len: bindings.len(),
                    },
                    &mut presentation,
                    &mut std::mem::zeroed::<NativeOperationErrorReceipt>(),
                )
            },
            ABI_OK
        );
        let frame = bridge
            .frames
            .iter()
            .find(|frame| {
                frame
                    .ops
                    .iter()
                    .any(|operation| matches!(operation, RenderDiff::DefineTexture { .. }))
            })
            .expect("voxel scene frame defines the selected texture");
        let (texture_index, texture) = frame
            .ops
            .iter()
            .enumerate()
            .find_map(|(index, operation)| match operation {
                RenderDiff::DefineTexture { texture } => Some((index, texture)),
                _ => None,
            })
            .expect("matching texture descriptor");
        let (material_index, material_texture) = frame
            .ops
            .iter()
            .enumerate()
            .find_map(|(index, operation)| match operation {
                RenderDiff::DefineMaterial { material } => {
                    material.texture.as_deref().map(|texture| (index, texture))
                }
                _ => None,
            })
            .expect("textured material descriptor");
        let texture_id = texture.id.clone();
        assert_eq!(material_texture, texture_id);
        assert!(texture_index < material_index);
        let defined = |wanted: &dyn Fn(&RenderDiff) -> bool| {
            frame
                .ops
                .iter()
                .position(wanted)
                .expect("defined in the voxel frame")
        };
        assert!(
            defined(
                &|operation| matches!(operation, RenderDiff::DefineTexture { texture }
            if texture.id.ends_with("-linear"))
            ) < material_index
        );
        assert!(
            defined(&|operation| matches!(operation, RenderDiff::DefineShader { .. }))
                < material_index
        );
        let payload_resource = match texture.payload.as_ref().map(|payload| &payload.source) {
            Some(render_model::TexturePayloadSource::Resource { resource }) => resource.clone(),
            _ => panic!("texture descriptor did not retain a resource payload"),
        };
        assert!(payload_resource.starts_with("texture-resource/"));
        appearance.end_call();
        let selected = appearance
            .call
            .state
            .render_resources
            .first()
            .expect("selected texture resource");
        assert_eq!(selected.resource(), payload_resource);
        assert_eq!(selected.asset_identity(), texture_id);
    }

    /// A cost probe, not a check (docs/voxel-budgets.md): about 800
    /// resident dual-contoured 16³ chunks drawn coarse beyond 48 m, a stream
    /// admitting 8 chunks and evicting 8 in one deferred transaction an
    /// update, one update a 60 Hz frame, the presentation refreshed and its
    /// level of detail settled each update.
    #[test]
    #[ignore]
    fn streaming_cost() {
        const EDGE: i64 = 16;
        // Resident columns along x and z, and chunks in each.
        const LONG: i64 = 20;
        const WIDE: i64 = 20;
        const HIGH: i64 = 2;
        const PER_UPDATE: usize = 8;
        const COARSE_DISTANCE: f64 = 48.0;
        const UPDATES: usize = 300;
        let (coarse, updates) = (COARSE_DISTANCE, UPDATES);
        let mut spatial = RuntimeSpatialBridge::new();
        let spatial_api = crate::spatial::api(&mut spatial);
        let mut session = NativeSpatialSessionHandle::default();
        assert_eq!(
            unsafe {
                (spatial_api.create_session)(
                    spatial_api.context,
                    NativeSpatialSessionConfig {
                        collision_voxel_size: 1.0,
                        collision_chunk_size: EDGE as u32,
                        voxel_surface_mode: NativeVoxelSurfaceMode::DualContouring,
                    },
                    &mut session,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let apply = |spatial: &mut RuntimeSpatialBridge,
                     admitted: &[[i64; 3]],
                     evicted: &[[i64; 3]],
                     deferred: bool| {
            apply_probe_residency(spatial, session, admitted, evicted, deferred)
        };
        // The initial ring, synchronously.
        let mut all = Vec::new();
        for x in 0..LONG {
            for z in 0..WIDE {
                for y in 0..HIGH {
                    all.push([x, y, z]);
                }
            }
        }
        let started = Instant::now();
        apply(&mut spatial, &all, &[], false);
        eprintln!(
            "initial admit {} chunks: {:.1} ms",
            all.len(),
            started.elapsed().as_secs_f64() * 1e3
        );

        let mut appearance = RuntimeAppearanceBridge::over_content(
            RuntimeAppearanceCatalog::default(),
            BTreeMap::new(),
        );
        appearance.begin_call();
        let stone = material(&mut appearance);
        let grass = material_with_color(
            &mut appearance,
            NativeColor {
                r: 0.2,
                g: 0.6,
                b: 0.2,
                a: 1.0,
            },
        );
        let mut bridge = RuntimeVoxelScenePresentationBridge::new(spatial.collision_source());
        bridge.bind_appearance(&mut appearance);
        bridge.bind_spatial(&mut spatial);
        bridge.begin_call();
        let bindings = [
            NativeVoxelSceneMaterialBinding {
                material_slot: 1,
                material: stone,
            },
            NativeVoxelSceneMaterialBinding {
                material_slot: 2,
                material: grass,
            },
        ];
        let presentation = bridge
            .project_scene(NativeProjectVoxelSceneRequest {
                session,
                materials: bindings.as_ptr(),
                materials_len: bindings.len(),
            })
            .unwrap();
        bridge
            .set_level_of_detail(NativeVoxelSceneLevelOfDetailRequest {
                presentation,
                coarse_distance: coarse,
            })
            .unwrap();
        let viewer = |x0: i64| {
            standing([
                ((x0 + LONG / 2) * EDGE) as f64,
                30.0,
                (WIDE / 2 * EDGE) as f64,
            ])
        };
        bridge.settle_level_of_detail(viewer(0)).unwrap();
        // Settle the coarse meshes.
        for _ in 0..4 {
            bridge.begin_call();
            bridge.refresh(presentation).unwrap();
            bridge.settle_level_of_detail(viewer(0)).unwrap();
        }

        let mut queue_in: std::collections::VecDeque<[i64; 3]> = Default::default();
        let mut queue_out: std::collections::VecDeque<[i64; 3]> = Default::default();
        let mut next_row = LONG;
        let mut rows = Vec::new();
        let mut last_update: Option<Instant> = None;
        for update in 0..updates {
            if queue_in.len() < PER_UPDATE {
                for z in 0..WIDE {
                    for y in 0..HIGH {
                        queue_in.push_back([next_row, y, z]);
                        queue_out.push_back([next_row - LONG, y, z]);
                    }
                }
                next_row += 1;
            }
            let admitted: Vec<_> = (0..PER_UPDATE)
                .filter_map(|_| queue_in.pop_front())
                .collect();
            let evicted: Vec<_> = (0..PER_UPDATE)
                .filter_map(|_| queue_out.pop_front())
                .collect();
            let x0 = admitted[0][0] - LONG;
            // One update a 60 Hz frame, as a product runs, so the workers
            // have the time between updates.
            if let Some(last) = last_update {
                let frame = std::time::Duration::from_micros(16_667);
                if let Some(rest) = frame.checked_sub(Instant::now() - last) {
                    std::thread::sleep(rest);
                }
            }
            last_update = Some(Instant::now());
            let t0 = Instant::now();
            spatial.settle_deferred_residency();
            let settle = t0.elapsed().as_secs_f64() * 1e3;
            bridge.begin_call();
            let (apply_ms, receipt) = apply(&mut spatial, &admitted, &evicted, true);
            let t1 = Instant::now();
            let readout = bridge.refresh(presentation).unwrap();
            let refresh = t1.elapsed().as_secs_f64() * 1e3;
            let t2 = Instant::now();
            bridge.settle_level_of_detail(viewer(x0)).unwrap();
            let lod = t2.elapsed().as_secs_f64() * 1e3;
            let ops: usize = bridge.frames.iter().map(|f| f.ops.len()).sum();
            rows.push((settle, apply_ms, refresh, lod));
            if update % 10 == 0 {
                eprintln!(
                    "u{update:3} settle={settle:.2} apply={apply_ms:.2} (settle={} write={} rebuild={} us) refresh={refresh:.2} lod={lod:.2} ops={ops} chunks={} compared={} published={} coarse={}",
                    receipt.settle_microseconds,
                    receipt.write_microseconds,
                    receipt.rebuild_microseconds,
                    readout.chunk_count,
                    readout.projected_chunk_count,
                    readout.published_mesh_count,
                    readout.coarse_chunk_count,
                );
            }
        }
        // Each update's settle, apply, refresh and level-of-detail times,
        // then apply plus refresh.
        let columns: [(&str, Vec<f64>); 6] = [
            ("settle", rows.iter().map(|row| row.0).collect()),
            ("apply", rows.iter().map(|row| row.1).collect()),
            ("refresh", rows.iter().map(|row| row.2).collect()),
            ("lod", rows.iter().map(|row| row.3).collect()),
            (
                "apply+refresh",
                rows.iter().map(|row| row.1 + row.2).collect(),
            ),
            (
                "total",
                rows.iter()
                    .map(|row| row.0 + row.1 + row.2 + row.3)
                    .collect(),
            ),
        ];
        for (name, mut values) in columns {
            values.sort_by(f64::total_cmp);
            let (median, p95, max) = (
                values[values.len() / 2],
                values[values.len() * 95 / 100],
                values[values.len() - 1],
            );
            eprintln!("{name:8} median={median:.2} p95={p95:.2} max={max:.2}");
        }
    }

    /// A cost probe, not a check: a world-origin rebase 370 km away (the
    /// product's `Prepare` with one root, then `Commit`) over about 2,600
    /// resident dual-contoured 16³ chunks drawn coarse beyond 48 m, and the
    /// updates after it, one a 60 Hz frame. The last rebase commits with a
    /// deferred residency change still building.
    #[test]
    #[ignore]
    fn world_origin_rebase_cost() {
        const EDGE: i64 = 16;
        const SIDE: i64 = 36;
        const HIGH: i64 = 2;
        const COARSE_DISTANCE: f64 = 48.0;
        // Metres, in whole cells: CraftSurvive's far teleport.
        const FAR: i64 = 370_000;
        // The chunks a far arrival admits around the target, still building
        // when each rebase commits.
        const ARRIVALS: [usize; 5] = [0, 0, 64, 256, 1024];
        const UPDATES_AFTER: usize = 8;
        let mut spatial = RuntimeSpatialBridge::new();
        let spatial_api = crate::spatial::api(&mut spatial);
        let mut session = NativeSpatialSessionHandle::default();
        assert_eq!(
            unsafe {
                (spatial_api.create_session)(
                    spatial_api.context,
                    NativeSpatialSessionConfig {
                        collision_voxel_size: 1.0,
                        collision_chunk_size: EDGE as u32,
                        voxel_surface_mode: NativeVoxelSurfaceMode::DualContouring,
                    },
                    &mut session,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let mut all = Vec::new();
        for x in 0..SIDE {
            for z in 0..SIDE {
                for y in 0..HIGH {
                    all.push([x, y, z]);
                }
            }
        }
        let started = Instant::now();
        apply_probe_residency(&mut spatial, session, &all, &[], false);
        eprintln!(
            "initial admit {} chunks: {:.1} ms",
            all.len(),
            started.elapsed().as_secs_f64() * 1e3
        );

        let mut appearance = RuntimeAppearanceBridge::over_content(
            RuntimeAppearanceCatalog::default(),
            BTreeMap::new(),
        );
        appearance.begin_call();
        let stone = material(&mut appearance);
        let grass = material_with_color(
            &mut appearance,
            NativeColor {
                r: 0.2,
                g: 0.6,
                b: 0.2,
                a: 1.0,
            },
        );
        let mut bridge = RuntimeVoxelScenePresentationBridge::new(spatial.collision_source());
        bridge.bind_appearance(&mut appearance);
        bridge.bind_spatial(&mut spatial);
        bridge.begin_call();
        let bindings = [
            NativeVoxelSceneMaterialBinding {
                material_slot: 1,
                material: stone,
            },
            NativeVoxelSceneMaterialBinding {
                material_slot: 2,
                material: grass,
            },
        ];
        let presentation = bridge
            .project_scene(NativeProjectVoxelSceneRequest {
                session,
                materials: bindings.as_ptr(),
                materials_len: bindings.len(),
            })
            .unwrap();
        bridge
            .set_level_of_detail(NativeVoxelSceneLevelOfDetailRequest {
                presentation,
                coarse_distance: COARSE_DISTANCE,
            })
            .unwrap();
        // The viewer stands at the middle of the terrain in the frame of the
        // origin at `origin_x`.
        let viewer = |origin_x: i64| {
            standing([
                (SIDE / 2 * EDGE - origin_x) as f64,
                30.0,
                (SIDE / 2 * EDGE) as f64,
            ])
        };
        bridge.settle_level_of_detail(viewer(0)).unwrap();
        for _ in 0..4 {
            spatial.settle_deferred_residency();
            bridge.begin_call();
            bridge.refresh(presentation).unwrap();
            bridge.settle_level_of_detail(viewer(0)).unwrap();
        }

        let world_origin = crate::world_origin::api(&mut spatial);
        let mut origin_x = 0;
        for (rebase, arrival) in ARRIVALS.into_iter().enumerate() {
            // Away and back: every rebase moves the origin 370 km.
            let target = if origin_x == 0 { FAR } else { 0 };
            if arrival > 0 {
                // A block of chunks west of the target, apart from every
                // earlier arrival.
                let west = target / EDGE - 64 * (rebase as i64 + 1);
                let side = (arrival as f64 / HIGH as f64).sqrt().ceil() as i64;
                let admitted: Vec<_> = (0..side)
                    .flat_map(|x| {
                        (0..side).flat_map(move |z| (0..HIGH).map(move |y| [west + x, y, z]))
                    })
                    .take(arrival)
                    .collect();
                let (ms, _) = apply_probe_residency(&mut spatial, session, &admitted, &[], true);
                eprintln!("arrival of {} chunks, deferred: {ms:.2} ms", admitted.len());
            }
            let rows = [NativeWorldOriginEntityRow {
                entity_id: 1,
                local_transform: NativeTransform {
                    translation: NativeVec3 {
                        x: 0.0,
                        y: 30.0,
                        z: 0.0,
                    },
                    rotation: NativeQuat {
                        x: 0.0,
                        y: 0.0,
                        z: 0.0,
                        w: 1.0,
                    },
                    scale: NativeVec3 {
                        x: 1.0,
                        y: 1.0,
                        z: 1.0,
                    },
                },
                global_position: NativeWorldOriginGlobalPosition {
                    cell_x: target,
                    cell_y: 30,
                    ..Default::default()
                },
            }];
            let t0 = Instant::now();
            let mut prepared = NativeWorldOriginPreparedHandle::default();
            assert_eq!(
                unsafe {
                    (world_origin.prepare)(
                        world_origin.context,
                        &NativeWorldOriginPrepareRequest {
                            session,
                            target_cell_x: target,
                            target_cell_y: 0,
                            target_cell_z: 0,
                            entities: rows.as_ptr(),
                            entities_len: rows.len(),
                            exclude_outside_envelope: false,
                        },
                        &mut prepared,
                        std::ptr::null_mut(),
                    )
                },
                ABI_OK
            );
            let prepare_ms = t0.elapsed().as_secs_f64() * 1e3;
            let t1 = Instant::now();
            let mut receipt = NativeWorldOriginCommitReceipt::default();
            assert_eq!(
                unsafe {
                    (world_origin.commit)(
                        world_origin.context,
                        NativeWorldOriginCommitRequest { prepared },
                        &mut receipt,
                        std::ptr::null_mut(),
                    )
                },
                ABI_OK
            );
            let commit_ms = t1.elapsed().as_secs_f64() * 1e3;
            assert_eq!(receipt.origin_after_cell_x, target);
            origin_x = target;
            eprintln!("rebase {rebase} to x={target}: prepare={prepare_ms:.2} ms commit={commit_ms:.2} ms");
            let mut last_update = Instant::now();
            for update in 0..UPDATES_AFTER {
                let frame = std::time::Duration::from_micros(16_667);
                if let Some(rest) = frame.checked_sub(Instant::now() - last_update) {
                    std::thread::sleep(rest);
                }
                last_update = Instant::now();
                let t0 = Instant::now();
                spatial.settle_deferred_residency();
                let settle = t0.elapsed().as_secs_f64() * 1e3;
                bridge.begin_call();
                let t1 = Instant::now();
                let readout = bridge.refresh(presentation).unwrap();
                let refresh = t1.elapsed().as_secs_f64() * 1e3;
                let t2 = Instant::now();
                bridge.settle_level_of_detail(viewer(origin_x)).unwrap();
                let lod = t2.elapsed().as_secs_f64() * 1e3;
                let ops: usize = bridge.frames.iter().map(|f| f.ops.len()).sum();
                eprintln!(
                    "  after {update}: settle={settle:.2} refresh={refresh:.2} lod={lod:.2} ops={ops} chunks={} published={} coarse={}",
                    readout.chunk_count,
                    readout.published_mesh_count,
                    readout.coarse_chunk_count,
                );
            }
        }
    }

    /// The probes' terrain: rolling hills of stone under a grass skin, with
    /// densities for a reconstructed surface.
    fn probe_terrain_height(x: i64, z: i64) -> f64 {
        20.0 + 6.0 * (x as f64 / 13.0).sin()
            + 5.0 * (z as f64 / 17.0).cos()
            + 2.0 * ((x + 2 * z) as f64 / 5.0).sin()
    }

    /// Admit the probe terrain's `admitted` chunks and evict `evicted` in one
    /// residency transaction; the call's milliseconds and its receipt.
    fn apply_probe_residency(
        spatial: &mut RuntimeSpatialBridge,
        session: NativeSpatialSessionHandle,
        admitted: &[[i64; 3]],
        evicted: &[[i64; 3]],
        deferred: bool,
    ) -> (f64, NativeVoxelResidencyReceipt) {
        const EDGE: i64 = 16;
        let height = probe_terrain_height;
        let volume = (EDGE * EDGE * EDGE) as u32;
        let mut slots = Vec::new();
        let mut densities = Vec::new();
        let mut operations = Vec::new();
        for chunk in admitted {
            let offset = slots.len() as u32;
            for z in 0..EDGE {
                for y in 0..EDGE {
                    for x in 0..EDGE {
                        let (wx, wy, wz) = (
                            chunk[0] * EDGE + x,
                            chunk[1] * EDGE + y,
                            chunk[2] * EDGE + z,
                        );
                        let h = height(wx, wz);
                        let d = wy as f64 + 0.5 - h;
                        slots.push(if d < 0.0 {
                            if d > -1.5 {
                                2
                            } else {
                                1
                            }
                        } else {
                            0
                        });
                        densities.push(d.abs().min(4.0) as f32);
                    }
                }
            }
            operations.push(NativeVoxelResidencyOperation {
                kind: NativeVoxelResidencyOperationKind::Admit,
                chunk: NativeVoxelChunkIdentity {
                    x: chunk[0],
                    y: chunk[1],
                    z: chunk[2],
                },
                material_offset: offset,
                material_count: volume,
                density_offset: offset,
                density_count: volume,
                ..Default::default()
            });
        }
        for chunk in evicted {
            operations.push(NativeVoxelResidencyOperation {
                kind: NativeVoxelResidencyOperationKind::Evict,
                chunk: NativeVoxelChunkIdentity {
                    x: chunk[0],
                    y: chunk[1],
                    z: chunk[2],
                },
                ..Default::default()
            });
        }
        let voxel = crate::voxel::api(spatial);
        let mut receipt = NativeVoxelResidencyReceipt::default();
        let mut error = unsafe { std::mem::zeroed::<NativeOperationErrorReceipt>() };
        let started = Instant::now();
        assert_eq!(
            unsafe {
                (voxel.apply_residency)(
                    voxel.context,
                    &NativeVoxelResidencyTransaction {
                        states: std::ptr::null(),
                        states_len: 0,
                        session,
                        operations: operations.as_ptr(),
                        operations_len: operations.len(),
                        material_slots: slots.as_ptr(),
                        material_slots_len: slots.len(),
                        densities: densities.as_ptr(),
                        densities_len: densities.len(),
                        deferred,
                        crossings: std::ptr::null(),
                        crossings_len: 0,
                        cells: std::ptr::null(),
                        cells_len: 0,
                    },
                    &mut receipt,
                    &mut error,
                )
            },
            ABI_OK
        );
        (started.elapsed().as_secs_f64() * 1e3, receipt)
    }
}
