//! Cosmetic particles for `PresentationOp::Particle`, simulated on the
//! graphics card.
//!
//! The processor keeps the emitters and, per simulation step, says which
//! places particles are born into; the card moves every particle
//! (`particles.wgsl` `cs_step`) and lists, orders and lays out what each view
//! draws (`card.rs`), so nothing is read back and a particle costs the
//! processor nothing.
//!
//! Places come from one pool in blocks of [`BLOCK`]. Each emitter spawns
//! round and round into a segment, a run of blocks that holds as many as can
//! be alive at once; one whose rate or lifetime outgrows its segment goes on
//! in a new one, and the old one is given back when its last particle has
//! died. A segment's serial tells its particles from those of an earlier
//! holder of the blocks. A particle keeps the description it was born with
//! (`rows.rs`).
//!
//! Nothing here reads a clock: steps are queued only when the runtime passes
//! Engine update time to [`Particles::advance`], so a held simulation freezes
//! every burst. Every draw is of an emitter's seed and the particle's number,
//! so the same burst is the same on every run.
//!
//! How many are alive the processor knows but for those whose lifetimes were
//! drawn between the two ends of a range, which it takes to be spread evenly
//! (and but for those a collision killed): `max_particles` holds to that.
//!
//! A billboard visual's texture is a slot in the effects cache. Each emitter
//! and each description with living particles holds the slot its visual
//! resolved to. `texture_users` counts those holders per slot; a slot whose
//! count reaches zero is queued in `released` for the cache to drop, so
//! ownership ends with the last user and nothing is swept per frame.

mod card;
mod carry;
mod places;
mod ranges;
mod rows;
mod shapes;

use std::collections::{BTreeMap, VecDeque};
use std::ops::Range;
use std::sync::Arc;

use glam::Vec3;
use render_presentation::{ParticleAnchor, ParticleEmitterDescriptor, ParticleProjectionOp};

pub(crate) use card::{
    buffer, entry, layout, read_words, slot_entry, Air, Binding, Bucket, BucketPart, Card, Coming,
    ListView, Pipelines, SeenView, Surface, Waters, DRAW_BYTES, ROW_BYTES, SLOT, STORAGE,
    SURROUNDINGS,
};
pub use carry::LivingParticles;
pub(crate) use shapes::{picture as shape_picture, sprite as shape_sprite, ALL as SHAPES};

use places::{Most, Places};
use ranges::Ranges;
use rows::{longest, same_row, Place, Rows};

/// Places in a block (`particles.wgsl` `BLOCK`).
const BLOCK: u32 = 64;
/// The most blocks the pool holds: 524,288 particles, 42 MB. A software
/// adapter holds fewer: its processor moves them.
const MAX_BLOCKS: u32 = 8192;
const SOFTWARE_BLOCKS: u32 = 1024;
/// The longest a step moves particles by, in seconds, unless an advance
/// would take more than [`MAX_STEPS`] of them.
const MAX_STEP: f32 = 1.0 / 30.0;
const MAX_STEPS: u32 = 64;
/// Added to what a rate has made room for before it is cut to whole
/// particles: a rate that divides the time spawns on time.
const WHOLE: f64 = 1e-6;

/// Where an emitter came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum EmitterKey {
    /// A retained emitter's handle.
    Retained(u64),
    Burst(u64),
}

struct Emitter {
    descriptor: Arc<ParticleEmitterDescriptor>,
    /// The texture slot of the current visual (`None` for cubes).
    texture: Option<u32>,
    /// The share of a particle its rate has made room for.
    carry: f64,
    /// Particles born so far: the next one's number.
    born: u32,
    /// Where it stood in the world when it last spawned, while it spawns in
    /// every step; none for one over a list of places, which has no way of
    /// its own.
    trail: Option<Vec3>,
    /// What the next step gives birth to.
    spawns: Vec<Spawn>,
    /// The descriptions its living particles have; the last is the current
    /// one's while `described`.
    looks: Vec<Look>,
    described: bool,
    /// The last is the one it spawns into.
    segments: Vec<Segment>,
    cohorts: Cohorts,
}

/// Particles to be born in one step.
struct Spawn {
    /// Its segment's serial.
    segment: u32,
    row: u32,
    /// The first's place in the segment, how many, and the first's number.
    place: u32,
    count: u32,
    number: u32,
    /// When in the step the first is born, and the seconds between them.
    start: f32,
    interval: f32,
    /// Where the anchor stood at the step's start and stands at its end; with
    /// a list of places, how far from one of them.
    from: Vec3,
    to: Vec3,
    /// The list's first vector and how many places it has, 0 for none, and
    /// whether they are as large as their place says.
    places: [u32; 2],
    scaled: bool,
}

/// A description and the particles that have it.
struct Look {
    place: Place,
    descriptor: Arc<ParticleEmitterDescriptor>,
    texture: Option<u32>,
    /// When the first was born, and when the last will have died.
    first: f64,
    ends: f64,
    count: u32,
    /// Where they were born.
    low: Vec3,
    high: Vec3,
    most: Most,
}

struct Segment {
    serial: u32,
    blocks: Range<u32>,
    /// The next place to spawn into.
    next: u32,
    ends: f64,
}

impl Segment {
    fn places(&self) -> u32 {
        (self.blocks.end - self.blocks.start) * BLOCK
    }
}

/// Particles by when they were born.
#[derive(Default)]
struct Cohorts {
    cohorts: VecDeque<Cohort>,
    count: u32,
}

struct Cohort {
    born: f64,
    count: u32,
    lifetimes: [f32; 2],
}

impl Cohorts {
    fn add(&mut self, born: f64, count: u32, lifetimes: [f32; 2]) {
        self.count += count;
        self.cohorts.push_back(Cohort {
            born,
            count,
            lifetimes,
        });
    }

    /// Forget those whose longest-lived have died by `now`.
    fn forget(&mut self, now: f64) {
        while let Some(first) = self.cohorts.front() {
            let [low, high] = first.lifetimes;
            if first.born + f64::from(low.max(high)) > now {
                return;
            }
            self.count -= first.count;
            self.cohorts.pop_front();
        }
    }

    /// How many are alive at `now`.
    fn alive(&self, now: f64) -> u32 {
        let alive: f64 = (self.cohorts.iter())
            .map(|cohort| {
                let [a, b] = cohort.lifetimes.map(f64::from);
                let (low, high) = (a.min(b), a.max(b));
                let age = now - cohort.born;
                let share = if age < low {
                    1.0
                } else if age >= high {
                    0.0
                } else {
                    (high - age) / (high - low)
                };
                f64::from(cohort.count) * share
            })
            .sum();
        alive.round() as u32
    }
}

/// Why an op or a spawn did not fully happen. Rendering continues.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ParticleIssue {
    UnknownHandle,
    AnchorMissing,
    /// The emitter's own `max_particles` dropped this many.
    Dropped(u32),
    /// The pool had no room for this many.
    Full(u32),
}

/// A queued step: its seconds, whether a frame drew since the one before,
/// where in the words it is told, and its blocks.
struct Step {
    seconds: f32,
    follows_frame: bool,
    first: u32,
    blocks: u32,
    /// What every place in the world moves by before it.
    shift: Vec3,
}

#[derive(Default)]
pub(crate) struct Particles {
    emitters: BTreeMap<EmitterKey, Emitter>,
    next_burst: u64,
    next_serial: u32,
    /// Seconds advanced.
    clock: f64,
    blocks: Ranges,
    rows: Rows,
    /// Lists of places, by the product's number for each.
    places: BTreeMap<u64, Places>,
    steps: Vec<Step>,
    /// What the queued steps are told by (`particles.wgsl` `tables`).
    words: Vec<u32>,
    /// Another renderer's particles to put into the pool: the block they
    /// start at, and their words.
    adopted: Vec<(u32, Vec<u32>)>,
    /// A frame drew the particles where they are, or a step has moved them
    /// from there.
    frame_drew: bool,
    stepped: bool,
    /// What the next step moves every place in the world by.
    shift: Vec3,
    /// What the world's places have moved by since this renderer was made,
    /// and since the last frame's shadow maps were drawn.
    shifted: Vec3,
    pub unseen_shift: Vec3,
    /// How far the call being applied still moves the origin, by each of its
    /// shifts in turn: an entity's position is the one after them all.
    pub coming_shifts: VecDeque<Vec3>,
    /// Whether they moved between the last two frames drawn.
    pub moved: bool,
    /// Emitters and descriptions holding each texture slot.
    texture_users: Vec<u32>,
    /// Slots whose last holder left, for the cache to drop.
    released: Vec<u32>,
    software: bool,
    pub air: Air,
    pub card: Option<Card>,
    /// What the first card is to simulate with.
    pub coming: Option<Coming>,
}

fn hold(users: &mut Vec<u32>, slot: Option<u32>) {
    if let Some(slot) = slot {
        let index = slot as usize;
        if users.len() <= index {
            users.resize(index + 1, 0);
        }
        users[index] += 1;
    }
}

fn let_go(users: &mut [u32], released: &mut Vec<u32>, slot: Option<u32>) {
    if let Some(slot) = slot {
        let count = &mut users[slot as usize];
        *count -= 1;
        if *count == 0 {
            released.push(slot);
        }
    }
}

/// Resolves an entity-attached anchor: the entity's retained world position.
pub type EntityPositions<'a> = &'a dyn Fn(u64) -> Option<[f32; 3]>;

/// What a view may draw of an emitter: one description's particles.
pub(crate) struct Drawable<'a> {
    pub descriptor: &'a ParticleEmitterDescriptor,
    pub texture: Option<u32>,
    /// Its number among the descriptions.
    pub slot: u32,
    /// At most this many of them are alive.
    pub most: u32,
    /// None of them is outside these corners.
    pub low: Vec3,
    pub high: Vec3,
}

impl Particles {
    pub fn new(software: bool) -> Self {
        Self {
            software,
            ..Self::default()
        }
    }

    pub fn is_empty(&self) -> bool {
        !self.emitters.values().any(|emitter| {
            !emitter.segments.is_empty()
                || emitter.descriptor.visible && emitter.descriptor.rate_per_second > 0.0
        })
    }

    pub fn emitter_count(&self) -> usize {
        self.emitters
            .keys()
            .filter(|key| matches!(key, EmitterKey::Retained(_)))
            .count()
    }

    /// How many are alive, as the processor knows it.
    pub fn alive(&self) -> usize {
        (self.emitters.values())
            .map(|emitter| emitter.cohorts.alive(self.clock) as usize)
            .sum()
    }

    /// Whether an emitter or a living particle holds this texture slot.
    pub fn holds_texture(&self, slot: u32) -> bool {
        self.texture_users
            .get(slot as usize)
            .is_some_and(|count| *count > 0)
    }

    /// A frame whose next one may measure motion draws the particles where
    /// the steps queued so far leave them.
    pub fn drawn(&mut self) {
        self.moved = std::mem::take(&mut self.stepped);
        self.frame_drew = true;
    }

    /// Texture slots whose last holder has left since the previous call.
    pub fn take_released_textures(&mut self) -> Vec<u32> {
        std::mem::take(&mut self.released)
    }

    /// The living particles by description, in the order they are listed.
    pub fn drawables(&self) -> impl Iterator<Item = Drawable<'_>> {
        (self.emitters.values())
            .flat_map(|emitter| emitter.looks.iter().map(move |look| (emitter, look)))
            .filter(|(_, look)| look.count > 0 && look.ends > self.clock)
            .map(|(emitter, look)| {
                let (low, high) = rows::reach(
                    &look.descriptor,
                    (self.clock - look.first) as f32,
                    look.most,
                );
                let places: u32 = emitter.segments.iter().map(Segment::places).sum();
                Drawable {
                    descriptor: &look.descriptor,
                    texture: look.texture,
                    slot: look.place.slot,
                    most: look.count.min(places),
                    low: look.low + low,
                    high: look.high + high,
                }
            })
    }

    /// Whether any emitter's particles meet what the scene draws.
    pub fn meets_world(&self) -> bool {
        (self.emitters.values()).any(|emitter| {
            let collision = &emitter.descriptor.collision;
            collision.as_ref().is_some_and(|collision| collision.world)
        })
    }

    /// How far this renderer has moved the world since it began.
    pub fn shifted(&self) -> Vec3 {
        self.shifted
    }

    /// Whether any living particle is the backdrop's.
    pub fn backdrop(&self) -> bool {
        self.drawables().any(|look| look.descriptor.backdrop)
    }

    /// The blocks that may hold living particles, each with its segment's
    /// serial.
    fn listed(&self) -> impl Iterator<Item = (u32, u32)> + '_ {
        (self.emitters.values())
            .flat_map(|emitter| &emitter.segments)
            .flat_map(|segment| segment.blocks.clone().map(|block| (block, segment.serial)))
    }

    /// Apply one op. `texture` is the cache slot of the op's billboard visual
    /// (`Emit`, `Create`, or an `Update` whose patch changes the visual).
    pub fn apply(
        &mut self,
        op: &ParticleProjectionOp,
        texture: Option<u32>,
        entities: EntityPositions<'_>,
    ) -> Result<(), ParticleIssue> {
        match op {
            ParticleProjectionOp::Emit { descriptor, .. } => {
                // Each emit is its own burst; the signal id is a product label.
                self.next_burst += 1;
                let key = EmitterKey::Burst(self.next_burst);
                hold(&mut self.texture_users, texture);
                self.emitters
                    .insert(key, Emitter::new(descriptor.clone(), texture));
                let result = self.burst(key, entities);
                // It gave birth to nothing. The others end only as time passes.
                if self.emitters[&key].segments.is_empty() {
                    self.emitters.remove(&key);
                    let_go(&mut self.texture_users, &mut self.released, texture);
                }
                result
            }
            ParticleProjectionOp::Create { handle, descriptor } => {
                let key = EmitterKey::Retained(handle.raw());
                // Held before the emitter it replaces lets go, so a shared
                // slot is not released.
                hold(&mut self.texture_users, texture);
                self.remove_emitter(key);
                self.emitters
                    .insert(key, Emitter::new(descriptor.clone(), texture));
                self.burst(key, entities)
            }
            ParticleProjectionOp::Update { handle, patch } => {
                let emitter = self
                    .emitters
                    .get_mut(&EmitterKey::Retained(handle.raw()))
                    .ok_or(ParticleIssue::UnknownHandle)?;
                let descriptor = rows::patched(&emitter.descriptor, patch);
                emitter.described &=
                    patch.visual.is_none() && same_row(&emitter.descriptor, &descriptor);
                emitter.descriptor = Arc::new(descriptor);
                if patch.visual.is_some() {
                    hold(&mut self.texture_users, texture);
                    let prior = std::mem::replace(&mut emitter.texture, texture);
                    let_go(&mut self.texture_users, &mut self.released, prior);
                }
                Ok(())
            }
            ParticleProjectionOp::SetPlaces { list, places } => {
                // Steps that wait may yet read what it had.
                if let Some(old) = self.places.remove(list) {
                    self.rows.remove_list(old.vectors);
                }
                if let Some((vectors, mut laid)) = places::laid_out(places) {
                    laid.vectors = self.rows.add_list(&vectors);
                    self.places.insert(*list, laid);
                }
                Ok(())
            }
            // The renderer's own (`Particles::shift`).
            ParticleProjectionOp::Shift { .. } => Ok(()),
            ParticleProjectionOp::Destroy { handle } => {
                if self.remove_emitter(EmitterKey::Retained(handle.raw())) {
                    Ok(())
                } else {
                    Err(ParticleIssue::UnknownHandle)
                }
            }
        }
    }

    /// Remove an emitter and its living particles, letting go of their
    /// texture slots and places. False when there was no such emitter.
    fn remove_emitter(&mut self, key: EmitterKey) -> bool {
        let Some(emitter) = self.emitters.remove(&key) else {
            return false;
        };
        let (users, released) = (&mut self.texture_users, &mut self.released);
        let_go(users, released, emitter.texture);
        for look in emitter.looks {
            let_go(users, released, look.texture);
            self.rows.remove(look.place);
        }
        for segment in emitter.segments {
            self.blocks.give(segment.blocks);
        }
        true
    }

    /// Queue the steps that advance every emitter and particle by `seconds`
    /// of Engine update time.
    pub fn advance(&mut self, seconds: f32, entities: EntityPositions<'_>) -> Vec<ParticleIssue> {
        let mut issues = Vec::new();
        if seconds <= 0.0 {
            return issues;
        }
        let steps = ((seconds / MAX_STEP).ceil() as u32).clamp(1, MAX_STEPS);
        let step = seconds / steps as f32;
        // Where each spawning emitter goes in the advance, and what of it
        // finds no room.
        let mut spawning = Vec::new();
        for (key, emitter) in &mut self.emitters {
            let descriptor = &emitter.descriptor;
            if matches!(key, EmitterKey::Burst(_)) {
                continue;
            }
            if !descriptor.visible || descriptor.rate_per_second <= 0.0 {
                emitter.trail = None;
                continue;
            }
            match anchor(descriptor, entities) {
                Ok(to) => {
                    let from = if matches!(descriptor.anchor, ParticleAnchor::Places { .. }) {
                        emitter.trail = None;
                        to
                    } else {
                        emitter.trail.replace(to).unwrap_or(to)
                    };
                    spawning.push((*key, from, to, 0, 0));
                }
                Err(issue) => {
                    emitter.trail = None;
                    issues.push(issue);
                }
            }
        }
        for index in 0..steps {
            let along = |from: Vec3, to: Vec3, at: u32| from.lerp(to, at as f32 / steps as f32);
            for (key, from, to, dropped, full) in &mut spawning {
                let Some(emitter) = self.emitters.get_mut(key) else {
                    continue;
                };
                let rate = f64::from(emitter.descriptor.rate_per_second);
                let carry = emitter.carry;
                emitter.carry += rate * f64::from(step);
                let count = (emitter.carry + WHOLE).floor();
                emitter.carry -= count;
                if count < 1.0 {
                    continue;
                }
                let timing = Timing {
                    start: ((1.0 - carry) / rate).clamp(0.0, f64::from(step)) as f32,
                    interval: rate.recip() as f32,
                    from: along(*from, *to, index),
                    to: along(*from, *to, index + 1),
                };
                match self.spawn(*key, count as u32, timing) {
                    Err(ParticleIssue::Dropped(count)) => *dropped += count,
                    Err(ParticleIssue::Full(count)) => *full += count,
                    _ => {}
                }
            }
            self.queue_step(step);
            self.clock += f64::from(step);
        }
        for (_, _, _, dropped, full) in spawning {
            if dropped > 0 {
                issues.push(ParticleIssue::Dropped(dropped));
            }
            if full > 0 {
                issues.push(ParticleIssue::Full(full));
            }
        }
        self.forget_finished();
        issues
    }

    /// Give back the places, descriptions and bursts whose last particle has
    /// died.
    fn forget_finished(&mut self) {
        let clock = self.clock;
        let (users, released) = (&mut self.texture_users, &mut self.released);
        let (rows, blocks) = (&mut self.rows, &mut self.blocks);
        self.emitters.retain(|key, emitter| {
            emitter.cohorts.forget(clock);
            for segment in emitter
                .segments
                .extract_if(.., |segment| segment.ends <= clock)
            {
                blocks.give(segment.blocks);
            }
            let last = emitter.looks.len().saturating_sub(1);
            let mut index = 0;
            let described = emitter.described;
            emitter.looks.retain(|look| {
                // The current one stays for the next to be born.
                let current = index == last && described && matches!(key, EmitterKey::Retained(_));
                index += 1;
                let keep = look.ends > clock || current;
                if !keep {
                    let_go(users, released, look.texture);
                    rows.remove(look.place.clone());
                }
                keep
            });
            let keep = matches!(key, EmitterKey::Retained(_)) || !emitter.segments.is_empty();
            if !keep {
                let_go(users, released, emitter.texture);
            }
            keep
        });
    }

    /// The burst an emitter begins with, born when the next step begins.
    fn burst(
        &mut self,
        key: EmitterKey,
        entities: EntityPositions<'_>,
    ) -> Result<(), ParticleIssue> {
        let descriptor = &self.emitters[&key].descriptor;
        let count = descriptor.burst_count;
        if count == 0 || !descriptor.visible {
            return Ok(());
        }
        let mut at = anchor(descriptor, entities)?;
        if descriptor.anchor.entity().is_some() && !descriptor.backdrop {
            at -= self.coming_shifts.iter().sum::<Vec3>();
        }
        self.spawn(
            key,
            count,
            Timing {
                start: 0.0,
                interval: 0.0,
                from: at,
                to: at,
            },
        )
    }

    /// Have the next step give birth to `requested` particles of an emitter,
    /// as many as it has room for.
    fn spawn(
        &mut self,
        key: EmitterKey,
        requested: u32,
        timing: Timing,
    ) -> Result<(), ParticleIssue> {
        let limit = if self.software {
            SOFTWARE_BLOCKS
        } else {
            MAX_BLOCKS
        };
        let Some(emitter) = self.emitters.get_mut(&key) else {
            return Ok(());
        };
        let descriptor = emitter.descriptor.clone();
        let (list, scaled) = match descriptor.anchor {
            ParticleAnchor::Places { list, scaled, .. } => match self.places.get(&list) {
                Some(list) => (Some(list), scaled),
                // Nowhere to be born.
                None => return Ok(()),
            },
            _ => (None, false),
        };
        let reach = match list {
            Some(list) if scaled => list.most,
            Some(list) => Most {
                scale: 1.0,
                ..list.most
            },
            None => Most::NONE,
        };
        let longest = longest(&descriptor) * reach.scale.sqrt();
        let most = descriptor.max_particles;
        // Counted one by one only when they may not all fit.
        let room = if emitter.cohorts.count.saturating_add(requested) <= most {
            requested
        } else {
            most.saturating_sub(emitter.cohorts.alive(self.clock))
        };
        let count = requested.min(room);
        if count == 0 {
            return Err(ParticleIssue::Dropped(requested));
        }
        let ends = self.clock + f64::from(longest) + f64::from(MAX_STEP);

        // As many places as are born in the longest lifetime, so the next is
        // always free; as many again as may live, when that bounds them.
        let retained = matches!(key, EmitterKey::Retained(_));
        let rate = if retained {
            descriptor.rate_per_second
        } else {
            0.0
        };
        let turnover = f64::from(rate) * (f64::from(longest) + 0.25) + 1.0;
        let places = (turnover + f64::from(descriptor.burst_count))
            .min(f64::from(most) * 2.0)
            .max(f64::from(count));
        let wanted = |places: f64| (places / f64::from(BLOCK)).ceil().min(f64::from(limit)) as u32;
        let fits = |segment: &Segment| segment.blocks.len() as u32 >= wanted(places);
        if !emitter.segments.last().is_some_and(fits) {
            let blocks = (self.blocks.take(wanted(places), limit))
                .or_else(|| self.blocks.take(wanted(f64::from(count)), limit));
            let Some(blocks) = blocks else {
                return Err(ParticleIssue::Full(count));
            };
            self.next_serial += 1;
            emitter.segments.push(Segment {
                serial: self.next_serial,
                blocks,
                next: 0,
                ends,
            });
        }
        let segment = emitter.segments.last_mut().expect("just made");
        // A burst larger than the pool fills it.
        let full = count.saturating_sub(segment.places());
        let count = count - full;
        segment.ends = segment.ends.max(ends);

        if !emitter.described {
            hold(&mut self.texture_users, emitter.texture);
            emitter.looks.push(Look {
                place: self.rows.add(&descriptor),
                descriptor: descriptor.clone(),
                texture: emitter.texture,
                first: self.clock,
                ends,
                count: 0,
                low: Vec3::INFINITY,
                high: Vec3::NEG_INFINITY,
                most: reach,
            });
            emitter.described = true;
        }
        let look = emitter.looks.last_mut().expect("just made");
        if look.count == 0 || look.ends <= self.clock {
            (look.first, look.count) = (self.clock, 0);
            (look.low, look.high) = (Vec3::INFINITY, Vec3::NEG_INFINITY);
            look.most = reach;
        }
        look.count = look.count.saturating_add(count);
        look.ends = look.ends.max(ends);
        look.most = look.most.with(reach);
        if let Some(list) = list {
            let off = timing.from.abs() * reach.scale;
            look.low = look.low.min(list.low - off);
            look.high = look.high.max(list.high + off);
        } else {
            look.low = look.low.min(timing.from).min(timing.to);
            look.high = look.high.max(timing.from).max(timing.to);
        }

        emitter.spawns.push(Spawn {
            segment: segment.serial,
            row: look.place.vectors.start,
            place: segment.next,
            count,
            number: emitter.born,
            start: timing.start,
            interval: timing.interval,
            from: timing.from,
            to: timing.to,
            places: list.map_or([0, 0], |list| [list.vectors.start, list.count()]),
            scaled,
        });
        segment.next = (segment.next + count) % segment.places();
        emitter.born = emitter.born.wrapping_add(count);
        let middle = timing.start + 0.5 * timing.interval * (count - 1) as f32;
        let longer = list.filter(|_| scaled).map_or(1.0, |of| of.mean_root);
        emitter.cohorts.add(
            self.clock + f64::from(middle),
            count,
            descriptor.lifetime_seconds.map(|seconds| seconds * longer),
        );
        match requested - count {
            0 => Ok(()),
            _ if full > 0 => Err(ParticleIssue::Full(full)),
            dropped => Err(ParticleIssue::Dropped(dropped)),
        }
    }

    /// Queue one step of `seconds`, which gives birth to what waits for it.
    fn queue_step(&mut self, seconds: f32) {
        let first = self.words.len() as u32;
        let shift = std::mem::take(&mut self.shift);
        let blocks: u32 = (self.emitters.values())
            .flat_map(|emitter| &emitter.segments)
            .map(|segment| segment.blocks.len() as u32)
            .sum();
        if blocks == 0 {
            return;
        }
        // The blocks' pairs, then each segment and its spawns.
        let words = &mut self.words;
        words.resize((first + blocks * 2) as usize, 0);
        let mut pair = first as usize;
        for emitter in self.emitters.values_mut() {
            for segment in &emitter.segments {
                let told = words.len() as u32;
                for block in segment.blocks.clone() {
                    words[pair] = block;
                    words[pair + 1] = told;
                    pair += 2;
                }
                let born = |spawn: &&Spawn| spawn.segment == segment.serial;
                let count = emitter.spawns.iter().filter(born).count() as u32;
                let segment_words = 5;
                words.extend([
                    segment.serial,
                    segment.blocks.start,
                    segment.places(),
                    told + segment_words,
                    count,
                ]);
                for spawn in emitter.spawns.iter().filter(born) {
                    words.extend([
                        spawn.row,
                        spawn.place,
                        spawn.count,
                        spawn.number,
                        emitter.descriptor.seed as u32,
                        spawn.start.to_bits(),
                        spawn.interval.to_bits(),
                    ]);
                    let ends = [spawn.from, spawn.to];
                    words.extend(ends.iter().flat_map(|end| end.to_array().map(f32::to_bits)));
                    words.extend(spawn.places);
                    words.push(u32::from(spawn.scaled));
                }
            }
            emitter.spawns.clear();
        }
        self.steps.push(Step {
            seconds,
            follows_frame: std::mem::take(&mut self.frame_drew),
            first,
            blocks,
            shift,
        });
        self.stepped = true;
    }

    /// The world's origin moved: every place in it is `offset` further on.
    /// Moves the living, and what they met the scene by last frame; an
    /// emitter's own place its product or its entity moves. The backdrop's
    /// stay, as it does.
    pub fn shift(&mut self, gpu: &crate::Gpu, offset: Vec3) {
        // What waits happens where things stood.
        self.flush(gpu);
        self.coming_shifts.pop_front();
        for emitter in self.emitters.values_mut() {
            let stays = emitter.descriptor.backdrop;
            if let Some(at) = emitter.trail.as_mut().filter(|_| !stays) {
                *at += offset;
            }
            let worlds = |look: &&mut Look| !look.descriptor.backdrop;
            for look in emitter.looks.iter_mut().filter(worlds) {
                (look.low, look.high) = (look.low + offset, look.high + offset);
            }
        }
        if let Some(card) = &mut self.card {
            card.shift_seen(offset);
        }
        for map in &mut self.air.shadows {
            map.shift(offset);
        }
        self.unseen_shift += offset;
        self.shifted += offset;
        self.shift = offset;
        self.queue_step(0.0);
    }

    /// Whether so many steps wait that they should be taken before more
    /// come: an advance queues [`MAX_STEPS`] at most.
    pub fn steps_wait(&self) -> bool {
        self.steps.len() > MAX_STEPS as usize || self.words.len() > 1 << 20
    }

    /// What was born since the last step is there from the next frame on,
    /// though no time has passed.
    fn queue_born(&mut self) {
        if (self.emitters.values()).any(|emitter| !emitter.spawns.is_empty()) {
            self.queue_step(0.0);
        }
    }
}

/// When and where particles are born in a step.
struct Timing {
    start: f32,
    interval: f32,
    from: Vec3,
    to: Vec3,
}

impl Emitter {
    fn new(descriptor: ParticleEmitterDescriptor, texture: Option<u32>) -> Self {
        Self {
            descriptor: Arc::new(descriptor),
            texture,
            carry: 0.0,
            born: 0,
            trail: None,
            spawns: Vec::new(),
            looks: Vec::new(),
            described: false,
            segments: Vec::new(),
            cohorts: Cohorts::default(),
        }
    }
}

fn anchor(
    descriptor: &ParticleEmitterDescriptor,
    entities: EntityPositions<'_>,
) -> Result<Vec3, ParticleIssue> {
    match &descriptor.anchor {
        ParticleAnchor::World { position } => Ok(crate::convert::vec3(*position)),
        ParticleAnchor::EntityAttached { entity, offset } => {
            let base = entities(*entity).ok_or(ParticleIssue::AnchorMissing)?;
            Ok(crate::convert::vec3(base) + crate::convert::vec3(*offset))
        }
        // From whichever it is born at.
        ParticleAnchor::Places { offset, .. } => Ok(crate::convert::vec3(*offset)),
    }
}

#[cfg(test)]
mod tests;
