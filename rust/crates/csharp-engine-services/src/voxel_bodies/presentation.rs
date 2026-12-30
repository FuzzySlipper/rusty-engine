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
    /// Bodies whose wanted state changed since the last settle (e.g. `show`).
    dirty_wanted: BTreeSet<VoxelBodyId>,
    /// Set when any presentation is created, updated, or destroyed.
    presentations_dirty: bool,
    /// Last `RuntimeVoxelBodiesBridge::place_seq` reconciled into `drawn`.
    seen_place_seq: u64,
    /// Last `RuntimeDynamicsBridge::rebase_generation()` reconciled into `drawn`.
    seen_dynamics_rebase: u64,
    #[cfg(test)]
    follow_visits: usize,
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
            dirty_wanted: BTreeSet::new(),
            presentations_dirty: false,
            seen_place_seq: 0,
            seen_dynamics_rebase: 0,
            #[cfg(test)]
            follow_visits: 0,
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
    /// When `dirty` is `Some`, only the listed bodies can have changed since
    /// the last settle (sleeping unchanged bodies cost O(0)); when `None`,
    /// reconciles every shown/drawn body.
    fn settle(
        &mut self,
        bodies: &VoxelBodies,
        surfaces: &BTreeMap<VoxelBodyId, Arc<SurfaceMeshOptions>>,
        surroundings: &Surroundings,
        asleep: &dyn Fn(VoxelBodyId) -> bool,
        dirty: Option<&[VoxelBodyId]>,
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
        let full_reconcile = dirty.is_none()
            || self.presentations_dirty
            || !self.edits.is_empty()
            || !on_screen.is_empty();
        self.presentations_dirty = false;
        self.dirty_wanted.clear();

        if full_reconcile {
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
            for (&id, &wanted) in wanted {
                reconcile_body(
                    id,
                    wanted,
                    bodies,
                    looks,
                    surfaces,
                    &on_screen,
                    &by_volumes,
                    drawings,
                    &mut self.drawn,
                    &mut late,
                    &mut self.warnings,
                );
            }
        } else if let Some(dirty) = dirty {
            for &id in dirty {
                if bodies.get(id).is_none() {
                    self.wanted.remove(&id);
                    if self.drawn.remove(&id).is_some() {
                        late.extend(drawings.release(id));
                    }
                    continue;
                }
                let Some(&wanted) = self.wanted.get(&id) else {
                    if self.drawn.remove(&id).is_some() {
                        late.extend(drawings.release(id));
                    }
                    continue;
                };
                if self
                    .drawn
                    .get(&id)
                    .is_some_and(|drawn| drawn.presentation != wanted.presentation)
                {
                    let prev = self.drawn.remove(&id).expect("checked present");
                    on_screen.extend(prev.visible.then_some(id));
                    late.extend(drawings.release(id));
                }
                reconcile_body(
                    id,
                    wanted,
                    bodies,
                    looks,
                    surfaces,
                    &on_screen,
                    &by_volumes,
                    drawings,
                    &mut self.drawn,
                    &mut late,
                    &mut self.warnings,
                );
            }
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

#[allow(clippy::too_many_arguments)]
fn reconcile_body(
    id: VoxelBodyId,
    wanted: Wanted,
    bodies: &VoxelBodies,
    looks: &BTreeMap<u64, Presentation>,
    surfaces: &BTreeMap<VoxelBodyId, Arc<SurfaceMeshOptions>>,
    on_screen: &BTreeSet<VoxelBodyId>,
    by_volumes: &dyn Fn(&str) -> bool,
    drawings: &mut VoxelBodyDrawings,
    drawn_map: &mut BTreeMap<VoxelBodyId, Drawn>,
    late: &mut Vec<RenderDiff>,
    warnings: &mut RequestWarnings,
) {
    let (Some(body), Some(presentation)) = (bodies.get(id), looks.get(&wanted.presentation)) else {
        return;
    };
    let drawn = drawn_map.entry(id).or_insert_with(|| {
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
            warnings.warn_for_part(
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

    #[cfg(test)]
    pub(crate) fn drawing_follow_visits(&self) -> usize {
        self.presentations.follow_visits
    }

    /// As a call finishes: draw the shown bodies as it left them.
    /// Follows only awake, newly transitioned, newly shown, or rebased bodies
    /// so sleeping voxel bodies cost O(0) per frame.
    pub(crate) fn settle_drawing(
        &mut self,
        surroundings: &Surroundings,
    ) -> Result<(), CsharpEngineServicesError> {
        let delta = sibling(self.dynamics)
            .map(RuntimeDynamicsBridge::voxel_bodies_place_delta)
            .unwrap_or_default();
        let mut transitioned = Vec::new();
        for &(id, rests) in &delta {
            let changed = if rests {
                self.place_awake.remove(&id)
            } else {
                self.place_awake.insert(id)
            };
            if changed {
                transitioned.push(id);
            }
        }
        // Any body removed from `place_awake` on transition to rest will not be
        // revisited by `sync_place_bodies`; follow unshown delta bodies too so
        // `VoxelPlace`, `Fire`, and `Debris` always observe their settled poses.
        for &(id, _) in &delta {
            if !self.presentations.wanted.contains_key(&id) {
                self.follow(id);
            }
        }
        for id in transitioned {
            self.note_place_body(id);
        }

        // Detect world-origin rebase in O(1) via Appearance shift or Dynamics
        // rebase generation (never walks `self.bound` or unshown sleepers).
        let dynamics_rebase = sibling(self.dynamics).map_or(0, |d| d.rebase_generation());
        let rebased = self.presentations.shifted() != [0.0; 3]
            || dynamics_rebase != self.presentations.seen_dynamics_rebase;
        self.presentations.seen_dynamics_rebase = dynamics_rebase;

        let seen_seq = self.presentations.seen_place_seq;
        let events_pruned = self.place_seq > seen_seq
            && self
                .place_events
                .first()
                .is_none_or(|&(first_seq, _)| first_seq > seen_seq + 1);

        let mut dirty: Vec<VoxelBodyId> = Vec::new();
        if rebased {
            let shown: Vec<_> = self.presentations.wanted.keys().copied().collect();
            for id in shown {
                if self.bound.contains_key(&id) {
                    #[cfg(test)]
                    {
                        self.presentations.follow_visits += 1;
                    }
                    self.follow(id);
                }
            }
        } else {
            let mut to_follow: Vec<VoxelBodyId> = Vec::new();
            for &id in &self.place_awake {
                if self.presentations.wanted.contains_key(&id) {
                    to_follow.push(id);
                }
            }
            for &(id, _) in &delta {
                if self.presentations.wanted.contains_key(&id) {
                    to_follow.push(id);
                }
            }
            for &id in &self.presentations.dirty_wanted {
                dirty.push(id);
                if self.bound.contains_key(&id) {
                    to_follow.push(id);
                }
            }
            if !events_pruned && self.place_seq > seen_seq {
                for &(_, id) in self.place_events_since(seen_seq) {
                    dirty.push(id);
                    if self.bound.contains_key(&id) && self.presentations.wanted.contains_key(&id) {
                        to_follow.push(id);
                    }
                }
            }
            if !to_follow.is_empty() {
                to_follow.sort_unstable();
                to_follow.dedup();
                for id in to_follow {
                    #[cfg(test)]
                    {
                        self.presentations.follow_visits += 1;
                    }
                    self.follow(id);
                    dirty.push(id);
                }
            }
            if !dirty.is_empty() {
                dirty.sort_unstable();
                dirty.dedup();
            }
        }
        self.presentations.seen_place_seq = self.place_seq;

        let (bound, dynamics, place_awake) =
            (&self.bound, sibling(self.dynamics), &self.place_awake);
        // Sleeping bodies are already absent from `place_awake` (O(1) skip);
        // awake bound bodies read their live solver state.
        let asleep = |id| {
            !place_awake.contains(&id)
                || dynamics
                    .as_ref()
                    .zip(bound.get(&id))
                    .is_none_or(|(dynamics, handle)| dynamics.voxel_body_rests(*handle))
        };
        let dirty_slice = (!rebased && !events_pruned).then_some(dirty.as_slice());
        self.presentations.settle(
            &self.bodies,
            &self.surfaces,
            surroundings,
            &asleep,
            dirty_slice,
        )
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
        self.presentations.presentations_dirty = true;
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
        presentations.presentations_dirty = true;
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
        self.presentations.presentations_dirty = true;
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
            self.presentations.dirty_wanted.insert(id);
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

#[cfg(test)]
mod settle_drawing_tests {
    use std::ptr::{null, null_mut};

    use runtime_diagnostics::RuntimeDiagnosticsSink;
    use runtime_lifecycle::{RuntimeControlRevision, RuntimeGeneration, RuntimeInstanceId};
    use runtime_ui::RuntimeUiRuntimeBinding;

    use super::*;
    use crate::composition::{parse_runtime_appearance_catalog, EngineServiceSet, ABI_OK};

    fn make_services() -> EngineServiceSet {
        EngineServiceSet::new(
            parse_runtime_appearance_catalog(None).expect("default catalog"),
            BTreeMap::new(),
            None,
            RuntimeDiagnosticsSink::new(Default::default()).unwrap(),
        )
        .expect("service set")
    }

    fn call<T>(
        services: &mut EngineServiceSet,
        f: impl FnOnce(&NativeEngineApi) -> T,
    ) -> (T, Vec<RenderDiff>, usize) {
        services.begin_call(RuntimeUiRuntimeBinding::new(
            RuntimeInstanceId::new(1),
            RuntimeGeneration::new(1),
            RuntimeControlRevision::new(1),
        ));
        let api = services.api();
        let out = f(&api);
        let mut settled = services.finish_call().expect("finish call");
        let visits = unsafe { &*(api.voxel_bodies.context as *const RuntimeVoxelBodiesBridge) }
            .drawing_follow_visits();
        let late: Vec<RenderDiff> = settled
            .take_output()
            .frames
            .into_iter()
            .flat_map(|frame| frame.ops)
            .collect();
        (out, late, visits)
    }

    fn body_props(sleeping: bool, linvel: [f32; 3]) -> NativeVoxelBodyProperties {
        NativeVoxelBodyProperties {
            density: 1000.0,
            linear_velocity: NativeVec3 {
                x: linvel[0],
                y: linvel[1],
                z: linvel[2],
            },
            angular_velocity: NativeVec3 {
                x: 0.0,
                y: 0.0,
                z: 0.0,
            },
            axis_locks: NativeAxisLocks::default(),
            linear_damping: 0.0,
            angular_damping: 0.0,
            gravity_scale: 0.0,
            friction: 0.5,
            restitution: 0.0,
            collision_groups: 1,
            collision_mask: u32::MAX,
            enabled: true,
            sleeping,
            continuous_collision: false,
            sleep: NativeDynamicsSleepThresholds::default(),
        }
    }

    #[test]
    fn settle_drawing_skips_sleeping_bodies_and_updates_awake_ones() {
        const SLEEPING: usize = 48;
        const SLOT: u32 = 1;
        let mut services = make_services();

        let (world, bodies, _pres) = call(&mut services, |api| {
            let appearance =
                unsafe { &mut *api.graphics.context.cast::<RuntimeAppearanceBridge>() };
            let material = crate::appearance::tests::plain_material(appearance);
            let binding = NativeVoxelSceneMaterialBinding {
                material_slot: SLOT,
                material,
            };
            let pres_req = NativeVoxelBodyPresentationCreateRequest {
                materials: &binding,
                materials_len: 1,
                face_materials: null(),
                face_materials_len: 0,
                see_through_slots: null(),
                see_through_slots_len: 0,
                drawing: NativeVoxelBodyDrawing::Meshes,
                layer: NativeRenderLayer::Scene,
                shadow_casting: NativeShadowCasting::Cast,
                corner_occlusion: 0.0,
            };
            let mut pres = NativeVoxelBodyPresentationHandle::default();
            assert_eq!(
                unsafe {
                    (api.voxel_bodies.create_presentation)(
                        api.voxel_bodies.context,
                        &pres_req,
                        &mut pres,
                        null_mut(),
                    )
                },
                ABI_OK
            );

            let mut world = NativeDynamicsWorldHandle::default();
            let world_cfg = NativeDynamicsWorldConfig {
                gravity: NativeVec3 {
                    x: 0.0,
                    y: 0.0,
                    z: 0.0,
                },
            };
            assert_eq!(
                unsafe {
                    (api.dynamics.create_world)(
                        api.dynamics.context,
                        world_cfg,
                        &mut world,
                        null_mut(),
                    )
                },
                ABI_OK
            );

            let slots = [SLOT; 8];
            let weight = NativeVoxelBodyWeight {
                material_slot: SLOT,
                density: 1000.0,
            };
            let mut handles = Vec::with_capacity(SLEEPING);
            for i in 0..SLEEPING {
                let create_req = NativeVoxelBodyCreateRequest {
                    size: NativeVoxelBodyCell { x: 2, y: 2, z: 2 },
                    cell_size: 0.25,
                    transform: NativeTransform {
                        translation: NativeVec3 {
                            x: i as f32 * 2.0,
                            y: 0.0,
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
                    texture_origin: NativeVoxelAddress::default(),
                    surface_session: NativeOptionalSpatialSession::default(),
                    densities: null(),
                    densities_len: 0,
                    crossings: null(),
                    crossings_len: 0,
                    material_slots: slots.as_ptr(),
                    material_slots_len: slots.len(),
                    states: null(),
                    states_len: 0,
                    support_cells: null(),
                    support_cells_len: 0,
                    protected_cells: null(),
                    protected_cells_len: 0,
                };
                let mut body = NativeVoxelBodyHandle::default();
                assert_eq!(
                    unsafe {
                        (api.voxel_bodies.create)(
                            api.voxel_bodies.context,
                            &create_req,
                            &mut body,
                            null_mut(),
                        )
                    },
                    ABI_OK
                );
                let bind_req = NativeVoxelBodyBindRequest {
                    world,
                    body: NativeVoxelBodyReference { value: body.value },
                    properties: body_props(true, [0.0; 3]),
                    weights: &weight,
                    weights_len: 1,
                };
                let mut dyn_body = NativeDynamicsBodyHandle::default();
                assert_eq!(
                    unsafe {
                        (api.voxel_bodies.bind)(
                            api.voxel_bodies.context,
                            &bind_req,
                            &mut dyn_body,
                            null_mut(),
                        )
                    },
                    ABI_OK
                );
                let show_req = NativeVoxelBodyShowRequest {
                    presentation: pres,
                    body: NativeVoxelBodyReference { value: body.value },
                    visible: true,
                };
                assert_eq!(
                    unsafe {
                        (api.voxel_bodies.show)(api.voxel_bodies.context, &show_req, null_mut())
                    },
                    ABI_OK
                );
                handles.push(body);
            }
            (world, handles, pres)
        })
        .0;

        // One settle call drains any initial transitions; subsequent idle frames
        // must visit 0 sleeping bodies in `settle_drawing`.
        let (_, _, visits_before) = call(&mut services, |_| ());
        let mut visits_after = visits_before;
        for _ in 0..10 {
            let (_, late, visits) = call(&mut services, |_| ());
            assert!(late.is_empty(), "idle frame should emit no render diffs");
            visits_after = visits;
        }
        assert_eq!(
            visits_after - visits_before,
            0,
            "10 idle frames with {SLEEPING} sleeping bodies must visit 0 bodies"
        );

        // Wake 1 body with velocity and step Dynamics: only that 1 body is
        // followed, and its rendered transform updates.
        let watched = bodies[0];
        let (_, _, wake_before) = call(&mut services, |_| ());
        let (_, late, wake_after) = call(&mut services, |api| {
            let req = NativeVoxelBodyPropertiesRequest {
                body: NativeVoxelBodyReference {
                    value: watched.value,
                },
                properties: body_props(false, [6.0, 0.0, 0.0]),
            };
            assert_eq!(
                unsafe {
                    (api.voxel_bodies.set_properties)(api.voxel_bodies.context, &req, null_mut())
                },
                ABI_OK
            );
            let step = NativeDynamicsStepRequest {
                world,
                step_seconds: 1.0 / 60.0,
                steps: 6,
                actions: null(),
                actions_len: 0,
            };
            let mut receipt = NativeDynamicsStepReceipt::default();
            assert_eq!(
                unsafe {
                    (api.dynamics.step)(api.dynamics.context, &step, &mut receipt, null_mut())
                },
                ABI_OK
            );
        });
        assert_eq!(
            wake_after - wake_before,
            1,
            "waking and stepping 1 of {SLEEPING} bodies must follow only 1 body"
        );
        assert!(
            late.iter().any(|op| matches!(
                op,
                RenderDiff::Update {
                    transform: Some(transform),
                    ..
                } if transform.translation[0] > 0.2
            )),
            "moved awake body must emit an updated transform diff: {late:?}"
        );

        // Put the watched body back to sleep: once its resting transition settles,
        // idle frames return to 0 follow visits.
        call(&mut services, |api| {
            let req = NativeVoxelBodyPropertiesRequest {
                body: NativeVoxelBodyReference {
                    value: watched.value,
                },
                properties: body_props(true, [0.0; 3]),
            };
            assert_eq!(
                unsafe {
                    (api.voxel_bodies.set_properties)(api.voxel_bodies.context, &req, null_mut())
                },
                ABI_OK
            );
        });
        let (_, _, rest_before) = call(&mut services, |_| ());
        let mut rest_after = rest_before;
        for _ in 0..5 {
            let (_, _, visits) = call(&mut services, |_| ());
            rest_after = visits;
        }
        assert_eq!(
            rest_after - rest_before,
            0,
            "idle frames after body sleeps again must visit 0 bodies"
        );
    }

    #[test]
    fn settle_drawing_stays_o1_with_many_unshown_sleepers_and_detects_dynamics_rebase() {
        const UNSHOWN_SLEEPERS: usize = 64;
        const SLOT: u32 = 1;
        let mut services = make_services();
        let (world, session, shown_body) = call(&mut services, |api| {
            let appearance =
                unsafe { &mut *api.graphics.context.cast::<RuntimeAppearanceBridge>() };
            let material = crate::appearance::tests::plain_material(appearance);
            let binding = NativeVoxelSceneMaterialBinding {
                material_slot: SLOT,
                material,
            };
            let pres_req = NativeVoxelBodyPresentationCreateRequest {
                layer: NativeRenderLayer::Scene,
                shadow_casting: NativeShadowCasting::Cast,
                corner_occlusion: 0.0,
                drawing: NativeVoxelBodyDrawing::Meshes,
                materials: &binding,
                materials_len: 1,
                face_materials: null(),
                face_materials_len: 0,
                see_through_slots: null(),
                see_through_slots_len: 0,
            };
            let mut pres = NativeVoxelBodyPresentationHandle::default();
            assert_eq!(
                unsafe {
                    (api.voxel_bodies.create_presentation)(
                        api.voxel_bodies.context,
                        &pres_req,
                        &mut pres,
                        null_mut(),
                    )
                },
                ABI_OK
            );

            // Create a spatial session so Dynamics can run `rebase_world_origin`.
            let session_cfg = NativeSpatialSessionConfig {
                collision_voxel_size: 1.0,
                collision_chunk_size: 16,
                voxel_surface_mode: Default::default(),
            };
            let mut session = NativeSpatialSessionHandle::default();
            assert_eq!(
                unsafe {
                    (api.spatial.create_session)(
                        api.spatial.context,
                        session_cfg,
                        &mut session,
                        null_mut(),
                    )
                },
                ABI_OK
            );

            let mut world = NativeDynamicsWorldHandle::default();
            let world_cfg = NativeDynamicsWorldConfig {
                gravity: NativeVec3 {
                    x: 0.0,
                    y: 0.0,
                    z: 0.0,
                },
            };
            assert_eq!(
                unsafe {
                    (api.dynamics.create_world)(
                        api.dynamics.context,
                        world_cfg,
                        &mut world,
                        null_mut(),
                    )
                },
                ABI_OK
            );

            let slots = [SLOT; 8];
            let weight = NativeVoxelBodyWeight {
                material_slot: SLOT,
                density: 1000.0,
            };
            let make_bound_sleeper = |api: &NativeEngineApi, x: f32| -> NativeVoxelBodyHandle {
                let create_req = NativeVoxelBodyCreateRequest {
                    size: NativeVoxelBodyCell { x: 2, y: 2, z: 2 },
                    cell_size: 0.25,
                    transform: NativeTransform {
                        translation: NativeVec3 { x, y: 0.0, z: 0.0 },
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
                    texture_origin: NativeVoxelAddress::default(),
                    surface_session: NativeOptionalSpatialSession::default(),
                    densities: null(),
                    densities_len: 0,
                    crossings: null(),
                    crossings_len: 0,
                    material_slots: slots.as_ptr(),
                    material_slots_len: slots.len(),
                    states: null(),
                    states_len: 0,
                    support_cells: null(),
                    support_cells_len: 0,
                    protected_cells: null(),
                    protected_cells_len: 0,
                };
                let mut body = NativeVoxelBodyHandle::default();
                assert_eq!(
                    unsafe {
                        (api.voxel_bodies.create)(
                            api.voxel_bodies.context,
                            &create_req,
                            &mut body,
                            null_mut(),
                        )
                    },
                    ABI_OK
                );
                let bind_req = NativeVoxelBodyBindRequest {
                    world,
                    body: NativeVoxelBodyReference { value: body.value },
                    properties: body_props(true, [0.0; 3]),
                    weights: &weight,
                    weights_len: 1,
                };
                let mut dyn_body = NativeDynamicsBodyHandle::default();
                assert_eq!(
                    unsafe {
                        (api.voxel_bodies.bind)(
                            api.voxel_bodies.context,
                            &bind_req,
                            &mut dyn_body,
                            null_mut(),
                        )
                    },
                    ABI_OK
                );
                body
            };

            // Create 64 bound sleepers left UNSHOWN (e.g. placement-only bodies).
            for i in 0..UNSHOWN_SLEEPERS {
                make_bound_sleeper(api, i as f32 * 2.0);
            }
            // Plus 1 shown sleeper after the unshown prefix.
            let shown = make_bound_sleeper(api, 200.0);
            let show_req = NativeVoxelBodyShowRequest {
                presentation: pres,
                body: NativeVoxelBodyReference { value: shown.value },
                visible: true,
            };
            assert_eq!(
                unsafe { (api.voxel_bodies.show)(api.voxel_bodies.context, &show_req, null_mut()) },
                ABI_OK
            );
            (world, session, shown)
        })
        .0;

        // Drain initial creation/binding settles; idle frames must visit 0 bodies.
        let (_, _, idle_before) = call(&mut services, |_| ());
        let mut idle_after = idle_before;
        for _ in 0..10 {
            let (_, late, visits) = call(&mut services, |_| ());
            assert!(late.is_empty());
            idle_after = visits;
        }
        assert_eq!(idle_after - idle_before, 0);

        // Rebase Dynamics' world origin (without shifting Appearance): detected
        // in O(1) via `rebase_generation`, following ONLY the 1 shown body (not
        // the 64 unshown sleepers) and updating its rendered translation by -10 m.
        let (_, late, rebase_after) = call(&mut services, |api| {
            let origin = &api.world_origin;
            let prep_req = NativeWorldOriginPrepareRequest {
                session,
                target_cell_x: 10,
                target_cell_y: 0,
                target_cell_z: 0,
                entities: null(),
                entities_len: 0,
                exclude_outside_envelope: false,
            };
            let mut prepared = NativeWorldOriginPreparedHandle::default();
            let mut receipt = NativeWorldOriginCommitReceipt::default();
            assert_eq!(
                unsafe { (origin.prepare)(origin.context, &prep_req, &mut prepared, null_mut()) },
                ABI_OK
            );
            assert_eq!(
                unsafe {
                    (origin.commit)(
                        origin.context,
                        NativeWorldOriginCommitRequest { prepared },
                        &mut receipt,
                        null_mut(),
                    )
                },
                ABI_OK
            );
            assert_eq!(
                unsafe {
                    (api.dynamics.rebase_world_origin)(
                        api.dynamics.context,
                        NativeDynamicsRebaseWorldOriginRequest {
                            world,
                            spatial_session: session,
                            receipt,
                        },
                        null_mut(),
                    )
                },
                ABI_OK
            );
        });
        assert_eq!(
            rebase_after - idle_after,
            1,
            "rebase must follow only the 1 shown bound body, not the {UNSHOWN_SLEEPERS} unshown sleepers"
        );
        assert!(
            late.iter().any(|op| matches!(
                op,
                RenderDiff::Update {
                    transform: Some(transform),
                    ..
                } if (transform.translation[0] - 190.0).abs() < 1e-3
            )),
            "shown sleeping body {shown_body:?} must emit rebased translation 190.0: {late:?}"
        );

        // Subsequent idle frame returns immediately to 0 follow visits.
        let (_, late_next, after_next) = call(&mut services, |_| ());
        assert!(late_next.is_empty());
        assert_eq!(after_next - rebase_after, 0);
    }

    #[test]
    fn kinematic_moves_and_fixed_resets_update_rendering_without_scanning_sleepers() {
        const IDLE_SLEEPERS: usize = 32;
        const SLOT: u32 = 1;
        let mut services = make_services();
        let (world, sleeping_dyn, awake_dyn, fixed_dyn) = call(&mut services, |api| {
            let appearance =
                unsafe { &mut *api.graphics.context.cast::<RuntimeAppearanceBridge>() };
            let material = crate::appearance::tests::plain_material(appearance);
            let binding = NativeVoxelSceneMaterialBinding {
                material_slot: SLOT,
                material,
            };
            let pres_req = NativeVoxelBodyPresentationCreateRequest {
                layer: NativeRenderLayer::Scene,
                shadow_casting: NativeShadowCasting::Cast,
                corner_occlusion: 0.0,
                drawing: NativeVoxelBodyDrawing::Meshes,
                materials: &binding,
                materials_len: 1,
                face_materials: null(),
                face_materials_len: 0,
                see_through_slots: null(),
                see_through_slots_len: 0,
            };
            let mut pres = NativeVoxelBodyPresentationHandle::default();
            assert_eq!(
                unsafe {
                    (api.voxel_bodies.create_presentation)(
                        api.voxel_bodies.context,
                        &pres_req,
                        &mut pres,
                        null_mut(),
                    )
                },
                ABI_OK
            );

            let mut world = NativeDynamicsWorldHandle::default();
            let world_cfg = NativeDynamicsWorldConfig {
                gravity: NativeVec3 {
                    x: 0.0,
                    y: 0.0,
                    z: 0.0,
                },
            };
            assert_eq!(
                unsafe {
                    (api.dynamics.create_world)(
                        api.dynamics.context,
                        world_cfg,
                        &mut world,
                        null_mut(),
                    )
                },
                ABI_OK
            );

            let slots = [SLOT; 8];
            let weight = NativeVoxelBodyWeight {
                material_slot: SLOT,
                density: 1000.0,
            };
            let support = [NativeVoxelBodyRegion {
                min: NativeVoxelBodyCell { x: 0, y: 0, z: 0 },
                max: NativeVoxelBodyCell { x: 1, y: 1, z: 1 },
            }];
            let make_body = |api: &NativeEngineApi,
                             x: f32,
                             sleeping: bool,
                             velocity: [f32; 3],
                             supported: bool,
                             show: bool|
             -> NativeDynamicsBodyHandle {
                let create_req = NativeVoxelBodyCreateRequest {
                    size: NativeVoxelBodyCell { x: 2, y: 2, z: 2 },
                    cell_size: 0.25,
                    transform: NativeTransform {
                        translation: NativeVec3 { x, y: 0.0, z: 0.0 },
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
                    texture_origin: NativeVoxelAddress::default(),
                    surface_session: NativeOptionalSpatialSession::default(),
                    densities: null(),
                    densities_len: 0,
                    crossings: null(),
                    crossings_len: 0,
                    material_slots: slots.as_ptr(),
                    material_slots_len: slots.len(),
                    states: null(),
                    states_len: 0,
                    support_cells: if supported { support.as_ptr() } else { null() },
                    support_cells_len: usize::from(supported),
                    protected_cells: null(),
                    protected_cells_len: 0,
                };
                let mut body = NativeVoxelBodyHandle::default();
                assert_eq!(
                    unsafe {
                        (api.voxel_bodies.create)(
                            api.voxel_bodies.context,
                            &create_req,
                            &mut body,
                            null_mut(),
                        )
                    },
                    ABI_OK
                );
                let bind_req = NativeVoxelBodyBindRequest {
                    world,
                    body: NativeVoxelBodyReference { value: body.value },
                    properties: body_props(sleeping, velocity),
                    weights: &weight,
                    weights_len: 1,
                };
                let mut dyn_body = NativeDynamicsBodyHandle::default();
                assert_eq!(
                    unsafe {
                        (api.voxel_bodies.bind)(
                            api.voxel_bodies.context,
                            &bind_req,
                            &mut dyn_body,
                            null_mut(),
                        )
                    },
                    ABI_OK
                );
                if show {
                    let show_req = NativeVoxelBodyShowRequest {
                        presentation: pres,
                        body: NativeVoxelBodyReference { value: body.value },
                        visible: true,
                    };
                    assert_eq!(
                        unsafe {
                            (api.voxel_bodies.show)(api.voxel_bodies.context, &show_req, null_mut())
                        },
                        ABI_OK
                    );
                }
                dyn_body
            };

            for i in 0..IDLE_SLEEPERS {
                make_body(
                    api,
                    100.0 + i as f32 * 2.0,
                    true,
                    [0.0; 3],
                    false,
                    i % 2 == 0,
                );
            }
            let sleeping_dyn = make_body(api, 1.0, true, [0.0; 3], false, true);
            let awake_dyn = make_body(api, 10.0, false, [1.0, 0.0, 0.0], false, true);
            let fixed_dyn = make_body(api, 20.0, false, [0.0; 3], true, true);
            (world, sleeping_dyn, awake_dyn, fixed_dyn)
        })
        .0;

        let step_world = |api: &NativeEngineApi| {
            let step_req = NativeDynamicsStepRequest {
                world,
                step_seconds: 1.0 / 60.0,
                steps: 1,
                actions: null(),
                actions_len: 0,
            };
            let mut receipt = NativeDynamicsStepReceipt::default();
            assert_eq!(
                unsafe {
                    (api.dynamics.step)(api.dynamics.context, &step_req, &mut receipt, null_mut())
                },
                ABI_OK
            );
        };
        let move_kinematic = |api: &NativeEngineApi, body: NativeDynamicsBodyHandle, x: f32| {
            let req = NativeDynamicsBodyKinematicRequest {
                body,
                transform: NativeTransform {
                    translation: NativeVec3 { x, y: 0.0, z: 0.0 },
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
            };
            assert_eq!(
                unsafe {
                    (api.dynamics.move_body_kinematic)(api.dynamics.context, req, null_mut())
                },
                ABI_OK
            );
        };
        let reset_body = |api: &NativeEngineApi, body: NativeDynamicsBodyHandle, x: f32| {
            let req = NativeDynamicsResetRequest {
                body,
                transform: NativeTransform {
                    translation: NativeVec3 { x, y: 0.0, z: 0.0 },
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
                linear_velocity: NativeVec3::default(),
                angular_velocity: NativeVec3::default(),
                sleeping: false,
            };
            assert_eq!(
                unsafe { (api.dynamics.reset)(api.dynamics.context, req, null_mut()) },
                ABI_OK
            );
        };
        let has_translation_x = |late: &[RenderDiff], expected_x: f32| {
            late.iter().any(|op| {
                matches!(
                    op,
                    RenderDiff::Update {
                        transform: Some(transform),
                        ..
                    } if (transform.translation[0] - expected_x).abs() < 1e-3
                )
            })
        };

        // Step once so Rapier registers `awake_dyn` in `islands.active_bodies()`,
        // then verify only the 1 awake dynamic body is followed while all 32
        // sleepers + sleeping/fixed bodies are skipped.
        let (_, _, v0) = call(&mut services, |api| {
            step_world(api);
        });
        let (_, _, v1) = call(&mut services, |api| {
            step_world(api);
        });
        assert_eq!(
            v1 - v0,
            1,
            "only the 1 awake dynamic body should be followed"
        );

        // 1. Sleeping voxel body moved twice consecutively via
        // `move_body_kinematic` + `step` (first in the same call, second across
        // separate move and step calls): both moves must emit render updates.
        let (_, late, v2) = call(&mut services, |api| {
            move_kinematic(api, sleeping_dyn, 2.5);
            step_world(api);
        });
        assert!(
            has_translation_x(&late, 2.5),
            "first kinematic move of sleeping body must render at 2.5: {late:?}"
        );
        assert!(
            v2 - v1 <= 2,
            "first kinematic move must not scan sleepers, visits={}",
            v2 - v1
        );

        let (_, _, v2b) = call(&mut services, |api| {
            move_kinematic(api, sleeping_dyn, 4.0);
        });
        let (_, late, v3) = call(&mut services, |api| {
            step_world(api);
        });
        assert!(
            has_translation_x(&late, 4.0),
            "second kinematic move (separate step call) must render at 4.0: {late:?}"
        );
        assert!(
            v3 - v2b <= 2,
            "second kinematic move must not scan sleepers, visits={}",
            v3 - v2b
        );

        // 2. Initially awake dynamic body switched to kinematic and moved twice
        // consecutively: move 1 transitions it out of `awake()`, move 2 must
        // still render at its new target, then stepping idle visits 0 bodies.
        let (_, late, v4) = call(&mut services, |api| {
            move_kinematic(api, awake_dyn, 12.5);
            step_world(api);
        });
        assert!(
            has_translation_x(&late, 12.5),
            "first kinematic move of initially awake body must render at 12.5: {late:?}"
        );
        assert!(
            v4 - v3 <= 2,
            "move 1 of awake->kinematic body must not scan sleepers"
        );

        let (_, late, v5) = call(&mut services, |api| {
            move_kinematic(api, awake_dyn, 15.0);
            step_world(api);
        });
        assert!(
            has_translation_x(&late, 15.0),
            "second consecutive kinematic move after transitioning to rest must render at 15.0: {late:?}"
        );
        assert_eq!(
            v5 - v4,
            1,
            "only the moved kinematic body should be followed (all others idle)"
        );

        // All dynamic/kinematic bodies are now idle: stepping must visit 0.
        let (_, late_idle, v6) = call(&mut services, |api| {
            step_world(api);
        });
        assert!(late_idle.is_empty(), "idle step must emit no render diffs");
        assert_eq!(v6 - v5, 0, "idle step must visit 0 bodies");

        // 3. Fixed (supported) voxel body reset twice consecutively with
        // `sleeping = false`: both resets must emit render updates and then
        // return to 0 idle visits.
        let (_, late, v7) = call(&mut services, |api| {
            reset_body(api, fixed_dyn, 23.0);
        });
        assert!(
            has_translation_x(&late, 23.0),
            "first reset (sleeping=false) of fixed body must render at 23.0: {late:?}"
        );
        assert_eq!(v7 - v6, 1, "only the reset fixed body should be followed");

        let (_, late, v8) = call(&mut services, |api| {
            reset_body(api, fixed_dyn, 27.5);
        });
        assert!(
            has_translation_x(&late, 27.5),
            "second reset (sleeping=false) of fixed body must render at 27.5: {late:?}"
        );
        assert_eq!(v8 - v7, 1, "only the reset fixed body should be followed");

        let (_, late_final, v9) = call(&mut services, |api| {
            step_world(api);
        });
        assert!(late_final.is_empty());
        assert_eq!(
            v9 - v8,
            0,
            "final idle step must visit 0 bodies across all {IDLE_SLEEPERS} sleepers"
        );
    }
}
