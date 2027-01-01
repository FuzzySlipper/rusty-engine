//! A land to try the weather on: a plain by a sea in the west, a ridge across
//! the wind with one pass in it, a valley behind it and hills beyond.
#![allow(dead_code)]

use svc_weather::{Brings, Front, Land, Point};

/// Smooth from 0 at `from` to 1 at `to`.
fn smooth(from: f64, to: f64, at: f64) -> f64 {
    let t = ((at - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The land on square cells, `side` of them about the world's zero.
pub fn land(side: usize, cell: f64) -> Land {
    let corner = [-(side as f64) * cell / 2.0; 2];
    let at = |own: usize, part: f64| corner[0] + (own as f64 + 0.5 + part) * cell;
    let height = (0..side * side)
        .map(|index| {
            let (x, z) = (index % side, index / side);
            let sum: f64 = [(-0.25, -0.25), (0.25, -0.25), (-0.25, 0.25), (0.25, 0.25)]
                .iter()
                .map(|&(i, j)| height(at(x, i), at(z, j)).max(0.0))
                .sum();
            (sum / 4.0) as f32
        })
        .collect();
    Land {
        corner,
        cell,
        size: [side; 2],
        height,
    }
}

/// A day of rain in one disc 24 km across, which comes over the ridge from the
/// west at noon.
pub fn rain_front() -> Front {
    let brings = Brings {
        cover: 0.95,
        kind: 1.6,
        base: 1000.0,
        top: 5500.0,
        darkness: 0.6,
        high: 0.5,
        rain: 5.0,
        gust: 7.0,
        warmth: -4.0,
        ..Brings::default()
    };
    passing(
        brings,
        12_000.0,
        -6.0,
        36,
        [-29_500.0, -1500.0],
        [1500.0, 45.0],
    )
}

/// A front that goes straight on, growing for a fifth of its life and fading
/// for its last third.
pub fn passing(
    brings: Brings,
    radius: f64,
    born: f64,
    hours: usize,
    from: [f64; 2],
    each_hour: [f64; 2],
) -> Front {
    let points = (0..=hours).map(|hour| {
        let age = hour as f64 / hours as f64;
        Point {
            at: [0, 1].map(|axis| from[axis] + each_hour[axis] * hour as f64),
            strength: smooth(0.0, 0.2, age) * (1.0 - smooth(0.7, 1.0, age)),
        }
    });
    Front {
        brings,
        radius,
        core: 0.6,
        born,
        step: 1.0,
        points: points.collect(),
    }
}

fn hash(x: i64, z: i64, salt: u64) -> f64 {
    let mut h = (x as u64)
        .wrapping_mul(0x9E37_79B1_85EB_CA87)
        .wrapping_add((z as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F))
        ^ salt.wrapping_mul(0x1656_67B1_9E37_79F9);
    h ^= h >> 31;
    h = h.wrapping_mul(0x9FB2_1C65_1E98_DF25);
    h ^= h >> 28;
    (h >> 11) as f64 / (1u64 << 53) as f64
}

/// Smooth noise, -1 to 1.
pub fn noise(x: f64, z: f64, salt: u64) -> f64 {
    let (ix, iz) = (x.floor(), z.floor());
    let (u, v) = (smooth(0.0, 1.0, x - ix), smooth(0.0, 1.0, z - iz));
    let at = |i: i64, j: i64| hash(ix as i64 + i, iz as i64 + j, salt);
    let near = at(0, 0) + (at(1, 0) - at(0, 0)) * u;
    let far = at(0, 1) + (at(1, 1) - at(0, 1)) * u;
    2.0 * (near + (far - near) * v) - 1.0
}

fn rolling(x: f64, z: f64, salt: u64, octaves: u32) -> f64 {
    let (mut sum, mut size, mut weight) = (0.0, 1.0, 0.5);
    for octave in 0..octaves {
        sum += noise(x * size, z * size, salt + u64::from(octave)) * weight;
        size *= 2.1;
        weight *= 0.5;
    }
    sum
}

fn bump(distance: f64, width: f64) -> f64 {
    (-(distance / width).powi(2)).exp()
}

/// The ridge's line: its x at a z.
pub fn ridge(z: f64) -> f64 {
    4000.0 + 1500.0 * (z / 9000.0).sin()
}

/// The river's line down the valley: its x at a z.
pub fn river(z: f64) -> f64 {
    14_500.0 + 1100.0 * (z / 7000.0 + 1.0).sin()
}

/// The z of the pass through the ridge.
pub const PASS: f64 = 7000.0;

/// The ground's height, sea level 0.
pub fn height(x: f64, z: f64) -> f64 {
    let along = 1.0 - smooth(20_000.0, 32_000.0, z.abs());
    let crest = 1250.0
        * along
        * (1.0 + 0.25 * noise(z / 5000.0, 0.0, 11))
        * (1.0 - 0.6 * bump(z - PASS, 1700.0));
    let range = crest * bump(x - ridge(z), 2900.0);
    let hills = 620.0
        * along
        * (1.0 + 0.4 * noise(z / 4000.0, 3.0, 12))
        * bump(x - 23_500.0 - 1200.0 * (z / 11_000.0).cos(), 2600.0);
    // The valley falls gently to the south and is closed at its north end.
    let valley = (150.0 - 0.0035 * z) * smooth(7000.0, 11_000.0, x) * along;
    let cut = -70.0 * bump(x - river(z), 700.0) * along;
    let plain = 60.0 + 25.0 * rolling(x / 9000.0, z / 9000.0, 1, 2);
    let relief = range + hills;
    let rough = (18.0 + 0.24 * relief) * rolling(x / 2300.0, z / 2300.0, 5, 5);
    let sea = smooth(-62_000.0, -50_000.0, x);
    (plain + valley + cut + relief + rough) * sea - 60.0 * (1.0 - sea)
}

/// So many fronts within so many metres, drawn anew each time from one seed:
/// short ways in many pieces, as a library gives them that bends them round
/// land.
pub fn lent(count: usize, within: f64) -> Vec<Front> {
    let mut draw = 0x9E37_79B9_7F4A_7C15u64;
    let mut next = || {
        draw ^= draw << 13;
        draw ^= draw >> 7;
        draw ^= draw << 17;
        (draw >> 11) as f64 / (1u64 << 53) as f64
    };
    (0..count)
        .map(|_| {
            let from = [next(), next()].map(|along| (along - 0.5) * 2.0 * within);
            let born = next() * 60.0 - 44.0;
            let turn = next() * std::f64::consts::TAU;
            let points = (0..=256).map(|own| {
                let along = f64::from(own) / 256.0;
                let far = along * 22_000.0;
                let bend = (along * 3.0).sin() * 2000.0;
                Point {
                    at: [
                        from[0] + far * turn.cos() - bend * turn.sin(),
                        from[1] + far * turn.sin() + bend * turn.cos(),
                    ],
                    strength: smooth(0.0, 0.2, along) * smooth(1.0, 0.7, along),
                }
            });
            Front {
                brings: rain_front().brings,
                radius: 1500.0 + next() * 700.0,
                core: 0.5,
                born,
                step: 28.0 / 256.0,
                points: points.collect(),
            }
        })
        .collect()
}
