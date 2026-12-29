//! Which casters each shadow layer draws (`shadows.rs`). A layer whose view
//! changed is listed from every candidate. For the others the parts that
//! changed are weighed alone: a layer that neither drew one nor holds one now
//! keeps its lists and its map.

use std::sync::{Arc, Mutex, PoisonError};

use glam::Vec3;
use render_model::RenderLayer;

use super::{Renderer, VIEW_REGIONS};
use crate::batch::{self, Casters, NearView};
use crate::ids::{IdMap, PartSet};
use crate::shadow_area::Stale;
use crate::shadows::ShadowLayer;
use crate::tables::{PartId, Parts};
use crate::volumes::Volumes;

/// How many frames a caster lies still before a layer whose view changes
/// anyway counts it among its static casters again, and before a small layer
/// takes it in.
const RESTED_FRAMES: u64 = 30;

/// The frame, and how many a caster has lain still once it rests.
#[derive(Clone, Copy)]
pub(crate) struct Rest {
    frame: u64,
    after: u64,
}

impl Rest {
    /// Whether what last moved in frame `moved` rests.
    fn holds(self, moved: u64) -> bool {
        self.frame - moved >= self.after
    }
}

/// The parts whose casting may have changed since the layers were listed.
#[derive(Default)]
pub(crate) struct Changes {
    /// The casters that stand elsewhere (`Parts::moved`), but for those just
    /// made: one often has the id of what it replaces, as an edited mesh does.
    pub moved: PartSet,
    /// Those that came, went or are listed otherwise (`Parts::relisted`).
    pub relisted: PartSet,
}

impl Changes {
    pub fn new(parts: &Parts, mut moved: PartSet, created: &[PartId], relisted: PartSet) -> Self {
        let casts = |id: &PartId| {
            [RenderLayer::Scene, RenderLayer::Backdrop]
                .into_iter()
                .any(|layer| {
                    batch::casts(parts, *id, layer) || batch::tinted_casts(parts, *id, layer)
                })
        };
        moved.retain(casts);
        for id in created {
            moved.remove(id);
        }
        Self { moved, relisted }
    }

    pub fn is_empty(&self) -> bool {
        self.moved.is_empty() && self.relisted.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = PartId> + '_ {
        self.moved.union(&self.relisted)
    }
}

/// Parts that several layers look through.
type Ids = Arc<Vec<PartId>>;

/// The caster candidates of a render layer: gathered by the first shadow
/// layer that asks, and once for the layers of a light that share a reach, as
/// a point light's six faces do. So the changes about a light.
struct Pool<'a> {
    parts: &'a Parts,
    world: Option<Ids>,
    backdrop: Option<Ids>,
    world_tinted: Option<Ids>,
    backdrop_tinted: Option<Ids>,
    reached: Option<((Vec3, f32), Ids)>,
    changed: Ids,
    changed_about: Option<((Vec3, f32), Ids)>,
}

impl<'a> Pool<'a> {
    fn new(parts: &'a Parts, changes: &Changes) -> Self {
        Self {
            parts,
            world: None,
            backdrop: None,
            world_tinted: None,
            backdrop_tinted: None,
            reached: None,
            changed: Arc::new(changes.iter().collect()),
            changed_about: None,
        }
    }

    /// The parts changed that `layer` may hold or draw now: those that stand
    /// within its light's reach, or did when the layers were last listed.
    fn changed(&mut self, layer: &ShadowLayer) -> Ids {
        let Some(reach) = layer.reach() else {
            return self.changed.clone();
        };
        if let Some((_, about)) = self.changed_about.as_ref().filter(|(at, _)| *at == reach) {
            return about.clone();
        }
        let state = &self.parts.state;
        let about = (self.changed.iter().copied()).filter(|&id| {
            batch::meets(&state[id as usize].listed_bounds, reach)
                || batch::touches(self.parts, id, reach)
        });
        let about = Ids::new(about.collect());
        self.changed_about = Some((reach, about.clone()));
        about
    }

    /// Those of `layer`'s render layer.
    fn all(&mut self, layer: &ShadowLayer) -> Ids {
        let of = layer.casters_of();
        let pool = match of {
            RenderLayer::Backdrop => &mut self.backdrop,
            _ => &mut self.world,
        };
        let all = || Ids::new(batch::caster_candidates(self.parts, of));
        pool.get_or_insert_with(all).clone()
    }

    /// Tinted-shadow candidates of `layer`'s render layer (cascades only).
    fn all_tinted(&mut self, layer: &ShadowLayer) -> Option<Ids> {
        if !layer.is_cascade() {
            return None;
        }
        let of = layer.casters_of();
        let pool = match of {
            RenderLayer::Backdrop => &mut self.backdrop_tinted,
            _ => &mut self.world_tinted,
        };
        let all = || Ids::new(batch::tinted_caster_candidates(self.parts, of));
        Some(pool.get_or_insert_with(all).clone())
    }

    /// Those that may cast into `layer`: within its light's reach as well.
    fn of(&mut self, layer: &ShadowLayer) -> Ids {
        let Some(reach) = layer.reach() else {
            return self.all(layer);
        };
        if let Some((_, reached)) = self.reached.as_ref().filter(|(at, _)| *at == reach) {
            return reached.clone();
        }
        let all = self.all(layer);
        let reached = Ids::new(batch::within_reach(self.parts, &all, reach));
        self.reached = Some((reach, reached.clone()));
        reached
    }
}

/// What a layer is listed from.
enum From {
    /// All that may cast into it.
    All(Ids),
    /// What changed about it, and what came to rest in it.
    Changed(Ids, Vec<PartId>),
}

/// How many threads help list the layers: a blast breaks walls and throws
/// things about in the light of dozens of lamps at once.
const HELPERS: usize = 3;

/// Whether time moves a caster: its stage reads it.
fn timed(parts: &Parts, id: PartId) -> bool {
    let caster = parts.state[id as usize].class.features.caster();
    caster.product() != 0 || caster.moves_with_time()
}

impl Renderer {
    /// What rests now: in a still, whatever its scene holds.
    pub(crate) fn rest(&self) -> Rest {
        Rest {
            frame: self.shadow_frame,
            after: if self.still { 0 } else { RESTED_FRAMES },
        }
    }

    /// Bring the shadow layers' casters up to date with the `changes` of the
    /// parts and the views the layers have now. A layer whose casters differ,
    /// or hold one that changed, is stale; the others keep their maps.
    pub(crate) fn cull_casters(&mut self, changes: &Changes) {
        if self.shadows.layers.is_empty() {
            return;
        }
        let started = crate::Instant::now();
        let rest = self.rest();
        let (parts, volumes) = (&self.tables.parts, &self.volumes);
        let mut candidates = Pool::new(parts, changes);
        // Each layer is listed by itself.
        let mut work = Vec::new();
        for layer in (self.shadows.layers.iter_mut()).filter(|layer| layer.has_view()) {
            let tinted = candidates.all_tinted(layer);
            let from = if std::mem::take(&mut layer.refit) {
                layer.settle(rest);
                From::All(candidates.of(layer))
            } else {
                let mut rested = layer.take_rested(rest);
                let ids = candidates.changed(layer);
                rested.retain(|id| !ids.contains(id));
                if ids.is_empty() && rested.is_empty() {
                    continue;
                }
                From::Changed(ids, rested)
            };
            work.push(Mutex::new((layer, from, tinted, false)));
        }
        core_threads::each(HELPERS, work.len(), |at| {
            let mut work = work[at].lock().unwrap_or_else(PoisonError::into_inner);
            let (layer, from, tinted, changed) = &mut *work;
            let tinted = tinted.as_deref().map(Vec::as_slice);
            *changed = match from {
                From::All(ids) => layer.list_all(parts, volumes, ids, tinted, changes, rest),
                From::Changed(ids, rested) => {
                    let ids = ids.iter().chain(&*rested).copied();
                    layer.list_changes(parts, volumes, ids, tinted, changes, rest)
                }
            };
        });
        let mut changed = (work.into_iter())
            .map(|work| work.into_inner().unwrap_or_else(PoisonError::into_inner))
            .fold(false, |any, (_, _, _, changed)| any | changed);
        // Casters follow the world and viewmodel lists in the instance
        // buffer: fixed layers' first, then cascades', so a fit moves no
        // fixed layer's list.
        let mut base = VIEW_REGIONS * parts.meta.len() as u32;
        for cascades in [false, true] {
            let layers = (self.shadows.layers.iter_mut())
                .filter(|layer| layer.is_cascade() == cascades && layer.has_view());
            for layer in layers {
                changed |= layer.rebase(base);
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
    fn rebase(&mut self, base: u32) -> bool {
        if self.casters_base == base {
            return false;
        }
        for casters in [&mut self.casters, &mut self.dynamic] {
            casters.rebase(self.casters_base, base);
        }
        self.tinted.rebase(self.casters_base, base);
        self.casters_base = base;
        true
    }

    /// Count what has not moved for a while among the static casters again:
    /// for a layer that draws those anew.
    fn settle(&mut self, rest: Rest) {
        self.moving.retain(|_, moved| !rest.holds(*moved));
    }

    /// Whether a caster a small layer left out has come to rest.
    pub fn has_rested(&self, rest: Rest) -> bool {
        !self.is_fine() && self.moving.values().any(|moved| rest.holds(*moved))
    }

    /// Whether it leaves one out that has yet to.
    pub fn awaits_rest(&self) -> bool {
        !self.is_fine() && !self.moving.is_empty()
    }

    /// Whether a caster that moves is drawn apart from its static ones, or in
    /// a small layer not at all.
    fn parts_movers(&self, rest: Rest) -> bool {
        self.is_fine() || rest.after > 0
    }

    /// Those that have, which it takes in now.
    fn take_rested(&mut self, rest: Rest) -> Vec<PartId> {
        let mut rested = Vec::new();
        if self.has_rested(rest) {
            self.moving.retain(|&id, moved| {
                let rests = rest.holds(*moved);
                rested.extend(rests.then_some(id));
                !rests
            });
        }
        rested
    }

    /// List the casters of all `candidates`. Returns whether a list differs.
    ///
    /// A caster that moves turns dynamic for the layer: its moves then
    /// redraw only the dynamic casters over the cached static ones. A caster
    /// whose stage reads time is dynamic in every fine layer, so time moving
    /// redraws it alone. An edited volume stays where it was: the cache takes
    /// it anew, and what falls off it redraws without it. A small layer holds
    /// no dynamic casters: what moves stays out of it until it rests.
    fn list_all(
        &mut self,
        parts: &Parts,
        volumes: &Volumes,
        candidates: &[PartId],
        tinted_candidates: Option<&[PartId]>,
        changes: &Changes,
        rest: Rest,
    ) -> bool {
        // Only a caster the layer already drew: a part arriving (or every
        // part, at the first upload) is not moving.
        for id in changes.moved.iter() {
            if !parts.reshaped.contains_key(&id)
                && self.parts_movers(rest)
                && (self.holds(id) || self.moving.contains_key(&id))
            {
                self.moving.insert(id, rest.frame);
            }
        }
        let mut statics = Vec::with_capacity(candidates.len());
        let mut dynamics = Vec::new();
        self.timed_parts.clear();
        let mut moving = IdMap::default();
        for &id in candidates {
            if let Some(moved) = self.moving.get(&id) {
                moving.insert(id, *moved);
                dynamics.extend(self.is_fine().then_some(id));
            } else if self.is_fine() && timed(parts, id) {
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
        let tinted = tinted_candidates.map_or_else(batch::DrawList::default, |candidates| {
            batch::tinted_caster_list(
                parts,
                candidates,
                &batch::Frustum::new(&self.view_proj),
                self.casters_base + casters.instances() + dynamic.instances(),
            )
        });
        self.stale = Stale::Whole;
        self.recast = Stale::Whole;
        let changed = casters != self.casters || dynamic != self.dynamic || tinted != self.tinted;
        self.casters = casters;
        self.tinted = tinted;
        self.set_dynamic(parts, dynamic);
        changed
    }

    /// List again what the parts `ids` of the `changes` alone changed.
    /// Returns whether a list differs.
    ///
    /// A caster that moved turns dynamic, as in `list_all`. One that came or
    /// went leaves the static casters to be drawn anew.
    fn list_changes(
        &mut self,
        parts: &Parts,
        volumes: &Volumes,
        ids: impl Iterator<Item = PartId>,
        tinted_candidates: Option<&[PartId]>,
        changes: &Changes,
        rest: Rest,
    ) -> bool {
        let (reach, of) = (self.reach(), self.casters_of());
        let near = (self.near_view()).map(|view| NearView::new(&view, volumes));
        let views = batch::CasterViews::new(&self.view_proj, near.as_ref());
        let old_tinted_base =
            self.casters_base + self.casters.instances() + self.dynamic.instances();
        let mut touched = false;
        let mut tinted_touched = false;
        // The static casters that go and those that come; one that stays but
        // changed does both.
        let (mut gone, mut come) = (Vec::new(), Vec::new());
        for id in ids {
            if tinted_candidates.is_some() {
                let tinted_held = self.tinted.holds(id);
                let tinted_inside = batch::tinted_casts(parts, id, of) && views.see(parts, id);
                if tinted_held || tinted_inside {
                    tinted_touched = true;
                    let mut under = Stale::No;
                    if timed(parts, id) || self.stale == Stale::Whole {
                        under = Stale::Whole;
                    } else if let Some(cut) = parts.cut(id).filter(|_| tinted_held && tinted_inside)
                    {
                        cut.for_each(|at| under.add(self.under(&at)));
                    } else {
                        if tinted_held {
                            under.add(self.under(&parts.state[id as usize].listed_bounds));
                        }
                        if tinted_inside {
                            under.add(self.under(parts.cull_bounds(id)));
                        }
                    }
                    self.stale.add(under);
                }
            }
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
            let moves = self.moving.contains_key(&id)
                || (changes.moved.contains(&id)
                    && self.parts_movers(rest)
                    && !parts.reshaped.contains_key(&id)
                    && (held || !changes.relisted.contains(&id)));
            if moves && inside && !held && !self.is_fine() {
                self.moving.insert(id, rest.frame);
                continue;
            }
            touched = true;
            // Where it shaded and does now, or what an edit in place changed.
            let mut under = Stale::No;
            // Of a layer drawn whole already there is nothing to find.
            let whole =
                self.stale == Stale::Whole && (self.recast == Stale::Whole || moves && !still);
            if sways || whole {
                under = Stale::Whole;
            } else if let Some(cut) = parts.cut(id).filter(|_| still && inside) {
                cut.for_each(|at| under.add(self.under(&at)));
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
                gone.push(id);
            }
            if !inside {
                continue;
            }
            if self.is_fine() && timed(parts, id) {
                self.moving.remove(&id);
                self.timed_parts.insert(id);
            } else if moves {
                self.moving.insert(id, rest.frame);
                self.timed_parts.remove(&id);
            } else {
                self.timed_parts.remove(&id);
                self.recast.add(under);
                come.push(id);
            }
        }
        if !touched && !tinted_touched {
            return false;
        }
        let mut changed = false;
        if touched {
            let list = |ids: &[PartId], base| {
                Casters::new(parts, ids, &self.view_proj, near.as_ref(), base)
            };
            if !gone.is_empty() || !come.is_empty() {
                let casters = (self.casters).edited(parts, &gone, &come, &views, self.casters_base);
                changed = casters != self.casters;
                self.casters = casters;
            }
            let dynamics: Vec<PartId> = if self.is_fine() {
                (self.timed_parts.iter().chain(self.moving.keys().copied())).collect()
            } else {
                Vec::new()
            };
            let dynamic = list(&dynamics, self.casters_base + self.casters.instances());
            changed |= dynamic != self.dynamic;
            self.set_dynamic(parts, dynamic);
        }
        let new_tinted_base =
            self.casters_base + self.casters.instances() + self.dynamic.instances();
        if tinted_touched {
            let tinted = tinted_candidates.map_or_else(batch::DrawList::default, |candidates| {
                batch::tinted_caster_list(
                    parts,
                    candidates,
                    &batch::Frustum::new(&self.view_proj),
                    new_tinted_base,
                )
            });
            changed |= tinted != self.tinted;
            self.tinted = tinted;
            self.timed |= self.is_fine()
                && self
                    .tinted
                    .batches
                    .iter()
                    .any(|draw| timed(parts, draw.part));
        } else if new_tinted_base != old_tinted_base {
            self.tinted.rebase(old_tinted_base, new_tinted_base);
            changed |= !self.tinted.ids.is_empty();
        }
        changed
    }

    fn holds(&self, id: PartId) -> bool {
        self.casters.holds(id) || self.dynamic.holds(id)
    }

    fn set_dynamic(&mut self, parts: &Parts, dynamic: Casters) {
        self.timed = self.is_fine()
            && (dynamic.batches().any(|draw| timed(parts, draw.part))
                || self
                    .tinted
                    .batches
                    .iter()
                    .any(|draw| timed(parts, draw.part)));
        self.dynamic = dynamic;
    }
}
