//! Living particles carried from one renderer to another: they are the
//! renderer's, not part of the committed scene, so a renderer built afresh
//! from the scene (a rebaseline, a snapshot drawn offline) starts with none
//! unless it is given the old one's.

use std::sync::Arc;

use glam::Vec3;
use render_presentation::{ParticleEmitterDescriptor, ParticleVisual};
use serde::{Deserialize, Serialize};

use super::card::PARTICLE_BYTES;
use super::{
    hold, let_go, same_row, Cohort, Cohorts, Emitter, EmitterKey, Look, Most, Particles, Segment,
    BLOCK, MAX_BLOCKS, SOFTWARE_BLOCKS,
};
use crate::debris::LivingDebris;
use crate::Gpu;

/// The words of a particle on the card, and where among them stand its age,
/// lifetime, owner and row (`particles.wgsl` `Particle`).
pub(super) const WORDS: usize = PARTICLE_BYTES as usize / 4;
pub(super) const AGE: usize = 3;
pub(super) const LIFETIME: usize = 7;
pub(super) const OWNER: usize = 11;
pub(super) const ROW: usize = 15;
/// Where its three places start: where it is, was drawn, and was born.
const PLACES: [usize; 3] = [0, 8, 12];

/// The living particles of a renderer, and what their emitters had got to
/// ([`crate::Renderer::read_living_particles`]), to give a fresh renderer
/// ([`crate::Renderer::adopt_living_particles`]).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LivingParticles {
    emitters: Vec<LivingEmitter>,
    #[serde(default, skip_serializing_if = "LivingDebris::is_empty")]
    pub(crate) debris: LivingDebris,
    /// Each living particle, segment by segment, as the card holds it but
    /// that its owner is its place in the segment and its row the number of
    /// its description in the emitter; then the debris's own. Not in the
    /// serialized form: a snapshot keeps them beside it.
    #[serde(skip)]
    pub particles: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct LivingEmitter {
    /// Its handle; a burst has none.
    handle: Option<u64>,
    carry: f64,
    born: u32,
    trail: Option<[f32; 3]>,
    described: bool,
    looks: Vec<LivingLook>,
    segments: Vec<LivingSegment>,
    cohorts: Vec<LivingCohort>,
}

/// Times are seconds from when the particles were read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct LivingLook {
    descriptor: Arc<ParticleEmitterDescriptor>,
    first: f64,
    ends: f64,
    count: u32,
    low: [f32; 3],
    high: [f32; 3],
    most: Most,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct LivingSegment {
    blocks: u32,
    next: u32,
    ends: f64,
    /// How many of `particles` are its.
    living: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct LivingCohort {
    born: f64,
    count: u32,
    lifetimes: [f32; 2],
}

impl LivingParticles {
    pub fn is_empty(&self) -> bool {
        self.emitters.is_empty() && self.debris.is_empty()
    }

    /// The words of `particles` that are the debris's.
    pub(crate) fn debris_words(&self) -> &[u32] {
        let segments = self.emitters.iter().flat_map(|emitter| &emitter.segments);
        let living: usize = segments.map(|segment| segment.living as usize).sum();
        self.particles.get(living * WORDS..).unwrap_or_default()
    }
}

impl Particles {
    /// The living particles as the card holds them, waiting for it. None
    /// without a card, or on a device that refuses reading back.
    pub fn read(&mut self, gpu: &Gpu) -> LivingParticles {
        self.flush(gpu);
        let Some(card) = self.card.as_ref().filter(|_| !self.emitters.is_empty()) else {
            return LivingParticles::default();
        };
        let Some(pool) = card.read_pool(gpu) else {
            return LivingParticles::default();
        };
        let mut particles = Vec::new();
        let emitters = (self.emitters.iter())
            .map(|(key, emitter)| {
                // A look with none alive holds nothing but its description.
                let looks: Vec<&Look> = (emitter.looks.iter())
                    .filter(|look| look.count > 0 && look.ends > self.clock)
                    .collect();
                let segments = (emitter.segments.iter())
                    .map(|segment| {
                        let first = (segment.blocks.start * BLOCK) as usize * WORDS;
                        let places = pool[first..].as_chunks::<WORDS>().0.iter();
                        let mut living = 0;
                        for (place, words) in places.take(segment.places() as usize).enumerate() {
                            let row = looks
                                .iter()
                                .position(|look| look.place.vectors.start == words[ROW]);
                            let alive =
                                f32::from_bits(words[AGE]) < f32::from_bits(words[LIFETIME]);
                            let Some(row) = row.filter(|_| alive && words[OWNER] == segment.serial)
                            else {
                                continue;
                            };
                            let at = particles.len();
                            particles.extend_from_slice(words);
                            particles[at + OWNER] = place as u32;
                            particles[at + ROW] = row as u32;
                            living += 1;
                        }
                        LivingSegment {
                            blocks: segment.blocks.len() as u32,
                            next: segment.next,
                            ends: segment.ends - self.clock,
                            living,
                        }
                    })
                    .collect();
                LivingEmitter {
                    handle: match key {
                        EmitterKey::Retained(handle) => Some(*handle),
                        EmitterKey::Burst(_) => None,
                    },
                    carry: emitter.carry,
                    born: emitter.born,
                    trail: emitter.trail.map(|at| at.to_array()),
                    described: emitter.described
                        && looks.last().is_some_and(|look| {
                            std::ptr::eq(*look, emitter.looks.last().expect("it has one"))
                        }),
                    looks: (looks.iter())
                        .map(|look| LivingLook {
                            descriptor: look.descriptor.clone(),
                            first: look.first - self.clock,
                            ends: look.ends - self.clock,
                            count: look.count,
                            low: look.low.to_array(),
                            high: look.high.to_array(),
                            most: look.most,
                        })
                        .collect(),
                    segments,
                    cohorts: (emitter.cohorts.cohorts.iter())
                        .map(|cohort| LivingCohort {
                            born: cohort.born - self.clock,
                            count: cohort.count,
                            lifetimes: cohort.lifetimes,
                        })
                        .collect(),
                }
            })
            .collect();
        LivingParticles {
            emitters,
            debris: LivingDebris::default(),
            particles,
        }
    }

    /// Take on another renderer's living particles. A retained emitter goes
    /// on where the other's had got to if this one has it; those of one it
    /// has not are left out, as are those whose sprite `texture` has not.
    pub fn adopt(
        &mut self,
        living: LivingParticles,
        texture: &mut dyn FnMut(&ParticleVisual) -> Option<u32>,
    ) {
        let limit = if self.software {
            SOFTWARE_BLOCKS
        } else {
            MAX_BLOCKS
        };
        // They were read before what this renderer has moved the world by,
        // and its backdrop not.
        let shifted = self.shifted;
        let moved = |at: [f32; 3], backdrop: bool| {
            Vec3::from(at) + if backdrop { Vec3::ZERO } else { shifted }
        };
        let mut particles = living.particles.as_chunks::<WORDS>().0.iter();
        for old in living.emitters {
            let own: Vec<&[u32; WORDS]> = (particles.by_ref())
                .take(old.segments.iter().map(|of| of.living as usize).sum())
                .collect();
            let key = match old.handle {
                Some(handle) => EmitterKey::Retained(handle),
                None => {
                    self.next_burst += 1;
                    EmitterKey::Burst(self.next_burst)
                }
            };
            let current = match (self.emitters.get(&key), old.looks.last()) {
                (Some(emitter), _) => (emitter.descriptor.clone(), emitter.texture),
                (None, Some(look)) if old.handle.is_none() => (look.descriptor.clone(), None),
                _ => continue,
            };
            // Each description's own row and texture, where it has one.
            let mut rows = Vec::new();
            let mut looks = Vec::new();
            for look in old.looks {
                let slot = match &look.descriptor.visual {
                    ParticleVisual::Cube => Some(None),
                    visual => texture(visual).map(Some),
                };
                let Some(texture) = slot else {
                    rows.push(None);
                    continue;
                };
                hold(&mut self.texture_users, texture);
                let place = self.rows.add(&look.descriptor);
                let backdrop = look.descriptor.backdrop;
                rows.push(Some((place.vectors.start, backdrop)));
                looks.push(Look {
                    place,
                    descriptor: look.descriptor,
                    texture,
                    first: self.clock + look.first,
                    ends: self.clock + look.ends,
                    count: look.count,
                    low: moved(look.low, backdrop),
                    high: moved(look.high, backdrop),
                    most: look.most,
                });
            }
            let mut segments = Vec::new();
            let mut own = own.into_iter();
            for segment in old.segments {
                let living: Vec<&[u32; WORDS]> =
                    own.by_ref().take(segment.living as usize).collect();
                let Some(blocks) = self.blocks.take(segment.blocks, limit) else {
                    continue;
                };
                self.next_serial += 1;
                let mut words = vec![0; (segment.blocks * BLOCK) as usize * WORDS];
                for particle in living {
                    let Some(Some((row, backdrop))) = rows.get(particle[ROW] as usize) else {
                        continue;
                    };
                    let place = &mut words[particle[OWNER] as usize * WORDS..][..WORDS];
                    place.copy_from_slice(particle);
                    (place[OWNER], place[ROW]) = (self.next_serial, *row);
                    for first in PLACES {
                        let at = [0, 1, 2].map(|axis| f32::from_bits(place[first + axis]));
                        let at = moved(at, *backdrop).to_array().map(f32::to_bits);
                        place[first..first + 3].copy_from_slice(&at);
                    }
                }
                self.adopted.push((blocks.start, words));
                segments.push(Segment {
                    serial: self.next_serial,
                    blocks,
                    next: segment.next,
                    ends: self.clock + segment.ends,
                });
            }
            // What this renderer's emitter had begun with goes.
            let mut emitter = Emitter::new((*current.0).clone(), None);
            if let Some(begun) = self.emitters.remove(&key) {
                for look in begun.looks {
                    let_go(&mut self.texture_users, &mut self.released, look.texture);
                    self.rows.remove(look.place);
                }
                for segment in begun.segments {
                    self.blocks.give(segment.blocks);
                }
                emitter.texture = begun.texture;
            } else {
                emitter.texture = looks.last().and_then(|look| look.texture);
                hold(&mut self.texture_users, emitter.texture);
            }
            emitter.carry = old.carry;
            emitter.born = old.born;
            emitter.trail = (old.trail).map(|at| moved(at, emitter.descriptor.backdrop));
            emitter.described = old.described
                && looks.last().is_some_and(|look: &Look| {
                    same_row(&look.descriptor, &emitter.descriptor)
                        && look.descriptor.visual == emitter.descriptor.visual
                });
            emitter.looks = looks;
            emitter.segments = segments;
            let mut cohorts = Cohorts::default();
            for cohort in old.cohorts {
                cohorts.count += cohort.count;
                cohorts.cohorts.push_back(Cohort {
                    born: self.clock + cohort.born,
                    count: cohort.count,
                    lifetimes: cohort.lifetimes,
                });
            }
            emitter.cohorts = cohorts;
            self.emitters.insert(key, emitter);
        }
        self.forget_finished();
    }
}
