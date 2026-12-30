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
//! Every solid cell is a solid cube of its material's density, or of the
//! body's own where the material has none ([`crate::cell_mass`]). An edit takes
//! away exactly the cells that left and weighs again those it repainted,
//! without reading the ones that stayed. The collider carries the whole mass;
//! the rigid body adds none. A fixed body carries none until its support goes.
//!
//! # Edits
//!
//! [`DynamicsSolver::edit_voxel_body`] applies one [`VoxelBodyEdit`]. The
//! survivor keeps its rigid body, so its joints, ropes and identity hold, and
//! every piece moves on as the matter in it was moving: a point of the body
//! has the same velocity just before and just after the cut.
//!
//! A body with a surface collides as that ([`crate::voxel_surface`]).

use std::sync::Arc;

use core_space::{LocalVoxelCoord, WorldPos};
use core_voxel::VoxelValue;
use parry3d_f64::math::IVector;
use parry3d_f64::query::Ray;
use parry3d_f64::shape::Voxels;
use rapier3d_f64::prelude::{
    Collider, ColliderBuilder, InteractionGroups, MassProperties, PhysicsWorld, Pose, QueryFilter,
    RigidBody, RigidBodyHandle, RigidBodyType, SharedShape, Vector,
};
use svc_volume::{
    VacatedCell, VacatedTo, VoxelBody, VoxelBodyEdit, VoxelBodyKind, VoxelBodyMotion, VoxelBodyPose,
};

use crate::cell_mass::{CellMass, DynamicsVoxelWeight};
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
/// fixed are the [`VoxelBody`]'s own, and its mass is its cells'. Its pieces
/// take all of this over, apart from the velocities.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DynamicsVoxelBodyInput {
    pub id: DynamicsBodyId,
    /// Kilograms per cubic metre of a solid cell whose material has no
    /// [`DynamicsVoxelWeight`].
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
    mass: CellMass,
    motion: VoxelBodyMotion,
    /// Cells seen along each axis, counted when the wind first asks after an
    /// edit.
    silhouette: Option<[u32; 3]>,
    /// The cells block by block, summed when the water first asks after an
    /// edit.
    blocks: Option<Vec<CellBlock>>,
    /// What it collides as in its cells' place.
    pub(crate) surface: Option<BodySurface>,
    /// What it weighed when an edit last woke it.
    woke_at: f64,
}

/// An edit wakes a body that has come to weigh this share more or less since
/// one last did. Embers eat a cell of a beam at a time.
const WAKES_AT_WEIGHT: f64 = 0.02;
/// Up to so many cells taken from a body are looked for where it touches others.
const FEW_CELLS: usize = 64;
/// So near a cell a contact is on it, in cells from the cell's middle.
const AT_CELL: f64 = 1.0;

/// Cells along a [`CellBlock`]'s edge.
const BLOCK: i64 = 8;

/// The solid cells of one block of a body's grid.
struct CellBlock {
    /// Its lowest cell.
    min: IVector,
    count: f64,
    /// The sum of its solid cells' centres.
    sum: Vector,
    /// Which cells are solid: a bit for each along x, by y and then z.
    rows: [[u8; BLOCK as usize]; BLOCK as usize],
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
        self.mass.count() as usize
    }

    pub(crate) fn volume(&self) -> f64 {
        self.mass.count() as f64 * self.cell_size.powi(3)
    }

    /// None for a fixed body, which has no use for it.
    pub(crate) fn mass_properties(&self) -> MassProperties {
        match self.motion {
            VoxelBodyMotion::Fixed => MassProperties::default(),
            VoxelBodyMotion::Moving => self.mass.properties(self.input.density, self.cell_size),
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
        let read = || cell_blocks(voxels(&self.surface, world, handle));
        let blocks = self.blocks.get_or_insert_with(read);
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
                let first = (low + Vector::splat(0.5)) * self.cell_size;
                for (z, layer) in block.rows.iter().enumerate() {
                    for (y, &row) in layer.iter().enumerate() {
                        let mut row = row;
                        while row != 0 {
                            let x = row.trailing_zeros();
                            row &= row - 1;
                            let at = Vector::new(f64::from(x), y as f64, z as f64);
                            let centre = first + at * self.cell_size;
                            let under = (0.5 + 0.5 * depth(centre) / half).clamp(0.0, 1.0);
                            cells += under;
                            sum += centre * under;
                        }
                    }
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
            rows: Default::default(),
        });
        let [x, y, z] = [at.x, at.y, at.z].map(|at| at.rem_euclid(BLOCK) as usize);
        block.rows[z][y] |= 1 << x;
        block.count += 1.0;
        block.sum += voxel.center;
    }
    blocks.into_values().collect()
}

pub(crate) fn key(cell: LocalVoxelCoord) -> IVector {
    IVector::new(i64::from(cell.x), i64::from(cell.y), i64::from(cell.z))
}

/// What a set of cells collides as and weighs.
#[derive(Clone)]
struct Form {
    /// Shared by the bodies of a kind; the first edit of one copies it.
    shape: SharedShape,
    mass: CellMass,
}

impl Form {
    fn of(
        cell_size: f64,
        mut mass: CellMass,
        cells: impl Iterator<Item = (LocalVoxelCoord, VoxelValue)>,
    ) -> Self {
        let keys: Vec<IVector> = cells
            .map(|(cell, value)| {
                mass.add(cell, value);
                key(cell)
            })
            .collect();
        let shape = SharedShape::voxels(Vector::splat(cell_size), &keys);
        Self { shape, mass }
    }
}

/// The forms of the kinds that have a body in the world, by the weights their
/// materials have.
#[derive(Default)]
pub(crate) struct KindForms(Vec<(VoxelBodyKind, Vec<DynamicsVoxelWeight>, Form)>);

impl KindForms {
    fn form(
        &mut self,
        kind: VoxelBodyKind,
        weights: &[DynamicsVoxelWeight],
        make: impl FnOnce() -> Form,
    ) -> Form {
        let known = (self.0.iter()).find(|(of, with, _)| *of == kind && with == weights);
        if let Some((.., form)) = known {
            return form.clone();
        }
        // Those only this list still has are of no use to a body.
        self.0
            .retain(|(.., form)| Arc::strong_count(&form.shape.0) > 1);
        let form = make();
        self.0.push((kind, weights.to_vec(), form.clone()));
        form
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
    pub(crate) const STILL: Self = Self {
        centre: Vector::ZERO,
        linear: Vector::ZERO,
        angular: Vector::ZERO,
    };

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
        input: DynamicsVoxelBodyInput,
        body: &VoxelBody,
    ) -> Result<DynamicsPerceived, DynamicsError> {
        self.insert_weighed_voxel_body(input, body, &[])
    }

    /// [`insert_voxel_body`](Self::insert_voxel_body), with a density of their
    /// own for the materials in `weights`: in this body and in all that comes
    /// off it.
    pub fn insert_weighed_voxel_body(
        &mut self,
        mut input: DynamicsVoxelBodyInput,
        body: &VoxelBody,
        weights: &[DynamicsVoxelWeight],
    ) -> Result<DynamicsPerceived, DynamicsError> {
        let (settings, perceived) = input.admit(body.pose())?;
        let cell_size = body.cell_size();
        if body.solid().count() == 0 || !(cell_size.is_finite() && cell_size > 0.0) {
            return Err(DynamicsError::InvalidBody { body: input.id });
        }
        let form = || {
            let cells = body.solid().iter().map(|cell| (cell, body.value(cell)));
            Form::of(cell_size, CellMass::new(weights), cells)
        };
        let form = match body.kind() {
            Some(kind) => self.voxel_kinds.form(kind, weights, form),
            None => form(),
        };
        self.insert_voxels(input, &settings, cell_size, body.state().motion(), form);
        Ok(perceived)
    }

    fn insert_voxels(
        &mut self,
        input: DynamicsVoxelBodyInput,
        settings: &DynamicsBodyInput,
        cell_size: f64,
        motion: VoxelBodyMotion,
        Form { shape, mass }: Form,
    ) {
        let mut voxels = SolverVoxelBody {
            input,
            cell_size,
            mass,
            motion,
            silhouette: None,
            blocks: None,
            surface: None,
            woke_at: 0.0,
        };
        voxels.woke_at = voxels.mass_properties().mass();
        let mut builder = rigid_builder(settings);
        builder.body_type = voxels.body_type();
        if motion == VoxelBodyMotion::Fixed {
            builder = builder.linvel(Vector::ZERO).angvel(Vector::ZERO);
        }
        let collider = contact_material(
            ColliderBuilder::new(shape).mass_properties(voxels.mass_properties()),
            settings,
        );
        let (handle, _) = self.world.insert(builder, collider);
        self.still.change(handle);
        apply_sleep(&mut self.world.bodies[handle], input.sleep);
        look_ahead(&mut self.world, handle, &input);
        self.sync_body_bvh(handle, true);
        self.bodies.insert(input.id, handle);
        self.voxels.insert(input.id, voxels);
        self.come_to_float(input.id);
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
        self.still.change(handle);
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
        self.note_moving(handle);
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
            .mass
            .properties(voxels.input.density, voxels.cell_size);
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

    /// Whether a body touches anything at one of the cells an edit takes from
    /// it, as far as is worth looking, and which bodies.
    fn touched_at(
        &self,
        id: DynamicsBodyId,
        vacated: &[VacatedCell],
    ) -> Option<Vec<RigidBodyHandle>> {
        let (handle, voxels) = (*self.bodies.get(&id)?, self.voxels.get(&id)?);
        let rigid = &self.world.bodies[handle];
        let at_one = |point: Vector| {
            let point = rigid.position().inverse_transform_point(point) / voxels.cell_size;
            (vacated.iter()).any(|vacated| {
                let middle = vector(vacated.cell.to_array().map(|at| f64::from(at) + 0.5));
                (point - middle).abs().max_element() <= AT_CELL
            })
        };
        let part = rigid.colliders()[0];
        let mut touched = vacated.len() > FEW_CELLS;
        let mut others = Vec::new();
        for pair in self.world.contact_pairs_with(part) {
            let there = vacated.len() > FEW_CELLS
                || pair.solver_manifolds().iter().any(|manifold| {
                    let data = &manifold.data;
                    data.solver_contacts.iter().any(|contact| {
                        let (first, second) =
                            data.solver_contact_world_points(contact, &self.world.bodies);
                        at_one(if data.rigid_body1 == Some(handle) {
                            first
                        } else {
                            second
                        })
                    })
                });
            if there {
                touched = true;
                let other = if pair.collider1 == part {
                    pair.collider2
                } else {
                    pair.collider1
                };
                others.extend(self.world.colliders.get(other).and_then(Collider::parent));
            }
        }
        touched.then_some(others)
    }

    /// Carry out one committed edit of a voxel body: clear the cells that
    /// left, give the survivor the mass and balance of the cells that stayed,
    /// free it when its support went, and insert each piece that came loose
    /// under the identity `children` has for it, in the record's order.
    ///
    /// Each piece takes over the parent's behaviour and, at its own centre of
    /// mass, the velocity the parent's matter had there before the edit. The
    /// body wakes, unless all it lost was a few cells that touched nothing and
    /// weigh next to nothing, and with it what they touched. An impulse from the same blast follows with
    /// [`apply_impulse_at_point`](Self::apply_impulse_at_point), which needs
    /// no step in between.
    ///
    /// The pieces are placed from where the solver has the parent, which is
    /// the record's `pose` when the body took it before the edit. Repainted
    /// cells weigh what their new material does, which wakes the body if that
    /// is another weight, and change nothing else. A body with no cell left is
    /// removed with every joint and rope on it; returns those ropes' identities.
    pub fn edit_voxel_body(
        &mut self,
        id: DynamicsBodyId,
        edit: &VoxelBodyEdit,
        children: &[DynamicsBodyId],
    ) -> Result<Vec<u64>, DynamicsError> {
        let handle = self.handle(id)?;
        let touched = self.touched_at(id, &edit.vacated);
        let Some(voxels) = self
            .voxels
            .get_mut(&id)
            .filter(|_| children.len() == edit.children.len())
        else {
            return Err(DynamicsError::InvalidBody { body: id });
        };
        let mut reweighed = false;
        for paint in &edit.repainted {
            reweighed |= voxels.mass.repaint(paint.cell, paint.before, paint.after);
        }
        if edit.vacated.is_empty() && !reweighed && !edit.freed() {
            return Ok(Vec::new());
        }

        let body = &self.world.bodies[handle];
        let pose = *body.position();
        let before = Moving::of(body);
        let (input, cell_size) = (voxels.input, voxels.cell_size);

        let mut pieces = vec![Vec::new(); children.len()];
        for vacated in &edit.vacated {
            voxels.mass.remove(vacated.cell, vacated.before);
            if let VacatedTo::Child(child) = vacated.to {
                let (at, offset) = (vacated.cell, edit.children[child as usize].offset);
                let cell = LocalVoxelCoord::new(at.x - offset.x, at.y - offset.y, at.z - offset.z);
                pieces[child as usize].push((cell, vacated.value));
            }
        }

        let nothing = voxels.mass.emptied();
        let ropes = if voxels.mass.count() == 0 {
            self.remove_body(id)
        } else {
            if !edit.vacated.is_empty() {
                voxels.silhouette = None;
                voxels.blocks = None;
            }
            let motion = edit.after.map_or(voxels.motion, |after| after.motion());
            let freed = std::mem::replace(&mut voxels.motion, motion) != motion;
            let properties = voxels.mass_properties();
            // It may stand no more as it stood.
            let otherwise = (properties.mass() - voxels.woke_at).abs()
                > WAKES_AT_WEIGHT * voxels.woke_at
                || freed;
            let wakes =
                touched.is_some() || otherwise || !children.is_empty() || voxels.surface.is_some();
            let body = &mut self.world.bodies[handle];
            let part = body.colliders()[0];
            if wakes {
                voxels.woke_at = properties.mass();
                self.still.change(handle);
            } else {
                self.still.reshape(part);
            }
            let collider = &mut self.world.colliders[part];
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
            collider.set_mass_properties(properties);
            // Rapier would wake all it touches: a chip off one piece of a heap
            // woke the thirty around it (#12818).
            collider.change_apart();
            body.recompute_mass_properties_from_colliders(&self.world.colliders);
            if !body.is_kinematic() {
                body.set_body_type(voxels.body_type(), true);
            }
            let velocity = before.at(body.center_of_mass());
            body.set_linvel(
                mask_locked_axes(velocity.to_array(), input.locked_translation_axes),
                wakes,
            );
            if wakes {
                for body in touched.into_iter().flatten().chain([handle]) {
                    self.world.wake_up(body, true);
                }
            }
            self.sync_body_bvh(handle, false);
            Vec::new()
        };

        for ((piece, child), &id) in pieces.into_iter().zip(&edit.children).zip(children) {
            let form = Form::of(cell_size, nothing.clone(), piece.into_iter());
            let offset = child.offset.to_array().map(|at| f64::from(at) * cell_size);
            let at = Pose::from_parts(pose.transform_point(vector(offset)), pose.rotation);
            let centre = form.mass.properties(input.density, cell_size).local_com;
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
            self.insert_voxels(input, &settings, cell_size, child.state.motion(), form);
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
        let candidate_id = |collider: &Collider| {
            let parent = collider.parent()?;
            let body = self.world.bodies.get(parent)?;
            if !body.is_enabled() {
                return None;
            }
            let id = crate::dynamics::dynamic_id(body.user_data)?;
            if filter.ignore == Some(id) {
                return None;
            }
            let groups: InteractionGroups = collider.collision_groups();
            (groups.memberships.bits() & filter.collision_mask != 0).then_some(id)
        };
        let is_surface = |id: DynamicsBodyId| {
            self.surface_body_count > 0 && self.voxels.get(&id).is_some_and(|v| v.surface.is_some())
        };
        let non_surface = |_: rapier3d_f64::prelude::ColliderHandle, collider: &Collider| {
            candidate_id(collider).is_some_and(|id| !is_surface(id))
        };
        let mut nearest: Option<DynamicsRayHit> = self
            .world
            .query_pipeline_with_filter(QueryFilter::new().predicate(&non_surface))
            .cast_ray_and_get_normal(&ray, distance, true)
            .and_then(|(ch, hit)| {
                let collider = self.world.colliders.get(ch)?;
                let parent = collider.parent()?;
                let body = self.world.bodies.get(parent)?;
                let id = crate::dynamics::dynamic_id(body.user_data)?;
                let pose = body.position();
                let point = ray.point_at(hit.time_of_impact);
                let voxel = collider.shape().as_voxels().and_then(|voxels| {
                    let cell = voxels.voxel_at_flat_id(hit.subshape)?;
                    Some(DynamicsVoxelHit {
                        cell: LocalVoxelCoord::new(cell.x as u32, cell.y as u32, cell.z as u32),
                        local_point: pose.inverse_transform_point(point).to_array(),
                    })
                });
                Some(DynamicsRayHit {
                    body: id,
                    distance: hit.time_of_impact,
                    point: point.to_array(),
                    normal: hit.normal.to_array(),
                    voxel,
                })
            });
        if self.surface_body_count > 0 {
            let mut reach = nearest.map_or(distance, |hit| hit.distance);
            let surface_only = |_: rapier3d_f64::prelude::ColliderHandle, collider: &Collider| {
                candidate_id(collider).is_some_and(is_surface)
            };
            let qp = self
                .world
                .query_pipeline_with_filter(QueryFilter::new().predicate(&surface_only));
            for (_, collider, _) in qp.intersect_ray(ray, reach, true) {
                let Some(id) = candidate_id(collider) else {
                    continue;
                };
                let Some(surface) = self.voxels.get(&id).and_then(|v| v.surface.as_ref()) else {
                    continue;
                };
                let Some(pose) = collider
                    .parent()
                    .and_then(|p| Some(self.world.bodies.get(p)?.position()))
                else {
                    continue;
                };
                let local = ray.inverse_transform_by(pose);
                if let Some(hit) = surface.cast_ray(&local, reach) {
                    reach = hit.distance;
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
