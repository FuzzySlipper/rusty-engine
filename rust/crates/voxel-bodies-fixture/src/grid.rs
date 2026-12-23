use serde::{Deserialize, Serialize};

/// A dense grid of material bytes, X-fastest, zero for air. Written as runs of
/// `[material, count]`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(into = "Runs", from = "Runs")]
pub struct Grid {
    pub dims: [u32; 3],
    pub cells: Vec<u8>,
}

#[derive(Serialize, Deserialize)]
struct Runs {
    dims: [u32; 3],
    runs: Vec<(u8, u32)>,
}

impl From<Grid> for Runs {
    fn from(grid: Grid) -> Self {
        let runs = grid.cells.chunk_by(|a, b| a == b);
        Self {
            dims: grid.dims,
            runs: runs.map(|run| (run[0], run.len() as u32)).collect(),
        }
    }
}

impl From<Runs> for Grid {
    fn from(Runs { dims, runs }: Runs) -> Self {
        let run = |(material, count)| std::iter::repeat_n(material, count as usize);
        Self {
            dims,
            cells: runs.into_iter().flat_map(run).collect(),
        }
    }
}

/// Cells from `min` up to, not including, `max`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellBox {
    pub min: [u32; 3],
    pub max: [u32; 3],
}

/// A sphere in cell units. It holds every cell whose centre is at most
/// `radius` from `centre`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sphere {
    pub centre: [f64; 3],
    pub radius: f64,
}

/// One six-connected component.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Piece {
    /// Its cells' indices, ascending.
    pub cells: Vec<usize>,
    /// The tight box about them.
    pub bounds: CellBox,
}

impl CellBox {
    pub const fn new(min: [u32; 3], max: [u32; 3]) -> Self {
        Self { min, max }
    }

    pub fn contains(&self, cell: [u32; 3]) -> bool {
        (0..3).all(|axis| (self.min[axis]..self.max[axis]).contains(&cell[axis]))
    }
}

impl Sphere {
    pub const fn new(centre: [f64; 3], radius: f64) -> Self {
        Self { centre, radius }
    }

    /// The cells of a grid of `dims` it may hold.
    pub fn reach(&self, dims: [u32; 3]) -> CellBox {
        let edge = |axis: usize, at: f64| at.clamp(0.0, f64::from(dims[axis])) as u32;
        CellBox {
            min: std::array::from_fn(|axis| edge(axis, (self.centre[axis] - self.radius).floor())),
            max: std::array::from_fn(|axis| edge(axis, (self.centre[axis] + self.radius).ceil())),
        }
    }

    pub fn contains(&self, cell: [u32; 3]) -> bool {
        let squared: f64 = (0..3)
            .map(|axis| (f64::from(cell[axis]) + 0.5 - self.centre[axis]).powi(2))
            .sum();
        squared <= self.radius * self.radius
    }
}

impl Grid {
    pub fn filled(dims: [u32; 3], material: u8) -> Self {
        let count = dims.iter().map(|&edge| edge as usize).product();
        Self {
            dims,
            cells: vec![material; count],
        }
    }

    pub fn index(&self, [x, y, z]: [u32; 3]) -> usize {
        x as usize + self.dims[0] as usize * (y as usize + self.dims[1] as usize * z as usize)
    }

    pub fn cell(&self, index: usize) -> [u32; 3] {
        let (width, height) = (self.dims[0] as usize, self.dims[1] as usize);
        [
            (index % width) as u32,
            (index / width % height) as u32,
            (index / (width * height)) as u32,
        ]
    }

    pub fn get(&self, cell: [u32; 3]) -> u8 {
        self.cells[self.index(cell)]
    }

    pub fn set(&mut self, cell: [u32; 3], material: u8) {
        let index = self.index(cell);
        self.cells[index] = material;
    }

    pub fn fill(&mut self, cells: CellBox, material: u8) {
        for z in cells.min[2]..cells.max[2] {
            for y in cells.min[1]..cells.max[1] {
                for x in cells.min[0]..cells.max[0] {
                    self.set([x, y, z], material);
                }
            }
        }
    }

    pub fn solid_count(&self) -> usize {
        self.cells.iter().filter(|&&material| material != 0).count()
    }

    /// Clears the solid cells `cut` holds and returns their indices,
    /// ascending.
    pub fn remove(&mut self, cut: impl Fn([u32; 3]) -> bool) -> Vec<usize> {
        let removed: Vec<usize> = (0..self.cells.len())
            .filter(|&index| self.cells[index] != 0 && cut(self.cell(index)))
            .collect();
        for &index in &removed {
            self.cells[index] = 0;
        }
        removed
    }

    /// The six-connected components, in the order of their lowest cell.
    pub fn pieces(&self) -> Vec<Piece> {
        let mut seen = vec![false; self.cells.len()];
        let mut pieces = Vec::new();
        for start in 0..self.cells.len() {
            if self.cells[start] == 0 || seen[start] {
                continue;
            }
            seen[start] = true;
            let mut cells = vec![start];
            let mut next = 0;
            let first = self.cell(start);
            let mut bounds = CellBox::new(first, first.map(|edge| edge + 1));
            while next < cells.len() {
                let cell = self.cell(cells[next]);
                next += 1;
                for axis in 0..3 {
                    bounds.min[axis] = bounds.min[axis].min(cell[axis]);
                    bounds.max[axis] = bounds.max[axis].max(cell[axis] + 1);
                    for step in [-1i64, 1] {
                        let along = i64::from(cell[axis]) + step;
                        if !(0..i64::from(self.dims[axis])).contains(&along) {
                            continue;
                        }
                        let mut neighbour = cell;
                        neighbour[axis] = along as u32;
                        let index = self.index(neighbour);
                        if self.cells[index] != 0 && !seen[index] {
                            seen[index] = true;
                            cells.push(index);
                        }
                    }
                }
            }
            cells.sort_unstable();
            pieces.push(Piece { cells, bounds });
        }
        pieces
    }
}
