//! Heightfield terrain for render tests (`tests/heightfield.rs`,
//! `tests/heightfield_water.rs`, `tests/snow.rs`): rings of tiles from `svc_mesh::heightfield_tiles`,
//! projected by `HeightfieldProjector` as the services settle a call.

#![allow(dead_code, reason = "each test binary uses a subset")]

use std::collections::BTreeMap;

use render_model::*;
use render_projection::{HeightfieldPlacement, HeightfieldProjector};
use svc_mesh::heightfield::{HeightfieldLayout, HeightfieldRingSpec, TileSamples};
use svc_mesh::heightfield_tiles::HeightfieldTiles;

/// How a tile weighs a terrain layer material: six layers' weights at a
/// point.
#[derive(Clone, Copy)]
pub struct Layers {
    pub weights: fn(f64, f64) -> [f32; 6],
}

/// A tile's tint and hard material at a point.
#[derive(Clone, Copy)]
pub struct Paint {
    pub tint: fn(f64, f64) -> [f32; 4],
    pub material: fn(f64, f64) -> u32,
}

fn samples(
    ground: fn(f64, f64) -> f32,
    layers: Option<Layers>,
    paint: Option<Paint>,
    water: Option<fn(f64, f64) -> f32>,
    layout: &HeightfieldLayout,
    key: svc_mesh::heightfield::TileKey,
) -> TileSamples<'static> {
    let cell = layout.rings[key.ring as usize].cell_size;
    let origin = layout.origin(key);
    let side = layout.height_side() as i64;
    let layer_weights = layers.map(|layers| {
        let vertices = layout.side() as i64;
        (0..vertices * vertices)
            .flat_map(|index| {
                let (i, j) = (index % vertices, index / vertices);
                let six =
                    (layers.weights)(origin[0] + i as f64 * cell, origin[1] + j as f64 * cell);
                let mut all = [0.0; MAX_TERRAIN_LAYERS];
                all[..6].copy_from_slice(&six);
                all
            })
            .collect()
    });
    let sampled = |height: fn(f64, f64) -> f32| {
        (0..side * side)
            .map(|index| {
                let (i, j) = (index % side - 1, index / side - 1);
                height(origin[0] + i as f64 * cell, origin[1] + j as f64 * cell)
            })
            .collect()
    };
    let points = || {
        let vertices = layout.side() as i64;
        (0..vertices * vertices).map(move |index| {
            let (i, j) = (index % vertices, index / vertices);
            (origin[0] + i as f64 * cell, origin[1] + j as f64 * cell)
        })
    };
    TileSamples {
        layer_weights,
        colors: paint.map(|paint| points().map(|(x, z)| (paint.tint)(x, z)).collect()),
        materials: paint.map(|paint| points().map(|(x, z)| (paint.material)(x, z)).collect()),
        heights: sampled(ground),
        water_heights: water.map(sampled),
        ..TileSamples::default()
    }
}

/// A height at a point of the heightfield.
type Height = fn(f64, f64) -> f32;

/// Heightfield terrain as the services draw it, sampled from `ground`.
pub struct Terrain {
    ground: fn(f64, f64) -> f32,
    layers: Option<Layers>,
    paint: Option<Paint>,
    /// The water channel's level at a sample (NaN: dry) and its material.
    water: Option<(Height, String)>,
    tiles: HeightfieldTiles,
    projector: HeightfieldProjector,
    materials: BTreeMap<u32, String>,
    /// Where the heightfield's point (0, 0, 0) stands.
    origin: [f32; 3],
    /// Layer units a heightfield unit spans.
    scale: f32,
}

impl Terrain {
    /// 8-cell tiles: half-metre cells within 10 m, 2 m cells within 100 m.
    pub fn new(ground: fn(f64, f64) -> f32) -> Self {
        Self::layered(ground, None)
    }

    /// The same, weighing `layers` of a terrain layer material.
    pub fn layered(ground: fn(f64, f64) -> f32, layers: Option<Layers>) -> Self {
        let layout = HeightfieldLayout::new(
            8,
            &[
                HeightfieldRingSpec {
                    cell_size: 0.5,
                    reach: 10.0,
                },
                HeightfieldRingSpec {
                    cell_size: 2.0,
                    reach: 100.0,
                },
            ],
        )
        .unwrap();
        Self::laid_out(ground, layers, layout)
    }

    /// `ground` in rings of `rings` (cell size, reach) of `tile_cells`-cell
    /// tiles.
    pub fn rings(ground: fn(f64, f64) -> f32, tile_cells: u32, rings: &[(f64, f64)]) -> Self {
        let rings: Vec<HeightfieldRingSpec> = rings
            .iter()
            .map(|(cell_size, reach)| HeightfieldRingSpec {
                cell_size: *cell_size,
                reach: *reach,
            })
            .collect();
        Self::laid_out(
            ground,
            None,
            HeightfieldLayout::new(tile_cells, &rings).unwrap(),
        )
    }

    /// `rings`, weighing `layers` of a terrain layer material.
    pub fn layered_rings(
        ground: fn(f64, f64) -> f32,
        layers: Layers,
        tile_cells: u32,
        rings: &[(f64, f64)],
    ) -> Self {
        let mut terrain = Self::rings(ground, tile_cells, rings);
        terrain.layers = Some(layers);
        terrain
    }

    fn laid_out(
        ground: fn(f64, f64) -> f32,
        layers: Option<Layers>,
        layout: HeightfieldLayout,
    ) -> Self {
        Self {
            ground,
            layers,
            paint: None,
            water: None,
            tiles: HeightfieldTiles::new(layout),
            projector: HeightfieldProjector::default(),
            materials: BTreeMap::from([(0, "material/ground".to_owned())]),
            origin: [0.0; 3],
            scale: 1.0,
        }
    }

    /// The same, painted: `materials` are the names of materials 0 and on.
    pub fn painted(self, paint: Paint, materials: &[&str]) -> Self {
        Self {
            paint: Some(paint),
            materials: (0..)
                .zip(materials.iter().map(|name| (*name).to_owned()))
                .collect(),
            ..self
        }
    }

    /// The same, its point (0, 0, 0) standing at `origin`.
    pub fn placed(self, origin: [f32; 3]) -> Self {
        Self { origin, ..self }
    }

    /// The same, one of its units spanning `scale` layer units.
    pub fn scaled(self, scale: f32) -> Self {
        Self { scale, ..self }
    }

    /// The same with a water channel at `level` (NaN: dry), drawn with
    /// `material`.
    pub fn with_water(self, level: fn(f64, f64) -> f32, material: &str) -> Self {
        Self {
            water: Some((level, material.to_owned())),
            ..self
        }
    }

    /// How far along a ray the drawn ground is, as the services pick it.
    pub fn pick(&self, origin: [f32; 3], direction: [f32; 3]) -> Option<f64> {
        self.tiles
            .pick(origin.map(f64::from), direction.map(f64::from))
            .map(|(_, hit)| hit.distance)
    }

    /// Focus on `focus`, sample every tile asked for, and project as the
    /// services settle a call under heightfield id `1`.
    pub fn settle(&mut self, focus: [f64; 2]) -> Vec<RenderDiff> {
        let mut projector = std::mem::take(&mut self.projector);
        let ops = self.settle_on(1, focus, &mut projector);
        self.projector = projector;
        ops
    }

    /// Like [`Self::settle`], projecting through `other.projector` under `id`
    /// so handle identities never collide between two terrains in one scene.
    pub fn settle_with(&mut self, other: &mut Self, id: u64, focus: [f64; 2]) -> Vec<RenderDiff> {
        self.settle_on(id, focus, &mut other.projector)
    }

    /// Remove every node and mesh projected under `id` through `self.projector`.
    pub fn remove_id(&mut self, id: u64) -> Vec<RenderDiff> {
        let removals = self.projector.remove(id);
        removals.early.into_iter().chain(removals.late).collect()
    }

    fn settle_on(
        &mut self,
        id: u64,
        focus: [f64; 2],
        projector: &mut HeightfieldProjector,
    ) -> Vec<RenderDiff> {
        self.tiles.set_focus(Some(focus));
        for request in self.tiles.requests(0) {
            let samples = samples(
                self.ground,
                self.layers,
                self.paint,
                self.water.as_ref().map(|(level, _)| *level),
                self.tiles.layout(),
                request.key,
            );
            assert!(self.tiles.commit(request.key, request.revision, samples));
        }
        self.tiles.page();
        let changes = self.tiles.take_changes();
        let mut ops = projector.place(
            id,
            HeightfieldPlacement {
                origin: self.origin,
                scale: self.scale,
                layer: RenderLayer::Scene,
                shadow_casting: ShadowCasting::Cast,
                visible: true,
            },
        );
        ops.extend(projector.focus(id, self.tiles.focus()));
        for key in changes.evicted {
            let removals = projector.remove_tile(id, key);
            ops.extend(removals.early.into_iter().chain(removals.late));
        }
        for key in changes.paged {
            let origin = self.tiles.layout().origin(key);
            match self.tiles.page_of(key) {
                Some(page) => ops.extend(projector.page(
                    id,
                    key,
                    origin,
                    page,
                    &self.materials,
                    self.water.as_ref().map(|(_, material)| material.as_str()),
                    self.tiles.is_drawn(key),
                )),
                None => {
                    let removals = projector.remove_tile(id, key);
                    ops.extend(removals.early.into_iter().chain(removals.late));
                }
            }
        }
        for key in changes.shown.into_iter().chain(changes.hidden) {
            ops.extend(projector.show(id, key, self.tiles.is_drawn(key)));
        }
        for (key, floors) in changes.levelled {
            ops.extend(projector.level(id, key, floors));
        }
        ops
    }
}
