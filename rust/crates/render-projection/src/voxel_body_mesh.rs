//! Voxel bodies drawn as meshes, of cubes or on the surface they have.
//!
//! A body has one root at its pose and a mesh for each block of its grid that
//! shows a face; a small body is one block. Moving a body updates its root
//! alone. An edit builds again only the blocks that read a changed cell, one
//! cell away or [`BROKEN_SURFACE_REACH`] for a surface
//! ([`VoxelBodyEdit::tiles_reading`]), and a block without a face left loses
//! its mesh.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use core_space::{LocalVoxelCoord, LocalVoxelRegion};
use engine_spatial::{VoxelBodies, VoxelBody, VoxelBodyEdit, VoxelBodyId, BROKEN_SURFACE_REACH};
use render_model::{
    Geometry, Material, MeshAttribute, MeshAttributeKind, MeshAttributeName, MeshBoundsDescriptor,
    MeshBufferLayout, MeshCollisionPolicy, MeshGroupDescriptor, MeshIndexWidth, MeshMaterialSlot,
    MeshPayloadDescriptor, MeshPayloadSource, MeshProvenance, MeshTextureSpace, RenderDiff,
    RenderHandle, RenderMaterialDescriptor, RenderNode, StaticMeshAsset,
    StaticMeshInstanceDescriptor, Transform,
};
use svc_mesh::{
    mesh_surface_region, MeshError, MeshGroup, SurfaceMeshOptions, VoxelMesh, CUBE_REGION_MAX_EDGE,
};

use crate::voxel::{
    cube_faces_source, draw_groups, placed_tile_coordinates, voxel_attributes, TiledGroup,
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
    look: Arc<VoxelBodyLook>,
    materials: Vec<String>,
}

/// Each slot's tile repeat, for the materials that have one.
pub(crate) type Periods = BTreeMap<u16, f64>;

impl BoundLook {
    fn new(look: Arc<VoxelBodyLook>) -> Self {
        let named: BTreeSet<_> = look
            .materials
            .values()
            .chain(look.face_materials.values())
            .collect();
        let materials = named.into_iter().cloned().collect();
        Self { look, materials }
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

    fn region_node(&self) -> StaticMeshInstanceDescriptor {
        StaticMeshInstanceDescriptor {
            asset: EMPTY_ASSET.to_owned(),
            transform: Transform::IDENTITY,
            visible: true,
            material_overrides: (0..)
                .zip(&self.materials)
                .map(|(slot, material)| MeshMaterialSlot {
                    slot,
                    material: material.clone(),
                })
                .collect(),
            metadata: self.look.metadata.clone(),
            layer: self.look.layer,
            shadow_casting: self.look.shadow_casting,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum BodyMeshKey {
    Root(VoxelBodyId),
    Region(VoxelBodyId, [u32; 3]),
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
    /// The edge of its blocks, in cells.
    edge: u32,
    /// How far a block reads a changed cell from.
    reach: u32,
    /// The blocks that have a mesh.
    regions: BTreeSet<[u32; 3]>,
    stale: Stale,
    /// Out of sight until all its blocks have theirs ([`Meshes::build`]).
    building: bool,
}

/// Retained voxel bodies drawn as meshes. [`Self::draw`] meshes what
/// changed, so a block that several edits reached is meshed once.
#[derive(Debug, Clone)]
pub(crate) struct Meshes {
    region_edge: u32,
    options: SurfaceMeshOptions,
    registry: StableHandleRegistry<BodyMeshKey>,
    bodies: BTreeMap<VoxelBodyId, DrawnBody>,
    /// Bodies that look alike share one look.
    looks: Vec<(Arc<BoundLook>, Periods)>,
    /// The bodies with blocks to mesh.
    changed: BTreeSet<VoxelBodyId>,
    empty_defined: bool,
}

impl Meshes {
    /// As [`crate::VoxelBodyDrawings::new`].
    pub fn new(region_edge: u32, options: SurfaceMeshOptions) -> Self {
        Self {
            region_edge,
            options,
            registry: StableHandleRegistry::new(RenderHandleNamespace::VOXEL_BODY_MESH),
            bodies: BTreeMap::new(),
            looks: Vec::new(),
            changed: BTreeSet::new(),
            empty_defined: false,
        }
    }

    /// The node a shown body's meshes hang from.
    pub fn handle(&self, id: VoxelBodyId) -> Option<RenderHandle> {
        self.bodies.get(&id).map(|drawn| drawn.root)
    }

    /// How many meshes a body is drawn with.
    pub fn mesh_count(&self, id: VoxelBodyId) -> usize {
        self.bodies.get(&id).map_or(0, |drawn| drawn.regions.len())
    }

    /// Show `body`: the next [`Self::draw`] gives it its meshes. One `building`
    /// has them from [`Self::build`] and stays out of sight.
    pub fn show(
        &mut self,
        id: VoxelBodyId,
        body: &VoxelBody,
        look: &Arc<VoxelBodyLook>,
        place: Place,
        building: bool,
    ) -> RenderDiff {
        let known = self.looks.iter().find(|(bound, _)| bound.look == *look);
        let bound = known.map(|(bound, _)| bound.clone()).unwrap_or_else(|| {
            let bound = Arc::new(BoundLook::new(look.clone()));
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
        self.bodies.insert(
            id,
            DrawnBody {
                root,
                look: bound,
                edge: self.edge_of(body),
                reach: match body.has_surface() {
                    true => BROKEN_SURFACE_REACH,
                    false => 1,
                },
                regions: BTreeSet::new(),
                stale: Stale::All,
                building,
            },
        );
        create
    }

    fn edge_of(&self, body: &VoxelBody) -> u32 {
        let whole = (2 * self.region_edge).min(CUBE_REGION_MAX_EDGE);
        let fits = body.dims().to_array().iter().all(|&cells| cells <= whole);
        if fits {
            whole
        } else {
            self.region_edge
        }
    }

    /// Follow `edit` of a shown body.
    pub fn edit(&mut self, edit: &VoxelBodyEdit) {
        let Some(drawn) = self.bodies.get_mut(&edit.body) else {
            return;
        };
        if let Stale::Regions(regions) = &mut drawn.stale {
            regions.extend(edit.tiles_reading(drawn.edge, drawn.reach));
        }
        self.changed.insert(edit.body);
    }

    /// Take a body out of the scene.
    pub fn release(&mut self, id: VoxelBodyId) -> Option<RenderDiff> {
        let drawn = self.bodies.remove(&id)?;
        self.changed.remove(&id);
        for region in drawn.regions {
            self.registry.remove(&BodyMeshKey::Region(id, region));
        }
        self.registry.remove(&BodyMeshKey::Root(id));
        // Its meshes go with it.
        Some(RenderDiff::Destroy { handle: drawn.root })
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
            if let Some(body) = bodies.get(id).filter(|_| !building) {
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
        id: VoxelBodyId,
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

    /// Bring a body into sight that was built out of it.
    pub fn reveal(&self, id: VoxelBodyId) -> Option<RenderDiff> {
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
        id: VoxelBodyId,
        body: &VoxelBody,
        operations: &mut Vec<RenderDiff>,
        readout: &mut VoxelBodyMeshReadout,
        more: &mut dyn FnMut() -> bool,
    ) -> Result<bool, MeshError> {
        let drawn = self.bodies.get_mut(&id).expect("a shown body");
        let bound = &drawn.look;
        let shared = self.looks.iter().find(|(look, _)| Arc::ptr_eq(look, bound));
        let (_, periods) = shared.expect("a drawn body's look is kept");
        let (dims, edge) = (body.dims().to_array(), drawn.edge);
        let mut options = SurfaceMeshOptions {
            vertex_occlusion: bound.look.corner_occlusion,
            non_occluding: bound.look.see_through.clone(),
            ..self.options.clone()
        };
        if let Some(surface) = (bound.look.surface.as_deref()).filter(|_| body.has_surface()) {
            options = SurfaceMeshOptions {
                limits: options.limits,
                vertex_occlusion: options.vertex_occlusion,
                distance_fields: false,
                ..surface.clone()
            };
        }
        let regions: Vec<[u32; 3]> =
            match std::mem::replace(&mut drawn.stale, Stale::Regions(BTreeSet::new())) {
                Stale::Regions(regions) => regions.into_iter().collect(),
                Stale::All => {
                    let [x, y, z] = dims.map(|cells| cells.div_ceil(edge));
                    (0..z)
                        .flat_map(|z| (0..y).flat_map(move |y| (0..x).map(move |x| [x, y, z])))
                        .collect()
                }
            };
        if !regions.is_empty() && !std::mem::replace(&mut self.empty_defined, true) {
            operations.push(RenderDiff::DefineStaticMesh {
                asset: empty_mesh(),
            });
        }
        let mut regions = regions.into_iter();
        let mut first = true;
        while regions.len() > 0 && (std::mem::take(&mut first) || more()) {
            let region = regions.next().expect("one is left");
            let min = region.map(|at| at * edge);
            let max: [u32; 3] = std::array::from_fn(|axis| (min[axis] + edge).min(dims[axis]));
            let corner = |[x, y, z]: [u32; 3]| LocalVoxelCoord::new(x, y, z);
            let mesh = mesh_surface_region(
                body.cells(),
                LocalVoxelRegion::new(corner(min), corner(max)),
                body.cell_size(),
                body.texture_origin(),
                &options,
            )?;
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
                    instance: bound.region_node(),
                });
            }
            let payload = region_payload(mesh, body, bound, periods, &mut readout.unbound_slots);
            readout.published_meshes += 1;
            readout.triangles += u64::from(payload.layout.index_count / 3);
            operations.push(RenderDiff::ReplaceMeshPayload { handle, payload });
        }
        let whole = regions.len() == 0;
        drawn.stale = Stale::Regions(regions.collect());
        Ok(whole)
    }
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
    voxel_payload(mesh, &slots, (body.cell_size(), origin), periods)
}

/// A mesh of a grid's cells as it is drawn: each group with its slot of
/// `slots`, and pictures that count from `origin`, the address the grid's
/// first cell has for them.
pub(crate) fn voxel_payload(
    mesh: VoxelMesh,
    slots: &[u16],
    (cell_size, origin): (f64, [i64; 3]),
    periods: &Periods,
) -> MeshPayloadDescriptor {
    let drawn = mesh.groups().iter().zip(slots);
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
    }
}
