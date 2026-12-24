//! The weather about a place: how the wind presses on what is open to it, and
//! how it goes round what stands in it.
//!
//! The wind is not solved with the rooms' air. It presses on every way from
//! the open into shelter by how that faces, by what is measured on houses,
//! and out of doors it carries the air along in a stream that goes round the
//! walls and loses nothing.

use std::collections::BTreeMap;

use voxel_pockets::{Change, Node, Opening, Pockets, Sky};

use crate::{
    cells::Cells,
    network::{Idle, Index, Slots, NONE},
    transport::lift,
};

/// The widest gap that is still shelter, in metres: a doorway, a hole in a
/// roof, a passage between two houses.
const GAP: f64 = 2.5;
/// What wind does to a wall it meets head on, as a share of what would stop
/// it.
const HEAD_ON: f64 = 0.6;
/// The same over a hole that faces up, in a roof or at a chimney's top.
const OVER: f64 = -0.6;

/// Steps after an edit out of doors before the wind goes by it, with all the
/// other edits until then.
const LAG: u32 = 5;
/// How far about an edit the wind goes another way, in cells.
const ABOUT: usize = 4;
/// What the stream may lose in a cell of what comes there, over all of them.
const SPILL: f64 = 1e-3;

/// What is outside.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Weather {
    /// Metres a second along x and z.
    pub wind: [f64; 2],
    /// Kelvin the place's air is over the outside while nothing happens in
    /// it, as in a heated house on a cold night. What is warm there is
    /// reckoned from that.
    pub warmth: f64,
}

impl Weather {
    pub(crate) fn speed(&self) -> f64 {
        self.wind[0].hypot(self.wind[1])
    }

    /// What the wind presses with on an opening that faces `out`, as metres
    /// squared per second squared: pressure over the air's density.
    ///
    /// Walls by Swami and Chandra (1987), the mean over a wall of a low house
    /// that is as long as it is wide.
    pub(crate) fn pressure(&self, out: [f64; 3]) -> f64 {
        let speed = self.speed();
        let size = out.iter().map(|along| along * along).sum::<f64>().sqrt();
        if speed == 0.0 || size == 0.0 {
            return 0.0;
        }
        let [x, up, z] = out.map(|along| along / size);
        let level = x.hypot(z);
        let mut share = if up > 0.0 { OVER * up * up } else { 0.0 };
        if level > 0.0 {
            let against = -(x * self.wind[0] + z * self.wind[1]) / (level * speed);
            let half = [1.0 + against, 1.0 - against].map(|twice| (twice * 0.5).max(0.0));
            let across = 1.0 - against * against;
            let fit = 1.248 - 0.703 * half[1].sqrt() - 1.175 * across
                + 0.769 * half[0].sqrt()
                + 0.717 * half[0];
            share += HEAD_ON * fit.ln() * level * level;
        }
        0.5 * speed * speed * share
    }
}

/// Which air of a place is out of doors, and how the wind goes there.
#[derive(Debug, Clone)]
pub(crate) struct Outdoors {
    pub weather: Weather,
    /// The height that a warm place presses neither in nor out at while it is
    /// shut, in metres.
    level: f64,
    sky: Sky,
    /// None until smoke is out of doors.
    stream: Option<Stream>,
    /// The weather or the stream are not what the links go by.
    anew: bool,
}

impl Outdoors {
    /// `edge` is a voxel's, in metres.
    pub fn read(pockets: &Pockets, edge: f64, weather: Weather) -> Self {
        let gap = (GAP / edge).ceil() as usize;
        Self {
            weather,
            level: (pockets.dims()[1] * pockets.side()) as f64 * edge * 0.5,
            sky: Sky::read(pockets, gap),
            stream: None,
            anew: false,
        }
    }

    pub fn set(&mut self, weather: Weather) {
        self.weather = weather;
        self.anew = true;
    }

    /// Reads what an edit changed, and gives the cells beside those edited
    /// that have air which came to lie out of doors by it, or in shelter.
    pub fn edit(&mut self, was: &Pockets, is: &Pockets, change: &Change) -> Vec<u32> {
        let moved = self.sky.edit(is, change);
        if let Some(stream) = &mut self.stream {
            stream.edit(was, is, &self.sky, change, &moved);
        }
        moved
    }

    /// Counts a step, and says whether the stream is to be [`Self::settled`]
    /// now.
    pub fn tick(&mut self) -> bool {
        self.stream.as_mut().is_some_and(Stream::tick)
    }

    /// Has the stream go by the edits there were, once it is time, and says
    /// whether the wind does anything else to the links since the last time.
    pub fn settle(&mut self, pockets: &Pockets) -> bool {
        if let Some(stream) = self.stream.as_mut().filter(|stream| stream.is_due()) {
            stream.settle(pockets);
            self.anew = true;
        }
        std::mem::take(&mut self.anew)
    }

    pub fn holds(&self, pockets: &Pockets, node: Node) -> bool {
        self.sky.over(pockets, node)
    }

    /// Which sides of an opening are out of doors. Past the place's edge is.
    pub fn sides(&self, pockets: &Pockets, nodes: [Option<Node>; 2]) -> [bool; 2] {
        nodes.map(|node| node.is_none_or(|node| self.holds(pockets, node)))
    }

    /// What the outside presses with from the first end of a way to its
    /// second, as metres squared per second squared: the wind, and the weight
    /// of air colder than the place's. Nothing where not just one end is
    /// `out`.
    pub fn press(&self, out: [bool; 2], way: [f64; 3], heights: [f64; 2]) -> f64 {
        let (at, sign) = match out {
            [true, false] => (heights[0], 1.0),
            [false, true] => (heights[1], -1.0),
            _ => return 0.0,
        };
        let wind = self.weather.pressure(way.map(|along| -sign * along));
        sign * (wind - lift(self.weather.warmth) * (at - self.level))
    }

    /// Makes the stream if there is none.
    pub fn flow(&mut self, pockets: &Pockets) {
        if self.stream.is_none() {
            self.stream = Some(Stream::round(pockets, &self.sky));
        }
    }

    /// Metres a second the wind goes at from one air to another out of doors,
    /// their middles `apart` voxels along `axis`.
    pub fn drift(&self, nodes: [Option<Node>; 2], axis: usize, apart: f64) -> f64 {
        let Some(stream) = &self.stream else {
            return 0.0;
        };
        let [low, high] = nodes.map(|node| stream.at(node));
        let [x, z] = self.weather.wind;
        let along = [x, 0.0, z][axis];
        along - ((high[0] - low[0]) * x + (high[1] - low[1]) * z) / apart
    }
}

/// Voxels along an opening's axis between the middles of what it joins, or
/// half a cell on where nothing is known.
pub(crate) fn apart(pockets: &Pockets, opening: &Opening) -> f64 {
    let axis = usize::from(opening.axis);
    [opening.low, opening.high]
        .map(|node| match node {
            Some(node) => {
                let middle = pockets.pockets(node.cell)[usize::from(node.index)].middle[axis];
                f64::from(middle - opening.plane).abs().max(0.5)
            }
            None => pockets.side() as f64 * 0.5,
        })
        .iter()
        .sum()
}

/// The way a wind of a metre a second goes round what stands in the place:
/// what is taken from it is the slope of these, one for wind along x and one
/// for z.
#[derive(Debug, Clone)]
struct Stream {
    of: Index,
    turned: Slots<[f64; 2]>,
    /// Cells with air out of doors that was edited since it was settled, and
    /// the steps since the first of them was.
    stale: Cells,
    age: u32,
}

impl Idle for [f64; 2] {
    const IDLE: Self = [0.0; 2];
}

/// Where air may go from one body to another out of doors.
struct Way {
    ends: [u32; 2],
    /// Its area over its length.
    gives: f64,
}

fn nodes(pockets: &Pockets, cell: u32) -> impl Iterator<Item = Node> {
    (0..pockets.pockets(cell).len() as u16).map(move |index| Node { cell, index })
}

impl Stream {
    fn round(pockets: &Pockets, sky: &Sky) -> Self {
        let cells = 0..pockets.cell_count() as u32;
        let mut stream = Self {
            of: Index::of(pockets.cell_count(), |cell| pockets.pockets(cell).len()),
            turned: Slots::default(),
            stale: Cells::none(pockets),
            age: 0,
        };
        for node in cells.clone().flat_map(|cell| nodes(pockets, cell)) {
            if sky.over(pockets, node) {
                stream.put(node, [0.0; 2]);
            }
        }
        stream.stale.extend(cells);
        stream.settle(pockets);
        stream
    }

    fn put(&mut self, node: Node, turned: [f64; 2]) {
        let slot = self.turned.put(turned);
        self.of.cell_mut(node.cell)[usize::from(node.index)] = slot;
    }

    /// Carries it over an edit: air in a cell that had some out of doors goes
    /// as that did until it is settled, and other air as what it opens on.
    fn edit(&mut self, was: &Pockets, is: &Pockets, sky: &Sky, change: &Change, moved: &[u32]) {
        let mut had: BTreeMap<u32, Option<[f64; 2]>> = BTreeMap::new();
        for &cell in change.cells.iter().chain(moved) {
            let (mut sum, mut voxels) = ([0.0; 2], 0.0);
            for (pocket, slot) in was.pockets(cell).iter().zip(self.of.cell(cell)) {
                if *slot != NONE {
                    let turned = self.turned.take(*slot);
                    let weight = f64::from(pocket.voxels);
                    sum = [0, 1].map(|wind| sum[wind] + turned[wind] * weight);
                    voxels += weight;
                }
            }
            had.insert(cell, (voxels > 0.0).then(|| sum.map(|sum| sum / voxels)));
        }
        self.of = (self.of).edited(&change.cells, |cell| is.pockets(cell).len());
        for cell in moved {
            self.of.cell_mut(*cell).fill(NONE);
        }
        for (cell, had) in had {
            let mut stale = had.is_some();
            for node in nodes(is, cell).filter(|node| sky.over(is, *node)) {
                let turned = had.unwrap_or_else(|| self.beside(is, node));
                self.put(node, turned);
                stale = true;
            }
            if stale {
                self.stale.add(cell);
            }
        }
    }

    /// The mean of what a pocket opens on.
    fn beside(&self, pockets: &Pockets, node: Node) -> [f64; 2] {
        let (mut sum, mut area) = ([0.0; 2], 0.0);
        for opening in pockets.openings_of(node.cell) {
            let beyond = match (opening.low, opening.high) {
                (Some(low), Some(high)) if low == node => high,
                (Some(low), Some(high)) if high == node => low,
                _ => continue,
            };
            if let Some(slot) = self.of.slot(beyond) {
                let weight = f64::from(opening.area);
                sum = [0, 1].map(|wind| sum[wind] + self.turned[slot][wind] * weight);
                area += weight;
            }
        }
        sum.map(|sum| if area > 0.0 { sum / area } else { 0.0 })
    }

    fn tick(&mut self) -> bool {
        if !self.stale.is_empty() {
            self.age += 1;
        }
        self.is_due()
    }

    fn is_due(&self) -> bool {
        self.age >= LAG
    }

    /// Has as much come to each air about what is stale as goes from it, and
    /// nothing through walls or into shelter. Past the place's edge anything
    /// may, and farther off the wind goes as it did.
    fn settle(&mut self, pockets: &Pockets) {
        self.age = 0;
        let mut cells = std::mem::replace(&mut self.stale, Cells::none(pockets));
        for _ in 0..ABOUT {
            cells.spread(pockets);
        }
        // The air that is settled, by its slots and by its number among those.
        let mut slots: Vec<usize> = Vec::new();
        let mut among = vec![NONE; self.turned.len()];
        for cell in cells.iter() {
            for slot in self.of.cell(cell).iter().filter(|slot| **slot != NONE) {
                among[*slot as usize] = slots.len() as u32;
                slots.push(*slot as usize);
            }
        }
        let mut seams: Vec<u32> = (cells.iter())
            .flat_map(|cell| pockets.seams_of(cell))
            .collect();
        seams.sort_unstable();
        seams.dedup();
        let mut ways = Vec::new();
        let mut diagonal = vec![0.0; slots.len()];
        let mut wanted = vec![[0.0; 2]; slots.len()];
        for opening in seams.iter().flat_map(|seam| pockets.openings_in(*seam)) {
            let ends = [opening.low, opening.high];
            let known = ends.map(|node| node.and_then(|node| self.of.slot(node)));
            // One end is in shelter.
            if (0..2).any(|end| ends[end].is_some() && known[end].is_none()) {
                continue;
            }
            let area = f64::from(opening.area);
            let gives = area / apart(pockets, opening);
            let numbers = known.map(|slot| slot.map_or(NONE, |slot| among[slot]));
            for (end, sign) in [(0, -1.0), (1, 1.0)] {
                if numbers[end] == NONE {
                    continue;
                }
                let at = numbers[end] as usize;
                diagonal[at] += gives;
                match opening.axis {
                    0 => wanted[at][0] += sign * area,
                    2 => wanted[at][1] += sign * area,
                    _ => {}
                }
                if let (NONE, Some(beyond)) = (numbers[1 - end], known[1 - end]) {
                    let held = self.turned[beyond];
                    wanted[at] = [0, 1].map(|wind| wanted[at][wind] + gives * held[wind]);
                }
            }
            if numbers.iter().all(|number| *number != NONE) {
                ways.push(Way {
                    ends: numbers,
                    gives,
                });
            }
        }
        let spill = SPILL * pockets.side().pow(2) as f64;
        for wind in 0..2 {
            let found = solve(
                &ways,
                &diagonal,
                &wanted.iter().map(|both| both[wind]).collect::<Vec<_>>(),
                slots.iter().map(|slot| self.turned[*slot][wind]).collect(),
                spill,
            );
            for (slot, found) in slots.iter().zip(found) {
                self.turned[*slot][wind] = found;
            }
        }
    }

    fn at(&self, node: Option<Node>) -> [f64; 2] {
        let slot = node.and_then(|node| self.of.slot(node));
        slot.map_or([0.0; 2], |slot| self.turned[slot])
    }
}

/// Conjugate gradients from what was `found` before, until no more than
/// `spill` is left of what is wanted, over all.
fn solve(
    ways: &[Way],
    diagonal: &[f64],
    wanted: &[f64],
    mut found: Vec<f64>,
    spill: f64,
) -> Vec<f64> {
    let apply = |of: &[f64], image: &mut Vec<f64>| {
        image.clear();
        image.extend(of.iter().zip(diagonal).map(|(of, diagonal)| of * diagonal));
        for way in ways {
            let [low, high] = way.ends.map(|end| end as usize);
            image[low] -= way.gives * of[high];
            image[high] -= way.gives * of[low];
        }
    };
    let eased = |residual: &[f64]| -> Vec<f64> {
        (residual.iter().zip(diagonal))
            .map(|(residual, diagonal)| residual / diagonal.max(1e-9))
            .collect()
    };
    let dot = |a: &[f64], b: &[f64]| a.iter().zip(b).map(|(a, b)| a * b).sum::<f64>();
    let mut image = Vec::with_capacity(found.len());
    apply(&found, &mut image);
    let mut residual: Vec<f64> = (wanted.iter().zip(&image))
        .map(|(wanted, image)| wanted - image)
        .collect();
    let mut search = eased(&residual);
    let mut size = dot(&residual, &search);
    let spilt = vec![spill; found.len()];
    let enough = dot(&spilt, &eased(&spilt));
    for _ in 0..1000 {
        if size <= enough {
            break;
        }
        apply(&search, &mut image);
        let along = size / dot(&search, &image);
        for (index, found) in found.iter_mut().enumerate() {
            *found += along * search[index];
            residual[index] -= along * image[index];
        }
        let eased = eased(&residual);
        let next = dot(&residual, &eased);
        for (search, eased) in search.iter_mut().zip(eased) {
            *search = eased + next / size * *search;
        }
        size = next;
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use voxel_pockets::{Voxels, AIR};

    /// What the fit gives in the paper's figure and in the handbooks: near
    /// 0.6 head on, below nothing past the corner, about a third behind.
    #[test]
    fn a_wall_is_pressed_by_the_way_it_faces() {
        let weather = Weather {
            wind: [5.0, 0.0],
            ..Weather::default()
        };
        let share = |out: [f64; 3]| weather.pressure(out) / 12.5;
        for (out, expected) in [
            ([-1.0, 0.0, 0.0], 0.60),
            ([0.0, 0.0, 1.0], -0.44),
            ([1.0, 0.0, 0.0], -0.36),
            ([0.0, 1.0, 0.0], -0.60),
            ([0.0, -1.0, 0.0], 0.0),
        ] {
            assert!(
                (share(out) - expected).abs() < 0.01,
                "{out:?} {}",
                share(out)
            );
        }
        // Nothing jumps as it turns.
        let turned = |degrees: usize| {
            let turn = (degrees as f64).to_radians();
            share([-turn.cos(), 0.0, turn.sin()])
        };
        assert!((0..360).all(|at| (turned(at) - turned(at + 1)).abs() < 0.03));
        assert_eq!(Weather::default().pressure([1.0, 0.0, 0.0]), 0.0);
    }

    /// Round a block nothing is lost, it goes faster past the corners, and far
    /// off it is the wind that was given.
    #[test]
    fn the_wind_goes_round_a_house_and_loses_nothing() {
        let mut voxels = Voxels::filled([160, 80, 128], AIR);
        voxels.fill([0, 0, 0], [160, 3, 128], 1);
        voxels.fill([61, 3, 45], [99, 30, 83], 1);
        let pockets = Pockets::read(&voxels, 8);
        let mut outdoors = Outdoors::read(
            &pockets,
            0.125,
            Weather {
                wind: [4.0, 1.0],
                ..Weather::default()
            },
        );
        outdoors.flow(&pockets);
        let mut nets = std::collections::HashMap::new();
        let (mut fastest, mut most) = (0.0_f64, 0.0_f64);
        for opening in pockets.openings() {
            let nodes = [opening.low, opening.high];
            let axis = usize::from(opening.axis);
            let drift = outdoors.drift(nodes, axis, apart(&pockets, opening));
            fastest = fastest.max(drift.abs());
            for (node, sign) in nodes.into_iter().zip([-1.0, 1.0]) {
                if let Some(node) = node {
                    *nets.entry(node).or_insert(0.0) += sign * drift * f64::from(opening.area);
                }
            }
        }
        for net in nets.values() {
            most = most.max(net.abs() / 64.0);
        }
        println!("fastest {fastest:.2} m/s, lost {most:.4} m/s");
        assert!(most < 0.02);
        assert!((4.4..8.0).contains(&fastest));
    }

    /// A house that comes down bit by bit, the wind settled only about each
    /// bit, against the wind round what is left found anew.
    #[test]
    fn the_wind_about_an_edit_is_the_wind_there() {
        let mut voxels = Voxels::filled([160, 80, 128], AIR);
        voxels.fill([0, 0, 0], [160, 3, 128], 1);
        voxels.fill([61, 3, 45], [99, 30, 83], 1);
        let mut pockets = Pockets::read(&voxels, 8);
        let weather = Weather {
            wind: [4.0, 1.0],
            ..Weather::default()
        };
        let mut outdoors = Outdoors::read(&pockets, 0.125, weather);
        outdoors.flow(&pockets);
        let mut worst = 0.0_f64;
        for turn in 0..60_usize {
            let min = [61 + turn * 7 % 32, 24 - turn * 24 / 60, 45 + turn * 13 % 32];
            let max = [min[0] + 8, 30, min[2] + 8];
            voxels.fill(min, max, AIR);
            let was = pockets.clone();
            let change = pockets.edit(&voxels, was.cells_of(min, max));
            outdoors.edit(&was, &pockets, &change);
            for _ in 0..LAG {
                outdoors.tick();
            }
            outdoors.settle(&pockets);
            if turn % 6 == 5 {
                let mut anew = Outdoors::read(&pockets, 0.125, weather);
                anew.flow(&pockets);
                let (mut sum, mut all, mut most) = (0.0, 0.0, 0.0_f64);
                for opening in pockets.openings() {
                    let nodes = [opening.low, opening.high];
                    let axis = usize::from(opening.axis);
                    let apart = apart(&pockets, opening);
                    let off = outdoors.drift(nodes, axis, apart) - anew.drift(nodes, axis, apart);
                    let area = f64::from(opening.area);
                    (sum, all) = (sum + off * off * area, all + area);
                    most = most.max(off.abs());
                }
                let off = (sum / all).sqrt();
                println!("{turn}: off by {off:.3} m/s, at most {most:.3}");
                worst = worst.max(off);
            }
        }
        assert!(worst < 0.1);
    }
}
