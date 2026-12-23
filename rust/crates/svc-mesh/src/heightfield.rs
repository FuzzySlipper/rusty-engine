//! Heightfield terrain (#9842): square tiles of a product-sampled height
//! field in clipmap rings about a focus, each a page of samples (#12193) with
//! the coarser ring's samples beneath it as its morph's target, so the
//! renderer can ease every ring onto the next before its edge. What a page's
//! surface is (its triangles, normals, targets and picks) is
//! `svc-heightfield`'s.
//!
//! Ring 0 is the finest. Each ring's tile is a whole number of the finer
//! ring's tiles, and a ring covers a square of its next coarser ring's tiles
//! about the focus (the coarsest a square of its own), so a finer ring's
//! edge always lies on the coarser ring's grid lines. Every vertex of a ring
//! with a coarser one reaches its target (the coarser surface at its place)
//! by the morph's end, which is no farther from the focus than the ring's
//! region reaches whatever tile the focus stands in: tiles that enter or
//! leave as the focus moves are drawn wholly as the coarser surface, and
//! the ring's edge lies on it exactly. The coarser ring is itself unmorphed
//! wherever the finer ring reaches. Coordinates here are the heightfield's
//! own units; vertices are tile-local.

use std::sync::Arc;

use svc_heightfield::{
    coarse_error, is_hole, triangles, window_cells, CoarseLimits, Coarser, Heights, Look, Page,
    SurfacePoint, HOLE,
};
pub use svc_heightfield::{TileHit, TileMesh, TileWater};

use crate::terrain_layers::{CHUNK_TERRAIN_LAYERS, MAX_TERRAIN_LAYERS};

/// The most rings a heightfield has.
pub const MAX_HEIGHTFIELD_RINGS: usize = 8;

/// The most cells along a tile's side.
pub const MAX_HEIGHTFIELD_TILE_CELLS: u32 = 256;

/// One ring as a product asks for it: its cell's width and how far it
/// reaches from the focus, in heightfield units.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HeightfieldRingSpec {
    pub cell_size: f64,
    pub reach: f64,
}

/// A ring as laid out.
#[derive(Debug, Clone, PartialEq)]
pub struct HeightfieldRing {
    pub cell_size: f64,
    pub tile_size: f64,
    /// This ring's tiles along a side of its coarser ring's tile (1 for the
    /// coarsest).
    pub per_parent: i64,
    /// The region's half width, in region tiles: the coarser ring's tiles,
    /// or the coarsest ring's own.
    pub reach_tiles: i64,
    /// The morph's range: whole within the start, the coarser surface from
    /// the end, by the larger horizontal distance from the focus. None for
    /// the coarsest ring.
    pub morph: Option<(f64, f64)>,
    /// How far a tile's skirt hangs below its edges.
    pub skirt: f64,
}

impl HeightfieldRing {
    /// The width of the tiles the region is counted in.
    pub fn region_tile(&self) -> f64 {
        self.tile_size * self.per_parent as f64
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum HeightfieldLayoutError {
    /// No rings, or more than [`MAX_HEIGHTFIELD_RINGS`].
    RingCount,
    /// Tile cells outside 1 to [`MAX_HEIGHTFIELD_TILE_CELLS`].
    TileCells,
    /// A ring's cell size or reach is not finite and positive.
    Ring(usize),
    /// A ring's tile is not a whole number (above one) of the finer ring's.
    NotNested(usize),
    /// A ring does not reach far enough past the finer ring's region to
    /// morph onto it before its edge.
    ReachTooShort(usize),
}

/// Rings of square tiles about a focus.
#[derive(Debug, Clone, PartialEq)]
pub struct HeightfieldLayout {
    pub tile_cells: u32,
    pub rings: Vec<HeightfieldRing>,
}

/// A tile by ring and index: it spans `[x, x + 1) × [z, z + 1)` tiles of
/// its ring from the heightfield's origin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TileKey {
    pub ring: u8,
    pub x: i64,
    pub z: i64,
}

/// An inclusive rectangle of tile indices.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TileRect {
    pub min: [i64; 2],
    pub max: [i64; 2],
}

impl TileRect {
    pub fn contains(&self, x: i64, z: i64) -> bool {
        (self.min[0]..=self.max[0]).contains(&x) && (self.min[1]..=self.max[1]).contains(&z)
    }

    /// The rectangle grown by `by` tiles on every side.
    pub fn grown(&self, by: i64) -> Self {
        Self {
            min: [self.min[0] - by, self.min[1] - by],
            max: [self.max[0] + by, self.max[1] + by],
        }
    }

    pub fn tiles(&self) -> impl Iterator<Item = (i64, i64)> + '_ {
        (self.min[1]..=self.max[1])
            .flat_map(move |z| (self.min[0]..=self.max[0]).map(move |x| (x, z)))
    }
}

impl HeightfieldLayout {
    pub fn new(
        tile_cells: u32,
        specs: &[HeightfieldRingSpec],
    ) -> Result<Self, HeightfieldLayoutError> {
        if specs.is_empty() || specs.len() > MAX_HEIGHTFIELD_RINGS {
            return Err(HeightfieldLayoutError::RingCount);
        }
        if tile_cells == 0 || tile_cells > MAX_HEIGHTFIELD_TILE_CELLS {
            return Err(HeightfieldLayoutError::TileCells);
        }
        let cells = f64::from(tile_cells);
        for (index, spec) in specs.iter().enumerate() {
            let valid = |value: f64| value.is_finite() && value > 0.0;
            if !valid(spec.cell_size) || !valid(spec.reach) {
                return Err(HeightfieldLayoutError::Ring(index));
            }
        }
        let tile = |index: usize| specs[index].cell_size * cells;
        let mut per_parent = vec![1_i64; specs.len()];
        for (index, per) in per_parent.iter_mut().enumerate().take(specs.len() - 1) {
            let ratio = tile(index + 1) / tile(index);
            let whole = ratio.round();
            if whole < 2.0 || (ratio - whole).abs() > 1e-9 * whole {
                return Err(HeightfieldLayoutError::NotNested(index + 1));
            }
            *per = whole as i64;
        }
        let coarsest = specs.len() - 1;
        let reach_tiles: Vec<i64> = (0..specs.len())
            .map(|index| {
                let region = tile(index) * per_parent[index] as f64;
                ((specs[index].reach / region).ceil() as i64).max(1)
            })
            .collect();
        let mut rings = Vec::with_capacity(specs.len());
        for index in 0..specs.len() {
            // How far from the focus the finer ring's region can reach, in
            // the worst place within its centre tile: this ring is whole
            // there, so the finer ring's edge meets its unmorphed surface.
            let inner = match index {
                0 => 0.0,
                _ => (reach_tiles[index - 1] + 1) as f64 * tile(index),
            };
            let region = tile(index) * per_parent[index] as f64;
            let reach = reach_tiles[index] as f64 * region;
            let morph = if index == coarsest {
                if index > 0 && reach < inner {
                    return Err(HeightfieldLayoutError::ReachTooShort(index));
                }
                None
            } else {
                let band = if index == 0 {
                    region.min(reach / 2.0)
                } else {
                    region.min(reach - inner)
                };
                if band <= 0.0 {
                    return Err(HeightfieldLayoutError::ReachTooShort(index));
                }
                Some((reach - band, reach))
            };
            // A skirt reaches as deep as the coarser ring's cell: about
            // the most the two surfaces part by while one waits for the
            // other.
            let skirt = specs
                .get(index + 1)
                .map_or(2.0 * specs[index].cell_size, |coarser| coarser.cell_size);
            rings.push(HeightfieldRing {
                cell_size: specs[index].cell_size,
                tile_size: tile(index),
                per_parent: per_parent[index],
                reach_tiles: reach_tiles[index],
                morph,
                skirt,
            });
        }
        Ok(Self { tile_cells, rings })
    }

    /// Vertices along a tile's side.
    pub fn side(&self) -> usize {
        self.tile_cells as usize + 1
    }

    /// Height samples along a tile's side: its vertices and a ring of one
    /// more about them, for normals at its edges.
    pub fn height_side(&self) -> usize {
        self.tile_cells as usize + 3
    }

    /// The tiles of `ring` that the focus calls for.
    pub fn region(&self, ring: usize, focus: [f64; 2]) -> TileRect {
        let layout = &self.rings[ring];
        let region = layout.region_tile();
        let centre = focus.map(|value| (value / region).floor() as i64);
        let (n, k) = (layout.reach_tiles, layout.per_parent);
        TileRect {
            min: centre.map(|c| (c - n) * k),
            max: centre.map(|c| (c + n + 1) * k - 1),
        }
    }

    /// Where a tile's first vertex stands.
    pub fn origin(&self, key: TileKey) -> [f64; 2] {
        let size = self.rings[key.ring as usize].tile_size;
        [key.x as f64 * size, key.z as f64 * size]
    }

    /// The coarser ring's tile holding `key`.
    pub fn parent(&self, key: TileKey) -> Option<TileKey> {
        let k = self.rings[key.ring as usize].per_parent;
        (usize::from(key.ring) + 1 < self.rings.len()).then(|| TileKey {
            ring: key.ring + 1,
            x: key.x.div_euclid(k),
            z: key.z.div_euclid(k),
        })
    }

    /// The finer ring's tiles within `key`.
    pub fn children(&self, key: TileKey) -> impl Iterator<Item = TileKey> {
        let ring = key.ring.checked_sub(1);
        let k = ring.map_or(0, |ring| self.rings[ring as usize].per_parent);
        (0..k * k).filter_map(move |index| {
            Some(TileKey {
                ring: ring?,
                x: key.x * k + index % k,
                z: key.z * k + index / k,
            })
        })
    }
}

/// What a product samples for one tile: heights at its vertices and the
/// ring about them, `height_side()`² from sample (−1, −1), x fastest (NaN:
/// no surface); and at its vertices alone, `side()`² from (0, 0), optional
/// linear colours (a tint), terrain layer weights and material indices.
///
/// With a water channel: the water's level over each vertex, laid out as
/// the heights (NaN or none: dry), and four values per vertex for a water
/// material's product shader. A cell draws water where its ground draws and
/// all four corners have a water height.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TileSamples {
    pub heights: Vec<f32>,
    pub colors: Option<Vec<[f32; 4]>>,
    /// [`MAX_TERRAIN_LAYERS`] weights per vertex, 0 to 1, for layers 0 to
    /// 31 of a terrain layer material in order. The tile draws the
    /// [`crate::CHUNK_TERRAIN_LAYERS`] it weighs most (its palette), each vertex's
    /// weights normalized.
    pub layer_weights: Option<Vec<f32>>,
    pub materials: Option<Vec<u32>>,
    /// `height_side()`² water heights from sample (−1, −1).
    pub water_heights: Option<Vec<f32>>,
    /// `side()`² values, `Surface.product_data` of the water's shade stage.
    pub water_data: Option<Vec<[f32; 4]>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TileSamplesError {
    HeightCount {
        expected: usize,
        actual: usize,
    },
    /// Water heights other than one per height sample.
    WaterHeightCount {
        expected: usize,
        actual: usize,
    },
    StreamCount {
        expected: usize,
        actual: usize,
    },
    /// A colour or weight outside 0 to 1, or a height that is infinite.
    Value,
}

impl TileSamples {
    pub fn validate(&self, layout: &HeightfieldLayout) -> Result<(), TileSamplesError> {
        let expected = layout.height_side().pow(2);
        if self.heights.len() != expected {
            return Err(TileSamplesError::HeightCount {
                expected,
                actual: self.heights.len(),
            });
        }
        if self.heights.iter().any(|height| height.is_infinite()) {
            return Err(TileSamplesError::Value);
        }
        // Water heights are not scanned: an infinite one is the product's
        // error and draws as such.
        if let Some(actual) = self.water_heights.as_ref().map(Vec::len) {
            if actual != expected {
                return Err(TileSamplesError::WaterHeightCount { expected, actual });
            }
        }
        let expected = layout.side().pow(2);
        let lengths = [
            self.colors.as_ref().map(Vec::len),
            self.water_data.as_ref().map(Vec::len),
            self.layer_weights
                .as_ref()
                .map(|weights| weights.len() / MAX_TERRAIN_LAYERS),
            self.materials.as_ref().map(Vec::len),
        ];
        if let Some(actual) = lengths.into_iter().flatten().find(|len| *len != expected) {
            return Err(TileSamplesError::StreamCount { expected, actual });
        }
        if let Some(weights) = &self.layer_weights {
            if weights.len() % MAX_TERRAIN_LAYERS != 0 {
                return Err(TileSamplesError::StreamCount {
                    expected,
                    actual: weights.len() / MAX_TERRAIN_LAYERS,
                });
            }
        }
        let unit = |value: &f32| (0.0..=1.0).contains(value);
        if self
            .colors
            .iter()
            .flatten()
            .any(|rgba| !rgba.iter().all(unit))
            || self
                .layer_weights
                .iter()
                .flatten()
                .any(|weight| !unit(weight))
        {
            return Err(TileSamplesError::Value);
        }
        Ok(())
    }
}

/// A surface's vertices and triangles.
pub type SurfaceTriangles = (Vec<[f64; 3]>, Vec<[u32; 3]>);

/// The triangles of a tile's surface as its finest ring draws them, unmorphed
/// and without skirts: vertices in its own space and triangles wound upward,
/// each cell split as drawn. `heights` is `(cells + 3)²` from vertex (−1, −1);
/// cells touching NaN are holes. None where it is all holes.
pub fn surface_triangles(
    cells: usize,
    cell_size: f64,
    heights: &[f32],
) -> Option<SurfaceTriangles> {
    let side = cells + 1;
    let heights = Heights {
        cells,
        cell: cell_size,
        values: heights,
    };
    let mut grid = vec![u32::MAX; side * side];
    let mut positions = Vec::new();
    let mut drawn = Vec::new();
    for j in 0..cells {
        for i in 0..cells {
            if heights.corners(i, j).into_iter().any(is_hole) {
                continue;
            }
            let corners = [(i, j), (i + 1, j), (i, j + 1), (i + 1, j + 1)].map(|(x, z)| {
                let index = &mut grid[z * side + x];
                if *index == u32::MAX {
                    *index = positions.len() as u32;
                    positions.push([
                        x as f64 * cell_size,
                        f64::from(heights.height(x, z)),
                        z as f64 * cell_size,
                    ]);
                }
                *index
            });
            drawn.extend(triangles(corners, heights.falling(i, j)));
        }
    }
    (!drawn.is_empty()).then_some((positions, drawn))
}

/// A tile's samples as everything that reads it takes them: the picker, the
/// finer ring's targets, planted vegetation, and the renderer, which shares
/// them. A product's NaN is [`HOLE`] here, and its 32 layer weights are the
/// 16 the tile weighs most.
#[derive(Debug, Clone, PartialEq)]
pub struct TileSurface {
    cells: usize,
    cell_size: f64,
    heights: Arc<Vec<f32>>,
    colors: Option<Arc<Vec<f32>>>,
    layer_weights: Option<Arc<Vec<u8>>>,
    layer_palette: Vec<u8>,
    materials: Option<Arc<Vec<u32>>>,
    /// Each material index a vertex has, ascending; 0 alone without any.
    material_set: Vec<u32>,
    water_heights: Option<Arc<Vec<f32>>>,
    water_data: Option<Arc<Vec<f32>>>,
    /// The lowest and highest sample; none where all are holes.
    range: Option<[f32; 2]>,
    water_range: Option<[f32; 2]>,
    /// Any cell draws ground, or water.
    draws: bool,
    draws_water: bool,
}

/// The lowest and highest of the samples that are no hole, and whether any
/// is one.
fn range(values: &[f32]) -> (Option<[f32; 2]>, bool) {
    let mut low = f32::INFINITY;
    let mut high = HOLE;
    let mut lowest = f32::INFINITY;
    for value in values {
        // A hole is the lowest value there is, so it never raises `high`.
        high = high.max(*value);
        lowest = lowest.min(*value);
        low = low.min(if *value > HOLE { *value } else { f32::INFINITY });
    }
    ((high > HOLE).then_some([low, high]), lowest <= HOLE)
}

impl TileSurface {
    pub fn new(layout: &HeightfieldLayout, ring: usize, samples: TileSamples) -> Self {
        let cells = layout.tile_cells as usize;
        let marked = |mut heights: Vec<f32>| {
            for height in &mut heights {
                *height = if height.is_nan() { HOLE } else { *height };
            }
            heights
        };
        let heights = marked(samples.heights);
        let (ground_range, holed) = range(&heights);
        let water_heights = samples.water_heights.map(marked);
        let (water_range, dry) = water_heights.as_deref().map_or((None, false), range);
        let (layer_weights, layer_palette) = match samples.layer_weights {
            Some(mut weights) => {
                if holed {
                    // Nothing draws a hole's vertex, so its weights choose
                    // no layer.
                    for (index, vertex) in weights
                        .as_chunks_mut::<MAX_TERRAIN_LAYERS>()
                        .0
                        .iter_mut()
                        .enumerate()
                    {
                        let (i, j) = (index % (cells + 1), index / (cells + 1));
                        if is_hole(heights[(j + 1) * (cells + 3) + i + 1]) {
                            vertex.fill(0.0);
                        }
                    }
                }
                let (narrowed, palette) =
                    crate::terrain_layers::narrow_wide(MAX_TERRAIN_LAYERS, &weights);
                (Some(Arc::new(narrowed)), palette)
            }
            None => (None, Vec::new()),
        };
        let mut surface = Self {
            cells,
            cell_size: layout.rings[ring].cell_size,
            heights: Arc::new(heights),
            colors: samples
                .colors
                .map(|colors| Arc::new(colors.into_flattened())),
            layer_weights,
            layer_palette,
            material_set: distinct(samples.materials.as_deref()),
            materials: samples.materials.map(Arc::new),
            water_heights: water_heights.map(Arc::new),
            water_data: samples
                .water_data
                .map(|data| Arc::new(data.into_flattened())),
            range: ground_range,
            water_range,
            draws: ground_range.is_some(),
            draws_water: water_range.is_some() && ground_range.is_some(),
        };
        // A hole leaves its cells undrawn, which may be every one.
        if holed || dry {
            let page = surface.page();
            let any = |drawn: &dyn Fn(usize, usize) -> bool| {
                (0..cells).any(|j| (0..cells).any(|i| drawn(i, j)))
            };
            let draws = any(&|i, j| page.solid(i, j));
            let draws_water = surface.draws_water && any(&|i, j| page.wet(i, j));
            surface.draws = draws;
            surface.draws_water = draws_water;
        }
        surface
    }

    /// Its heights, a hole's [`HOLE`].
    pub fn ground(&self) -> Heights<'_> {
        self.grid(&self.heights)
    }

    /// Its water's levels; a hole is dry.
    pub fn water(&self) -> Option<Heights<'_>> {
        self.water_heights.as_ref().map(|water| self.grid(water))
    }

    fn grid<'a>(&self, values: &'a [f32]) -> Heights<'a> {
        Heights {
            cells: self.cells,
            cell: self.cell_size,
            values,
        }
    }

    /// Each vertex's material index, `(cells + 1)²`; none, all 0.
    pub fn materials(&self) -> Option<&[u32]> {
        self.materials.as_ref().map(|values| values.as_slice())
    }

    /// The samples alone, as a page without a coarser ring.
    fn page(&self) -> Page<'_> {
        Page {
            ground: self.ground(),
            skirt: 0.0,
            colors: self.colors.as_ref().map(|values| values.as_slice()),
            layer_weights: self
                .layer_weights
                .as_ref()
                .map(|weights| (weights.as_slice(), CHUNK_TERRAIN_LAYERS)),
            materials: self.materials(),
            water: self.water(),
            water_data: self.water_data.as_ref().map(|values| values.as_slice()),
            coarser: None,
        }
    }

    fn look(&self) -> Look<'_> {
        Look {
            cells: self.cells,
            colors: self.colors.as_ref().map(|values| values.as_slice()),
            layer_weights: self
                .layer_weights
                .as_ref()
                .map(|weights| (weights.as_slice(), CHUNK_TERRAIN_LAYERS)),
            palette: &self.layer_palette,
            material: match self.material_set.as_slice() {
                [only] => Some(*only),
                _ => None,
            },
        }
    }

    /// The drawn surface's height and (unnormalized) normal at tile-local
    /// (x, z): the triangle of its cell it falls in, weighted as the GPU
    /// interpolates. None in a hole or outside the tile.
    pub fn surface(&self, x: f64, z: f64) -> Option<SurfacePoint> {
        let ground = self.ground();
        ground.surface(&ground, ground.place_at(x, z)?)
    }

    /// The drawn water's height and (unnormalized) normal at tile-local
    /// (x, z), on the ground's triangles. None where its cell draws no water.
    pub fn water_surface(&self, x: f64, z: f64) -> Option<SurfacePoint> {
        let ground = self.ground();
        self.water()?.surface(&ground, ground.place_at(x, z)?)
    }

    /// The samples held, in bytes.
    pub fn bytes(&self) -> usize {
        let floats = |values: &Option<Arc<Vec<f32>>>| values.as_ref().map_or(0, |v| v.len() * 4);
        self.heights.len() * 4
            + floats(&self.colors)
            + floats(&self.water_heights)
            + floats(&self.water_data)
            + self.layer_weights.as_ref().map_or(0, |v| v.len())
            + self.materials.as_ref().map_or(0, |v| v.len() * 4)
    }
}

/// The values a tile's vertices have, ascending.
fn distinct(materials: Option<&[u32]>) -> Vec<u32> {
    let Some(materials) = materials else {
        return vec![0];
    };
    let mut set: Vec<u32> = Vec::new();
    let mut last = None;
    for material in materials {
        // Neighbours mostly agree.
        if last == Some(*material) {
            continue;
        }
        last = Some(*material);
        if let Err(at) = set.binary_search(material) {
            set.insert(at, *material);
        }
    }
    set
}

/// The coarser ring's samples a tile's morph reads
/// ([`svc_heightfield::Coarser`]): a copy, so a page stands alone wherever it
/// goes.
#[derive(Debug, Clone, PartialEq)]
pub struct CoarserWindow {
    pub ratio: u32,
    pub offset: [u32; 2],
    pub cells: u32,
    pub cell_size: f64,
    pub heights: Arc<Vec<f32>>,
    pub water_heights: Option<Arc<Vec<f32>>>,
}

/// One tile as it is drawn and picked: its samples, shared with whoever holds
/// them, and the coarser ring's beneath it. It holds no vertices: the GPU
/// derives the surface from it, and so does a pick, as far as its ray goes.
#[derive(Debug, Clone, PartialEq)]
pub struct TilePage {
    surface: Arc<TileSurface>,
    pub coarser: Option<CoarserWindow>,
    /// The ring's morph range, with a coarser ring.
    pub morph: Option<(f64, f64)>,
    pub skirt: f64,
    /// Bounds of the ground, its skirts, and everywhere it morphs through.
    pub min: [f32; 3],
    pub max: [f32; 3],
    /// Bounds of the water, where any cell draws some.
    pub water: Option<([f32; 3], [f32; 3])>,
    /// The most the coarser surface parts from this one
    /// ([`svc_heightfield::coarse_error`]).
    pub error: f32,
}

impl TilePage {
    pub fn cells(&self) -> u32 {
        self.surface.cells as u32
    }

    pub fn cell_size(&self) -> f64 {
        self.surface.cell_size
    }

    /// The materials its triangles may draw with, ascending.
    pub fn materials(&self) -> &[u32] {
        &self.surface.material_set
    }

    pub fn layer_palette(&self) -> &[u8] {
        &self.surface.layer_palette
    }

    pub fn heights(&self) -> &Arc<Vec<f32>> {
        &self.surface.heights
    }

    pub fn colors(&self) -> Option<&Arc<Vec<f32>>> {
        self.surface.colors.as_ref()
    }

    pub fn layer_weights(&self) -> Option<&Arc<Vec<u8>>> {
        self.surface.layer_weights.as_ref()
    }

    pub fn vertex_materials(&self) -> Option<&Arc<Vec<u32>>> {
        self.surface.materials.as_ref()
    }

    pub fn water_heights(&self) -> Option<&Arc<Vec<f32>>> {
        self.surface.water_heights.as_ref()
    }

    pub fn water_data(&self) -> Option<&Arc<Vec<f32>>> {
        self.surface.water_data.as_ref()
    }

    /// The lowest and highest of its own samples, unmorphed.
    pub fn range(&self) -> [f32; 2] {
        self.surface.range.unwrap_or([0.0; 2])
    }

    /// What the page is, to pick or expand.
    pub fn view(&self) -> Page<'_> {
        Page {
            skirt: self.skirt as f32,
            coarser: self.coarser.as_ref().map(|coarser| {
                let grid = |values| Heights {
                    cells: coarser.cells as usize,
                    cell: coarser.cell_size,
                    values,
                };
                Coarser {
                    ratio: coarser.ratio,
                    offset: coarser.offset,
                    heights: grid(coarser.heights.as_slice()),
                    water: coarser.water_heights.as_ref().map(|water| grid(water)),
                }
            }),
            ..self.surface.page()
        }
    }
}

/// How far a projected edge may move before a coarser surface shows for one:
/// half a pixel of a 1080-line picture 60 degrees high.
pub const COARSE_ANGLE: f64 = 0.0005;

/// How far a coarser surface's normals, and its colours and layers, may part
/// from a tile's before it looks different however far off it is.
const COARSE_NORMAL: f32 = 0.02;
const COARSE_LOOK: f32 = 0.01;

/// `key`'s page from its samples, with its coarser tile's beneath it where it
/// has one. None where the tile draws nothing.
pub fn page_tile(
    layout: &HeightfieldLayout,
    key: TileKey,
    surface: &Arc<TileSurface>,
    parent: Option<&TileSurface>,
) -> Option<TilePage> {
    let range = surface.range.filter(|_| surface.draws)?;
    let ring = &layout.rings[usize::from(key.ring)];
    let cells = layout.tile_cells;
    let ratio = ring.per_parent as u32;
    // Where the tile stands in its coarser one, in its own cells.
    let at = [key.x, key.z].map(|place| place.rem_euclid(ring.per_parent) as u32 * cells);
    let coarser = parent.map(|parent| window(parent, cells, ratio, at, surface.draws_water));
    let ground = |low: f32, high: f32, values: Option<&Arc<Vec<f32>>>| {
        let morphed = values.and_then(|values| self::range(values).0);
        let [low_end, high_end] = morphed.unwrap_or([low, high]);
        [low.min(low_end), high.max(high_end)]
    };
    let extent = (f64::from(cells) * ring.cell_size) as f32;
    let bounds = |[low, high]: [f32; 2]| ([0.0, low, 0.0], [extent, high, extent]);
    let [low, high] = ground(
        range[0],
        range[1],
        coarser.as_ref().map(|coarser| &coarser.heights),
    );
    let (min, max) = bounds([low - ring.skirt as f32, high]);
    let water = surface
        .water_range
        .filter(|_| surface.draws_water)
        .map(|[low, high]| {
            let window = coarser.as_ref().and_then(|c| c.water_heights.as_ref());
            bounds(ground(low, high, window))
        });
    let mut page = TilePage {
        surface: surface.clone(),
        coarser,
        morph: ring.morph.filter(|_| parent.is_some()),
        skirt: ring.skirt,
        min,
        max,
        water,
        error: f32::INFINITY,
    };
    let water = |surface: &TileSurface| surface.water_heights.is_some();
    if let (Some(parent), Some((_, end))) = (
        parent.filter(|parent| !water(parent) && !water(surface)),
        page.morph,
    ) {
        let limits = CoarseLimits {
            height: (end * COARSE_ANGLE) as f32,
            normal: COARSE_NORMAL,
            look: COARSE_LOOK,
        };
        page.error = coarse_error(&page.view(), surface.look(), parent.look(), at, limits);
    }
    Some(page)
}

/// The coarser tile's samples beneath the tile that stands `at` in it, in
/// cells of its own of which `ratio` cross one of the coarser tile's, and the
/// water's where it has `water` itself.
fn window(
    parent: &TileSurface,
    cells: u32,
    ratio: u32,
    at: [u32; 2],
    water: bool,
) -> CoarserWindow {
    let first = at.map(|value| value / ratio);
    let offset = at.map(|value| value % ratio);
    let across = window_cells(cells, ratio, offset);
    let copy = |values: &Vec<f32>| {
        let from = parent.cells + 3;
        let side = across as usize + 3;
        let mut window = vec![HOLE; side * side];
        // Where one axis needs a cell fewer than the other, the last row or
        // column may stand past the coarser tile's samples; nothing reads it.
        let width = side.min(from - first[0] as usize);
        for (row, copied) in window.chunks_exact_mut(side).enumerate() {
            let source = (first[1] as usize + row) * from + first[0] as usize;
            if let Some(values) = values.get(source..source + width) {
                copied[..width].copy_from_slice(values);
            }
        }
        Arc::new(window)
    };
    CoarserWindow {
        ratio,
        offset,
        cells: across,
        cell_size: parent.cell_size,
        heights: copy(&parent.heights),
        water_heights: water
            .then(|| parent.water_heights.as_deref().map(copy))
            .flatten(),
    }
}

#[cfg(test)]
#[path = "heightfield_tests.rs"]
mod tests;
