//! Draw lists: the parts a pass draws, culled and batched into instance runs.
//!
//! Every part's GPU row already lives in the dense `parts` storage buffer, so
//! a batch is a run of part ids in the `instances` buffer drawn with one
//! `draw_indexed`. Parts that share a mesh, index range and material (a batch
//! key, interned in `Parts`) draw together; colour, tint and emission are per
//! row, so instance parameters do not split a batch. Opaque batches group by
//! their material's features first, so parts sharing a pipeline draw
//! together. Blended parts stay one draw each, back to front. Voxel volumes
//! share one batch, nearest first: a fragment behind one drawn already is
//! dropped before it walks its volume (`rusty::volume` `volume_corner`).
//!
//! A moved part only rewrites its own row. The instance runs change when the
//! drawn set does (a part is created, destroyed, shown, hidden or culled),
//! and they are re-uploaded only then. Nothing copies matrices into batches,
//! so a part under a moving parent batches like any other.

use glam::{Mat4, Vec3, Vec4};
use render_model::RenderLayer;

use crate::depth;
use crate::frame::ViewLayer;
use crate::ids::PartSet;
use crate::pipelines::is_volume;
use crate::shaders::Features;
use crate::tables::{Aabb, PartClass, PartId, PartState, Parts};
use crate::volumes::Volumes;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum Pass {
    Opaque,
    /// Negative determinant: the mirror reverses winding, so front faces
    /// wind clockwise.
    OpaqueMirrored,
    OpaqueDoubleSided,
    Lines,
    Blend,
    BlendMirrored,
    BlendDoubleSided,
}

impl Pass {
    pub fn of(class: PartClass, mirrored: bool) -> Self {
        match (class.lines, class.blend, class.double_sided, mirrored) {
            (true, ..) => Self::Lines,
            (false, false, true, _) => Self::OpaqueDoubleSided,
            (false, false, false, false) => Self::Opaque,
            (false, false, false, true) => Self::OpaqueMirrored,
            (false, true, true, _) => Self::BlendDoubleSided,
            (false, true, false, false) => Self::Blend,
            (false, true, false, true) => Self::BlendMirrored,
        }
    }

    pub fn blends(self) -> bool {
        self >= Self::Blend
    }

    /// Sort bucket: opaque passes group by pass; every blend pass shares one
    /// bucket so blended parts interleave back to front whatever their face
    /// culling, each still drawn with its own pipeline.
    fn bucket(self) -> Self {
        if self.blends() {
            Self::Blend
        } else {
            self
        }
    }
}

/// One instanced draw: `instances` parts sharing `part`'s mesh range and
/// material, whose ids start at `first_instance` in the instance buffer; or
/// for a scatter run, its copies, whose rows start there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Batch {
    pub pass: Pass,
    pub part: PartId,
    pub first_instance: u32,
    pub instances: u32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct DrawList {
    pub batches: Vec<Batch>,
    /// Part ids, one run per batch; offset by the list's base in the buffer.
    pub ids: Vec<u32>,
    /// The scatter runs it draws, which take no ids.
    pub runs: Vec<PartId>,
}

impl DrawList {
    /// The ids the list takes in the instance buffer.
    pub fn instances(&self) -> u32 {
        self.ids.len() as u32
    }

    /// Its parts of the batches from `first` on.
    pub fn parts_from<'a>(&'a self, parts: &'a Parts, first: usize) -> &'a [PartId] {
        let listed = (self.batches[..first].iter())
            .filter(|batch| parts.state[batch.part as usize].copies.is_none())
            .map(|batch| batch.instances as usize);
        &self.ids[listed.sum()..]
    }

    /// The instances its batches draw: parts, and scatter runs' copies.
    pub fn drawn(&self) -> u32 {
        self.batches.iter().map(|batch| batch.instances).sum()
    }

    /// Whether this list draws `id`.
    pub fn holds(&self, id: PartId) -> bool {
        self.ids.contains(&id) || self.runs.contains(&id)
    }

    /// Its ids start at `to` in the instance buffer, no longer `from`.
    pub fn rebase(&mut self, from: u32, to: u32) {
        let mut runs = self.runs.iter().peekable();
        for batch in &mut self.batches {
            // A run's instances are its copies' rows.
            if runs.next_if_eq(&&batch.part).is_none() {
                batch.first_instance = batch.first_instance - from + to;
            }
        }
    }
}

impl DrawList {
    /// This list of casters without the parts `gone`, and with those of
    /// `come` inside `frustum` in their places (`Casters::edited`). It asks
    /// the parts beside those alone, and copies whole what lies between: with
    /// a mesh a part, a look at each that stays takes longer than all else.
    /// Only where one place of thousands takes another's is it sorted anew.
    fn edited(
        &self,
        parts: &Parts,
        gone: &PartSet,
        come: &[PartId],
        frustum: &Frustum,
        near: bool,
        base: u32,
    ) -> Self {
        let mut come = caster_entries(parts, come, frustum, near);
        let listed = self.ids.len() + self.runs.len();
        if come.len() as u64 * gone.len() as u64 > PASSED * listed as u64 {
            let stay = (self.ids.iter().chain(&self.runs)).filter(|id| !gone.contains(id));
            come.extend(stay.map(|&id| caster_entry(parts, id, frustum, near)));
            return group(parts, come, base);
        }
        come.sort_unstable();
        let before = |id: PartId, entry: &Entry| caster_entry(parts, id, frustum, near) < *entry;
        let runs = self.run_batches();
        let mut come = (come.into_iter())
            .map(|entry| (self.place(&runs, gone, |id| before(id, &entry)), entry))
            .peekable();
        let room = self.batches.len() + 2 * come.len();
        let mut edited = Grouped::new(parts, base, self.ids.len() + come.len(), room);
        // Up to where it is copied, and the batch looked at.
        let (mut copied, mut at) = (Place::default(), Place::default());
        for batch in &self.batches {
            let (ids, next) = self.batch_at(at);
            let grows = come.peek().is_some_and(|((to, _), _)| *to == at.batch);
            if grows || ids.iter().any(|id| gone.contains(id)) {
                edited.copy(self, copied, at);
                for (index, &id) in ids.iter().enumerate() {
                    while let Some((_, new)) = come.next_if(|(to, _)| *to == (at.batch, index)) {
                        edited.push(new.3, new.4);
                    }
                    if !gone.contains(&id) {
                        edited.push(id, batch.pass);
                    }
                }
                copied = next;
            }
            at = next;
        }
        edited.copy(self, copied, at);
        for (_, (_, _, _, id, pass)) in come {
            edited.push(id, pass);
        }
        edited.list
    }

    /// The parts of the batch at `at`, a scatter run's one, and the place
    /// after it. It asks no part, which may be another by now.
    fn batch_at(&self, at: Place) -> (&[PartId], Place) {
        let batch = &self.batches[at.batch];
        let next = Place {
            batch: at.batch + 1,
            ..at
        };
        if self.runs.get(at.run) == Some(&batch.part) {
            let run = at.run + 1;
            return (std::slice::from_ref(&batch.part), Place { run, ..next });
        }
        let id = at.id + batch.instances as usize;
        (&self.ids[at.id..id], Place { id, ..next })
    }

    /// Which of its batches are scatter runs.
    fn run_batches(&self) -> Vec<usize> {
        let mut batches = self.batches.iter().enumerate();
        (self.runs.iter())
            .filter_map(|run| batches.find(|(_, batch)| batch.part == *run))
            .map(|(at, _)| at)
            .collect()
    }

    /// Where its ids start in the instance buffer.
    fn start(&self, runs: &[usize]) -> u32 {
        let listed = (runs.iter().enumerate()).take_while(|(at, run)| at == *run);
        (self.batches.get(listed.count())).map_or(0, |batch| batch.first_instance)
    }

    /// Where a caster comes among those that stay, by which of them come
    /// `before` it: ahead of which batch, or within which, ahead of which of
    /// its parts. What is `gone` tells nothing: its state may be another
    /// part's now.
    fn place(
        &self,
        runs: &[usize],
        gone: &PartSet,
        before: impl Fn(PartId) -> bool,
    ) -> (usize, usize) {
        let stays = |ids: &[PartId]| ids.iter().position(|id| !gone.contains(id));
        let start = self.start(runs);
        let ids = |at: usize| {
            let batch = &self.batches[at];
            if runs.binary_search(&at).is_ok() {
                return std::slice::from_ref(&batch.part);
            }
            let first = (batch.first_instance - start) as usize;
            &self.ids[first..][..batch.instances as usize]
        };
        let next = first_past(self.batches.len(), |batch| {
            let ids = ids(batch);
            stays(ids).map(|first| before(ids[first]))
        });
        // It may belong within the last that begins before it.
        let last = (0..next).rev().find(|&batch| stays(ids(batch)).is_some());
        let Some(last) = last else { return (next, 0) };
        let ids = ids(last);
        let within = first_past(ids.len(), |at| {
            (!gone.contains(&ids[at])).then(|| before(ids[at]))
        });
        if within == ids.len() {
            (next, 0)
        } else {
            (last, within)
        }
    }

    /// The batches of those of its parts and scatter runs that are inside
    /// `frustum`, out of the ids it has in the instance buffer.
    pub fn batches_within(&self, parts: &Parts, frustum: &Frustum) -> Vec<Batch> {
        let inside = |id: PartId| frustum.intersects(parts.cull_bounds(id));
        let mut within: Vec<Batch> = Vec::new();
        let mut listed = 0;
        for batch in &self.batches {
            if parts.state[batch.part as usize].copies.is_some() {
                within.extend(inside(batch.part).then_some(*batch));
                continue;
            }
            let ids = &self.ids[listed..listed + batch.instances as usize];
            listed += ids.len();
            let mut run: Option<Batch> = None;
            for (instance, &id) in (batch.first_instance..).zip(ids) {
                match &mut run {
                    Some(run) if inside(id) => run.instances += 1,
                    _ => {
                        within.extend(run.take());
                        run = inside(id).then_some(Batch {
                            part: id,
                            first_instance: instance,
                            instances: 1,
                            ..*batch
                        });
                    }
                }
            }
            within.extend(run);
        }
        within
    }
}

/// View frustum planes for wgpu clip space (depth 0..1), pointing inward.
pub(crate) struct Frustum([Vec4; 6]);

impl Frustum {
    /// What a view sees, or a shadow layer reaches.
    pub fn new(view_proj: &Mat4) -> Self {
        let (near, far) = (depth::near_plane(view_proj), view_proj.row(2));
        let (r0, r1, r3) = (view_proj.row(0), view_proj.row(1), view_proj.row(3));
        Self([r3 + r0, r3 - r0, r3 + r1, r3 - r1, near, far])
    }

    /// The planes at a view's sides, by its clip x, y and w rows.
    pub fn sides(r0: Vec4, r1: Vec4, r3: Vec4) -> [Vec4; 4] {
        [r3 + r0, r3 - r0, r3 + r1, r3 - r1]
    }

    /// The planes, for a GPU cull.
    pub fn planes(&self) -> &[Vec4; 6] {
        &self.0
    }

    /// How far past the near plane the box begins, in the planes' own units.
    fn depth(&self, bounds: &Aabb) -> f32 {
        let normal = self.0[4].truncate();
        let nearest = Vec3::select(normal.cmpge(Vec3::ZERO), bounds.min, bounds.max);
        normal.dot(nearest) + self.0[4].w
    }

    /// Whether any part of the box may be inside (conservative).
    pub fn intersects(&self, bounds: &Aabb) -> bool {
        if bounds.is_empty() {
            return false;
        }
        self.0.iter().all(|plane| reaches(plane, bounds))
    }
}

/// Whether any part of the box is on a plane's inner side.
pub(crate) fn reaches(plane: &Vec4, bounds: &Aabb) -> bool {
    let normal = plane.truncate();
    let farthest = Vec3::select(normal.cmpge(Vec3::ZERO), bounds.max, bounds.min);
    normal.dot(farthest) + plane.w >= 0.0
}

/// The parts a view pass sees: shown, in its view layer (`ViewLayer::of`),
/// inside the frustum.
/// Opaque parts are grouped by pass, features, material and batch key, voxel
/// volumes nearest first within theirs; blended parts are sorted back to
/// front from `eye`. Instance ids are offset by `base`.
pub(crate) fn view_list(
    parts: &Parts,
    layer: ViewLayer,
    frustum: &Frustum,
    eye: Vec3,
    base: u32,
) -> DrawList {
    let mut entries: Vec<Entry> = Vec::new();
    for (id, state) in parts.state.iter().enumerate() {
        if !state.shown
            || state.shadow_only
            || ViewLayer::of(state.layer) != layer
            || !parts.listed(id as PartId)
            || !frustum.intersects(parts.cull_bounds(id as PartId))
        {
            continue;
        }
        let pass = Pass::of(state.class, state.mirrored);
        let bounds = parts.cull_bounds(id as PartId);
        let (features, order) = if pass.blends() {
            // Farthest first: larger distances sort earlier.
            let center = (bounds.min + bounds.max) * 0.5;
            (
                Features::default(),
                farthest_first(center.distance_squared(eye)),
            )
        } else if is_volume(state.class.features) {
            (state.class.features, volume_order(bounds, eye))
        } else {
            (state.class.features, by_material(state))
        };
        // What is left out of the GPU's candidates comes after them, as
        // blended parts do (`split_opaque`).
        let rank = if pass.blends() {
            2
        } else {
            u8::from(state.cut)
        };
        entries.push(((rank, pass.bucket()), features, order, id as PartId, pass));
    }
    group(parts, entries, base)
}

/// ((which come first: a caster list's depth writers, or a view's opaque
/// parts that are whole, sort bucket), features (opaque passes), order within
/// the bucket, part, pass the part draws with)
type Entry = ((u8, Pass), Features, u64, PartId, Pass);

/// Opaque order within a pipeline: by material, then by the buffer the mesh
/// shares (`arena.rs`), so batches of one material bind nothing between them
/// but a buffer now and then, then by batch key. Buffers past the 255th are
/// one to the order, and keys past 24 bits wrap: such batches bind, or part,
/// more often.
fn by_material(state: &PartState) -> u64 {
    (u64::from(state.material) << 32) | by_buffer(state)
}

/// The order of casters that read no material: by buffer, then by batch key.
fn by_buffer(state: &PartState) -> u64 {
    let chunk = (state.place).map_or(0xff, |place| u64::from(place.chunk.min(0xff)));
    (chunk << 24) | u64::from(state.key & 0xff_ffff)
}

/// Blended order: larger squared distances sort earlier.
fn farthest_first(distance_squared: f32) -> u64 {
    u64::from(u32::MAX - distance_squared.to_bits())
}

/// The bits a view leaves off the squared distances it orders volumes by:
/// steps of an eighth of the distance or less, so a moving camera seldom
/// changes the list.
const VOLUME_ORDER_BITS: u32 = 21;

/// Voxel volumes' order, which all share one material and batch key: smaller
/// distances sort earlier, less their last `bits` bits.
fn nearest_first(distance: f32, bits: u32) -> u64 {
    u64::from(distance.max(0.0).to_bits() >> bits)
}

/// A volume's order in a view from `eye`.
fn volume_order(bounds: &Aabb, eye: Vec3) -> u64 {
    let nearest = eye.clamp(bounds.min, bounds.max);
    nearest_first(nearest.distance_squared(eye), VOLUME_ORDER_BITS)
}

/// Bring the volumes of a list of `opaque_candidates`, which outlives the
/// eye it was made for, to the order `view_list` draws them in from `eye`:
/// each kind of them is one batch, whose ids change places, visiting only the
/// pre-identified `volume_batches` indices so static chunk worlds with tens of
/// thousands of batches never scan non-volume batches on camera movement.
pub(crate) fn order_volume_batches(
    parts: &Parts,
    list: &mut DrawList,
    volume_batches: &[usize],
    eye: Vec3,
) -> Vec<std::ops::Range<usize>> {
    if volume_batches.is_empty() {
        return Vec::new();
    }
    let base = list.batches.first().map_or(0, |batch| batch.first_instance);
    let mut changed = Vec::new();
    for &index in volume_batches {
        let batch = &list.batches[index];
        let first = (batch.first_instance - base) as usize;
        let range = first..first + batch.instances as usize;
        let ids = &mut list.ids[range.clone()];
        let order = |id: &PartId| (volume_order(parts.cull_bounds(*id), eye), *id);
        if !ids.is_sorted_by_key(order) {
            ids.sort_unstable_by_key(order);
            changed.push(range);
        }
    }
    changed
}

/// Partition a view layer's shown parts in one pass on regroup: its opaque
/// GPU-cull candidates (grouped, unculled) and the CPU-listed part ids
/// (blended parts, scatter runs, and parts cut by marks) so camera movement
/// only frustum-culls the latter via [`cpu_list_from`].
pub(crate) fn gpu_view_candidates(
    parts: &Parts,
    layer: ViewLayer,
    base: u32,
) -> (DrawList, Vec<PartId>) {
    let mut entries: Vec<Entry> = Vec::new();
    let mut cpu_parts: Vec<PartId> = Vec::new();
    for (id, state) in parts.state.iter().enumerate() {
        if !state.shown
            || state.shadow_only
            || ViewLayer::of(state.layer) != layer
            || !parts.listed(id as PartId)
        {
            continue;
        }
        let pass = Pass::of(state.class, state.mirrored);
        if pass.blends() || state.copies.is_some() || state.cut {
            cpu_parts.push(id as PartId);
            continue;
        }
        entries.push((
            (0, pass),
            state.class.features,
            by_material(state),
            id as PartId,
            pass,
        ));
    }
    (group(parts, entries, base), cpu_parts)
}

/// The opaque parts a view layer may draw, grouped as `view_list` groups
/// them but not culled: the GPU cull (`culling.rs`) tests each against the
/// frustum. Rebuilt only when the parts regroup, the volumes among them in no
/// order of the eye's (`order_volumes`). A scatter run is not a candidate:
/// its copies draw from their own rows, so the CPU list keeps it
/// (`cpu_list`), and so it does a part cut by marks, which draws in runs.
#[cfg(test)]
pub(crate) fn opaque_candidates(parts: &Parts, layer: ViewLayer, base: u32) -> DrawList {
    gpu_view_candidates(parts, layer, base).0
}

/// What the CPU lists beside GPU-culled opaque candidates, scanning only the
/// pre-partitioned `candidates` (blended parts, scatter runs, and cut parts)
/// collected once per regroup by [`gpu_view_candidates`].
pub(crate) fn cpu_list_from(
    parts: &Parts,
    candidates: &[PartId],
    frustum: &Frustum,
    eye: Vec3,
    base: u32,
) -> DrawList {
    if candidates.is_empty() {
        return DrawList::default();
    }
    let mut entries: Vec<Entry> = Vec::with_capacity(candidates.len());
    for &id in candidates {
        let state = &parts.state[id as usize];
        let bounds = parts.cull_bounds(id);
        if !frustum.intersects(bounds) {
            continue;
        }
        let pass = Pass::of(state.class, state.mirrored);
        let center = (bounds.min + bounds.max) * 0.5;
        entries.push((
            (0, pass.bucket()),
            Features::default(),
            farthest_first(center.distance_squared(eye)),
            id,
            pass,
        ));
    }
    group(parts, entries, base)
}

/// What the CPU lists beside GPU-culled opaque candidates: the scatter runs
/// and the parts cut by marks that a view pass sees, then its blended parts
/// back to front from `eye`, whose order is the camera's.
#[cfg(test)]
pub(crate) fn cpu_list(
    parts: &Parts,
    layer: ViewLayer,
    frustum: &Frustum,
    eye: Vec3,
    base: u32,
) -> DrawList {
    let (_, cpu_parts) = gpu_view_candidates(parts, layer, base);
    cpu_list_from(parts, &cpu_parts, frustum, eye, base)
}

/// A view list split for occlusion culling (`occlusion.rs`): its opaque
/// parts, which the GPU cull tests and draws (`culling.rs`), and what the
/// CPU still draws: its scatter runs, parts cut by marks and blended parts.
/// The opaque parts' ids lead the list's (they sort first, and scatter runs
/// take none), so each keeps its place in the instance buffer.
pub(crate) fn split_opaque(parts: &Parts, list: DrawList) -> (DrawList, DrawList) {
    let mut opaque = DrawList::default();
    let mut rest = DrawList {
        runs: list.runs,
        ..DrawList::default()
    };
    for batch in list.batches {
        let state = &parts.state[batch.part as usize];
        if batch.pass.blends() || state.copies.is_some() || state.cut {
            rest.batches.push(batch);
        } else {
            opaque.batches.push(batch);
        }
    }
    let leading = opaque.drawn() as usize;
    opaque.ids = list.ids[..leading].to_vec();
    rest.ids = list.ids[leading..].to_vec();
    (opaque, rest)
}

/// Parts that may cast shadows: every shown triangle part of the scene layer
/// whose node casts (`ShadowCasting::Cast`) and whose material does (an
/// opaque one, or a blended one with `translucent_shadow`). A scatter run
/// is one candidate.
pub(crate) fn caster_candidates(parts: &Parts, layer: RenderLayer) -> Vec<PartId> {
    (0..parts.state.len() as PartId)
        .filter(|&id| casts(parts, id, layer))
        .collect()
}

/// Whether a part is a caster candidate of `layer` (`caster_candidates`).
pub(crate) fn casts(parts: &Parts, id: PartId, layer: RenderLayer) -> bool {
    let state = &parts.state[id as usize];
    state.shown
        && state.layer == layer
        && may_cast(state.class, state.casts_shadows, state.layer)
        && parts.listed(id)
}

/// Whether a part casts a coloured sun shadow into cascades of `layer`.
pub(crate) fn tinted_casts(parts: &Parts, id: PartId, layer: RenderLayer) -> bool {
    let state = &parts.state[id as usize];
    state.shown
        && state.layer == layer
        && state.casts_shadows
        && state.class.tinted_shadow
        && !state.class.lines
        && matches!(layer, RenderLayer::Scene | RenderLayer::Backdrop)
        && parts.listed(id)
}

/// Parts of `layer` that cast coloured sun shadows into cascades.
pub(crate) fn tinted_caster_candidates(parts: &Parts, layer: RenderLayer) -> Vec<PartId> {
    (0..parts.state.len() as PartId)
        .filter(|&id| tinted_casts(parts, id, layer))
        .collect()
}

/// One cascade's tinted-shadow casters inside `frustum`.
/// Multiplicative tint blending is order-independent, so tinted meshes sharing
/// pass, features, material and mesh batch together as opaque passes do.
pub(crate) fn tinted_caster_list(
    parts: &Parts,
    candidates: &[PartId],
    frustum: &Frustum,
    base: u32,
) -> DrawList {
    let entries: Vec<Entry> = candidates
        .iter()
        .copied()
        .filter(|&id| frustum.intersects(parts.cull_bounds(id)))
        .map(|id| {
            let state = &parts.state[id as usize];
            let opaque = PartClass {
                blend: false,
                ..state.class
            };
            let pass = Pass::of(opaque, state.mirrored);
            let features = (state.class.features | Features::SHADOW_TINT).map_caster();
            let order = by_material(state);
            ((0, pass), features, order, id, pass)
        })
        .collect();
    group(parts, entries, base)
}

/// Whether the selected copies of a scatter part cast, as far as the part
/// says (`scatter_select.rs`, whose runs each say whether they cast too):
/// its node casts and its material does. Only such a part's selected
/// variant has a caster pipeline.
pub(crate) fn copies_may_cast(class: PartClass, node_casts: bool) -> bool {
    node_casts && class.shadow
}

/// What `casts` asks of a part that holds for as long as the part does: its
/// node casts (`node_casts`), its material does, it is drawn in triangles,
/// and its layer has shadow maps (the scene's or the backdrop's; the
/// viewmodel, debug and UI layers have none). Only such a part has a caster
/// pipeline (`Layouts::note_variant`).
pub(crate) fn may_cast(class: PartClass, node_casts: bool, layer: RenderLayer) -> bool {
    node_casts
        && class.shadow
        && !class.lines
        && matches!(layer, RenderLayer::Scene | RenderLayer::Backdrop)
}

/// The candidates whose bounds touch a sphere (centre, radius).
pub(crate) fn within_reach(
    parts: &Parts,
    candidates: &[PartId],
    reach: (Vec3, f32),
) -> Vec<PartId> {
    (candidates.iter().copied())
        .filter(|&id| touches(parts, id, reach))
        .collect()
}

/// Whether a part's bounds touch a sphere (centre, radius).
pub(crate) fn touches(parts: &Parts, id: PartId, reach: (Vec3, f32)) -> bool {
    meets(parts.cull_bounds(id), reach)
}

/// Whether a box touches a sphere (centre, radius).
pub(crate) fn meets(bounds: &Aabb, (centre, radius): (Vec3, f32)) -> bool {
    !bounds.is_empty()
        && (bounds.min.max(centre.min(bounds.max))).distance_squared(centre) <= radius * radius
}

/// One shadow layer's casters: the candidates inside its frustum.
pub(crate) fn caster_list(
    parts: &Parts,
    candidates: &[PartId],
    frustum: &Frustum,
    near: bool,
    base: u32,
) -> DrawList {
    group(
        parts,
        caster_entries(parts, candidates, frustum, near),
        base,
    )
}

fn caster_entries(
    parts: &Parts,
    candidates: &[PartId],
    frustum: &Frustum,
    near: bool,
) -> Vec<Entry> {
    (candidates.iter().copied())
        .filter(|&id| frustum.intersects(parts.cull_bounds(id)))
        .map(|id| caster_entry(parts, id, frustum, near))
        .collect()
}

/// A caster whose shader writes its depth: a voxel volume, whose rays meet
/// its cells, or a distant tree's card.
fn writes_depth(features: Features) -> bool {
    is_volume(features) || features.contains(Features::IMPOSTOR)
}

/// How many of a caster list's batches, all at its front, write their depth
/// (`writes_depth`).
pub(crate) fn depth_writers(parts: &Parts, batches: &[Batch]) -> usize {
    let writes = |batch: &Batch| writes_depth(parts.state[batch.part as usize].class.features);
    let first = batches.partition_point(writes);
    debug_assert!(!batches[first..].iter().any(writes));
    first
}

/// A caster's place among those of a layer: first those that write their
/// depth, for `depth_writers`. A blended part that casts
/// (`translucent_shadow`) casts as opaque. A lamp's `near` view takes the
/// faces toward the lamp alone (`CastFaces::Toward`), of a double-sided part
/// too, so there it casts as a single-sided one, apart from mirrored ones.
fn caster_entry(parts: &Parts, id: PartId, frustum: &Frustum, near: bool) -> Entry {
    let state = &parts.state[id as usize];
    let opaque = PartClass {
        blend: false,
        double_sided: state.class.double_sided && !near,
        ..state.class
    };
    let pass = Pass::of(opaque, state.mirrored);
    let features = state.class.features.map_caster();
    let order = if features.contains(Features::VOLUME) {
        nearest_first(frustum.depth(parts.cull_bounds(id)), 0)
    } else if features.caster_reads_material() {
        by_material(state)
    } else {
        by_buffer(state)
    };
    let bucket = if writes_depth(features) {
        0
    } else if !near && state.class.closed_caster {
        1
    } else {
        2
    };
    ((bucket, pass), features, order, id, pass)
}

/// What a shadow layer draws of some casters: those its own view holds, and
/// those its light's near view does (`shadows.rs`).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Casters {
    pub own: DrawList,
    pub near: DrawList,
    /// The parts of a long list, for `holds`.
    set: Option<PartSet>,
}

/// One that comes looks past those that go about its place, which are up to all
/// that go: past so many for each one listed, sorting them anew takes less.
const PASSED: u64 = 32;

/// A list this long or shorter is searched.
const SEARCHED: usize = 16;

/// A lamp's near view (`shadows.rs`).
pub(crate) struct NearView<'a> {
    frustum: Frustum,
    /// Its corners in the world.
    corners: [Vec3; 8],
    volumes: &'a Volumes,
}

impl<'a> NearView<'a> {
    pub fn new(view: &Mat4, volumes: &'a Volumes) -> Self {
        let out = view.inverse();
        let corner = |at: usize| {
            let side = |bit: usize| if at >> bit & 1 == 1 { 1.0 } else { -1.0 };
            out.project_point3(Vec3::new(side(0), side(1), (at >> 2) as f32))
        };
        Self {
            frustum: Frustum::new(view),
            corners: std::array::from_fn(corner),
            volumes,
        }
    }

    /// The casters among `candidates` that may cast through it.
    fn of(&self, parts: &Parts, candidates: &[PartId]) -> Vec<PartId> {
        (candidates.iter().copied())
            .filter(|&id| self.holds(parts, id))
            .collect()
    }

    /// Whether a caster candidate may cast through it. A lamp in a room is
    /// in the box of the room's volume, whose cells are often all farther.
    fn holds(&self, parts: &Parts, id: PartId) -> bool {
        casts_near(parts.state[id as usize].class.features)
            && self.frustum.intersects(parts.cull_bounds(id))
            && (parts.volumes.get(&id)).is_none_or(|volume| {
                let to_volume = parts.world(id).inverse();
                let mut within = Aabb::EMPTY;
                for corner in self.corners {
                    within.include(to_volume.transform_point3(corner));
                }
                self.volumes.fills(volume, &within)
            })
    }
}

/// What a shadow layer's own view and its light's near view hold.
pub(crate) struct CasterViews<'a> {
    own: Frustum,
    near: Option<&'a NearView<'a>>,
}

impl<'a> CasterViews<'a> {
    pub fn new(view: &Mat4, near: Option<&'a NearView<'a>>) -> Self {
        Self {
            own: Frustum::new(view),
            near,
        }
    }

    /// Whether a caster candidate casts through either.
    pub fn see(&self, parts: &Parts, id: PartId) -> bool {
        self.own.intersects(parts.cull_bounds(id))
            || self.near.is_some_and(|near| near.holds(parts, id))
    }
}

impl Casters {
    pub fn new(
        parts: &Parts,
        candidates: &[PartId],
        view: &Mat4,
        near: Option<&NearView>,
        base: u32,
    ) -> Self {
        let own = caster_list(parts, candidates, &Frustum::new(view), false, base);
        let near = near.map_or_else(DrawList::default, |near| {
            let base = base + own.instances();
            caster_list(
                parts,
                &near.of(parts, candidates),
                &near.frustum,
                true,
                base,
            )
        });
        Self::of(own, near)
    }

    /// Those without the parts `gone` and with `come`, each of which may be
    /// of both, seen by the same `views`: what `new` makes of them all, but it
    /// looks at no part that stays. One of a town's or a forest's thousands
    /// leaves a list for every step of what moves.
    pub fn edited(
        &self,
        parts: &Parts,
        gone: &[PartId],
        come: &[PartId],
        views: &CasterViews,
        base: u32,
    ) -> Self {
        let gone: PartSet = gone.iter().copied().collect();
        let own = self.own.edited(parts, &gone, come, &views.own, false, base);
        let near = views.near.map_or_else(DrawList::default, |near| {
            let base = base + own.instances();
            let come = near.of(parts, come);
            self.near
                .edited(parts, &gone, &come, &near.frustum, true, base)
        });
        Self::of(own, near)
    }

    fn of(own: DrawList, near: DrawList) -> Self {
        let mut casters = Self {
            own,
            near,
            set: None,
        };
        if casters.parts().count() > SEARCHED {
            casters.set = Some(casters.parts().collect());
        }
        casters
    }

    /// Whether they draw a part or scatter run.
    pub fn holds(&self, id: PartId) -> bool {
        match &self.set {
            Some(set) => set.contains(&id),
            None => self.parts().any(|part| part == id),
        }
    }

    /// Their ids start `to` in the instance buffer, no longer `from`.
    pub fn rebase(&mut self, from: u32, to: u32) {
        self.own.rebase(from, to);
        self.near.rebase(from, to);
    }

    /// The ids they take in the instance buffer, in its order.
    pub fn ids(&self) -> impl Iterator<Item = PartId> + '_ {
        self.own.ids.iter().chain(&self.near.ids).copied()
    }

    /// The parts and scatter runs they draw.
    pub fn parts(&self) -> impl Iterator<Item = PartId> + '_ {
        self.ids().chain(self.own.runs.iter().copied())
    }

    pub fn batches(&self) -> impl Iterator<Item = &Batch> {
        self.own.batches.iter().chain(&self.near.batches)
    }

    pub fn instances(&self) -> u32 {
        self.own.instances() + self.near.instances()
    }
}

/// Whether what draws with `features` may cast through a lamp's near view: a
/// scatter copy or a distant tree's card casts through its layer's own alone.
pub(crate) fn casts_near(features: Features) -> bool {
    !features.contains(Features::SCATTER)
        && !features.contains(Features::SCATTER_SELECTED)
        && !features.contains(Features::IMPOSTOR)
}

/// Batch sorted entries into instance runs.
fn group(parts: &Parts, mut entries: Vec<Entry>, base: u32) -> DrawList {
    entries.sort_unstable();
    let mut grouped = Grouped::new(parts, base, entries.len(), 0);
    for (_, _, _, id, pass) in entries {
        grouped.push(id, pass);
    }
    grouped.list
}

/// A draw list as its parts come, in their order. A scatter run is a batch of
/// its own, its instances its copies (`scatter.rs`), not ids.
struct Grouped<'a> {
    parts: &'a Parts,
    base: u32,
    list: DrawList,
    /// A part of the last batch, which the next may be of too.
    previous: Option<(Pass, PartId)>,
}

impl<'a> Grouped<'a> {
    fn new(parts: &'a Parts, base: u32, ids: usize, batches: usize) -> Self {
        let list = DrawList {
            ids: Vec::with_capacity(ids),
            batches: Vec::with_capacity(batches),
            ..DrawList::default()
        };
        Self {
            parts,
            base,
            list,
            previous: None,
        }
    }

    fn push(&mut self, id: PartId, pass: Pass) {
        let Some(copies) = self.parts.state[id as usize].copies else {
            return self.extend(&[id], pass);
        };
        // A part without rows (`scatter.rs`) draws nothing.
        if copies.count == 0 {
            return;
        }
        self.run(Batch {
            pass,
            part: id,
            first_instance: copies.first / crate::scatter::WHOLE_ROWS,
            instances: copies.count / crate::scatter::WHOLE_ROWS,
        });
    }

    fn run(&mut self, batch: Batch) {
        self.list.runs.push(batch.part);
        self.list.batches.push(batch);
        // The next part starts a batch of its own.
        self.previous = None;
    }

    /// Parts of one batch key, none a scatter run, and one alone if blended.
    fn extend(&mut self, ids: &[PartId], pass: Pass) {
        let (Some(&part), Some(&last)) = (ids.first(), ids.last()) else {
            return;
        };
        let key = |part: PartId| self.parts.state[part as usize].key;
        let joins = !pass.blends()
            && (self.previous).is_some_and(|(of, before)| of == pass && key(before) == key(part));
        match self.list.batches.last_mut() {
            Some(batch) if joins => batch.instances += ids.len() as u32,
            _ => self.list.batches.push(Batch {
                pass,
                part,
                first_instance: self.base + self.list.ids.len() as u32,
                instances: ids.len() as u32,
            }),
        }
        self.previous = Some((pass, last));
        self.list.ids.extend_from_slice(ids);
    }

    /// The batches of `list`, of the same parts, from one place to another.
    fn copy(&mut self, list: &DrawList, from: Place, to: Place) {
        if from.batch == to.batch {
            return;
        }
        // The first may join what comes before it here. The others follow one
        // that they followed there.
        let first = list.batches[from.batch];
        let (ids, from) = match list.batch_at(from) {
            (_, next) if next.run > from.run => {
                self.run(first);
                (&[][..], next)
            }
            batch => batch,
        };
        self.extend(ids, first.pass);
        let batches = &list.batches[from.batch..to.batch];
        let Some(last) = batches.last() else { return };
        let runs = &list.runs[from.run..to.run];
        let (copied, start) = (self.list.batches.len(), self.list.ids.len());
        self.list.batches.extend_from_slice(batches);
        self.list.ids.extend_from_slice(&list.ids[from.id..to.id]);
        self.list.runs.extend_from_slice(runs);
        let mut runs = runs.iter().peekable();
        let mut first_instance = self.base + start as u32;
        for batch in &mut self.list.batches[copied..] {
            // A run's instances are its copies' rows.
            if runs.next_if_eq(&&batch.part).is_none() {
                batch.first_instance = first_instance;
                first_instance += batch.instances;
            }
        }
        let run = self.list.runs.last() == Some(&last.part);
        self.previous = (self.list.ids.last())
            .filter(|_| !run)
            .map(|id| (last.pass, *id));
    }
}

/// A place in a draw list: before which batch, id and scatter run.
#[derive(Clone, Copy, Default)]
struct Place {
    batch: usize,
    id: usize,
    run: usize,
}

/// The first of `count` places that is not `before` another thing, where all
/// that are come first. A place may not tell (`None`).
fn first_past(count: usize, before: impl Fn(usize) -> Option<bool>) -> usize {
    let (mut first, mut end) = (0, count);
    while first < end {
        let middle = first + (end - first) / 2;
        match (middle..end).find_map(|at| before(at).map(|before| (at, before))) {
            Some((at, true)) => first = at + 1,
            _ => end = middle,
        }
    }
    first
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::camera::rh::view::look_to_mat4;

    fn aabb(min: [f32; 3], max: [f32; 3]) -> Aabb {
        Aabb {
            min: Vec3::from(min),
            max: Vec3::from(max),
        }
    }

    #[test]
    fn frustum_keeps_boxes_in_front_and_drops_boxes_behind_or_aside() {
        let view = look_to_mat4(Vec3::ZERO, Vec3::NEG_Z, Vec3::Y);
        let projection = depth::perspective(60f32.to_radians(), 16.0 / 9.0, 0.1, 100.0);
        let frustum = Frustum::new(&(projection * view));
        assert!(frustum.intersects(&aabb([-0.5, -0.5, -5.5], [0.5, 0.5, -4.5])));
        assert!(!frustum.intersects(&aabb([-0.5, -0.5, 4.5], [0.5, 0.5, 5.5])));
        assert!(!frustum.intersects(&aabb([40.0, -0.5, -5.5], [41.0, 0.5, -4.5])));
        assert!(!frustum.intersects(&aabb([-0.5, -0.5, -200.0], [0.5, 0.5, -150.0])));
        // A box straddling the near plane and the left edge is kept.
        assert!(frustum.intersects(&aabb([-50.0, -1.0, -3.0], [-1.0, 1.0, 1.0])));
        assert!(!frustum.intersects(&Aabb::EMPTY));
    }

    /// A caster of batch key `key`, at `at`. What the order goes by follows
    /// from the key, less its bits past the 24th.
    fn caster(key: u32, at: Vec3) -> PartState {
        let kind = key & 0xff_ffff;
        let copies = (kind % 11 == 5).then_some(crate::scatter::CopyRange {
            first: kind * crate::scatter::WHOLE_ROWS,
            count: kind % 3 * crate::scatter::WHOLE_ROWS,
            refused: 0,
        });
        let features = match kind % 7 {
            _ if copies.is_some() => Features::SCATTER,
            1 => Features::VOLUME,
            2 => Features::IMPOSTOR,
            _ => Features::default(),
        };
        let bounds = Aabb {
            min: at - 0.5,
            max: at + 0.5,
        };
        PartState {
            class: PartClass {
                blend: false,
                double_sided: kind % 4 == 3,
                lines: false,
                shadow: true,
                tinted_shadow: false,
                closed_caster: false,
                features,
            },
            key,
            material: kind % 5,
            place: None,
            local_bounds: bounds,
            world_bounds: bounds,
            listed_bounds: bounds,
            displacement: 0.0,
            mirrored: kind % 9 == 8,
            local: None,
            shown: true,
            layer: RenderLayer::Scene,
            casts_shadows: true,
            shadow_only: false,
            view_only: false,
            copies,
            carried: false,
            scatter_level: None,
            cut: false,
            went: false,
        }
    }

    /// Whole numbers below what is asked, the same every time.
    fn numbers() -> impl FnMut(u32) -> u32 {
        let mut state = 7u32;
        move |below| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 8) % below
        }
    }

    /// A sun's view of what stands within `reach` of the middle.
    fn sun(reach: f32) -> Frustum {
        let view = look_to_mat4(Vec3::Y * 50.0, Vec3::new(0.3, -1.0, 0.2), Vec3::Z);
        let projection = depth::orthographic(reach, reach, 0.0, 200.0);
        Frustum::new(&(projection * view))
    }

    #[test]
    fn an_edited_caster_list_is_the_one_made_anew() {
        let mut below = numbers();
        // As many meshes as parts, and a few that many parts share; some keys
        // differ in the bits the order leaves out alone.
        for (kinds, sides) in [(400, 1), (12, 1), (12, 3)] {
            let mut made = || {
                let kind = below(kinds) | below(sides) << 24;
                let mut along = || below(120) as f32 - 60.0;
                caster(kind, Vec3::new(along(), 0.0, along()))
            };
            let mut parts = Parts::default();
            parts.state = (0..400).map(|_| made()).collect();
            let frustum = sun(45.0);
            let list = |parts: &Parts, near, base| {
                let all = caster_candidates(parts, RenderLayer::Scene);
                caster_list(parts, &all, &frustum, near, base)
            };
            for near in [false, true] {
                let mut before = list(&parts, near, 0);
                assert!(before.batches.len() > 10 && !before.runs.is_empty());
                for step in 0..200u32 {
                    // Those that go leave their id to another, or to none. Now
                    // and then they are nearly all, or all.
                    let changed: Vec<PartId> = if step % 25 == 24 {
                        (step % 2..400).collect()
                    } else {
                        (0..step % 23 * (step % 7))
                            .map(|at| (step * 31 + at * at * 7 + at) % 400)
                            .collect()
                    };
                    for &id in &changed {
                        parts.state[id as usize] = made();
                        parts.state[id as usize].shown = (id + step) % 3 > 0;
                    }
                    let come: Vec<PartId> = (0..400)
                        .filter(|id| changed.contains(id))
                        .filter(|&id| casts(&parts, id, RenderLayer::Scene))
                        .collect();
                    let gone = changed.iter().copied().collect();
                    // It is listed from elsewhere in the buffer too.
                    let base = step;
                    let edited = before.edited(&parts, &gone, &come, &frustum, near, base);
                    assert_eq!(edited, list(&parts, near, base), "step {step}");
                    before = edited;
                }
            }
        }
    }

    #[test]
    fn casters_that_read_no_material_come_by_what_they_are_drawn_from() {
        // Meshes of six materials, in four of the arena's buffers.
        let placed = |features: Features| {
            let mut parts = Parts::default();
            parts.state = (0..60)
                .map(|id| {
                    let mut state = caster(0, Vec3::ZERO);
                    state.class.features = features;
                    state.key = id;
                    state.material = id * 7 % 6;
                    state.place = Some(crate::arena::Place {
                        chunk: id * 5 % 4,
                        index_chunk: 0,
                        streams: crate::arena::Streams::Plain,
                        base_vertex: 0,
                        first_index: 0,
                    });
                    state
                })
                .collect();
            let all = caster_candidates(&parts, RenderLayer::Scene);
            let list = caster_list(&parts, &all, &sun(45.0), false, 0);
            // How often one batch's material and buffer are not the last's.
            let changes = |of: fn(&PartState) -> u32| {
                let of = |batch: &Batch| of(&parts.state[batch.part as usize]);
                let pairs = list.batches.windows(2);
                pairs.filter(|pair| of(&pair[0]) != of(&pair[1])).count()
            };
            assert_eq!(list.batches.len(), 60);
            (
                changes(|state| state.material),
                changes(|state| state.place.expect("placed").chunk),
            )
        };
        for features in [Features::default(), Features::CUBE_FACES] {
            assert_eq!(placed(features | Features::NORMAL_MAP).1, 3);
        }
        assert_eq!(placed(Features::MASK).0, 5);
    }

    /// What a hundred casters that change cost the lists of a sun's four
    /// cascades, among many of a mesh each.
    #[test]
    #[ignore = "a timing bench: run explicitly with --release"]
    fn what_a_few_changed_casters_cost() {
        const CHANGED: usize = 100;
        const AMONG: u32 = 8;
        let mut below = numbers();
        for count in [2_000, 6_000, 20_000] {
            let mut parts = Parts::default();
            // One material, no order of place or mesh among the ids.
            let mut made = |key: u32| PartState {
                class: caster(0, Vec3::ZERO).class,
                material: 0,
                copies: None,
                mirrored: false,
                ..caster(
                    key,
                    Vec3::new(below(200) as f32 - 100.0, 0.0, below(200) as f32 - 100.0),
                )
            };
            // They lie among eight times as many parts that cast nothing here,
            // as a wood's do that is drawn from another level of detail.
            parts.state = (0..count * AMONG)
                .map(|id| PartState {
                    shown: id % AMONG == 0,
                    ..made(id * 7919 % (count * AMONG))
                })
                .collect();
            let views = [30.0, 60.0, 100.0, 160.0].map(|reach| CasterViews {
                own: sun(reach),
                near: None,
            });
            let all = caster_candidates(&parts, RenderLayer::Scene);
            let mut layers: Vec<Casters> = (views.iter())
                .map(|view| {
                    let own = caster_list(&parts, &all, &view.own, false, 0);
                    Casters::of(own, DrawList::default())
                })
                .collect();
            let mut times = Vec::new();
            // The rest of a frame, which leaves none of this in the cache.
            let mut elsewhere = vec![0u8; 128 << 20];
            for step in 0..60 {
                (elsewhere.iter_mut().step_by(64)).for_each(|byte| *byte = byte.wrapping_add(1));
                let changed: Vec<PartId> = (0..CHANGED)
                    .map(|at| ((step * 131 + at * 59) % count as usize) as PartId * AMONG)
                    .collect();
                let started = crate::Instant::now();
                for (layer, view) in layers.iter_mut().zip(&views) {
                    let edited = layer.edited(&parts, &changed, &changed, view, 0);
                    assert!(edited == *layer);
                    *layer = edited;
                }
                times.push(started.elapsed());
            }
            times.sort_unstable();
            println!(
                "{count} casters, {CHANGED} changed: {:.3} ms in the middle, {:.3} at most",
                times[times.len() / 2].as_secs_f64() * 1e3,
                times[times.len() - 1].as_secs_f64() * 1e3
            );
        }
    }

    /// With GPU culling a view's volumes draw nearest first from wherever it
    /// is, as those of the CPU's list do.
    #[test]
    fn volumes_stay_nearest_first_under_gpu_culling_as_the_eye_moves() {
        use render_host_contracts::{
            RendererCameraPose, RendererCameraProjection, RendererCompositionCamera,
        };
        use render_model::{
            RenderDiff, RenderFrameDiff, RenderHandle, RendererSettingsDescriptor, Transform,
            VolumeBox, VolumeCells, VolumePaletteEntry, VoxelVolume, VoxelVolumeInstanceDescriptor,
        };
        const DIMS: [u32; 3] = [4; 3];
        const COUNT: u64 = 40;
        const NEAR: f64 = 2.0;

        let (_turn, gpu) = crate::gpu::test_device::alone();
        let settings = RendererSettingsDescriptor {
            gpu_culling: true,
            ..RendererSettingsDescriptor::DEFAULT
        };
        let options = crate::RendererOptions {
            settings,
            ..Default::default()
        };
        let mut renderer = crate::Renderer::new(&gpu, options);
        let mut ops = vec![RenderDiff::DefineVoxelVolume {
            volume: VoxelVolume {
                id: "volume/block".to_owned(),
                cell_size: 0.1,
                texture_origin: [0; 3],
                half_cells: false,
                corner_occlusion: 0.0,
                materials: vec!["material/none".to_owned()],
                palette: vec![VolumePaletteEntry::default(); 2],
                occupied: Some(VolumeBox {
                    min: [0; 3],
                    max: DIMS,
                }),
                cells: VolumeCells::from_fn(DIMS, |_| 1),
            },
        }];
        // Along a line, in no order of it.
        ops.extend(
            (0..COUNT).map(|index| RenderDiff::CreateVoxelVolumeInstance {
                handle: RenderHandle::new(1 + index),
                parent: None,
                instance: VoxelVolumeInstanceDescriptor {
                    volume: "volume/block".to_owned(),
                    transform: Transform {
                        translation: [(index * 17 % COUNT) as f32, 0.0, 0.0],
                        ..Transform::IDENTITY
                    },
                    visible: true,
                    layer: RenderLayer::Scene,
                    shadow_casting: Default::default(),
                    metadata: Default::default(),
                    in_place_of: None,
                },
            }),
        );
        let _ = renderer.apply(&RenderFrameDiff { ops }, &crate::NoResources);
        let target = crate::OffscreenTarget::new(&gpu, 128, 72, renderer.samples());
        for x in [-5.0, 45.0, 20.0] {
            let pose = RendererCameraPose {
                position: [x, 0.0, NEAR],
                pitch_degrees: 0.0,
                yaw_degrees: 0.0,
            };
            let projection = RendererCameraProjection::Perspective {
                fov_y_degrees: 60.0,
                near: 0.1,
                far: 200.0,
            };
            let camera = RendererCompositionCamera {
                id: "camera".to_owned(),
                pose,
                basis: None,
                projection,
                motion: None,
                viewmodel_fov_y_degrees: 0.0,
            };
            renderer.render_offscreen(&camera, &target);
            let view = renderer.views[ViewLayer::World as usize].as_ref();
            let Some(candidates) = view.and_then(|view| view.candidates.as_ref()) else {
                crate::not_run::not_run("no GPU culling here");
                return;
            };
            let eye = Vec3::new(x as f32, 0.0, NEAR as f32);
            let away: Vec<f32> = (candidates.list.ids.iter())
                .map(|&id| {
                    let bounds = renderer.tables.parts.state[id as usize].world_bounds;
                    eye.clamp(bounds.min, bounds.max).distance_squared(eye)
                })
                .collect();
            assert_eq!(away.len(), COUNT as usize);
            // An order's step is a quarter of the squared distance.
            assert!(
                away.windows(2).all(|pair| pair[0] <= pair[1] * 1.25),
                "from {x}: {away:?}"
            );
        }
    }

    #[test]
    fn gpu_view_candidates_and_cpu_list_from_match_full_scans() {
        let mut parts = Parts::default();
        // Add 60 opaque static parts and 4 blended parts in the world layer.
        for i in 0..64u32 {
            let blend = i >= 60;
            let x = (i as f32) * 2.0 - 10.0;
            let bounds = Aabb {
                min: Vec3::new(x, 0.0, -5.0),
                max: Vec3::new(x + 1.0, 1.0, -4.0),
            };
            parts.state.push(PartState {
                class: PartClass {
                    blend,
                    double_sided: false,
                    lines: false,
                    shadow: !blend,
                    tinted_shadow: false,
                    closed_caster: false,
                    features: Features::default(),
                },
                key: i,
                material: i % 3,
                place: None,
                local_bounds: bounds,
                world_bounds: bounds,
                listed_bounds: bounds,
                displacement: 0.0,
                mirrored: false,
                local: None,
                shown: true,
                layer: RenderLayer::Scene,
                casts_shadows: !blend,
                shadow_only: false,
                view_only: false,
                carried: false,
                copies: None,
                scatter_level: None,
                cut: false,
                went: false,
            });
            parts.meta.push(None);
        }
        let view_proj = depth::orthographic(20.0, 20.0, 0.1, 100.0);
        let frustum = Frustum::new(&view_proj);
        let eye = Vec3::ZERO;
        let (opaque, cpu_parts) = gpu_view_candidates(&parts, ViewLayer::World, 0);
        assert_eq!(opaque, opaque_candidates(&parts, ViewLayer::World, 0));
        assert_eq!(cpu_parts, vec![60, 61, 62, 63]);
        let fast_cpu = cpu_list_from(&parts, &cpu_parts, &frustum, eye, opaque.instances());
        let full_cpu = cpu_list(&parts, ViewLayer::World, &frustum, eye, opaque.instances());
        assert_eq!(fast_cpu, full_cpu);
    }
}
