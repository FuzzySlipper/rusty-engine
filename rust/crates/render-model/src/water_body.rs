//! Water as what looks out from inside it needs it: where it stands, and how
//! high its surface is drawn. An eye in it sees everything through it
//! (`render-wgpu`'s `eye_water.rs`). The surface itself is a mesh of its own
//! (`render-projection`'s `WaterSurfaceProjector`).

use std::sync::Arc;

use serde::{Deserialize, Serialize};

/// Whose water it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WaterBodyId {
    /// A voxel place's, by the place.
    Place(u64),
    /// A water field's, by the field.
    Field(u64),
}

/// Water that stands somewhere in the world.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WaterBodyDescriptor {
    /// Where the lowest corner of its place or its field is in the world,
    /// metres.
    pub origin: [f32; 3],
    /// What its surface is drawn with: a water material, whose colours and
    /// depths are the water's from inside too.
    pub material: String,
    pub water: StandingWater,
}

/// Where it stands: lengths are metres from the corner at
/// [`WaterBodyDescriptor::origin`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StandingWater {
    Place(Arc<flow_water::Body>),
    Field(WaterFieldBody),
}

impl StandingWater {
    /// How far apart its surface has corners, at the closest.
    pub fn edge(&self) -> f32 {
        match self {
            Self::Place(water) => water.edge(),
            Self::Field(water) => water.cell_size,
        }
    }

    /// A box round all of it.
    pub fn bounds(&self) -> ([f32; 3], [f32; 3]) {
        match self {
            Self::Place(water) => water.bounds(),
            Self::Field(water) => water.bounds(),
        }
    }

    /// How high the water stands that a point is in or just over; none where
    /// no water stands and in the ground.
    pub fn surface(&self, point: [f32; 3]) -> Option<f32> {
        match self {
            Self::Place(water) => water.surface(point),
            Self::Field(water) => water.surface(point),
        }
    }

    /// Whether a point is in the water.
    pub fn holds(&self, point: [f32; 3]) -> bool {
        self.surface(point).is_some_and(|height| height > point[1])
    }

    /// How high the surface is drawn at `x` and `z`, where it is nearest to
    /// the height `near`.
    pub fn drawn(&self, x: f32, near: f32, z: f32) -> Option<f32> {
        match self {
            Self::Place(water) => water.drawn(x, near, z),
            Self::Field(water) => water.drawn(x, z),
        }
    }
}

/// The water of a field: square cells with one bed and one depth each.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WaterFieldBody {
    pub width: u32,
    pub length: u32,
    pub cell_size: f32,
    /// Cells shallower than this are not drawn.
    pub drawn_depth: f32,
    /// The lowest bed under its water, and its highest surface.
    pub heights: [f32; 2],
    /// By cell, x fastest, as is `bed`.
    pub depth: Arc<[f32]>,
    pub bed: Arc<[f32]>,
}

impl WaterFieldBody {
    pub fn cells(&self) -> WaterSurfaceCells<'_> {
        WaterSurfaceCells {
            width: self.width as usize,
            length: self.length as usize,
            cell_size: self.cell_size,
            bed: &self.bed,
            depth: &self.depth,
            drawn_depth: self.drawn_depth,
        }
    }

    fn bounds(&self) -> ([f32; 3], [f32; 3]) {
        let [low, high] = self.heights;
        let [x, z] = [self.width, self.length].map(|cells| cells as f32 * self.cell_size);
        ([0.0, low, 0.0], [x, high, z])
    }

    fn surface(&self, [x, y, z]: [f32; 3]) -> Option<f32> {
        let cells = self.cells();
        let (cell, at) = self.wet_cell(x, z)?;
        // Ground drawn between the cells' middles is nowhere lower than this.
        let own = cells.bed[cell[1] * cells.width + cell[0]];
        let beds = corners_of(cell).map(|[x, z]| cells.corner(x, z).bed);
        let ground = beds.into_iter().fold(own, f32::min);
        (y >= ground).then(|| self.height(cell, at))
    }

    fn drawn(&self, x: f32, z: f32) -> Option<f32> {
        // At a side of its cell it is either neighbour's.
        let aside = 1.0e-3 * self.cell_size;
        [[1.0, 1.0], [-1.0, 1.0], [1.0, -1.0], [-1.0, -1.0]]
            .into_iter()
            .find_map(|[right, back]| {
                let (cell, at) = self.wet_cell(x + right * aside, z + back * aside)?;
                Some(self.height(cell, at))
            })
    }

    /// The cell with water that a place is in, and where in it, 0 to 1.
    fn wet_cell(&self, x: f32, z: f32) -> Option<([usize; 2], [f32; 2])> {
        let cells = self.cells();
        let along = [x, z].map(|along| along / self.cell_size);
        let last = [cells.width as f32, cells.length as f32];
        if !(0..2).all(|k| along[k] >= 0.0 && along[k] < last[k]) {
            return None;
        }
        let cell = along.map(|along| along as usize);
        let at = [0, 1].map(|k| along[k] - cell[k] as f32);
        cells.wet(cell[0], cell[1]).then_some((cell, at))
    }

    fn height(&self, cell: [usize; 2], at: [f32; 2]) -> f32 {
        let corners = corners_of(cell).map(|[x, z]| self.cells().corner(x, z).surface);
        flow_water::on_triangles(corners, at)
    }
}

/// The corners of a cell, `x + 2 * z`.
fn corners_of([x, z]: [usize; 2]) -> [[usize; 2]; 4] {
    [[x, z], [x + 1, z], [x, z + 1], [x + 1, z + 1]]
}

/// The cells of a water field that its surface is drawn from.
#[derive(Debug, Clone, Copy)]
pub struct WaterSurfaceCells<'a> {
    pub width: usize,
    pub length: usize,
    pub cell_size: f32,
    pub bed: &'a [f32],
    pub depth: &'a [f32],
    /// Cells shallower than this are not drawn.
    pub drawn_depth: f32,
}

/// The heights at a corner between cells.
#[derive(Debug, Clone, Copy)]
pub struct WaterSurfaceCorner {
    /// The mean of the cells around it.
    pub bed: f32,
    /// The mean surface of the wet cells around it: NaN with none, and every
    /// corner of a wet cell has one.
    pub surface: f32,
}

impl WaterSurfaceCells<'_> {
    pub fn wet(&self, x: usize, z: usize) -> bool {
        self.depth[z * self.width + x] > self.drawn_depth
    }

    /// The corner at the lowest `x` and `z` of that cell, up to one past the
    /// last.
    pub fn corner(&self, x: usize, z: usize) -> WaterSurfaceCorner {
        let (mut bed, mut beds, mut surface, mut wets) = (0.0, 0.0, 0.0, 0.0);
        for (x, z) in [(x, z), (x + 1, z), (x, z + 1), (x + 1, z + 1)] {
            // Of the cells before the corner and after it.
            if x == 0 || z == 0 || x > self.width || z > self.length {
                continue;
            }
            let cell = (z - 1) * self.width + x - 1;
            bed += self.bed[cell];
            beds += 1.0;
            if self.wet(x - 1, z - 1) {
                surface += self.bed[cell] + self.depth[cell];
                wets += 1.0;
            }
        }
        WaterSurfaceCorner {
            bed: bed / beds,
            surface: if wets > 0.0 { surface / wets } else { f32::NAN },
        }
    }
}
