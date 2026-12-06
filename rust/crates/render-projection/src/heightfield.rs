//! Heightfield terrain tiles as renderer nodes (#9842): a group node per
//! heightfield, placed in its layer and focused for the tiles' geomorph
//! (`RenderDiff::SetMorphFocus`), and beneath it one static mesh instance
//! per meshed tile, shown while the tile is drawn. Hiding the heightfield
//! hides its node, and with it every tile and their shadows; the tiles stay.
//!
//! Removals come back as [`HeightfieldRemovals`]: a node or mesh made before
//! this call is removed `early`, ahead of the call's Graphics work (a
//! material a heightfield held may be released in the same call), and one
//! made during it `late`, after the operations that made it.

use std::collections::{BTreeMap, BTreeSet};

use render_model::{
    Geometry, MeshAttribute, MeshAttributeKind, MeshAttributeName, MeshBoundsDescriptor,
    MeshBufferLayout, MeshCollisionPolicy, MeshGroupDescriptor, MeshIndexWidth, MeshMaterialSlot,
    MeshMorph, MeshPayloadDescriptor, MeshPayloadSource, MeshProvenance, MeshTextureSpace,
    RenderDiff, RenderLayer, RenderMetadata, RenderNode, ShadowCasting, StaticMeshAsset,
    StaticMeshInstanceDescriptor, Transform,
};
use svc_mesh::heightfield::{TileKey, TileMesh};

use crate::{HandleAllocationError, RenderHandleNamespace, StableHandleRegistry};

/// Where a heightfield stands: its point (0, 0, 0) and the layer units one
/// of its units spans, and whether it is drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HeightfieldPlacement {
    pub origin: [f32; 3],
    pub scale: f32,
    pub layer: RenderLayer,
    pub shadow_casting: ShadowCasting,
    pub visible: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum NodeKey {
    Root(u64),
    Tile(u64, TileKey),
}

#[derive(Debug, Clone)]
struct Projected {
    placement: HeightfieldPlacement,
    focus: Option<[f64; 2]>,
    /// Each tile's node and whether it is shown.
    tiles: BTreeMap<TileKey, bool>,
}

/// The renderer nodes of every heightfield.
#[derive(Debug, Clone)]
pub struct HeightfieldProjector {
    registry: StableHandleRegistry<NodeKey>,
    heightfields: BTreeMap<u64, Projected>,
    /// Nodes made or meshes defined since [`Self::begin_call`].
    fresh: BTreeSet<NodeKey>,
}

impl Default for HeightfieldProjector {
    fn default() -> Self {
        Self {
            registry: StableHandleRegistry::new(RenderHandleNamespace::HEIGHTFIELD),
            heightfields: BTreeMap::new(),
            fresh: BTreeSet::new(),
        }
    }
}

/// Removal operations, by when they apply (see the module notes).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HeightfieldRemovals {
    pub early: Vec<RenderDiff>,
    pub late: Vec<RenderDiff>,
}

impl HeightfieldRemovals {
    fn push(&mut self, fresh: bool, operations: impl IntoIterator<Item = RenderDiff>) {
        if fresh {
            self.late.extend(operations);
        } else {
            self.early.extend(operations);
        }
    }

    pub fn extend(&mut self, other: HeightfieldRemovals) {
        self.early.extend(other.early);
        self.late.extend(other.late);
    }
}

/// The static mesh a tile draws as.
pub fn heightfield_tile_asset(heightfield: u64, key: TileKey) -> String {
    format!(
        "mesh/heightfield-{heightfield}/{}/{}/{}",
        key.ring, key.x, key.z
    )
}

impl HeightfieldProjector {
    /// A product call begins: what it makes is fresh until the next.
    pub fn begin_call(&mut self) {
        self.fresh.clear();
    }

    /// Create the heightfield's node, or move, show or hide it.
    pub fn place(
        &mut self,
        heightfield: u64,
        placement: HeightfieldPlacement,
    ) -> Result<Vec<RenderDiff>, HandleAllocationError> {
        let transform = Transform {
            translation: placement.origin,
            scale: [placement.scale; 3],
            ..Transform::IDENTITY
        };
        match self.heightfields.get_mut(&heightfield) {
            Some(projected) => {
                if projected.placement == placement {
                    return Ok(Vec::new());
                }
                let visible =
                    (projected.placement.visible != placement.visible).then_some(placement.visible);
                projected.placement = placement;
                let handle = self.registry.handle_of(&NodeKey::Root(heightfield));
                Ok(handle
                    .map(|handle| RenderDiff::Update {
                        handle,
                        transform: Some(transform),
                        material: None,
                        visible,
                        metadata: None,
                    })
                    .into_iter()
                    .collect())
            }
            None => {
                let handle = self.registry.allocate(NodeKey::Root(heightfield))?;
                self.fresh.insert(NodeKey::Root(heightfield));
                self.heightfields.insert(
                    heightfield,
                    Projected {
                        placement,
                        focus: None,
                        tiles: BTreeMap::new(),
                    },
                );
                let mut node = RenderNode::new(Geometry::Group);
                node.transform = transform;
                node.layer = placement.layer;
                node.visible = placement.visible;
                Ok(vec![RenderDiff::Create {
                    handle,
                    parent: None,
                    node,
                }])
            }
        }
    }

    /// Move the point the tiles morph about (heightfield units).
    pub fn focus(&mut self, heightfield: u64, focus: Option<[f64; 2]>) -> Vec<RenderDiff> {
        let Some(projected) = self.heightfields.get_mut(&heightfield) else {
            return Vec::new();
        };
        if projected.focus == focus {
            return Vec::new();
        }
        projected.focus = focus;
        self.registry
            .handle_of(&NodeKey::Root(heightfield))
            .map(|handle| RenderDiff::SetMorphFocus { handle, focus })
            .into_iter()
            .collect()
    }

    /// Define (or redefine) a tile's mesh, with its node where it stands,
    /// shown or hidden.
    pub fn mesh(
        &mut self,
        heightfield: u64,
        key: TileKey,
        origin: [f64; 2],
        mesh: &TileMesh,
        materials: &BTreeMap<u32, String>,
        shown: bool,
    ) -> Result<Vec<RenderDiff>, HandleAllocationError> {
        let Some(projected) = self.heightfields.get_mut(&heightfield) else {
            return Ok(Vec::new());
        };
        self.fresh.insert(NodeKey::Tile(heightfield, key));
        let asset = heightfield_tile_asset(heightfield, key);
        let mut operations = vec![RenderDiff::DefineStaticMesh {
            asset: tile_asset(&asset, origin, mesh, materials),
        }];
        if let std::collections::btree_map::Entry::Vacant(entry) = projected.tiles.entry(key) {
            let parent = self.registry.handle_of(&NodeKey::Root(heightfield));
            let handle = self.registry.allocate(NodeKey::Tile(heightfield, key))?;
            entry.insert(shown);
            operations.push(RenderDiff::CreateStaticMeshInstance {
                handle,
                parent,
                instance: StaticMeshInstanceDescriptor {
                    asset,
                    transform: Transform {
                        translation: [origin[0] as f32, 0.0, origin[1] as f32],
                        ..Transform::IDENTITY
                    },
                    visible: shown,
                    material_overrides: Vec::new(),
                    metadata: RenderMetadata::default(),
                    layer: projected.placement.layer,
                    shadow_casting: projected.placement.shadow_casting,
                },
            });
        } else {
            operations.extend(self.show(heightfield, key, shown));
        }
        Ok(operations)
    }

    /// Show or hide a tile's node.
    pub fn show(&mut self, heightfield: u64, key: TileKey, shown: bool) -> Vec<RenderDiff> {
        let Some(current) = self
            .heightfields
            .get_mut(&heightfield)
            .and_then(|projected| projected.tiles.get_mut(&key))
        else {
            return Vec::new();
        };
        if *current == shown {
            return Vec::new();
        }
        *current = shown;
        self.registry
            .handle_of(&NodeKey::Tile(heightfield, key))
            .map(|handle| RenderDiff::Update {
                handle,
                transform: None,
                material: None,
                visible: Some(shown),
                metadata: None,
            })
            .into_iter()
            .collect()
    }

    /// Remove a tile's node and mesh.
    pub fn remove_tile(&mut self, heightfield: u64, key: TileKey) -> HeightfieldRemovals {
        let mut removals = HeightfieldRemovals::default();
        let removed = self
            .heightfields
            .get_mut(&heightfield)
            .and_then(|projected| projected.tiles.remove(&key));
        let node = NodeKey::Tile(heightfield, key);
        if let (Some(_), Some(handle)) = (removed, self.registry.remove(&node)) {
            let fresh = self.fresh.remove(&node);
            removals.push(
                fresh,
                [
                    RenderDiff::Destroy { handle },
                    RenderDiff::ReleaseStaticMesh {
                        asset: heightfield_tile_asset(heightfield, key),
                    },
                ],
            );
        }
        removals
    }

    /// Remove a heightfield: its tiles and its node.
    pub fn remove(&mut self, heightfield: u64) -> HeightfieldRemovals {
        let mut removals = HeightfieldRemovals::default();
        let Some(projected) = self.heightfields.get(&heightfield) else {
            return removals;
        };
        let keys: Vec<TileKey> = projected.tiles.keys().copied().collect();
        for key in keys {
            removals.extend(self.remove_tile(heightfield, key));
        }
        self.heightfields.remove(&heightfield);
        let node = NodeKey::Root(heightfield);
        if let Some(handle) = self.registry.remove(&node) {
            let fresh = self.fresh.remove(&node);
            removals.push(fresh, [RenderDiff::Destroy { handle }]);
        }
        removals
    }
}

/// A tile's mesh as a static mesh asset: its groups' material indices as
/// slots bound to the heightfield's materials, its uvs and triplanar
/// positions in the heightfield's own units.
fn tile_asset(
    asset: &str,
    origin: [f64; 2],
    mesh: &TileMesh,
    materials: &BTreeMap<u32, String>,
) -> StaticMeshAsset {
    let vertex_count = (mesh.positions.len() / 3) as u32;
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
    if mesh.colors.is_some() {
        attributes.push(attribute(MeshAttributeName::Color, 4));
    }
    let groups: Vec<MeshGroupDescriptor> = mesh
        .groups
        .iter()
        .map(|(material, start, count)| MeshGroupDescriptor {
            material_slot: *material as u16,
            start: *start,
            count: *count,
        })
        .collect();
    let material_slots = mesh
        .groups
        .iter()
        .filter_map(|(material, _, _)| {
            Some(MeshMaterialSlot {
                slot: *material as u16,
                material: materials.get(material)?.clone(),
            })
        })
        .collect();
    StaticMeshAsset {
        asset: asset.to_owned(),
        payload: MeshPayloadDescriptor {
            layout: MeshBufferLayout {
                vertex_count,
                index_count: mesh.indices.len() as u32,
                index_width: MeshIndexWidth::U32,
                attributes,
            },
            groups,
            bounds: MeshBoundsDescriptor {
                min: mesh.min,
                max: mesh.max,
            },
            source: MeshPayloadSource::Inline {
                positions: mesh.positions.clone().into(),
                normals: mesh.normals.clone().into(),
                uvs: Some(mesh.uvs.clone().into()),
                colors: mesh.colors.clone().map(Into::into),
                indices: mesh.indices.clone().into(),
            },
            provenance: MeshProvenance::Generated,
            layer_weights: (!mesh.layer_weights.is_empty())
                .then(|| mesh.layer_weights.clone().into()),
            layer_palette: mesh.layer_palette.clone(),
            billboard: false,
            vertex_occlusion: false,
            texture_space: Some(MeshTextureSpace {
                cell_size: 1.0,
                origin: [origin[0] as f32, 0.0, origin[1] as f32],
                plane_uvs: true,
            }),
            distance_field: None,
            morph: mesh
                .morph
                .as_ref()
                .zip(mesh.morph_range)
                .map(|(targets, (start, end))| MeshMorph {
                    targets: targets.clone(),
                    start: start as f32,
                    end: end as f32,
                }),
            product_data: None,
        },
        material_slots,
        collision: MeshCollisionPolicy::VisualOnly,
        deferred: false,
    }
}
