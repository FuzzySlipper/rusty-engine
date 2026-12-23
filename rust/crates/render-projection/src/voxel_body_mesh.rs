//! Voxel bodies drawn as cube meshes.
//!
//! A body has one root at its pose and a mesh for each block of its grid that
//! shows a face; a small body is one block. Moving a body updates its root alone. An edit builds again
//! only the blocks that read a changed cell, one cell away
//! ([`VoxelBodyEdit::tiles_reading`]), and a block without a face left loses
//! its mesh.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use core_space::{LocalVoxelCoord, LocalVoxelRegion, WorldPos};
use engine_spatial::{VoxelBodies, VoxelBody, VoxelBodyEdit, VoxelBodyId, VoxelBodyPose};
use render_model::{
    Geometry, InPlaceOf, Material, MeshAttribute, MeshAttributeKind, MeshAttributeName,
    MeshBoundsDescriptor, MeshBufferLayout, MeshCollisionPolicy, MeshGroupDescriptor,
    MeshIndexWidth, MeshMaterialSlot, MeshPayloadDescriptor, MeshPayloadSource, MeshProvenance,
    MeshTextureSpace, RenderDiff, RenderHandle, RenderMaterialDescriptor, RenderNode,
    StaticMeshAsset, StaticMeshInstanceDescriptor, Transform,
};
use svc_mesh::{
    mesh_cube_region, MeshError, MeshGroup, MeshPayload, SurfaceMeshOptions, CUBE_REGION_MAX_EDGE,
};

use crate::voxel::{draw_groups, placed_tile_coordinates, TiledGroup};
use crate::{
    voxel_volume::{broke_off, transform},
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

/// What one [`VoxelBodyMeshes::draw`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VoxelBodyMeshReadout {
    /// Blocks meshed, those that showed no face included.
    pub meshed_regions: u32,
    pub published_meshes: u32,
    pub released_meshes: u32,
    pub triangles: u64,
    /// Vertex and index bytes of the published meshes.
    pub mesh_bytes: u64,
    /// Material slots the published meshes use that their look has no material
    /// for: they draw in the fallback colour.
    pub unbound_slots: BTreeSet<u16>,
}

/// A look's materials as its blocks' slots: `materials[slot]`, and one slot
/// past them for a cell without one.
#[derive(Debug)]
struct BoundLook {
    look: VoxelBodyLook,
    materials: Vec<String>,
}

/// Each slot's tile repeat, for the materials that have one.
type Periods = BTreeMap<u16, f64>;

impl BoundLook {
    fn new(look: VoxelBodyLook) -> Self {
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
    parent: Option<RenderHandle>,
    visible: bool,
    look: Arc<BoundLook>,
    /// The edge of its blocks, in cells.
    edge: u32,
    /// The blocks that have a mesh.
    regions: BTreeSet<[u32; 3]>,
    stale: Stale,
}

/// Retained voxel bodies drawn as cube meshes.
///
/// A body is shown once ([`Self::show`]), then follows its edits
/// ([`Self::edit`]) and its pose ([`Self::place`]); its pieces show themselves
/// from the edit that made them. [`Self::draw`] meshes what changed, so a block
/// that several edits reached is meshed once.
#[derive(Debug, Clone)]
pub struct VoxelBodyMeshes {
    region_edge: u32,
    options: SurfaceMeshOptions,
    registry: StableHandleRegistry<BodyMeshKey>,
    bodies: BTreeMap<VoxelBodyId, DrawnBody>,
    /// Bodies that look alike share one look.
    looks: Vec<(Arc<BoundLook>, Periods)>,
    /// The bodies with blocks to mesh.
    changed: BTreeSet<VoxelBodyId>,
    /// The world place the render scene's origin stands at.
    origin: WorldPos,
    empty_defined: bool,
}

impl VoxelBodyMeshes {
    /// Meshes of blocks `region_edge` cells long (at most
    /// [`svc_mesh::CUBE_REGION_MAX_EDGE`]), or of the whole body for one no
    /// longer than two. `options` gives the limits ([`mesh_cube_region`]); the
    /// corner shade and the see-through slots are each look's.
    pub fn new(region_edge: u32, options: SurfaceMeshOptions) -> Self {
        Self {
            region_edge,
            options,
            registry: StableHandleRegistry::new(RenderHandleNamespace::VOXEL_BODY_MESH),
            bodies: BTreeMap::new(),
            looks: Vec::new(),
            changed: BTreeSet::new(),
            origin: WorldPos::ORIGIN,
            empty_defined: false,
        }
    }

    /// The world place the scene is drawn around from now on. Every body needs
    /// placing again after it moves.
    pub fn set_origin(&mut self, origin: WorldPos) {
        self.origin = origin;
    }

    /// The node a shown body's meshes hang from.
    pub fn handle(&self, id: VoxelBodyId) -> Option<RenderHandle> {
        self.bodies.get(&id).map(|drawn| drawn.root)
    }

    /// How many meshes a body is drawn with.
    pub fn mesh_count(&self, id: VoxelBodyId) -> usize {
        self.bodies.get(&id).map_or(0, |drawn| drawn.regions.len())
    }

    /// Show `body` under `parent`; `in_place_of` what the last frame drew of
    /// it, if it drew it otherwise. The next [`Self::draw`] gives it its meshes.
    pub fn show(
        &mut self,
        id: VoxelBodyId,
        body: &VoxelBody,
        look: VoxelBodyLook,
        parent: Option<RenderHandle>,
        in_place_of: Option<InPlaceOf>,
    ) -> Vec<RenderDiff> {
        let mut operations = self.release(id);
        let known = self.looks.iter().find(|(bound, _)| bound.look == look);
        let bound = known.map(|(bound, _)| bound.clone()).unwrap_or_else(|| {
            let bound = Arc::new(BoundLook::new(look));
            self.looks.push((bound.clone(), Periods::new()));
            bound
        });
        operations.push(self.create(id, body, bound, parent, true, in_place_of));
        operations
    }

    fn create(
        &mut self,
        id: VoxelBodyId,
        body: &VoxelBody,
        bound: Arc<BoundLook>,
        parent: Option<RenderHandle>,
        visible: bool,
        in_place_of: Option<InPlaceOf>,
    ) -> RenderDiff {
        let root = self.registry.allocate(BodyMeshKey::Root(id));
        let look = &bound.look;
        let create = RenderDiff::Create {
            handle: root,
            parent,
            node: RenderNode {
                geometry: Geometry::Group,
                material: Material::DEFAULT,
                transform: transform(body.pose(), self.origin),
                visible,
                layer: look.layer,
                shadow_casting: look.shadow_casting,
                metadata: look.metadata.clone(),
                in_place_of,
            },
        };
        self.changed.insert(id);
        self.bodies.insert(
            id,
            DrawnBody {
                root,
                parent,
                visible,
                look: bound,
                edge: self.edge_of(body),
                regions: BTreeSet::new(),
                stale: Stale::All,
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

    /// Follow `edit`, and show the pieces that came off its body. `bodies` is
    /// as committed, or later: what is read is each body as it now is.
    pub fn edit(&mut self, edit: &VoxelBodyEdit, bodies: &VoxelBodies) -> Vec<RenderDiff> {
        let Some(drawn) = self.bodies.get_mut(&edit.body) else {
            return Vec::new();
        };
        if let Stale::Regions(regions) = &mut drawn.stale {
            regions.extend(edit.tiles_reading(drawn.edge, 1));
        }
        self.changed.insert(edit.body);
        let (look, parent, visible) = (drawn.look.clone(), drawn.parent, drawn.visible);
        let node = drawn.root;
        let mut operations = Vec::new();
        for child in &edit.children {
            if let Some(body) = bodies.get(child.id) {
                let of = Some(broke_off(node, child, body));
                operations.push(self.create(child.id, body, look.clone(), parent, visible, of));
            }
        }
        // After its pieces, which are placed by where it was.
        if bodies.get(edit.body).is_none() {
            operations.extend(self.release(edit.body));
        }
        operations
    }

    /// Move a shown body to its pose: its root alone.
    pub fn place(&self, id: VoxelBodyId, pose: VoxelBodyPose) -> Option<RenderDiff> {
        Some(RenderDiff::Update {
            handle: self.handle(id)?,
            transform: Some(transform(pose, self.origin)),
            material: None,
            visible: None,
            metadata: None,
        })
    }

    pub fn set_visible(&mut self, id: VoxelBodyId, visible: bool) -> Option<RenderDiff> {
        let drawn = self.bodies.get_mut(&id)?;
        drawn.visible = visible;
        Some(RenderDiff::Update {
            handle: drawn.root,
            transform: None,
            material: None,
            visible: Some(visible),
            metadata: None,
        })
    }

    /// Take a body out of the scene.
    pub fn release(&mut self, id: VoxelBodyId) -> Vec<RenderDiff> {
        let Some(drawn) = self.bodies.remove(&id) else {
            return Vec::new();
        };
        self.changed.remove(&id);
        for region in drawn.regions {
            self.registry.remove(&BodyMeshKey::Region(id, region));
        }
        self.registry.remove(&BodyMeshKey::Root(id));
        // Its meshes go with it.
        vec![RenderDiff::Destroy { handle: drawn.root }]
    }

    /// Mesh the blocks that changed since the last call, from `bodies` as they
    /// now are. `material` gives a catalog material by its id: its tile repeat
    /// places the textures, and one that changed meshes its bodies again.
    pub fn draw<'m>(
        &mut self,
        bodies: &VoxelBodies,
        material: impl Fn(&str) -> Option<&'m RenderMaterialDescriptor>,
    ) -> Result<(Vec<RenderDiff>, VoxelBodyMeshReadout), MeshError> {
        let mut operations = Vec::new();
        let mut readout = VoxelBodyMeshReadout::default();
        self.looks.retain(|(bound, _)| Arc::strong_count(bound) > 1);
        for (bound, periods) in &mut self.looks {
            let now = bound.periods(&material);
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
        for id in std::mem::take(&mut self.changed) {
            if let Some(body) = bodies.get(id) {
                self.draw_body(id, body, &mut operations, &mut readout)?;
            }
        }
        Ok((operations, readout))
    }

    fn draw_body(
        &mut self,
        id: VoxelBodyId,
        body: &VoxelBody,
        operations: &mut Vec<RenderDiff>,
        readout: &mut VoxelBodyMeshReadout,
    ) -> Result<(), MeshError> {
        let drawn = self.bodies.get_mut(&id).expect("a shown body");
        let bound = &drawn.look;
        let shared = self.looks.iter().find(|(look, _)| Arc::ptr_eq(look, bound));
        let (_, periods) = shared.expect("a drawn body's look is kept");
        let (dims, edge) = (body.dims().to_array(), drawn.edge);
        let options = SurfaceMeshOptions {
            vertex_occlusion: bound.look.corner_occlusion,
            non_occluding: bound.look.see_through.clone(),
            ..self.options.clone()
        };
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
        for region in regions {
            let min = region.map(|at| at * edge);
            let max: [u32; 3] = std::array::from_fn(|axis| (min[axis] + edge).min(dims[axis]));
            let corner = |[x, y, z]: [u32; 3]| LocalVoxelCoord::new(x, y, z);
            let mesh = mesh_cube_region(
                body.cells(),
                LocalVoxelRegion::new(corner(min), corner(max)),
                body.cell_size(),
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
            let floats: u32 = payload
                .layout
                .attributes
                .iter()
                .map(|attribute| u32::from(attribute.components))
                .sum();
            readout.mesh_bytes += 4 * u64::from(payload.layout.vertex_count) * u64::from(floats)
                + 4 * u64::from(payload.layout.index_count);
            operations.push(RenderDiff::ReplaceMeshPayload { handle, payload });
        }
        Ok(())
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
    mesh: MeshPayload,
    body: &VoxelBody,
    look: &BoundLook,
    periods: &Periods,
    unbound: &mut BTreeSet<u16>,
) -> MeshPayloadDescriptor {
    let slots: Vec<u16> = mesh
        .groups
        .iter()
        .map(|group| {
            look.slot(group).unwrap_or_else(|| {
                unbound.insert(group.material_slot);
                look.materials.len() as u16
            })
        })
        .collect();
    let origin = body.texture_origin();
    let origin = [origin.x, origin.y, origin.z];
    let uvs = placed_tile_coordinates(
        &mesh.tile_coordinates,
        mesh.groups
            .iter()
            .zip(&slots)
            .map(|(group, slot)| TiledGroup {
                slot: *slot,
                state: group.state,
                direction: group.direction,
                indices: &mesh.indices[group.start as usize..][..group.count as usize],
            }),
        origin,
        periods,
    );
    let attribute = |name, components| MeshAttribute {
        name,
        components,
        kind: MeshAttributeKind::F32,
    };
    let mut attributes = vec![
        attribute(MeshAttributeName::Position, 3),
        attribute(MeshAttributeName::Normal, 3),
        attribute(MeshAttributeName::Uv, 2),
    ];
    // The corner shade is the vertex colour's alpha, as a scene chunk's is.
    let shaded = !mesh.occlusion.is_empty();
    let colors: Option<Vec<f32>> = shaded.then(|| {
        mesh.occlusion
            .iter()
            .flat_map(|shade| [1.0, 1.0, 1.0, *shade])
            .collect()
    });
    if shaded {
        attributes.push(attribute(MeshAttributeName::Color, 4));
    }
    MeshPayloadDescriptor {
        layout: MeshBufferLayout {
            vertex_count: (mesh.positions.len() / 3) as u32,
            index_count: mesh.indices.len() as u32,
            index_width: MeshIndexWidth::U32,
            attributes,
        },
        groups: draw_groups(mesh.groups.iter().zip(&slots).map(|(group, slot)| {
            MeshGroupDescriptor {
                material_slot: *slot,
                start: group.start,
                count: group.count,
            }
        })),
        bounds: MeshBoundsDescriptor {
            min: mesh.bounds.min,
            max: mesh.bounds.max,
        },
        source: MeshPayloadSource::Inline {
            positions: mesh.positions.into(),
            normals: mesh.normals.into(),
            uvs: Some(uvs.into()),
            colors: colors.map(Into::into),
            indices: mesh.indices.into(),
        },
        provenance: MeshProvenance::VoxelChunk,
        layer_weights: None,
        layer_palette: Vec::new(),
        billboard: false,
        vertex_occlusion: shaded,
        texture_space: Some(MeshTextureSpace {
            cell_size: body.cell_size() as f32,
            origin: origin.map(|cell| cell as f32),
            plane_uvs: false,
        }),
        distance_field: None,
        morph: None,
        product_data: None,
        water_bed: None,
    }
}
