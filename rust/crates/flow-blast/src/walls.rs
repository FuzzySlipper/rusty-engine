//! What a pressure does to the walls about it.

use std::collections::HashMap;

use voxel_pockets::{uneven, Node, Pockets, Voxels, AIR};

use crate::{Piece, Way};

/// Maximum wall thickness (metres) pushed out whole by a blast. A thicker one,
/// or one with ground behind it, only loses its face. At 0.25 m voxels this is
/// 4 voxels.
const THROUGH_METRES: f64 = 1.0;
/// Minimum voxel depth so coarse voxels (>= 0.25 m) still walk 4 layers.
const MIN_THROUGH: usize = 4;

/// Maximum voxels through that a wall of `edge`-metre voxels is pushed out
/// whole.
pub(crate) fn through(edge: f64) -> usize {
    ((THROUGH_METRES / edge).round() as usize).max(MIN_THROUGH)
}
/// How many times more pressure it takes to break a face off what cannot give.
const BACKED: f64 = 20.0;
/// How far a wall bends, metres, till it stands as much as it can, and how far
/// till it breaks.
const BENDS: f64 = 0.01;
const TEARS: f64 = 0.04;
/// The part of what it stands that a wall at rest does not notice: a sudden push
/// bends it as far as twice as much would that comes slowly.
const HEEDS: f64 = 0.25;
/// How much stronger and weaker than the rest some of its voxels are.
const UNEVEN: f64 = 0.3;
/// The fastest that a piece of it flies, m/s.
const FASTEST: f64 = 60.0;

/// The kind that voxels of water have among the others, as no air is in them.
/// Which of those that have it are water is known apart: it may be a solid's too.
pub(crate) const WATER: u8 = u8::MAX;

/// What the voxels of a place do as they are pressed on.
#[derive(Debug, Clone)]
pub(crate) struct Ways {
    /// By the kind of a solid.
    pub kinds: Vec<Way>,
    /// The voxels that are water, in order.
    pub water: Vec<usize>,
}

impl Ways {
    pub fn new() -> Self {
        Self {
            kinds: vec![Way::Stays; 256],
            water: Vec::new(),
        }
    }

    pub fn is_water(&self, voxels: &Voxels, at: Face) -> bool {
        voxels.get(at) == WATER && self.water.binary_search(&voxels.index(at)).is_ok()
    }

    pub fn at(&self, voxels: &Voxels, at: Face) -> Way {
        match self.is_water(voxels, at) {
            true => Way::Yields,
            false => self.kinds[usize::from(voxels.get(at))],
        }
    }
}

/// The faces of a wall on one side of a cell of air that are alike.
#[derive(Debug, Clone)]
pub(crate) struct Wall {
    pub side: usize,
    /// How many voxels go with a face.
    pub layers: usize,
    /// The pressure it stands, Pa, and what a square metre weighs, kg.
    pub stands: f64,
    pub weight: f64,
    /// The air behind it, if that is in the place.
    pub behind: Option<Node>,
    /// How it has bent.
    pub bent: Bent,
    faces: Vec<Small>,
}

/// One voxel's face of a wall. Places are less than 65,536 voxels wide.
pub(crate) type Face = [usize; 3];
type Small = [u16; 3];

fn small(face: Face) -> Small {
    face.map(|along| along as u16)
}

fn wide(face: &Small) -> Face {
    face.map(usize::from)
}

/// How a wall that is pushed bends: metres off where it stood, metres a second,
/// and the metres of it that it does not spring back.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct Bent {
    by: f64,
    speed: f64,
    stays: f64,
}

impl Bent {
    /// Presses for a while with so many pascals on what stands so many and
    /// weighs so much. It springs back up to what it stands, and bends for good
    /// beyond that.
    fn press(&mut self, net: f64, stands: f64, weight: f64, dt: f64) {
        let Self { by, speed, stays } = self;
        let holds = ((*by - *stays) / BENDS).clamp(-1.0, 1.0) * stands;
        *speed += (net - holds) / weight * dt;
        *by += *speed * dt;
        *stays = stays.clamp(*by - BENDS, *by + BENDS);
    }
}

/// How a solid that is one piece stands.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Stands {
    pub piece: Piece,
    /// What presses on it in a step, N.
    pub force: [f64; 3],
    bent: Bent,
}

impl Stands {
    pub fn new(piece: Piece) -> Self {
        Self {
            piece,
            force: [0.0; 3],
            bent: Bent::default(),
        }
    }

    /// Lets the step's force work on it, and says how it leaves if it does.
    pub fn press(&mut self, dt: f64) -> Option<[f32; 3]> {
        let Piece {
            normal,
            area,
            holds,
        } = self.piece;
        let force = std::mem::take(&mut self.force);
        let net = (0..3).map(|k| force[k] * normal[k]).sum::<f64>() / area;
        let stands = f64::from(holds.pressure);
        if !(holds.breaks() && (net.abs() > HEEDS * stands || self.bent != Bent::default())) {
            return None;
        }
        self.bent.press(net, stands, holds.weight.into(), dt);
        let speed = self.bent.speed.clamp(-FASTEST, FASTEST);
        (self.bent.by.abs() > TEARS).then(|| normal.map(|along| (along * speed) as f32))
    }
}

/// How faces were bent when their cell was read again, by voxel and side.
#[derive(Debug, Clone, Default)]
pub(crate) struct Strains(HashMap<(usize, usize), Bent>);

impl Strains {
    pub fn keep(&mut self, voxels: &Voxels, wall: Wall) {
        if wall.bent != Bent::default() {
            for face in wall.faces {
                self.0
                    .insert((voxels.index(wide(&face)), wall.side), wall.bent);
            }
        }
    }

    pub fn of(&self, voxel: usize, side: usize) -> Bent {
        if self.0.is_empty() {
            return Bent::default();
        }
        self.0.get(&(voxel, side)).copied().unwrap_or_default()
    }

    /// Leaves it to a wall to know how it is bent.
    pub fn forget(&mut self, voxels: &Voxels, wall: &Wall) {
        if wall.bent != Bent::default() {
            for face in &wall.faces {
                self.0.remove(&(voxels.index(wide(face)), wall.side));
            }
        }
    }
}

impl Wall {
    /// Adds the face of a solid voxel beside a cell's air to the walls there.
    #[allow(clippy::too_many_arguments)]
    pub fn meet(
        walls: &mut Vec<Self>,
        pockets: &Pockets,
        voxels: &Voxels,
        ways: &Ways,
        side: usize,
        voxel: Face,
        bent: Bent,
        edge: f64,
    ) {
        let holds = |at: Face| ways.at(voxels, at).holds();
        let Some(own) = holds(voxel) else {
            return;
        };
        let max_layers = through(edge);
        let (axis, high) = (side / 2, side % 2 == 1);
        let (mut layers, mut stands, mut weight) = (0, 0.0, 0.0);
        let (mut at, mut behind, mut free) = (voxel, None, false);
        while layers < max_layers {
            let Some(kind) = holds(at) else {
                break;
            };
            layers += 1;
            stands += f64::from(kind.pressure);
            weight += f64::from(kind.weight);
            if at[axis] == if high { voxels.size()[axis] - 1 } else { 0 } {
                free = true;
                break;
            }
            at[axis] = if high { at[axis] + 1 } else { at[axis] - 1 };
            if voxels.get(at) == AIR {
                (free, behind) = (true, pockets.pocket_at(at));
                break;
            }
            if ways.is_water(voxels, at) {
                free = true;
                break;
            }
        }
        if free {
            // As a beam: twice as thick is four times as strong.
            stands *= layers as f64;
        } else {
            let scale = max_layers as f64 / MIN_THROUGH as f64;
            layers = 1;
            stands = f64::from(own.pressure) * BACKED * scale * scale;
            weight = f64::from(own.weight);
        }
        let like = walls.iter_mut().position(|wall| {
            (wall.side, wall.layers, wall.behind) == (side, layers, behind)
                && (wall.stands, wall.weight, wall.bent) == (stands, weight, bent)
        });
        let like = like.unwrap_or_else(|| {
            walls.push(Self {
                side,
                layers,
                stands,
                weight,
                behind,
                bent,
                faces: Vec::new(),
            });
            walls.len() - 1
        });
        walls[like].faces.push(small(voxel));
    }

    pub fn is_bent(&self) -> bool {
        self.bent != Bent::default()
    }

    pub fn unbend(&mut self) {
        self.bent = Bent::default();
    }

    /// From how many pascals on they do anything to it.
    pub fn heeds(&self) -> f32 {
        if self.bent == Bent::default() {
            (HEEDS * self.stands) as f32
        } else {
            0.0
        }
    }

    /// Presses on it for a while with so many pascals more than from behind.
    /// Tells of the faces that go, each with the voxels behind it that go too
    /// and the speed they leave at.
    pub fn press(&mut self, net: f64, dt: f64, mut goes: impl FnMut(Face, usize, f64)) {
        self.bent.press(net, self.stands, self.weight, dt);
        let (by, speed) = (self.bent.by.abs(), self.bent.speed);
        if by < TEARS * (1.0 - UNEVEN) {
            return;
        }
        let layers = self.layers;
        self.faces.retain(|face| {
            let face = wide(face);
            let stays = by < TEARS * (1.0 + UNEVEN * uneven(face));
            if !stays {
                goes(face, layers, speed.clamp(-FASTEST, FASTEST));
            }
            stays
        });
    }
}
