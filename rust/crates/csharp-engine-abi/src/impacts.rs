use std::ffi::c_void;

use crate::*;

/// What a material sounds like when something of it is hit, scraped or falls.
#[repr(u32)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NativeImpactSound {
    /// Planks, crates, barrels.
    #[default]
    Wood = 0,
    /// Blocks, slabs, pebbles.
    Stone = 1,
    /// Brick, tile, plaster.
    Brick = 2,
    /// Plates, pipes, drums.
    Metal = 3,
    /// Panes, bottles, shards.
    Glass = 4,
    Bone = 5,
    /// Earth, sand, mud: no ring, a dull weight.
    Earth = 6,
}

/// One of the product's materials, by how it sounds.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct NativeImpactMaterial {
    /// The product's number for it, from 1.
    pub id: u32,
    pub sound: NativeImpactSound,
    /// How much higher it sounds (0: 1). Size already does this: a thing half
    /// as large sounds about an octave higher.
    pub pitch: f32,
    /// How much longer it rings (0: 1).
    pub ring: f32,
    /// How much brighter a blow on it is (0: 1): lower for what is covered,
    /// wet or rotten.
    pub brightness: f32,
    /// How much louder it is (0: 1).
    pub volume: f32,
    /// How much louder the recorded hits in it are (0: 1). A small part leaves
    /// clear notes, a large one a rougher sound.
    pub recorded: f32,
    /// How much louder what is computed for its size is: its notes, its body
    /// and its weight (0: 1).
    pub computed: f32,
    /// How hollow what is made of it is: 0 a solid block, 1 a drum, an empty
    /// crate or a bottle.
    pub hollow: f32,
    /// Whether only the hits the product gives it are in it, and none of the
    /// Engine's.
    pub own_hits_only: bool,
    /// Kilograms a cubic metre (0: the sound's own), for how large a thing
    /// is that a strike gives only the mass of, and the other way round.
    pub density: f32,
}

/// A voxel's material slot and the impact material it sounds as, both in a
/// scene and in a voxel body.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeImpactVoxel {
    pub material_slot: u32,
    pub material: u32,
}

/// One hit the product recorded for a material: a single blow, dry and near.
/// Its pitch is measured, and it is chosen and played by size as the Engine's
/// own hits are.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeImpactHit {
    pub material: u32,
    /// Stays open while these sounds are set.
    pub clip: NativeAudioClipHandle,
}

/// Everything that can be heard to touch, instead of what was set before.
/// With no materials nothing is heard.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeImpactSoundsRequest {
    pub materials: *const NativeImpactMaterial,
    pub materials_len: usize,
    pub voxels: *const NativeImpactVoxel,
    pub voxels_len: usize,
    pub hits: *const NativeImpactHit,
    pub hits_len: usize,
    pub bus: NativeAudioBus,
    /// How loud all of it is (0: 1).
    pub volume: f32,
    /// Metres beyond which nothing is heard (0: 60).
    pub max_distance: f32,
    /// The most places that sound at once, each a source of its own that goes
    /// through walls and doorways (0: 6).
    pub most_places: u32,
    /// The most blows of one step played one by one; the rest of a collapse
    /// plays as one texture for each place and material (0: 6).
    pub most_hits: u32,
}

/// Which of a Dynamics world's contacts are heard, and as what.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeImpactWorldRequest {
    pub world: NativeDynamicsWorldHandle,
    /// Whether its steps are listened to at all.
    pub heard: bool,
    /// The material of its environment where no voxel says one: terrain,
    /// static meshes (0: silent).
    pub environment: u32,
    /// The material of its bodies that neither `SetBody` nor their voxels
    /// give one (0: silent).
    pub bodies: u32,
}

/// What one body sounds as, in place of its voxels and its world's default.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeImpactBodyRequest {
    pub body: NativeDynamicsBodyReference,
    /// 0: silent, and so is what it touches where it does, for a body whose
    /// sounds the product plays itself.
    pub material: u32,
}

/// A blow no solver sees: a footstep, a sword, something that breaks.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeImpactStrike {
    pub at: NativeVec3,
    /// What strikes.
    pub material: u32,
    /// What it strikes, which sounds too where it is another (0: nothing).
    pub against: u32,
    /// Of what strikes: kilograms, and the edge of a cube of its volume in
    /// metres. Either can be 0 and follows from the other.
    pub mass: f32,
    pub size: f32,
    /// Metres per second.
    pub speed: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeImpactStrikesRequest {
    pub strikes: *const NativeImpactStrike,
    pub strikes_len: usize,
}

/// What two bodies did in the steps of this call that is not to sound.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeImpactLeaveOutRequest {
    pub world: NativeDynamicsWorldHandle,
    pub kind: NativeImpactKind,
    /// The two as `Read` gives them.
    pub first: NativeDynamicsBodyReference,
    pub second: NativeDynamicsBodyReference,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NativeImpactKind {
    #[default]
    Blow = 0,
    Slide = 1,
    Roll = 2,
}

/// Two things that touched hard enough to be heard, whether or not they make
/// a sound.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeImpact {
    pub kind: NativeImpactKind,
    pub first: NativeDynamicsBodyReference,
    /// Zero for the environment.
    pub second: NativeDynamicsBodyReference,
    pub at: NativeVec3,
    /// How fast they met, slid or rolled, in metres per second.
    pub speed: f32,
    /// Joules of the blow, or what a slide or a roll lost.
    pub energy: f32,
    /// What each sounds as (0: silent).
    pub first_material: u32,
    pub second_material: u32,
}

/// Borrowed until the next Impacts call.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeImpactsResult {
    pub impacts: *const NativeImpact,
    pub impacts_len: usize,
}

pub type NativeSetImpactSounds = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeImpactSoundsRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeSetImpactWorld = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeImpactWorldRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeSetImpactBody = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeImpactBodyRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeStrikeImpacts = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeImpactStrikesRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeLeaveOutImpacts = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeImpactLeaveOutRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeReadImpacts = unsafe extern "C" fn(
    context: *mut c_void,
    world: NativeDynamicsWorldHandle,
    result: *mut NativeImpactsResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

/// The sound of things that hit, scrape, roll and come down, from what they
/// are made of, how large they are and how hard they meet. The product says
/// what its materials sound like and which Dynamics worlds are heard; the
/// Engine makes the sounds from the contacts of each step, however many there
/// are, and plays them where they happen.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeImpactsApi {
    pub context: *mut c_void,
    pub set_sounds: NativeSetImpactSounds,
    pub set_world: NativeSetImpactWorld,
    pub set_body: NativeSetImpactBody,
    /// Adds blows to those of the call's steps.
    pub strike: NativeStrikeImpacts,
    /// What the steps of this call had touch in a world, loudest first.
    pub read: NativeReadImpacts,
    /// Leaves out what `Read` gave, for a contact whose sound the product
    /// plays itself.
    pub leave_out: NativeLeaveOutImpacts,
}
