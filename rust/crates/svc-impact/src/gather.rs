use serde::{Deserialize, Serialize};

use crate::{EarSide, ImpactMaterial, Touch, TouchKind, MAX_PLACE_HITS};

/// How much of a collapse is played one sound at a time.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GathererLimits {
    /// Places that sound at once. Each is one source in the world.
    pub places: usize,
    /// Single hits one step starts, over all places. The rest of its blows
    /// play together as one texture for each place and material.
    pub hits: usize,
}

impl Default for GathererLimits {
    fn default() -> Self {
        Self { places: 6, hits: 6 }
    }
}

/// One hit played for itself.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Hit {
    pub material: u32,
    /// Which of a material's takes, the same for one thing every time.
    pub voice: u32,
    pub size: f32,
    pub level: f32,
    /// Above this it has little, in hertz.
    pub bright: f32,
    /// Seconds from the start of the step.
    pub after: f32,
}

/// Many hits of one material, played as one texture.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BedLevel {
    pub material: u32,
    pub size: f32,
    pub level: f32,
}

/// Things of one material that slide or roll, played as one.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SlideLevel {
    pub material: u32,
    pub size: f32,
    pub speed: f32,
    pub level: f32,
    /// Above this it has little, in hertz.
    pub bright: f32,
}

/// What one place does in one step.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Place {
    /// The same from step to step while the place sounds.
    pub id: u32,
    pub at: [f32; 3],
    pub hits: Vec<Hit>,
    pub beds: Vec<BedLevel>,
    pub slides: Vec<SlideLevel>,
    /// How the ground takes the weight that lands: 1 at
    /// [`GROUND_LEVEL_ENERGY`] joules in a step, zero below a fifth of that.
    pub ground: f32,
    /// What the blows broke off, by material: joules times its crumble.
    pub crumbs: Vec<(u32, f32)>,
}

pub const GROUND_LEVEL_ENERGY: f32 = 300.0;
/// Materials one place keeps apart in its textures; more join the loudest.
const PLACE_MATERIALS: usize = 3;
/// A blow that breaks something off has this many joules in a step.
const CRUMBLE_ENERGY: f32 = 30.0;
/// A place without a touch for this long is free for another.
const PLACE_SECONDS: f32 = 1.5;
/// Touches this near each other are one place, in metres, and this much more
/// for each metre the listener is away.
const PLACE_REACH: f32 = 1.2;
const PLACE_REACH_BY_DISTANCE: f32 = 0.12;
/// How much of the way a place moves to where it is touched, in a step.
const PLACE_FOLLOWS: f32 = 0.2;
/// The size a wall or a floor sounds like beside what strikes it, and at most.
const STANDING_SIZE: f32 = 2.0;
const STANDING_SIZE_AT_MOST: f32 = 0.6;
/// As bright as anything sounds, in hertz.
const BRIGHTEST: f32 = 18_000.0;
/// How dull a roll is beside a blow at a metre a second.
const ROLL_BRIGHTNESS: f32 = 0.2;
/// How loud the struck thing is beside the one that strikes.
const STRUCK_LEVEL: f32 = 0.5;

#[derive(Debug, Clone, Copy)]
struct Held {
    id: u32,
    at: [f32; 3],
    quiet: f32,
}

/// Brings the touches of a step together by place, loudest first.
#[derive(Debug, Clone, Default)]
pub struct Gatherer {
    pub limits: GathererLimits,
    held: Vec<Held>,
    next: u32,
}

/// Loudness of a blow: a hundred times the energy is four times as loud, not
/// ten, so a pebble is still heard beside a wall.
fn blow_level(energy: f32) -> f32 {
    (energy + 1e-5).powf(0.3)
}

fn distance(from: [f32; 3], to: [f32; 3]) -> f32 {
    (from.iter().zip(to))
        .map(|(from, to)| (from - to) * (from - to))
        .sum::<f32>()
        .sqrt()
}

/// How bright a blow on both is: the softer one rules.
fn brightness(first: f32, second: f32, speed: f32, size: f32) -> f32 {
    let hardness = 2.0 / (first.recip() + second.recip());
    hardness * speed.max(0.05).powf(0.45) * (size.max(1e-3) / 0.1).powf(-0.35)
}

/// One side of a touch as it sounds.
struct Sounding {
    material: u32,
    size: f32,
    body: u64,
    level: f32,
}

impl Gatherer {
    /// Lets go of every place, as when the world was moved. None that sounds
    /// is taken for a new one.
    pub fn forget(&mut self) {
        self.held.clear();
    }

    /// The step's places. `materials` are found by a side's number; a side
    /// whose material is not among them is silent.
    pub fn gather(
        &mut self,
        touches: &[Touch],
        materials: &[ImpactMaterial],
        listener: Option<[f32; 3]>,
        seconds: f32,
    ) -> Vec<Place> {
        for held in &mut self.held {
            held.quiet += seconds;
        }
        self.held.retain(|held| held.quiet < PLACE_SECONDS);
        let away = |at| listener.map_or(1.0, |listener| distance(at, listener).max(1.0));
        let of = |side: &EarSide| materials.get(side.material? as usize);
        let mut order: Vec<(f32, &Touch)> = touches
            .iter()
            .filter(|touch| of(&touch.first).is_some() || of(&touch.second).is_some())
            .map(|touch| (blow_level(touch.energy) / away(touch.point), touch))
            .collect();
        order.sort_by(|left, right| right.0.total_cmp(&left.0));

        let mut places: Vec<Place> = Vec::new();
        let mut hits = self.limits.hits;
        for (_, touch) in order {
            let id = self.place_for(touch.point, away(touch.point));
            let at = match places.iter().position(|place| place.id == id) {
                Some(at) => at,
                None => {
                    places.push(Place {
                        id,
                        at: [0.0; 3],
                        hits: Vec::new(),
                        beds: Vec::new(),
                        slides: Vec::new(),
                        ground: 0.0,
                        crumbs: Vec::new(),
                    });
                    places.len() - 1
                }
            };
            let place = &mut places[at];
            let hard = [&touch.first, &touch.second].map(|side| of(side).map(|of| of.hardness));
            let hardness = [
                hard[0].or(hard[1]).unwrap_or(1.0),
                hard[1].or(hard[0]).unwrap_or(1.0),
            ];
            for side in sounding(touch).into_iter().flatten() {
                let Some(material) = materials.get(side.material as usize) else {
                    continue;
                };
                match touch.kind {
                    TouchKind::Slide => slide(place, touch, &side, f32::MAX),
                    TouchKind::Roll => {
                        let bright = brightness(hardness[0], hardness[1], 1.0, side.size);
                        slide(place, touch, &side, ROLL_BRIGHTNESS * bright);
                    }
                    TouchKind::Blow if hits > 0 && place.hits.len() < MAX_PLACE_HITS => {
                        hits -= 1;
                        place.hits.push(Hit {
                            material: side.material,
                            voice: side.body as u32,
                            size: side.size,
                            level: side.level,
                            bright: brightness(hardness[0], hardness[1], touch.speed, side.size),
                            after: touch.after,
                        });
                    }
                    TouchKind::Blow => bed(place, &side),
                }
                if touch.kind == TouchKind::Blow {
                    let share = touch.energy / GROUND_LEVEL_ENERGY * material.weight;
                    place.ground += share * side.level / blow_level(touch.energy);
                    crumb(
                        &mut place.crumbs,
                        side.material,
                        touch.energy * material.crumble,
                    );
                }
            }
        }
        for place in &mut places {
            place.at = self
                .held
                .iter()
                .find(|held| held.id == place.id)
                .map_or([0.0; 3], |held| held.at);
            place.ground = if place.ground > 0.2 {
                place.ground.powf(0.35)
            } else {
                0.0
            };
            place.crumbs.retain(|(_, energy)| *energy > CRUMBLE_ENERGY);
            for level in place.beds.iter_mut().map(|bed| &mut bed.level) {
                *level = level.sqrt();
            }
            for slide in &mut place.slides {
                slide.level = slide.level.powf(0.3);
            }
        }
        places
    }

    /// The place a touch at `point` belongs to, a new one if there is room.
    fn place_for(&mut self, point: [f32; 3], away: f32) -> u32 {
        let near = (self.held.iter().enumerate())
            .map(|(index, held)| (index, distance(held.at, point)))
            .min_by(|left, right| left.1.total_cmp(&right.1));
        let reach = PLACE_REACH + PLACE_REACH_BY_DISTANCE * away;
        match near {
            Some((index, far)) if far <= reach || self.held.len() >= self.limits.places.max(1) => {
                let held = &mut self.held[index];
                // The first touch of a step is its loudest: that one leads.
                if held.quiet > 0.0 {
                    for (at, to) in held.at.iter_mut().zip(point) {
                        *at += PLACE_FOLLOWS * (to - *at);
                    }
                }
                held.quiet = 0.0;
                held.id
            }
            _ => {
                self.next = self.next.wrapping_add(1);
                self.held.push(Held {
                    id: self.next,
                    at: point,
                    quiet: 0.0,
                });
                self.next
            }
        }
    }
}

/// What a touch sounds like: the lighter thing, and the other one where it is
/// made of something else.
fn sounding(touch: &Touch) -> [Option<Sounding>; 2] {
    let level = match touch.kind {
        TouchKind::Blow => blow_level(touch.energy),
        TouchKind::Slide | TouchKind::Roll => 1.0,
    };
    let (small, large) = if touch.first.mass <= touch.second.mass {
        (&touch.first, &touch.second)
    } else {
        (&touch.second, &touch.first)
    };
    let small_one = small.material.map(|material| Sounding {
        material,
        size: small.size,
        body: small.body,
        level,
    });
    let other = large
        .material
        .filter(|_| large.material != small.material)
        .map(|material| Sounding {
            material,
            size: if large.mass.is_finite() {
                large.size
            } else {
                (small.size * STANDING_SIZE).min(STANDING_SIZE_AT_MOST)
            },
            body: large.body,
            level: level * STRUCK_LEVEL,
        });
    [small_one, other]
}

/// Adds a blow to its material's texture. Levels are squares until the step
/// is done.
fn bed(place: &mut Place, side: &Sounding) {
    let level = side.level * side.level;
    if let Some(bed) = join(&mut place.beds, |bed| bed.material == side.material) {
        bed.level += level;
        bed.size += (side.size - bed.size) * level / bed.level;
    } else {
        place.beds.push(BedLevel {
            material: side.material,
            size: side.size,
            level,
        });
    }
}

/// Adds a slide or a roll to its material's. Levels are joules until the step
/// is done.
fn slide(place: &mut Place, touch: &Touch, side: &Sounding, bright: f32) {
    let bright = bright.min(BRIGHTEST);
    let energy = touch.energy * side.level;
    if let Some(slide) = join(&mut place.slides, |slide| slide.material == side.material) {
        slide.level += energy;
        let share = energy / slide.level.max(f32::MIN_POSITIVE);
        slide.size += (side.size - slide.size) * share;
        slide.speed += (touch.speed - slide.speed) * share;
        slide.bright += (bright - slide.bright) * share;
    } else {
        place.slides.push(SlideLevel {
            material: side.material,
            size: side.size,
            speed: touch.speed,
            level: energy,
            bright,
        });
    }
}

/// The entry of a material, or the first (the loudest) once there are enough.
fn join<T>(entries: &mut [T], same: impl Fn(&T) -> bool) -> Option<&mut T> {
    let at = entries.iter().position(same);
    let full = entries.len() >= PLACE_MATERIALS;
    entries.get_mut(at.or(full.then_some(0))?)
}

fn crumb(crumbs: &mut Vec<(u32, f32)>, material: u32, energy: f32) {
    if let Some((_, sum)) = crumbs.iter_mut().find(|(of, _)| *of == material) {
        *sum += energy;
    } else if crumbs.len() < PLACE_MATERIALS {
        crumbs.push((material, energy));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MATERIALS: [ImpactMaterial; 2] = [ImpactMaterial::BRICK, ImpactMaterial::WOOD];

    fn blow(body: u64, at: [f32; 3], energy: f32, ground: Option<u32>) -> Touch {
        Touch {
            kind: TouchKind::Blow,
            first: EarSide {
                body,
                mass: 8.0,
                size: 0.2,
                material: Some(0),
            },
            second: EarSide {
                body: 0,
                mass: f32::INFINITY,
                size: 1.0,
                material: ground,
            },
            point: at,
            normal: [0.0, 1.0, 0.0],
            after: 0.0,
            speed: 3.0,
            energy,
        }
    }

    #[test]
    fn six_hundred_blows_stay_within_the_limits_and_lose_no_loudness() {
        let touches: Vec<_> = (0..600)
            .map(|at| {
                blow(
                    at,
                    [at as f32 * 0.02, 0.0, 0.0],
                    1.0 + at as f32 * 0.1,
                    None,
                )
            })
            .collect();
        let mut gatherer = Gatherer::default();
        let places = gatherer.gather(&touches, &MATERIALS, Some([0.0, 1.7, 5.0]), 1.0 / 60.0);
        assert!(places.len() <= gatherer.limits.places);
        let hits: usize = places.iter().map(|place| place.hits.len()).sum();
        assert_eq!(hits, gatherer.limits.hits);
        let whole: f32 = (touches.iter())
            .map(|touch| blow_level(touch.energy).powi(2))
            .sum();
        let kept: f32 = places
            .iter()
            .flat_map(|place| {
                let beds = place.beds.iter().map(|bed| bed.level);
                place.hits.iter().map(|hit| hit.level).chain(beds)
            })
            .map(|level| level * level)
            .sum();
        assert!((kept / whole - 1.0).abs() < 1e-3, "{kept} of {whole}");
    }

    #[test]
    fn a_place_keeps_its_name_while_it_sounds_and_a_far_one_has_its_own() {
        let mut gatherer = Gatherer::default();
        let near = blow(1, [0.0; 3], 5.0, None);
        let far = blow(2, [9.0, 0.0, 0.0], 5.0, None);
        let first = gatherer.gather(&[near, far], &MATERIALS, None, 0.02);
        assert_eq!(first.len(), 2);
        let again = gatherer.gather(&[near], &MATERIALS, None, 0.5);
        assert_eq!(again[0].id, first[0].id);
        assert!(gatherer.gather(&[], &MATERIALS, None, 2.0).is_empty());
        assert_ne!(
            gatherer.gather(&[near], &MATERIALS, None, 0.02)[0].id,
            first[0].id
        );
    }

    #[test]
    fn both_sound_where_they_are_made_of_different_things() {
        let mut gatherer = Gatherer::default();
        let on_wood = gatherer.gather(&[blow(1, [0.0; 3], 5.0, Some(1))], &MATERIALS, None, 0.02);
        assert_eq!(on_wood[0].hits.len(), 2);
        assert!(on_wood[0].hits[1].level < on_wood[0].hits[0].level);
        let on_brick = gatherer.gather(&[blow(1, [0.0; 3], 5.0, Some(0))], &MATERIALS, None, 0.02);
        assert_eq!(on_brick[0].hits.len(), 1);
        // The softer ground dulls the brick too.
        assert!(on_wood[0].hits[0].bright < on_brick[0].hits[0].bright);
    }
}
