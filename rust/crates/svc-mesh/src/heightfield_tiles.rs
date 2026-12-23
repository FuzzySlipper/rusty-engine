//! Which tiles a heightfield holds, asks for, makes pages of and draws (#9842).
//!
//! Each ring wants the tiles of its region about the focus and keeps them a
//! region tile beyond, so a focus wavering on a boundary samples nothing
//! twice. A wanted tile without current samples is requested, coarsest ring
//! first and nearest first; every request carries a revision unique to the
//! heightfield, renewed when the tile is invalidated or comes back after
//! leaving, so samples worked out before either are ignored. A tile has a
//! page to draw once it has samples and, below the coarsest ring, its coarser
//! tile has them too (its morph targets lie on that surface); new samples
//! renew the page of the tile and of the finer tiles within it. After an
//! invalidation a page is renewed once, when the tile's own new samples and
//! its coarser tile's have both landed, rather than again as each arrives; the
//! tile keeps drawing its old page until then. A coarser tile stays
//! drawn until every finer tile within it has a page, then gives way to
//! them all at once where they show (`heightfield_levels`); a finer tile
//! draws only where every coarser tile above it has given way, so nothing
//! overlaps and nothing goes missing.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Instant;

use svc_heightfield::Level;

use crate::heightfield::{
    page_tile, HeightfieldLayout, TileHit, TileKey, TilePage, TileRect, TileSamples, TileSurface,
};
use crate::heightfield_levels::{Held, Levels};

#[derive(Debug, Clone, Default)]
struct Tile {
    revision: u32,
    /// The samples last committed, and the revision they answered.
    surface: Option<(u32, Arc<TileSurface>)>,
    page: Option<Arc<TilePage>>,
    /// Its samples or its coarser tile's changed since its page was made.
    renew: bool,
}

/// What changed for the renderer since the last [`HeightfieldTiles::take_changes`].
/// A tile shown and hidden again within the span is in both lists: draw each
/// as [`HeightfieldTiles::is_drawn`] says.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HeightfieldChanges {
    /// Tiles whose page is new (or gone, where the samples draw nothing).
    pub paged: Vec<TileKey>,
    /// Tiles now drawn, and tiles no longer drawn but still held.
    pub shown: Vec<TileKey>,
    pub hidden: Vec<TileKey>,
    /// Tiles let go, pages and all.
    pub evicted: Vec<TileKey>,
    /// Drawn tiles whose morph's floors changed, with the floors
    /// ([`Level::floors`]).
    pub levelled: Vec<(TileKey, [u32; 4])>,
}

/// A page to make: a tile's samples, and its coarser tile's.
type PageJob = (TileKey, Arc<TileSurface>, Option<Arc<TileSurface>>);

/// A tile to sample.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HeightfieldRequest {
    pub key: TileKey,
    pub revision: u32,
}

/// A heightfield's tiles.
#[derive(Debug, Clone)]
pub struct HeightfieldTiles {
    layout: HeightfieldLayout,
    focus: Option<[f64; 2]>,
    /// How high over the ground's zero the eye at the focus stands, for a
    /// focus that has one.
    eye: Option<f64>,
    tiles: BTreeMap<TileKey, Tile>,
    drawn: BTreeSet<TileKey>,
    /// What is drawn, with its page, for picking.
    pages: Vec<(TileKey, Arc<TilePage>)>,
    levels: Levels,
    /// The floors the renderer was last told of, of the tiles that have any.
    floors: BTreeMap<TileKey, [u32; 4]>,
    next_revision: u32,
    changes: HeightfieldChanges,
    /// The pages held or the regions changed since the last redraw.
    stale: bool,
    /// The focus or the eye moved since.
    moved: bool,
    /// The last call's page making: its summed time and tile count.
    pub mesh_microseconds: u64,
    pub meshed_tiles: u32,
}

impl HeightfieldTiles {
    pub fn new(layout: HeightfieldLayout) -> Self {
        Self {
            layout,
            focus: None,
            eye: None,
            tiles: BTreeMap::new(),
            drawn: BTreeSet::new(),
            pages: Vec::new(),
            levels: Levels::default(),
            floors: BTreeMap::new(),
            next_revision: 1,
            changes: HeightfieldChanges::default(),
            stale: false,
            moved: false,
            mesh_microseconds: 0,
            meshed_tiles: 0,
        }
    }

    pub fn layout(&self) -> &HeightfieldLayout {
        &self.layout
    }

    pub fn focus(&self) -> Option<[f64; 2]> {
        self.focus
    }

    fn revision(&mut self) -> u32 {
        let revision = self.next_revision;
        self.next_revision = self.next_revision.wrapping_add(1).max(1);
        revision
    }

    fn regions(&self, focus: [f64; 2]) -> Vec<TileRect> {
        (0..self.layout.rings.len())
            .map(|ring| self.layout.region(ring, focus))
            .collect()
    }

    fn wanted(&self, key: TileKey) -> bool {
        self.focus.is_some_and(|focus| {
            self.layout
                .region(usize::from(key.ring), focus)
                .contains(key.x, key.z)
        })
    }

    /// The height of an eye that looks from the focus, or none: the ground
    /// far below it draws as coarse as ground as far to its side.
    pub fn set_eye(&mut self, eye: Option<f64>) {
        self.moved |= eye != self.eye;
        self.eye = eye;
    }

    /// Centre the rings on `focus` (None: want nothing, keep what is held).
    pub fn set_focus(&mut self, focus: Option<[f64; 2]>) {
        if focus == self.focus {
            return;
        }
        self.moved = true;
        let before = self.focus.map(|focus| self.regions(focus));
        self.focus = focus;
        let Some(focus) = focus else {
            return;
        };
        let regions = self.regions(focus);
        // What is held and wanted reads the focus only through the regions.
        if before.as_ref() == Some(&regions) {
            return;
        }
        self.stale = true;
        for (ring, region) in regions.iter().enumerate() {
            for (x, z) in region.tiles() {
                let key = TileKey {
                    ring: ring as u8,
                    x,
                    z,
                };
                if !self.tiles.contains_key(&key) {
                    let revision = self.revision();
                    self.tiles.insert(
                        key,
                        Tile {
                            revision,
                            ..Tile::default()
                        },
                    );
                }
            }
        }
        let gone: Vec<TileKey> = self
            .tiles
            .keys()
            .filter(|key| {
                let ring = usize::from(key.ring);
                let kept = regions[ring].grown(self.layout.rings[ring].per_parent);
                !kept.contains(key.x, key.z)
            })
            .copied()
            .collect();
        for key in gone {
            if self
                .tiles
                .remove(&key)
                .is_some_and(|tile| tile.page.is_some())
            {
                self.changes.evicted.push(key);
            }
            self.drawn.remove(&key);
            self.floors.remove(&key);
        }
    }

    /// Wanted tiles without current samples, coarsest ring first and
    /// nearest the focus first; `max` of them (0: all).
    pub fn requests(&self, max: usize) -> Vec<HeightfieldRequest> {
        let Some(focus) = self.focus else {
            return Vec::new();
        };
        let mut waiting: Vec<(std::cmp::Reverse<u8>, f64, HeightfieldRequest)> = self
            .waiting()
            .map(|(key, tile)| {
                let size = self.layout.rings[usize::from(key.ring)].tile_size;
                let origin = self.layout.origin(*key);
                let reach = (origin[0] + size / 2.0 - focus[0])
                    .abs()
                    .max((origin[1] + size / 2.0 - focus[1]).abs());
                (
                    std::cmp::Reverse(key.ring),
                    reach,
                    HeightfieldRequest {
                        key: *key,
                        revision: tile.revision,
                    },
                )
            })
            .collect();
        waiting.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then(a.1.total_cmp(&b.1))
                .then(a.2.key.cmp(&b.2.key))
        });
        let limit = if max == 0 { waiting.len() } else { max };
        waiting
            .into_iter()
            .take(limit)
            .map(|(_, _, request)| request)
            .collect()
    }

    /// Take a tile's samples. False, and nothing changes, when the revision
    /// is not the tile's (invalidated since, or no longer held).
    pub fn commit(&mut self, key: TileKey, revision: u32, samples: TileSamples<'_>) -> bool {
        let ring = usize::from(key.ring);
        let Some(tile) = self.tiles.get_mut(&key) else {
            return false;
        };
        if tile.revision != revision {
            return false;
        }
        tile.surface = Some((
            revision,
            Arc::new(TileSurface::new(&self.layout, ring, samples)),
        ));
        tile.renew = true;
        self.stale = true;
        let children: Vec<TileKey> = self.layout.children(key).collect();
        for child in children {
            if let Some(child) = self.tiles.get_mut(&child) {
                child.renew = child.surface.is_some();
            }
        }
        true
    }

    /// Sample again every held tile overlapping the rectangle (heightfield
    /// units); each keeps drawing until its new samples land.
    pub fn invalidate(&mut self, min: [f64; 2], max: [f64; 2]) {
        let keys: Vec<TileKey> = self
            .tiles
            .keys()
            .filter(|key| {
                let size = self.layout.rings[usize::from(key.ring)].tile_size;
                let origin = self.layout.origin(**key);
                origin[0] <= max[0]
                    && origin[0] + size >= min[0]
                    && origin[1] <= max[1]
                    && origin[1] + size >= min[1]
            })
            .copied()
            .collect();
        for key in keys {
            let revision = self.revision();
            if let Some(tile) = self.tiles.get_mut(&key) {
                tile.revision = revision;
            }
        }
    }

    /// Make the page of every tile that waits for one and can have it (its
    /// coarser tile has samples), then redraw. A tile whose own or coarser
    /// tile's new samples are still to come waits for them, so its page is
    /// made once (#10700).
    pub fn page(&mut self) {
        let jobs: Vec<PageJob> = self
            .tiles
            .iter()
            .filter(|(key, tile)| {
                tile.renew
                    && !self.resampling(**key)
                    && self
                        .layout
                        .parent(**key)
                        .is_none_or(|parent| !self.resampling(parent))
            })
            .filter_map(|(key, tile)| {
                let surface = tile.surface.as_ref()?.1.clone();
                let parent = match self.layout.parent(*key) {
                    Some(parent) => Some(self.tiles.get(&parent)?.surface.as_ref()?.1.clone()),
                    None => None,
                };
                Some((*key, surface, parent))
            })
            .collect();
        let layout = &self.layout;
        let results = in_parallel(&jobs, |(key, surface, parent)| {
            let started = Instant::now();
            let page = page_tile(layout, *key, surface, parent.as_deref());
            (
                *key,
                page.map(Arc::new),
                started.elapsed().as_nanos() as u64,
            )
        });
        self.meshed_tiles = results.len() as u32;
        self.stale |= !results.is_empty();
        self.mesh_microseconds = results.iter().map(|result| result.2).sum::<u64>() / 1000;
        for (key, page, _) in results {
            if let Some(tile) = self.tiles.get_mut(&key) {
                tile.renew = false;
                if page.is_none() {
                    // Its node goes, and a new one starts unmorphed.
                    self.floors.remove(&key);
                }
                tile.page = page;
                self.changes.paged.push(key);
            }
        }
        self.redraw();
    }

    /// Draw each tile of its ring's region that has a page, unless a coarser
    /// tile above it still draws or it gives way to the finer tiles within it
    /// ([`Levels`]). Nothing to do when nothing it reads has changed.
    fn redraw(&mut self) {
        if !(self.stale || self.moved) {
            return;
        }
        let Some(focus) = self.focus else {
            return;
        };
        if self.stale {
            let tiles = &self.tiles;
            self.levels.rebuild(
                &self.layout,
                &(0..self.layout.rings.len())
                    .map(|ring| self.layout.region(ring, focus))
                    .collect::<Vec<_>>(),
                |key| match tiles.get(&key) {
                    Some(Tile {
                        page: Some(page), ..
                    }) => Held::Page {
                        error: page.error,
                        range: page.range(),
                    },
                    Some(Tile {
                        surface: Some(_),
                        renew: false,
                        ..
                    }) => Held::Hole,
                    _ => Held::Waiting,
                },
            );
        }
        let changed = self.levels.evaluate(&self.layout, focus, self.eye);
        let redraw = self.stale || changed.handed;
        (self.stale, self.moved) = (false, false);
        if redraw {
            self.draw_handed(focus);
        }
        if redraw || changed.floors {
            for key in &self.drawn {
                let floors = self.levels.floors(&self.layout, *key);
                let told = self.floors.get(key).copied().unwrap_or_default();
                if floors != told {
                    self.changes.levelled.push((*key, floors));
                    self.floors.insert(*key, floors);
                }
            }
        }
    }

    /// Take up the tiles the levels leave drawn.
    fn draw_handed(&mut self, focus: [f64; 2]) {
        let regions = self.regions(focus);
        self.pages = self
            .tiles
            .iter()
            .filter_map(|(key, tile)| {
                let page = tile.page.as_ref()?;
                (regions[usize::from(key.ring)].contains(key.x, key.z)
                    && !self.levels.hands_down(*key)
                    && self
                        .layout
                        .parent(*key)
                        .is_none_or(|parent| self.levels.hands_down(parent)))
                .then(|| (*key, page.clone()))
            })
            .collect();
        let drawn: BTreeSet<TileKey> = self.pages.iter().map(|(key, _)| *key).collect();
        self.changes
            .shown
            .extend(drawn.difference(&self.drawn).copied());
        self.changes.hidden.extend(
            self.drawn
                .difference(&drawn)
                .filter(|key| self.tiles.contains_key(key))
                .copied(),
        );
        self.drawn = drawn;
    }

    /// What changed for the renderer since the last call. A tile with a
    /// new page and shown in the same span is listed in both.
    pub fn take_changes(&mut self) -> HeightfieldChanges {
        self.redraw();
        std::mem::take(&mut self.changes)
    }

    pub fn page_of(&self, key: TileKey) -> Option<&Arc<TilePage>> {
        self.tiles.get(&key)?.page.as_ref()
    }

    /// How far tile `key` has morphed, as the renderer morphs it.
    pub fn level(&self, key: TileKey) -> Level {
        let ring = &self.layout.rings[usize::from(key.ring)];
        let at = self.layout.origin(key);
        Level {
            range: ring.morph,
            focus: self.focus.map(|focus| [focus[0] - at[0], focus[1] - at[1]]),
            floors: self.floors.get(&key).copied().unwrap_or_default(),
            extent: ring.tile_size,
        }
    }

    pub fn is_drawn(&self, key: TileKey) -> bool {
        self.drawn.contains(&key)
    }

    pub fn drawn(&self) -> impl Iterator<Item = TileKey> + '_ {
        self.drawn.iter().copied()
    }

    /// Drawn tiles that draw water.
    pub fn drawn_water(&self) -> usize {
        self.pages
            .iter()
            .filter(|(_, page)| page.water.is_some())
            .count()
    }

    /// Tiles holding samples.
    pub fn resident(&self) -> usize {
        self.tiles
            .values()
            .filter(|tile| tile.surface.is_some())
            .count()
    }

    /// Wanted tiles without current samples.
    pub fn pending(&self) -> usize {
        self.waiting().count()
    }

    /// A wanted tile that holds samples, but not the ones its revision asks
    /// for: an invalidation renewed it and its new samples are still to come.
    /// A tile no ring wants is never asked for again, so nothing waits on it.
    fn resampling(&self, key: TileKey) -> bool {
        self.wanted(key)
            && self.tiles.get(&key).is_some_and(|tile| {
                tile.surface
                    .as_ref()
                    .is_some_and(|(revision, _)| *revision != tile.revision)
            })
    }

    fn waiting(&self) -> impl Iterator<Item = (&TileKey, &Tile)> + '_ {
        self.tiles.iter().filter(|(key, tile)| {
            self.wanted(**key)
                && tile.surface.as_ref().map(|(revision, _)| *revision) != Some(tile.revision)
        })
    }

    /// Every wanted tile has current samples and nothing waits for a page.
    pub fn settled(&self) -> bool {
        self.focus.is_some()
            && self.waiting().next().is_none()
            && !self
                .tiles
                .iter()
                .any(|(key, tile)| tile.renew && self.wanted(*key))
    }

    /// The samples held, in bytes, what pages hold beside them, and the
    /// vertices and indices the pages draw, their skirts and water included.
    pub fn footprint(&self) -> HeightfieldFootprint {
        let mut footprint = HeightfieldFootprint::default();
        let cells = u64::from(self.layout.tile_cells);
        let side = cells + 1;
        for tile in self.tiles.values() {
            if let Some((_, surface)) = &tile.surface {
                footprint.sample_bytes += surface.bytes() as u64;
            }
            if let Some(page) = &tile.page {
                footprint.vertices += side * side + 8 * cells;
                footprint.indices += 6 * (cells * cells + 4 * cells);
                if page.water.is_some() {
                    footprint.vertices += side * side;
                    footprint.indices += 6 * cells * cells;
                }
                footprint.mesh_bytes += page.coarser.as_ref().map_or(0, |coarser| {
                    let water = coarser
                        .water_heights
                        .as_ref()
                        .map_or(0, |water| water.len());
                    ((coarser.heights.len() + water) * 4) as u64
                });
            }
        }
        footprint
    }

    /// Where a ray (heightfield units) first meets the drawn surface, its
    /// vertices morphed as the renderer morphs them. It reads the drawn
    /// tiles' samples: no mesh of them need exist.
    pub fn pick(&self, origin: [f64; 3], direction: [f64; 3]) -> Option<(TileKey, TileHit)> {
        let mut candidates: Vec<(f64, TileKey, &Arc<TilePage>)> = self
            .pages
            .iter()
            .filter_map(|(key, page)| {
                let at = self.layout.origin(*key);
                let place = |bound: [f32; 3]| {
                    [
                        at[0] + f64::from(bound[0]),
                        f64::from(bound[1]),
                        at[1] + f64::from(bound[2]),
                    ]
                };
                ray_box(origin, direction, place(page.min), place(page.max))
                    .map(|enter| (enter, *key, page))
            })
            .collect();
        candidates.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut best: Option<(TileKey, TileHit)> = None;
        for (enter, key, page) in candidates {
            if best.is_some_and(|(_, hit)| hit.distance < enter) {
                break;
            }
            let at = self.layout.origin(key);
            let level = self.level(key);
            let local = [origin[0] - at[0], origin[1], origin[2] - at[1]];
            if let Some(mut hit) = page.view().pick(local, direction, |x, z| level.share(x, z)) {
                hit.point[0] += at[0];
                hit.point[2] += at[1];
                if best.is_none_or(|(_, current)| hit.distance < current.distance) {
                    best = Some((key, hit));
                }
            }
        }
        best
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HeightfieldFootprint {
    pub sample_bytes: u64,
    pub mesh_bytes: u64,
    pub vertices: u64,
    pub indices: u64,
}

/// Where a ray enters a box (0 if it starts inside), or None if it misses.
fn ray_box(origin: [f64; 3], direction: [f64; 3], min: [f64; 3], max: [f64; 3]) -> Option<f64> {
    let (mut enter, mut leave) = (0.0_f64, f64::INFINITY);
    for axis in 0..3 {
        if direction[axis].abs() < 1e-12 {
            if origin[axis] < min[axis] || origin[axis] > max[axis] {
                return None;
            }
        } else {
            let a = (min[axis] - origin[axis]) / direction[axis];
            let b = (max[axis] - origin[axis]) / direction[axis];
            enter = enter.max(a.min(b));
            leave = leave.min(a.max(b));
        }
    }
    (enter <= leave).then_some(enter)
}

/// How long a call works through its items alone before other threads help
/// with the rest. Handing items to threads costs the caller a few
/// milliseconds whatever the work (4-6 ms per call on den-agents, #10700),
/// while most calls mesh or place a few cheap items well under that, so they
/// stay on the calling thread.
#[cfg(not(target_family = "wasm"))]
const HELP_AFTER: std::time::Duration = std::time::Duration::from_millis(2);

/// `work` over `items`, in order: on the calling thread until it has worked
/// [`HELP_AFTER`], then the rest on the shared worker pool, a few items each.
/// The pool's threads outlive the call: starting a thread costs milliseconds
/// on Windows, where a call that started its own spent most of its time doing
/// that (#10701).
#[cfg(not(target_family = "wasm"))]
pub fn in_parallel<T: Sync, R: Send>(items: &[T], work: impl Fn(&T) -> R + Sync) -> Vec<R> {
    use rayon::prelude::*;
    const PER_THREAD: usize = 2;
    let started = Instant::now();
    let mut results = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        results.push(work(item));
        if started.elapsed() >= HELP_AFTER {
            let work = &work;
            results.par_extend(
                items[index + 1..]
                    .par_iter()
                    .with_min_len(PER_THREAD)
                    .map(work),
            );
            break;
        }
    }
    results
}

/// `work` over `items`, in order, on the calling thread: a browser module has
/// one thread and no pool to hand the rest to.
#[cfg(target_family = "wasm")]
pub fn in_parallel<T: Sync, R: Send>(items: &[T], work: impl Fn(&T) -> R + Sync) -> Vec<R> {
    items.iter().map(work).collect()
}

#[cfg(test)]
#[path = "heightfield_tiles_tests.rs"]
mod tests;
