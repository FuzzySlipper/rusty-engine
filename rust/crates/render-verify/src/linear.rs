//! Linear light: pictures of floats kept in OpenEXR files, and how far one
//! lies from a converged reference of the same view before exposure and tone
//! mapping hide it.

use std::collections::BTreeMap;
use std::path::Path;

use half::f16;
use serde::Serialize;

/// How a channel is written: whole floats, or halves for one that is only
/// looked at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Precision {
    Half,
    Whole,
}

/// Named channels of floats, each row by row from the top. `R`, `G` and `B`
/// are the picture; `layer.R` those of a layer.
#[derive(Debug, Clone, PartialEq)]
pub struct LinearImage {
    pub width: u32,
    pub height: u32,
    channels: BTreeMap<String, (Precision, Vec<f32>)>,
}

const EXR_MAGIC: u32 = 20_000_630;
const EXR_VERSION: u32 = 2;
const EXR_HALF: u32 = 1;
const EXR_FLOAT: u32 = 2;

impl LinearImage {
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            channels: BTreeMap::new(),
        }
    }

    pub fn pixels(&self) -> usize {
        self.width as usize * self.height as usize
    }

    pub fn set(&mut self, name: &str, precision: Precision, values: Vec<f32>) {
        assert_eq!(values.len(), self.pixels(), "{name}");
        self.channels.insert(name.to_owned(), (precision, values));
    }

    /// Set `layer.R`, `.G` and `.B`, or the picture's own for `""`.
    pub fn set_rgb(&mut self, layer: &str, precision: Precision, texels: &[[f32; 3]]) {
        for (at, channel) in ["R", "G", "B"].into_iter().enumerate() {
            let values = texels.iter().map(|texel| texel[at]).collect();
            self.set(&layered(layer, channel), precision, values);
        }
    }

    pub fn channel(&self, name: &str) -> Option<&[f32]> {
        self.channels.get(name).map(|(_, values)| values.as_slice())
    }

    pub fn rgb(&self, layer: &str) -> Option<Vec<[f32; 3]>> {
        let [r, g, b] = ["R", "G", "B"].map(|channel| self.channel(&layered(layer, channel)));
        let (r, g, b) = (r?, g?, b?);
        Some((0..self.pixels()).map(|at| [r[at], g[at], b[at]]).collect())
    }

    /// The picture as bytes of an uncompressed OpenEXR file.
    pub fn to_exr(&self) -> Vec<u8> {
        let mut out = Vec::new();
        let word = |out: &mut Vec<u8>, value: u32| out.extend(value.to_le_bytes());
        word(&mut out, EXR_MAGIC);
        word(&mut out, EXR_VERSION);
        let attribute = |out: &mut Vec<u8>, name: &str, kind: &str, value: &[u8]| {
            for text in [name, kind] {
                out.extend(text.as_bytes());
                out.push(0);
            }
            out.extend((value.len() as u32).to_le_bytes());
            out.extend(value);
        };
        let mut channels = Vec::new();
        for (name, (precision, _)) in &self.channels {
            channels.extend(name.as_bytes());
            channels.push(0);
            let kind = match precision {
                Precision::Half => EXR_HALF,
                Precision::Whole => EXR_FLOAT,
            };
            for value in [kind, 0, 1, 1] {
                word(&mut channels, value);
            }
        }
        channels.push(0);
        attribute(&mut out, "channels", "chlist", &channels);
        attribute(&mut out, "compression", "compression", &[0]);
        let window: Vec<u8> = [0, 0, self.width - 1, self.height - 1]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        attribute(&mut out, "dataWindow", "box2i", &window);
        attribute(&mut out, "displayWindow", "box2i", &window);
        attribute(&mut out, "lineOrder", "lineOrder", &[0]);
        attribute(&mut out, "pixelAspectRatio", "float", &1f32.to_le_bytes());
        attribute(&mut out, "screenWindowCenter", "v2f", &[0; 8]);
        attribute(&mut out, "screenWindowWidth", "float", &1f32.to_le_bytes());
        out.push(0);
        let row: usize = self
            .channels
            .values()
            .map(|(precision, _)| match precision {
                Precision::Half => 2,
                Precision::Whole => 4,
            })
            .sum::<usize>()
            * self.width as usize;
        let first = out.len() + 8 * self.height as usize;
        for y in 0..self.height as usize {
            out.extend(((first + y * (row + 8)) as u64).to_le_bytes());
        }
        let width = self.width as usize;
        for y in 0..self.height as usize {
            word(&mut out, y as u32);
            word(&mut out, row as u32);
            for (precision, values) in self.channels.values() {
                for value in &values[y * width..(y + 1) * width] {
                    match precision {
                        // One past its reach stays a number.
                        Precision::Half => {
                            let held = value.clamp(f16::MIN.to_f32(), f16::MAX.to_f32());
                            out.extend(f16::from_f32(held).to_le_bytes());
                        }
                        Precision::Whole => out.extend(value.to_le_bytes()),
                    }
                }
            }
        }
        out
    }

    /// Reads what [`Self::to_exr`] writes: uncompressed rows of whole and
    /// half floats.
    pub fn from_exr(bytes: &[u8]) -> Result<Self, String> {
        let mut at = Reader { bytes, at: 0 };
        if at.word()? != EXR_MAGIC || at.word()? != EXR_VERSION {
            return Err("not a plain scan line OpenEXR file".to_owned());
        }
        let (mut channels, mut size) = (Vec::new(), None);
        loop {
            let name = at.text()?;
            if name.is_empty() {
                break;
            }
            at.text()?;
            let length = at.word()? as usize;
            let mut value = Reader {
                bytes: at.take(length)?,
                at: 0,
            };
            match name.as_str() {
                "channels" => loop {
                    let channel = value.text()?;
                    if channel.is_empty() {
                        break;
                    }
                    let precision = match value.word()? {
                        EXR_HALF => Precision::Half,
                        EXR_FLOAT => Precision::Whole,
                        _ => return Err(format!("{channel} holds no floats")),
                    };
                    value.take(12)?;
                    channels.push((channel, precision));
                },
                "compression" if value.bytes != [0] => {
                    return Err("only uncompressed files are read".to_owned());
                }
                "dataWindow" => {
                    let [left, top, right, bottom] =
                        [value.word()?, value.word()?, value.word()?, value.word()?];
                    if (left, top) != (0, 0) {
                        return Err("the picture does not start at its corner".to_owned());
                    }
                    size = Some((right + 1, bottom + 1));
                }
                _ => {}
            }
        }
        let (width, height) = size.ok_or("the file states no size")?;
        let mut image = Self::new(width, height);
        let mut held: Vec<Vec<f32>> = vec![Vec::with_capacity(image.pixels()); channels.len()];
        at.take(8 * height as usize)?;
        for _ in 0..height {
            at.take(8)?;
            for ((_, precision), values) in channels.iter().zip(&mut held) {
                match precision {
                    Precision::Half => {
                        let row = at.take(2 * width as usize)?.as_chunks::<2>().0;
                        values.extend(row.iter().map(|half| f16::from_le_bytes(*half).to_f32()));
                    }
                    Precision::Whole => {
                        let row = at.take(4 * width as usize)?.as_chunks::<4>().0;
                        values.extend(row.iter().map(|whole| f32::from_le_bytes(*whole)));
                    }
                }
            }
        }
        for ((name, precision), values) in channels.into_iter().zip(held) {
            image.set(&name, precision, values);
        }
        Ok(image)
    }

    pub fn write_exr(&self, path: &Path) -> Result<(), String> {
        std::fs::write(path, self.to_exr()).map_err(|error| format!("{}: {error}", path.display()))
    }

    pub fn read_exr(path: &Path) -> Result<Self, String> {
        let bytes = std::fs::read(path).map_err(|error| format!("{}: {error}", path.display()))?;
        Self::from_exr(&bytes).map_err(|error| format!("{}: {error}", path.display()))
    }
}

fn layered(layer: &str, channel: &str) -> String {
    if layer.is_empty() {
        channel.to_owned()
    } else {
        format!("{layer}.{channel}")
    }
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8], String> {
        let taken = self
            .bytes
            .get(self.at..self.at + count)
            .ok_or("the file ends early")?;
        self.at += count;
        Ok(taken)
    }

    fn word(&mut self) -> Result<u32, String> {
        let bytes = self.take(4)?;
        Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn text(&mut self) -> Result<String, String> {
        let rest = &self.bytes[self.at.min(self.bytes.len())..];
        let end = rest
            .iter()
            .position(|byte| *byte == 0)
            .ok_or("the file ends early")?;
        let text = String::from_utf8_lossy(&rest[..end]).into_owned();
        self.at += end + 1;
        Ok(text)
    }
}

/// The light as sRGB bytes at `exposure`, cut off at white: for looking at.
pub fn shown(texels: &[[f32; 3]], exposure: f32) -> Vec<u8> {
    texels
        .iter()
        .flat_map(|texel| {
            let [r, g, b] = texel.map(|value| {
                let linear = (value * exposure).clamp(0.0, 1.0);
                let encoded = if linear <= 0.003_130_8 {
                    12.92 * linear
                } else {
                    1.055 * linear.powf(1.0 / 2.4) - 0.055
                };
                (encoded * 255.0).round() as u8
            });
            [r, g, b, 255]
        })
        .collect()
}

/// Where a picture lies under or over a reference: blue under, red over, by
/// the difference over `full`, black where they agree.
pub fn error_map(picture: &[[f32; 3]], reference: &[[f32; 3]], full: f32) -> Vec<u8> {
    picture
        .iter()
        .zip(reference)
        .flat_map(|(picture, reference)| {
            let error = (luminance(picture) - luminance(reference)) / full;
            let size = |error: f32| (error.clamp(0.0, 1.0).sqrt() * 255.0).round() as u8;
            [
                size(error),
                size(0.5 * (error.abs() - 1.0)),
                size(-error),
                255,
            ]
        })
        .collect()
}

pub fn luminance(rgb: &[f32; 3]) -> f32 {
    0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2]
}

/// A named rectangle of the picture, pixels.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Region {
    pub name: String,
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// How far light lies from a reference over some pixels.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LinearError {
    /// The reference's mean luminance.
    pub reference: f64,
    /// The mean of the difference, by channel and in luminance: what stays
    /// however many frames are averaged.
    pub bias: [f64; 3],
    pub luminance_bias: f64,
    /// `luminance_bias` over `reference`; `None` where that is black, and any
    /// light is infinitely far off.
    pub relative_bias: Option<f64>,
    /// The root mean square of the difference in luminance, and over
    /// `reference`.
    pub rmse: f64,
    pub relative_rmse: Option<f64>,
    /// The root mean square of the reference's own standard error in
    /// luminance: `rmse` says nothing below it.
    pub reference_error: f64,
}

/// A block of the picture whose mean lies far from the reference's.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BlockError {
    pub x: u32,
    pub y: u32,
    /// Mean luminances over the block.
    pub picture: f64,
    pub reference: f64,
}

impl BlockError {
    pub fn difference(&self) -> f64 {
        (self.picture - self.reference).abs()
    }
}

/// Pixels along a side of a [`BlockError`]'s block.
pub const BLOCK: u32 = 16;

/// Compares light with a reference of the same size: over the picture, over
/// each region, and by blocks.
pub struct LinearComparison<'a> {
    pub size: (u32, u32),
    pub reference: &'a [[f32; 3]],
    /// The standard error of the reference's luminance, when it is known.
    pub reference_error: Option<&'a [f32]>,
}

impl LinearComparison<'_> {
    pub fn over(&self, picture: &[[f32; 3]], region: Option<&Region>) -> LinearError {
        let (width, height) = self.size;
        let (x, y) = region.map_or((0..width, 0..height), |region| {
            (
                region.x.min(width)..(region.x + region.width).min(width),
                region.y.min(height)..(region.y + region.height).min(height),
            )
        });
        let mut sums = LinearError::default();
        let mut count = 0.0;
        for row in y {
            for column in x.clone() {
                let at = (row * width + column) as usize;
                let (picture, reference) = (&picture[at], &self.reference[at]);
                for channel in 0..3 {
                    sums.bias[channel] += f64::from(picture[channel] - reference[channel]);
                }
                let difference = f64::from(luminance(picture)) - f64::from(luminance(reference));
                sums.reference += f64::from(luminance(reference));
                sums.luminance_bias += difference;
                sums.rmse += difference * difference;
                if let Some(error) = self.reference_error {
                    sums.reference_error += f64::from(error[at]).powi(2);
                }
                count += 1.0;
            }
        }
        if count == 0.0 {
            return sums;
        }
        let reference = sums.reference / count;
        let relative = |value: f64| (reference > 0.0).then_some(value / reference);
        let bias = sums.luminance_bias / count;
        let rmse = (sums.rmse / count).sqrt();
        LinearError {
            reference,
            bias: sums.bias.map(|sum| sum / count),
            luminance_bias: bias,
            relative_bias: relative(bias),
            rmse,
            relative_rmse: relative(rmse),
            reference_error: (sums.reference_error / count).sqrt(),
        }
    }

    /// The `most` blocks farthest from the reference, farthest first.
    pub fn worst_blocks(&self, picture: &[[f32; 3]], most: usize) -> Vec<BlockError> {
        let (width, height) = self.size;
        let mut blocks = Vec::new();
        for y in (0..height).step_by(BLOCK as usize) {
            for x in (0..width).step_by(BLOCK as usize) {
                let (mut sums, mut count) = ((0.0, 0.0), 0.0);
                for row in y..(y + BLOCK).min(height) {
                    for column in x..(x + BLOCK).min(width) {
                        let at = (row * width + column) as usize;
                        sums.0 += f64::from(luminance(&picture[at]));
                        sums.1 += f64::from(luminance(&self.reference[at]));
                        count += 1.0;
                    }
                }
                blocks.push(BlockError {
                    x,
                    y,
                    picture: sums.0 / count,
                    reference: sums.1 / count,
                });
            }
        }
        blocks.sort_by(|a, b| b.difference().total_cmp(&a.difference()));
        blocks.truncate(most);
        blocks
    }
}

/// Drawn frames' light, gathered a frame at a time: what stays when they are
/// averaged, how much they flicker, and the worst of them alone.
pub struct LinearFrames {
    size: (u32, u32),
    count: u32,
    sums: Vec<[f64; 3]>,
    /// Of luminance.
    squares: Vec<f64>,
    /// Each frame's mean luminance by block, row by row.
    blocks: Vec<Vec<f64>>,
}

/// The most a block of one frame strayed from what the frames averaged there.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Flash {
    /// Counted from the first frame gathered, 0.
    pub frame: u32,
    pub x: u32,
    pub y: u32,
    /// The block's luminance in that frame, and over all of them.
    pub shown: f64,
    pub usual: f64,
}

impl LinearFrames {
    pub fn new(size: (u32, u32)) -> Self {
        let pixels = size.0 as usize * size.1 as usize;
        Self {
            size,
            count: 0,
            sums: vec![[0.0; 3]; pixels],
            squares: vec![0.0; pixels],
            blocks: Vec::new(),
        }
    }

    pub fn count(&self) -> u32 {
        self.count
    }

    pub fn add(&mut self, picture: &[[f32; 3]]) {
        let (width, height) = self.size;
        let across = width.div_ceil(BLOCK) as usize;
        let mut blocks = vec![0.0; across * height.div_ceil(BLOCK) as usize];
        let mut counts = vec![0.0f64; blocks.len()];
        for (at, texel) in picture.iter().enumerate() {
            let light = f64::from(luminance(texel));
            for (sum, value) in self.sums[at].iter_mut().zip(texel) {
                *sum += f64::from(*value);
            }
            self.squares[at] += light * light;
            let (x, y) = (at % width as usize, at / width as usize);
            let block = y / BLOCK as usize * across + x / BLOCK as usize;
            blocks[block] += light;
            counts[block] += 1.0;
        }
        for (sum, count) in blocks.iter_mut().zip(&counts) {
            *sum /= count;
        }
        self.blocks.push(blocks);
        self.count += 1;
    }

    pub fn mean(&self) -> Vec<[f32; 3]> {
        let share = 1.0 / f64::from(self.count.max(1));
        self.sums
            .iter()
            .map(|sum| sum.map(|value| (value * share) as f32))
            .collect()
    }

    /// The standard deviation of a pixel's luminance from frame to frame.
    pub fn deviation(&self) -> Vec<f32> {
        let count = f64::from(self.count);
        if self.count < 2 {
            return vec![0.0; self.squares.len()];
        }
        self.mean()
            .iter()
            .zip(&self.squares)
            .map(|(mean, squares)| {
                let mean = f64::from(luminance(mean));
                ((squares - count * mean * mean).max(0.0) / (count - 1.0)).sqrt() as f32
            })
            .collect()
    }

    /// The blocks that strayed the most from their own mean, farthest first,
    /// each block once.
    pub fn flashes(&self, most: usize) -> Vec<Flash> {
        let across = self.size.0.div_ceil(BLOCK);
        let blocks = self.blocks.first().map_or(0, Vec::len);
        let mut flashes: Vec<Flash> = (0..blocks)
            .filter_map(|block| {
                let shown = || self.blocks.iter().map(|frame| frame[block]);
                let usual = shown().sum::<f64>() / self.blocks.len() as f64;
                let (frame, shown) = shown()
                    .enumerate()
                    .max_by(|(_, a), (_, b)| (a - usual).abs().total_cmp(&(b - usual).abs()))?;
                Some(Flash {
                    frame: frame as u32,
                    x: block as u32 % across * BLOCK,
                    y: block as u32 / across * BLOCK,
                    shown,
                    usual,
                })
            })
            .collect();
        flashes.sort_by(|a, b| {
            (b.shown - b.usual)
                .abs()
                .total_cmp(&(a.shown - a.usual).abs())
        });
        flashes.truncate(most);
        flashes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_comes_back_from_its_file() {
        let mut image = LinearImage::new(3, 2);
        let texels: Vec<[f32; 3]> = (0..6)
            .map(|at| [at as f32 * 0.1, -1e-7, 1e6 + at as f32])
            .collect();
        image.set_rgb("", Precision::Whole, &texels);
        image.set(
            "indirect.R",
            Precision::Half,
            vec![0.5, 2.0, 0.25, 0.0, 1.0, 8.0],
        );
        let read = LinearImage::from_exr(&image.to_exr()).unwrap();
        assert_eq!(read, image);
        assert_eq!(read.rgb("").unwrap(), texels);
        assert!(LinearImage::from_exr(&image.to_exr()[..200]).is_err());
    }

    #[test]
    fn errors_are_the_means_over_the_pixels_asked_for() {
        // 32 pixels wide: the right half of the picture is twice as bright.
        let size = (32, 16);
        let reference = vec![[1.0f32; 3]; 512];
        let picture: Vec<[f32; 3]> = (0..512)
            .map(|at| if at % 32 < 16 { [1.0; 3] } else { [2.0; 3] })
            .collect();
        let error = vec![0.5f32; 512];
        let compared = LinearComparison {
            size,
            reference: &reference,
            reference_error: Some(&error),
        };
        let whole = compared.over(&picture, None);
        assert!((whole.relative_bias.unwrap() - 0.5).abs() < 1e-6);
        assert!((whole.rmse - 0.5f64.sqrt()).abs() < 1e-6);
        assert!((whole.reference_error - 0.5).abs() < 1e-9);
        let left = Region {
            name: "left".to_owned(),
            x: 0,
            y: 0,
            width: 16,
            height: 16,
        };
        assert!(compared.over(&picture, Some(&left)).rmse < 1e-9);
        let worst = compared.worst_blocks(&picture, 1);
        assert_eq!((worst[0].x, worst[0].y), (16, 0));
        assert!((worst[0].difference() - 1.0).abs() < 1e-6);
    }

    #[test]
    fn light_where_the_reference_is_black_has_no_relative_error() {
        let compared = LinearComparison {
            size: (16, 16),
            reference: &[[0.0; 3]; 256],
            reference_error: None,
        };
        let leak = compared.over(&[[1.0; 3]; 256], None);
        assert!((leak.luminance_bias - 1.0).abs() < 1e-6 && (leak.rmse - 1.0).abs() < 1e-6);
        assert_eq!((leak.relative_bias, leak.relative_rmse), (None, None));
    }

    #[test]
    fn frames_keep_their_mean_their_flicker_and_their_worst_flash() {
        let mut frames = LinearFrames::new((32, 16));
        for frame in 0..4 {
            let picture: Vec<[f32; 3]> = (0..512)
                .map(|at| {
                    let flash = frame == 2 && at % 32 >= 16;
                    [if flash { 5.0 } else { 1.0 }; 3]
                })
                .collect();
            frames.add(&picture);
        }
        let mean = frames.mean();
        assert!((mean[0][0] - 1.0).abs() < 1e-6 && (mean[16][0] - 2.0).abs() < 1e-6);
        let deviation = frames.deviation();
        assert!(deviation[0] < 1e-3 && (deviation[16] - 2.0).abs() < 1e-3);
        let flash = frames.flashes(1)[0];
        assert_eq!((flash.frame, flash.x, flash.y), (2, 16, 0));
        assert!((flash.shown - 5.0).abs() < 1e-6 && (flash.usual - 2.0).abs() < 1e-6);
    }
}
