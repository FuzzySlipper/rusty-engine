//! How the product shows its voxel bodies: a presentation holds materials and a
//! way of drawing, and any number of bodies are shown in it, their pieces after
//! them.
//!
//! The product's calls only change what is wanted. What the renderer has is
//! brought to that once, as the call settles, from the bodies as they then are.
//! So any number of edits and moves in one call are one change to the drawing,
//! and a body that came and went within it was never drawn.

use std::collections::BTreeSet;

use engine_spatial::{SurfaceMeshOptions, VoxelBodyEdit};
use render_model::{InPlaceOf, RenderDiff, RenderFrameDiff, RenderLayer, ShadowCasting};
use render_projection::{
    VoxelBodyLook, VoxelBodyMeshes, VoxelVolumeProjector, VOXEL_BODY_REGION_EDGE,
};

use super::*;
use crate::{
    appearance::RuntimeAppearanceBridge, diagnostics::RequestWarnings,
    voxel_scene_presentation::material_bindings,
};

/// What an inspection of the scene calls a presentation's swatch.
const SWATCH_LABEL: &str = "voxel-body-swatch";

struct Presentation {
    look: VoxelBodyLook,
    drawing: NativeVoxelBodyDrawing,
    /// The materials it holds, once for each time it names one.
    held: Vec<u64>,
    /// Which look it has, of all that any presentation had.
    revision: u64,
    /// A body shown in it out of sight, for its shaders
    /// ([`VoxelBodyLook::swatch`]).
    swatch: Option<VoxelBodyId>,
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
    drawing: NativeVoxelBodyDrawing,
    revision: u64,
    pose: VoxelBodyPose,
    visible: bool,
    /// How much of its palette was looked at for a slot without a material. A
    /// palette only grows.
    checked: usize,
}

/// One projector for each way of drawing. A body is in the one its `Drawn` names.
struct Projectors {
    volumes: VoxelVolumeProjector,
    meshes: VoxelBodyMeshes,
}

impl Projectors {
    fn show(
        &mut self,
        drawing: NativeVoxelBodyDrawing,
        id: VoxelBodyId,
        body: &VoxelBody,
        look: VoxelBodyLook,
        in_place_of: Option<InPlaceOf>,
    ) -> Vec<RenderDiff> {
        match drawing {
            NativeVoxelBodyDrawing::Volume => self.volumes.show(id, body, look, None, in_place_of),
            NativeVoxelBodyDrawing::Meshes => self.meshes.show(id, body, look, None, in_place_of),
        }
    }

    fn edit(
        &mut self,
        drawing: NativeVoxelBodyDrawing,
        edit: &VoxelBodyEdit,
        bodies: &VoxelBodies,
    ) -> Vec<RenderDiff> {
        match drawing {
            NativeVoxelBodyDrawing::Volume => self.volumes.edit(edit, bodies),
            NativeVoxelBodyDrawing::Meshes => self.meshes.edit(edit, bodies),
        }
    }

    fn place(
        &mut self,
        drawing: NativeVoxelBodyDrawing,
        id: VoxelBodyId,
        pose: VoxelBodyPose,
    ) -> Option<RenderDiff> {
        match drawing {
            NativeVoxelBodyDrawing::Volume => self.volumes.place(id, pose),
            NativeVoxelBodyDrawing::Meshes => self.meshes.place(id, pose),
        }
    }

    fn set_visible(
        &mut self,
        drawing: NativeVoxelBodyDrawing,
        id: VoxelBodyId,
        visible: bool,
    ) -> Option<RenderDiff> {
        match drawing {
            NativeVoxelBodyDrawing::Volume => self.volumes.set_visible(id, visible),
            NativeVoxelBodyDrawing::Meshes => self.meshes.set_visible(id, visible),
        }
    }

    fn release(&mut self, drawing: NativeVoxelBodyDrawing, id: VoxelBodyId) -> Vec<RenderDiff> {
        match drawing {
            NativeVoxelBodyDrawing::Volume => self.volumes.release(id),
            NativeVoxelBodyDrawing::Meshes => self.meshes.release(id),
        }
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
    projectors: Projectors,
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
            projectors: Projectors {
                volumes: VoxelVolumeProjector::new("voxel-body"),
                meshes: VoxelBodyMeshes::new(VOXEL_BODY_REGION_EDGE, SurfaceMeshOptions::default()),
            },
            early: Vec::new(),
            frames: Vec::new(),
            microseconds: 0.0,
            appearance: None,
            warnings: RequestWarnings::default(),
        }
    }
}

impl Presentations {
    fn appearance<'a>(&self) -> Result<&'a mut RuntimeAppearanceBridge, CsharpEngineServicesError> {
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
                ..VoxelBodyLook::default()
            },
            drawing: look.drawing,
            held,
            revision: self.last,
            swatch: None,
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
        // One this call cut off a drawn body is drawn once that edit is.
        if !self.drawn.is_empty() {
            self.edits.push(edit);
        }
    }

    /// A body was taken out of a scene.
    pub(super) fn detached(&mut self, id: VoxelBodyId) {
        self.detached.insert(id);
    }

    /// Bring the renderer from what it has to what the product wants.
    fn settle(&mut self, bodies: &VoxelBodies) -> Result<(), CsharpEngineServicesError> {
        let started = Instant::now();
        let mut late = Vec::new();
        // What a presentation drew goes with it, or with the look it had.
        let (looks, early) = (&self.presentations, &mut self.early);
        let projectors = &mut self.projectors;
        // The bodies on the screen in the last frame that are drawn anew.
        let mut on_screen = std::mem::take(&mut self.detached);
        self.drawn.retain(|&id, drawn| {
            let look = looks.get(&drawn.presentation);
            let stays = look.is_some_and(|look| look.revision == drawn.revision);
            if !stays {
                on_screen.extend(drawn.visible.then_some(id));
                early.extend(projectors.release(drawn.drawing, id));
            }
            stays
        });
        for edit in std::mem::take(&mut self.edits) {
            // One that is not drawn yet is shown below as the edits left it.
            let Some(&parent) = self.drawn.get(&edit.body) else {
                continue;
            };
            late.extend(projectors.edit(parent.drawing, &edit, bodies));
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
                late.extend(projectors.release(drawn.drawing, *id));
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
                let drawing = presentation.drawing;
                let in_place_of = on_screen.contains(&id).then_some(InPlaceOf::Scene);
                let mut look = presentation.look.clone();
                if presentation.swatch == Some(id) {
                    look.metadata.label = Some(SWATCH_LABEL.to_owned());
                }
                late.extend(projectors.show(drawing, id, body, look, in_place_of));
                Drawn {
                    presentation: wanted.presentation,
                    drawing,
                    revision: presentation.revision,
                    pose: body.pose(),
                    visible: true,
                    checked: 0,
                }
            });
            if drawn.pose != body.pose() {
                drawn.pose = body.pose();
                late.extend(projectors.place(drawn.drawing, id, body.pose()));
            }
            if drawn.visible != wanted.visible {
                drawn.visible = wanted.visible;
                late.extend(projectors.set_visible(drawn.drawing, id, wanted.visible));
            }
            let palette = body.palette().values();
            for value in &palette[drawn.checked..] {
                let Some(slot) = value.material().map(VoxelMaterialId::raw) else {
                    continue;
                };
                let bound = presentation.look.materials.contains_key(&slot);
                if !bound && presentation.swatch != Some(id) {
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
        // Once for all that changed: a block that several edits reached is
        // meshed as they left it.
        if let Some(appearance) = sibling(self.appearance) {
            let meshes = &mut self.projectors.meshes;
            let (meshed, _) = meshes
                .draw(bodies, |id| appearance.catalog_material(id))
                .map_err(|error| refused(format!("a voxel body was not meshed: {error}")))?;
            late.extend(meshed);
        }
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

    pub(crate) fn begin_call(&mut self) {
        self.presentations.early.clear();
        self.presentations.frames.clear();
    }

    /// As a call finishes: draw the shown bodies as it left them.
    pub(crate) fn settle_drawing(&mut self) -> Result<(), CsharpEngineServicesError> {
        let shown: Vec<_> = self.presentations.wanted.keys().copied().collect();
        for id in shown {
            self.follow(id);
        }
        self.presentations.settle(&self.bodies)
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

    /// Have the shaders made that a presentation's bodies will draw with, by a
    /// body of its materials that nobody sees. Else the first body shown in it
    /// has them made, and is missing until they are.
    fn show_swatch(&mut self, handle: u64) {
        let presentations = &mut self.presentations;
        let Some(presentation) = presentations.presentations.get_mut(&handle) else {
            return;
        };
        let body = presentation.look.swatch();
        presentation.swatch = body.map(|body| self.bodies.insert(body));
        let wanted = Wanted {
            presentation: handle,
            visible: false,
        };
        let swatch = presentation.swatch.map(|id| (id, wanted));
        presentations.wanted.extend(swatch);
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
        if let Some(swatch) = presentation.swatch {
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
            if let Some(swatch) = before.swatch {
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
        let wanted = self.presentations.wanted.iter();
        let shown = wanted.filter(|(&id, wanted)| {
            wanted.presentation == handle.value
                && presentation.swatch != Some(id)
                && self.bodies.get(id).is_some()
        });
        Ok(NativeVoxelBodyPresentationReadout {
            drawing: presentation.drawing,
            body_count: shown.count() as u32,
            projection_microseconds: self.presentations.microseconds,
        })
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
