//! The pictures of the shapes particles have without a sprite of their own
//! (`ParticleShape`): drawn here once a process, before a world's first
//! particles come (`effects/maker.rs`), as frames side by side, of which each
//! particle shows one, or all in turn where they play.

use std::sync::OnceLock;

use render_presentation::{ParticleShape, ParticleSpriteRef};

use crate::resources::DecodedImage;

/// A frame's side in pixels.
const SIDE: usize = 128;

pub(super) fn frames(shape: ParticleShape) -> u16 {
    if shape.plays() {
        8
    } else {
        4
    }
}

/// `shape` as the sprite it is drawn by.
pub(crate) fn sprite(shape: ParticleShape) -> ParticleSpriteRef {
    let name = match shape {
        ParticleShape::Puff => "engine/particle-puff",
        ParticleShape::Glow => "engine/particle-glow",
        ParticleShape::Flash => "engine/particle-flash",
        ParticleShape::Leaf => "engine/particle-leaf",
        ParticleShape::Flame => "engine/particle-flame",
    };
    ParticleSpriteRef {
        asset: name.to_owned(),
        identity: name.to_owned(),
        frame_count: frames(shape),
    }
}

pub(crate) const ALL: [ParticleShape; 5] = [
    ParticleShape::Puff,
    ParticleShape::Glow,
    ParticleShape::Flash,
    ParticleShape::Leaf,
    ParticleShape::Flame,
];

/// Drawn at the first call, which takes some milliseconds.
pub(crate) fn picture(shape: ParticleShape) -> &'static DecodedImage {
    static DRAWN: [OnceLock<DecodedImage>; ALL.len()] = [const { OnceLock::new() }; ALL.len()];
    DRAWN[shape as usize].get_or_init(|| draw(shape))
}

fn draw(shape: ParticleShape) -> DecodedImage {
    let width = SIDE * usize::from(frames(shape));
    let mut rgba = Vec::with_capacity(width * SIDE * 4);
    for y in 0..SIDE {
        for x in 0..width {
            // From the frame's middle, its sides at 1 and up at +1.
            let across = ((x % SIDE) as f32 + 0.5) / SIDE as f32 * 2.0 - 1.0;
            let up = 1.0 - (y as f32 + 0.5) / SIDE as f32 * 2.0;
            let frame = (x / SIDE) as u32;
            let (shade, alpha) = match shape {
                ParticleShape::Puff => puff(frame, across, up),
                ParticleShape::Glow => glow(across, up),
                ParticleShape::Flash => flash(frame, across, up),
                ParticleShape::Leaf => leaf(frame, across, up),
                ParticleShape::Flame => flame(frame, across, up),
            };
            let shade = to_byte(shade.powf(1.0 / 2.2));
            rgba.extend([shade, shade, shade, to_byte(alpha)]);
        }
    }
    DecodedImage {
        width: width as u32,
        height: SIDE as u32,
        rgba,
    }
}

fn to_byte(value: f32) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

fn smooth(from: f32, to: f32, at: f32) -> f32 {
    let share = ((at - from) / (to - from)).clamp(0.0, 1.0);
    share * share * (3.0 - 2.0 * share)
}

/// A draw in 0..1 for a corner of the noise.
fn corner(x: i32, y: i32, salt: u32) -> f32 {
    let mut bits = (x as u32).wrapping_mul(0x9e37_79b1)
        ^ (y as u32).wrapping_mul(0x85eb_ca6b)
        ^ salt.wrapping_mul(0xc2b2_ae35);
    bits = (bits ^ (bits >> 15)).wrapping_mul(0x2c1b_3c6d);
    bits = (bits ^ (bits >> 12)).wrapping_mul(0x297a_2d39);
    (bits ^ (bits >> 15)) as f32 / u32::MAX as f32
}

fn noise(x: f32, y: f32, salt: u32) -> f32 {
    // Farther than any picture goes.
    looping(x, y, 1 << 20, salt)
}

/// Noise that comes again every `rows` along y.
fn looping(x: f32, y: f32, rows: i32, salt: u32) -> f32 {
    let (left, low) = (x.floor(), y.floor());
    let ease = |share: f32| share * share * (3.0 - 2.0 * share);
    let (along, over) = (ease(x - left), ease(y - low));
    let at = |dx: i32, dy: i32| corner(left as i32 + dx, (low as i32 + dy).rem_euclid(rows), salt);
    let bottom = at(0, 0) + (at(1, 0) - at(0, 0)) * along;
    let top = at(0, 1) + (at(1, 1) - at(0, 1)) * along;
    bottom + (top - bottom) * over
}

/// Noise of rounded lumps in 0..1, finer ones on coarser.
fn billows(x: f32, y: f32, salt: u32) -> f32 {
    let (mut sum, mut weight, mut scale) = (0.0, 0.5, 2.2);
    for octave in 0..5 {
        let lump = 1.0 - (noise(x * scale, y * scale, salt * 16 + octave) * 2.0 - 1.0).abs();
        sum += weight * lump;
        weight *= 0.5;
        scale *= 2.1;
    }
    sum / 0.97
}

/// Lumpy smoke or dust, thickest in its middle, its lumps' edges darker.
fn puff(frame: u32, across: f32, up: f32) -> (f32, f32) {
    let out = across.hypot(up);
    let lumps = billows(across + 7.0, up + 3.0, frame + 1);
    let thick = 1.0 - out / 0.96 - 0.55 * (1.0 - lumps) * smooth(0.0, 0.6, out);
    let alpha = smooth(0.0, 0.55, thick) * smooth(1.0, 0.8, out);
    (0.62 + 0.38 * lumps * lumps, alpha * (0.72 + 0.28 * lumps))
}

/// A round light, bright in its middle and gone at its edge.
fn glow(across: f32, up: f32) -> (f32, f32) {
    let out = across.hypot(up).min(1.0);
    let edge = 1.0 - out * out;
    (1.0, edge * edge * (0.25 + 0.75 * (-10.0 * out * out).exp()))
}

/// Burning gas thrown out in uneven tongues.
fn flash(frame: u32, across: f32, up: f32) -> (f32, f32) {
    let out = across.hypot(up);
    let turn = up.atan2(across);
    // Round the middle, so that the tongues meet where the turn begins.
    let (x, y) = (turn.cos() * 2.3 + 9.0, turn.sin() * 2.3 + 9.0);
    let reach = 0.3 + 0.75 * noise(x, y, frame + 40).powi(2);
    let ragged = 0.35 * (billows(across * 1.4 + 5.0, up * 1.4 + 5.0, frame + 50) - 0.5);
    let heat = (1.0 - (out + ragged * smooth(0.0, 0.4, out)) / reach).clamp(0.0, 1.0);
    (1.0, smooth(0.0, 0.6, heat) * smooth(1.0, 0.85, out))
}

/// A flame with tongues that go up through it, once in all its frames.
fn flame(frame: u32, across: f32, up: f32) -> (f32, f32) {
    let (x, height) = ((across + 1.0) * 0.5, (up + 1.0) * 0.5);
    // Its noise repeats at twice the picture's height.
    let down = 1.0 - height + 2.0 * frame as f32 / f32::from(frames(ParticleShape::Flame));
    let (mut swirl, mut weight, mut all) = (0.0, 1.0, 0.0);
    for octave in 0..4 {
        let fine = (1 << octave) as f32;
        swirl += weight * looping(x * 5.0 * fine, down * 3.0 * fine, 6 << octave, 80 + octave);
        all += weight;
        weight *= 0.55;
    }
    // What stands out of the noise's middle, as it would over its whole range.
    let swirl = ((swirl / all - 0.5) * 1.6 + 0.5).clamp(0.0, 1.0);
    let middle = 0.5 + (swirl - 0.5) * 0.55 * height;
    let half = 0.57 * (height + 0.02).sqrt() * (1.0 - height).powf(0.75);
    let body = (1.0 - (x - middle).abs() / half.max(1e-3)).clamp(0.0, 1.0);
    // None is left in the last pixels, which would draw as a line.
    let within = x.min(1.0 - x).min(height).min(1.0 - height);
    let edge = (within - 1.0 / SIDE as f32) / 0.08;
    let alpha = body.powf(0.8) * (0.35 + 0.9 * swirl) * edge.clamp(0.0, 1.0);
    (1.0, alpha.clamp(0.0, 1.0))
}

/// A leaf lying flat, its tip up, lighter along its veins.
fn leaf(frame: u32, across: f32, up: f32) -> (f32, f32) {
    let wide = [0.44, 0.56, 0.36, 0.62][frame as usize % 4];
    let along = (up + 0.72) / 1.66;
    let stalk = across.abs() < 0.035 && (-0.98..=-0.7).contains(&up);
    if stalk {
        return (0.55, 1.0);
    }
    if !(0.0..=1.0).contains(&along) {
        return (0.8, 0.0);
    }
    // Widest under its middle, pointed at its tip, its edge toothed.
    let bow = (along.powf(0.62) * std::f32::consts::PI).sin().max(0.0);
    let teeth = 0.035 * ((along * 34.0).fract() - 0.5) * (1.0 + frame as f32 * 0.5);
    let half = wide * bow.powf(0.85) + teeth * bow;
    let alpha = smooth(-0.012, 0.012, half - across.abs());
    let midrib = smooth(0.05, 0.02, across.abs());
    let veins = smooth(0.8, 0.95, ((up - across.abs() * 0.8) * 6.5).rem_euclid(1.0));
    let blotch = 0.25 * noise(across * 5.0 + 9.0, up * 5.0 + 9.0, frame + 70);
    let shade = 0.62 + blotch + 0.2 * midrib.max(0.6 * veins);
    (shade, alpha)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shapes_fade_before_the_sides_of_their_frames() {
        for shape in ALL {
            let picture = picture(shape);
            let alpha = |frame: usize, x: usize, y: usize| {
                picture.rgba[(y * picture.width as usize + frame * SIDE + x) * 4 + 3]
            };
            for frame in 0..usize::from(frames(shape)) {
                let middle = alpha(frame, SIDE / 2, SIDE / 2);
                let least = if shape.plays() { 60 } else { 150 };
                assert!(middle > least, "{shape:?} {frame}: {middle}");
                for at in 0..SIDE {
                    for edge in [
                        alpha(frame, at, 0),
                        alpha(frame, 0, at),
                        alpha(frame, SIDE - 1, at),
                        alpha(frame, at, SIDE - 1),
                    ] {
                        assert!(edge < 12, "{shape:?} {frame} at {at}: {edge}");
                    }
                }
            }
        }
    }
}
