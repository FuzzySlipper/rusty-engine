//! Voxel bodies in the solver: a [`VoxelBody`]'s solid cells as one Parry
//! `Voxels` collider, so its holes let things through and its pieces fall as
//! the shape that survived.
//!
//! # Frame
//!
//! The rigid body's position is the grid's origin, its minimum corner, as
//! [`VoxelBodyPose`] places it. The centre of mass is wherever the solid cells
//! put it, and moves as they go.
//!
//! # Mass
//!
//! A body has one density, in kilograms per cubic metre, and every solid cell
//! is a solid cube of it. The solver keeps the count and the first and second
//! moments of the cells as whole numbers, so an edit takes away exactly the
//! cells that left, without reading the ones that stayed and without drift.
//! The collider carries the whole mass; the rigid body adds none. A fixed body
//! carries none until its support goes.
//!
//! # Edits
//!
//! [`DynamicsSolver::edit_voxel_body`] applies one [`VoxelBodyEdit`]. The
//! survivor keeps its rigid body, so its joints, ropes and identity hold, and
//! every piece moves on as the matter in it was moving: a point of the body
//! has the same velocity just before and just after the cut.
//!
//! A body with a surface collides as that ([`crate::voxel_surface`]).

use core_space::{LocalVoxelCoord, WorldPos};
use parry3d_f64::math::{IVector, Matrix, Vector as LocalVector};
use parry3d_f64::query::{Ray, RayCast};
use parry3d_f64::shape::Voxels;
use rapier3d_f64::prelude::{
    ColliderBuilder, InteractionGroups, MassProperties, PhysicsWorld, Pose, RigidBody,
    RigidBodyHandle, RigidBodyType, SharedShape, Vector,
};
use svc_volume::{VacatedTo, VoxelBody, VoxelBodyEdit, VoxelBodyMotion, VoxelBodyPose};

use crate::dynamics::{
    admit_body, apply_sleep, collision_groups, contact_material, mask_locked_axes, rigid_builder,
    vector,
};
use crate::voxel_surface::BodySurface;
use crate::water::{Submerged, WaterSurface};
use crate::wind::Face;
use crate::{
    DynamicsBodyId, DynamicsBodyInput, DynamicsError, DynamicsMassProperties, DynamicsPerceived,
    DynamicsShape, DynamicsSleep, DynamicsSolver,
};

/// How a voxel body behaves in the solver. Its cells, pose and whether it is
/// fixed are the [`VoxelBody`]'s own, and its mass is its cells' at `density`.
/// Its pieces take all of this over, apart from the velocities.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DynamicsVoxelBodyInput {
    pub id: DynamicsBodyId,
    /// Kilograms per cubic metre of solid cell.
    pub density: f64,
    /// Of the centre of mass. A fixed body has none.
    pub linear_velocity: [f64; 3],
    pub angular_velocity: [f64; 3],
    /// `true` locks the corresponding world-space X/Y/Z translation axis.
    pub locked_translation_axes: [bool; 3],
    /// `true` locks the corresponding world-space X/Y/Z rotation axis.
    pub locked_rotation_axes: [bool; 3],
    pub linear_damping: f64,
    pub angular_damping: f64,
    pub gravity_scale: f64,
    pub friction: f64,
    pub restitution: f64,
    pub collision_groups: u32,
    pub collision_mask: u32,
    pub enabled: bool,
    pub sleeping: bool,
    /// Look ahead along a fast body's path for what it is about to hit. Without
    /// it, a body that moves more than half a cell in a tick may end inside
    /// another voxel body, and a heap of such bodies takes longer to settle. On
    /// by default: a slow body pays nothing for it.
    pub continuous_collision: bool,
    pub sleep: DynamicsSleep,
}

impl DynamicsVoxelBodyInput {
    /// A body of `density` that nothing holds back, with contacts everywhere.
    pub const fn new(id: DynamicsBodyId, density: f64) -> Self {
        Self {
            id,
            density,
            linear_velocity: [0.0; 3],
            angular_velocity: [0.0; 3],
            locked_translation_axes: [false; 3],
            locked_rotation_axes: [false; 3],
            linear_damping: 0.0,
            angular_damping: 0.0,
            gravity_scale: 1.0,
            friction: 0.5,
            restitution: 0.0,
            collision_groups: u32::MAX,
            collision_mask: u32::MAX,
            enabled: true,
            sleeping: false,
            continuous_collision: true,
            sleep: DynamicsSleep {
                linear_speed: 0.0,
                seconds: 0.0,
            },
        }
    }

    /// The same as an ordinary body's input, whose shape says nothing here
    /// and whose mass is the density, for the rules both share.
    fn as_body(&self, pose: VoxelBodyPose) -> DynamicsBodyInput {
        let at = pose.translation;
        DynamicsBodyInput {
            id: self.id,
            translation: [at.x, at.y, at.z],
            rotation: pose.rotation,
            shape: DynamicsShape::Sphere { radius: 1.0 },
            mass: self.density,
            mass_properties: None,
            linear_velocity: self.linear_velocity,
            angular_velocity: self.angular_velocity,
            locked_translation_axes: self.locked_translation_axes,
            locked_rotation_axes: self.locked_rotation_axes,
            linear_damping: self.linear_damping,
            angular_damping: self.angular_damping,
            gravity_scale: self.gravity_scale,
            friction: self.friction,
            restitution: self.restitution,
            collision_groups: self.collision_groups,
            collision_mask: self.collision_mask,
            enabled: self.enabled,
            sleeping: self.sleeping,
            continuous_collision: self.continuous_collision,
            sleep: self.sleep,
        }
    }

    /// Admits a trusted input as [`admit_body`] does, a negative density as
    /// zero.
    fn admit(
        &mut self,
        pose: VoxelBodyPose,
    ) -> Result<(DynamicsBodyInput, DynamicsPerceived), DynamicsError> {
        let mut body = self.as_body(pose);
        let perceived = admit_body(&mut body)?;
        self.density = body.mass;
        self.linear_damping = body.linear_damping;
        self.angular_damping = body.angular_damping;
        self.friction = body.friction;
        self.restitution = body.restitution;
        Ok((body, perceived))
    }
}

/// How far ahead, in metres, a voxel body with `continuous_collision` looks for
/// contacts at most: a tick at 120 m/s and 60 Hz. It looks only as far as its
/// velocity takes it in the tick, so a slow body pays nothing. Rapier never
/// sweeps a voxel shape against what it flies into; it meets thin things in
/// time only by predicting its contacts.
const LOOK_AHEAD: f64 = 2.0;

/// What the solver keeps of a voxel body beside its rigid body and collider.
pub(crate) struct SolverVoxelBody {
    /// What its pieces take over.
    input: DynamicsVoxelBodyInput,
    pub(crate) cell_size: f64,
    moments: CellMoments,
    motion: VoxelBodyMotion,
    /// Cells seen along each axis, counted when the wind first asks after an
    /// edit.
    silhouette: Option<[u32; 3]>,
    /// The cells block by block, summed when the water first asks after an
    /// edit.
    blocks: Option<Vec<CellBlock>>,
    /// What it collides as in its cells' place.
    pub(crate) surface: Option<BodySurface>,
}

/// Cells along a [`CellBlock`]'s edge.
const BLOCK: i64 = 8;

/// The solid cells of one block of a body's grid.
struct CellBlock {
    /// Its lowest cell.
    min: IVector,
    count: f64,
    /// The sum of its solid cells' centres.
    sum: Vector,
}

impl SolverVoxelBody {
    /// What the body is when nothing moves it kinematically.
    pub(crate) fn body_type(&self) -> RigidBodyType {
        match self.motion {
            VoxelBodyMotion::Fixed => RigidBodyType::Fixed,
            VoxelBodyMotion::Moving => RigidBodyType::Dynamic,
        }
    }

    /// How many solid cells it has.
    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn count(&self) -> usize {
        self.moments.count as usize
    }

    pub(crate) fn volume(&self) -> f64 {
        self.moments.count as f64 * self.cell_size.powi(3)
    }

    /// None for a fixed body, which has no use for it.
    pub(crate) fn mass_properties(&self) -> MassProperties {
        match self.motion {
            VoxelBodyMotion::Fixed => MassProperties::default(),
            VoxelBodyMotion::Moving => self
                .moments
                .mass_properties(self.input.density, self.cell_size),
        }
    }

    /// The part of the body, posed at `pose`, under the water's surface. Water
    /// stands in its holes and hollows. A cell the surface crosses counts by
    /// how much of its height is under.
    pub(crate) fn submerged(
        &mut self,
        world: &PhysicsWorld,
        handle: RigidBodyHandle,
        pose: Pose,
        surface: &WaterSurface,
    ) -> Submerged {
        let voxels = voxels(&self.surface, world, handle);
        let blocks = self.blocks.get_or_insert_with(|| cell_blocks(voxels));
        let up = pose.rotation.inverse() * surface.normal;
        // A cell's half height along the surface's normal, however it is turned.
        let half = 0.5 * self.cell_size * (up.x.abs() + up.y.abs() + up.z.abs());
        let origin = surface.normal.dot(pose.translation);
        let depth = |at: Vector| surface.offset - origin - up.dot(at);
        let (mut cells, mut sum) = (0.0, Vector::ZERO);
        for block in blocks {
            let low = Vector::new(block.min.x as f64, block.min.y as f64, block.min.z as f64);
            let middle = (low + Vector::splat(0.5 * BLOCK as f64)) * self.cell_size;
            let reach = BLOCK as f64 * half;
            if depth(middle) >= reach {
                cells += block.count;
                sum += block.sum;
            } else if depth(middle) > -reach {
                // Only a block the surface crosses is read cell by cell.
                let max = block.min + IVector::splat(BLOCK);
                for voxel in voxels.voxels_in_range(block.min, max) {
                    let under = (0.5 + 0.5 * depth(voxel.center) / half).clamp(0.0, 1.0);
                    cells += under;
                    sum += voxel.center * under;
                }
            }
        }
        if cells <= 0.0 {
            return Submerged::NONE;
        }
        Submerged {
            volume: cells * self.cell_size.powi(3),
            centroid: pose.transform_point(sum / cells),
        }
    }

    /// The faces the body shows the wind: the cells seen along each axis, so
    /// the air goes through a hole.
    pub(crate) fn face(&mut self, world: &PhysicsWorld, handle: RigidBodyHandle) -> Face {
        let seen = *self.silhouette.get_or_insert_with(|| {
            let voxels = voxels(&self.surface, world, handle);
            let [min, max] = voxels.domain();
            let size = [max.x - min.x, max.y - min.y, max.z - min.z];
            // The other two axes of each.
            let sides = [[1, 2], [0, 2], [0, 1]];
            let mut seen = sides.map(|[a, b]| vec![false; (size[a] * size[b]) as usize]);
            for voxel in voxels.voxels() {
                let at = voxel.grid_coords - min;
                let at = [at.x, at.y, at.z];
                for (seen, [a, b]) in seen.iter_mut().zip(sides) {
                    seen[(at[a] + size[a] * at[b]) as usize] = true;
                }
            }
            seen.map(|cells| cells.into_iter().filter(|seen| *seen).count() as u32)
        });
        Face::Block {
            areas: seen.map(|cells| f64::from(cells) * self.cell_size * self.cell_size),
        }
    }
}

fn voxels<'a>(
    surface: &'a Option<BodySurface>,
    world: &'a PhysicsWorld,
    handle: RigidBodyHandle,
) -> &'a Voxels {
    if let Some(surface) = surface {
        return &surface.cells;
    }
    let collider = world.bodies[handle].colliders()[0];
    world.colliders[collider]
        .shape()
        .as_voxels()
        .expect("the collider of a body without a surface is its voxels")
}

fn cell_blocks(voxels: &Voxels) -> Vec<CellBlock> {
    let mut blocks = std::collections::BTreeMap::<[i64; 3], CellBlock>::new();
    for voxel in voxels.voxels() {
        let at = voxel.grid_coords;
        let min = [at.x, at.y, at.z].map(|at| at.div_euclid(BLOCK) * BLOCK);
        let block = blocks.entry(min).or_insert_with(|| CellBlock {
            min: IVector::from(min),
            count: 0.0,
            sum: Vector::ZERO,
        });
        block.count += 1.0;
        block.sum += voxel.center;
    }
    blocks.into_values().collect()
}

pub(crate) fn key(cell: LocalVoxelCoord) -> IVector {
    IVector::new(i64::from(cell.x), i64::from(cell.y), i64::from(cell.z))
}

/// The count and the first and second moments of a set of cells about the
/// grid's origin, in half cells, so every centre is a whole number and the
/// sums are exact.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct CellMoments {
    count: i64,
    first: [i64; 3],
    /// xx, yy, zz, xy, yz, zx.
    second: [i64; 6],
}

/// The axes of each entry of [`CellMoments::second`].
const SECOND: [[usize; 2]; 6] = [[0, 0], [1, 1], [2, 2], [0, 1], [1, 2], [2, 0]];

impl CellMoments {
    fn add(&mut self, cell: LocalVoxelCoord) {
        self.count(cell, 1);
    }

    fn remove(&mut self, cell: LocalVoxelCoord) {
        self.count(cell, -1);
    }

    fn count(&mut self, cell: LocalVoxelCoord, sign: i64) {
        let at = cell.to_array().map(|at| 2 * i64::from(at) + 1);
        self.count += sign;
        for (first, at) in self.first.iter_mut().zip(at) {
            *first += sign * at;
        }
        for (second, [a, b]) in self.second.iter_mut().zip(SECOND) {
            *second += sign * at[a] * at[b];
        }
    }

    /// Mass, centre and inertia of the cells as solid cubes of `cell_size`
    /// metres and `density`.
    fn mass_properties(&self, density: f64, cell_size: f64) -> MassProperties {
        if self.count == 0 {
            return MassProperties::default();
        }
        let count = self.count as f64;
        let half = 0.5 * cell_size;
        let cell_mass = density * cell_size.powi(3);
        let centre = self.first.map(|first| first as f64 / count * half);
        // Moments about the centre, over the count: the whole numbers cancel
        // before anything is rounded.
        let spread = |entry: usize| {
            let [a, b] = SECOND[entry];
            let about = i128::from(self.count) * i128::from(self.second[entry])
                - i128::from(self.first[a]) * i128::from(self.first[b]);
            cell_mass * half * half * (about as f64 / count)
        };
        let [xx, yy, zz, xy, yz, zx] = std::array::from_fn(spread);
        // A cube's own inertia about its centre.
        let own = count * cell_mass * cell_size * cell_size / 6.0;
        let inertia = Matrix::from_cols(
            LocalVector::new(yy + zz + own, -xy, -zx),
            LocalVector::new(-xy, zz + xx + own, -yz),
            LocalVector::new(-zx, -yz, xx + yy + own),
        );
        MassProperties::with_inertia_matrix(vector(centre), count * cell_mass, inertia)
    }
}

/// A body moving as one: where its velocity is measured, and its velocity.
#[derive(Clone, Copy)]
pub(crate) struct Moving {
    centre: Vector,
    linear: Vector,
    angular: Vector,
}

impl Moving {
    pub(crate) fn of(body: &RigidBody) -> Self {
        Self {
            centre: body.position().transform_point(body.local_center_of_mass()),
            linear: body.linvel(),
            angular: body.angvel(),
        }
    }

    /// The velocity of its matter at a place in the world.
    pub(crate) fn at(&self, point: Vector) -> Vector {
        self.linear + self.angular.cross(point - self.centre)
    }
}

/// Which bodies a ray meets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DynamicsRayFilter {
    /// Bodies in any of these collision groups.
    pub collision_mask: u32,
    /// A body the ray passes through, such as the one that shoots.
    pub ignore: Option<DynamicsBodyId>,
}

impl Default for DynamicsRayFilter {
    fn default() -> Self {
        Self {
            collision_mask: u32::MAX,
            ignore: None,
        }
    }
}

/// Where a ray first meets a body.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DynamicsRayHit {
    pub body: DynamicsBodyId,
    /// Metres along the ray; zero when it starts inside.
    pub distance: f64,
    pub point: [f64; 3],
    /// Out of the surface; zero when the ray starts inside.
    pub normal: [f64; 3],
    /// Set for a voxel body.
    pub voxel: Option<DynamicsVoxelHit>,
}

/// Where a ray meets a voxel body, for the next cut.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DynamicsVoxelHit {
    /// The solid cell it hits.
    pub cell: LocalVoxelCoord,
    /// The point in the body's frame, in metres.
    pub local_point: [f64; 3],
}

impl DynamicsSolver {
    /// Insert a voxel body under an identity its caller allocated, standing at
    /// its own pose: fixed while it has support cells, moving without. Returns
    /// the documented rule it broke and went on past, as
    /// [`insert_body`](Self::insert_body) does. A body without a solid cell
    /// has no shape to insert and is refused.
    pub fn insert_voxel_body(
        &mut self,
        mut input: DynamicsVoxelBodyInput,
        body: &VoxelBody,
    ) -> Result<DynamicsPerceived, DynamicsError> {
        let (settings, perceived) = input.admit(body.pose())?;
        let cell_size = body.cell_size();
        if body.solid().count() == 0 || !(cell_size.is_finite() && cell_size > 0.0) {
            return Err(DynamicsError::InvalidBody { body: input.id });
        }
        self.insert_voxels(
            input,
            &settings,
            cell_size,
            body.state().motion(),
            body.solid().iter(),
        );
        Ok(perceived)
    }

    fn insert_voxels(
        &mut self,
        input: DynamicsVoxelBodyInput,
        settings: &DynamicsBodyInput,
        cell_size: f64,
        motion: VoxelBodyMotion,
        cells: impl Iterator<Item = LocalVoxelCoord>,
    ) {
        let mut moments = CellMoments::default();
        let keys: Vec<IVector> = cells
            .map(|cell| {
                moments.add(cell);
                key(cell)
            })
            .collect();
        let voxels = SolverVoxelBody {
            input,
            cell_size,
            moments,
            motion,
            silhouette: None,
            blocks: None,
            surface: None,
        };
        let mut builder = rigid_builder(settings);
        builder.body_type = voxels.body_type();
        if motion == VoxelBodyMotion::Fixed {
            builder = builder.linvel(Vector::ZERO).angvel(Vector::ZERO);
        }
        let collider = contact_material(
            ColliderBuilder::new(SharedShape::voxels(Vector::splat(cell_size), &keys))
                .mass_properties(voxels.mass_properties()),
            settings,
        );
        let (handle, _) = self.world.insert(builder, collider);
        apply_sleep(&mut self.world.bodies[handle], input.sleep);
        look_ahead(&mut self.world, handle, &input);
        self.bodies.insert(input.id, handle);
        self.voxels.insert(input.id, voxels);
    }

    /// Change how a voxel body behaves, and its velocities, in place: its
    /// shape, pose and everything attached to it stay. Returns the documented
    /// rule the input broke and went on past.
    pub fn set_voxel_body_properties(
        &mut self,
        mut input: DynamicsVoxelBodyInput,
    ) -> Result<DynamicsPerceived, DynamicsError> {
        let id = input.id;
        let handle = self.handle(id)?;
        let (settings, perceived) = input.admit(VoxelBodyPose::IDENTITY)?;
        let voxels = self
            .voxels
            .get_mut(&id)
            .ok_or(DynamicsError::InvalidBody { body: id })?;
        voxels.input = input;
        let body = &mut self.world.bodies[handle];
        let collider = &mut self.world.colliders[body.colliders()[0]];
        collider.set_friction(settings.friction);
        collider.set_restitution(settings.restitution);
        collider.set_collision_groups(collision_groups(
            settings.collision_groups,
            settings.collision_mask,
        ));
        collider.set_mass_properties(voxels.mass_properties());
        body.recompute_mass_properties_from_colliders(&self.world.colliders);
        let [x, y, z] = settings.locked_translation_axes;
        body.set_enabled_translations(!x, !y, !z, false);
        let [x, y, z] = settings.locked_rotation_axes;
        body.set_enabled_rotations(!x, !y, !z, false);
        body.set_linvel(
            mask_locked_axes(settings.linear_velocity, settings.locked_translation_axes),
            false,
        );
        body.set_angvel(
            mask_locked_axes(settings.angular_velocity, settings.locked_rotation_axes),
            false,
        );
        body.set_linear_damping(settings.linear_damping);
        body.set_angular_damping(settings.angular_damping);
        body.set_gravity_scale(settings.gravity_scale, false);
        body.enable_ccd(settings.continuous_collision);
        body.set_enabled(settings.enabled);
        apply_sleep(body, input.sleep);
        if input.sleeping {
            body.sleep();
        } else {
            self.world.wake_up(handle, true);
        }
        if self.voxels[&id].surface.is_none() {
            look_ahead(&mut self.world, handle, &input);
        }
        Ok(perceived)
    }

    /// Whether the solver holds `id` as a voxel body.
    pub fn is_voxel_body(&self, id: DynamicsBodyId) -> bool {
        self.voxels.contains_key(&id)
    }

    /// What a voxel body's solid cells weigh, and how that is spread about its
    /// origin: the same whether support holds it now or not.
    pub fn voxel_body_mass(&self, id: DynamicsBodyId) -> Option<(f64, DynamicsMassProperties)> {
        let voxels = self.voxels.get(&id)?;
        let mass = voxels
            .moments
            .mass_properties(voxels.input.density, voxels.cell_size);
        Some((
            mass.mass(),
            DynamicsMassProperties {
                center_of_mass: mass.local_com.to_array(),
                principal_inertia: mass.principal_inertia().to_array(),
                principal_inertia_local_frame: mass.principal_inertia_local_frame.to_array(),
            },
        ))
    }

    /// Where a body stands, as a [`VoxelBody`] says it.
    /// [`VoxelBody::set_pose`] takes this before the body is edited.
    pub fn voxel_body_pose(&self, id: DynamicsBodyId) -> Option<VoxelBodyPose> {
        let pose = self.world.bodies[*self.bodies.get(&id)?].position();
        let at = pose.translation;
        Some(VoxelBodyPose {
            translation: WorldPos::new(at.x, at.y, at.z),
            rotation: pose.rotation.to_array(),
        })
    }

    /// Carry out one committed edit of a voxel body: clear the cells that
    /// left, give the survivor the mass and balance of the cells that stayed,
    /// free it when its support went, and insert each piece that came loose
    /// under the identity `children` has for it, in the record's order.
    ///
    /// Each piece takes over the parent's behaviour and, at its own centre of
    /// mass, the velocity the parent's matter had there before the edit. What
    /// touched the body wakes. An impulse from the same blast follows with
    /// [`apply_impulse_at_point`](Self::apply_impulse_at_point), which needs
    /// no step in between.
    ///
    /// The pieces are placed from where the solver has the parent, which is
    /// the record's `pose` when the body took it before the edit. Repainted
    /// cells change nothing here. A body with no cell left is removed with
    /// every joint and rope on it; returns those ropes' identities.
    pub fn edit_voxel_body(
        &mut self,
        id: DynamicsBodyId,
        edit: &VoxelBodyEdit,
        children: &[DynamicsBodyId],
    ) -> Result<Vec<u64>, DynamicsError> {
        let handle = self.handle(id)?;
        let Some(voxels) = self
            .voxels
            .get_mut(&id)
            .filter(|_| children.len() == edit.children.len())
        else {
            return Err(DynamicsError::InvalidBody { body: id });
        };
        if edit.vacated.is_empty() {
            return Ok(Vec::new());
        }

        let body = &self.world.bodies[handle];
        let pose = *body.position();
        let before = Moving::of(body);
        let (input, cell_size) = (voxels.input, voxels.cell_size);

        let mut pieces = vec![Vec::new(); children.len()];
        for vacated in &edit.vacated {
            voxels.moments.remove(vacated.cell);
            if let VacatedTo::Child(child) = vacated.to {
                let (at, offset) = (vacated.cell, edit.children[child as usize].offset);
                pieces[child as usize].push(LocalVoxelCoord::new(
                    at.x - offset.x,
                    at.y - offset.y,
                    at.z - offset.z,
                ));
            }
        }

        let ropes = if voxels.moments.count == 0 {
            self.remove_body(id)
        } else {
            voxels.silhouette = None;
            voxels.blocks = None;
            voxels.motion = edit.after.map_or(voxels.motion, |after| after.motion());
            let body = &mut self.world.bodies[handle];
            let collider = &mut self.world.colliders[body.colliders()[0]];
            if let Some(surface) = &mut voxels.surface {
                for vacated in &edit.vacated {
                    surface.clear(vacated.cell);
                }
            } else {
                let shape = collider
                    .shape_mut()
                    .as_voxels_mut()
                    .expect("the collider of a body without a surface is its voxels");
                for vacated in &edit.vacated {
                    shape.set_voxel(key(vacated.cell), false);
                }
            }
            collider.set_mass_properties(voxels.mass_properties());
            body.recompute_mass_properties_from_colliders(&self.world.colliders);
            if !body.is_kinematic() {
                body.set_body_type(voxels.body_type(), true);
            }
            let velocity = before.at(body.center_of_mass());
            body.set_linvel(
                mask_locked_axes(velocity.to_array(), input.locked_translation_axes),
                true,
            );
            Vec::new()
        };

        for ((piece, child), &id) in pieces.into_iter().zip(&edit.children).zip(children) {
            let mut moments = CellMoments::default();
            piece.iter().for_each(|&cell| moments.add(cell));
            let offset = child.offset.to_array().map(|at| f64::from(at) * cell_size);
            let at = Pose::from_parts(pose.transform_point(vector(offset)), pose.rotation);
            let centre = moments.mass_properties(1.0, cell_size).local_com;
            let input = DynamicsVoxelBodyInput {
                id,
                linear_velocity: before.at(at.transform_point(centre)).to_array(),
                angular_velocity: before.angular.to_array(),
                sleeping: false,
                ..input
            };
            let settings = input.as_body(VoxelBodyPose {
                translation: WorldPos::new(at.translation.x, at.translation.y, at.translation.z),
                rotation: at.rotation.to_array(),
            });
            self.insert_voxels(
                input,
                &settings,
                cell_size,
                child.state.motion(),
                piece.into_iter(),
            );
        }
        Ok(ropes)
    }

    /// The nearest enabled body along a ray from `origin`, within `distance`
    /// metres of it, by every body's current shape and pose: an edit or a move
    /// since the last step counts. The static environment is not in it. `None`
    /// also for a ray without a direction.
    pub fn cast_ray(
        &self,
        origin: [f64; 3],
        direction: [f64; 3],
        distance: f64,
        filter: DynamicsRayFilter,
    ) -> Option<DynamicsRayHit> {
        let ray = Ray::new(vector(origin), vector(direction).try_normalize()?);
        let mut nearest: Option<DynamicsRayHit> = None;
        for (&id, &handle) in &self.bodies {
            let body = &self.world.bodies[handle];
            if !body.is_enabled() || filter.ignore == Some(id) {
                continue;
            }
            let pose = body.position();
            let surface = self.voxels.get(&id).and_then(|body| body.surface.as_ref());
            for &collider in body.colliders() {
                let collider = &self.world.colliders[collider];
                let groups: InteractionGroups = collider.collision_groups();
                let reach = nearest.map_or(distance, |hit| hit.distance);
                // A collider follows a moved body only in the next step.
                let place = &(pose * collider.position_wrt_parent().unwrap_or(&Pose::IDENTITY));
                if groups.memberships.bits() & filter.collision_mask == 0
                    || !collider
                        .shape()
                        .compute_bounding_sphere(place)
                        .intersects_local_ray(&ray, reach)
                {
                    continue;
                }
                if let Some(surface) = surface {
                    let local = ray.inverse_transform_by(pose);
                    if let Some(hit) = surface.cast_ray(&local, reach) {
                        nearest = Some(DynamicsRayHit {
                            body: id,
                            distance: hit.distance,
                            point: ray.point_at(hit.distance).to_array(),
                            normal: pose.transform_vector(hit.normal).to_array(),
                            voxel: Some(DynamicsVoxelHit {
                                cell: hit.cell,
                                local_point: local.point_at(hit.distance).to_array(),
                            }),
                        });
                    }
                    continue;
                }
                let Some(hit) = collider
                    .shape()
                    .cast_ray_and_get_normal(place, &ray, reach, true)
                else {
                    continue;
                };
                let point = ray.point_at(hit.time_of_impact);
                let voxel = collider.shape().as_voxels().and_then(|voxels| {
                    let cell = voxels.voxel_at_flat_id(hit.subshape)?;
                    Some(DynamicsVoxelHit {
                        cell: LocalVoxelCoord::new(cell.x as u32, cell.y as u32, cell.z as u32),
                        local_point: pose.inverse_transform_point(point).to_array(),
                    })
                });
                nearest = Some(DynamicsRayHit {
                    body: id,
                    distance: hit.time_of_impact,
                    point: point.to_array(),
                    normal: hit.normal.to_array(),
                    voxel,
                });
            }
        }
        nearest
    }
}

/// See [`LOOK_AHEAD`].
fn look_ahead(world: &mut PhysicsWorld, handle: RigidBodyHandle, input: &DynamicsVoxelBodyInput) {
    world.bodies[handle].set_soft_ccd_prediction(if input.continuous_collision {
        LOOK_AHEAD
    } else {
        0.0
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use parry3d_f64::shape::AxisMask;

    /// Moments kept through additions and removals give Parry's own answer for
    /// the cells that are left, wherever they are in the grid.
    #[test]
    fn mass_follows_the_cells_that_are_left_exactly() {
        let l = LocalVoxelCoord::new;
        let mut moments = CellMoments::default();
        let mut left = Vec::new();
        for z in 40..49 {
            for y in 0..13 {
                for x in 90..101 {
                    moments.add(l(x, y, z));
                    if (x * 7 + y * 3 + z * 5) % 4 != 0 && x + y > 95 {
                        left.push(l(x, y, z));
                    }
                }
            }
        }
        for z in 40..49 {
            for y in 0..13 {
                for x in 90..101 {
                    if !left.contains(&l(x, y, z)) {
                        moments.remove(l(x, y, z));
                    }
                }
            }
        }
        let mut fresh = CellMoments::default();
        left.iter().for_each(|&cell| fresh.add(cell));
        assert_eq!(moments, fresh);

        let keys: Vec<_> = left.iter().map(|&cell| key(cell)).collect();
        let expected =
            MassProperties::from_voxels(700.0, &Voxels::new(Vector::splat(0.125), &keys));
        let actual = moments.mass_properties(700.0, 0.125);
        assert!((actual.mass() / expected.mass() - 1.0).abs() < 1e-12);
        assert!((actual.local_com - expected.local_com).length() < 1e-9);
        let (actual, expected) = (
            actual.reconstruct_inertia_matrix(),
            expected.reconstruct_inertia_matrix(),
        );
        for column in 0..3 {
            let apart = (actual.col(column) - expected.col(column)).length();
            assert!(apart < 1e-9 * expected.col(column).length(), "{apart}");
        }
    }

    /// The shape knows which faces of every cell are free, however it came to
    /// have these cells: contacts leave the covered ones out. Two shapes side
    /// by side told of each other's changes know it of each other's cells too.
    #[test]
    fn a_shape_knows_the_free_faces_of_its_cells_through_edits() {
        const ROUNDS: [i64; 9] = [0, 1, 2, 4, 6, 5, 3, 1, 0];
        let solid = |round: i64, [x, y, z]: [i64; 3]| {
            (0..19).contains(&x)
                && (0..17).contains(&y)
                && (0..9).contains(&z)
                && (x * 7 + y * 3 + z * 5 + x * y) % 6 >= round
        };
        let cells =
            || (0..19).flat_map(|x| (0..17).flat_map(move |y| (0..9).map(move |z| [x, y, z])));
        let check = |shape: &Voxels, round: i64, cell: [i64; 3]| {
            let state = shape.voxel_state(IVector::from(cell));
            if !solid(round, cell) {
                assert!(state.is_none_or(|state| state.is_empty()));
                return;
            }
            let mut free = AxisMask::empty();
            for (axis, up, down) in [
                (0, AxisMask::X_POS, AxisMask::X_NEG),
                (1, AxisMask::Y_POS, AxisMask::Y_NEG),
                (2, AxisMask::Z_POS, AxisMask::Z_NEG),
            ] {
                for (step, face) in [(1, up), (-1, down)] {
                    let mut beside = cell;
                    beside[axis] += step;
                    free.set(face, !solid(round, beside));
                }
            }
            assert_eq!(state.unwrap().free_faces(), free, "round {round}, {cell:?}");
        };
        let size = Vector::splat(0.125);
        let whole: Vec<_> = cells()
            .filter(|cell| solid(0, *cell))
            .map(IVector::from)
            .collect();
        let mut one = Voxels::new(size, &whole);
        // The same cells with every other chunk in the second of two shapes.
        let second = |[x, y, z]: [i64; 3]| (x / 8 + y / 8 + z / 8) % 2 == 1;
        let mut two = [Voxels::new(size, &[]), Voxels::new(size, &[])];
        for round in ROUNDS {
            for cell in cells() {
                let (key, fill) = (IVector::from(cell), solid(round, cell));
                one.set_voxel(key, fill);
                let [first, other] = &mut two;
                let (mine, its) = if second(cell) {
                    (other, first)
                } else {
                    (first, other)
                };
                if mine.set_voxel(key, fill).is_empty() == fill {
                    mine.propagate_voxel_change(its, key, IVector::ZERO);
                }
            }
            // As well as which chunks they are in, and how much of each.
            let filled = || {
                cells()
                    .filter(|cell| solid(round, *cell))
                    .map(IVector::from)
            };
            assert_eq!(one.voxels().count(), filled().count());
            if let Some(low) = filled().reduce(|a, b| a.min(b)) {
                let high = filled().reduce(|a, b| a.max(b)).unwrap() + IVector::ONE;
                assert_eq!(one.local_aabb().mins, low.as_dvec3() * size);
                assert_eq!(one.local_aabb().maxs, high.as_dvec3() * size);
            }
            for cell in cells() {
                check(&one, round, cell);
                check(&two[usize::from(second(cell))], round, cell);
            }
        }
    }

    /// Reading only the blocks the surface crosses cell by cell gives what
    /// reading every cell does, at any depth and turn.
    #[test]
    fn water_reads_the_same_block_by_block() {
        let dims = core_space::ChunkDims::new(20, 13, 9).unwrap();
        let mut values = vec![core_voxel::VoxelValue::solid_raw(1); dims.volume() as usize];
        for (at, value) in values.iter_mut().enumerate() {
            if (at * 7 + at / 20) % 5 == 0 {
                *value = core_voxel::VoxelValue::EMPTY;
            }
        }
        let half = std::f64::consts::FRAC_1_SQRT_2;
        for rotation in [[0.0, 0.0, 0.0, 1.0], [0.6 * half, 0.0, 0.8 * half, half]] {
            let pose = VoxelBodyPose {
                translation: WorldPos::new(3.0, -1.0, 2.0),
                rotation,
            };
            let body = VoxelBody::new(dims, 0.125, &values)
                .unwrap()
                .with_pose(pose);
            let id = DynamicsBodyId(1);
            let mut solver = DynamicsSolver::new([0.0; 3]);
            let input = DynamicsVoxelBodyInput::new(id, 500.0);
            solver.insert_voxel_body(input, &body).unwrap();
            let handle = solver.bodies[&id];
            for step in 0..60 {
                let surface = -4.0 + 0.1 * f64::from(step);
                let (mut cells, mut sum) = (0.0, Vector::ZERO);
                for voxel in voxels(&None, &solver.world, handle).voxels() {
                    let at = solver.world.bodies[handle]
                        .position()
                        .transform_point(voxel.center);
                    let up = solver.world.bodies[handle].rotation().inverse() * Vector::Y;
                    let reach = 0.0625 * (up.x.abs() + up.y.abs() + up.z.abs());
                    let under = ((surface - at.y + reach) / (2.0 * reach)).clamp(0.0, 1.0);
                    cells += under;
                    sum += at * under;
                }
                let voxel_body = solver.voxels.get_mut(&id).unwrap();
                let pose = *solver.world.bodies[handle].position();
                let surface = WaterSurface::level(surface);
                let read = voxel_body.submerged(&solver.world, handle, pose, &surface);
                assert!((read.volume - cells * 0.125_f64.powi(3)).abs() < 1e-9);
                assert!(cells == 0.0 || (read.centroid - sum / cells).length() < 1e-9);
            }
        }
    }
}
