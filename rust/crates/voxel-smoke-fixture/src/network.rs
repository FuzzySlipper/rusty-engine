//! The coarse place: nodes of air and of solid, and what joins them, built
//! from more or less of what [`voxel_pockets`] reads.

use std::collections::BTreeMap;

use voxel_pockets::{Change, Moved, Node, Parting, Pockets, Voxels};

use crate::scene::{Thermal, VOXEL};

/// A link's far end when it leads outside.
pub const OUTSIDE: u32 = u32::MAX;

/// How much of the geometry a network knows. Each knows what the one before
/// it does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Facts {
    /// Each cell's solid volume by material, and nothing about where it is.
    Fraction,
    /// The open area of each face between cells, and the area solid and air
    /// share. A cell is still one body of air.
    Faces,
    /// Each cell's separate pockets, and which of them each opening joins.
    Pockets,
    /// How high each opening and each pocket lies in its cell.
    Heights,
    /// Where air narrows inside a cell at a plane along the axes, and by how
    /// much.
    Necks,
    /// Where it narrows whichever way the walls run.
    Rooms,
}

impl Facts {
    pub const ALL: [Self; 6] = [
        Self::Fraction,
        Self::Faces,
        Self::Pockets,
        Self::Heights,
        Self::Necks,
        Self::Rooms,
    ];

    /// The pockets a network of these facts is built from.
    pub fn read(self, voxels: &Voxels, side: usize) -> Pockets {
        let parting = match self {
            Self::Rooms => Parting::Rooms,
            Self::Necks => Parting::Planes,
            _ => Parting::Joined,
        };
        Pockets::read_by(voxels, side, parting)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Fraction => "fraction",
            Self::Faces => "faces",
            Self::Pockets => "pockets",
            Self::Heights => "heights",
            Self::Necks => "necks",
            Self::Rooms => "rooms",
        }
    }
}

/// A body of air.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Air {
    pub cell: u32,
    pub volume: f64,
    /// Its middle, metres from the box's corner.
    pub middle: [f64; 3],
}

/// A body of solid of one material.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Solid {
    pub cell: u32,
    pub material: u8,
    pub volume: f64,
    /// Joules per kelvin.
    pub capacity: f64,
}

/// A way for air from `low` to `high` along an axis.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Link {
    pub low: u32,
    /// [`OUTSIDE`] past the box's edge, on either end.
    pub high: u32,
    pub axis: u8,
    pub area: f64,
    /// Metres between the middles it joins, along the axis.
    pub length: f64,
    /// Its middle's height.
    pub height: f64,
    /// The cross-section of the air on either side, for what a narrow
    /// opening costs.
    pub sections: [f64; 2],
    /// It leads outside only while the air beyond it sleeps.
    pub lends: bool,
}

/// What a sleeping cell is to the awake ones beside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Border {
    /// A wall.
    Shut,
    /// Open air at the outside's temperature; what crosses is kept for when
    /// the cell wakes.
    Open,
}

/// A way for heat between an air and a solid.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Skin {
    pub air: u32,
    pub solid: u32,
    pub area: f64,
    /// Square metres and kelvin per watt, from the surface to the solid's
    /// middle.
    pub resistance: f64,
}

/// A way for heat between two solids, in watts per kelvin.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bridge {
    pub solids: [u32; 2],
    pub conductance: f64,
}

#[derive(Debug, Clone, Default)]
pub struct Network {
    pub air: Vec<Air>,
    pub solid: Vec<Solid>,
    pub links: Vec<Link>,
    pub skins: Vec<Skin>,
    pub bridges: Vec<Bridge>,
    /// Each cell's first air and first solid, and one past the last cell's.
    air_of: Vec<u32>,
    solid_of: Vec<u32>,
    /// One air to a cell, one solid to a cell and material.
    merged: bool,
}

/// How much of an old network's node goes to a new one's.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Share {
    pub from: u32,
    /// None when nothing of its kind is left in its cell.
    pub to: Option<u32>,
    pub part: f64,
}

/// What an edit does to a network's nodes.
#[derive(Debug, Clone, Default)]
pub struct Carry {
    pub air: Vec<Share>,
    /// Solid that is no longer there has a share to none.
    pub solid: Vec<Share>,
}

impl Network {
    pub fn build(facts: Facts, pockets: &Pockets, materials: &[Thermal]) -> Self {
        let merged = facts <= Facts::Faces;
        let side = pockets.side() as f64;
        let (cell_edge, cell_face) = (side * VOXEL, (side * VOXEL).powi(2));
        let voxel_face = VOXEL * VOXEL;
        let mut network = Self {
            merged,
            ..Self::default()
        };
        for cell in 0..pockets.cell_count() as u32 {
            let place = pockets.cell_place(cell);
            let centre = place.map(|along| (along as f64 + 0.5) * cell_edge);
            network.air_of.push(network.air.len() as u32);
            network.solid_of.push(network.solid.len() as u32);
            let all = pockets.pockets(cell);
            if merged {
                let voxels: u32 = all.iter().map(|pocket| pocket.voxels).sum();
                if voxels > 0 {
                    network.air.push(Air {
                        cell,
                        volume: f64::from(voxels) * VOXEL.powi(3),
                        middle: centre,
                    });
                }
                let mut by_material: BTreeMap<u8, u32> = BTreeMap::new();
                for part in pockets.parts(cell) {
                    *by_material.entry(part.material).or_default() += part.voxels;
                }
                for (material, voxels) in by_material {
                    network.push_solid(cell, material, voxels, materials);
                }
            } else {
                for pocket in all {
                    network.air.push(Air {
                        cell,
                        volume: f64::from(pocket.voxels) * VOXEL.powi(3),
                        middle: if facts >= Facts::Heights {
                            pocket.middle.map(|along| f64::from(along) * VOXEL)
                        } else {
                            centre
                        },
                    });
                }
                for part in pockets.parts(cell) {
                    network.push_solid(cell, part.material, part.voxels, materials);
                }
            }
        }
        network.air_of.push(network.air.len() as u32);
        network.solid_of.push(network.solid.len() as u32);

        if facts == Facts::Fraction {
            network.join_by_fraction(pockets, materials, cell_edge, cell_face);
            network.widen();
            return network;
        }

        // One link for all of a face between two merged cells.
        let mut whole: BTreeMap<(u32, u32, u8), (f64, f32)> = BTreeMap::new();
        for opening in pockets.openings() {
            let ends = [opening.low, opening.high]
                .map(|node| node.map_or(OUTSIDE, |node| network.air_at(node).expect("air")));
            let axis = usize::from(opening.axis);
            let area = f64::from(opening.area) * voxel_face;
            if merged {
                let face = whole.entry((ends[0], ends[1], opening.axis)).or_default();
                *face = (face.0 + area, opening.plane);
                continue;
            }
            // Heights: the lower and the upper half of a side opening are two
            // links, so warm air can leave over cool air that enters.
            let inner = opening.low.or(opening.high).expect("a pocket");
            let floor = pockets.cell_place(inner.cell)[1] as f64 * cell_edge;
            let plane = f64::from(opening.plane) * VOXEL;
            if facts >= Facts::Heights && axis != 1 {
                let square = f64::from(opening.area) / f64::from(opening.faces);
                for (faces, middle) in halves(&opening.by_layer[..pockets.side()]) {
                    let height = floor + middle * VOXEL;
                    network.join(
                        ends,
                        axis,
                        faces * square * voxel_face,
                        height,
                        plane,
                        cell_edge,
                        true,
                    );
                }
            } else {
                let height = if axis == 1 {
                    plane
                } else {
                    floor + cell_edge * 0.5
                };
                let near = facts >= Facts::Heights;
                network.join(ends, axis, area, height, plane, cell_edge, near);
            }
        }
        for ((low, high, axis), (area, plane)) in whole {
            let axis = usize::from(axis);
            let plane = f64::from(plane) * VOXEL;
            let height = network.face_height([low, high], axis, plane);
            network.join([low, high], axis, area, height, plane, cell_edge, false);
        }

        network.widen();

        let mut skins: BTreeMap<(u32, u32), [f64; 2]> = BTreeMap::new();
        let mut bridges: BTreeMap<(u32, u32), f64> = BTreeMap::new();
        for contact in pockets.contacts() {
            let area = f64::from(contact.faces) * voxel_face;
            let material =
                pockets.parts(contact.part.cell)[usize::from(contact.part.index)].material;
            let solid = network.solid_at(contact.part, material).expect("a solid");
            let into = f64::from(contact.part_depth) * VOXEL
                / materials[usize::from(material)].conductivity;
            if contact.other_is_part {
                let other =
                    pockets.parts(contact.other.cell)[usize::from(contact.other.index)].material;
                let beyond = network.solid_at(contact.other, other).expect("a solid");
                let through = into
                    + f64::from(contact.other_depth) * VOXEL
                        / materials[usize::from(other)].conductivity;
                if solid != beyond {
                    *bridges
                        .entry((solid.min(beyond), solid.max(beyond)))
                        .or_default() += area / through;
                }
            } else {
                let air = network.air_at(contact.other).expect("air");
                let skin = skins.entry((air, solid)).or_default();
                skin[0] += area;
                skin[1] += area * into;
            }
        }
        network.skins = skins
            .into_iter()
            .map(|((air, solid), [area, into])| Skin {
                air,
                solid,
                area,
                resistance: into / area,
            })
            .collect();
        network.bridges = bridges
            .into_iter()
            .map(|((a, b), conductance)| Bridge {
                solids: [a, b],
                conductance,
            })
            .collect();
        network
    }

    /// The air a pocket is part of.
    pub fn air_at(&self, pocket: Node) -> Option<u32> {
        let first = self.air_of[pocket.cell as usize];
        let end = self.air_of[pocket.cell as usize + 1];
        let index = first
            + if self.merged {
                0
            } else {
                u32::from(pocket.index)
            };
        (index < end).then_some(index)
    }

    /// The airs of one cell.
    pub fn airs_of(&self, cell: u32) -> std::ops::Range<usize> {
        self.air_of[cell as usize] as usize..self.air_of[cell as usize + 1] as usize
    }

    /// The solid a part is part of, given its material.
    pub fn solid_at(&self, part: Node, material: u8) -> Option<u32> {
        let first = self.solid_of[part.cell as usize];
        let end = self.solid_of[part.cell as usize + 1];
        if self.merged {
            (first..end).find(|solid| self.solid[*solid as usize].material == material)
        } else {
            let index = first + u32::from(part.index);
            (index < end).then_some(index)
        }
    }

    fn push_solid(&mut self, cell: u32, material: u8, voxels: u32, materials: &[Thermal]) {
        let volume = f64::from(voxels) * VOXEL.powi(3);
        self.solid.push(Solid {
            cell,
            material,
            volume,
            capacity: volume * materials[usize::from(material)].capacity,
        });
    }

    /// The height of a face between whole cells: its plane when it is a floor,
    /// the cells' middle when it is upright.
    fn face_height(&self, ends: [u32; 2], axis: usize, plane: f64) -> f64 {
        let inner = if ends[0] == OUTSIDE { ends[1] } else { ends[0] };
        if axis == 1 {
            plane
        } else {
            self.air[inner as usize].middle[1]
        }
    }

    /// Adds a link across a plane of its axis. `near` measures to the pockets'
    /// own middles, not their cells'.
    #[expect(clippy::too_many_arguments, reason = "one opening, spelled out")]
    fn join(
        &mut self,
        ends: [u32; 2],
        axis: usize,
        area: f64,
        height: f64,
        plane: f64,
        edge: f64,
        near: bool,
    ) {
        let reach = |index: u32| {
            if index == OUTSIDE || !near {
                edge * 0.5
            } else {
                (self.air[index as usize].middle[axis] - plane)
                    .abs()
                    .max(VOXEL * 0.5)
            }
        };
        let reaches = ends.map(reach);
        let section = |end: usize| {
            if ends[end] == OUTSIDE {
                f64::INFINITY
            } else {
                (self.air[ends[end] as usize].volume / (2.0 * reaches[end])).max(area)
            }
        };
        let sections = [section(0), section(1)];
        self.links.push(Link {
            low: ends[0],
            high: ends[1],
            axis: axis as u8,
            area,
            length: reaches[0] + reaches[1],
            height,
            sections,
            lends: false,
        });
    }

    /// A node is at least as wide as all the links on one side of it.
    fn widen(&mut self) {
        let mut open = vec![[[0.0; 2]; 3]; self.air.len()];
        for link in &self.links {
            for (side, end) in [link.high, link.low].into_iter().enumerate() {
                if end != OUTSIDE {
                    open[end as usize][usize::from(link.axis)][side] += link.area;
                }
            }
        }
        for link in &mut self.links {
            for (side, end) in [link.high, link.low].into_iter().enumerate() {
                if end != OUTSIDE {
                    let all = open[end as usize][usize::from(link.axis)][side];
                    let section = &mut link.sections[1 - side];
                    *section = section.max(all);
                }
            }
        }
    }

    /// Joins cells by nothing but how full they are: a face is as open as the
    /// fuller of its two cells, and solid touches air by as much.
    fn join_by_fraction(&mut self, pockets: &Pockets, materials: &[Thermal], edge: f64, face: f64) {
        let cell_volume = edge.powi(3);
        let dims = pockets.dims();
        let open = |network: &Self, cell: u32| -> f64 {
            network
                .airs_of(cell)
                .map(|air| network.air[air].volume)
                .sum::<f64>()
                / cell_volume
        };
        let mut skins = Vec::new();
        let mut bridges = Vec::new();
        for cell in 0..pockets.cell_count() as u32 {
            let place = pockets.cell_place(cell);
            let own = open(self, cell);
            let solids = |network: &Self, cell: u32| {
                network.solid_of[cell as usize]..network.solid_of[cell as usize + 1]
            };
            let resistance = |network: &Self, solid: u32| {
                let material = network.solid[solid as usize].material;
                edge * 0.5 / materials[usize::from(material)].conductivity
            };
            let share =
                |network: &Self, solid: u32| network.solid[solid as usize].volume / cell_volume;
            for air in self.airs_of(cell) {
                for solid in solids(self, cell) {
                    skins.push(Skin {
                        air: air as u32,
                        solid,
                        area: face * own.min(share(self, solid)),
                        resistance: resistance(self, solid),
                    });
                }
            }
            for axis in 0..3 {
                let mut next = place;
                next[axis] += 1;
                let edge_of_box = next[axis] == dims[axis];
                let plane = next[axis] as f64 * edge;
                if place[axis] == 0 && own > 0.0 {
                    let ends = [OUTSIDE, self.airs_of(cell).start as u32];
                    let height = self.face_height(ends, axis, 0.0);
                    self.join(ends, axis, own * face, height, 0.0, edge, false);
                }
                if edge_of_box {
                    if own > 0.0 {
                        let ends = [self.airs_of(cell).start as u32, OUTSIDE];
                        let height = self.face_height(ends, axis, plane);
                        self.join(ends, axis, own * face, height, plane, edge, false);
                    }
                    continue;
                }
                let next = pockets.cell_at(next);
                let beyond = open(self, next);
                if own.min(beyond) > 0.0 {
                    let ends = [cell, next].map(|cell| self.airs_of(cell).start as u32);
                    let height = self.face_height(ends, axis, plane);
                    self.join(
                        ends,
                        axis,
                        own.min(beyond) * face,
                        height,
                        plane,
                        edge,
                        false,
                    );
                }
                for (of_air, of_solid) in [(cell, next), (next, cell)] {
                    let air_share = open(self, of_air);
                    for air in self.airs_of(of_air) {
                        for solid in solids(self, of_solid) {
                            skins.push(Skin {
                                air: air as u32,
                                solid,
                                area: face * air_share.min(share(self, solid)),
                                resistance: resistance(self, solid),
                            });
                        }
                    }
                }
                for a in solids(self, cell) {
                    for b in solids(self, next) {
                        let area = face * share(self, a).min(share(self, b));
                        bridges.push(Bridge {
                            solids: [a, b],
                            conductance: area / (resistance(self, a) + resistance(self, b)),
                        });
                    }
                }
            }
        }
        self.skins = skins;
        self.bridges = bridges;
    }

    /// How this network's nodes become `next`'s after an edit. Everything in
    /// a cell the edit did not touch keeps its place.
    pub fn carry(
        &self,
        next: &Self,
        change: &Change,
        materials_of: impl Fn(Node, bool) -> u8,
    ) -> Carry {
        let mut carry = Carry::default();
        let mut touched = vec![false; self.air_of.len() - 1];
        for &cell in &change.cells {
            touched[cell as usize] = true;
        }
        for (cell, _) in touched.iter().enumerate().filter(|(_, touched)| !**touched) {
            let node = |index: u32, from: &[u32], to: &[u32]| Share {
                from: index,
                to: Some(index - from[cell] + to[cell]),
                part: 1.0,
            };
            for index in self.air_of[cell]..self.air_of[cell + 1] {
                carry.air.push(node(index, &self.air_of, &next.air_of));
            }
            for index in self.solid_of[cell]..self.solid_of[cell + 1] {
                carry
                    .solid
                    .push(node(index, &self.solid_of, &next.solid_of));
            }
        }
        // Air squeezed out of a pocket goes with the rest of that pocket;
        // solid that is gone takes its heat with it.
        let air = |moved: &Moved| {
            (
                moved.from.map(|node| self.air_at(node).expect("air")),
                moved.to.map(|node| next.air_at(node).expect("air")),
            )
        };
        let mut left: BTreeMap<u32, u32> = BTreeMap::new();
        for moved in &change.pockets {
            if let (Some(from), kept) = air(moved) {
                *left.entry(from).or_default() += if kept.is_some() { moved.voxels } else { 0 };
            }
        }
        for moved in &change.pockets {
            if let (Some(from), Some(to)) = air(moved) {
                carry.air.push(Share {
                    from,
                    to: Some(to),
                    part: f64::from(moved.voxels) / f64::from(left[&from]),
                });
            }
        }
        carry.air.extend(
            left.iter()
                .filter(|(_, left)| **left == 0)
                .map(|(from, _)| Share {
                    from: *from,
                    to: None,
                    part: 1.0,
                }),
        );
        let voxel_volume = VOXEL.powi(3);
        for moved in &change.parts {
            let Some(from) = moved.from else { continue };
            let material = materials_of(from, false);
            let from = self.solid_at(from, material).expect("a solid");
            let to = moved.to.and_then(|to| {
                (materials_of(to, true) == material)
                    .then(|| next.solid_at(to, material).expect("a solid"))
            });
            carry.solid.push(Share {
                from,
                to,
                part: f64::from(moved.voxels) * voxel_volume / self.solid[from as usize].volume,
            });
        }
        carry
    }

    /// Puts some cells to sleep: nothing in them moves until the network is
    /// built again.
    pub fn sleep(&mut self, asleep: impl Fn(u32) -> bool, border: Border) {
        let air: Vec<bool> = self.air.iter().map(|air| asleep(air.cell)).collect();
        let solid: Vec<bool> = self.solid.iter().map(|solid| asleep(solid.cell)).collect();
        for link in &mut self.links {
            let [low, high] = [link.low, link.high].map(|end| end != OUTSIDE && air[end as usize]);
            if !low && !high {
                continue;
            }
            if border == Border::Open && low != high && link.low != OUTSIDE && link.high != OUTSIDE
            {
                *(if low { &mut link.low } else { &mut link.high }) = OUTSIDE;
                link.lends = true;
            } else {
                link.area = 0.0;
            }
        }
        self.skins
            .retain(|skin| !air[skin.air as usize] && !solid[skin.solid as usize]);
        self.bridges
            .retain(|bridge| bridge.solids.iter().all(|end| !solid[*end as usize]));
    }

    /// The bytes the network's own tables hold.
    pub fn bytes(&self) -> usize {
        use std::mem::size_of_val;
        size_of_val(self.air.as_slice())
            + size_of_val(self.solid.as_slice())
            + size_of_val(self.links.as_slice())
            + size_of_val(self.skins.as_slice())
            + size_of_val(self.bridges.as_slice())
            + size_of_val(self.air_of.as_slice())
            + size_of_val(self.solid_of.as_slice())
    }
}

/// A side opening's lower and upper half by area: the faces and the middle
/// height of each in voxels, or one when it is a single layer.
fn halves(by_layer: &[u16]) -> Vec<(f64, f64)> {
    let faces: u32 = by_layer.iter().map(|layer| u32::from(*layer)).sum();
    let half = f64::from(faces) * 0.5;
    let layers = by_layer.iter().filter(|layer| **layer > 0).count();
    let mut found = [[0.0_f64; 2]; 2];
    let mut below = 0.0;
    for (layer, area) in by_layer.iter().enumerate() {
        let area = f64::from(*area);
        let height = layer as f64;
        let lower = if layers < 2 {
            area
        } else {
            (half - below).clamp(0.0, area)
        };
        let split = if area > 0.0 { lower / area } else { 0.0 };
        found[0][0] += lower;
        found[0][1] += lower * (height + split * 0.5);
        found[1][0] += area - lower;
        found[1][1] += (area - lower) * (height + split + (1.0 - split) * 0.5);
        below += area;
    }
    found
        .into_iter()
        .filter(|[area, _]| *area > 0.0)
        .map(|[area, moment]| (area, moment / area))
        .collect()
}
