use super::{rooms::rooms, Mask, CELL_VOXELS};
use voxel_pockets::{Parting, Pockets, Voxels, AIR};

const N: usize = CELL_VOXELS;
/// The voxels of a layer at x = 0, and those at z = 0.
pub(crate) const COLUMN: u64 = 0x0101_0101_0101_0101;
pub(crate) const ROW: u64 = 0xff;
const LAST_COLUMN: u64 = COLUMN << (N - 1);
/// A stack of this many voxels or fewer joins what it touches most, so that
/// a hole through a floor is a link and not a node of its own.
const CRUMB: u32 = 8;

/// How a cell becomes nodes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Split {
    /// One node that knows only which share of the cell is open. Its links
    /// are as open as the fuller of the two cells, at every height.
    Fraction,
    /// The cell cut into blocks of so many voxels a side (1, 2, 4 or 8), a
    /// node each, with the real openings between them.
    Blocks(u8),
    /// A node for each set of voxels the cell itself joins by their faces.
    Pockets,
    /// The pockets of `voxel_pockets` parted by planes alone: cut again by a
    /// plane where a quarter or more of the way through a cell is closed.
    Parted,
    /// Rooms, told apart by how wide it is around each voxel and wherever the
    /// wall between them runs, and cut again where they stand on several legs.
    Rooms,
}

impl Split {
    /// The nodes of the cell in the middle of its 27.
    pub(crate) fn nodes(self, near: impl Fn(usize, usize, usize) -> Mask) -> Vec<Mask> {
        let open = &near(1, 1, 1);
        if *open == [0; N] {
            return Vec::new();
        }
        match self {
            Self::Fraction => vec![*open],
            Self::Blocks(edge) => blocks(open, usize::from(edge)),
            Self::Pockets => pockets(open),
            Self::Parted => parted(open),
            Self::Rooms if *open == [u64::MAX; N] => vec![*open],
            Self::Rooms => {
                // An opening too wide to be a throat may still close most of
                // the way where it lies across cells.
                let parts: Vec<_> = rooms(near).iter().flat_map(cut).collect();
                stacks(&parts)
            }
        }
    }
}

/// A layer's voxels and those beside them.
fn grow(voxels: u64) -> u64 {
    voxels | (voxels & !LAST_COLUMN) << 1 | (voxels & !COLUMN) >> 1 | voxels << N | voxels >> N
}

fn flood(mut voxels: u64, within: u64) -> u64 {
    loop {
        let grown = grow(voxels) & within;
        if grown == voxels {
            return voxels;
        }
        voxels = grown;
    }
}

fn pieces(mut voxels: u64) -> impl Iterator<Item = u64> {
    std::iter::from_fn(move || {
        let first = voxels.isolate_lowest_one();
        let piece = (first != 0).then(|| flood(first, voxels))?;
        voxels &= !piece;
        Some(piece)
    })
}

fn blocks(open: &Mask, edge: usize) -> Vec<Mask> {
    let mut nodes = Vec::new();
    let across = N / edge;
    for y in 0..across {
        for z in 0..across {
            for x in 0..across {
                let row = ((1_u64 << edge) - 1) << (x * edge);
                let layer = (0..edge).fold(0, |all, k| all | row << (N * (z * edge + k)));
                let mut node = [0; N];
                for k in y * edge..(y + 1) * edge {
                    node[k] = open[k] & layer;
                }
                if node != [0; N] {
                    nodes.push(node);
                }
            }
        }
    }
    nodes
}

fn parted(open: &Mask) -> Vec<Mask> {
    let mut voxels = Voxels::filled([N; 3], AIR + 1);
    let places = |y: usize, voxels: u64| {
        let bits = (0..N * N).filter(move |bit| voxels >> bit & 1 == 1);
        bits.map(move |bit| (bit, [bit % N, y, bit / N]))
    };
    for (y, &word) in open.iter().enumerate() {
        for (_, at) in places(y, word) {
            voxels.set(at, AIR);
        }
    }
    let read = Pockets::read_by(&voxels, N, Parting::Planes);
    let mut nodes = vec![[0; N]; read.pockets(0).len()];
    for (y, &word) in open.iter().enumerate() {
        for (bit, at) in places(y, word) {
            let pocket = read.pocket_at(at).expect("an open voxel");
            nodes[usize::from(pocket.index)][y] |= 1 << bit;
        }
    }
    nodes
}

/// `parted`, by counting bits.
fn cut(open: &Mask) -> Vec<Mask> {
    let mut left = pockets(open);
    let mut whole = Vec::new();
    while let Some(body) = left.pop() {
        match narrowest(&body) {
            None => whole.push(body),
            Some(low) => {
                let high = std::array::from_fn(|y| body[y] & !low[y]);
                left.extend(pockets(&std::array::from_fn(|y| body[y] & low[y])));
                left.extend(pockets(&high));
            }
        }
    }
    whole
}

/// What lies on the low side of the plane where a body is narrowest, where
/// that closes a quarter or more of what is open on both sides of it.
fn narrowest(body: &Mask) -> Option<Mask> {
    const NARROW: f32 = 0.75;
    const WIDE: u32 = (N * N / 8) as u32;
    let count = |voxels: &Mask| voxels.iter().map(|word| word.count_ones()).sum::<u32>();
    let (mut least, mut best) = (NARROW, None);
    for axis in 0..3 {
        let layer = |at: usize| -> Mask {
            std::array::from_fn(|y| match axis {
                0 => body[y] & COLUMN << at,
                1 if y == at => body[y],
                1 => 0,
                _ => body[y] & ROW << (at * N),
            })
        };
        let layers: [Mask; N] = std::array::from_fn(layer);
        let wide = layers.each_ref().map(count);
        for plane in 1..N {
            let most = |layers: &[u32]| layers.iter().copied().max().unwrap_or(0);
            let around = most(&wide[..plane]).min(most(&wide[plane..]));
            if around < WIDE {
                continue;
            }
            let (low, high) = (&layers[plane - 1], &layers[plane]);
            let faces: u32 = match axis {
                0 => (0..N).map(|y| (low[y] << 1 & high[y]).count_ones()).sum(),
                1 => (low[plane - 1] & high[plane]).count_ones(),
                _ => (0..N).map(|y| (low[y] << N & high[y]).count_ones()).sum(),
            };
            let share = faces as f32 / around as f32;
            if share < least || share == least && best.is_none() {
                least = share;
                best = Some(std::array::from_fn(|y| {
                    layers[..plane].iter().fold(0, |all, layer| all | layer[y])
                }));
            }
        }
    }
    best
}

fn pockets(open: &Mask) -> Vec<Mask> {
    let mut left = *open;
    let mut nodes = Vec::new();
    while let Some(y) = left.iter().position(|&word| word != 0) {
        let mut node = [0; N];
        node[y] = left[y] & left[y].wrapping_neg();
        loop {
            let mut grown = node;
            for k in 0..N {
                let above = if k + 1 < N { node[k + 1] } else { 0 };
                let below = if k > 0 { grown[k - 1] } else { 0 };
                grown[k] = flood((node[k] | above | below) & left[k], left[k]);
            }
            if grown == node {
                break;
            }
            node = grown;
        }
        for k in 0..N {
            left[k] &= !node[k];
        }
        nodes.push(node);
    }
    nodes
}

/// Cuts each room where it stands on more than one leg, so that a layer of a
/// node is one piece: both sides of a kerb fill on their own up to its top.
fn stacks(rooms: &[Mask]) -> Vec<Mask> {
    let shared = |a: u64, b: u64| (a & b).count_ones();
    let mut nodes: Vec<Mask> = Vec::new();
    for room in rooms {
        // The room's nodes that reach the layer below, with their piece of it.
        let mut below: Vec<(usize, u64)> = Vec::new();
        for (y, &word) in room.iter().enumerate() {
            let layer: Vec<u64> = pieces(word).collect();
            below = (layer.iter())
                .map(|&piece| {
                    let under = below.iter().max_by_key(|(_, slice)| shared(*slice, piece));
                    let joined = under.filter(|(_, slice)| {
                        shared(*slice, piece) > 0
                            && (layer.iter()).all(|&other| {
                                other == piece || shared(*slice, other) < shared(*slice, piece)
                            })
                    });
                    let node = joined.map_or(nodes.len(), |&(node, _)| node);
                    if node == nodes.len() {
                        nodes.push([0; N]);
                    }
                    nodes[node][y] = piece;
                    (node, piece)
                })
                .collect();
        }
    }
    join_crumbs(&mut nodes);
    nodes
}

fn join_crumbs(nodes: &mut Vec<Mask>) {
    let size = |node: &Mask| node.iter().map(|word| word.count_ones()).sum::<u32>();
    let mut at = 0;
    while at < nodes.len() {
        if size(&nodes[at]) > CRUMB {
            at += 1;
            continue;
        }
        let crumb = nodes[at];
        let contact = |other: &Mask| {
            (0..N)
                .map(|k| {
                    let above = if k + 1 < N { crumb[k + 1] } else { 0 };
                    let below = if k > 0 { crumb[k - 1] } else { 0 };
                    (grow(crumb[k]) & other[k]).count_ones()
                        + (above & other[k]).count_ones()
                        + (below & other[k]).count_ones()
                })
                .sum::<u32>()
        };
        let best = (0..nodes.len())
            .filter(|&other| other != at)
            .max_by_key(|&other| contact(&nodes[other]));
        match best {
            Some(other) if contact(&nodes[other]) > 0 => {
                for k in 0..N {
                    nodes[other][k] |= crumb[k];
                }
                nodes.swap_remove(at);
            }
            _ => at += 1,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_plane_cut_is_the_one_the_shared_pockets_have() {
        let mut seed = 11_u64;
        let mut roll = |limit: u64| {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) % limit
        };
        for _ in 0..300 {
            // Boxes taken out of a full cell, and some put back.
            let mut open = [u64::MAX; N];
            for _ in 0..1 + roll(6) {
                let min: [usize; 3] = std::array::from_fn(|_| roll(8) as usize);
                let size: [usize; 3] = std::array::from_fn(|_| 1 + roll(8) as usize);
                let closes = roll(4) > 0;
                for layer in open.iter_mut().skip(min[1]).take(size[1]) {
                    for z in min[2]..(min[2] + size[2]).min(N) {
                        for x in min[0]..(min[0] + size[0]).min(N) {
                            let bit = 1 << (x + N * z);
                            *layer = if closes { *layer & !bit } else { *layer | bit };
                        }
                    }
                }
            }
            let (mut here, mut shared) = (cut(&open), parted(&open));
            here.sort_unstable();
            shared.sort_unstable();
            assert_eq!(here, shared);
        }
    }

    /// Water's rooms are the shared ones, but for legs that it stands on
    /// apart and crumbs it joins.
    #[test]
    fn the_rooms_are_the_ones_the_shared_pockets_have() {
        let grid = crate::scenes::cistern().grid;
        let cells = grid.dims.map(|edge| edge as usize / N);
        let mut voxels = Voxels::filled(grid.dims.map(|edge| edge as usize), AIR + 1);
        for index in (0..grid.cells.len()).filter(|&index| grid.cells[index] == 0) {
            voxels.set(grid.cell(index).map(|at| at as usize), AIR);
        }
        let shared = Pockets::read_by(&voxels, N, Parting::Rooms);
        let (mut same, mut all) = (0, 0);
        for cell in 0..cells.iter().product() {
            let place = [
                cell % cells[0],
                cell / cells[0] % cells[1],
                cell / (cells[0] * cells[1]),
            ];
            let near = |x: usize, y: usize, z: usize| -> Mask {
                let by = [x, y, z];
                let at: [usize; 3] = std::array::from_fn(|k| {
                    let at = (place[k] + by[k]).wrapping_sub(1);
                    if at < cells[k] {
                        at
                    } else {
                        place[k]
                    }
                });
                crate::space::open_mask(at, |at| voxels.get(at) == AIR)
            };
            let mut here: Vec<Mask> = rooms(near).iter().flat_map(cut).collect();
            if here.is_empty() {
                continue;
            }
            let mut there = vec![[0; N]; shared.pockets(cell as u32).len()];
            for voxel in 0..N * N * N {
                let (y, bit) = (voxel / (N * N), voxel % (N * N));
                let within = [bit % N, y, bit / N];
                let at = std::array::from_fn(|k| place[k] * N + within[k]);
                if let Some(pocket) = shared.pocket_at(at) {
                    there[usize::from(pocket.index)][y] |= 1 << bit;
                }
            }
            here.sort_unstable();
            there.sort_unstable();
            all += 1;
            same += usize::from(here == there);
        }
        assert!(all > 500, "{all} cells");
        assert_eq!(same, all);
    }
}
