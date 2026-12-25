//! The worker of a place's blasts: one thread that owns the place's voxels as
//! blasts left them and the air among them, and runs it in admitted time
//! ([`crate::admitted_work`]).
//!
//! It takes the place's voxels over while a charge runs, and once they have come
//! to stand still while none does, so that the next finds all of it ready. It
//! takes only those that are not as the place last had them: a wall that a blast
//! broke is open to it before the product has made it so.

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, LazyLock,
    },
    time::{Duration, Instant},
};

use csharp_engine_abi::NativeBlastMatter;
use flow_blast::{Blast, Holds, Piece, Readings};
use flow_smoke::{Blow, Puff};
use rayon::prelude::*;
use voxel_pockets::{Node, Pockets, Voxels, AIR};

use super::refused;
use crate::{
    admitted_work::{self, Absorb, Bell},
    voxel_place::{Blown, Break, PlaceAir, Whose},
    CsharpEngineServicesError,
};

/// Metres along a cell's side where the product names none.
const CELL_METRES: f64 = 0.5;
/// The share of a charge that stays in the air as heat.
const WARMS: f64 = 0.3;
/// The least a wall weighs, kg/m²: one of nothing would go at any speed.
const LIGHTEST: f64 = 1.0;
/// The kinds of voxel that are one solid each. The place's own begin at 1.
const PIECES: std::ops::RangeInclusive<u8> = 129..=u8::MAX;
/// Simulated seconds after which it tells what came of them: half a second of
/// work at once would stand still in sight where a machine is slow.
const TELLS: f64 = 1.0 / 120.0;
/// Cubic metres of air and N·s on a cubic metre of water not worth telling of.
const WAFTS: f64 = 1.0e-3;
const LAPS: f32 = 20.0;
/// Openings that one thread looks up what crossed, at least.
const CROSSED: usize = 256;
/// Simulated seconds after which a front has let go of its fireball, and the
/// kelvin over the outside's that the fireball then still has. Much colder is
/// what the front itself warmed; much hotter is not there where cells are wide.
const BURNS_AFTER: f64 = 0.1;
const FIREBALL: f64 = 100.0;

/// Something that goes off, at a place in fine voxels.
#[derive(Debug, Clone, Copy)]
pub(super) struct Charge {
    pub(super) at: [f64; 3],
    pub(super) joules: f64,
    pub(super) smoke: f64,
    pub(super) flame: f64,
    pub(super) id: u64,
}

/// Changes made between two admitted intervals, in effect from the next.
#[derive(Debug, Default)]
pub(super) struct Changes {
    pub(super) place: Option<PlaceAir>,
    pub(super) matters: BTreeMap<u16, Option<NativeBlastMatter>>,
    pub(super) charges: Vec<Charge>,
    /// The number of the latest change among them.
    pub(super) revision: Option<u64>,
}

/// Between the bridge and the worker: what it is to do, and what each batch
/// of it left and did.
pub(super) type Lane = admitted_work::Lane<Changes, (Arc<Snapshot>, Done)>;
type Segment = admitted_work::Segment<Changes>;

impl Absorb for Changes {
    fn absorb(&mut self, later: Self) {
        self.place = later.place.or(self.place.take());
        self.matters.extend(later.matters);
        self.charges.extend(later.charges);
        self.revision = later.revision.or(self.revision);
    }

    fn is_empty(&self) -> bool {
        self.revision.is_none()
    }
}

/// What a worker did in a batch.
#[derive(Debug, Default)]
pub(super) struct Done {
    pub(super) breaks: Vec<Break>,
    pub(super) blown: Blown,
    /// What went off: where, in fine voxels, and its joules.
    pub(super) bangs: Vec<([f64; 3], f64)>,
    /// Joules of flames for voxels of the session's.
    pub(super) flames: Vec<([i64; 3], f32)>,
}

/// A flame that a charge leaves: when, by `ran`, where it went off, in fine
/// voxels, and its joules.
#[derive(Debug, Clone, Copy)]
struct Flame {
    at: f64,
    voxel: [usize; 3],
    joules: f64,
}

/// A place's blasts as their worker last left them, never changed after.
#[derive(Debug)]
pub(super) struct Snapshot {
    pub(super) revision: u64,
    pub(super) ran: f64,
    pub(super) rests: bool,
    /// None until the place has been read.
    pub(super) readings: Option<Readings>,
    /// Goes up as all comes to rest and what was felt is forgotten.
    pub(super) round: u32,
    pub(super) charges: u64,
    pub(super) duds: u64,
    pub(super) broken: u64,
    pub(super) cells: [usize; 2],
    pub(super) cell: f64,
    pub(super) account: flow_blast::Account,
    pub(super) work: Duration,
    /// The worker's seconds for each simulated one, in the last batch.
    pub(super) load: f64,
    pub(super) bytes: u64,
}

impl Default for Snapshot {
    fn default() -> Self {
        Self {
            revision: 0,
            ran: 0.0,
            rests: true,
            readings: None,
            round: 0,
            charges: 0,
            duds: 0,
            broken: 0,
            cells: [0; 2],
            cell: 0.0,
            account: flow_blast::Account::default(),
            work: Duration::ZERO,
            load: 0.0,
            bytes: 0,
        }
    }
}

/// At most this many threads share the steps of the air: six took as long.
const MOST_THREADS: usize = 4;
/// The part of what the machine runs at once that they take: half of its cores
/// where each runs two. The game has the others.
const OF_THREADS: usize = 4;

/// The threads all places' blasts are stepped on. They are their own, as a step
/// waits for each of its parts some hundred times a batch, and would for
/// whatever else ran there.
static THREADS: LazyLock<Option<rayon::ThreadPool>> = LazyLock::new(|| {
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    rayon::ThreadPoolBuilder::new()
        .num_threads((cores / OF_THREADS).clamp(1, MOST_THREADS))
        .thread_name(|index| format!("blast-{index}"))
        .build()
        .ok()
});

/// Batches whose drafts are told of at once.
const TOGETHER: u32 = 3;

/// Cells of air that stir from which it is worth keeping the threads awake.
const FEW: usize = 256;

/// Works while the pool's other threads look for a share of it all the time. A
/// step hands its work out seven times, some 80 microseconds each: threads that
/// fell asleep in between took longer to wake than to do it.
fn wide_awake<T: Send>(work: impl FnOnce() -> T + Send) -> T {
    /// Lets them go, also if the work panics.
    struct Ends<'a>(&'a AtomicBool);
    impl Drop for Ends<'_> {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
        }
    }
    let over = AtomicBool::new(false);
    rayon::scope(|scope| {
        for _ in 1..rayon::current_num_threads() {
            scope.spawn(|_| {
                while !over.load(Ordering::Relaxed) {
                    if rayon::yield_now() != Some(rayon::Yield::Executed) {
                        std::hint::spin_loop();
                    }
                }
            });
        }
        let _ends = Ends(&over);
        work()
    })
}

/// The worker thread. Dropping it stops the thread without waiting: a batch it
/// is in finishes and is thrown away.
pub(super) struct Worker {
    pub(super) lane: Arc<Lane>,
    bell: Arc<Bell>,
}

impl Worker {
    /// `cell` is the metres to aim for along a cell's side, or 0.
    pub(super) fn spawn(cell: f64) -> Result<Self, CsharpEngineServicesError> {
        let bell = Arc::new(Bell::default());
        let lane = Arc::new(Lane::in_pieces(bell.clone(), TELLS));
        let own = (lane.clone(), bell.clone());
        std::thread::Builder::new()
            .name("rusty-blast".to_owned())
            .spawn(move || {
                Held::new(cell).work(&own.0, &own.1);
            })
            .map_err(|error| refused(format!("the blast worker did not start: {error}")))?;
        Ok(Self { lane, bell })
    }

    pub(super) fn wake(&self) {
        self.bell.ring();
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.bell.stop();
    }
}

/// A solid that is a kind of its own, and the voxels it has.
struct Own {
    kind: u8,
    voxels: Vec<[usize; 3]>,
}

/// A place's blasts as their worker holds them.
struct Held {
    cell: f64,
    air: Option<Blast>,
    /// The place as `air` has it, but for what blasts broke.
    place: Option<PlaceAir>,
    matters: BTreeMap<u16, NativeBlastMatter>,
    /// Kinds of the place's that `air` was told of.
    told: usize,
    pieces: BTreeMap<u64, Own>,
    /// Since the last charge from rest: the cells of the place where anything
    /// broke, and the voxels of the session and the solids that did.
    broke: BTreeSet<u32>,
    gone: BTreeSet<[i64; 3]>,
    burst: BTreeSet<u64>,
    /// Whether nothing changed since all was last readied for a charge.
    ready: bool,
    /// Batches since what crossed was last told of.
    untold: u32,
    /// Charges from before the place was read.
    waits: Vec<Charge>,
    /// Of charges that went off, still to come.
    flames: Vec<Flame>,
    /// What each cell of air had been pushed by at the last snapshot.
    heaved: Option<Readings>,
    done: Done,
    revision: u64,
    ran: f64,
    round: u32,
    charges: u64,
    duds: u64,
    broken: u64,
    work: Duration,
    load: f64,
}

impl Held {
    fn new(cell: f64) -> Self {
        Self {
            cell: if cell > 0.0 { cell } else { CELL_METRES },
            air: None,
            place: None,
            matters: BTreeMap::new(),
            told: 0,
            pieces: BTreeMap::new(),
            broke: BTreeSet::new(),
            gone: BTreeSet::new(),
            burst: BTreeSet::new(),
            ready: false,
            untold: 0,
            waits: Vec::new(),
            flames: Vec::new(),
            heaved: None,
            done: Done::default(),
            revision: 0,
            ran: 0.0,
            round: 0,
            charges: 0,
            duds: 0,
            broken: 0,
            work: Duration::ZERO,
            load: 0.0,
        }
    }

    fn work(mut self, lane: &Lane, bell: &Bell) {
        while bell.wait() {
            let Some(segments) = lane.take() else {
                continue;
            };
            let charges = |segment: &Segment| !segment.changes.charges.is_empty();
            let stirs = self.air.as_ref().is_some_and(|air| air.cells()[0] > FEW);
            let wide = stirs || segments.iter().any(charges);
            let batch = || {
                self.run(segments);
                (Arc::new(self.snapshot()), std::mem::take(&mut self.done))
            };
            lane.publish(match THREADS.as_ref() {
                Some(threads) if wide => threads.install(|| wide_awake(batch)),
                Some(threads) => threads.install(batch),
                None => batch(),
            });
        }
    }

    /// Runs what waited.
    fn run(&mut self, segments: VecDeque<Segment>) {
        let (mut spent, mut ran) = (Duration::ZERO, 0.0);
        for segment in segments {
            let started = Instant::now();
            if !segment.changes.is_empty() {
                self.change(segment.changes);
            }
            self.ran += segment.seconds;
            if let Some(air) = &mut self.air {
                if !air.rests() && segment.seconds > 0.0 {
                    air.run(segment.seconds);
                    let over = air.rests();
                    if over {
                        // What was felt is forgotten, and pushes add up from nothing.
                        self.round += 1;
                        self.heaved = None;
                    }
                    self.tell();
                    ran += segment.seconds;
                    if over {
                        self.make_ready();
                    }
                }
            }
            self.burn();
            spent += started.elapsed();
        }
        self.work += spent;
        if ran > 0.0 {
            self.load = spent.as_secs_f64() / ran;
        }
    }

    fn change(&mut self, changes: Changes) {
        self.revision = changes.revision.unwrap_or(self.revision);
        self.ready &= changes.matters.is_empty() && changes.place.is_none();
        let mattered: Vec<u16> = changes.matters.keys().copied().collect();
        for (slot, matter) in changes.matters {
            match matter {
                Some(matter) => self.matters.insert(slot, matter),
                None => self.matters.remove(&slot),
            };
        }
        if let Some(place) = changes.place {
            self.read(place);
        }
        if !mattered.is_empty() {
            self.told = 0;
            self.tell_matters();
            let Some(place) = self.place.clone() else {
                return self.waits.extend(changes.charges);
            };
            let of = |id: &u64| {
                let slot = place.panel(*id).map(|panel| panel.slot);
                slot.is_some_and(|slot| mattered.contains(&slot))
            };
            self.set_pieces(&place, place.panels().filter(of).collect());
        }
        self.waits.extend(changes.charges);
        self.make_ready();
        if self.air.is_some() {
            for charge in std::mem::take(&mut self.waits) {
                self.set_off(charge);
            }
        }
    }

    /// Takes over what changed in the place since it was last read.
    fn read(&mut self, place: PlaceAir) {
        let Some(pockets) = place.pockets() else {
            return;
        };
        let was = self.place.replace(place.clone());
        let known = |id: &u64| place.panel(*id);
        let moved: Vec<u64> = match (&mut self.air, &was) {
            (Some(air), Some(was)) => {
                let before = was.pockets().expect("read before");
                let changed: Vec<([usize; 3], u8)> = (pockets.read_since(before))
                    .flat_map(|cell| {
                        let was = before.materials_in(cell);
                        (voxels_of(pockets, cell).zip(was))
                            .filter(|((_, is), was)| is != was)
                            .map(|(voxel, _)| voxel)
                    })
                    .collect();
                let ids: BTreeSet<u64> = place.panels().chain(was.panels()).collect();
                air.change(changed);
                (ids.into_iter())
                    .filter(|id| known(id) != was.panel(*id))
                    .collect()
            }
            _ => {
                let voxels = voxels_in(pockets);
                let side = cell_side(place.side(), place.fine(), self.cell);
                self.air = Some(if side == pockets.side() {
                    Blast::of(voxels, pockets.clone(), place.fine())
                } else {
                    Blast::new(voxels, side, place.fine())
                });
                place.panels().collect()
            }
        };
        self.tell_matters();
        self.set_pieces(&place, moved);
    }

    /// Says what the place's kinds of voxel stand.
    fn tell_matters(&mut self) {
        let (Some(air), Some(place)) = (&mut self.air, &self.place) else {
            return;
        };
        let slots = place.slots();
        let thinner = place.subdivide() as f32;
        for (index, slot) in slots.iter().enumerate().skip(self.told) {
            let holds = self
                .matters
                .get(slot)
                .map_or(Holds::ALWAYS, |matter| Holds {
                    pressure: matter.pressure / (thinner * thinner),
                    weight: (f64::from(matter.density) * place.fine()).max(LIGHTEST) as f32,
                });
            air.set_holds(index as u8 + 1, holds);
        }
        self.told = slots.len();
    }

    /// Makes solids that a blast can break a kind each, or, if they are gone or
    /// stand whatever comes, none.
    fn set_pieces(&mut self, place: &PlaceAir, ids: Vec<u64>) {
        let (Some(air), Some(pockets)) = (&mut self.air, place.pockets()) else {
            return;
        };
        let of_place = |at: [usize; 3]| pockets.part_at(at).map(|part| kind_of(pockets, part));
        for id in ids {
            if let Some(own) = self.pieces.remove(&id) {
                air.set_piece(own.kind, None);
                let left: Vec<_> = (own.voxels.into_iter())
                    .filter(|at| air.voxels().get(*at) == own.kind && !air.is_water(*at))
                    .map(|at| (at, of_place(at).unwrap_or(AIR)))
                    .collect();
                air.change(left);
            }
            let Some(panel) = place.panel(id) else {
                continue;
            };
            let Some(matter) = self.matters.get(&panel.slot) else {
                continue;
            };
            let taken = |kind: &u8| self.pieces.values().any(|own| own.kind == *kind);
            let spare = place.slots().len() < usize::from(*PIECES.start());
            // The rest go voxel by voxel.
            let Some(kind) = PIECES.rev().find(|kind| spare && !taken(kind)) else {
                continue;
            };
            let voxels = place.held_by(id);
            let voxels: Vec<_> = (voxels.into_iter())
                .filter(|at| of_place(*at).is_some())
                .collect();
            let weight = (f64::from(matter.density) * panel.thick).max(LIGHTEST);
            let piece = Piece {
                normal: panel.normal,
                area: panel.area,
                holds: Holds {
                    pressure: matter.pressure,
                    weight: weight as f32,
                },
            };
            air.set_piece(kind, Some(piece));
            air.change(voxels.iter().map(|at| (*at, kind)));
            self.pieces.insert(id, Own { kind, voxels });
        }
    }

    /// What the last blast broke stands again unless the product let it go.
    fn stand_again(&mut self) {
        let Some(place) = self.place.clone() else {
            return;
        };
        let (Some(air), Some(pockets)) = (&mut self.air, place.pockets()) else {
            return;
        };
        let cells = std::mem::take(&mut self.broke);
        air.change(cells.iter().flat_map(|cell| voxels_of(pockets, *cell)));
        let cell_of = |at: &[usize; 3]| pockets.cell_at(at.map(|along| along / place.side()));
        for own in self.pieces.values() {
            let there = own.voxels.iter().filter(|at| cells.contains(&cell_of(at)));
            air.change(there.map(|at| (*at, own.kind)));
        }
        self.gone.clear();
        let burst = std::mem::take(&mut self.burst);
        self.set_pieces(&place, burst.into_iter().collect());
    }

    /// Has the water stand in the blast's way as it stands in the place now.
    fn flood(&mut self) {
        let (Some(air), Some(place)) = (&mut self.air, &self.place) else {
            return;
        };
        air.set_water(&place.under_water());
    }

    /// While all is at rest, has the air be as the next charge is to find it.
    fn make_ready(&mut self) {
        if self.ready || !self.air.as_ref().is_some_and(Blast::rests) {
            return;
        }
        self.ready = true;
        self.stand_again();
        self.flood();
        if let Some(air) = &mut self.air {
            air.lay();
        }
    }

    fn set_off(&mut self, mut charge: Charge) {
        let (Some(air), Some(place)) = (&mut self.air, &self.place) else {
            return;
        };
        // One under water throws it up: it goes off over the surface.
        let mut reach = place.subdivide() as i64 + 1;
        while water_at(air, charge.at) {
            charge.at[1] = charge.at[1].floor() + 1.5;
            // What is past the ceiling is no way for it.
            reach = 0;
        }
        let Some(voxel) = nearest_air(air.voxels(), charge.at, reach) else {
            self.duds += 1;
            return;
        };
        if air.rests() {
            self.work = Duration::ZERO;
        }
        let at = voxel.map(|along| along as f64 + 0.5);
        if !air.charge(at, charge.joules, charge.id) {
            self.duds += 1;
            return;
        }
        self.ready = false;
        self.charges += 1;
        if charge.flame > 0.0 {
            self.flames.push(Flame {
                at: self.ran + BURNS_AFTER,
                voxel,
                joules: charge.flame,
            });
        }
        self.done.bangs.push((at, charge.joules));
        self.done.blown.puffs.push(Puff {
            min: voxel,
            max: voxel.map(|along| along + 1),
            joules: WARMS * charge.joules,
            smoke: charge.smoke,
            burnt: 0.0,
            steam: 0.0,
        });
    }

    /// Shares each flame that is due among the air that its charge left hot: by
    /// its heat, and by its voxels.
    fn burn(&mut self) {
        let flames = std::mem::take(&mut self.flames);
        let (due, later): (Vec<Flame>, _) =
            (flames.into_iter()).partition(|flame| flame.at < self.ran + 1.0e-9);
        self.flames = later;
        let (Some(air), Some(place), false) = (&self.air, &self.place, due.is_empty()) else {
            return;
        };
        let pockets = air.pockets();
        let side = pockets.side();
        let mut shares: BTreeMap<[i64; 3], f64> = BTreeMap::new();
        for flame in due {
            let mut hot = air.hot(flame.voxel, FIREBALL);
            if hot.is_empty() {
                hot.push((flame.voxel, 1.0));
            }
            let heat: f64 = hot.iter().map(|(_, heat)| heat).sum();
            for (first, warm) in hot {
                let node = pockets.pocket_at(first);
                let corner = first.map(|along| along / side * side);
                let voxels: Vec<_> = (0..side.pow(3))
                    .map(|voxel| [voxel % side, voxel / side % side, voxel / (side * side)])
                    .map(|past| [0, 1, 2].map(|axis| corner[axis] + past[axis]))
                    .filter(|voxel| pockets.pocket_at(*voxel) == node)
                    .collect();
                let share = flame.joules * warm / heat / voxels.len() as f64;
                for voxel in voxels {
                    *shares.entry(place.address(voxel)).or_default() += share;
                }
            }
        }
        let shares = (shares.into_iter()).map(|(address, joules)| (address, joules as f32));
        self.done.flames.extend(shares);
    }

    /// Takes in what the blast did as it ran.
    fn tell(&mut self) {
        let (Some(air), Some(place)) = (&mut self.air, &self.place) else {
            return;
        };
        let Some(pockets) = place.pockets() else {
            return;
        };
        let (slots, fine, subdivide) = (place.slots(), place.fine(), place.subdivide());
        let cell_of = |at: [usize; 3]| pockets.cell_at(at.map(|along| along / place.side()));
        let mut dust: BTreeMap<Node, Puff> = BTreeMap::new();
        let mut raise = |slot: u16, room: f64, from: [usize; 3], speed: [f32; 3]| {
            let matter = self.matters.get(&slot);
            let grams = matter.map_or(0.0, |matter| {
                f64::from(matter.dust) * f64::from(matter.density) * room
            });
            let Some((node, voxel)) = air_by(pockets, from, speed, 3 * subdivide) else {
                return;
            };
            let puff = dust.entry(node).or_insert(Puff {
                min: voxel,
                max: voxel.map(|along| along + 1),
                joules: 0.0,
                smoke: 0.0,
                burnt: 0.0,
                steam: 0.0,
            });
            puff.smoke += grams;
        };
        for broken in air.take_broken() {
            // What the place no longer has is another's to tell of.
            let Some(part) = pockets.part_at(broken.voxel) else {
                continue;
            };
            let Some(slot) = slots.get(usize::from(kind_of(pockets, part)) - 1).copied() else {
                continue;
            };
            self.broke.insert(cell_of(broken.voxel));
            raise(slot, fine.powi(3), broken.voxel, broken.speed);
            let Some(broke) = place.broke(broken.voxel, slot, broken.speed) else {
                continue;
            };
            let fresh = match broke.whose {
                Whose::Ground(address) => self.gone.insert(address),
                Whose::Solid(id) => self.burst.insert(id),
                Whose::Body(_) => true,
            };
            if fresh {
                self.broken += 1;
                self.done.breaks.push(broke);
            }
        }
        for burst in air.take_burst() {
            let is = |(_, own): &(&u64, &Own)| own.kind == burst.kind;
            let Some(id) = self.pieces.iter().find(is).map(|(id, _)| *id) else {
                continue;
            };
            let own = self.pieces.remove(&id).expect("found above");
            self.broke.extend(own.voxels.iter().map(|at| cell_of(*at)));
            self.burst.insert(id);
            let Some(panel) = place.panel(id) else {
                continue;
            };
            let from = panel.middle.map(|along| along.max(0.0) as usize);
            raise(panel.slot, panel.area * panel.thick, from, burst.speed);
            self.broken += 1;
            self.done.breaks.push(Break {
                whose: Whose::Solid(id),
                slot: panel.slot,
                at: panel.middle,
                size: 0.0,
                speed: burst.speed,
            });
        }
        let dust = dust.into_values().filter(|puff| puff.smoke > 0.0);
        self.done.blown.puffs.extend(dust);

        // It adds up, and a few batches sooner or later are the same to smoke.
        self.untold += 1;
        if self.untold < TOGETHER && !air.rests() {
            return;
        }
        self.untold = 0;
        let crossed = air.take_crossed();
        let mut wafts: Vec<([Option<Node>; 2], Blow)> = (crossed.par_iter().with_min_len(CROSSED))
            .filter_map(|crossed| {
                let mut blow = Blow {
                    from: crossed.from,
                    to: crossed.to,
                    room: crossed.room,
                };
                let ends = [blow.from, blow.to].map(|end| end.map(|at| pockets.pocket_at(at)));
                // A wall that is broken here still stands there.
                if ends.contains(&Some(None)) {
                    return None;
                }
                let mut ends = ends.map(Option::flatten);
                if ends[0] > ends[1] {
                    ends.reverse();
                    (blow.from, blow.to, blow.room) = (blow.to, blow.from, -blow.room);
                }
                (ends[0] != ends[1]).then_some((ends, blow))
            })
            .collect();
        wafts.sort_by_key(|(ends, _)| *ends);
        wafts.dedup_by(|(next, blow), (ends, waft)| {
            let same = next == ends;
            waft.room += if same { blow.room } else { 0.0 };
            same
        });
        let wafts = wafts.into_iter().map(|(_, waft)| waft);
        let wafts = wafts.filter(|waft| waft.room.abs() > WAFTS);
        self.done.blown.blows.extend(wafts);
    }

    fn snapshot(&mut self) -> Snapshot {
        let readings = self.air.as_mut().map(Blast::readings);
        if let (Some(readings), Some(place)) = (&readings, &self.place) {
            if place.floods() {
                let air = self.air.as_ref();
                for (voxel, reading, was) in readings.since(self.heaved.as_ref()) {
                    let was = was.map_or([0.0; 3], |was| was.felt.heave);
                    let heave = reading.felt.heave;
                    let push = [0, 1, 2].map(|axis| (heave[axis] - was[axis]) as f32);
                    if push[0].abs() + push[2].abs() > LAPS {
                        // What presses on water presses on all of it below.
                        let under = |at: &[usize; 3]| air.is_some_and(|air| air.is_water(*at));
                        let down = |at: [usize; 3]| Some([at[0], at[1].checked_sub(1)?, at[2]]);
                        let mut column = std::iter::successors(Some(voxel), |at| down(*at));
                        let top = column.by_ref().take(place.side()).find(under);
                        let wet = (top.into_iter().chain(column)).take_while(under);
                        let below = wet.step_by(place.side());
                        let all = std::iter::once(voxel).chain(below);
                        self.done.blown.shoves.extend(all.map(|at| (at, push)));
                    }
                }
                self.heaved = Some(readings.clone());
            }
        }
        let air = self.air.as_ref();
        let cells = air.map_or([0; 2], Blast::cells);
        Snapshot {
            revision: self.revision,
            ran: self.ran,
            rests: self.waits.is_empty() && self.flames.is_empty() && air.is_none_or(Blast::rests),
            readings,
            round: self.round,
            charges: self.charges,
            duds: self.duds,
            broken: self.broken,
            cells,
            cell: air.map_or(0.0, Blast::cell),
            account: air.map(Blast::account).unwrap_or_default(),
            work: self.work,
            load: self.load,
            bytes: air.map_or(0, |air| air.bytes() as u64),
        }
    }
}

fn kind_of(pockets: &Pockets, part: Node) -> u8 {
    pockets.parts(part.cell)[usize::from(part.index)].material
}

/// The fine voxels of a cell and their kinds.
fn voxels_of(pockets: &Pockets, cell: u32) -> impl Iterator<Item = ([usize; 3], u8)> + '_ {
    let side = pockets.side();
    let corner = pockets.cell_place(cell).map(|along| along * side);
    (pockets.materials_in(cell).enumerate()).map(move |(voxel, kind)| {
        let past = [voxel % side, voxel / side % side, voxel / (side * side)];
        ([0, 1, 2].map(|axis| corner[axis] + past[axis]), kind)
    })
}

/// All of them as a blast has them.
fn voxels_in(pockets: &Pockets) -> Voxels {
    let side = pockets.side();
    let mut voxels = Voxels::filled(pockets.dims().map(|cells| cells * side), AIR);
    let mut kinds = Vec::with_capacity(side.pow(3));
    for cell in 0..pockets.cell_count() as u32 {
        if pockets.parts(cell).is_empty() {
            continue;
        }
        let [x, y, z] = pockets.cell_place(cell).map(|along| along * side);
        kinds.clear();
        kinds.extend(pockets.materials_in(cell));
        for (row, kinds) in kinds.chunks(side).enumerate() {
            voxels.write([x, y + row % side, z + row / side], kinds);
        }
    }
    voxels
}

/// The voxels along a cell's side that come nearest to so many metres and into
/// which a place whose cells have `side` can be cut.
fn cell_side(side: usize, fine: f64, metres: f64) -> usize {
    let off = |cut: &usize| (*cut as f64 * fine / metres).ln().abs();
    (2..=side)
        .filter(|cut| side.is_multiple_of(*cut))
        .min_by(|one, two| off(one).total_cmp(&off(two)))
        .unwrap_or(side)
}

fn water_at(air: &Blast, at: [f64; 3]) -> bool {
    let size = air.voxels().size();
    let inside = (0..3).all(|axis| (0.0..size[axis] as f64).contains(&at[axis]));
    inside && air.is_water(at.map(|along| along as usize))
}

/// The nearest voxel of air to a point, some voxels away at most: a charge that
/// lies on a floor is often said to be in it. None to a point outside, whatever
/// air there is past the edge.
fn nearest_air(voxels: &Voxels, at: [f64; 3], reach: i64) -> Option<[usize; 3]> {
    let size = voxels.size();
    if (0..3).any(|axis| !(0.0..size[axis] as f64).contains(&at[axis])) {
        return None;
    }
    let own = at.map(|along| along.floor() as i64);
    let mut best: Option<(f64, [usize; 3])> = None;
    for z in -reach..=reach {
        for y in -reach..=reach {
            for x in -reach..=reach {
                let voxel = [own[0] + x, own[1] + y, own[2] + z];
                if (0..3).any(|axis| !(0..size[axis] as i64).contains(&voxel[axis])) {
                    continue;
                }
                let voxel = voxel.map(|along| along as usize);
                let off = |axis: usize| voxel[axis] as f64 + 0.5 - at[axis];
                let off = (0..3).map(|axis| off(axis).powi(2)).sum::<f64>();
                if voxels.is_air(voxel) && best.is_none_or(|(least, _)| off < least) {
                    best = Some((off, voxel));
                }
            }
        }
    }
    best.map(|(_, voxel)| voxel)
}

/// The body of air beside a voxel of a wall that something leaves at a speed:
/// ahead of it, or else behind it.
fn air_by(
    pockets: &Pockets,
    voxel: [usize; 3],
    speed: [f32; 3],
    reach: usize,
) -> Option<(Node, [usize; 3])> {
    let axis = (0..3).max_by(|a, b| speed[*a].abs().total_cmp(&speed[*b].abs()))?;
    let ahead = if speed[axis] < 0.0 { -1 } else { 1 };
    let size = pockets.dims()[axis] * pockets.side();
    [ahead, -ahead].into_iter().find_map(|way| {
        (0..=reach as i64).find_map(|step| {
            let along = voxel[axis] as i64 + way * step;
            if !(0..size as i64).contains(&along) {
                return None;
            }
            let mut at = voxel;
            at[axis] = along as usize;
            Some((pockets.pocket_at(at)?, at))
        })
    })
}
