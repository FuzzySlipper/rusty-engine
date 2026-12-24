//! The weather about a place: how the wind presses on what is open to it, and
//! how it goes round what stands in it.
//!
//! The wind is not solved with the rooms' air. It presses on every way from
//! the open into shelter by how that faces, by what is measured on houses,
//! and out of doors it carries the air along in a stream that goes round the
//! walls and loses nothing.

use voxel_pockets::{Node, Opening, Pockets, Sky};

use crate::{
    network::{Index, NONE},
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
    /// None until smoke is out of doors, and after an edit there.
    stream: Option<Stream>,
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
        }
    }

    /// Reads what an edit changed, and says whether any air came to lie out of
    /// doors, or in shelter, that is not of an edited cell.
    pub fn edit(&mut self, was: &Pockets, is: &Pockets, change: &voxel_pockets::Change) -> bool {
        let open = |outdoors: &Self, pockets: &Pockets| {
            (change.cells.iter()).any(|&cell| {
                let nodes = 0..pockets.pockets(cell).len() as u16;
                (nodes.map(|index| Node { cell, index })).any(|node| outdoors.holds(pockets, node))
            })
        };
        let before = open(self, was);
        let moved = self.sky.edit(is, change);
        if moved || before || open(self, is) {
            self.stream = None;
        }
        moved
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
    turned: Vec<[f64; 2]>,
}

/// Where air may go from one body to another out of doors.
struct Way {
    ends: [u32; 2],
    /// Its area over its length.
    gives: f64,
}

impl Stream {
    /// As much comes to each air out of doors as goes from it, and nothing
    /// through walls or into shelter. Past the place's edge anything may.
    fn round(pockets: &Pockets, sky: &Sky) -> Self {
        let mut of = Index::of(pockets.cell_count(), |cell| pockets.pockets(cell).len());
        let mut count = 0;
        for cell in 0..pockets.cell_count() as u32 {
            for index in 0..pockets.pockets(cell).len() as u16 {
                if sky.over(pockets, Node { cell, index }) {
                    of.cell_mut(cell)[usize::from(index)] = count;
                    count += 1;
                }
            }
        }
        let mut ways = Vec::new();
        let mut diagonal = vec![0.0; count as usize];
        let mut wanted = vec![[0.0; 2]; count as usize];
        for opening in pockets.openings() {
            let slots = [opening.low, opening.high].map(|node| match node {
                Some(node) => Some(of.slot(node)? as u32),
                None => Some(NONE),
            });
            let [Some(low), Some(high)] = slots else {
                continue;
            };
            let area = f64::from(opening.area);
            let gives = area / apart(pockets, opening);
            for (end, sign) in [(low, -1.0), (high, 1.0)] {
                if end != NONE {
                    diagonal[end as usize] += gives;
                    match opening.axis {
                        0 => wanted[end as usize][0] += sign * area,
                        2 => wanted[end as usize][1] += sign * area,
                        _ => {}
                    }
                }
            }
            if low != NONE && high != NONE {
                ways.push(Way {
                    ends: [low, high],
                    gives,
                });
            }
        }
        let [x, z] = [0, 1].map(|wind| {
            let wanted = wanted.iter().map(|both| both[wind]).collect();
            solve(&ways, &diagonal, wanted)
        });
        Self {
            of,
            turned: x.into_iter().zip(z).map(|(x, z)| [x, z]).collect(),
        }
    }

    fn at(&self, node: Option<Node>) -> [f64; 2] {
        let slot = node.and_then(|node| self.of.slot(node));
        slot.map_or([0.0; 2], |slot| self.turned[slot])
    }
}

/// Conjugate gradients, to a thousandth of what was wanted.
fn solve(ways: &[Way], diagonal: &[f64], mut residual: Vec<f64>) -> Vec<f64> {
    let mut found = vec![0.0; residual.len()];
    let eased = |residual: &[f64]| -> Vec<f64> {
        (residual.iter().zip(diagonal))
            .map(|(residual, diagonal)| residual / diagonal.max(1e-9))
            .collect()
    };
    let dot = |a: &[f64], b: &[f64]| a.iter().zip(b).map(|(a, b)| a * b).sum::<f64>();
    let mut search = eased(&residual);
    let mut size = dot(&residual, &search);
    let enough = size * 1e-6;
    let mut image = vec![0.0; residual.len()];
    for _ in 0..1000 {
        if size <= enough.max(1e-12) {
            break;
        }
        for ((image, search), diagonal) in image.iter_mut().zip(&search).zip(diagonal) {
            *image = search * diagonal;
        }
        for way in ways {
            let [low, high] = way.ends.map(|end| end as usize);
            image[low] -= way.gives * search[high];
            image[high] -= way.gives * search[low];
        }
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
}
