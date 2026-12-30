//! Water in voxel places: [`flow_water`] on the places' worker, in admitted
//! time. What the product puts in comes with the place's other changes, and
//! what calls read and draw goes out with its snapshot. The calls are in
//! [`super::water_calls`].

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::{Duration, Instant},
};

use flow_water::{
    Account, Body, Given, Mesh, Outside, Piece, Readings, Saved, Sheet, Source, Tank, Walls, Water,
};
use render_model::{MeshBoundsDescriptor, StaticMeshAsset};
use render_projection::water_asset;
use voxel_pockets::{Change, Pockets};

use super::{
    stands::{Break, Stands, Whose},
    worker::{Flows, Reading, Weather},
};
use crate::admitted_work::{Absorb, FRAME};

/// Water put in at once, or taken out, in the order of the calls.
#[derive(Debug, Clone)]
pub(super) enum Put {
    Fill(Vec<Tank>),
    Pour {
        min: [usize; 3],
        max: [usize; 3],
        volume: f64,
    },
    Saved(Vec<Saved>),
    /// N·s on a cubic metre, by the voxels of air they are at.
    Shove(Vec<([usize; 3], [f32; 3])>),
}

/// What a product changed since the worker last looked.
#[derive(Debug, Default)]
pub(super) struct WaterChanges {
    pub(super) sources: BTreeMap<u64, Option<Source>>,
    pub(super) outsides: BTreeMap<u64, Option<Outside>>,
    pub(super) puts: Vec<Put>,
    /// What a wall one voxel thick of a material stands, Pa; none for one that
    /// stands whatever comes.
    pub(super) stands: BTreeMap<u16, Option<f32>>,
    /// Whether to make a mesh of it, and the slots seen through.
    pub(super) drawn: Option<Option<BTreeSet<u16>>>,
}

impl Absorb for WaterChanges {
    fn absorb(&mut self, later: Self) {
        self.sources.extend(later.sources);
        self.outsides.extend(later.outsides);
        self.puts.extend(later.puts);
        self.stands.extend(later.stands);
        self.drawn = later.drawn.or(self.drawn.take());
    }

    fn is_empty(&self) -> bool {
        self.sources.is_empty()
            && self.outsides.is_empty()
            && self.puts.is_empty()
            && self.stands.is_empty()
            && self.drawn.is_none()
    }
}

/// A place's water as it last was.
#[derive(Debug, Default)]
pub(super) struct WaterSnapshot {
    /// Another for each snapshot of the place.
    pub(super) sequence: u64,
    pub(super) readings: Readings,
    /// Its surface, in the place's metres; without a name for itself, and its
    /// materials named by the parts they are for. None while it is not drawn
    /// or nothing is there to draw.
    pub(super) mesh: Option<StaticMeshAsset>,
    pub(super) triangles: u32,
    /// Where it stands, for an eye in it; none while it is not drawn or none
    /// stands. Water up to the ceiling all round has no surface to draw, and
    /// an eye in it all the same.
    pub(super) body: Option<Arc<Body>>,
    pub(super) account: Account,
    pub(super) volume: f64,
    /// What went out to each outside since the place was made, less what came
    /// in, m³.
    pub(super) crossed: BTreeMap<u64, f64>,
    /// What gave way under it since the snapshot before, and ever.
    pub(super) breaks: Vec<Break>,
    pub(super) broken: u64,
    pub(super) rests: bool,
    pub(super) moving: u32,
    pub(super) time: f64,
    pub(super) step: Duration,
    pub(super) surface: Duration,
    /// Worker seconds for a simulated one.
    pub(super) load: f64,
}

/// The same as its worker holds them.
pub(super) struct WaterHeld {
    water: Water,
    sheet: Sheet,
    drawn: bool,
    /// The slots that are seen through, and which kinds of voxel those are.
    clear: BTreeSet<u16>,
    kinds: [bool; 256],
    /// What gives way under it, what each material stands, and the solids that
    /// are a piece each.
    walls: Walls,
    stands: BTreeMap<u16, f32>,
    pieces: Arc<Stands>,
    /// Voxels of the session's that gave way and are still there.
    gone: BTreeSet<[i64; 3]>,
    breaks: Vec<Break>,
    broken: u64,
    sequence: u64,
    time: f64,
    step: Duration,
    /// The worker's time and the simulated since the last load.
    spent: Duration,
    ran: f64,
    load: f64,
}

impl Flows for WaterHeld {
    type Changes = WaterChanges;
    type Snapshot = WaterSnapshot;
    const LEAST: f64 = FRAME;

    fn new(pockets: &Pockets, edge: f64) -> Self {
        let water = Water::new(pockets, edge);
        let kinds = [false; 256];
        Self {
            sheet: Sheet::new(pockets, &water, kinds),
            water,
            drawn: false,
            clear: BTreeSet::new(),
            kinds,
            walls: Walls::new(edge),
            stands: BTreeMap::new(),
            pieces: Arc::default(),
            gone: BTreeSet::new(),
            breaks: Vec::new(),
            broken: 0,
            sequence: 0,
            time: 0.0,
            step: Duration::ZERO,
            spent: Duration::ZERO,
            ran: 0.0,
            load: 0.0,
        }
    }

    fn comes_with(weather: Weather) -> bool {
        weather.rain > 0.0
    }

    fn set_weather(&mut self, pockets: &Pockets, weather: Weather) {
        self.water.set_rain(pockets, weather.rain);
    }

    fn edit(&mut self, was: &Pockets, is: &Pockets, change: &Change) {
        let started = Instant::now();
        self.water.edit(was, is, change);
        self.sheet.edit(is, &self.water, change);
        self.walls.edit(is, change);
        self.spent += started.elapsed();
    }

    fn change(&mut self, reading: &Reading, changes: WaterChanges) {
        let (pockets, materials) = (&reading.pockets, &reading.materials);
        if let Some(clear) = changes.drawn {
            self.drawn = clear.is_some();
            self.clear = clear.unwrap_or_default();
        }
        let mut kinds = [false; 256];
        for (kind, slot) in kinds.iter_mut().skip(1).zip(materials.iter()) {
            *kind = self.clear.contains(slot);
        }
        if kinds != self.kinds {
            self.kinds = kinds;
            self.sheet.set_clear(pockets, &self.water, kinds);
        }
        for (id, source) in changes.sources {
            self.water.set_source(pockets, id, source);
        }
        for (id, outside) in changes.outsides {
            self.water.set_outside(id, outside);
        }
        for put in changes.puts {
            match put {
                Put::Fill(tanks) => self.water.fill(pockets, &tanks),
                Put::Pour { min, max, volume } => self.water.pour(pockets, min, max, volume),
                Put::Saved(saved) => self.water.restore(pockets, &saved),
                Put::Shove(pushes) => self.water.shove(pockets, &pushes),
            }
        }
        self.stand(reading, changes.stands);
    }

    fn run(&mut self, reading: &Reading, seconds: f64) -> bool {
        self.time += seconds;
        if self.rests() {
            return false;
        }
        self.ran += seconds;
        let started = Instant::now();
        let (moved, given) = (self.water.awake().0 > 0, self.water.account().given);
        let steps = self.water.run(seconds);
        if steps > 0 {
            self.step = started.elapsed() / steps;
        }
        let gave = self.walls.run(&reading.pockets, &self.water, seconds);
        let told = !gave.is_empty();
        self.tell(reading, gave);
        self.spent += started.elapsed();
        // It rains now and then in portions, and what fell rests between.
        told || steps > 0 && (moved || given != self.water.account().given) || self.rests()
    }

    fn snapshot(&mut self, pockets: &Pockets) -> WaterSnapshot {
        let started = Instant::now();
        let (mesh, readings) = self.sheet.read(pockets, &self.water);
        let triangles = (mesh.indices.len() / 3) as u32;
        let mesh = (self.drawn && triangles > 0).then(|| asset(mesh));
        let body = (self.drawn).then(|| self.sheet.body(pockets, &self.water));
        let body = body.filter(|body| !body.is_empty()).map(Arc::new);
        let surface = started.elapsed();
        self.spent += surface;
        if self.ran > 0.0 {
            self.load = self.spent.as_secs_f64() / self.ran;
            (self.spent, self.ran) = (Duration::ZERO, 0.0);
        }
        self.sequence += 1;
        WaterSnapshot {
            sequence: self.sequence,
            readings,
            triangles: mesh.as_ref().map_or(0, |_| triangles),
            mesh,
            body,
            account: self.water.account(),
            volume: self.water.volume(),
            crossed: self.water.crossed().clone(),
            breaks: std::mem::take(&mut self.breaks),
            broken: self.broken,
            rests: self.rests(),
            moving: self.water.awake().0 as u32,
            time: self.time,
            step: self.step,
            surface,
            load: self.load,
        }
    }
}

impl WaterHeld {
    /// Whether time changes nothing: no water moves, and what it presses on was
    /// looked at.
    fn rests(&self) -> bool {
        self.water.rests() && !self.walls.waits()
    }

    /// Goes over to what stands in a reading, and to what materials stand from
    /// here on.
    fn stand(&mut self, reading: &Reading, stands: BTreeMap<u16, Option<f32>>) {
        let pockets = &reading.pockets;
        let mattered: BTreeSet<u16> = stands.keys().copied().collect();
        for (slot, stands) in stands {
            match stands {
                Some(stands) => self.stands.insert(slot, stands),
                None => self.stands.remove(&slot),
            };
        }
        // Twice as thick stands four times as much. Normalize against the
        // physical reference wall thickness (0.25 m, or the session voxel edge
        // when coarser) so a 25 cm wall breaks at the same pressure across all
        // voxel sizes and coarsening/subdivision settings.
        const REF_WALL_METRES: f64 = 0.25;
        let ref_thickness = reading.area.voxel.max(REF_WALL_METRES);
        let scale = (reading.area.fine() / ref_thickness) as f32;
        let factor = scale * scale;
        let mut kinds = [f32::INFINITY; 256];
        for (kind, slot) in kinds.iter_mut().skip(1).zip(reading.materials.iter()) {
            *kind = (self.stands.get(slot)).map_or(f32::INFINITY, |stands| stands * factor);
        }
        self.walls.set_stands(pockets, kinds);

        let was = std::mem::replace(&mut self.pieces, reading.stands.clone());
        if !Arc::ptr_eq(&was, &self.pieces) || !mattered.is_empty() {
            let ids: BTreeSet<u64> = was
                .solids
                .keys()
                .chain(self.pieces.solids.keys())
                .copied()
                .collect();
            for id in ids {
                let [before, is] =
                    [&was, &self.pieces].map(|stands| stands.solids.get(&id).copied());
                if before != is {
                    self.walls.set_piece(pockets, id, self.piece(reading, id));
                } else if is.is_some_and(|solid| mattered.contains(&solid.material)) {
                    self.walls.rate_piece(pockets, id, self.piece(reading, id));
                }
            }
        }
        // What was taken away can stand and go again.
        let area = &reading.area;
        self.gone.retain(|address| {
            let corner = [0, 1, 2].map(|axis| {
                (address[axis] - area.min[axis]) as usize * area.subdivide / area.coarsen
            });
            let along = || 0..area.subdivide;
            along().any(|z| {
                along().any(|y| {
                    along().any(|x| {
                        let past = [x, y, z];
                        let at = [0, 1, 2].map(|axis| corner[axis] + past[axis]);
                        pockets.part_at(at).is_some()
                    })
                })
            })
        });
    }

    /// A solid as it is pressed on; none for one that is not there, that lets
    /// water through or that stands whatever comes.
    fn piece(&self, reading: &Reading, id: u64) -> Option<Piece> {
        let panel = reading.panel(id)?;
        let stands = *self.stands.get(&panel.slot)?;
        let mut voxels = reading.held_by(id);
        voxels.retain(|at| reading.pockets.part_at(*at).is_some());
        (!voxels.is_empty()).then_some(Piece {
            normal: panel.normal,
            area: panel.area,
            stands,
            voxels,
        })
    }

    /// Takes down what gave way: a voxel of the session's or a solid once.
    fn tell(&mut self, reading: &Reading, gave: Given) {
        let known = self.breaks.len();
        for gave in gave.voxels {
            let Some(slot) = reading.materials.get(usize::from(gave.kind) - 1) else {
                continue;
            };
            for broke in reading.breaks_of(gave.voxel, *slot, gave.speed) {
                let fresh = match broke.whose {
                    Whose::Ground(address) => self.gone.insert(address),
                    Whose::Solid(id) => self.walls.goes(id),
                    Whose::Body(_) => true,
                };
                if fresh {
                    self.breaks.push(broke);
                }
            }
        }
        let bursts = gave.pieces.iter();
        (self.breaks).extend(bursts.filter_map(|burst| reading.burst(burst.piece, burst.speed)));
        self.broken += (self.breaks.len() - known) as u64;
    }
}

/// The water in three parts: its surface, its sides, and what falls.
fn asset(mesh: Mesh) -> StaticMeshAsset {
    let Mesh {
        positions,
        normals,
        indices,
        surface,
        sides,
    } = mesh;
    let (mut min, mut max) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
    for at in &positions {
        min = [0, 1, 2].map(|axis| min[axis].min(at[axis]));
        max = [0, 1, 2].map(|axis| max[axis].max(at[axis]));
    }
    let uvs: Vec<f32> = positions.iter().flat_map(|&[x, _, z]| [x, z]).collect();
    let falls = indices.len() - sides;
    water_asset(
        [
            positions.into_flattened().into(),
            normals.into_flattened().into(),
            uvs.into(),
        ],
        indices.into(),
        MeshBoundsDescriptor { min, max },
        &[(surface, ""), (sides - surface, ""), (falls, "")],
    )
}
