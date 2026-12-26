//! The sound of what touches (`engine.Impacts`, #12377): the contacts of the
//! Dynamics worlds that are listened to, told what they are made of, brought
//! together by `svc_impact` and handed to the audio projection as each call
//! finishes.

use std::{cmp::Ordering, collections::BTreeMap, ffi::c_void};

use core_space::WorldPos;
use csharp_engine_abi::*;
use engine_spatial::{VoxelBody, VoxelBodyPose, VoxelCollisionScene};
use render_presentation::{AudioClock, AudioImpactSounds, AudioProjectionOp};
use runtime_diagnostics::RuntimeDiagnosticsSink;
use svc_impact::{EarSide, Gatherer, GathererLimits, ImpactMaterial, Recordings, Touch, TouchKind};

use crate::{
    audio::{audio_bus, RuntimeAudioBridge},
    composition::borrowed_slice,
    diagnostics::RequestWarnings,
    dynamics::RuntimeDynamicsBridge,
    operation_diagnostics::{serve, BorrowedResult},
    spatial::SpatialCollisionSource,
    voxel_bodies::RuntimeVoxelBodiesBridge,
    CsharpEngineServicesError,
};

const CODE: &str = "CSHARP_IMPACTS";
const MAX_DISTANCE: f32 = 60.0;
/// How long strikes last that come without a solver's step, in seconds: those
/// past the most hits are one short texture.
const STRIKES_SECONDS: f32 = 1.0 / 60.0;
/// Where a cell is looked for from a touching point, in cells along the way
/// the two press on each other: a drawn surface lies up to a cell from its
/// voxels' own.
const CELL_REACH: [f32; 5] = [0.0, 0.5, -0.5, 1.0, -1.0];

/// What a world's default sounds are, by the product's numbers.
#[derive(Clone, Copy, Default)]
struct World {
    environment: u32,
    bodies: u32,
}

pub(crate) struct RuntimeImpactsBridge {
    spatial: SpatialCollisionSource,
    /// The sibling bridges (`bind`).
    dynamics: Option<*mut RuntimeDynamicsBridge>,
    voxel_bodies: Option<*const RuntimeVoxelBodiesBridge>,
    sounds: Option<AudioImpactSounds>,
    /// The product's clips for the materials at places in `sounds`, which
    /// gets them as the call finishes.
    hits: Vec<(u32, NativeAudioClipHandle)>,
    /// The sounds are not what the audio projection was last told.
    changed: bool,
    /// Where in the sounds' materials each of the product's numbers is, and
    /// the numbers in that order.
    places: BTreeMap<u32, u32>,
    numbers: Vec<u32>,
    voxels: BTreeMap<u16, u32>,
    worlds: BTreeMap<u64, World>,
    gatherer: Gatherer,
    strikes: Vec<Touch>,
    /// What the call's update took in the world and on the host.
    world_seconds: f64,
    host_seconds: f64,
    warnings: RequestWarnings,
    borrowed: BorrowedResult,
}

impl RuntimeImpactsBridge {
    pub(crate) fn new(spatial: SpatialCollisionSource) -> Self {
        Self {
            spatial,
            dynamics: None,
            voxel_bodies: None,
            sounds: None,
            hits: Vec::new(),
            changed: false,
            places: BTreeMap::new(),
            numbers: Vec::new(),
            voxels: BTreeMap::new(),
            worlds: BTreeMap::new(),
            gatherer: Gatherer::default(),
            strikes: Vec::new(),
            world_seconds: 0.0,
            host_seconds: 0.0,
            warnings: RequestWarnings::default(),
            borrowed: BorrowedResult::default(),
        }
    }

    pub(crate) fn bind_diagnostics_sink(&mut self, sink: RuntimeDiagnosticsSink) {
        self.warnings.bind(sink);
    }

    pub(crate) fn begin_call(&mut self, world_seconds: f64, host_seconds: f64) {
        self.world_seconds = world_seconds;
        self.host_seconds = host_seconds;
    }

    fn bind(
        &mut self,
        dynamics: &mut RuntimeDynamicsBridge,
        voxel_bodies: &RuntimeVoxelBodiesBridge,
    ) {
        // The sibling bridges are retained by EngineServiceSet; the pointers
        // are refreshed while assembling the call table and used only during a
        // synchronous callback.
        self.dynamics = Some(dynamics);
        self.voxel_bodies = Some(voxel_bodies);
    }

    fn dynamics(&self) -> Result<&'static mut RuntimeDynamicsBridge, CsharpEngineServicesError> {
        // SAFETY: as `bind` says; the bridges are called one at a time and
        // never call back into this one.
        (self.dynamics.map(|bridge| unsafe { &mut *bridge }))
            .ok_or_else(|| CsharpEngineServicesError::new(CODE, "Dynamics is not bound"))
    }

    fn set_sounds(
        &mut self,
        request: &NativeImpactSoundsRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let materials =
            unsafe { borrowed_slice(request.materials, request.materials_len, "materials")? };
        let voxels = unsafe { borrowed_slice(request.voxels, request.voxels_len, "voxels")? };
        let mut sounds = Vec::with_capacity(materials.len());
        let mut places = BTreeMap::new();
        for material in materials {
            if material.id == 0 {
                self.warnings.warn(CODE, || {
                    "an impact material had the id 0, which is silence; it is left out".to_owned()
                });
                continue;
            }
            places.insert(material.id, sounds.len() as u32);
            sounds.push(sound(material));
        }
        let mut numbers = vec![0; sounds.len()];
        for (&number, &place) in &places {
            numbers[place as usize] = number;
        }
        let numbers = std::mem::replace(&mut self.numbers, numbers);
        self.tell_again(&numbers, &places)?;
        let clips = unsafe { borrowed_slice(request.hits, request.hits_len, "hits")? };
        let hits: Vec<_> = (clips.iter())
            .filter_map(|hit| Some((*places.get(&hit.material)?, hit.clip)))
            .collect();
        self.places = places;
        self.voxels = (voxels.iter())
            .filter_map(|voxel| Some((u16::try_from(voxel.material_slot).ok()?, voxel.material)))
            .collect();
        let limits = GathererLimits::default();
        let or = |value: u32, plain: usize| if value == 0 { plain } else { value as usize };
        self.gatherer.limits = GathererLimits {
            places: or(request.most_places, limits.places),
            hits: or(request.most_hits, limits.hits),
        };
        let sounds = (!sounds.is_empty()).then(|| AudioImpactSounds {
            materials: sounds,
            hits: Vec::new(),
            bus: audio_bus(request.bus),
            volume: scale(request.volume),
            max_distance: if request.max_distance > 0.0 {
                request.max_distance
            } else {
                MAX_DISTANCE
            },
        });
        self.changed |= self.hits != hits || !same_but_hits(self.sounds.as_ref(), sounds.as_ref());
        self.sounds = sounds;
        self.hits = hits;
        Ok(())
    }

    /// What touched earlier in the call and was told a material of the old
    /// list finds it in the new one, or is silent where it is gone.
    fn tell_again(
        &mut self,
        numbers: &[u32],
        places: &BTreeMap<u32, u32>,
    ) -> Result<(), CsharpEngineServicesError> {
        let again = |touch: &mut Touch| {
            for side in [&mut touch.first, &mut touch.second] {
                side.material =
                    (side.material).and_then(|at| places.get(&numbers[at as usize]).copied());
            }
        };
        self.strikes.iter_mut().for_each(again);
        let dynamics = self.dynamics()?;
        for world in dynamics.heard_worlds() {
            if let Some(heard) = dynamics.heard(world) {
                heard.touches[..heard.told].iter_mut().for_each(again);
            }
        }
        Ok(())
    }

    fn set_world(
        &mut self,
        request: &NativeImpactWorldRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let world = request.world.value;
        self.dynamics()?.hear_world(world, request.heard)?;
        let defaults = World {
            environment: request.environment,
            bodies: request.bodies,
        };
        self.worlds.insert(world, defaults);
        Ok(())
    }

    fn set_body(
        &mut self,
        request: &NativeImpactBodyRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        self.dynamics()?
            .set_body_sound(request.body.value, request.material)
    }

    fn strike(
        &mut self,
        request: &NativeImpactStrikesRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let strikes = unsafe { borrowed_slice(request.strikes, request.strikes_len, "strikes")? };
        let Some(sounds) = &self.sounds else {
            return Ok(());
        };
        for strike in strikes {
            let place = self.places.get(&strike.material).copied();
            let against = self.places.get(&strike.against).copied();
            let Some(named) = place.or(against) else {
                continue;
            };
            let density = sounds.materials[named as usize].density;
            let (mass, size) = match (strike.mass > 0.0, strike.size > 0.0) {
                (true, true) => (strike.mass, strike.size),
                (true, false) => (strike.mass, (strike.mass / density).cbrt()),
                (false, true) => (density * strike.size.powi(3), strike.size),
                (false, false) => {
                    self.warnings.warn(CODE, || {
                        "a strike had neither a mass nor a size; it made no sound".to_owned()
                    });
                    continue;
                }
            };
            let speed = strike.speed.max(0.0);
            let NativeVec3 { x, y, z } = strike.at;
            // One would stay in the place's own position for good.
            if ![x, y, z, mass, size, speed]
                .iter()
                .all(|value| value.is_finite())
            {
                self.warnings.warn(CODE, || {
                    "a strike's values were not all finite; it made no sound".to_owned()
                });
                continue;
            }
            self.strikes.push(Touch {
                kind: TouchKind::Blow,
                first: EarSide {
                    body: 0,
                    mass,
                    size,
                    material: place,
                },
                second: EarSide {
                    body: 0,
                    mass: f32::INFINITY,
                    size: 1.0,
                    material: against,
                },
                point: [x, y, z],
                normal: [0.0; 3],
                after: 0.0,
                speed,
                energy: 0.5 * mass * speed * speed,
            });
        }
        Ok(())
    }

    /// Tells the touches heard since the last time what they are made of.
    fn tell(&self, dynamics: &mut RuntimeDynamicsBridge, cells: Option<&RuntimeVoxelBodiesBridge>) {
        for world in dynamics.heard_worlds() {
            let Some(heard) = dynamics.heard(world) else {
                continue;
            };
            let from = std::mem::replace(&mut heard.told, heard.touches.len());
            let mut touches = std::mem::take(&mut heard.touches);
            self.tell_in(world, &mut touches[from..], dynamics, cells);
            if let Some(heard) = dynamics.heard(world) {
                heard.touches = touches;
            }
        }
    }

    fn tell_in(
        &self,
        handle: u64,
        touches: &mut [Touch],
        dynamics: &RuntimeDynamicsBridge,
        cells: Option<&RuntimeVoxelBodiesBridge>,
    ) {
        if touches.is_empty() {
            return;
        }
        let world = self.worlds.get(&handle).copied().unwrap_or_default();
        let scene = (!self.voxels.is_empty())
            .then(|| self.spatial.scene(dynamics.session(handle)).ok())
            .flatten();
        let voxel = |slot: Option<u16>| self.voxels.get(&slot?).copied();
        let number = |body: u64, touch: &Touch| {
            if body == 0 {
                let slot = (scene.as_deref()).and_then(|scene| scene_slot(scene, touch));
                return voxel(slot).unwrap_or(world.environment);
            }
            if let Some(number) = dynamics.body_sound(handle, body) {
                return number;
            }
            let slot = || {
                let (id, pose) = dynamics.voxel_body(handle, body)?;
                body_slot(cells?.body(id)?, pose, touch)
            };
            (!self.voxels.is_empty())
                .then(|| voxel(slot()))
                .flatten()
                .unwrap_or(world.bodies)
        };
        for touch in touches {
            let sides = [touch.first.body, touch.second.body];
            // What a silenced body touches is silent there too: a walker's
            // capsule would scrape every floor it walks.
            if (sides.iter()).any(|body| dynamics.body_sound(handle, *body) == Some(0)) {
                continue;
            }
            let [first, second] = sides.map(|body| number(body, touch));
            touch.first.material = self.places.get(&first).copied();
            touch.second.material = self.places.get(&second).copied();
        }
    }

    fn read(
        &mut self,
        world: NativeDynamicsWorldHandle,
    ) -> Result<NativeImpactsResult, CsharpEngineServicesError> {
        let dynamics = self.dynamics()?;
        // SAFETY: as in `dynamics`.
        self.tell(
            dynamics,
            self.voxel_bodies.map(|bridge| unsafe { &*bridge }),
        );
        let touches = dynamics
            .heard(world.value)
            .map_or(&[][..], |heard| &heard.touches);
        let named = |side: &EarSide| side.material.map_or(0, |at| self.numbers[at as usize]);
        let mut impacts: Vec<_> = touches
            .iter()
            .map(|touch| NativeImpact {
                kind: kind(touch.kind),
                first: NativeDynamicsBodyReference {
                    value: touch.first.body,
                },
                second: NativeDynamicsBodyReference {
                    value: touch.second.body,
                },
                at: vec3(touch.point),
                speed: touch.speed,
                energy: touch.energy,
                first_material: named(&touch.first),
                second_material: named(&touch.second),
            })
            .collect();
        impacts.sort_by(|one, other| {
            (other.energy.partial_cmp(&one.energy)).unwrap_or(Ordering::Equal)
        });
        let result = NativeImpactsResult {
            impacts: impacts.as_ptr(),
            impacts_len: impacts.len(),
        };
        self.borrowed.hold(impacts);
        Ok(result)
    }

    fn leave_out(
        &mut self,
        request: &NativeImpactLeaveOutRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let Some(heard) = self.dynamics()?.heard(request.world.value) else {
            return Ok(());
        };
        let left_out = |touch: &Touch| {
            kind(touch.kind) == request.kind
                && touch.first.body == request.first.value
                && touch.second.body == request.second.value
        };
        let told = &heard.touches[..heard.told];
        heard.told -= told.iter().filter(|touch| left_out(touch)).count();
        heard.touches.retain(|touch| !left_out(touch));
        Ok(())
    }

    /// As a call finishes: what touched in it goes to the audio projection,
    /// as heard from `listener`. The set gives its bridges itself: it may have
    /// moved since the call table was made.
    pub(crate) fn settle(
        &mut self,
        dynamics: &mut RuntimeDynamicsBridge,
        cells: &RuntimeVoxelBodiesBridge,
        audio: &mut RuntimeAudioBridge,
        listener: Option<[f64; 3]>,
    ) -> Result<(), CsharpEngineServicesError> {
        if self.sounds.is_some() {
            self.tell(dynamics, Some(cells));
        }
        let mut touches = std::mem::take(&mut self.strikes);
        let mut seconds = 0.0f32;
        for world in dynamics.heard_worlds() {
            let Some(heard) = dynamics.heard(world) else {
                continue;
            };
            touches.append(&mut heard.touches);
            seconds = seconds.max(std::mem::take(&mut heard.seconds));
            heard.told = 0;
            if std::mem::take(&mut heard.moved) {
                self.gatherer.forget();
            }
        }
        if std::mem::take(&mut self.changed) {
            if let Some(sounds) = &mut self.sounds {
                sounds.hits.clear();
                for (material, clip) in &self.hits {
                    if let Some(clip) = audio.clip_ref(*clip) {
                        sounds.hits.push((*material, clip));
                        continue;
                    }
                    self.warnings.warn(CODE, || {
                        "an impact material's clip is not open; it is left out".to_owned()
                    });
                }
            }
            let sounds = self.sounds.clone();
            audio.stage_op(AudioProjectionOp::SetImpacts { sounds })?;
        }
        let Some(sounds) = &self.sounds else {
            return Ok(());
        };
        let listener = listener.map(|at| at.map(|at| at as f32));
        if let Some(listener) = listener {
            touches.retain(|touch| {
                let away = (touch.point.iter().zip(listener))
                    .map(|(at, listener)| (at - listener).powi(2))
                    .sum::<f32>();
                away < sounds.max_distance.powi(2)
            });
        }
        // A place is free again by its bus's time, whatever a solver stepped.
        let passed = match audio.bus_clock(sounds.bus) {
            AudioClock::World => self.world_seconds,
            AudioClock::Host => self.host_seconds,
        };
        let passed = seconds.max(passed as f32);
        let places = (self.gatherer).gather(&touches, &sounds.materials, listener, passed);
        if !places.is_empty() {
            let seconds = if seconds > 0.0 {
                seconds
            } else {
                STRIKES_SECONDS
            };
            audio.stage_op(AudioProjectionOp::Impacts { seconds, places })?;
        }
        Ok(())
    }
}

fn kind(kind: TouchKind) -> NativeImpactKind {
    match kind {
        TouchKind::Blow => NativeImpactKind::Blow,
        TouchKind::Slide => NativeImpactKind::Slide,
        TouchKind::Roll => NativeImpactKind::Roll,
    }
}

fn vec3([x, y, z]: [f32; 3]) -> NativeVec3 {
    NativeVec3 { x, y, z }
}

fn scale(value: f32) -> f32 {
    if value > 0.0 {
        value
    } else {
        1.0
    }
}

fn sound(material: &NativeImpactMaterial) -> ImpactMaterial {
    let mut sound = match material.sound {
        NativeImpactSound::Wood => ImpactMaterial::WOOD,
        NativeImpactSound::Stone => ImpactMaterial::STONE,
        NativeImpactSound::Brick => ImpactMaterial::BRICK,
        NativeImpactSound::Metal => ImpactMaterial::METAL,
        NativeImpactSound::Glass => ImpactMaterial::GLASS,
        NativeImpactSound::Bone => ImpactMaterial::BONE,
        NativeImpactSound::Earth => ImpactMaterial::EARTH,
    };
    let ring = scale(material.ring);
    sound.higher = scale(material.pitch);
    sound.volume = scale(material.volume);
    sound.hardness *= scale(material.brightness);
    sound.recorded = scale(material.recorded);
    sound.computed *= scale(material.computed);
    sound.hollow = material.hollow.clamp(0.0, 1.0);
    if material.own_hits_only {
        sound.recordings = Recordings::Own;
    }
    sound.ring_seconds *= ring;
    sound.decay = sound.decay.map(|seconds| ring * seconds);
    if material.density > 0.0 {
        sound.density = material.density;
    }
    sound
}

/// The points to look for a touched cell at, `cell` metres large.
fn around(touch: &Touch, cell: f64) -> impl Iterator<Item = WorldPos> {
    let [x, y, z] = touch.normal;
    let length = (x * x + y * y + z * z).sqrt().max(f32::MIN_POSITIVE);
    let point = touch.point;
    let normal = touch.normal.map(|part| part / length);
    CELL_REACH.into_iter().map(move |reach| {
        let [x, y, z] = std::array::from_fn(|axis| {
            f64::from(point[axis]) + f64::from(reach * normal[axis]) * cell
        });
        WorldPos::new(x, y, z)
    })
}

/// The material slot of the voxel a touch is on.
fn scene_slot(scene: &VoxelCollisionScene, touch: &Touch) -> Option<u16> {
    let grid = scene.voxel_world().grid();
    around(touch, grid.voxel_size()).find_map(|at| {
        let voxel = scene.material_voxel(grid.world_to_voxel(at).to_array())?;
        Some(voxel.material_slot)
    })
}

/// Whether nothing but the clips in them is to be told anew.
fn same_but_hits(one: Option<&AudioImpactSounds>, other: Option<&AudioImpactSounds>) -> bool {
    let told = |sounds: &AudioImpactSounds| (sounds.bus, sounds.volume, sounds.max_distance);
    match (one, other) {
        (Some(one), Some(other)) => told(one) == told(other) && one.materials == other.materials,
        (one, other) => one.is_none() && other.is_none(),
    }
}

/// The material slot of the cell of a voxel body a touch is on.
fn body_slot(cells: &VoxelBody, pose: VoxelBodyPose, touch: &Touch) -> Option<u16> {
    Some(touched_cell(cells, pose, touch)?.1.raw())
}

/// The cell of a voxel body a touch is on, and its material.
pub(crate) fn touched_cell(
    cells: &VoxelBody,
    pose: VoxelBodyPose,
    touch: &Touch,
) -> Option<(core_space::LocalVoxelCoord, core_voxel::VoxelMaterialId)> {
    around(touch, cells.cell_size()).find_map(|at| {
        let local = pose.to_local(at).map(|at| (at / cells.cell_size()).floor());
        if local.iter().any(|at| *at < 0.0) {
            return None;
        }
        let [x, y, z] = local.map(|at| at as u32);
        let cell = core_space::LocalVoxelCoord::new(x, y, z);
        cells
            .value(cell)
            .material()
            .map(|material| (cell, material))
    })
}

pub(crate) fn api(
    bridge: &mut RuntimeImpactsBridge,
    dynamics: &mut RuntimeDynamicsBridge,
    voxel_bodies: &RuntimeVoxelBodiesBridge,
) -> NativeImpactsApi {
    bridge.bind(dynamics, voxel_bodies);
    NativeImpactsApi {
        context: (bridge as *mut RuntimeImpactsBridge).cast(),
        set_sounds,
        set_world,
        set_body,
        strike,
        read,
        leave_out,
    }
}

unsafe extern "C" fn set_sounds(
    context: *mut c_void,
    request: *const NativeImpactSoundsRequest,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimeImpactsBridge| bridge.set_sounds(&*request),
    )
}

unsafe extern "C" fn set_world(
    context: *mut c_void,
    request: *const NativeImpactWorldRequest,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimeImpactsBridge| bridge.set_world(&*request),
    )
}

unsafe extern "C" fn set_body(
    context: *mut c_void,
    request: *const NativeImpactBodyRequest,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimeImpactsBridge| bridge.set_body(&*request),
    )
}

unsafe extern "C" fn strike(
    context: *mut c_void,
    request: *const NativeImpactStrikesRequest,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimeImpactsBridge| bridge.strike(&*request),
    )
}

unsafe extern "C" fn read(
    context: *mut c_void,
    world: NativeDynamicsWorldHandle,
    result: *mut NativeImpactsResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeImpactsBridge| bridge.read(world),
    )
}

unsafe extern "C" fn leave_out(
    context: *mut c_void,
    request: *const NativeImpactLeaveOutRequest,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimeImpactsBridge| bridge.leave_out(&*request),
    )
}

#[cfg(test)]
#[path = "impacts_tests.rs"]
mod tests;
