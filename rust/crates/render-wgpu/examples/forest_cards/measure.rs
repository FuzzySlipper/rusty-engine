//! A drawn tree's coverage and colour, and how far one drawing is from
//! another over the union of the two silhouettes, so an empty sky cannot
//! hide a bad one.

fn linear(byte: u8) -> f32 {
    let value = f32::from(byte) / 255.0;
    if value <= 0.04045 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

fn encoded(value: f32) -> u8 {
    let value = value.clamp(0.0, 1.0);
    let value = if value <= 0.003_130_8 {
        value * 12.92
    } else {
        1.055 * value.powf(1.0 / 2.4) - 0.055
    };
    (value * 255.0).round() as u8
}

/// Premultiplied linear colour with coverage.
#[derive(Clone)]
pub struct Drawn {
    pub pixels: Vec<[f32; 4]>,
}

impl Drawn {
    /// From the same picture over black and over white, `scale` pixels of it
    /// a side averaged into one.
    pub fn of(black: &[u8], white: &[u8], size: usize, scale: usize) -> Self {
        let wide = size * scale;
        let mut pixels = vec![[0.0f32; 4]; size * size];
        for y in 0..wide {
            for x in 0..wide {
                let at = (y * wide + x) * 4;
                let on_black: [f32; 3] = std::array::from_fn(|c| linear(black[at + c]));
                let on_white: [f32; 3] = std::array::from_fn(|c| linear(white[at + c]));
                let behind = (0..3).map(|c| on_white[c] - on_black[c]).sum::<f32>() / 3.0;
                let pixel = &mut pixels[y / scale * size + x / scale];
                for channel in 0..3 {
                    pixel[channel] += on_black[channel];
                }
                pixel[3] += (1.0 - behind).clamp(0.0, 1.0);
            }
        }
        let share = 1.0 / (scale * scale) as f32;
        for value in pixels.iter_mut().flatten() {
            *value *= share;
        }
        Self { pixels }
    }

    /// How much darker the middle `size` pixels a side of `cast` are than of
    /// `lit`, both `wide` a side: a shadow's cover.
    pub fn shade(lit: &[u8], cast: &[u8], wide: usize, size: usize) -> Self {
        let from = (wide - size) / 2;
        let pixels = (0..size * size).map(|at| {
            let at = ((from + at / size) * wide + from + at % size) * 4;
            let light = |picture: &[u8]| (0..3).map(|c| linear(picture[at + c])).sum::<f32>();
            let shade = (1.0 - light(cast) / light(lit).max(1e-3)).clamp(0.0, 1.0);
            [0.0, 0.0, 0.0, shade]
        });
        Self {
            pixels: pixels.collect(),
        }
    }

    /// Over `background` (linear), as sRGB bytes.
    pub fn over(&self, background: [f32; 3]) -> Vec<u8> {
        self.pixels
            .iter()
            .flat_map(|pixel| {
                let on = std::array::from_fn::<u8, 3, _>(|c| {
                    encoded(pixel[c] + background[c] * (1.0 - pixel[3]))
                });
                [on[0], on[1], on[2], 255]
            })
            .collect()
    }
}

fn oklab([r, g, b]: [f32; 3]) -> [f32; 3] {
    let l = (0.412_221_47 * r + 0.536_332_54 * g + 0.051_445_995 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ]
}

/// How far a drawing is from its reference.
#[derive(Debug, Clone, Copy, Default)]
pub struct Difference {
    /// The silhouettes' overlap: the smaller coverage summed over the larger.
    pub overlap: f32,
    /// The reference's coverage the drawing lacks, and what it adds, as
    /// shares of the reference's.
    pub lost: f32,
    pub added: f32,
    /// The mean OKLab distance (×100) over the union, each over the sky.
    pub color: f32,
    /// The drawing's mean lightness within its silhouette over the
    /// reference's, as a signed share.
    pub brightness: f32,
    /// How far the drawing's mean colour is from the reference's toward red
    /// (green below zero) and toward yellow (OKLab a and b, ×100).
    pub tint: [f32; 2],
}

pub fn difference(reference: &Drawn, drawn: &Drawn, sky: [f32; 3]) -> Difference {
    let (mut least, mut most, mut lost, mut added, mut whole) = (0.0, 0.0, 0.0, 0.0, 0.0);
    let (mut color, mut weight) = (0.0, 0.0);
    let (mut light, mut reference_light, mut covered) = (0.0f32, 0.0f32, 0.0f32);
    let mut sums = [[0.0f32; 3]; 2];
    for (a, b) in reference.pixels.iter().zip(&drawn.pixels) {
        least += a[3].min(b[3]);
        let union = a[3].max(b[3]);
        most += union;
        lost += (a[3] - b[3]).max(0.0);
        added += (b[3] - a[3]).max(0.0);
        whole += a[3];
        covered += b[3];
        reference_light += (a[0] + a[1] + a[2]) / 3.0;
        light += (b[0] + b[1] + b[2]) / 3.0;
        for channel in 0..3 {
            sums[0][channel] += a[channel];
            sums[1][channel] += b[channel];
        }
        if union > 1.0 / 64.0 {
            let lab = |pixel: &[f32; 4]| {
                oklab(std::array::from_fn(|c| {
                    pixel[c] + sky[c] * (1.0 - pixel[3])
                }))
            };
            let (a, b) = (lab(a), lab(b));
            let distance = (0..3).map(|c| (a[c] - b[c]).powi(2)).sum::<f32>().sqrt();
            color += distance * union;
            weight += union;
        }
    }
    let reference_mean = reference_light / whole.max(1e-6);
    let [was, is] = [(sums[0], whole), (sums[1], covered)]
        .map(|(sum, cover)| oklab(sum.map(|value| value / cover.max(1e-6))));
    Difference {
        overlap: least / most.max(1e-6),
        lost: lost / whole.max(1e-6),
        added: added / whole.max(1e-6),
        color: 100.0 * color / weight.max(1e-6),
        brightness: light / covered.max(1e-6) / reference_mean.max(1e-6) - 1.0,
        tint: [100.0 * (is[1] - was[1]), 100.0 * (is[2] - was[2])],
    }
}

pub fn mean(all: impl Iterator<Item = Difference>) -> Difference {
    let mut sum = Difference::default();
    let mut count = 0.0;
    for one in all {
        sum.overlap += one.overlap;
        sum.lost += one.lost;
        sum.added += one.added;
        sum.color += one.color;
        sum.brightness += one.brightness;
        sum.tint[0] += one.tint[0];
        sum.tint[1] += one.tint[1];
        count += 1.0;
    }
    let share = 1.0 / f32::max(count, 1.0);
    Difference {
        overlap: sum.overlap * share,
        lost: sum.lost * share,
        added: sum.added * share,
        color: sum.color * share,
        brightness: sum.brightness * share,
        tint: sum.tint.map(|value| value * share),
    }
}
