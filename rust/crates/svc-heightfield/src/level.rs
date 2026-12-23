//! How far a tile has morphed onto its coarser ring, at every place in it.

/// The steps a floor is counted in: the renderer packs two to a word, so
/// everyone rounds to them and picks and draws agree.
pub const FLOOR_STEPS: f32 = 16383.0;

/// `floor` (0 to 1) in [`FLOOR_STEPS`].
pub fn floor_steps(floor: f64) -> u32 {
    (floor.clamp(0.0, 1.0) * f64::from(FLOOR_STEPS)).round() as u32
}

/// A tile's morph: the share of the way to its coarser ring's surface each
/// place has gone. It grows from 0 to 1 over `range` with the larger of the x
/// and z distances from the focus, and is nowhere less than `floors`, spread
/// evenly between the tile's corners: what the ring needs nowhere near (the
/// eye is high above it, or the coarser surface looks the same from there).
///
/// Two tiles that share an edge share its corners' floors, so they agree
/// along it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Level {
    /// Where the morph starts and ends. None: the tile never morphs.
    pub range: Option<(f64, f64)>,
    /// The focus in the tile's own place; none moves nothing by distance.
    pub focus: Option<[f64; 2]>,
    /// At corners (0, 0), (1, 0), (0, 1), (1, 1), in [`FLOOR_STEPS`].
    pub floors: [u32; 4],
    /// The tile's width.
    pub extent: f64,
}

impl Level {
    /// The share at tile-local (x, z).
    pub fn share(&self, x: f64, z: f64) -> f64 {
        let Some((start, end)) = self.range else {
            return 0.0;
        };
        let distant = self.focus.map_or(0.0, |focus| {
            let reach = (x - focus[0]).abs().max((z - focus[1]).abs());
            ((reach - start) / (end - start)).clamp(0.0, 1.0)
        });
        distant.max(self.floor(x, z))
    }

    /// The least share at (x, z), between the corners' floors.
    pub fn floor(&self, x: f64, z: f64) -> f64 {
        if self.floors == [0; 4] {
            return 0.0;
        }
        let (u, v) = (x / self.extent, z / self.extent);
        let [a, b, c, d] = self
            .floors
            .map(|floor| f64::from(floor) / f64::from(FLOOR_STEPS));
        let near = a + (b - a) * u;
        let far = c + (d - c) * u;
        near + (far - near) * v
    }
}

/// The floors at the corners of the tile (`x`, `z`) of `across` × `across`
/// spread between a coarser tile's corner `floors`.
pub fn floors_within(floors: [f64; 4], x: i64, z: i64, across: i64) -> [f64; 4] {
    let [a, b, c, d] = floors;
    [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(i, j)| {
        let u = (x + i) as f64 / across as f64;
        let v = (z + j) as f64 / across as f64;
        let near = a + (b - a) * u;
        let far = c + (d - c) * u;
        near + (far - near) * v
    })
}
