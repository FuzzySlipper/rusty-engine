//! The weather at every cell of a window, for what draws it.

use crate::{
    air::{Cuts, Weather},
    Air,
};

/// A square of cells on a lattice fixed in the world, so that a window which
/// moved has the same cells where it still lies.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Window {
    /// The first cell, counted from the world's zero.
    pub corner: [i64; 2],
    pub side: usize,
    pub cell: f64,
}

impl Window {
    /// The window about a place, whose corner is on every `step`th cell.
    pub fn about(at: [f64; 2], side: usize, cell: f64, step: i64) -> Self {
        let corner = at.map(|along| {
            let wide = cell * step as f64;
            (along / wide).round() as i64 * step - side as i64 / 2
        });
        Self { corner, side, cell }
    }

    /// The low corner of the first cell.
    pub fn from(&self) -> [f64; 2] {
        self.corner.map(|corner| corner as f64 * self.cell)
    }

    /// The middle of a cell.
    pub fn centre(&self, [x, z]: [usize; 2]) -> [f64; 2] {
        let own = [x, z];
        [0, 1].map(|axis| (self.corner[axis] as f64 + own[axis] as f64 + 0.5) * self.cell)
    }

    /// Where one of its cells lies in another window of the same lattice.
    fn within(&self, own: [usize; 2], other: &Self) -> Option<usize> {
        let there = [0, 1].map(|axis| self.corner[axis] + own[axis] as i64 - other.corner[axis]);
        let side = other.side as i64;
        (self.cell == other.cell && there.iter().all(|along| (0..side).contains(along)))
            .then(|| (there[0] + there[1] * side) as usize)
    }
}

/// What is drawn of the air over a cell.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Cell {
    pub cover: f32,
    pub kind: f32,
    pub base: f32,
    pub top: f32,
    pub darkness: f32,
    pub high: f32,
    pub rain: f32,
    pub wet: f32,
    pub fog: f32,
    pub fog_top: f32,
}

impl From<Air> for Cell {
    fn from(air: Air) -> Self {
        Self {
            cover: air.cover as f32,
            kind: air.kind as f32,
            base: air.base as f32,
            top: air.top as f32,
            darkness: air.darkness as f32,
            high: air.high as f32,
            rain: air.rain as f32,
            wet: air.wet as f32,
            fog: air.fog as f32,
            fog_top: air.fog_top as f32,
        }
    }
}

/// The weather over a window at an hour, a row along x after another.
#[derive(Clone, Debug, PartialEq)]
pub struct Map {
    pub window: Window,
    pub hours: f64,
    pub cells: Vec<Cell>,
}

/// Cells a side of the squares whose fronts are sought out together.
const BLOCK: usize = 16;

impl Map {
    /// Where `before` has a cell already it is taken from there: a map of the
    /// same hour over a window that has moved on.
    pub fn new(weather: &Weather<'_>, window: Window, hours: f64, before: Option<&Self>) -> Self {
        let mut map = Self::begin(window, hours);
        while !map.is_whole() {
            map.go_on(weather, before);
        }
        map
    }

    /// A map that has no cells yet.
    pub fn begin(window: Window, hours: f64) -> Self {
        Self {
            window,
            hours,
            cells: Vec::with_capacity(window.side * window.side),
        }
    }

    pub fn is_whole(&self) -> bool {
        self.cells.len() == self.window.side * self.window.side
    }

    /// Makes its next `BLOCK` rows, of the same weather and with the same
    /// `before` each time.
    pub fn go_on(&mut self, weather: &Weather<'_>, before: Option<&Self>) {
        let window = self.window;
        let past = weather.past(self.hours);
        let mut cuts = Cuts::default();
        let ends = |from: usize| from..(from + BLOCK).min(window.side);
        let rows = ends(self.cells.len() / window.side);
        let first_row = rows.start;
        self.cells.resize(rows.end * window.side, Cell::default());
        for x in (0..window.side).step_by(BLOCK) {
            let half = BLOCK as f64 / 2.0 * window.cell;
            let first = window.centre([x, first_row]);
            let middle = first.map(|along| along - window.cell / 2.0 + half);
            let mut near = None;
            for z in rows.clone() {
                for x in ends(x) {
                    let known = before.and_then(|before| {
                        let at = window.within([x, z], &before.window)?;
                        Some(before.cells[at])
                    });
                    self.cells[x + z * window.side] = known.unwrap_or_else(|| {
                        let near = near.get_or_insert_with(|| past.near(middle, half * 1.42));
                        (weather.within(near, window.centre([x, z]), &mut cuts)).into()
                    });
                }
            }
        }
    }
}
