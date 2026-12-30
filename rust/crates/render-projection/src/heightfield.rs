//! Heightfield terrain tiles as renderer nodes (#9842): a group node per
//! heightfield, placed in its layer and focused for the tiles' geomorph
//! (`RenderDiff::SetMorphFocus`, each tile's floors `SetMorphFloors`), and beneath it one static mesh instance
//! per tile with a page, its samples the instance's asset
//! (`render_model::HeightfieldPayload`), shown while the tile is drawn. A tile with water has a
//! second instance beside it, its water channel's surface, shown, hidden and
//! removed with it; it casts no shadow. Hiding the heightfield hides its
//! node, and with it every tile and their shadows; the tiles stay.
//!
//! Removals come back as [`HeightfieldRemovals`]: a node or mesh made before
//! this call is removed `early`, ahead of the call's Graphics work (a
//! material a heightfield held may be released in the same call), and one
//! made during it `late`, after the operations that made it.

use std::collections::{BTreeMap, BTreeSet};

use render_model::{
    Geometry, HeightfieldCoarser, HeightfieldPayload, MeshAttribute, MeshAttributeKind,
    MeshAttributeName, MeshBoundsDescriptor, MeshBufferLayout, MeshCollisionPolicy,
    MeshGroupDescriptor, MeshIndexWidth, MeshMaterialSlot, MeshPayloadDescriptor,
    MeshPayloadSource, MeshProvenance, MeshTextureSpace, RenderDiff, RenderHandle, RenderLayer,
    RenderMetadata, RenderNode, ShadowCasting, StaticMeshAsset, StaticMeshInstanceDescriptor,
    Transform,
};
use svc_mesh::heightfield::{TileKey, TilePage};

use crate::{RenderHandleNamespace, StableHandleRegistry};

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
    Water(u64, TileKey),
}

#[derive(Debug, Clone, Copy)]
struct ProjectedTile {
    shown: bool,
    /// It has a water node.
    water: bool,
    /// The least its corners have morphed.
    floors: [u32; 4],
}

#[derive(Debug, Clone)]
struct Projected {
    placement: HeightfieldPlacement,
    focus: Option<[f64; 2]>,
    /// Each tile's node, whether it is shown and whether it draws water.
    tiles: BTreeMap<TileKey, ProjectedTile>,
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

/// The static mesh a tile's water draws as.
pub fn heightfield_water_asset(heightfield: u64, key: TileKey) -> String {
    format!(
        "mesh/heightfield-{heightfield}/water/{}/{}/{}",
        key.ring, key.x, key.z
    )
}

impl HeightfieldProjector {
    /// A product call begins: what it makes is fresh until the next.
    pub fn begin_call(&mut self) {
        self.fresh.clear();
    }

    /// Create the heightfield's node, or move, show or hide it.
    pub fn place(&mut self, heightfield: u64, placement: HeightfieldPlacement) -> Vec<RenderDiff> {
        let transform = Transform {
            translation: placement.origin,
            scale: [placement.scale; 3],
            ..Transform::IDENTITY
        };
        match self.heightfields.get_mut(&heightfield) {
            Some(projected) => {
                if projected.placement == placement {
                    return Vec::new();
                }
                let visible =
                    (projected.placement.visible != placement.visible).then_some(placement.visible);
                projected.placement = placement;
                let handle = self.registry.handle_of(&NodeKey::Root(heightfield));
                handle
                    .map(|handle| RenderDiff::Update {
                        handle,
                        transform: Some(transform),
                        material: None,
                        visible,
                        metadata: None,
                    })
                    .into_iter()
                    .collect()
            }
            None => {
                let handle = self.registry.allocate(NodeKey::Root(heightfield));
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
                vec![RenderDiff::Create {
                    handle,
                    parent: None,
                    node,
                }]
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

    /// Define (or redefine) a tile's page, with its node where it stands,
    /// shown or hidden; and its water's, drawn with `water` (the channel's
    /// material), or removed where the tile has none now.
    #[allow(clippy::too_many_arguments)]
    pub fn page(
        &mut self,
        heightfield: u64,
        key: TileKey,
        origin: [f64; 2],
        page: &TilePage,
        materials: &BTreeMap<u32, String>,
        water: Option<&str>,
        shown: bool,
    ) -> Vec<RenderDiff> {
        let Some(projected) = self.heightfields.get_mut(&heightfield) else {
            return Vec::new();
        };
        self.fresh.insert(NodeKey::Tile(heightfield, key));
        let asset = heightfield_tile_asset(heightfield, key);
        let mut operations = vec![RenderDiff::DefineStaticMesh {
            asset: tile_asset(&asset, origin, page, materials),
        }];
        let placement = projected.placement;
        let parent = self.registry.handle_of(&NodeKey::Root(heightfield));
        let instance = |asset: String, shadow_casting| StaticMeshInstanceDescriptor {
            asset,
            transform: Transform {
                translation: [origin[0] as f32, 0.0, origin[1] as f32],
                ..Transform::IDENTITY
            },
            visible: shown,
            material_overrides: Vec::new(),
            metadata: RenderMetadata::default(),
            layer: placement.layer,
            shadow_casting,
        };
        let had_water = match projected.tiles.get(&key) {
            None => {
                let handle = self.registry.allocate(NodeKey::Tile(heightfield, key));
                projected.tiles.insert(
                    key,
                    ProjectedTile {
                        shown,
                        water: false,
                        floors: [0; 4],
                    },
                );
                operations.push(RenderDiff::CreateStaticMeshInstance {
                    handle,
                    parent,
                    instance: instance(asset, placement.shadow_casting),
                });
                false
            }
            Some(tile) => tile.water,
        };
        let water_asset = heightfield_water_asset(heightfield, key);
        match (page.water.zip(water), had_water) {
            (Some((bounds, material)), _) => {
                operations.push(RenderDiff::DefineStaticMesh {
                    asset: water_asset_of(&water_asset, origin, page, bounds, material),
                });
                if !had_water {
                    let node = NodeKey::Water(heightfield, key);
                    let handle = self.registry.allocate(node);
                    self.fresh.insert(node);
                    // Shown as the tile is now; `show` below moves both.
                    let ProjectedTile {
                        shown: tile_shown,
                        floors,
                        ..
                    } = projected.tiles[&key];
                    let mut water_instance = instance(water_asset, ShadowCasting::None);
                    water_instance.visible = tile_shown;
                    operations.push(RenderDiff::CreateStaticMeshInstance {
                        handle,
                        parent,
                        instance: water_instance,
                    });
                    if floors != [0; 4] {
                        operations.push(RenderDiff::SetMorphFloors { handle, floors });
                    }
                    if let Some(tile) = projected.tiles.get_mut(&key) {
                        tile.water = true;
                    }
                }
            }
            (None, true) => {
                let node = NodeKey::Water(heightfield, key);
                if let Some(handle) = self.registry.remove(&node) {
                    self.fresh.remove(&node);
                    operations.push(RenderDiff::Destroy { handle });
                    operations.push(RenderDiff::ReleaseStaticMesh { asset: water_asset });
                }
                if let Some(tile) = projected.tiles.get_mut(&key) {
                    tile.water = false;
                }
            }
            (None, false) => {}
        }
        operations.extend(self.show(heightfield, key, shown));
        operations
    }

    /// Show or hide a tile's node, and its water's.
    pub fn show(&mut self, heightfield: u64, key: TileKey, shown: bool) -> Vec<RenderDiff> {
        let Some(current) = self
            .heightfields
            .get_mut(&heightfield)
            .and_then(|projected| projected.tiles.get_mut(&key))
        else {
            return Vec::new();
        };
        if current.shown == shown {
            return Vec::new();
        }
        current.shown = shown;
        let update = |handle: RenderHandle| RenderDiff::Update {
            handle,
            transform: None,
            material: None,
            visible: Some(shown),
            metadata: None,
        };
        let water = current.water;
        let mut operations: Vec<RenderDiff> = self
            .registry
            .handle_of(&NodeKey::Tile(heightfield, key))
            .map(update)
            .into_iter()
            .collect();
        if water {
            operations.extend(
                self.registry
                    .handle_of(&NodeKey::Water(heightfield, key))
                    .map(update),
            );
        }
        operations
    }

    /// The least each of a tile's corners has morphed, and its water's
    /// (`svc_heightfield::Level::floors`).
    pub fn level(&mut self, heightfield: u64, key: TileKey, floors: [u32; 4]) -> Vec<RenderDiff> {
        let Some(current) = self
            .heightfields
            .get_mut(&heightfield)
            .and_then(|projected| projected.tiles.get_mut(&key))
            .filter(|tile| tile.floors != floors)
        else {
            return Vec::new();
        };
        current.floors = floors;
        [
            Some(NodeKey::Tile(heightfield, key)),
            current.water.then_some(NodeKey::Water(heightfield, key)),
        ]
        .into_iter()
        .flatten()
        .filter_map(|node| self.registry.handle_of(&node))
        .map(|handle| RenderDiff::SetMorphFloors { handle, floors })
        .collect()
    }

    /// Remove a tile's node and mesh, and its water's.
    pub fn remove_tile(&mut self, heightfield: u64, key: TileKey) -> HeightfieldRemovals {
        let mut removals = HeightfieldRemovals::default();
        let removed = self
            .heightfields
            .get_mut(&heightfield)
            .and_then(|projected| projected.tiles.remove(&key));
        let node = NodeKey::Tile(heightfield, key);
        if let (Some(tile), Some(handle)) = (removed, self.registry.remove(&node)) {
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
            let node = NodeKey::Water(heightfield, key);
            if let (true, Some(handle)) = (tile.water, self.registry.remove(&node)) {
                let fresh = self.fresh.remove(&node);
                removals.push(
                    fresh,
                    [
                        RenderDiff::Destroy { handle },
                        RenderDiff::ReleaseStaticMesh {
                            asset: heightfield_water_asset(heightfield, key),
                        },
                    ],
                );
            }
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

/// A tile's ground as a static mesh asset, its samples shared: a slot for
/// each material index they name, bound to the heightfield's material, and
/// triplanar positions in the heightfield's own units.
fn tile_asset(
    asset: &str,
    origin: [f64; 2],
    page: &TilePage,
    materials: &BTreeMap<u32, String>,
) -> StaticMeshAsset {
    let mut out = asset_of(asset, origin, page, false, (page.min, page.max));
    let count = out.payload.layout.index_count;
    out.payload.groups = page
        .materials()
        .iter()
        .map(|material| group(*material as u16, count))
        .collect();
    out.payload.layer_weights = page.layer_weights().cloned().map(Into::into);
    out.payload.layer_palette = page.layer_palette().to_vec();
    out.material_slots = page
        .materials()
        .iter()
        .filter_map(|material| {
            Some(MeshMaterialSlot {
                slot: *material as u16,
                material: materials.get(material)?.clone(),
            })
        })
        .collect();
    out
}

/// A tile's water as a static mesh asset of one slot drawn with the
/// channel's material, with the product's water data if the samples gave it.
fn water_asset_of(
    asset: &str,
    origin: [f64; 2],
    page: &TilePage,
    bounds: ([f32; 3], [f32; 3]),
    material: &str,
) -> StaticMeshAsset {
    let mut out = asset_of(asset, origin, page, true, bounds);
    out.payload.groups = vec![group(0, out.payload.layout.index_count)];
    out.payload.product_data = page.water_data().cloned().map(Into::into);
    out.material_slots = vec![MeshMaterialSlot {
        slot: 0,
        material: material.to_owned(),
    }];
    out
}

fn group(material_slot: u16, count: u32) -> MeshGroupDescriptor {
    MeshGroupDescriptor {
        material_slot,
        start: 0,
        count,
    }
}

/// What a page's ground and its `water` share: the samples they draw from.
fn asset_of(
    asset: &str,
    origin: [f64; 2],
    page: &TilePage,
    water: bool,
    (min, max): ([f32; 3], [f32; 3]),
) -> StaticMeshAsset {
    let (vertex_count, index_count) = HeightfieldPayload::counts(page.cells(), water);
    let coarser = page
        .coarser
        .as_ref()
        .zip(page.morph)
        .map(|(coarser, (start, end))| HeightfieldCoarser {
            ratio: coarser.ratio,
            offset: coarser.offset,
            cells: coarser.cells,
            heights: coarser.heights.clone().into(),
            water_heights: coarser
                .water_heights
                .clone()
                .filter(|_| water)
                .map(Into::into),
            start: start as f32,
            end: end as f32,
        });
    let ground = !water;
    StaticMeshAsset {
        asset: asset.to_owned(),
        payload: MeshPayloadDescriptor {
            layout: MeshBufferLayout {
                vertex_count,
                index_count,
                index_width: MeshIndexWidth::U32,
                attributes: [
                    (MeshAttributeName::Position, 3),
                    (MeshAttributeName::Normal, 3),
                ]
                .map(|(name, components)| MeshAttribute {
                    name,
                    components,
                    kind: MeshAttributeKind::F32,
                })
                .into(),
            },
            groups: Vec::new(),
            bounds: MeshBoundsDescriptor { min, max },
            source: MeshPayloadSource::Heightfield(Box::new(HeightfieldPayload {
                water,
                cells: page.cells(),
                cell_size: page.cell_size() as f32,
                skirt: page.skirt as f32,
                heights: page.heights().clone().into(),
                water_heights: page
                    .water_heights()
                    .cloned()
                    .filter(|_| water)
                    .map(Into::into),
                colors: page.colors().cloned().filter(|_| ground).map(Into::into),
                materials: page
                    .vertex_materials()
                    .cloned()
                    .filter(|_| ground)
                    .map(Into::into),
                coarser,
            })),
            provenance: MeshProvenance::Generated,
            layer_weights: None,
            layer_palette: Vec::new(),
            billboard: false,
            vertex_occlusion: false,
            texture_space: Some(MeshTextureSpace {
                cell_size: 1.0,
                origin: [origin[0] as f32, 0.0, origin[1] as f32],
                plane_uvs: true,
            }),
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
