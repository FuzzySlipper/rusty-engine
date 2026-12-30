//! Voxel bodies drawn as meshes, of cubes or on the surface they have.
//!
//! A body has one root at its pose and a mesh for each block of its grid that
//! shows a face; a small body is one block. Moving a body updates its root
//! alone. An edit builds again only the blocks that read a changed cell, one
//! cell away or [`BROKEN_SURFACE_REACH`] for a surface
//! ([`VoxelBodyEdit::tiles_reading`]), and a block without a face left loses
//! its mesh.
//!
//! Bodies of a kind ([`VoxelBody::kind`]) in one look are drawn with one mesh,
//! made for the first of them, until an edit makes one a body of its own.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use core_space::{LocalVoxelCoord, LocalVoxelRegion, VoxelCoord};
use engine_spatial::{
    make_relief, VoxelBodies, VoxelBody, VoxelBodyEdit, VoxelBodyId, VoxelBodyKind,
    BROKEN_SURFACE_REACH,
};
use render_model::{
    Geometry, Material, MeshAttribute, MeshAttributeKind, MeshAttributeName, MeshBoundsDescriptor,
    MeshBufferLayout, MeshCollisionPolicy, MeshGroupDescriptor, MeshIndexWidth, MeshMaterialSlot,
    MeshPayloadDescriptor, MeshPayloadSource, MeshProvenance, MeshTextureSpace, RenderDiff,
    RenderHandle, RenderMaterialDescriptor, RenderNode, StaticMeshAsset,
    StaticMeshInstanceDescriptor, Transform,
};
use svc_mesh::{
    mesh_relief_region, mesh_surface_region, MeshError, MeshGroup, Reliefs, SurfaceMeshOptions,
    VoxelMesh, CUBE_REGION_MAX_EDGE, RELIEF_REACH,
};
use svc_volume::VoxelChunk;

use crate::voxel::{
    cube_faces_source, draw_groups, drawn_non_occluding_slots, placed_tile_coordinates,
    voxel_attributes, TiledGroup,
};
use crate::{
    voxel_body_drawing::{transform, Place},
    RenderHandleNamespace, StableHandleRegistry, VoxelBodyLook,
};

/// The mesh every block is an instance of, for its materials by catalog id: an
/// empty one, so a block draws nothing until its own mesh replaces it.
const EMPTY_ASSET: &str = "mesh/voxel-body-region";

/// The edge of a body's mesh blocks, in cells. A shorter one meshes and sends
/// less for an edit and draws more meshes: 16 costs a firefight's frame what 32
/// does, and a constantly perforated block about half. A body no longer than two
/// of them along any side is one block: a crowd of fallen pieces costs by its
/// meshes, and few of them are cut again.
pub const VOXEL_BODY_REGION_EDGE: u32 = 16;

/// The same for the mesh the bodies of a kind share. With relief its half cubes
/// are as many as a mesh of cubes is long.
const KIND_REGION_EDGE: u32 = CUBE_REGION_MAX_EDGE;
const KIND_RELIEF_EDGE: u32 = svc_cube_faces::MAX_EDGE / 2;

/// What meshing bodies' blocks did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VoxelBodyMeshReadout {
    /// Blocks meshed, those that showed no face included.
    pub meshed_regions: u32,
    pub published_meshes: u32,
    pub released_meshes: u32,
    pub triangles: u64,
    /// Material slots the published meshes use that their look has no material
    /// for: they draw in the fallback colour.
    pub unbound_slots: BTreeSet<u16>,
}

/// A look's materials as its blocks' slots: `materials[slot]`, and one slot
/// past them for a cell without one.
#[derive(Debug)]
struct BoundLook {
    /// Of all the looks there were.
    number: u64,
    look: Arc<VoxelBodyLook>,
    materials: Vec<String>,
}

/// Each slot's tile repeat, for the materials that have one.
pub(crate) type Periods = BTreeMap<u16, f64>;

impl BoundLook {
    fn new(number: u64, look: Arc<VoxelBodyLook>) -> Self {
        let named: BTreeSet<_> = look
            .materials
            .values()
            .chain(look.face_materials.values())
            .collect();
        let materials = named.into_iter().cloned().collect();
        Self {
            number,
            look,
            materials,
        }
    }

    fn periods<'m>(
        &self,
        material: impl Fn(&str) -> Option<&'m RenderMaterialDescriptor>,
    ) -> Periods {
        (0..)
            .zip(&self.materials)
            .filter_map(|(slot, id)| Some((slot, material(id)?.voxel_tile_period()?)))
            .collect()
    }

    /// The slot a group draws with; `None` for one without a material.
    fn slot(&self, group: &MeshGroup) -> Option<u16> {
        let id = self
            .look
            .material(group.material_slot, group.state, group.direction?)?;
        let at = self
            .materials
            .binary_search_by(|known| known.as_str().cmp(id));
        at.ok().map(|at| at as u16)
    }

    fn material_slots(&self) -> Vec<MeshMaterialSlot> {
        (0..)
            .zip(&self.materials)
            .map(|(slot, material)| MeshMaterialSlot {
                slot,
                material: material.clone(),
            })
            .collect()
    }

    /// A block drawn as `asset`, or with a mesh of its own to come.
    fn region_node(&self, asset: Option<String>) -> StaticMeshInstanceDescriptor {
        let material_overrides = match asset {
            Some(_) => Vec::new(),
            None => self.material_slots(),
        };
        StaticMeshInstanceDescriptor {
            asset: asset.unwrap_or_else(|| EMPTY_ASSET.to_owned()),
            transform: Transform::IDENTITY,
            visible: true,
            material_overrides,
            metadata: self.look.metadata.clone(),
            layer: self.look.layer,
            shadow_casting: self.look.shadow_casting,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum BodyMeshKey {
    Root(Drawing),
    Region(Drawing, [u32; 3]),
}

/// A body's meshes with relief or without: it has both for as long as the one
/// is made to take the other's place.
pub(crate) type Drawing = (VoxelBodyId, bool);

/// What the bodies that share a mesh have in common: their kind, the number of
/// their look, and whether it shows relief.
type Shared = (VoxelBodyKind, u64, bool);

/// The mesh of a kind, for as long as a body is drawn with it.
#[derive(Debug, Clone, Default)]
struct KindMesh {
    users: u32,
    /// The blocks that show a face, once they are meshed.
    blocks: Option<Vec<[u32; 3]>>,
    /// It is made out of sight, for the first of them.
    building: bool,
    /// They were meshed with other tile repeats than their materials now have.
    stale: bool,
}

/// How far the mesh is that a body of a kind would share.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SharedMesh {
    /// It shares none, or is the first.
    None,
    /// It is being made out of sight for another body.
    Building,
    /// This frame has it, for no more.
    There,
}

fn kind_asset(name: &str, (kind, look, relief): Shared, [x, y, z]: [u32; 3]) -> String {
    let detail = if relief { "relief" } else { "plain" };
    format!("mesh/{name}-kind/{}/{look}/{detail}/{x}-{y}-{z}", kind.0)
}

/// Blocks of a body, each with its mesh if it shows a face.
pub(crate) type Blocks = Vec<([u32; 3], Result<Option<VoxelMesh>, MeshError>)>;

/// How a body's blocks are meshed, for whichever thread does it.
#[derive(Clone)]
pub(crate) struct Mesher {
    cells: Arc<VoxelChunk>,
    cell_size: f64,
    origin: VoxelCoord,
    edge: u32,
    options: SurfaceMeshOptions,
    relief: Option<Arc<Reliefs>>,
}

impl Mesher {
    fn block(&self, block: [u32; 3]) -> Result<Option<VoxelMesh>, MeshError> {
        let dims = self.cells.dims().to_array();
        let min = block.map(|at| at * self.edge);
        let max: [u32; 3] = std::array::from_fn(|axis| (min[axis] + self.edge).min(dims[axis]));
        let corner = |[x, y, z]: [u32; 3]| LocalVoxelCoord::new(x, y, z);
        let region = LocalVoxelRegion::new(corner(min), corner(max));
        let (cells, options) = (&self.cells, &self.options);
        match &self.relief {
            Some(reliefs) => {
                let address = self.origin.to_array();
                mesh_relief_region(cells, region, self.cell_size, address, reliefs, options)
                    .map(|mesh| mesh.map(|mesh| VoxelMesh::Cubes(Box::new(mesh))))
            }
            None => mesh_surface_region(cells, region, self.cell_size, self.origin, options),
        }
    }

    /// Mesh all of the body.
    pub fn blocks(&self) -> Blocks {
        let blocks = all_blocks(self.cells.dims().to_array(), self.edge);
        blocks.map(|block| (block, self.block(block))).collect()
    }
}

fn all_blocks(dims: [u32; 3], edge: u32) -> impl Iterator<Item = [u32; 3]> {
    let [x, y, z] = dims.map(|cells| cells.div_ceil(edge));
    (0..z).flat_map(move |z| (0..y).flat_map(move |y| (0..x).map(move |x| [x, y, z])))
}

/// The blocks to mesh again.
#[derive(Debug, Clone)]
enum Stale {
    Regions(BTreeSet<[u32; 3]>),
    All,
}

#[derive(Debug, Clone)]
struct DrawnBody {
    root: RenderHandle,
    look: Arc<BoundLook>,
    /// The mesh it is drawn with, while that is its kind's.
    shared: Option<Shared>,
    /// The edge of its blocks, in cells.
    edge: u32,
    /// How far a block reads a changed cell from.
    reach: u32,
    /// The blocks that have a mesh.
    regions: BTreeSet<[u32; 3]>,
    stale: Stale,
    /// The meshes of blocks that a thread made.
    given: BTreeMap<[u32; 3], Option<VoxelMesh>>,
    /// Out of sight until all its blocks have theirs ([`Meshes::build`]).
    building: bool,
}

/// Retained voxel bodies drawn as meshes. [`Self::draw`] meshes what
/// changed, so a block that several edits reached is meshed once.
#[derive(Debug, Clone)]
pub(crate) struct Meshes {
    /// Heads the ids of the kinds' meshes.
    name: String,
    region_edge: u32,
    options: SurfaceMeshOptions,
    registry: StableHandleRegistry<BodyMeshKey>,
    bodies: BTreeMap<Drawing, DrawnBody>,
    /// Bodies that look alike share one look.
    looks: Vec<(Arc<BoundLook>, Periods)>,
    last_look: u64,
    kinds: BTreeMap<Shared, KindMesh>,
    /// The bodies with blocks to mesh.
    changed: BTreeSet<Drawing>,
    empty_defined: bool,
}

impl Meshes {
    /// As [`crate::VoxelBodyDrawings::new`].
    pub fn new(name: impl Into<String>, region_edge: u32, options: SurfaceMeshOptions) -> Self {
        Self {
            name: name.into(),
            region_edge,
            options,
            registry: StableHandleRegistry::new(RenderHandleNamespace::VOXEL_BODY_MESH),
            bodies: BTreeMap::new(),
            looks: Vec::new(),
            last_look: 0,
            kinds: BTreeMap::new(),
            changed: BTreeSet::new(),
            empty_defined: false,
        }
    }

    /// The node a shown body's meshes hang from.
    pub fn handle(&self, id: Drawing) -> Option<RenderHandle> {
        self.bodies.get(&id).map(|drawn| drawn.root)
    }

    /// How many meshes a body is drawn with.
    pub fn mesh_count(&self, id: Drawing) -> usize {
        self.bodies.get(&id).map_or(0, |drawn| drawn.regions.len())
    }

    /// The mesh `body` would share in `look`, with relief or without.
    pub fn shared_mesh(
        &self,
        body: &VoxelBody,
        look: &Arc<VoxelBodyLook>,
        relief: bool,
    ) -> SharedMesh {
        let known = self.looks.iter().find(|(bound, _)| bound.look == *look);
        let shared = known.and_then(|(bound, _)| shared_by(body, bound, relief));
        let mesh = shared.and_then(|shared| self.kinds.get(&shared));
        mesh.map_or(SharedMesh::None, |mesh| match mesh.building {
            true => SharedMesh::Building,
            false => SharedMesh::There,
        })
    }

    /// Show `body`: the next [`Self::draw`] gives it its meshes. One `building`
    /// has them from [`Self::build`] and stays out of sight.
    pub fn show(
        &mut self,
        id: Drawing,
        body: &VoxelBody,
        look: &Arc<VoxelBodyLook>,
        place: Place,
        building: bool,
    ) -> RenderDiff {
        let known = self.looks.iter().find(|(bound, _)| bound.look == *look);
        let bound = known.map(|(bound, _)| bound.clone()).unwrap_or_else(|| {
            self.last_look += 1;
            let bound = Arc::new(BoundLook::new(self.last_look, look.clone()));
            self.looks.push((bound.clone(), Periods::new()));
            bound
        });
        let root = self.registry.allocate(BodyMeshKey::Root(id));
        let create = RenderDiff::Create {
            handle: root,
            parent: None,
            node: RenderNode {
                geometry: Geometry::Group,
                material: Material::DEFAULT,
                transform: transform(body.pose()),
                visible: place.visible && !building,
                layer: look.layer,
                shadow_casting: look.shadow_casting,
                metadata: look.metadata.clone(),
                in_place_of: place.in_place_of,
            },
        };
        self.changed.insert(id);
        let shared = shared_by(body, &bound, id.1);
        if let Some(shared) = shared {
            let kind = self.kinds.entry(shared).or_default();
            kind.building = building && (kind.building || kind.users == 0);
            kind.users += 1;
        }
        self.bodies.insert(
            id,
            DrawnBody {
                root,
                look: bound,
                shared,
                edge: match shared {
                    Some((.., true)) => KIND_RELIEF_EDGE,
                    Some((.., false)) => KIND_REGION_EDGE,
                    None => self.edge_of(body, id.1),
                },
                reach: match (body.has_surface(), id.1) {
                    (true, _) => BROKEN_SURFACE_REACH,
                    (false, true) => RELIEF_REACH as u32,
                    (false, false) => 1,
                },
                regions: BTreeSet::new(),
                stale: Stale::All,
                given: BTreeMap::new(),
                building,
            },
        );
        create
    }

    fn edge_of(&self, body: &VoxelBody, relief: bool) -> u32 {
        // With relief, a block has several times the faces.
        let edges = if relief { 1 } else { 2 };
        let whole = (edges * self.region_edge).min(CUBE_REGION_MAX_EDGE);
        let fits = body.dims().to_array().iter().all(|&cells| cells <= whole);
        if fits {
            whole
        } else {
            self.region_edge
        }
    }

    /// Follow `edit` of a shown body, which left it as `body`.
    pub fn edit(&mut self, edit: &VoxelBodyEdit, body: &VoxelBody, ops: &mut Vec<RenderDiff>) {
        for id in [(edit.body, false), (edit.body, true)] {
            let edge = self.edge_of(body, id.1);
            let Some(drawn) = self.bodies.get_mut(&id) else {
                continue;
            };
            if drawn.shared.is_some() && body.kind().is_none() {
                // From here on its blocks have meshes of their own.
                let shared = drawn.shared.take();
                (drawn.edge, drawn.stale) = (edge, Stale::All);
                drawn.given.clear();
                for region in std::mem::take(&mut drawn.regions) {
                    let handle = self.registry.remove(&BodyMeshKey::Region(id, region));
                    ops.extend(handle.map(|handle| RenderDiff::Destroy { handle }));
                }
                self.leave(shared, ops);
                self.changed.insert(id);
                continue;
            }
            if let Stale::Regions(regions) = &mut drawn.stale {
                regions.extend(edit.tiles_reading(drawn.edge, drawn.reach));
            }
            self.changed.insert(id);
        }
    }

    /// Take a body out of the scene.
    pub fn release(&mut self, id: Drawing) -> Vec<RenderDiff> {
        let Some(drawn) = self.bodies.remove(&id) else {
            return Vec::new();
        };
        self.changed.remove(&id);
        for region in drawn.regions {
            self.registry.remove(&BodyMeshKey::Region(id, region));
        }
        self.registry.remove(&BodyMeshKey::Root(id));
        // Its meshes go with it, and those of its kind with the last.
        let mut ops = vec![RenderDiff::Destroy { handle: drawn.root }];
        self.leave(drawn.shared, &mut ops);
        ops
    }

    /// One body less is drawn with a kind's mesh.
    fn leave(&mut self, shared: Option<Shared>, ops: &mut Vec<RenderDiff>) {
        let Some(shared) = shared else {
            return;
        };
        let mesh = self.kinds.get_mut(&shared).expect("a mesh it shares");
        mesh.users -= 1;
        if mesh.users > 0 {
            return;
        }
        let blocks = self.kinds.remove(&shared).and_then(|mesh| mesh.blocks);
        for block in blocks.into_iter().flatten() {
            let asset = kind_asset(&self.name, shared, block);
            ops.push(RenderDiff::ReleaseStaticMesh { asset });
        }
    }

    /// Mesh the blocks that changed since the last call, from `bodies` as they
    /// now are, and leave those being built.
    pub fn draw<'m>(
        &mut self,
        bodies: &VoxelBodies,
        material: &impl Fn(&str) -> Option<&'m RenderMaterialDescriptor>,
        operations: &mut Vec<RenderDiff>,
        readout: &mut VoxelBodyMeshReadout,
    ) -> Result<(), MeshError> {
        self.read_materials(material);
        for id in std::mem::take(&mut self.changed) {
            let building = self.bodies.get(&id).is_some_and(|drawn| drawn.building);
            if let Some(body) = bodies.get(id.0).filter(|_| !building) {
                self.draw_body(id, body, operations, readout, &mut || true)?;
            }
        }
        Ok(())
    }

    /// Mesh blocks of a body shown as `building`, until it has them all or
    /// `more` says to stop; one at least. Returns whether it has them all, for
    /// [`Self::reveal`]; it follows its materials until then.
    pub fn build<'m>(
        &mut self,
        id: Drawing,
        body: &VoxelBody,
        material: &impl Fn(&str) -> Option<&'m RenderMaterialDescriptor>,
        operations: &mut Vec<RenderDiff>,
        readout: &mut VoxelBodyMeshReadout,
        more: &mut dyn FnMut() -> bool,
    ) -> Result<bool, MeshError> {
        self.read_materials(material);
        let whole = self.draw_body(id, body, operations, readout, more)?;
        let drawn = self.bodies.get_mut(&id).expect("a shown body");
        drawn.building = !whole;
        Ok(whole)
    }

    /// How a thread meshes a body shown as `building`, for [`Self::give`].
    pub fn mesher(&self, id: Drawing, body: &VoxelBody) -> Mesher {
        self.mesher_of(&self.bodies[&id], id, body)
    }

    fn mesher_of(&self, drawn: &DrawnBody, id: Drawing, body: &VoxelBody) -> Mesher {
        let look = &drawn.look.look;
        let mut options = SurfaceMeshOptions {
            vertex_occlusion: look.corner_occlusion,
            non_occluding: look.see_through.clone(),
            ..self.options.clone()
        };
        if let Some(surface) = (look.surface.as_deref()).filter(|_| body.has_surface()) {
            options = SurfaceMeshOptions {
                limits: options.limits,
                vertex_occlusion: options.vertex_occlusion,
                distance_fields: false,
                ..surface.clone()
            };
        }
        Mesher {
            cells: Arc::clone(body.cells()),
            cell_size: body.cell_size(),
            origin: body.texture_origin(),
            edge: drawn.edge,
            options,
            relief: look.relief.clone().filter(|_| id.1),
        }
    }

    /// Take what a thread meshed of a body shown as `building`, for
    /// [`Self::build`].
    pub fn give(&mut self, id: Drawing, blocks: Blocks) -> Result<(), MeshError> {
        if let Some(drawn) = self.bodies.get_mut(&id) {
            for (block, mesh) in blocks {
                drawn.given.insert(block, mesh?);
            }
        }
        Ok(())
    }

    /// The nodes of a body's meshes.
    pub fn nodes(&self, id: Drawing) -> impl Iterator<Item = RenderHandle> + '_ {
        let regions = self.bodies.get(&id).into_iter();
        let keys = regions.flat_map(move |drawn| {
            let keys = drawn.regions.iter();
            keys.map(move |region| BodyMeshKey::Region(id, *region))
        });
        keys.filter_map(|key| self.registry.handle_of(&key))
    }

    /// Bring a body into sight that was built out of it.
    pub fn reveal(&self, id: Drawing) -> Option<RenderDiff> {
        Some(RenderDiff::Update {
            handle: self.handle(id)?,
            transform: None,
            material: None,
            visible: Some(true),
            metadata: None,
        })
    }

    /// Read the tile repeats of the materials of every look. A body whose
    /// materials' changed is meshed again.
    fn read_materials<'m>(
        &mut self,
        material: &impl Fn(&str) -> Option<&'m RenderMaterialDescriptor>,
    ) {
        self.looks.retain(|(bound, _)| Arc::strong_count(bound) > 1);
        for (bound, periods) in &mut self.looks {
            let now = bound.periods(material);
            if *periods == now {
                continue;
            }
            *periods = now;
            for ((_, look, _), mesh) in &mut self.kinds {
                mesh.stale |= *look == bound.number;
            }
            for (id, drawn) in &mut self.bodies {
                if Arc::ptr_eq(&drawn.look, bound) {
                    drawn.stale = Stale::All;
                    self.changed.insert(*id);
                }
            }
        }
    }

    /// Mesh a body's stale blocks while there is `more` time. Returns whether
    /// none is left.
    fn draw_body(
        &mut self,
        id: Drawing,
        body: &VoxelBody,
        operations: &mut Vec<RenderDiff>,
        readout: &mut VoxelBodyMeshReadout,
        more: &mut dyn FnMut() -> bool,
    ) -> Result<bool, MeshError> {
        if self.bodies[&id].shared.is_some() {
            self.draw_kind(id, body, operations, readout)?;
            return Ok(true);
        }
        let mesher = self.mesher_of(&self.bodies[&id], id, body);
        let drawn = self.bodies.get_mut(&id).expect("a shown body");
        let bound = &drawn.look;
        let shared = self.looks.iter().find(|(look, _)| Arc::ptr_eq(look, bound));
        let (_, periods) = shared.expect("a drawn body's look is kept");
        let regions: Vec<[u32; 3]> =
            match std::mem::replace(&mut drawn.stale, Stale::Regions(BTreeSet::new())) {
                Stale::Regions(regions) => regions.into_iter().collect(),
                Stale::All => all_blocks(body.dims().to_array(), drawn.edge).collect(),
            };
        if !regions.is_empty() && !std::mem::replace(&mut self.empty_defined, true) {
            operations.push(RenderDiff::DefineStaticMesh {
                asset: empty_mesh(),
            });
        }
        // Those with relief are worth the threads that make it.
        if id.1 && drawn.given.is_empty() && regions.len() > 1 {
            let threads = mesher.clone();
            let make = move |block: &[u32; 3]| (*block, threads.block(*block));
            for (block, mesh) in make_relief(regions.clone(), make) {
                drawn.given.insert(block, mesh?);
            }
        }
        let mut regions = regions.into_iter();
        let mut first = true;
        while regions.len() > 0 && (std::mem::take(&mut first) || more()) {
            let region = regions.next().expect("one is left");
            let mesh = match drawn.given.remove(&region) {
                Some(mesh) => mesh,
                None => mesher.block(region)?,
            };
            readout.meshed_regions += 1;
            let key = BodyMeshKey::Region(id, region);
            let Some(mesh) = mesh else {
                if drawn.regions.remove(&region) {
                    let handle = self.registry.remove(&key).expect("a drawn block");
                    readout.released_meshes += 1;
                    operations.push(RenderDiff::Destroy { handle });
                }
                continue;
            };
            let handle = self.registry.allocate(key);
            if drawn.regions.insert(region) {
                operations.push(RenderDiff::CreateStaticMeshInstance {
                    handle,
                    parent: Some(drawn.root),
                    instance: bound.region_node(None),
                });
            }
            let payload = region_payload(
                mesh,
                body,
                bound,
                periods,
                !id.1,
                &mut readout.unbound_slots,
            );
            readout.published_meshes += 1;
            readout.triangles += u64::from(payload.layout.index_count / 3);
            operations.push(RenderDiff::ReplaceMeshPayload { handle, payload });
        }
        let whole = regions.len() == 0;
        drawn.stale = Stale::Regions(regions.collect());
        Ok(whole)
    }

    /// Draw a body with the mesh of its kind, which the first of them makes.
    fn draw_kind(
        &mut self,
        id: Drawing,
        body: &VoxelBody,
        operations: &mut Vec<RenderDiff>,
        readout: &mut VoxelBodyMeshReadout,
    ) -> Result<(), MeshError> {
        let mesher = self.mesher_of(&self.bodies[&id], id, body);
        let drawn = self.bodies.get_mut(&id).expect("a shown body");
        let bound = &drawn.look;
        let shared = drawn.shared.expect("a body of a kind");
        let kind = self.kinds.get_mut(&shared).expect("a mesh it shares");
        if kind.blocks.is_none() || std::mem::take(&mut kind.stale) {
            let look = self.looks.iter().find(|(look, _)| Arc::ptr_eq(look, bound));
            let (_, periods) = look.expect("a drawn body's look is kept");
            let mut blocks = Vec::new();
            for block in all_blocks(body.dims().to_array(), drawn.edge) {
                let mesh = match drawn.given.remove(&block) {
                    Some(mesh) => mesh,
                    None => mesher.block(block)?,
                };
                readout.meshed_regions += 1;
                let Some(mesh) = mesh else {
                    continue;
                };
                let payload = region_payload(
                    mesh,
                    body,
                    bound,
                    periods,
                    !id.1,
                    &mut readout.unbound_slots,
                );
                readout.published_meshes += 1;
                readout.triangles += u64::from(payload.layout.index_count / 3);
                operations.push(RenderDiff::DefineStaticMesh {
                    asset: StaticMeshAsset {
                        asset: kind_asset(&self.name, shared, block),
                        payload,
                        material_slots: bound.material_slots(),
                        ..empty_mesh()
                    },
                });
                blocks.push(block);
            }
            kind.blocks = Some(blocks);
            (kind.building, kind.stale) = (false, false);
        }
        drawn.stale = Stale::Regions(BTreeSet::new());
        for &block in kind.blocks.iter().flatten() {
            if !drawn.regions.insert(block) {
                continue;
            }
            let asset = kind_asset(&self.name, shared, block);
            operations.push(RenderDiff::CreateStaticMeshInstance {
                handle: self.registry.allocate(BodyMeshKey::Region(id, block)),
                parent: Some(drawn.root),
                instance: bound.region_node(Some(asset)),
            });
        }
        Ok(())
    }
}

/// The mesh `body` shares with the others of its kind in a look.
fn shared_by(body: &VoxelBody, look: &BoundLook, relief: bool) -> Option<Shared> {
    let kind = body.kind().filter(|_| !body.has_surface())?;
    Some((kind, look.number, relief))
}

fn empty_mesh() -> StaticMeshAsset {
    let attribute = |name| MeshAttribute {
        name,
        components: 3,
        kind: MeshAttributeKind::F32,
    };
    StaticMeshAsset {
        asset: EMPTY_ASSET.to_owned(),
        payload: MeshPayloadDescriptor {
            layout: MeshBufferLayout {
                vertex_count: 0,
                index_count: 0,
                index_width: MeshIndexWidth::U32,
                attributes: vec![
                    attribute(MeshAttributeName::Position),
                    attribute(MeshAttributeName::Normal),
                ],
            },
            groups: Vec::new(),
            bounds: MeshBoundsDescriptor {
                min: [0.0; 3],
                max: [0.0; 3],
            },
            source: MeshPayloadSource::Inline {
                positions: Vec::new().into(),
                normals: Vec::new().into(),
                uvs: None,
                colors: None,
                indices: Vec::new().into(),
            },
            provenance: MeshProvenance::Generated,
            layer_weights: None,
            layer_palette: Vec::new(),
            billboard: false,
            vertex_occlusion: false,
            texture_space: None,
            distance_field: None,
            morph: None,
            product_data: None,
            water_bed: None,
            closed_solid: None,
        },
        material_slots: Vec::new(),
        collision: MeshCollisionPolicy::VisualOnly,
        deferred: false,
    }
}

fn region_payload(
    mesh: VoxelMesh,
    body: &VoxelBody,
    look: &BoundLook,
    periods: &Periods,
    closed_solid: bool,
    unbound: &mut BTreeSet<u16>,
) -> MeshPayloadDescriptor {
    let slots: Vec<u16> = mesh
        .groups()
        .iter()
        .map(|group| {
            look.slot(group).unwrap_or_else(|| {
                unbound.insert(group.material_slot);
                look.materials.len() as u16
            })
        })
        .collect();
    let origin = body.texture_origin().to_array();
    voxel_payload(
        mesh,
        &slots,
        (body.cell_size(), origin),
        periods,
        closed_solid,
        &look.look.see_through,
    )
}

/// A mesh of a grid's cells as it is drawn: each group with its slot of
/// `slots`, and pictures that count from `origin`, the address the grid's
/// first cell has for them.
pub(crate) fn voxel_payload(
    mesh: VoxelMesh,
    slots: &[u16],
    (cell_size, origin): (f64, [i64; 3]),
    periods: &Periods,
    closed_solid: bool,
    non_occluding: &BTreeSet<u16>,
) -> MeshPayloadDescriptor {
    let drawn = mesh.groups().iter().zip(slots);
    let non_occluding_slots = if closed_solid {
        drawn_non_occluding_slots(
            mesh.groups()
                .iter()
                .zip(slots)
                .map(|(group, slot)| (group.material_slot, *slot)),
            non_occluding,
        )
    } else {
        Vec::new()
    };
    let groups = draw_groups(drawn.map(|(group, slot)| MeshGroupDescriptor {
        material_slot: *slot,
        start: group.start,
        count: group.count,
    }));
    let tiled = |groups: &[MeshGroup]| -> Vec<TiledGroup> {
        let groups = groups.iter().zip(slots);
        groups
            .map(|(group, slot)| TiledGroup {
                slot: *slot,
                state: group.state,
                direction: group.direction,
                start: group.start,
                count: group.count,
            })
            .collect()
    };
    let (mut layer_weights, mut layer_palette) = (None, Vec::new());
    // The corner shade is the vertex colour, as a scene chunk's is.
    let shaded;
    let is_cubes = matches!(mesh, VoxelMesh::Cubes(_));
    let (source, bounds, stats) = match mesh {
        VoxelMesh::Cubes(cubes) => {
            shaded = cubes.shape.corner_light.is_some();
            let (faces, groups) = (Arc::new(cubes.faces), tiled(&cubes.groups));
            let source = cube_faces_source(faces, cubes.shape, groups, origin, periods);
            (source, cubes.bounds, cubes.stats)
        }
        VoxelMesh::Triangles(mesh) => {
            let mesh = *mesh;
            shaded = !mesh.occlusion.is_empty();
            let uvs = placed_tile_coordinates(
                mesh.tile_coordinates.into(),
                &mesh.indices,
                tiled(&mesh.groups),
                origin,
                periods,
            );
            layer_weights = (!mesh.layer_weights.is_empty()).then(|| mesh.layer_weights.into());
            layer_palette = mesh.layer_palette;
            let source = MeshPayloadSource::Inline {
                positions: mesh.positions.into(),
                normals: mesh.normals.into(),
                uvs: Some(uvs),
                colors: shaded.then(|| mesh.occlusion.into()),
                indices: mesh.indices.into(),
            };
            (source, mesh.bounds, mesh.stats)
        }
    };
    MeshPayloadDescriptor {
        layout: MeshBufferLayout {
            vertex_count: stats.vertices,
            index_count: stats.indices,
            index_width: MeshIndexWidth::U32,
            attributes: voxel_attributes(shaded),
        },
        groups,
        bounds: MeshBoundsDescriptor {
            min: bounds.min,
            max: bounds.max,
        },
        source,
        provenance: MeshProvenance::VoxelChunk,
        layer_weights,
        layer_palette,
        billboard: false,
        vertex_occlusion: shaded,
        texture_space: Some(MeshTextureSpace {
            cell_size: cell_size as f32,
            origin: origin.map(|cell| cell as f32),
            plane_uvs: false,
        }),
        distance_field: None,
        morph: None,
        product_data: None,
        water_bed: None,
        closed_solid: (closed_solid && is_cubes).then_some(non_occluding_slots),
    }
}
