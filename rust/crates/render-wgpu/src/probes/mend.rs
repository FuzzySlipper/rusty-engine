//! Of the probes around a hole shot into a wall, a crate that fell or a lamp
//! that came on, few see it, and those alone bake again: each as it would with
//! its whole brick.
//!
//! Which they are is found from the change. Every probe's rays go the same
//! ways, so those with a ray through a box lie behind the box along each way,
//! and see it where nothing is in between. The light of a lamp or the sun that
//! goes past the box lands somewhere else now, which the probes see that have a
//! ray to there. What a lamp lights is all around it: there the light that a
//! probe has from it is estimated. So it is after each bounce for the probes
//! around those whose light moved.

use std::collections::{BTreeMap, HashMap};
use std::f32::consts::PI;

use glam::{IVec3, Quat, Vec3};

use super::bake::{
    luminance_of, parallel, places as places_of, within, Baking, Brick, Field, Lattice, Light,
    Probe, Ray, PROBES, RINGS,
};
use super::places::{places, Place};
use super::trace::{arriving, fibonacci, Hit, Scene};
use super::volume::UNLIT;
use super::{glow_of, glow_reach, BRICK, FAINTEST, LIGHT_ROW, RAYS, SURFACE_OFFSET};
use crate::tables::{Aabb, Reading};

/// More rays through what changed than this, or more probes whose light it
/// changes, and the bricks bake whole.
const CROSSINGS: usize = 1 << 19;
const MOST: usize = 1 << 14;
/// The irradiance that a ray's radiance gives a surface facing it.
const RAY: f32 = 3.0 * PI / RAYS as f32;
/// How far apart, in metres, the light that goes past a place is followed.
const STEP: f32 = 0.25;
/// ... along each side of it at most.
const STEPS: f32 = 8.0;
/// The ways a lamp's light is followed.
const WAYS: u32 = 128;
/// A lamp's light on a surface counts for each ray that meets it, however far
/// the probe, if it gives the probe this irradiance.
const BRIGHT: f32 = 5.0 * FAINTEST;
/// Lights a probe looks for of those that it may have light from, at least and
/// at most.
const LOOKS: [f32; 2] = [8.0, 32.0];

/// What changed in a scene whose light is baked.
#[derive(Clone, Default)]
pub(crate) struct Changes {
    /// Nothing had for a while before.
    pub at_once: bool,
    /// Parts that came or went, each as it was or as it is.
    pub parts: Vec<Reading>,
    /// Other places where rays meet something else than they did.
    pub places: Vec<Place>,
    /// The rows of lamps that came or went, or of what one changed by.
    pub lamps: Vec<[f32; LIGHT_ROW]>,
}

impl Changes {
    pub fn is_empty(&self) -> bool {
        self.parts.is_empty() && self.places.is_empty() && self.lamps.is_empty()
    }

    /// Where what rays meet changed, and how far the light given off there
    /// reaches.
    pub fn reaches(&self) -> impl Iterator<Item = (Aabb, f32)> + '_ {
        let parts = self.parts.iter().map(|part| (part.reach, glow_of(part)));
        let places = self.places.iter().map(|place| (place.at, place.glow));
        parts.chain(places).map(|(at, glow)| (at, glow_reach(glow)))
    }

    /// The scene is `by` from where it was.
    pub fn shift(&mut self, by: Vec3) {
        self.parts.iter_mut().for_each(|part| part.shift(by));
        self.places.iter_mut().for_each(|place| place.at.shift(by));
        for row in &mut self.lamps {
            let at = Vec3::from_slice(&row[4..7]) + by;
            row[4..7].copy_from_slice(&at.to_array());
        }
    }

    /// Has the parts as the places where they differ, and those as one whose
    /// rays are no more together: what is cut again and again, or moves by a
    /// little, or has a part for each of its materials.
    pub fn place(&mut self) {
        let differ = places(&std::mem::take(&mut self.parts));
        let faces = |at: &Aabb| {
            let size = at.max - at.min;
            size.dot(Vec3::new(size.y, size.z, size.x))
        };
        for place in std::mem::take(&mut self.places).into_iter().chain(differ) {
            let near = self.places.iter_mut().find(|near| {
                faces(&near.at.union(&place.at)) <= faces(&near.at) + faces(&place.at)
            });
            match near {
                Some(near) => {
                    near.at = near.at.union(&place.at);
                    near.glow = near.glow.max(place.glow);
                }
                None => self.places.push(place),
            }
        }
    }
}

/// What [`mend`] did.
pub(super) struct Mended {
    /// Probes baked.
    pub probes: u32,
    /// Where some of them have other light now: from the first place to the
    /// last in each brick.
    pub changed: Vec<[IVec3; 2]>,
}

/// Bakes the probes of `field` again that see some of `changes`, if they are
/// not so many that whole bricks take no longer, and see no place whose light
/// is not known yet: a brick bakes once more when it is. Otherwise `field`
/// stays as it is.
pub(super) fn mend(
    scene: &Scene,
    light: &Light,
    field: &mut Field,
    mut changes: Changes,
) -> Option<Mended> {
    let baking = Baking::new(scene, light);
    changes.place();
    for place in &mut changes.places {
        // What was on its sides is within it.
        place.at.min -= SURFACE_OFFSET;
        place.at.max += SURFACE_OFFSET;
    }
    let targets = changes.places.iter().map(|place| Target {
        at: place.at,
        reach: BRICK.max(glow_reach(place.glow)),
        worth: None,
    });
    // A level that comes in is too many places, which shows before its light
    // is followed.
    let mut through = Through::default();
    through.add(&baking, field, targets.collect())?;
    let rows = light.rows.as_chunks::<LIGHT_ROW>().0;
    let rows: Vec<_> = rows.iter().chain(&changes.lamps).collect();
    through.add(&baking, field, landing(&baking, &rows, &changes.places))?;
    let mut lights = Vec::new();
    for lamp in &changes.lamps {
        let (bright, all) = lit(&baking, lamp);
        through.add(&baking, field, bright)?;
        lights.extend(all);
    }
    let mut seen = Seen::default();
    let mut mending = seen.take(through.seeing(&baking, field))?;
    mending.extend(seen.take(lit_by(&baking, field, &lights, &seen))?);
    let look = |probe: &mut Mending| baking.look(&mut probe.probe, &mut probe.rays);
    parallel(&mut mending, look);
    let unbaked = field.unbaked();
    if light.bounces > 1 && !unbaked.is_empty() {
        let dark = |at: &Vec3| unbaked.contains(&light.lattice.brick(*at));
        let unlit = |probe: &Mending| probe.rays.iter().filter_map(Ray::met).filter(dark).count();
        if mending
            .iter()
            .any(|probe| unlit(probe) as f32 > UNLIT * RAYS as f32)
        {
            return None;
        }
    }
    let before = field.clone();
    for probe in &mut mending {
        probe.changed = field.look_at(&probe.probe);
    }
    let last = light.bounces.max(1) as usize - 1;
    for bounce in 0..=last {
        if bounce > 0 {
            let lights = moved(&baking.light.lattice, field, &mending);
            let Some(mut more) = seen.take(lit_by(&baking, field, &lights, &seen)) else {
                *field = before;
                return None;
            };
            parallel(&mut more, look);
            mending.append(&mut more);
            let field = &*field;
            parallel(&mut mending, |Mending { probe, rays, .. }| {
                baking.bounce(probe, rays, bounce, |brick| field.source(brick));
            });
        }
        for Mending { probe, moved, .. } in &mut mending {
            *moved = if probe.valid {
                field.put(probe.place, bounce, probe.sh)
            } else {
                0.0
            };
        }
    }
    let mut changed: BTreeMap<[i32; 3], [IVec3; 2]> = BTreeMap::new();
    for probe in mending
        .iter()
        .filter(|probe| probe.changed || probe.moved > 0.0)
    {
        let place = probe.probe.place;
        let brick = within(place).0.to_array();
        let [low, high] = changed.entry(brick).or_insert([place; 2]);
        (*low, *high) = (low.min(place), high.max(place));
    }
    Some(Mended {
        probes: mending.len() as u32,
        changed: changed.into_values().collect(),
    })
}

/// A probe that bakes again.
struct Mending {
    probe: Probe,
    rays: Vec<Ray>,
    /// By how much the last bounce changed its irradiance.
    moved: f32,
    /// It came out of geometry or into it, or has other walls beside it.
    changed: bool,
}

impl Mending {
    fn at(place: IVec3) -> Self {
        Self {
            probe: Probe::at(place),
            rays: vec![Ray::NONE; RAYS as usize],
            moved: 0.0,
            changed: false,
        }
    }
}

/// The probes that bake again.
#[derive(Default)]
struct Seen {
    /// A bit for each of a brick's.
    bricks: HashMap<IVec3, [u64; PROBES / 64]>,
    count: usize,
}

impl Seen {
    /// Those of `places` that were not among them, and are now; `None` if that
    /// makes more than [`MOST`], before any has its rays.
    fn take(&mut self, mut places: Vec<IVec3>) -> Option<Vec<Mending>> {
        places.retain(|place| {
            let (brick, index) = within(*place);
            let word = &mut self.bricks.entry(brick).or_default()[index / 64];
            let had = *word;
            *word |= 1 << (index % 64);
            *word != had
        });
        self.count += places.len();
        (self.count <= MOST).then(|| places.into_iter().map(Mending::at).collect())
    }

    fn of(&self, brick: IVec3) -> [u64; PROBES / 64] {
        self.bricks.get(&brick).copied().unwrap_or_default()
    }
}

/// How much irradiance is worth another bake to a probe that has `level`: a
/// fiftieth of that, and in the dark a fifth of the faintest that counts.
fn worthwhile(level: f32) -> f32 {
    (level / 50.0).max(FAINTEST / 5.0)
}

/// Somewhere a probe's ray may find other light than it did.
struct Target {
    at: Aabb,
    /// From how far off.
    reach: f32,
    /// The irradiance a probe has of what changed there for each ray that ends
    /// there; `None` where a ray may end that went on, or go on.
    worth: Option<f32>,
}

/// A probe's ray through a target.
struct Crossing {
    place: IVec3,
    /// Which of the probe's rays, or after those the axis along which it looks
    /// for walls beside it.
    ray: u32,
    target: u32,
    /// How far off it gets into the target, and out.
    entry: f32,
    exit: f32,
}

/// The rays of probes that go through some targets.
#[derive(Default)]
struct Through {
    targets: Vec<Target>,
    crossings: Vec<Crossing>,
}

impl Through {
    /// `None` if there are too many to follow.
    fn add(&mut self, baking: &Baking, field: &Field, targets: Vec<Target>) -> Option<()> {
        let lattice = &baking.light.lattice;
        let ways = baking.directions.iter().chain(&Vec3::AXES);
        // One farther than this in geometry has no light, and gets none.
        let deep = f32::from(RINGS + 1) * lattice.spacing;
        for target in targets {
            let number = self.targets.len() as u32;
            for (ray, way) in (0..).zip(ways.clone()) {
                let reach = match (ray < RAYS, target.worth) {
                    (true, _) => target.reach,
                    (false, None) => lattice.spacing,
                    (false, Some(_)) => continue,
                };
                let mut last: Option<(IVec3, Option<&Brick>)> = None;
                behind(lattice, &target.at, *way, reach, |place, entry, exit| {
                    let (brick, index) = within(place);
                    let held = match last {
                        Some((at, held)) if at == brick => held,
                        _ => {
                            last = Some((brick, field.brick(brick)));
                            field.brick(brick)
                        }
                    };
                    let near = target.worth.is_none() && entry <= deep;
                    if held.is_some_and(|held| held.is_open(index) || near) {
                        self.crossings.push(Crossing {
                            place,
                            ray,
                            target: number,
                            entry,
                            exit,
                        });
                    }
                    (self.crossings.len() < CROSSINGS).then_some(())
                })?;
            }
            self.targets.push(target);
        }
        Some(())
    }

    /// The probes with a ray that finds something else at one of the targets.
    fn seeing(mut self, baking: &Baking, field: &Field) -> Vec<IVec3> {
        (self.crossings).sort_unstable_by_key(|crossing| (crossing.place.to_array(), crossing.ray));
        let mut probes: Vec<_> = (self.crossings.chunk_by(|a, b| a.place == b.place))
            .map(|crossings| (crossings, false))
            .collect();
        parallel(&mut probes, |(crossings, sees)| {
            let place = crossings[0].place;
            let (brick, index) = within(place);
            let level = field.brick(brick).map_or(0.0, |held| held.level(index));
            let mut gains = 0.0;
            *sees = (crossings.chunk_by(|a, b| a.ray == b.ray)).any(|crossings| {
                gains += self.gains(baking, crossings);
                gains >= worthwhile(level)
            });
        });
        let seeing = probes.iter().filter(|(_, sees)| *sees);
        seeing.map(|(crossings, _)| crossings[0].place).collect()
    }

    /// The irradiance worth another bake that a probe's ray finds changed,
    /// given where it goes through targets.
    fn gains(&self, baking: &Baking, crossings: &[Crossing]) -> f32 {
        let Some(way) = baking.directions.get(crossings[0].ray as usize) else {
            // There is another wall beside the probe, or no longer.
            return f32::INFINITY;
        };
        let worth = |crossing: &Crossing| self.targets[crossing.target as usize].worth;
        let (lands, others): (Vec<&Crossing>, Vec<&Crossing>) = crossings
            .iter()
            .partition(|crossing| worth(crossing).is_some());
        let other = others
            .iter()
            .map(|crossing| crossing.entry)
            .reduce(f32::min);
        let far = lands.iter().map(|crossing| crossing.exit).reduce(f32::max);
        let limit = other.unwrap_or(0.0).max(far.unwrap_or(0.0));
        let origin = baking.light.lattice.position(crossings[0].place);
        let met = (baking.scene).trace(origin, *way, limit, far.is_none());
        let met = met.map_or(f32::INFINITY, |hit| hit.distance);
        if other.is_some_and(|other| met >= other) {
            return f32::INFINITY;
        }
        lands
            .iter()
            .filter(|crossing| (crossing.entry..=crossing.exit).contains(&met))
            .filter_map(|crossing| worth(crossing))
            .fold(0.0, f32::max)
    }
}

/// Goes through the places from which a ray along `way` crosses `at` within
/// `reach`, each with how far off the ray gets in and out, as long as `found`
/// answers for them.
fn behind(
    lattice: &Lattice,
    at: &Aabb,
    way: Vec3,
    reach: f32,
    mut found: impl FnMut(IVec3, f32, f32) -> Option<()>,
) -> Option<()> {
    let main = way.abs().max_position();
    let (u, v) = ((main + 1) % 3, (main + 2) % 3);
    let first = lattice.from.as_dvec3() + f64::from(lattice.offset());
    let spacing = f64::from(lattice.spacing);
    let places = |axis: usize, low: f32, high: f32| {
        let place = |at: f32| (f64::from(at) - first[axis]) / spacing;
        place(low).ceil() as i32..=place(high).floor() as i32
    };
    // From a place along an axis on, when the ray is between the box's sides.
    let between = |axis: usize, place: i32| {
        let from = (first[axis] + f64::from(place) * spacing) as f32;
        let [low, high] = [at.min[axis] - from, at.max[axis] - from];
        if way[axis] == 0.0 {
            let within = low <= 0.0 && high >= 0.0;
            return [if within { 0.0 } else { f32::INFINITY }, f32::INFINITY];
        }
        let (a, b) = (low / way[axis], high / way[axis]);
        [a.min(b), a.max(b)]
    };
    let back = way[main] * reach;
    for k in places(
        main,
        at.min[main] - back.max(0.0),
        at.max[main] - back.min(0.0),
    ) {
        let [entry, exit] = between(main, k);
        let (entry, exit) = (entry.max(0.0), exit.min(reach));
        if entry > exit {
            continue;
        }
        let span = |axis: usize| {
            let (a, b) = (way[axis] * entry, way[axis] * exit);
            places(axis, at.min[axis] - a.max(b), at.max[axis] - a.min(b))
        };
        for i in span(u) {
            let [in_u, out_u] = between(u, i);
            for j in span(v) {
                let [in_v, out_v] = between(v, j);
                let (entry, exit) = (entry.max(in_u).max(in_v), exit.min(out_u).min(out_v));
                if entry > exit {
                    continue;
                }
                let mut place = IVec3::ZERO;
                (place[main], place[u], place[v]) = (k, i, j);
                found(place, entry, exit)?;
            }
        }
    }
    Some(())
}

/// Where light lands on a surface.
struct Patch {
    at: Vec3,
    /// Half its width.
    wide: f32,
    normal: Vec3,
    /// The luminance it gives off again.
    radiance: f32,
}

impl Patch {
    /// Where `hit` is at `at`, and what lands there of a light's `row`, if any
    /// does.
    fn of(row: &[f32; LIGHT_ROW], horizon: f32, at: Vec3, hit: &Hit, wide: f32) -> Option<Self> {
        let (toward, _, light) = arriving(row, horizon, at)?;
        let facing = hit.normal.dot(toward);
        let (facing, normal) = if hit.two_sided && facing < 0.0 {
            (-facing, -hit.normal)
        } else {
            (facing, hit.normal)
        };
        let radiance = luminance_of(hit.albedo * light) * facing / PI;
        (radiance > 0.0).then_some(Self {
            at,
            wide: wide + SURFACE_OFFSET,
            normal,
            radiance,
        })
    }
}

/// `patches` as targets, those near each other as one.
fn together(patches: &[Patch], spacing: f32) -> Vec<Target> {
    let mut targets: BTreeMap<[i32; 3], (Aabb, f32)> = BTreeMap::new();
    for Patch {
        at, wide, radiance, ..
    } in patches
    {
        let cell = (at / spacing.max(wide * 2.0)).floor().as_ivec3().to_array();
        let (bounds, most) = targets.entry(cell).or_insert((Aabb::EMPTY, 0.0));
        bounds.include(at - wide);
        bounds.include(at + wide);
        *most = most.max(*radiance);
    }
    let target = |(at, radiance)| Target {
        at,
        reach: BRICK,
        worth: Some(radiance * RAY),
    };
    targets.into_values().map(target).collect()
}

/// Where the light of `rows` lands that goes past `places`, or went.
fn landing(baking: &Baking, rows: &[&[f32; LIGHT_ROW]], places: &[Place]) -> Vec<Target> {
    let near = |row: &[f32; LIGHT_ROW], at: &Aabb| {
        let lamp = Vec3::from_slice(&row[4..7]);
        let off = lamp.distance(lamp.clamp(at.min, at.max));
        match row[3] as u32 {
            2 => true,
            3 | 4 => row[7] <= 0.0 || off < row[7],
            _ => false,
        }
    };
    let mut beams: Vec<_> = (rows.iter())
        .flat_map(|row| {
            let places = places.iter().filter(|place| near(row, &place.at));
            places.map(|place| (*row, place.at, Vec::new()))
        })
        .collect();
    parallel(&mut beams, |(row, at, patches)| {
        *patches = past(baking, row, at)
    });
    let spacing = baking.light.lattice.spacing;
    let beams = beams.iter();
    beams
        .flat_map(|(.., patches)| together(patches, spacing))
        .filter(|target| target.worth.is_some_and(|worth| worth >= FAINTEST / 5.0))
        .collect()
}

/// Where the light of `row` lands that goes past `at`.
fn past(baking: &Baking, row: &[f32; LIGHT_ROW], at: &Aabb) -> Vec<Patch> {
    let sun = row[3] as u32 == 2;
    let lamp = Vec3::from_slice(&row[4..7]);
    let along = Vec3::from_slice(&row[8..11]).normalize_or_zero();
    let size = at.max - at.min;
    let mut patches = Vec::new();
    let mut follow = |through: Vec3, step: f32| {
        let far = through.distance(lamp);
        let (from, way, between) = if sun {
            (through, -along, baking.horizon)
        } else {
            (lamp, (through - lamp) / far, far)
        };
        if baking.scene.trace(from, way, between, true).is_some() {
            return;
        }
        let way = if sun { along } else { way };
        let sides = (at.min - through) / way;
        let out = sides.max((at.max - through) / way);
        // Along an axis it does not move on it stays between the sides.
        let exit = Vec3::select(out.is_nan_mask(), Vec3::INFINITY, out).min_element();
        let from = through + way * exit.max(0.0);
        let Some(hit) = baking.scene.trace(from, way, baking.horizon, false) else {
            return;
        };
        let on = from + way * hit.distance;
        let spread = if sun { 1.0 } else { on.distance(lamp) / far };
        patches.extend(Patch::of(
            row,
            baking.horizon,
            on,
            &hit,
            step * spread / 2.0,
        ));
    };
    let mut inside = true;
    for axis in 0..3 {
        // The side the light comes to.
        let side = if sun {
            along[axis]
        } else {
            (at.min[axis] - lamp[axis]).max(0.0) + (at.max[axis] - lamp[axis]).min(0.0)
        };
        if side == 0.0 {
            continue;
        }
        inside = false;
        let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
        let [across, down] = [u, v].map(|axis| (size[axis] / STEP).ceil().clamp(1.0, STEPS));
        let step = (size[u] / across).max(size[v] / down);
        for i in 0..across as u32 {
            for j in 0..down as u32 {
                let mut through = if side > 0.0 { at.min } else { at.max };
                through[u] = at.min[u] + size[u] * (i as f32 + 0.5) / across;
                through[v] = at.min[v] + size[v] * (j as f32 + 0.5) / down;
                follow(through, step);
            }
        }
    }
    if inside {
        // The lamp is in it.
        let step = (4.0 * PI / WAYS as f32).sqrt() * SURFACE_OFFSET;
        for way in fibonacci(WAYS) {
            follow(lamp + way * SURFACE_OFFSET, step);
        }
    }
    patches
}

/// Light on a surface, as a probe has some of it.
struct Lit {
    at: Vec3,
    /// Which way it goes from there; none for every way.
    normal: Vec3,
    /// The irradiance it gives a surface facing it a metre off.
    strength: f32,
}

/// What a lamp's row lights: where it is so bright that each ray counts, and
/// all of it.
fn lit(baking: &Baking, row: &[f32; LIGHT_ROW]) -> (Vec<Target>, Vec<Lit>) {
    let lamp = Vec3::from_slice(&row[4..7]);
    let (axis, edge) = if row[3] as u32 == 4 {
        let axis = Vec3::from_slice(&row[8..11]).normalize_or(Vec3::Y);
        (axis, row[12].min(row[13]).clamp(-1.0, 1.0))
    } else {
        (Vec3::Y, -1.0)
    };
    let turn = Quat::from_rotation_arc(Vec3::Y, axis);
    let limit = if row[7] > 0.0 { row[7] } else { baking.horizon };
    // The solid angle of each way.
    let share = 2.0 * PI * (1.0 - edge) / WAYS as f32;
    let mut patches: Vec<(Vec3, Option<Patch>)> = (fibonacci(WAYS).into_iter())
        .map(|way| {
            // Those of the sphere, drawn together into the cone.
            let up = 1.0 - (1.0 - way.y) * (1.0 - edge) / 2.0;
            let around = way.with_y(0.0).normalize_or_zero() * (1.0 - up * up).max(0.0).sqrt();
            (turn * around.with_y(up), None)
        })
        .collect();
    parallel(&mut patches, |(way, patch)| {
        *patch = baking
            .scene
            .trace(lamp, *way, limit, false)
            .and_then(|hit| {
                let wide = hit.distance * share.sqrt() / 2.0;
                let on = lamp + *way * hit.distance;
                Patch::of(row, baking.horizon, on, &hit, wide)
            });
    });
    let patches: Vec<Patch> = (patches.into_iter())
        .filter_map(|(_, patch)| patch)
        .collect();
    let lights = (patches.iter()).map(|patch| {
        let from = lamp - patch.at;
        let slant = patch.normal.dot(from.normalize_or_zero()).max(0.1);
        Lit {
            at: patch.at + patch.normal * SURFACE_OFFSET,
            normal: patch.normal,
            strength: patch.radiance * from.length_squared() * share / slant,
        }
    });
    let lights = lights.collect();
    let bright = |target: &Target| target.worth.is_some_and(|worth| worth >= BRIGHT);
    let mut targets = together(&patches, baking.light.lattice.spacing);
    targets.retain(bright);
    (targets, lights)
}

/// What the surfaces beside probes whose light moved give on of that: from
/// where the probes are, of those near each other from one.
fn moved(lattice: &Lattice, field: &Field, mending: &[Mending]) -> Vec<Lit> {
    let area = lattice.spacing * lattice.spacing;
    let lights: Vec<(IVec3, f32)> = (mending.iter())
        .filter(|probe| probe.moved > 0.0)
        .map(
            |Mending {
                 probe, rays, moved, ..
             }| {
                let walls = field.walls_beside(probe.place) as f32 * area;
                (probe.place, Ray::reflectance(rays) * moved * walls)
            },
        )
        .filter(|(_, strength)| *strength > 0.0)
        .collect();
    let mut wide = 1;
    loop {
        let mut some: BTreeMap<[i32; 3], (IVec3, f32, f32)> = BTreeMap::new();
        for (place, strength) in &lights {
            let around = place.div_euclid(IVec3::splat(wide)).to_array();
            let (at, most, all) = some.entry(around).or_insert((*place, 0.0, 0.0));
            *all += strength;
            if *strength > *most {
                (*at, *most) = (*place, *strength);
            }
        }
        if some.len() <= WAYS as usize {
            let light = |(place, _, strength)| Lit {
                at: lattice.position(place),
                normal: Vec3::ZERO,
                strength,
            };
            return some.into_values().map(light).collect();
        }
        wide *= 2;
    }
}

/// The probes with light of their own, but for those `seen`, to which `lights`
/// give enough to bake them again.
fn lit_by(baking: &Baking, field: &Field, lights: &[Lit], seen: &Seen) -> Vec<IVec3> {
    let lattice = &baking.light.lattice;
    // Nothing is nearer than this to a light.
    let nearest = (lattice.spacing / 4.0).powi(2);
    let mut bricks: Vec<(IVec3, &Brick, Vec<IVec3>)> = (field.bricks())
        .filter(|(brick, _)| {
            let low = lattice.position(*brick * super::bake::SIDE);
            let high = lattice.position(*brick * super::bake::SIDE + super::bake::SIDE - 1);
            let most = lights.iter().map(|light| {
                let off = light.at.distance_squared(light.at.clamp(low, high));
                light.strength / off.max(nearest)
            });
            most.sum::<f32>() >= worthwhile(0.0)
        })
        .map(|(brick, held)| (brick, held, Vec::new()))
        .collect();
    parallel(&mut bricks, |(brick, held, found)| {
        let known = seen.of(*brick);
        // How much there is of the lights up to each.
        let mut upto = Vec::with_capacity(lights.len());
        for (index, place) in places_of(*brick).enumerate() {
            if !held.is_open(index) || known[index / 64] >> (index % 64) & 1 == 1 {
                continue;
            }
            let at = lattice.position(place);
            let mut all = 0.0;
            upto.clear();
            upto.extend(lights.iter().map(|light| {
                let way = at - light.at;
                let off = way.length_squared().max(nearest);
                let facing = if light.normal == Vec3::ZERO {
                    0.5
                } else {
                    light.normal.dot(way).max(0.0) / off.sqrt()
                };
                all += light.strength * facing / off;
                all
            }));
            let least = worthwhile(held.level(index));
            if all >= least && sees(baking.scene, at, lights, &upto, all, least) {
                found.push(place);
            }
        }
    });
    let found = bricks.into_iter().flat_map(|(.., found)| found);
    found.collect()
}

/// Whether as many of `lights` are in sight from `at` as to give `least` of
/// `all` there is of them: looked for among so many, evenly by what they give,
/// `upto` each.
fn sees(scene: &Scene, at: Vec3, lights: &[Lit], upto: &[f32], all: f32, least: f32) -> bool {
    let looks = (4.0 * all / least).clamp(LOOKS[0], LOOKS[1]).floor();
    let enough = (looks * least / all).ceil().max(1.0) as u32;
    let mut seen = 0;
    for look in 0..looks as u32 {
        if seen + (looks as u32 - look) < enough {
            return false;
        }
        let wanted = all * (look as f32 + 0.5) / looks;
        let light = &lights[upto
            .partition_point(|upto| *upto < wanted)
            .min(lights.len() - 1)];
        let way = light.at - at;
        let far = way.length();
        if far <= SURFACE_OFFSET || scene.trace(at, way / far, far, true).is_none() {
            seen += 1;
            if seen >= enough {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use glam::Mat4;

    use super::super::bake::{bake_bricks, cells};
    use super::super::trace::{MeshTree, Placed, Sky, Solid};
    use super::*;
    use crate::tables::Look;

    const LATTICE: Lattice = Lattice {
        spacing: 1.0,
        from: IVec3::ZERO,
    };

    /// Blocks of stone, from a corner to the one across.
    #[derive(Clone)]
    struct House(Vec<[Vec3; 2]>);

    const LOW: Vec3 = Vec3::new(-7.3, 0.7, 0.7);
    const HIGH: Vec3 = Vec3::new(7.4, 4.7, 7.3);

    impl House {
        /// Two rooms, 6.6 by 3 by 5.6 metres each, side by side along x, with
        /// walls half a metre thick.
        fn new() -> Self {
            let slab = |axis: usize, from: f32| {
                let (mut min, mut max) = (LOW, HIGH);
                (min[axis], max[axis]) = (from, from + 0.5);
                [min, max]
            };
            let ends =
                (0..3).flat_map(|axis| [slab(axis, LOW[axis]), slab(axis, HIGH[axis] - 0.5)]);
            Self(ends.chain([slab(0, -0.2)]).collect())
        }

        /// Without what is `wide` about `at`.
        fn cut(&mut self, at: Vec3, wide: f32) {
            let [min, max] = [at - wide / 2.0, at + wide / 2.0];
            let mut left = Vec::new();
            for [mut low, mut high] in std::mem::take(&mut self.0) {
                if !(low.cmplt(max).all() && high.cmpgt(min).all()) {
                    left.push([low, high]);
                    continue;
                }
                for axis in 0..3 {
                    if low[axis] < min[axis] {
                        let mut end = high;
                        end[axis] = min[axis];
                        left.push([low, end]);
                        low[axis] = min[axis];
                    }
                    if high[axis] > max[axis] {
                        let mut start = low;
                        start[axis] = max[axis];
                        left.push([start, high]);
                        high[axis] = max[axis];
                    }
                }
            }
            self.0 = left;
        }

        fn scene(&self) -> Scene {
            Scene::new([self.solid(0.0)].into_iter())
        }

        /// All of it, if it glows.
        fn solid(&self, glow: f32) -> (Solid, Placed) {
            let faces = self.0.iter().flat_map(|[low, high]| {
                (0..6).flat_map(move |face| {
                    let (axis, far) = (face / 2, face % 2 == 1);
                    let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
                    let corner = |a: bool, b: bool| {
                        let mut at = if far { *high } else { *low };
                        at[u] = if a { high[u] } else { low[u] };
                        at[v] = if b { high[v] } else { low[v] };
                        at
                    };
                    let mut round = [(false, false), (true, false), (true, true), (false, true)]
                        .map(|(a, b)| corner(a, b));
                    if !far {
                        round.reverse();
                    }
                    let [a, b, c, d] = round;
                    [[a, b, c], [a, c, d]]
                })
            });
            let look = Look {
                albedo: Vec3::new(0.7, 0.6, 0.5),
                emission: Vec3::splat(glow),
            };
            let placed = Placed {
                model: Mat4::IDENTITY,
                two_sided: false,
            };
            let tree = Arc::new(MeshTree::over(faces).expect("faces"));
            (Solid::Mesh(tree, look), placed)
        }
    }

    fn lamp(at: Vec3, light: f32, range: f32) -> [f32; LIGHT_ROW] {
        let mut row = [0.0; LIGHT_ROW];
        row[..4].copy_from_slice(&[light, light * 0.8, light * 0.5, 3.0]);
        row[4..7].copy_from_slice(&at.to_array());
        (row[7], row[11]) = (range, 2.0);
        row
    }

    /// The same as a cone of 60 degrees along `way`.
    fn spot(at: Vec3, light: f32, range: f32, way: Vec3) -> [f32; LIGHT_ROW] {
        let mut row = lamp(at, light, range);
        row[3] = 4.0;
        row[8..11].copy_from_slice(&way.normalize().to_array());
        row[12..14].copy_from_slice(&[0.866, 0.95]);
        row
    }

    fn sun(way: Vec3, light: f32) -> [f32; LIGHT_ROW] {
        let mut row = [0.0; LIGHT_ROW];
        row[..4].copy_from_slice(&[light, light, light, 2.0]);
        row[8..11].copy_from_slice(&way.to_array());
        row
    }

    fn light(rows: &[f32], bounces: u32) -> Light<'_> {
        Light {
            lattice: LATTICE,
            bounces,
            rows,
            sky: &Sky::NONE,
            opens: false,
        }
    }

    fn baked(scene: &Scene, light: &Light, bricks: [IVec3; 2]) -> Field {
        let mut field = Field::default();
        let bricks: Vec<IVec3> = cells(bricks).collect();
        let kept: Vec<_> = bricks.iter().map(|brick| (*brick, false)).collect();
        field.keep(&kept);
        let baked = bake_bricks(scene, light, &field, &bricks);
        field.settle(bricks.into_iter().zip(baked).collect(), Vec::new(), false);
        field
    }

    /// How far the probes of a field are from those of `other`, as a share of
    /// all their light, and how many by more than a tenth and a hundredth.
    fn apart(field: &Field, other: &Field) -> (f32, usize) {
        let (mut off, mut all, mut many) = (0.0, 0.0, 0);
        for (place, held) in field.bricks() {
            let other = other.brick(place).expect("the same bricks");
            for index in 0..PROBES {
                let [here, there] =
                    [held, other].map(|held| f32::from(held.is_open(index)) * held.level(index));
                (off, all) = (off + (here - there).abs(), all + there);
                many += usize::from((here - there).abs() > 0.01 + there / 10.0);
            }
        }
        (off / all, many)
    }

    enum Event {
        Hole(Vec3, f32),
        On([f32; LIGHT_ROW]),
        Out(usize),
        /// A lamp by its number has this share of its light.
        Dimmed(usize, f32),
    }

    /// One change after another, each baked by the probes that see it alone,
    /// leaves the light that a bake of all from scratch has, whatever the
    /// bounces: it does not drift.
    #[test]
    fn what_changes_leaves_the_light_that_a_bake_from_scratch_has() {
        let events = || {
            [
                Event::Hole(Vec3::new(0.05, 2.5, 3.0), 0.55),
                Event::On(lamp(Vec3::new(4.0, 1.8, 5.0), 2.4, 5.8)),
                // The sun comes in, and on into the other room.
                Event::Hole(Vec3::new(4.2, 4.45, 3.2), 0.9),
                Event::Hole(Vec3::new(0.05, 2.0, 5.0), 1.2),
                Event::Out(2),
                Event::On(spot(
                    Vec3::new(1.5, 3.9, 3.0),
                    16.0,
                    10.0,
                    Vec3::new(1.0, -1.0, 0.5),
                )),
                Event::Dimmed(1, 0.4),
                Event::Hole(Vec3::new(-3.0, 0.95, 4.0), 0.6),
                Event::Out(1),
                Event::Out(1),
            ]
        };
        for bounces in [1, 3] {
            let mut rows = vec![
                sun(Vec3::new(-0.6, -1.0, 0.2), 3.0),
                lamp(Vec3::new(-3.0, 3.2, 3.0), 6.0, 14.0),
            ];
            let mut house = House::new();
            let rooms = [IVec3::NEG_X, IVec3::ZERO];
            let mut field = baked(&house.scene(), &light(rows.as_flattened(), bounces), rooms);
            for (number, event) in events().into_iter().enumerate() {
                let mut changes = Changes::default();
                match event {
                    Event::Hole(at, wide) => {
                        house.cut(at, wide);
                        let [min, max] = [at - wide / 2.0, at + wide / 2.0];
                        let at = Aabb { min, max };
                        changes.places.push(Place { at, glow: 0.0 });
                    }
                    Event::On(row) => {
                        rows.push(row);
                        changes.lamps.push(row);
                    }
                    Event::Out(lamp) => changes.lamps.push(rows.remove(lamp)),
                    Event::Dimmed(lamp, share) => {
                        let mut less = rows[lamp];
                        less[..3].iter_mut().for_each(|c| *c *= 1.0 - share);
                        changes.lamps.push(less);
                        rows[lamp][..3].iter_mut().for_each(|c| *c *= share);
                    }
                }
                // Little light comes through the first hole, and none by the
                // one in the floor.
                let small = matches!(number, 0 | 7);
                let scene = house.scene();
                let light = light(rows.as_flattened(), bounces);
                let anew = baked(&scene, &light, rooms);
                let (before, _) = apart(&field, &anew);
                let mended = mend(&scene, &light, &mut field, changes).expect("few");
                let probes = mended.probes;
                field.settle(Vec::new(), mended.changed, false);
                let (after, many) = apart(&field, &anew);
                let what = format!("{bounces} bounces, change {number}: {probes} probes");
                assert!(before > 5e-4 && after < 2e-3, "{what}, {before} to {after}");
                assert!(many <= 1 && (!small || probes < 100), "{what}, {many}");
            }
        }
    }

    /// What sees a place that has no light yet is left to whole bricks, which
    /// bake once more when it has.
    #[test]
    fn a_hole_into_a_room_without_light_yet_is_not_mended() {
        let rows = [lamp(Vec3::new(-3.0, 3.2, 3.0), 6.0, 14.0)];
        let light = light(rows.as_flattened(), 2);
        let mut house = House::new();
        let mut field = Field::default();
        field.keep(&[(IVec3::NEG_X, true), (IVec3::ZERO, true)]);
        let one = bake_bricks(&house.scene(), &light, &field, &[IVec3::NEG_X]);
        field.settle(
            [IVec3::NEG_X].into_iter().zip(one).collect(),
            Vec::new(),
            false,
        );
        for (x, outside) in [(LOW.x + 0.25, true), (0.05, false)] {
            let at = Vec3::new(x, 2.0, 4.0);
            house.cut(at, 1.2);
            let mut changes = Changes::default();
            changes.places.push(Place {
                at: Aabb {
                    min: at - 0.6,
                    max: at + 0.6,
                },
                glow: 0.0,
            });
            let mended = mend(&house.scene(), &light, &mut field, changes);
            assert_eq!(mended.is_some(), outside, "at {x}");
        }
    }

    /// Few probes see a plate that begins to glow on the floor of a dark hall,
    /// where the bricks end, and all of its 24,576 what that lights: with a
    /// bounce it is left to whole bricks, and no probe has any of it.
    #[test]
    fn a_bounce_that_reaches_too_many_leaves_the_light_as_it_was() {
        let block = |low: [f32; 3], high: [f32; 3]| House(vec![[low.into(), high.into()]]);
        let floor = block([-16.0, -0.5, -16.0], [16.0, 0.0, 16.0]);
        let plate = block([0.0, 0.0, 0.0], [1.0, 0.1, 1.0]);
        let [min, max] = plate.0[0];
        let at = Aabb { min, max };
        let glows = Scene::new([floor.solid(0.0), plate.solid(64.0)].into_iter());
        let hall = [IVec3::new(-2, 0, -2), IVec3::new(1, 2, 1)];
        for (bounces, few) in [(1, true), (2, false)] {
            let light = light(&[], bounces);
            let mut field = baked(&floor.scene(), &light, hall);
            let before = field.clone();
            let changes = Changes {
                places: vec![Place { at, glow: 64.0 }],
                ..Changes::default()
            };
            let mended = mend(&glows, &light, &mut field, changes);
            let probes = mended.map(|mended| mended.probes);
            assert_eq!(probes.is_some(), few, "{bounces} bounces: {probes:?}");
            assert!(probes.is_none_or(|probes| probes < 2000), "{probes:?}");
            let same = |(place, held)| before.brick(place) == Some(held);
            assert_eq!(field.bricks().all(same), !few, "{bounces} bounces");
        }
    }

    /// The places behind a box are those from which a ray goes through it.
    #[test]
    fn the_places_behind_a_box_are_those_whose_ray_crosses_it() {
        let lattice = Lattice {
            spacing: 0.75,
            from: IVec3::new(5, -3, 1000),
        };
        let from = lattice.position(IVec3::ZERO);
        let boxes = [
            (Vec3::new(0.3, -0.2, 0.1), Vec3::new(0.35, 0.3, 0.9)),
            (Vec3::new(-2.0, 1.0, 0.0), Vec3::new(2.1, 2.2, 0.8)),
        ];
        let ways = fibonacci(24)
            .into_iter()
            .chain(Vec3::AXES)
            .chain([Vec3::NEG_Y]);
        const STEP: f32 = 0.0201;
        let mut some = 0;
        for ((min, max), way) in boxes
            .iter()
            .flat_map(|at| ways.clone().map(move |way| (at, way)))
        {
            let at = Aabb {
                min: from + *min,
                max: from + *max,
            };
            let mut found = HashMap::new();
            behind(&lattice, &at, way, 4.0, |place, entry, exit| {
                assert!(found.insert(place, (entry, exit)).is_none());
                Some(())
            });
            for place in cells([IVec3::splat(-8), IVec3::splat(9)]) {
                let origin = lattice.position(place);
                let crosses = |off: f32| {
                    let on = origin + way * off;
                    on.cmpge(at.min).all() && on.cmple(at.max).all()
                };
                let within: Vec<f32> = (0..=200)
                    .map(|step| step as f32 / 50.0)
                    .filter(|off| crosses(*off))
                    .collect();
                let held = found.remove(&place);
                let (Some(first), Some(last)) = (within.first(), within.last()) else {
                    // It may cross it between two of the steps.
                    assert!(
                        held.is_none_or(|(entry, exit)| exit - entry <= STEP),
                        "{held:?}"
                    );
                    continue;
                };
                some += 1;
                let (entry, exit) = held.expect("its ray crosses the box");
                assert!((entry - first).abs() <= STEP && (exit - last).abs() <= STEP);
            }
            assert!(found.is_empty(), "{way}: {found:?}");
        }
        assert!(some > 1000, "{some}");
    }

    /// What is cut again and again in one place is one place, and what is
    /// apart from it another. They move with the scene.
    #[test]
    fn places_that_overlap_are_one() {
        let place = |x: f32, glow: f32| Place {
            at: Aabb {
                min: Vec3::new(x, 0.0, 0.0),
                max: Vec3::new(x + 1.0, 1.0, 1.0),
            },
            glow,
        };
        let mut changes = Changes {
            places: vec![
                place(0.0, 0.0),
                place(9.0, 0.0),
                place(0.5, 3.0),
                place(0.0, 1.0),
            ],
            lamps: vec![lamp(Vec3::ZERO, 1.0, 1.0)],
            ..Changes::default()
        };
        changes.place();
        changes.shift(Vec3::X * 2.0);
        let [one, other] = changes.places[..] else {
            panic!("{:?}", changes.places);
        };
        assert_eq!((one.at.min.x, one.at.max.x, one.glow), (2.0, 3.5, 3.0));
        assert_eq!(other, place(11.0, 0.0));
        assert_eq!(changes.lamps, [lamp(Vec3::X * 2.0, 1.0, 1.0)]);
    }
}
