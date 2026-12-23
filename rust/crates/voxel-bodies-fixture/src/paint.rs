//! The base colour pictures, painted here so nothing is read from disk:
//! [`TEXELS_PER_CELL`] texels a cell, sRGB, every cell bevelled so a voxel's
//! size reads off any face.
//!
//! A voxel face's tile coordinate runs from right to left for someone facing
//! it (`svc-mesh` `texture_mapping.rs`), so each picture is stored mirrored
//! and its letters read the right way round in the room.

use crate::staging::SUN;

/// Texels along one cell's edge.
pub const TEXELS_PER_CELL: u32 = 16;

/// A tiling picture. Its tile spans whole cells of the body it is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Pattern {
    Concrete,
    Aggregate,
    Iron,
    /// The wall's directional picture, one bay between two ribs: a stencilled
    /// arrow that points up and a number that reads left to right.
    Bay,
    Insulation,
    Hull,
    Rib,
    Floor,
    Ceiling,
    Lamp,
    Stripe,
    /// One whole door face.
    Door,
    Bright,
    Hazard,
    /// One whole face of the moving service panel.
    Panel,
    Charred,
    Sooted,
    Singed,
}

/// Every pattern.
pub const PATTERNS: [Pattern; 18] = [
    Pattern::Concrete,
    Pattern::Aggregate,
    Pattern::Iron,
    Pattern::Bay,
    Pattern::Insulation,
    Pattern::Hull,
    Pattern::Rib,
    Pattern::Floor,
    Pattern::Ceiling,
    Pattern::Lamp,
    Pattern::Stripe,
    Pattern::Door,
    Pattern::Bright,
    Pattern::Hazard,
    Pattern::Panel,
    Pattern::Charred,
    Pattern::Sooted,
    Pattern::Singed,
];

/// A painted tile, row by row from its top, each row from the right of the
/// face it goes on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

type Rgb = [f64; 3];

const OLIVE: Rgb = [126.0, 138.0, 70.0];
const CREAM: Rgb = [222.0, 214.0, 188.0];

impl Pattern {
    pub fn name(self) -> &'static str {
        match self {
            Self::Concrete => "concrete",
            Self::Aggregate => "aggregate",
            Self::Iron => "iron",
            Self::Bay => "bay",
            Self::Insulation => "insulation",
            Self::Hull => "hull",
            Self::Rib => "rib",
            Self::Floor => "floor",
            Self::Ceiling => "ceiling",
            Self::Lamp => "lamp",
            Self::Stripe => "stripe",
            Self::Door => "door",
            Self::Bright => "bright",
            Self::Hazard => "hazard",
            Self::Panel => "panel",
            Self::Charred => "charred",
            Self::Sooted => "sooted",
            Self::Singed => "singed",
        }
    }

    /// The cells one tile spans, across and down a face.
    pub fn cells(self) -> [u32; 2] {
        match self {
            Self::Bay => [8, 24],
            Self::Concrete | Self::Sooted => [10, 24],
            Self::Door => [16, 20],
            Self::Panel => [10, 10],
            Self::Lamp => [1, 1],
            _ => [8, 8],
        }
    }

    /// Where a tile starts on a side face: the height, in the body's cells,
    /// of its top edge.
    pub fn top(self) -> u32 {
        match self {
            Self::Bay => 26,
            _ => self.cells()[1],
        }
    }

    pub fn paint(self) -> Picture {
        let [across, down] = self.cells();
        let (width, height) = (across * TEXELS_PER_CELL, down * TEXELS_PER_CELL);
        let mut rgba = Vec::with_capacity((width * height * 4) as usize);
        for y in 0..height {
            for x in 0..width {
                let texel = Texel::new(self, width - 1 - x, y);
                let colour = self.colour(&texel);
                rgba.extend(colour.map(|channel| channel.clamp(0.0, 255.0) as u8));
                rgba.push(255);
            }
        }
        Picture {
            width,
            height,
            rgba,
        }
    }

    fn colour(self, at: &Texel) -> Rgb {
        let [u, v] = at.uv;
        let [across, down] = self.cells().map(f64::from);
        // From the tile's nearest edge, in cells.
        let edge = u.min(across - u).min(v).min(down - v);
        match self {
            Self::Concrete => {
                let seam = v % 8.0 < 0.14;
                let base = at.shade([158.0, 155.0, 147.0], 0.07, 0.05);
                let base = if seam { times(base, 0.62) } else { base };
                stencil(base, [70.0, 74.0, 80.0], "A4", u, v, [2.6, 3.4], 0.42)
            }
            Self::Aggregate => {
                let stone = at.speckle(3);
                let base = if stone > 0.72 {
                    [150.0, 128.0, 106.0]
                } else if stone > 0.55 {
                    [232.0, 220.0, 196.0]
                } else {
                    [206.0, 186.0, 156.0]
                };
                at.shade(base, 0.10, 0.06)
            }
            Self::Iron => {
                let ridge = if (u * 2.0).fract() < 0.3 { 0.72 } else { 1.0 };
                times(at.shade([122.0, 74.0, 56.0], 0.12, 0.08), ridge)
            }
            Self::Bay => {
                // Kick stripe low, cream band at the waist, seams about it.
                let mut base = at.shade(OLIVE, 0.045, 0.03);
                if (13.0..13.9).contains(&v) {
                    base = at.shade(CREAM, 0.03, 0.03);
                } else if (14.1..14.4).contains(&v) {
                    base = at.shade([196.0, 92.0, 36.0], 0.03, 0.03);
                }
                let seam = v % 12.0 < 0.12 || edge < 0.1;
                let rivet = near([u, v], [1.6, 6.4], [0.9, 11.4], 0.16)
                    || near([u, v], [1.6, 6.4], [15.2, 22.4], 0.16);
                if seam || rivet {
                    base = times(base, 0.5);
                }
                let base = arrow(base, CREAM, [u, v], [4.0, 5.4], 1.35);
                stencil(base, CREAM, "07", u, v, [2.2, 8.0], 0.34)
            }
            Self::Insulation => {
                let pore = at.speckle(2);
                let base = if pore > 0.8 {
                    [176.0, 104.0, 34.0]
                } else {
                    [232.0, 158.0, 58.0]
                };
                at.shade(base, 0.09, 0.07)
            }
            Self::Hull => {
                let bolt = near([u, v], [1.0, 5.0], [1.0, 5.0], 0.2);
                let seam = u % 4.0 < 0.1 || v % 4.0 < 0.1;
                let base = at.shade([62.0, 72.0, 90.0], 0.06, 0.04);
                times(base, if seam || bolt { 0.55 } else { 1.0 })
            }
            Self::Rib => at.shade([60.0, 60.0, 68.0], 0.08, 0.05),
            Self::Floor => {
                let line = edge < 0.16;
                let tread = ((u * 2.0).floor() + (v * 2.0).floor()) % 2.0 == 0.0
                    && (u * 2.0).fract() > 0.3
                    && (v * 2.0).fract() > 0.3;
                let base = at.shade([34.0, 78.0, 176.0], 0.05, 0.03);
                if line {
                    at.shade([20.0, 36.0, 84.0], 0.04, 0.03)
                } else {
                    times(base, if tread { 1.13 } else { 1.0 })
                }
            }
            Self::Ceiling => {
                let base = at.shade([128.0, 130.0, 118.0], 0.05, 0.03);
                times(base, if edge < 0.1 { 0.5 } else { 1.0 })
            }
            Self::Lamp => [255.0, 236.0, 206.0],
            Self::Stripe => {
                let dark = (u + v).rem_euclid(4.0) < 2.0;
                let base = if dark { [214.0, 84.0, 30.0] } else { CREAM };
                at.shade(base, 0.05, 0.04)
            }
            Self::Door => {
                let mut base = at.shade([148.0, 156.0, 168.0], 0.035, 0.03);
                let frame = edge < 1.0;
                let brace = (v - 10.0).abs() < 0.12 || edge < 0.1 || (edge - 1.0).abs() < 0.08;
                if frame {
                    base = times(base, 0.72);
                }
                if brace {
                    base = times(base, 0.5);
                }
                if (15.0..17.0).contains(&v) && !frame {
                    let dark = (u + v).rem_euclid(3.0) < 1.5;
                    base = if dark {
                        at.shade([40.0, 40.0, 44.0], 0.04, 0.03)
                    } else {
                        at.shade([232.0, 176.0, 32.0], 0.04, 0.03)
                    };
                }
                let base = arrow(base, [232.0, 176.0, 32.0], [u, v], [12.4, 5.4], 1.5);
                stencil(base, [34.0, 38.0, 46.0], "B7", u, v, [3.0, 3.6], 0.56)
            }
            Self::Bright => {
                let brushed = 1.0 + 0.05 * (v * 25.0).sin();
                times(at.shade([204.0, 212.0, 220.0], 0.05, 0.03), brushed)
            }
            Self::Hazard => {
                let dark = (u + v).rem_euclid(4.0) < 2.0;
                let base = if dark {
                    [38.0, 38.0, 42.0]
                } else {
                    [236.0, 178.0, 30.0]
                };
                at.shade(base, 0.05, 0.03)
            }
            Self::Panel => {
                let mut base = at.shade([188.0, 60.0, 34.0], 0.03, 0.03);
                if edge < 1.0 {
                    let dark = (u + v).rem_euclid(2.0) < 1.0;
                    base = if dark { [40.0, 40.0, 44.0] } else { CREAM };
                } else if (u % 3.0 - 1.0).abs() < 0.06 || (v % 3.0 - 1.0).abs() < 0.06 {
                    base = times(base, 0.7);
                }
                let base = arrow(base, CREAM, [u, v], [2.9, 3.4], 1.2);
                stencil(base, CREAM, "R2", u, v, [4.4, 4.6], 0.42)
            }
            Self::Charred => at.shade([30.0, 26.0, 24.0], 0.22, 0.12),
            Self::Sooted => at.shade([74.0, 69.0, 64.0], 0.16, 0.10),
            Self::Singed => at.shade([82.0, 72.0, 82.0], 0.14, 0.08),
        }
    }
}

/// The sky past the window: a low sun in haze over a works' skyline, all
/// round, in the renderer's panorama layout (+x at the middle, +z three
/// quarters along). Rows run down and columns are not mirrored.
pub fn sky() -> Picture {
    let (width, height) = (2048, 1024);
    let sun = SUN.map(|part| -part);
    let length = sun.iter().map(|part| part * part).sum::<f64>().sqrt();
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        let up = (0.5 - (f64::from(y) + 0.5) / f64::from(height)) * std::f64::consts::PI;
        for x in 0..width {
            let turn = ((f64::from(x) + 0.5) / f64::from(width) - 0.5) * std::f64::consts::TAU;
            let along = [up.cos() * turn.cos(), up.sin(), up.cos() * turn.sin()];
            let facing = (0..3).map(|axis| along[axis] * sun[axis]).sum::<f64>() / length;
            let away = facing.clamp(-1.0, 1.0).acos();
            let high = (up / 0.9).clamp(0.0, 1.0).powf(0.6);
            let mut colour = blend([232.0, 138.0, 74.0], [58.0, 74.0, 122.0], high);
            // Long thin clouds, lit from below.
            let band = (up * 46.0 + 1.6 * (turn * 5.0).sin() + (turn * 13.0).sin()).sin();
            colour = blend(
                colour,
                [246.0, 172.0, 112.0],
                0.35 * band.max(0.0) * (1.0 - high),
            );
            colour = blend(colour, [255.0, 214.0, 150.0], (-away * 5.0).exp());
            if away < 0.05 {
                colour = [255.0, 246.0, 222.0];
            }
            for (towers, share, tint) in [
                (150.0, 0.075, [186.0, 106.0, 72.0]),
                (80.0, 0.035, [104.0, 66.0, 62.0]),
            ] {
                let tower = ((turn + std::f64::consts::PI) / std::f64::consts::TAU * towers) as u32;
                let roof = share * (0.35 + 0.65 * noise([tower, 7], towers as u32));
                if up < roof {
                    colour = tint;
                }
            }
            // The yard below, lost in dust toward the horizon.
            if up < 0.0 {
                colour = blend(
                    [172.0, 106.0, 76.0],
                    [66.0, 50.0, 54.0],
                    (-up / 0.35).min(1.0),
                );
            }
            rgba.extend(colour.map(|channel| channel.clamp(0.0, 255.0) as u8));
            rgba.push(255);
        }
    }
    Picture {
        width,
        height,
        rgba,
    }
}

fn blend(from: Rgb, to: Rgb, share: f64) -> Rgb {
    std::array::from_fn(|channel| from[channel] + (to[channel] - from[channel]) * share)
}

struct Texel {
    /// Across and down the tile, in cells.
    uv: [f64; 2],
    cell: [u32; 2],
    texel: [u32; 2],
    seed: u32,
}

impl Texel {
    fn new(pattern: Pattern, x: u32, y: u32) -> Self {
        let scale = f64::from(TEXELS_PER_CELL);
        Self {
            uv: [(f64::from(x) + 0.5) / scale, (f64::from(y) + 0.5) / scale],
            cell: [x / TEXELS_PER_CELL, y / TEXELS_PER_CELL],
            texel: [x, y],
            seed: pattern as u32,
        }
    }

    /// `base` varied by `cells` from cell to cell and `grain` from texel to
    /// texel, with a lit upper left bevel and a dark lower right one.
    fn shade(&self, base: Rgb, cells: f64, grain: f64) -> Rgb {
        let inside = self.texel.map(|texel| texel % TEXELS_PER_CELL);
        let bevel = if inside.contains(&(TEXELS_PER_CELL - 1)) {
            0.84
        } else if inside.contains(&0) {
            1.09
        } else {
            1.0
        };
        let cell = 1.0 + cells * (2.0 * noise(self.cell, self.seed) - 1.0);
        let grain = 1.0 + grain * (2.0 * noise(self.texel, self.seed + 100) - 1.0);
        times(base, bevel * cell * grain)
    }

    /// One value a block of `texels` × `texels`, 0 to 1.
    fn speckle(&self, texels: u32) -> f64 {
        noise(self.texel.map(|texel| texel / texels), self.seed + 200)
    }
}

fn times(colour: Rgb, by: f64) -> Rgb {
    colour.map(|channel| channel * by)
}

/// Whether `at` is within `radius` of a point whose x is one of `xs` and y
/// one of `ys`.
fn near(at: [f64; 2], xs: [f64; 2], ys: [f64; 2], radius: f64) -> bool {
    xs.iter()
        .any(|x| ys.iter().any(|y| (at[0] - x).hypot(at[1] - y) < radius))
}

/// An arrow pointing up the picture, `size` cells from its middle to its tip.
fn arrow(base: Rgb, ink: Rgb, at: [f64; 2], centre: [f64; 2], size: f64) -> Rgb {
    let (x, y) = ((at[0] - centre[0]) / size, (at[1] - centre[1]) / size);
    let head = (-1.0..0.0).contains(&y) && x.abs() < y + 1.0;
    let shaft = (0.0..1.0).contains(&y) && x.abs() < 0.36;
    if head || shaft {
        ink
    } else {
        base
    }
}

/// `text` in 5 × 7 dots of `dot` cells each, its top left at `origin`.
fn stencil(base: Rgb, ink: Rgb, text: &str, u: f64, v: f64, origin: [f64; 2], dot: f64) -> Rgb {
    let (column, row) = ((u - origin[0]) / dot, (v - origin[1]) / dot);
    if column < 0.0 || !(0.0..7.0).contains(&row) {
        return base;
    }
    let (letter, column) = (column as usize / 6, column as usize % 6);
    let Some(letter) = text.chars().nth(letter) else {
        return base;
    };
    if column < 5 && glyph(letter)[row as usize].as_bytes()[column] == b'#' {
        ink
    } else {
        base
    }
}

/// The few letters the pictures use: none reads the same mirrored.
fn glyph(letter: char) -> [&'static str; 7] {
    match letter {
        '0' => [
            ".###.", "#...#", "#..##", "#.#.#", "##..#", "#...#", ".###.",
        ],
        '2' => [
            ".###.", "#...#", "....#", "...#.", "..#..", ".#...", "#####",
        ],
        '4' => [
            "...#.", "..##.", ".#.#.", "#..#.", "#####", "...#.", "...#.",
        ],
        '7' => [
            "#####", "....#", "...#.", "..#..", ".#...", ".#...", ".#...",
        ],
        'A' => [
            ".###.", "#...#", "#...#", "#####", "#...#", "#...#", "#...#",
        ],
        'B' => [
            "####.", "#...#", "#...#", "####.", "#...#", "#...#", "####.",
        ],
        'R' => [
            "####.", "#...#", "#...#", "####.", "#.#..", "#..#.", "#...#",
        ],
        _ => ["....."; 7],
    }
}

/// A repeatable value from 0 to 1 for a pair and a seed.
fn noise([x, y]: [u32; 2], seed: u32) -> f64 {
    let mixed = x
        .wrapping_mul(0x9e37_79b1)
        .wrapping_add(y.wrapping_mul(0x85eb_ca77))
        .wrapping_add(seed.wrapping_mul(0xc2b2_ae3d));
    let mixed = (mixed ^ (mixed >> 15)).wrapping_mul(0x2c1b_3c6d);
    let mixed = (mixed ^ (mixed >> 12)).wrapping_mul(0x297a_2d39);
    f64::from(mixed ^ (mixed >> 15)) / f64::from(u32::MAX)
}
