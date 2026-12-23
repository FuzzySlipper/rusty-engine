//! Which casters each shadow layer draws (`shadows.rs`). A layer whose view
//! changed is listed from every candidate. For the others the parts that
//! changed are weighed alone: a layer that neither drew one nor holds one now
//! keeps its lists and its map.

use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};

use glam::Vec3;
use render_model::RenderLayer;

use super::{Renderer, VIEW_REGIONS};
use crate::batch::{self, Casters, NearView};
use crate::shadow_area::Stale;
use crate::shadows::ShadowLayer;
use crate::tables::{PartId, Parts};
use crate::volumes::Volumes;

/// How many frames a caster lies still before a layer whose view changes
/// anyway counts it among its static casters again.
const RESTED_FRAMES: u64 = 30;

/// The parts whose casting may have changed since the layers were listed.
#[derive(Default)]
pub(crate) struct Changes {
    /// The casters that stand elsewhere (`Parts::moved`).
    pub moved: HashSet<PartId>,
    /// Those that came, went or are listed otherwise (`Parts::relisted`).
    pub relisted: HashSet<PartId>,
}

impl Changes {
    pub fn new(parts: &Parts, moved: HashSet<PartId>, relisted: HashSet<PartId>) -> Self {
        let casts = |id: &PartId| {
            [RenderLayer::Scene, RenderLayer::Backdrop]
                .into_iter()
                .any(|layer| batch::casts(parts, *id, layer))
        };
        Self {
            moved: moved.into_iter().filter(casts).collect(),
            relisted,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.moved.is_empty() && self.relisted.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = PartId> + '_ {
        self.moved.union(&self.relisted).copied()
    }
}

/// The caster candidates of a render layer: gathered by the first shadow
/// layer that asks, and once for the layers of a light that share a reach, as
/// a point light's six faces do.
struct Pool<'a> {
    parts: &'a Parts,
    world: OnceCell<Vec<PartId>>,
    backdrop: OnceCell<Vec<PartId>>,
    reached: Option<((Vec3, f32), Vec<PartId>)>,
}

impl<'a> Pool<'a> {
    fn new(parts: &'a Parts) -> Self {
        Self {
            parts,
            world: OnceCell::new(),
            backdrop: OnceCell::new(),
            reached: None,
        }
    }

    /// Those of `layer`'s render layer.
    fn all(&self, layer: &ShadowLayer) -> &[PartId] {
        let of = layer.casters_of();
        let pool = match of {
            RenderLayer::Backdrop => &self.backdrop,
            _ => &self.world,
        };
        pool.get_or_init(|| batch::caster_candidates(self.parts, of))
    }

    /// Those that may cast into `layer`: within its light's reach as well.
    fn of(&mut self, layer: &ShadowLayer) -> &[PartId] {
        let Some(reach) = layer.reach() else {
            return self.all(layer);
        };
        if self.reached.as_ref().is_none_or(|(at, _)| *at != reach) {
            let reached = batch::within_reach(self.parts, self.all(layer), reach);
            self.reached = Some((reach, reached));
        }
        &self.reached.as_ref().expect("gathered").1
    }
}

/// Whether time moves a caster: its stage reads it.
fn timed(parts: &Parts, id: PartId) -> bool {
    let caster = parts.state[id as usize].class.features.caster();
    caster.product() != 0 || caster.moves_with_time()
}

impl Renderer {
    /// Bring the shadow layers' casters up to date with the `changes` of the
    /// parts and the views the layers have now. A layer whose casters differ,
    /// or hold one that changed, is stale; the others keep their maps.
    pub(crate) fn cull_casters(&mut self, changes: &Changes) {
        if self.shadows.layers.is_empty() {
            return;
        }
        let started = crate::Instant::now();
        let (parts, volumes) = (&self.tables.parts, &self.volumes);
        let mut candidates = Pool::new(parts);
        // Casters follow the world and viewmodel lists in the instance
        // buffer: fixed layers' first, then cascades', so a fit moves no
        // fixed layer's list.
        let mut base = VIEW_REGIONS * parts.meta.len() as u32;
        let mut changed = false;
        for cascades in [false, true] {
            let layers = (self.shadows.layers.iter_mut())
                .filter(|layer| layer.is_cascade() == cascades && layer.has_view());
            for layer in layers {
                if std::mem::take(&mut layer.refit) {
                    layer.settle(self.shadow_frame);
                    let candidates = candidates.of(layer);
                    changed |=
                        layer.list_all(parts, volumes, candidates, changes, self.shadow_frame);
                } else if !changes.is_empty() {
                    changed |= layer.list_changes(parts, volumes, changes, self.shadow_frame);
                }
                changed |= layer.rebase(parts, base);
                base += layer.instances();
            }
        }
        self.batch_time += started.elapsed();
        if changed {
            self.casters_uploaded = false;
        }
        // More casters leave the selection less room: gather it again within
        // what is left.
        if self.tables.parts.selecting
            && u64::from(self.scatter_select.entries + self.backdrop_select.entries)
                > self.selection_budget()
        {
            self.select_runs();
            self.shadows.recast_scatter();
        }
        self.reserve_instances();
    }
}

impl ShadowLayer {
    /// Its lists start at `base` in the instance buffer from now on. Returns
    /// whether that moved them.
    fn rebase(&mut self, parts: &Parts, base: u32) -> bool {
        if self.casters_base == base {
            return false;
        }
        for casters in [&mut self.casters, &mut self.dynamic] {
            casters.rebase(parts, self.casters_base, base);
        }
        self.casters_base = base;
        true
    }

    /// Count what has not moved for a while among the static casters again:
    /// for a layer that draws those anew.
    fn settle(&mut self, frame: u64) {
        (self.moving).retain(|_, moved| frame.saturating_sub(*moved) < RESTED_FRAMES);
    }

    /// List the casters of all `candidates`. Returns whether a list differs.
    ///
    /// A caster that moves turns dynamic for the layer: its moves then
    /// redraw only the dynamic casters over the cached static ones. A caster
    /// whose stage reads time is dynamic everywhere, so time moving redraws
    /// it alone. An edited volume stays where it was: the cache takes it
    /// anew, and what falls off it redraws without it.
    fn list_all(
        &mut self,
        parts: &Parts,
        volumes: &Volumes,
        candidates: &[PartId],
        changes: &Changes,
        frame: u64,
    ) -> bool {
        // Only a caster the layer already drew: a part arriving (or every
        // part, at the first upload) is not moving.
        for &id in &changes.moved {
            if !parts.reshaped.contains_key(&id) && self.holds(id) {
                self.moving.insert(id, frame);
            }
        }
        let mut statics = Vec::with_capacity(candidates.len());
        let mut dynamics = Vec::new();
        self.timed_parts.clear();
        let mut moving = HashMap::new();
        for &id in candidates {
            if let Some(moved) = self.moving.get(&id) {
                moving.insert(id, *moved);
                dynamics.push(id);
            } else if timed(parts, id) {
                self.timed_parts.insert(id);
                dynamics.push(id);
            } else {
                statics.push(id);
            }
        }
        // Those within its light's reach alone.
        self.moving = moving;
        let near = (self.near_view()).map(|view| NearView::new(&view, volumes));
        let list =
            |ids: &[PartId], base| Casters::new(parts, ids, &self.view_proj, near.as_ref(), base);
        let casters = list(&statics, self.casters_base);
        let dynamic = list(&dynamics, self.casters_base + casters.instances());
        self.stale = Stale::Whole;
        self.recast = Stale::Whole;
        let changed = casters != self.casters || dynamic != self.dynamic;
        self.casters = casters;
        self.set_dynamic(parts, dynamic);
        changed
    }

    /// List again what the `changes` alone changed. Returns whether a list
    /// differs.
    ///
    /// A caster that moved turns dynamic, as in `list_all`. One that came or
    /// went leaves the static casters to be drawn anew.
    fn list_changes(
        &mut self,
        parts: &Parts,
        volumes: &Volumes,
        changes: &Changes,
        frame: u64,
    ) -> bool {
        let (reach, of) = (self.reach(), self.casters_of());
        let near = (self.near_view()).map(|view| NearView::new(&view, volumes));
        let views = batch::CasterViews::new(&self.view_proj, near.as_ref());
        let mut touched = false;
        // The static casters that go or stay but changed, and those that come.
        let mut leaves = HashSet::new();
        let mut recast = false;
        let mut joins = Vec::new();
        for id in changes.iter() {
            let inside = batch::casts(parts, id, of)
                && reach.is_none_or(|reach| batch::touches(parts, id, reach));
            let still = self.casters.holds(id);
            let held = still || self.dynamic.holds(id);
            // The wind, or its own stage, moves it past its bounds.
            let sways = timed(parts, id) || self.timed_parts.contains(&id);
            if !inside {
                // Its id may be another part's next.
                self.moving.remove(&id);
                self.timed_parts.remove(&id);
            }
            if !held && !(inside && views.see(parts, id)) {
                continue;
            }
            touched = true;
            // Where it shaded and does now, or what an edit in place changed.
            let mut under = Stale::No;
            if sways {
                under = Stale::Whole;
            } else if let Some(cut) = parts.cut(id).filter(|_| still && inside) {
                under.add(self.under(&cut));
            } else {
                if held {
                    under.add(self.under(&parts.state[id as usize].listed_bounds));
                }
                if inside {
                    under.add(self.under(parts.cull_bounds(id)));
                }
            }
            self.stale.add(under);
            if still {
                self.recast.add(under);
            }
            if !inside {
                leaves.extend(still.then_some(id));
            } else if timed(parts, id) {
                self.moving.remove(&id);
                self.timed_parts.insert(id);
                leaves.extend(still.then_some(id));
            } else if self.moving.contains_key(&id)
                || (changes.moved.contains(&id)
                    && !parts.reshaped.contains_key(&id)
                    && (held || !changes.relisted.contains(&id)))
            {
                self.moving.insert(id, frame);
                self.timed_parts.remove(&id);
                leaves.extend(still.then_some(id));
            } else {
                self.timed_parts.remove(&id);
                recast = true;
                self.recast.add(under);
                joins.extend((!still).then_some(id));
            }
        }
        if !touched {
            return false;
        }
        let list =
            |ids: &[PartId], base| Casters::new(parts, ids, &self.view_proj, near.as_ref(), base);
        let mut changed = false;
        if recast || !leaves.is_empty() {
            let mut ids: Vec<PartId> = (self.casters.parts().chain(joins))
                .filter(|id| !leaves.contains(id))
                .collect();
            ids.sort_unstable();
            ids.dedup();
            let casters = list(&ids, self.casters_base);
            changed = casters != self.casters;
            self.casters = casters;
        }
        let dynamics: Vec<PartId> =
            (self.timed_parts.iter().chain(self.moving.keys()).copied()).collect();
        let dynamic = list(&dynamics, self.casters_base + self.casters.instances());
        changed |= dynamic != self.dynamic;
        self.set_dynamic(parts, dynamic);
        changed
    }

    fn holds(&self, id: PartId) -> bool {
        self.casters.holds(id) || self.dynamic.holds(id)
    }

    fn set_dynamic(&mut self, parts: &Parts, dynamic: Casters) {
        self.timed = dynamic.batches().any(|draw| timed(parts, draw.part));
        self.dynamic = dynamic;
    }
}
