//! How the product shows its voxel bodies: a presentation holds materials and a
//! way of drawing, and any number of bodies are shown in it, their pieces after
//! them.
//!
//! The product's calls only change what is wanted. What the renderer has is
//! brought to that once, as the call settles, from the bodies as they then are.
//! So any number of edits and moves in one call are one change to the drawing,
//! and a body that came and went within it was never drawn.

use std::{cell::RefCell, collections::BTreeSet};

use core_space::Direction6;
use engine_spatial::{SurfaceMeshOptions, VoxelBodyEdit};
use render_model::{
    InPlaceOf, RenderDiff, RenderFrameDiff, RenderLayer, RenderMaterialDescriptor, RenderMetadata,
    ShadowCasting, CUBE_RELIEF_TAG,
};
use render_projection::{
    VoxelBodyConditions, VoxelBodyDrawing, VoxelBodyDrawings, VoxelBodyEye, VoxelBodyLook,
    VoxelBodyMeshReadout, VOXEL_BODY_REGION_EDGE,
};

use super::*;
use crate::{
    appearance::RuntimeAppearanceBridge, debris::Face, diagnostics::RequestWarnings,
    voxel_scene_presentation::material_bindings,
};

/// What an inspection of the scene calls a presentation's swatch.
const SWATCH_LABEL: &str = "voxel-body-swatch";

/// How long a call goes on changing how bodies are drawn, where that is left to
/// the Engine. What it has begun it finishes: a volume, or one block's mesh.
const CHOICE_TIME: Duration = Duration::from_micros(500);

struct Presentation {
    look: VoxelBodyLook,
    drawing: NativeVoxelBodyDrawing,
    /// The materials it holds, once for each time it names one.
    held: Vec<u64>,
    /// Which look it has, of all that any presentation had.
    revision: u64,
    /// Bodies shown in it out of sight, for its shaders
    /// ([`VoxelBodyLook::swatch`]): one for each way it draws.
    swatches: BTreeMap<VoxelBodyId, VoxelBodyDrawing>,
}

/// Where the product wants a body shown.
#[derive(Clone, Copy)]
struct Wanted {
    presentation: u64,
    visible: bool,
}

/// A body as the renderer has it.
#[derive(Clone, Copy)]
struct Drawn {
    presentation: u64,
    revision: u64,
    pose: VoxelBodyPose,
    visible: bool,
    /// How much of its palette was looked at for a slot without a material. A
    /// palette only grows.
    checked: usize,
}

/// What the drawings left to the Engine depend on beside the bodies: where the
/// primary view stands, and whether the renderer draws volumes, and their cells
/// with product shaders.
pub(crate) struct Surroundings {
    pub scene: Option<VoxelBodyEye>,
    pub backdrop: Option<VoxelBodyEye>,
    pub volumes: bool,
    pub volume_shaders: bool,
}

/// Which product shaders the cells of a volume look with as a mesh of them
/// does, by id, which is of one source and its keywords: each is read once.
#[derive(Default)]
struct CellShaders(RefCell<BTreeMap<String, bool>>);

impl CellShaders {
    fn suit(&self, appearance: &RuntimeAppearanceBridge, id: &str) -> bool {
        if let Some(&suits) = self.0.borrow().get(id) {
            return suits;
        }
        let Some(shader) = appearance.catalog_shader(id) else {
            return false;
        };
        let suits = render_shaders::ProductShader {
            path: shader.path.clone(),
            source: shader.source.clone(),
            keywords: shader.keywords.clone(),
        }
        .suits_cells();
        self.0.borrow_mut().insert(id.to_owned(), suits);
        suits
    }
}

pub(super) struct Presentations {
    presentations: BTreeMap<u64, Presentation>,
    /// The last handle and revision given.
    last: u64,
    wanted: BTreeMap<VoxelBodyId, Wanted>,
    drawn: BTreeMap<VoxelBodyId, Drawn>,
    /// The call's edits of drawn bodies, in order.
    edits: Vec<VoxelBodyEdit>,
    /// The bodies the call took out of a scene, which drew them until then.
    detached: BTreeSet<VoxelBodyId>,
    drawings: VoxelBodyDrawings,
    cell_shaders: CellShaders,
    /// Removals ahead of the call's Graphics work, which may release a material
    /// they drew with.
    early: Vec<RenderDiff>,
    frames: Vec<RenderFrameDiff>,
    microseconds: f32,
    appearance: Option<*mut RuntimeAppearanceBridge>,
    warnings: RequestWarnings,
}

impl Default for Presentations {
    fn default() -> Self {
        Self {
            presentations: BTreeMap::new(),
            last: 0,
            wanted: BTreeMap::new(),
            drawn: BTreeMap::new(),
            edits: Vec::new(),
            detached: BTreeSet::new(),
            drawings: VoxelBodyDrawings::new(
                "voxel-body",
                VOXEL_BODY_REGION_EDGE,
                SurfaceMeshOptions::default(),
            ),
            cell_shaders: CellShaders::default(),
            early: Vec::new(),
            frames: Vec::new(),
            microseconds: 0.0,
            appearance: None,
            warnings: RequestWarnings::default(),
        }
    }
}

impl Presentations {
    pub(super) fn appearance<'a>(
        &self,
    ) -> Result<&'a mut RuntimeAppearanceBridge, CsharpEngineServicesError> {
        sibling(self.appearance).ok_or_else(|| refused("the host has no Graphics"))
    }

    fn get(
        &self,
        handle: NativeVoxelBodyPresentationHandle,
    ) -> Result<&Presentation, CsharpEngineServicesError> {
        self.presentations.get(&handle.value).ok_or_else(|| {
            refused(format!(
                "voxel body presentation {} is not live",
                handle.value
            ))
        })
    }

    /// The presentation a request describes, its materials held.
    fn resolve(
        &mut self,
        look: &NativeVoxelBodyPresentationCreateRequest,
    ) -> Result<Presentation, CsharpEngineServicesError> {
        // SAFETY: the generated caller keeps the request's arrays for the call.
        let (materials, faces, see_through) = unsafe {
            (
                borrowed_slice(look.materials, look.materials_len, "voxel body materials")?,
                borrowed_slice(
                    look.face_materials,
                    look.face_materials_len,
                    "voxel body face materials",
                )?,
                borrowed_slice(
                    look.see_through_slots,
                    look.see_through_slots_len,
                    "voxel body see-through slots",
                )?,
            )
        };
        let see_through = (see_through.iter().copied().map(slot)).collect::<Result<_, _>>()?;
        let layer = match look.layer {
            NativeRenderLayer::Scene => RenderLayer::Scene,
            NativeRenderLayer::Backdrop => RenderLayer::Backdrop,
            _ => {
                return Err(refused(
                    "voxel bodies draw in the Scene or the Backdrop layer",
                ))
            }
        };
        let (materials, faces) = material_bindings(materials, faces)?;
        let appearance = self.appearance()?;
        let slots = materials
            .iter()
            .map(|(slot, material)| (*slot, material.value));
        let relief = appearance.cube_reliefs(slots);
        let mut metadata = RenderMetadata::default();
        if !relief.is_empty() {
            metadata.tags.push(CUBE_RELIEF_TAG.to_owned());
        }
        let mut held = Vec::new();
        let mut hold = |material: NativeMaterialHandle| {
            let id = appearance.hold_for_engine_surface(material.value)?;
            held.push(material.value);
            Ok(id)
        };
        let ids = (|| {
            let materials = materials
                .into_iter()
                .map(|(slot, material)| Ok((slot, hold(material)?)))
                .collect::<Result<_, CsharpEngineServicesError>>()?;
            let faces = faces
                .into_iter()
                .map(|(face, material)| Ok((face, hold(material)?)))
                .collect::<Result<_, CsharpEngineServicesError>>()?;
            Ok((materials, faces))
        })();
        let (materials, face_materials) = match ids {
            Ok(ids) => ids,
            Err(error) => {
                self.let_go(&held)?;
                return Err(error);
            }
        };
        self.last += 1;
        Ok(Presentation {
            look: VoxelBodyLook {
                materials,
                face_materials,
                layer,
                shadow_casting: match look.shadow_casting {
                    NativeShadowCasting::Cast => ShadowCasting::Cast,
                    NativeShadowCasting::None => ShadowCasting::None,
                },
                // Not a number is no shade.
                corner_occlusion: look.corner_occlusion.clamp(0.0, 1.0).max(0.0),
                see_through,
                relief: (!relief.is_empty()).then(|| Arc::new(relief)),
                metadata,
                ..VoxelBodyLook::default()
            },
            drawing: look.drawing,
            held,
            revision: self.last,
            swatches: BTreeMap::new(),
        })
    }

    fn let_go(&self, held: &[u64]) -> Result<(), CsharpEngineServicesError> {
        let appearance = self.appearance()?;
        held.iter()
            .try_for_each(|&material| appearance.release_for_engine_surface(material))
    }

    /// A body was cut: its pieces are shown as it is.
    pub(super) fn edited(&mut self, edit: VoxelBodyEdit) {
        if let Some(&wanted) = self.wanted.get(&edit.body) {
            let children = edit.children.iter();
            self.wanted.extend(children.map(|child| (child.id, wanted)));
        }
        // One this call cut off a drawn body is drawn once that edit is, and one
        // off a body from a scene takes the scene's place as that does.
        if !self.drawn.is_empty() || !self.detached.is_empty() {
            self.edits.push(edit);
        }
    }

    /// The presentation a body is seen in; none out of sight, and none in the
    /// backdrop, which nothing flies in.
    pub(super) fn shown(&self, id: VoxelBodyId) -> Option<u64> {
        let wanted = self.wanted.get(&id).filter(|wanted| wanted.visible)?;
        let presentation = self.presentations.get(&wanted.presentation)?;
        (presentation.look.layer == RenderLayer::Scene).then_some(wanted.presentation)
    }

    /// Whether a body only shows a presentation's materials to the renderer.
    pub(super) fn is_swatch(&self, id: VoxelBodyId) -> bool {
        self.presentations
            .values()
            .any(|presentation| presentation.swatches.contains_key(&id))
    }

    /// How far the call has moved the world.
    pub(super) fn shifted(&self) -> [f64; 3] {
        sibling(self.appearance).map_or([0.0; 3], |appearance| appearance.shifted())
    }

    /// The materials of a cube of `slot` toward each of the directions, which
    /// `face` gives as the cell was authored, and whether it has relief.
    fn faces(
        &self,
        presentation: u64,
        slot: u16,
        state: u16,
        face: impl Fn(Direction6) -> Direction6,
    ) -> Option<([Face; 6], bool)> {
        let look = &self.presentations.get(&presentation)?.look;
        let appearance = self.appearance().ok()?;
        // One without a material looks as another side does.
        let any = Direction6::ALL
            .into_iter()
            .find_map(|direction| look.material(slot, state, direction))?;
        let faces = Direction6::ALL.map(|direction| {
            let id = look.material(slot, state, face(direction)).unwrap_or(any);
            Face {
                material: id.into(),
                period: (appearance.catalog_material(id))
                    .and_then(|material| material.voxel_tile_period()),
            }
        });
        let relief = (look.relief.as_ref()).is_some_and(|relief| relief.shows_on(slot));
        Some((faces, relief))
    }

    /// A body was taken out of a scene.
    pub(super) fn detached(&mut self, id: VoxelBodyId) {
        self.detached.insert(id);
    }

    /// Bring the renderer from what it has to what the product wants.
    fn settle(
        &mut self,
        bodies: &VoxelBodies,
        surfaces: &BTreeMap<VoxelBodyId, Arc<SurfaceMeshOptions>>,
        surroundings: &Surroundings,
        asleep: &dyn Fn(VoxelBodyId) -> bool,
    ) -> Result<(), CsharpEngineServicesError> {
        let started = Instant::now();
        let appearance = sibling(self.appearance);
        let material = |id: &str| -> Option<&RenderMaterialDescriptor> {
            appearance.as_ref()?.catalog_material(id)
        };
        let cell_shaders = &self.cell_shaders;
        let shades = |id: &str| {
            surroundings.volume_shaders
                && (appearance.as_ref()).is_some_and(|appearance| cell_shaders.suit(appearance, id))
        };
        let by_volumes =
            |id: &str| material(id).is_none_or(|material| material.volumes_show(shades));
        let mut late = Vec::new();
        // What a presentation drew goes with it, or with the look it had.
        let (looks, early) = (&self.presentations, &mut self.early);
        let drawings = &mut self.drawings;
        drawings.draw_volumes(surroundings.volumes);
        drawings.see_from(surroundings.scene, surroundings.backdrop);
        // The bodies on the screen in the last frame that are drawn anew.
        let mut on_screen = std::mem::take(&mut self.detached);
        self.drawn.retain(|&id, drawn| {
            let look = looks.get(&drawn.presentation);
            let stays = look.is_some_and(|look| look.revision == drawn.revision);
            if !stays {
                on_screen.extend(drawn.visible.then_some(id));
                early.extend(drawings.release(id));
            }
            stays
        });
        for edit in std::mem::take(&mut self.edits) {
            // One that is not drawn yet is shown below as the edits left it. If
            // it was on the screen, so were its pieces.
            let Some(&parent) = self.drawn.get(&edit.body) else {
                if on_screen.contains(&edit.body) {
                    on_screen.extend(edit.children.iter().map(|child| child.id));
                }
                continue;
            };
            late.extend(drawings.edit(&edit, bodies));
            for child in &edit.children {
                if let Some(body) = bodies.get(child.id) {
                    let child_drawn = Drawn {
                        pose: body.pose(),
                        checked: 0,
                        ..parent
                    };
                    self.drawn.insert(child.id, child_drawn);
                }
            }
            if bodies.get(edit.body).is_none() {
                self.drawn.remove(&edit.body);
            }
        }
        self.wanted.retain(|&id, _| bodies.get(id).is_some());
        let wanted = &self.wanted;
        self.drawn.retain(|id, drawn| {
            let wanted = wanted.get(id);
            let stays = wanted.is_some_and(|wanted| wanted.presentation == drawn.presentation);
            if !stays {
                on_screen.extend(drawn.visible.then_some(*id));
                late.extend(drawings.release(*id));
            }
            stays
        });
        for (&id, wanted) in wanted {
            let (Some(body), Some(presentation)) =
                (bodies.get(id), looks.get(&wanted.presentation))
            else {
                continue;
            };
            let drawn = self.drawn.entry(id).or_insert_with(|| {
                let swatch = presentation.swatches.get(&id);
                let drawing = match presentation.drawing {
                    NativeVoxelBodyDrawing::Volume => VoxelBodyDrawing::Volume,
                    NativeVoxelBodyDrawing::Meshes => VoxelBodyDrawing::Meshes,
                    NativeVoxelBodyDrawing::Automatic => VoxelBodyDrawing::Automatic,
                };
                let drawing = swatch.copied().unwrap_or(drawing);
                let in_place_of = on_screen.contains(&id).then_some(InPlaceOf::Scene);
                let mut look = presentation.look.clone();
                look.surface = surfaces.get(&id).cloned();
                if swatch.is_some() {
                    look.metadata.label = Some(SWATCH_LABEL.to_owned());
                }
                late.extend(drawings.show(id, body, look, drawing, in_place_of, by_volumes));
                Drawn {
                    presentation: wanted.presentation,
                    revision: presentation.revision,
                    pose: body.pose(),
                    visible: true,
                    checked: 0,
                }
            });
            if drawn.pose != body.pose() {
                drawn.pose = body.pose();
                late.extend(drawings.place(id, body.pose()));
            }
            if drawn.visible != wanted.visible {
                drawn.visible = wanted.visible;
                late.extend(drawings.set_visible(id, wanted.visible));
            }
            let palette = body.palette().values();
            for value in &palette[drawn.checked..] {
                let Some(slot) = value.material().map(VoxelMaterialId::raw) else {
                    continue;
                };
                let bound = presentation.look.materials.contains_key(&slot);
                if !bound && !presentation.swatches.contains_key(&id) {
                    self.warnings.warn_for_part(
                        "CSHARP_VOXEL_BODY_UNBOUND_SLOT",
                        wanted.presentation,
                        u32::from(slot),
                        || {
                            format!(
                                "voxel body presentation {} has no material for slot {slot}, \
                                 which draws with the fallback colour",
                                wanted.presentation
                            )
                        },
                    );
                }
            }
            drawn.checked = palette.len();
        }
        let not_meshed = |error| refused(format!("a voxel body was not meshed: {error}"));
        let choosing = Instant::now();
        let conditions = VoxelBodyConditions {
            scene: surroundings.scene,
            backdrop: surroundings.backdrop,
            by_volumes: &by_volumes,
            asleep,
            more: &mut |beyond| {
                !runtime_replay::ready("choice", || choosing.elapsed() >= CHOICE_TIME + beyond)
            },
        };
        let mut meshed = VoxelBodyMeshReadout::default();
        drawings
            .choose(bodies, material, conditions, &mut late, &mut meshed)
            .map_err(not_meshed)?;
        // Once for all that changed: a block that several edits reached is
        // meshed as they left it.
        late.extend(drawings.draw(bodies, material).map_err(not_meshed)?.0);
        if !late.is_empty() {
            self.frames.push(RenderFrameDiff::from_ops(late));
        }
        self.microseconds = started.elapsed().as_secs_f32() * 1e6;
        Ok(())
    }
}

impl RuntimeVoxelBodiesBridge {
    pub(crate) fn bind_appearance(&mut self, appearance: &mut RuntimeAppearanceBridge) {
        // As `bind_dynamics`.
        self.presentations.appearance = Some(appearance as *mut RuntimeAppearanceBridge);
    }

    pub(crate) fn bind_diagnostics_sink(
        &mut self,
        sink: runtime_diagnostics::RuntimeDiagnosticsSink,
    ) {
        self.presentations.warnings.bind(sink);
    }

    /// As [`Presentations::faces`].
    pub(crate) fn debris_faces(
        &self,
        presentation: u64,
        slot: u16,
        state: u16,
        face: impl Fn(Direction6) -> Direction6,
    ) -> Option<([Face; 6], bool)> {
        self.presentations.faces(presentation, slot, state, face)
    }

    pub(crate) fn begin_call(&mut self) {
        self.presentations.early.clear();
        self.presentations.frames.clear();
    }

    /// As a call finishes: draw the shown bodies as it left them.
    pub(crate) fn settle_drawing(
        &mut self,
        surroundings: &Surroundings,
    ) -> Result<(), CsharpEngineServicesError> {
        let shown: Vec<_> = self.presentations.wanted.keys().copied().collect();
        for id in shown {
            self.follow(id);
        }
        let (bound, dynamics) = (&self.bound, sibling(self.dynamics));
        // Nothing moves a body without a Dynamics body but the product.
        let asleep = |id| {
            let world = dynamics.as_ref().zip(bound.get(&id));
            world.is_none_or(|(dynamics, handle)| dynamics.voxel_body_rests(*handle))
        };
        self.presentations
            .settle(&self.bodies, &self.surfaces, surroundings, &asleep)
    }

    /// The call's removals ahead of its Graphics work, and its frames after.
    pub(crate) fn take_drawing(&mut self) -> (Vec<RenderDiff>, Vec<RenderFrameDiff>) {
        let presentations = &mut self.presentations;
        (
            std::mem::take(&mut presentations.early),
            std::mem::take(&mut presentations.frames),
        )
    }

    fn create_presentation(
        &mut self,
        request: &NativeVoxelBodyPresentationCreateRequest,
    ) -> Result<NativeVoxelBodyPresentationHandle, CsharpEngineServicesError> {
        let presentation = self.presentations.resolve(request)?;
        let value = presentation.revision;
        self.presentations.presentations.insert(value, presentation);
        self.show_swatch(value);
        Ok(NativeVoxelBodyPresentationHandle { value })
    }

    /// Have the shaders made that a presentation's bodies will draw with, by
    /// bodies of its materials that nobody sees. Else the first body shown in it
    /// has them made, and is missing until they are.
    fn show_swatch(&mut self, handle: u64) {
        let presentations = &mut self.presentations;
        let Some(presentation) = presentations.presentations.get_mut(&handle) else {
            return;
        };
        let ways: &[_] = match presentation.drawing {
            NativeVoxelBodyDrawing::Volume => &[VoxelBodyDrawing::Volume],
            NativeVoxelBodyDrawing::Meshes => &[VoxelBodyDrawing::Meshes],
            NativeVoxelBodyDrawing::Automatic => {
                &[VoxelBodyDrawing::Volume, VoxelBodyDrawing::Meshes]
            }
        };
        let Some(body) = presentation.look.swatch() else {
            return;
        };
        let made = ways
            .iter()
            .map(|&way| (self.bodies.insert(body.clone()), way));
        presentation.swatches = made.collect();
        let wanted = Wanted {
            presentation: handle,
            visible: false,
        };
        let swatches = presentation.swatches.keys();
        presentations
            .wanted
            .extend(swatches.map(|&swatch| (swatch, wanted)));
    }

    fn destroy_presentation(
        &mut self,
        handle: NativeVoxelBodyPresentationHandle,
    ) -> Result<(), CsharpEngineServicesError> {
        let presentations = &mut self.presentations;
        let Some(presentation) = presentations.presentations.remove(&handle.value) else {
            return Ok(());
        };
        let wanted = &mut presentations.wanted;
        wanted.retain(|_, wanted| wanted.presentation != handle.value);
        for &swatch in presentation.swatches.keys() {
            self.bodies.remove(swatch);
        }
        presentations.let_go(&presentation.held)
    }

    fn update_presentation(
        &mut self,
        request: &NativeVoxelBodyPresentationUpdateRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        self.presentations.get(request.presentation)?;
        let look = NativeVoxelBodyPresentationCreateRequest {
            materials: request.materials,
            materials_len: request.materials_len,
            face_materials: request.face_materials,
            face_materials_len: request.face_materials_len,
            see_through_slots: request.see_through_slots,
            see_through_slots_len: request.see_through_slots_len,
            drawing: request.drawing,
            layer: request.layer,
            shadow_casting: request.shadow_casting,
            corner_occlusion: request.corner_occlusion,
        };
        let presentation = self.presentations.resolve(&look)?;
        let handle = request.presentation.value;
        let before = self
            .presentations
            .presentations
            .insert(handle, presentation);
        self.show_swatch(handle);
        before.map_or(Ok(()), |before| {
            for &swatch in before.swatches.keys() {
                self.bodies.remove(swatch);
            }
            self.presentations.let_go(&before.held)
        })
    }

    fn show(
        &mut self,
        request: &NativeVoxelBodyShowRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        self.presentations.get(request.presentation)?;
        if let Some(id) = self.named(request.body.value)? {
            let wanted = Wanted {
                presentation: request.presentation.value,
                visible: request.visible,
            };
            self.presentations.wanted.insert(id, wanted);
        }
        Ok(())
    }

    fn read_presentation(
        &mut self,
        handle: NativeVoxelBodyPresentationHandle,
    ) -> Result<NativeVoxelBodyPresentationReadout, CsharpEngineServicesError> {
        let presentation = self.presentations.get(handle)?;
        let mut readout = NativeVoxelBodyPresentationReadout {
            drawing: presentation.drawing,
            projection_microseconds: self.presentations.microseconds,
            ..NativeVoxelBodyPresentationReadout::default()
        };
        let drawings = &self.presentations.drawings;
        for (&id, wanted) in &self.presentations.wanted {
            let counts = wanted.presentation == handle.value
                && !presentation.swatches.contains_key(&id)
                && self.bodies.get(id).is_some();
            if counts {
                readout.body_count += 1;
                readout.meshed_count += u32::from(drawings.is_meshed(id) == Some(true));
                readout.waiting_count += u32::from(drawings.waits(id));
            }
        }
        Ok(readout)
    }
}

pub(super) unsafe extern "C" fn create_presentation(
    context: *mut c_void,
    request: *const NativeVoxelBodyPresentationCreateRequest,
    result: *mut NativeVoxelBodyPresentationHandle,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeVoxelBodiesBridge| bridge.create_presentation(&*request),
    )
}

pub(super) unsafe extern "C" fn destroy_presentation(
    context: *mut c_void,
    presentation: NativeVoxelBodyPresentationHandle,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimeVoxelBodiesBridge| bridge.destroy_presentation(presentation),
    )
}

pub(super) unsafe extern "C" fn update_presentation(
    context: *mut c_void,
    request: *const NativeVoxelBodyPresentationUpdateRequest,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimeVoxelBodiesBridge| bridge.update_presentation(&*request),
    )
}

pub(super) unsafe extern "C" fn show(
    context: *mut c_void,
    request: *const NativeVoxelBodyShowRequest,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimeVoxelBodiesBridge| bridge.show(&*request),
    )
}

pub(super) unsafe extern "C" fn read_presentation(
    context: *mut c_void,
    presentation: NativeVoxelBodyPresentationHandle,
    result: *mut NativeVoxelBodyPresentationReadout,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeVoxelBodiesBridge| bridge.read_presentation(presentation),
    )
}

#[cfg(test)]
#[path = "presentation_tests.rs"]
mod tests;
