//! The valley: a street of lamp-lit houses that ends at a hall whose two bays
//! stand open to it, a ridge that shades a farm, a hillside to look from.
//! Metres, Y up; the hall's front is the plane z = 0 and the street runs
//! along +z from it.

use render_model::*;

use crate::support::{payload, static_mesh, transform, Resources};

/// Everything solid but the ground and the trees: a box and what covers it.
#[derive(Clone, Copy)]
pub struct Block {
    pub min: [f32; 3],
    pub max: [f32; 3],
    pub cover: Cover,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Cover {
    Plaster,
    Red,
    Tiles,
    Roof,
    Wood,
}

const COVERS: [(Cover, &str, [f32; 3]); 5] = [
    (Cover::Plaster, "plaster", [0.72, 0.70, 0.64]),
    (Cover::Red, "red", [0.70, 0.13, 0.07]),
    (Cover::Tiles, "tiles", [0.52, 0.50, 0.46]),
    (Cover::Roof, "roof", [0.30, 0.20, 0.16]),
    (Cover::Wood, "wood", [0.34, 0.21, 0.11]),
];

impl Cover {
    fn material(self) -> String {
        let (_, name, _) = COVERS[self as usize];
        format!("material/{name}")
    }
}

const fn block(min: [f32; 3], max: [f32; 3], cover: Cover) -> Block {
    Block { min, max, cover }
}

pub const WALL: f32 = 0.3;
/// The wall between the bays is thinner than any probe spacing.
pub const DIVIDER: f32 = 0.12;
pub const HALL_HEIGHT: f32 = 7.0;
/// The roof hatch over the left bay, and the skylight over the right one.
pub const HATCH: [[f32; 2]; 2] = [[-8.7, -9.2], [-6.3, -6.8]];
pub const SKYLIGHT: [[f32; 2]; 2] = [[1.6, -9.0], [2.5, -8.1]];

/// The hall without its hatch: x from -10 to 10, z from -12 to 0.
pub fn hall() -> Vec<Block> {
    use Cover::*;
    let (h, w) = (HALL_HEIGHT, WALL);
    let half = DIVIDER / 2.0;
    let mut blocks = vec![
        block([-10.0, -0.4, -12.0], [10.0, 0.05, 0.0], Tiles),
        block([-10.0, 0.05, -12.0], [-10.0 + w, h, 0.0], Plaster),
        block([10.0 - w, 0.05, -12.0], [10.0, h, 0.0], Plaster),
        block([-10.0 + w, 0.05, -12.0], [10.0 - w, h, -12.0 + w], Plaster),
        // The divider: plaster to the left bay, red to the right.
        block([-half, 0.05, -12.0 + w], [0.0, h, 0.0], Plaster),
        block([0.0, 0.05, -12.0 + w], [half, h, 0.0], Red),
        // The front: a lintel over both bays, and a pier each side.
        block([-10.0 + w, 5.2, -w], [-half, h, 0.0], Plaster),
        block([half, 5.2, -w], [10.0 - w, h, 0.0], Plaster),
        block([-10.0 + w, 0.05, -w], [-8.9, 5.2, 0.0], Plaster),
        block([8.9, 0.05, -w], [10.0 - w, 5.2, 0.0], Plaster),
        // Something to throw contact shadows.
        block([-9.0, 0.05, -2.8], [-8.0, 1.05, -1.8], Wood),
        block([-8.8, 1.05, -2.6], [-8.2, 1.65, -2.0], Wood),
        block([-1.4, 0.05, -10.6], [-0.4, 0.95, -9.0], Wood),
        block([7.6, 0.05, -10.8], [9.0, 1.2, -9.4], Wood),
        block([3.2, 0.05, -2.4], [3.5, 2.6, -2.1], Wood),
    ];
    blocks.extend(roof_with_hole([-10.4, -12.4], [0.0, 0.4], HATCH));
    blocks.extend(roof_with_hole([0.0, -12.4], [10.4, 0.4], SKYLIGHT));
    blocks
}

const ROOF: f32 = 0.25;

/// A roof slab over `min..max` (x, z) about `hole`.
fn roof_with_hole(min: [f32; 2], max: [f32; 2], hole: [[f32; 2]; 2]) -> [Block; 4] {
    let [lo, hi] = hole;
    let slab = |a: [f32; 2], b: [f32; 2]| {
        block(
            [a[0], HALL_HEIGHT, a[1]],
            [b[0], HALL_HEIGHT + ROOF, b[1]],
            Cover::Roof,
        )
    };
    [
        slab(min, [max[0], lo[1]]),
        slab([min[0], hi[1]], max),
        slab([min[0], lo[1]], [lo[0], hi[1]]),
        slab([hi[0], lo[1]], [max[0], hi[1]]),
    ]
}

pub fn hatch() -> Vec<Block> {
    let [lo, hi] = HATCH;
    vec![block(
        [lo[0], HALL_HEIGHT, lo[1]],
        [hi[0], HALL_HEIGHT + ROOF, hi[1]],
        Cover::Roof,
    )]
}

/// A house about its own origin, its door toward `toward` along x (1 or -1).
pub fn house(toward: f32) -> Vec<Block> {
    use Cover::*;
    let w = 0.2;
    let blocks = [
        block([-5.0, -0.4, -4.5], [5.0, 0.05, 4.5], Tiles),
        block([-5.0, 0.05, -4.5], [-5.0 + w, 4.0, 4.5], Plaster),
        block([-5.0 + w, 0.05, -4.5], [5.0 - w, 4.0, -4.5 + w], Plaster),
        block([-5.0 + w, 0.05, 4.5 - w], [5.0 - w, 4.0, 4.5], Plaster),
        // The street's wall about a door and a window.
        block([5.0 - w, 0.05, -4.5], [5.0, 4.0, -1.0], Plaster),
        block([5.0 - w, 2.4, -1.0], [5.0, 4.0, 0.8], Plaster),
        block([5.0 - w, 0.05, 0.8], [5.0, 4.0, 1.9], Plaster),
        block([5.0 - w, 0.05, 1.9], [5.0, 1.0, 3.4], Plaster),
        block([5.0 - w, 2.3, 1.9], [5.0, 4.0, 3.4], Plaster),
        block([5.0 - w, 0.05, 3.4], [5.0, 4.0, 4.5], Plaster),
        block([-5.5, 4.0, -5.0], [5.5, 4.25, 5.0], Roof),
        block([-3.6, 4.25, -3.2], [3.6, 5.4, 3.2], Roof),
        block([-3.5, 0.05, -2.0], [-2.0, 0.85, 0.6], Wood),
    ];
    blocks
        .into_iter()
        .map(|b| {
            let (a, c) = (b.min[0] * toward, b.max[0] * toward);
            block(
                [a.min(c), b.min[1], b.min[2]],
                [a.max(c), b.max[1], b.max[2]],
                b.cover,
            )
        })
        .collect()
}

/// Houses a side of the street, and how far apart.
pub const HOUSES: usize = 13;
const HOUSE_STEP: f32 = 24.0;

/// The houses: their origins and the way their doors face.
pub fn houses() -> Vec<([f32; 3], f32)> {
    let street = (0..HOUSES).flat_map(|index| {
        let z = 20.0 + index as f32 * HOUSE_STEP;
        [([-13.0, 0.0, z], 1.0), ([13.0, 0.0, z + 9.0], -1.0)]
    });
    street.chain([(FARM, 1.0)]).collect()
}

/// The farm under the ridge.
pub const FARM: [f32; 3] = [-146.0, 0.0, -10.0];

/// Where a house's lamp hangs, about the house.
pub const LAMP: [f32; 3] = [0.0, 2.9, 0.4];

fn smoothstep(from: f32, to: f32, x: f32) -> f32 {
    let t = ((x - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The ground's height: a level valley, the ridge to the west, a hillside
/// to the south.
pub fn ground(x: f32, z: f32) -> f32 {
    let rough = |scale: f32| (x / scale).sin() * (z / (scale * 0.8) + 0.7).cos();
    let ridge_top = 118.0 + 10.0 * rough(31.0) + 6.0 * rough(13.0);
    let along = smoothstep(360.0, 180.0, z) * smoothstep(-420.0, -260.0, z);
    let ridge = ridge_top * smoothstep(-160.0, -202.0, x + 5.0 * (z / 37.0).sin()) * along;
    let hill = 62.0 * smoothstep(360.0, 640.0, z) * (1.0 + 0.08 * rough(60.0));
    let east = 40.0 * smoothstep(170.0, 420.0, x) * (1.0 + 0.2 * rough(70.0));
    let level = smoothstep(
        26.0,
        60.0,
        x.abs().max(((z - 150.0).abs() - 150.0).max(0.0)),
    );
    let farm = smoothstep(9.0, 20.0, (x - FARM[0]).hypot(z - FARM[2]));
    let bumps = 0.7 * rough(17.0) * level * farm;
    ridge.max(0.0) + hill + east + bumps
}

/// The ground's x and z reach.
const GROUND: [[f32; 2]; 2] = [[-420.0, -320.0], [420.0, 760.0]];
const GROUND_CELL: f32 = 4.0;
/// Cells along a tile's side.
const GROUND_TILE: usize = 30;

fn ground_tiles() -> Vec<(String, MeshPayloadDescriptor)> {
    let side = GROUND_CELL * GROUND_TILE as f32;
    let [lo, hi] = GROUND;
    let count = [0, 1].map(|axis| ((hi[axis] - lo[axis]) / side).round() as usize);
    let mut tiles = Vec::new();
    for tz in 0..count[1] {
        for tx in 0..count[0] {
            let corner = [lo[0] + tx as f32 * side, lo[1] + tz as f32 * side];
            let (mut positions, mut normals, mut uvs) = (vec![], vec![], vec![]);
            for j in 0..=GROUND_TILE {
                for i in 0..=GROUND_TILE {
                    let x = corner[0] + i as f32 * GROUND_CELL;
                    let z = corner[1] + j as f32 * GROUND_CELL;
                    let e = GROUND_CELL * 0.5;
                    let slope = [
                        (ground(x - e, z) - ground(x + e, z)) / (2.0 * e),
                        (ground(x, z - e) - ground(x, z + e)) / (2.0 * e),
                    ];
                    let length = (slope[0] * slope[0] + 1.0 + slope[1] * slope[1]).sqrt();
                    positions.extend([x, ground(x, z), z]);
                    normals.extend([slope[0] / length, 1.0 / length, slope[1] / length]);
                    uvs.extend([x / 8.0, z / 8.0]);
                }
            }
            let row = GROUND_TILE as u32 + 1;
            // Rock on steep cells, grass elsewhere.
            let (mut grass, mut rock) = (Vec::new(), Vec::new());
            for j in 0..GROUND_TILE as u32 {
                for i in 0..GROUND_TILE as u32 {
                    let at = j * row + i;
                    let steep = [at, at + 1, at + row, at + row + 1]
                        .iter()
                        .any(|&v| normals[v as usize * 3 + 1] < 0.72);
                    let quad = [at, at + row, at + row + 1, at, at + row + 1, at + 1];
                    if steep { &mut rock } else { &mut grass }.extend(quad);
                }
            }
            let mut groups = Vec::new();
            let mut indices = Vec::new();
            for (slot, part) in [(0, grass), (1, rock)] {
                if !part.is_empty() {
                    groups.push((slot, part.len() as u32));
                    indices.extend(part);
                }
            }
            let mesh = payload(positions, normals, uvs, indices, &groups);
            tiles.push((format!("mesh/ground-{tx}-{tz}"), mesh));
        }
    }
    tiles
}

/// Boxes as one mesh: a slot a cover, uvs in units of 2 m.
fn mesh_of(blocks: &[Block]) -> (MeshPayloadDescriptor, Vec<Cover>) {
    let (mut positions, mut normals, mut uvs) = (Vec::new(), Vec::new(), Vec::new());
    let (mut indices, mut groups, mut covers) = (Vec::new(), Vec::new(), Vec::new());
    for (cover, ..) in COVERS {
        let start = indices.len();
        for b in blocks.iter().filter(|b| b.cover == cover) {
            for axis in 0..3 {
                let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
                for side in [0, 1] {
                    let base = (positions.len() / 3) as u32;
                    for corner in [[0, 0], [1, 0], [1, 1], [0, 1]] {
                        let mut p = [0.0; 3];
                        p[axis] = [b.min, b.max][side][axis];
                        p[u] = [b.min, b.max][corner[0]][u];
                        p[v] = [b.min, b.max][corner[1]][v];
                        positions.extend(p);
                        let mut n = [0.0; 3];
                        n[axis] = [-1.0, 1.0][side];
                        normals.extend(n);
                        // The image's up is the world's.
                        uvs.extend(match axis {
                            0 => [p[2] / 2.0, -p[1] / 2.0],
                            1 => [p[0] / 2.0, p[2] / 2.0],
                            _ => [p[0] / 2.0, -p[1] / 2.0],
                        });
                    }
                    let quad = match side {
                        1 => [0, 1, 2, 0, 2, 3],
                        _ => [0, 2, 1, 0, 3, 2],
                    };
                    indices.extend(quad.map(|i: u32| base + i));
                }
            }
        }
        if indices.len() > start {
            groups.push((covers.len() as u16, (indices.len() - start) as u32));
            covers.push(cover);
        }
    }
    (payload(positions, normals, uvs, indices, &groups), covers)
}

fn define_blocks(asset: &str, blocks: &[Block]) -> RenderDiff {
    let (mesh, covers) = mesh_of(blocks);
    define_mesh(asset, mesh, covers.iter().map(|cover| cover.material()))
}

fn define_mesh(
    asset: &str,
    mesh: MeshPayloadDescriptor,
    materials: impl Iterator<Item = String>,
) -> RenderDiff {
    let mut op = static_mesh(asset, mesh, "");
    if let RenderDiff::DefineStaticMesh { asset } = &mut op {
        asset.material_slots = materials
            .zip(0..)
            .map(|(material, slot)| MeshMaterialSlot { slot, material })
            .collect();
    }
    op
}

/// A ball of `rings`, its top at `top` and `radius` across, on a trunk.
fn tree() -> MeshPayloadDescriptor {
    let (mut positions, mut normals, mut uvs) = (Vec::new(), Vec::new(), Vec::new());
    let mut indices: Vec<u32> = Vec::new();
    let mut ring = |y: f32, radius: f32, up: f32| {
        let first = (positions.len() / 3) as u32;
        for i in 0..=9u32 {
            let (s, c) = (i as f32 / 9.0 * std::f32::consts::TAU).sin_cos();
            positions.extend([c * radius, y, s * radius]);
            let flat = (1.0 - up * up).sqrt();
            normals.extend([c * flat, up, s * flat]);
            uvs.extend([i as f32 / 3.0, y / 2.0]);
        }
        first
    };
    let crown = [
        (2.0, 0.0, -1.0),
        (2.2, 1.7, -0.6),
        (3.4, 2.5, 0.1),
        (5.0, 2.1, 0.5),
        (6.6, 1.1, 0.8),
        (7.4, 0.0, 1.0),
    ];
    let trunk = [(-0.5, 0.24, 0.0), (2.6, 0.18, 0.0)];
    let crown: Vec<u32> = crown.map(|(y, r, up)| ring(y, r, up)).to_vec();
    let trunk: Vec<u32> = trunk.map(|(y, r, up)| ring(y, r, up)).to_vec();
    let mut sides = |rings: &[u32]| {
        let start = indices.len();
        for pair in rings.windows(2) {
            for i in 0..9 {
                let (a, b) = (pair[0] + i, pair[1] + i);
                indices.extend([a, b, b + 1, a, b + 1, a + 1]);
            }
        }
        (indices.len() - start) as u32
    };
    let groups = [(0, sides(&crown)), (1, sides(&trunk))];
    payload(positions, normals, uvs, indices, &groups)
}

/// Trees along the street's far sides, on the valley floor and the ridge.
fn trees(count: usize) -> Vec<[f32; 4]> {
    let mut state = 7u32;
    let mut next = || {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (state >> 8) as f32 / (1 << 24) as f32
    };
    let mut trees = Vec::new();
    while trees.len() < count {
        let (x, z, size) = (
            -330.0 + 700.0 * next(),
            -260.0 + 860.0 * next(),
            0.7 + next(),
        );
        // Off the street, the hall's surroundings, the farm and the way down.
        let clear = x.abs() > 27.0 && (x - FARM[0]).hypot(z - FARM[2]) > 26.0;
        let steep = (ground(x + 2.0, z) - ground(x - 2.0, z)).abs() > 3.0;
        if clear && !steep {
            trees.push([x, z, size, next() * 360.0]);
        }
    }
    trees
}

/// A square of soft noise about `base`, with lines every `lines` texels.
fn picture(base: [f32; 3], grain: f32, lines: usize, seed: u32) -> Vec<u8> {
    const SIDE: usize = PICTURE as usize;
    let mut state = seed;
    let mut next = || {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (state >> 8) as f32 / (1 << 24) as f32 - 0.5
    };
    let cells: Vec<f32> = (0..17 * 17).map(|_| next()).collect();
    let mut rgba = Vec::with_capacity(SIDE * SIDE * 4);
    for y in 0..SIDE {
        for x in 0..SIDE {
            let at = |i: usize, j: usize| cells[(j % 16) * 17 + i % 16];
            let step = SIDE / 16;
            let (i, j) = (x / step, y / step);
            let (u, v) = (
                (x % step) as f32 / step as f32,
                (y % step) as f32 / step as f32,
            );
            let soft = (at(i, j) * (1.0 - u) + at(i + 1, j) * u) * (1.0 - v)
                + (at(i, j + 1) * (1.0 - u) + at(i + 1, j + 1) * u) * v;
            let line = lines > 0 && (x % lines == 0 || y % lines == 0);
            let shade = (1.0 + grain * (soft * 1.4 + next() * 0.6)) * if line { 0.72 } else { 1.0 };
            for channel in base {
                rgba.push(encoded(channel * shade));
            }
            rgba.push(255);
        }
    }
    rgba
}

const PICTURE: u32 = 128;

fn encoded(linear: f32) -> u8 {
    let l = linear.clamp(0.0, 1.0);
    let value = if l <= 0.003_130_8 {
        l * 12.92
    } else {
        1.055 * l.powf(1.0 / 2.4) - 0.055
    };
    (value * 255.0).round() as u8
}

/// The time of day, which nothing in a run changes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hour {
    Day,
    Night,
}

/// The way the sun's (or the moon's) light travels.
pub const SUN: [f32; 3] = [0.505, -0.766, 0.397];

/// How a product lights the valley: what it asks of the Engine.
#[derive(Clone, Copy, Debug)]
pub struct Lighting {
    pub hour: Hour,
    /// How far the sun's shadow reaches, and a cascade's texels a side.
    pub sun_range: f32,
    pub sun_texels: u32,
    pub sun_soft: bool,
    /// Half the side of the square the sky's shadow covers; 0 without one.
    pub sky_range: f32,
    pub sky_texels: u32,
    /// The probe volume about the camera; none with a spacing of 0.
    pub probe_extent: [f32; 3],
    pub probe_spacing: f32,
    pub probe_bounces: u32,
    /// Where the probe volume stands, if it does not follow the camera.
    pub probe_anchor: Option<[f32; 3]>,
    /// The world's origin the volume is told of: metres the probes stand
    /// aside against the scene.
    pub probe_origin: [i64; 3],
    /// The deliberate fill every surface takes, sheltered or not.
    pub fill: f32,
    pub lamp_texels: u32,
    /// How many trees stand in the valley.
    pub trees: usize,
}

const SKY: u64 = 1;
/// What the product moves to move the sky's shadow.
const SKY_PLACE: u64 = 4;
const FILL: u64 = 2;
const SUN_LIGHT: u64 = 3;
const FIRST_LAMP: u64 = 100;
const HATCH_NODE: u64 = 10;
const CART: u64 = 11;
const FIRST_NODE: u64 = 1000;

/// The camera steps a product recentres its probe volume and its sky by.
const FOLLOW: f32 = 8.0;

impl Lighting {
    fn requested(texels: u32, soft: bool) -> (LightShadowIntent, LightShadowSettings) {
        let shadow = LightShadowSettings {
            resolution: texels,
            priority: 0,
            soft,
            ..Default::default()
        };
        (LightShadowIntent::Requested, shadow)
    }

    fn sky_light(&self) -> LightDescriptor {
        let (shadow_intent, shadow) = Self::requested(self.sky_texels, false);
        LightDescriptor::Ambient {
            // Its shadow is what shelters the sky's own light.
            color: [0.0; 3],
            intensity: 0.0,
            enabled: self.sky_range > 0.0,
            range: Some(self.sky_range.max(1.0)),
            shadow_intent,
            shadow,
        }
    }

    /// The sun, or the moon, `turned` degrees on about the vertical.
    fn sun(&self, turned: f32) -> LightDescriptor {
        let night = self.hour == Hour::Night;
        let (shadow_intent, shadow) = Self::requested(self.sun_texels, self.sun_soft);
        let (s, c) = turned.to_radians().sin_cos();
        LightDescriptor::Directional {
            color: if night {
                [0.55, 0.70, 1.0]
            } else {
                [1.0, 0.93, 0.82]
            },
            intensity: if night { 0.35 } else { 4.2 },
            enabled: true,
            direction: [SUN[0] * c - SUN[2] * s, SUN[1], SUN[0] * s + SUN[2] * c],
            range: Some(self.sun_range),
            shadow_intent,
            shadow,
        }
    }

    pub fn turn_sun(&self, turned: f32) -> RenderDiff {
        RenderDiff::UpdateLight {
            handle: RenderHandle::new(SUN_LIGHT),
            light: self.sun(turned),
        }
    }

    fn lights(&self) -> Vec<RenderDiff> {
        let create = |handle, light| RenderDiff::CreateLight {
            handle: RenderHandle::new(handle),
            parent: (handle == SKY).then_some(RenderHandle::new(SKY_PLACE)),
            light,
        };
        let night = self.hour == Hour::Night;
        let mut ops = vec![
            crate::support::group(SKY_PLACE, None, transform([0.0; 3], 0.0, [1.0; 3])),
            create(SKY, self.sky_light()),
            create(
                FILL,
                LightDescriptor::Ambient {
                    color: [0.8, 0.9, 1.0],
                    intensity: self.fill,
                    enabled: self.fill > 0.0,
                    range: None,
                    shadow_intent: LightShadowIntent::Disabled,
                    shadow: Default::default(),
                },
            ),
            create(SUN_LIGHT, self.sun(0.0)),
        ];
        let (shadow_intent, shadow) = Self::requested(self.lamp_texels, false);
        for ((origin, toward), handle) in houses().into_iter().zip(FIRST_LAMP..) {
            ops.push(create(
                handle,
                LightDescriptor::Point {
                    color: [1.0, 0.62, 0.28],
                    intensity: if night { 9.0 } else { 3.0 },
                    enabled: true,
                    position: [origin[0] + LAMP[0] * toward, LAMP[1], origin[2] + LAMP[2]],
                    range: Some(14.0),
                    decay: 2.0,
                    shadow_intent,
                    shadow,
                },
            ));
        }
        ops
    }

    /// What the product moves with the camera at `eye`: its sky's square and
    /// its probe volume, in steps.
    pub fn follow(&self, eye: [f64; 3]) -> (Vec<RenderDiff>, [i32; 3]) {
        let step = eye.map(|part| (part as f32 / FOLLOW).round());
        let at = step.map(|part| part * FOLLOW);
        let mut ops = vec![RenderDiff::Update {
            handle: RenderHandle::new(SKY_PLACE),
            transform: Some(transform(at, 0.0, [1.0; 3])),
            material: None,
            visible: None,
            metadata: None,
        }];
        ops.push(self.volume(self.probe_anchor.unwrap_or(at)));
        (ops, step.map(|part| part as i32))
    }

    fn volume(&self, center: [f32; 3]) -> RenderDiff {
        RenderDiff::Environment(EnvironmentOp::SetIndirectLight {
            indirect_light: (self.probe_spacing > 0.0).then_some(IndirectLightDescriptor {
                center,
                extent: self.probe_extent,
                spacing: self.probe_spacing,
                bounces: self.probe_bounces,
                // The ambient light is the deliberate fill and stays.
                ambient: IndirectAmbient::Floor,
                origin: self.probe_origin,
            }),
        })
    }
}

/// The hatch over the left bay shut, or gone.
pub fn set_hatch(open: bool) -> RenderDiff {
    RenderDiff::Update {
        handle: RenderHandle::new(HATCH_NODE),
        transform: None,
        material: None,
        visible: Some(!open),
        metadata: None,
    }
}

const SKY_LIGHT: f32 = 0.45;

/// The sky's light, a hair off its level each `turn`: the probe volume bakes
/// every brick again against what it holds.
pub fn sky_light(turn: u32) -> RenderDiff {
    let intensity = SKY_LIGHT * (1.0 + 1e-5 * (turn % 2) as f32);
    RenderDiff::Environment(EnvironmentOp::SetSkyLight {
        sky_light: Some(SkyLightDescriptor { intensity }),
    })
}

/// The cart on the street, `z` metres from the hall.
pub fn set_cart(z: f32) -> RenderDiff {
    RenderDiff::Update {
        handle: RenderHandle::new(CART),
        transform: Some(transform([3.0, 0.0, z], 0.0, [1.0; 3])),
        material: None,
        visible: Some(true),
        metadata: None,
    }
}

/// The scene, its hatch shut, under `lighting`.
pub fn dress(resources: &mut Resources, lighting: &Lighting) -> Vec<RenderDiff> {
    let mut ops = Vec::new();
    let mut paint = |name: &str, picture: Vec<u8>, roughness: f32| {
        let texture = resources.filtered_texture(
            &format!("texture/{name}"),
            [PICTURE; 2],
            &picture,
            TextureFilter::Linear,
            TextureWrap::Repeat,
        );
        let mut material = crate::support::material(
            &format!("material/{name}"),
            [1.0; 4],
            Some(texture.id.as_str()),
        );
        material.roughness = roughness;
        ops.push(RenderDiff::DefineTexture { texture });
        ops.push(RenderDiff::DefineMaterial { material });
    };
    for (cover, name, base) in COVERS {
        let (grain, lines) = match cover {
            Cover::Plaster | Cover::Red => (0.10, 0),
            Cover::Tiles => (0.12, 32),
            Cover::Roof => (0.25, 16),
            Cover::Wood => (0.30, 21),
        };
        paint(
            name,
            picture(base, grain, lines, cover as u32 + 11),
            if cover == Cover::Tiles { 0.7 } else { 0.95 },
        );
    }
    paint("grass", picture([0.17, 0.23, 0.08], 0.5, 0, 31), 1.0);
    paint("rock", picture([0.32, 0.27, 0.22], 0.5, 0, 32), 1.0);
    paint("leaves", picture([0.10, 0.17, 0.05], 0.6, 0, 33), 1.0);

    ops.push(define_blocks("mesh/hall", &hall()));
    ops.push(define_blocks("mesh/hatch", &hatch()));
    ops.push(define_blocks("mesh/house-east", &house(1.0)));
    ops.push(define_blocks("mesh/house-west", &house(-1.0)));
    let leaf = ["material/leaves", "material/wood"].map(str::to_owned);
    ops.push(define_mesh("mesh/tree", tree(), leaf.into_iter()));
    let place = |handle, asset: &str, at: [f32; 3], yaw, scale| {
        crate::support::instance(handle, None, asset, transform(at, yaw, [scale; 3]))
    };
    let cart = block([-1.0, 0.0, -1.6], [1.0, 1.8, 1.6], Cover::Wood);
    ops.push(define_blocks("mesh/cart", &[cart]));
    ops.push(place(CART, "mesh/cart", [3.0, 0.0, 40.0], 0.0, 1.0));
    ops.push(RenderDiff::Update {
        handle: RenderHandle::new(CART),
        transform: None,
        material: None,
        visible: Some(false),
        metadata: None,
    });
    ops.push(place(HATCH_NODE, "mesh/hatch", [0.0; 3], 0.0, 1.0));
    let mut handle = FIRST_NODE;
    let mut next = || {
        handle += 1;
        handle
    };
    ops.push(place(next(), "mesh/hall", [0.0; 3], 0.0, 1.0));
    for (origin, toward) in houses() {
        let asset = ["mesh/house-west", "mesh/house-east"][usize::from(toward > 0.0)];
        ops.push(place(next(), asset, origin, 0.0, 1.0));
    }
    for [x, z, size, yaw] in trees(lighting.trees) {
        ops.push(place(next(), "mesh/tree", [x, ground(x, z), z], yaw, size));
    }
    for (asset, mesh) in ground_tiles() {
        let slots: Vec<String> = mesh
            .groups
            .iter()
            .map(|group| ["material/grass", "material/rock"][group.material_slot as usize])
            .map(str::to_owned)
            .collect();
        let mut mesh = mesh;
        for (group, slot) in mesh.groups.iter_mut().zip(0..) {
            group.material_slot = slot;
        }
        ops.push(define_mesh(&asset, mesh, slots.into_iter()));
        ops.push(place(next(), &asset, [0.0; 3], 0.0, 1.0));
    }
    ops.extend(sky(resources, lighting.hour));
    ops.extend(lighting.lights());
    ops
}

/// A clear sky, bright toward the sun, and its light.
fn sky(resources: &mut Resources, hour: Hour) -> Vec<RenderDiff> {
    const SIZE: [u32; 2] = [512, 256];
    let level = match hour {
        Hour::Day => 1.0,
        Hour::Night => 0.05,
    };
    let toward = SUN.map(|part| -part);
    let mut rgba = Vec::with_capacity((SIZE[0] * SIZE[1] * 4) as usize);
    for y in 0..SIZE[1] {
        for x in 0..SIZE[0] {
            let up = (0.5 - (y as f32 + 0.5) / SIZE[1] as f32) * std::f32::consts::PI;
            let turn = (x as f32 + 0.5) / SIZE[0] as f32 * std::f32::consts::TAU;
            let d = [turn.sin() * up.cos(), up.sin(), -turn.cos() * up.cos()];
            let toward_sun: f32 = (0..3).map(|axis| d[axis] * toward[axis]).sum();
            let glow = 0.25 * toward_sun.max(0.0).powi(6);
            let high = smoothstep(-0.02, 0.6, d[1]);
            let sky = [
                0.62 + (0.20 - 0.62) * high + glow,
                0.70 + (0.38 - 0.70) * high + glow * 0.9,
                0.80 + (0.78 - 0.80) * high + glow * 0.7,
            ];
            let ground = [0.16, 0.17, 0.12];
            let above = smoothstep(-0.03, 0.0, d[1]);
            for channel in 0..3 {
                let value = ground[channel] + (sky[channel] - ground[channel]) * above;
                rgba.push(encoded(value * level));
            }
            rgba.push(255);
        }
    }
    let texture = resources.filtered_texture(
        "texture/sky",
        SIZE,
        &rgba,
        TextureFilter::Linear,
        TextureWrap::Repeat,
    );
    let background = SkyBackgroundDescriptor {
        texture: texture.id.clone(),
        blend: None,
    };
    let mut ops = vec![RenderDiff::DefineTexture { texture }];
    ops.extend(
        [
            EnvironmentOp::SetSkyBackground {
                background: Some(background),
            },
            EnvironmentOp::SetSkyLight {
                sky_light: Some(SkyLightDescriptor {
                    intensity: SKY_LIGHT,
                }),
            },
            // The picture is the scene's light itself, sRGB encoded.
            EnvironmentOp::SetToneMapping {
                tone_mapping: ToneMappingDescriptor::NONE,
            },
        ]
        .map(RenderDiff::Environment),
    );
    ops
}
