//! The view's linear light: the path-traced reference written, the frames'
//! own light written, and the two compared before exposure and tone mapping.

use std::path::{Path, PathBuf};
use std::time::Instant;

use render_verify::linear::{
    error_map, luminance, shown, BlockError, LinearComparison, LinearError, LinearFrames,
    LinearImage, Precision, Region,
};
use render_wgpu::{encode_png, ReferenceLight, ReferencePart, ReferenceRequest, SceneDriver};
use serde_json::json;

/// In a path: the number of the frame it belongs to.
const FRAME: &str = "{frame}";
/// Blocks reported of the farthest from the reference.
const WORST_BLOCKS: usize = 5;
/// What share of the reference's pixels a written PNG keeps below white.
const SHOWN_SHARE: f64 = 0.98;

/// What the command line asks of the light.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LightArguments {
    /// Write the reference here, one a measured frame where the path has
    /// `{frame}`, in place of drawing frames.
    pub reference: Option<PathBuf>,
    /// Samples a pixel takes over all batches; the reference's own default
    /// at 0.
    pub samples: u32,
    pub batches: Option<u32>,
    pub seed: u32,
    /// The reference of direct light alone.
    pub reference_direct: bool,
    /// Write the measured frames' mean light here.
    pub linear: Option<PathBuf>,
    /// How many of the last frames are measured.
    pub measured: Option<u32>,
    /// A reference to compare the measured frames with.
    pub compared: Option<PathBuf>,
    /// Leave the traced global illumination out of the frames and compare
    /// with the lights' direct light alone.
    pub lights_alone: bool,
    pub regions: Vec<Region>,
}

/// Frames measured when `--variance-frames` is not given.
const MEASURED: u32 = 32;

impl LightArguments {
    /// Take `argument` and what follows it when it is one of these.
    pub fn take(
        &mut self,
        argument: &str,
        rest: &mut impl Iterator<Item = String>,
    ) -> Result<bool, String> {
        let mut value = |wanted: &str| {
            rest.next()
                .ok_or_else(|| format!("{argument} needs {wanted}"))
        };
        let count = |text: String| {
            text.parse::<u32>()
                .map_err(|_| format!("{argument} needs a whole number, not {text}"))
        };
        match argument {
            "--reference" => self.reference = Some(value("a path")?.into()),
            "--reference-spp" => self.samples = count(value("a number")?)?,
            "--reference-batches" => self.batches = Some(count(value("a number")?)?),
            "--reference-seed" => self.seed = count(value("a number")?)?,
            "--reference-direct" => self.reference_direct = true,
            "--linear" => self.linear = Some(value("a path")?.into()),
            "--variance-frames" => self.measured = Some(count(value("a number")?)?),
            "--compare-reference" => self.compared = Some(value("a path")?.into()),
            "--lights-alone" => self.lights_alone = true,
            "--region" => self.regions.push(region(&value("NAME=X,Y,W,H")?)?),
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// Whether the frames' light is read back.
    pub fn measures(&self) -> bool {
        self.linear.is_some() || self.compared.is_some()
    }

    /// The first of `frames` that is measured, counted from 1.
    pub fn first_measured(&self, frames: u32) -> u32 {
        frames + 1 - self.measured.unwrap_or(MEASURED).clamp(1, frames.max(1))
    }

    pub fn check(&self, frames: u32, moving: bool) -> Result<(), String> {
        if self.measures() && frames == 0 {
            return Err("--linear and --compare-reference need --frames".to_owned());
        }
        if self.measures() && self.reference.is_some() {
            return Err(
                "--reference draws no frames to measure: compare them in a run of their own"
                    .to_owned(),
            );
        }
        let one = |path: &Option<PathBuf>| {
            path.as_ref()
                .is_some_and(|path| !path.to_string_lossy().contains(FRAME))
        };
        if moving && (one(&self.reference) && frames > 0 || one(&self.compared)) {
            return Err(format!(
                "frames that move need a reference each: put {FRAME} in its path"
            ));
        }
        Ok(())
    }

    fn request(&self, (width, height): (u32, u32)) -> ReferenceRequest {
        let usual = ReferenceRequest::default();
        let batches = self.batches.unwrap_or(usual.batches).max(2);
        let samples = match self.samples {
            0 => usual.samples * usual.batches,
            samples => samples,
        };
        ReferenceRequest {
            width,
            height,
            samples: samples.div_ceil(batches),
            batches,
            seed: self.seed,
            surfaces: if self.reference_direct {
                1
            } else {
                usual.surfaces
            },
            ..usual
        }
    }
}

fn region(text: &str) -> Result<Region, String> {
    let parsed = text.split_once('=').and_then(|(name, bounds)| {
        let bounds: Option<Vec<u32>> = bounds
            .split(',')
            .map(|value| value.trim().parse().ok())
            .collect();
        match bounds.as_deref() {
            Some([x, y, width, height]) => Some(Region {
                name: name.to_owned(),
                x: *x,
                y: *y,
                width: *width,
                height: *height,
            }),
            _ => None,
        }
    });
    parsed.ok_or_else(|| format!("--region needs NAME=X,Y,W,H in pixels, not {text}"))
}

fn at_frame(path: &Path, frame: u32) -> PathBuf {
    PathBuf::from(
        path.to_string_lossy()
            .replace(FRAME, &format!("{frame:04}")),
    )
}

/// Trace the reference of the view as it stands, write it to `path` and a
/// picture of it beside, and report how far it converged.
pub fn write_reference(
    driver: &SceneDriver,
    arguments: &LightArguments,
    path: &Path,
    frame: u32,
    size: (u32, u32),
    time_seconds: f64,
) -> Result<serde_json::Value, String> {
    let path = at_frame(path, frame);
    let request = arguments.request(size);
    let started = Instant::now();
    let (light, gaps) = driver
        .draw(|renderer, _| {
            renderer.set_animation_time(time_seconds);
            let light = renderer.render_reference(request, time_seconds, |step| {
                eprintln!(
                    "rusty-scene-render: reference {} of {} samples, error {:.3}% of the mean",
                    step.samples,
                    request.samples * request.batches,
                    100.0 * step.halves_rms / step.mean.max(f64::MIN_POSITIVE),
                );
            });
            (light, renderer.reference_gaps())
        })
        .0;
    let light = light?;
    reference_image(&light).write_exr(&path)?;
    let total = light.light(ReferencePart::Total);
    let exposure = shown_exposure(&total);
    write_png(&path.with_extension("png"), size, &shown(&total, exposure))?;
    let pixels = total.len() as f64;
    let share = |values: Vec<f32>| values.iter().map(|v| f64::from(*v)).sum::<f64>() / pixels;
    let error = |errors: &[[f32; 3]]| {
        let squares = errors.iter().map(|e| f64::from(luminance(e)).powi(2));
        (squares.sum::<f64>() / pixels).sqrt()
    };
    let mean = |part| {
        let light = light.light(part);
        light.iter().map(|v| f64::from(luminance(v))).sum::<f64>() / pixels
    };
    Ok(json!({
        "path": path.display().to_string(),
        "frame": frame,
        "seconds": started.elapsed().as_secs_f64(),
        "samples": light.samples,
        "batches": request.batches,
        "seed": request.seed,
        "surfaces": request.surfaces,
        // Mean luminances of the picture, by how the light arrived.
        "light": {
            "total": mean(ReferencePart::Total),
            "emission": mean(ReferencePart::Emission),
            "lightRows": mean(ReferencePart::LightRows),
            "area": mean(ReferencePart::Area),
            "indirect": mean(ReferencePart::Indirect),
        },
        // The root mean square of each pixel's standard error.
        "error": error(&light.total_error),
        "directError": error(&light.direct_error),
        "coverage": share(light.coverage()),
        // Shares of the picture whose surface the traced scene lacks, or
        // hides behind something the picture does not show.
        "absent": share(light.absent()),
        "covered": share(light.covered()),
        "droppedSamples": share(light.dropped()),
        "shownAt": exposure,
        "convergence": light.progress.iter().map(|step| json!({
            "samples": step.samples,
            "halvesRms": step.halves_rms,
            "halvesBias": step.halves_bias,
            "mean": step.mean,
        })).collect::<Vec<_>>(),
        "leftOut": {
            "sprites": gaps.sprites,
            "particles": gaps.particles,
            "splats": gaps.splats,
            "seaFromBelow": gaps.sea_from_below,
            "lightThroughLeafParts": gaps.leaf_parts,
            "spreadNormalsOfCards": gaps.card_parts,
            "precipitation": gaps.precipitation,
            "ghostPlates": gaps.ghost_plates,
            "viewmodelParts": gaps.viewmodel_parts,
            "backdropParts": gaps.backdrop_parts,
            "fog": gaps.fog,
            "volumetricFog": gaps.volumetric_fog,
        },
        "afterTheFirstSurface": {
            "blendedPartsLeftOut": gaps.blended_parts,
            "partsCastingNothing": gaps.parts_casting_nothing,
            "mappedPartsSimpler": gaps.mapped_parts,
            "morphingPartsUnmorphed": gaps.morphing_parts,
            "productShadedPartsSimpler": gaps.product_shaded_parts,
            "unlitPartsMatt": gaps.unlit_parts,
            "copyReach": gaps.copy_reach,
            "copiesDropped": gaps.copies_dropped,
        },
    }))
}

/// The layers of a reference's file.
const EMISSION: &str = "emission";
const LIGHT_ROWS: &str = "lightRows";
const AREA: &str = "area";
const INDIRECT: &str = "indirect";
const ERROR: &str = "error";
const DIRECT_ERROR: &str = "directError";

fn reference_image(light: &ReferenceLight) -> LinearImage {
    let mut image = LinearImage::new(light.width, light.height);
    let total = light.light(ReferencePart::Total);
    image.set_rgb("", Precision::Whole, &total);
    for (layer, part) in [
        (EMISSION, ReferencePart::Emission),
        (LIGHT_ROWS, ReferencePart::LightRows),
        (AREA, ReferencePart::Area),
        (INDIRECT, ReferencePart::Indirect),
    ] {
        image.set_rgb(layer, Precision::Half, &light.light(part));
    }
    image.set_rgb(ERROR, Precision::Half, &light.total_error);
    image.set_rgb(DIRECT_ERROR, Precision::Half, &light.direct_error);
    image.set("A", Precision::Half, light.coverage());
    image.set("absent.V", Precision::Half, light.absent());
    image.set("covered.V", Precision::Half, light.covered());
    image
}

/// What is read of a reference to compare with.
struct Reference {
    path: PathBuf,
    light: Vec<[f32; 3]>,
    error: Vec<f32>,
    absent: Vec<f32>,
    covered: Vec<f32>,
}

impl Reference {
    fn read(path: PathBuf, size: (u32, u32), lights_alone: bool) -> Result<Self, String> {
        let image = LinearImage::read_exr(&path)?;
        if (image.width, image.height) != size {
            return Err(format!(
                "{} is {} by {}, the frames {} by {}",
                path.display(),
                image.width,
                image.height,
                size.0,
                size.1
            ));
        }
        let layer = |name: &str| {
            image
                .rgb(name)
                .ok_or_else(|| format!("{} has no layer {name:?}", path.display()))
        };
        let light = if lights_alone {
            let mut light = layer(EMISSION)?;
            for (sum, more) in light.iter_mut().zip(layer(LIGHT_ROWS)?) {
                for (sum, more) in sum.iter_mut().zip(more) {
                    *sum += more;
                }
            }
            light
        } else {
            layer("")?
        };
        let error = layer(if lights_alone { DIRECT_ERROR } else { ERROR })?;
        let one = |name: &str| image.channel(name).map(<[f32]>::to_vec).unwrap_or_default();
        let (absent, covered) = (one("absent.V"), one("covered.V"));
        Ok(Self {
            light,
            error: error.iter().map(luminance).collect(),
            absent,
            covered,
            path,
        })
    }
}

/// The frame with the farthest block, and what belongs to it: its light, and
/// its own reference, which a moving view's next frame replaces.
struct WorstFrame {
    frame: u32,
    block: BlockError,
    light: Vec<[f32; 3]>,
    reference: PathBuf,
    /// The shares of the block whose own surface the ray scene lacks, or
    /// hides.
    absent: Option<f64>,
    covered: Option<f64>,
}

/// The measured frames' light, and how each lay from its reference.
pub struct Measured<'a> {
    arguments: &'a LightArguments,
    size: (u32, u32),
    first: u32,
    moving: bool,
    frames: LinearFrames,
    /// One for every frame that stands still.
    reference: Option<Reference>,
    errors: Vec<LinearError>,
    /// By region, each frame's error.
    region_errors: Vec<Vec<LinearError>>,
    worst: Option<WorstFrame>,
    /// Pixels that held no number, over all frames, and the first of them:
    /// its frame and place. They count as black.
    not_numbers: (u32, Option<(u32, u32, u32)>),
}

impl<'a> Measured<'a> {
    pub fn new(arguments: &'a LightArguments, first: u32, moving: bool) -> Self {
        Self {
            arguments,
            size: (0, 0),
            first,
            moving,
            frames: LinearFrames::new((0, 0)),
            reference: None,
            errors: Vec::new(),
            region_errors: vec![Vec::new(); arguments.regions.len()],
            worst: None,
            not_numbers: (0, None),
        }
    }

    /// Take the light of the frame just drawn.
    pub fn frame(&mut self, driver: &SceneDriver, frame: u32) -> Result<(), String> {
        let picture = driver
            .draw(|renderer, _| renderer.linear_picture())
            .0
            .ok_or("the frame drew no world to read")?;
        self.measure((picture.width, picture.height), &picture.light, frame)
    }

    fn measure(&mut self, size: (u32, u32), drawn: &[[f32; 4]], frame: u32) -> Result<(), String> {
        if self.frames.count() == 0 {
            self.size = size;
            self.frames = LinearFrames::new(size);
        }
        let light: Vec<[f32; 3]> = (0..)
            .zip(drawn)
            .map(|(at, &[r, g, b, _])| {
                let light = [r, g, b];
                if light.iter().all(|value| value.is_finite()) {
                    return light;
                }
                let (count, first) = &mut self.not_numbers;
                *count += 1;
                first.get_or_insert((frame, at % size.0, at / size.0));
                [0.0; 3]
            })
            .collect();
        self.frames.add(&light);
        let Some(path) = &self.arguments.compared else {
            return Ok(());
        };
        if self.moving || self.reference.is_none() {
            self.reference = Some(Reference::read(
                at_frame(path, frame),
                size,
                self.arguments.lights_alone,
            )?);
        }
        let reference = self.reference.as_ref().expect("read above");
        let compared = LinearComparison {
            size,
            reference: &reference.light,
            reference_error: Some(&reference.error),
        };
        self.errors.push(compared.over(&light, None));
        for (errors, region) in self.region_errors.iter_mut().zip(&self.arguments.regions) {
            errors.push(compared.over(&light, Some(region)));
        }
        if let Some(&block) = compared.worst_blocks(&light, 1).first() {
            let farther = self
                .worst
                .as_ref()
                .is_none_or(|held| block.difference() > held.block.difference());
            if farther {
                self.worst = Some(WorstFrame {
                    frame,
                    block,
                    light,
                    reference: reference.path.clone(),
                    absent: block_mean(&reference.absent, size, &block),
                    covered: block_mean(&reference.covered, size, &block),
                });
            }
        }
        Ok(())
    }

    /// Write what was asked for and report the errors.
    pub fn finish(self) -> Result<serde_json::Value, String> {
        let mean = self.frames.mean();
        let deviation = self.frames.deviation();
        let pixels = mean.len().max(1) as f64;
        let rms = (deviation.iter().map(|v| f64::from(*v).powi(2)).sum::<f64>() / pixels).sqrt();
        let light = mean.iter().map(|v| f64::from(luminance(v))).sum::<f64>() / pixels;
        let count = f64::from(self.frames.count().max(1));
        let mut report = json!({
            "frames": self.frames.count(),
            "firstFrame": self.first,
            "size": self.size,
            "lightsAlone": self.arguments.lights_alone,
            "light": light,
            "notNumbers": {
                "pixels": self.not_numbers.0,
                "first": self.not_numbers.1.map(|(frame, x, y)| {
                    json!({ "frame": frame, "x": x, "y": y })
                }),
            },
        });
        if !self.moving {
            report["noise"] = json!({
                // The root mean square of a pixel's deviation from frame to
                // frame, and what of it the mean keeps if they are
                // independent.
                "deviation": rms,
                "leftInTheMean": rms / count.sqrt(),
                "flashes": self.frames.flashes(WORST_BLOCKS).iter().map(|flash| json!({
                    "frame": flash.frame + self.first,
                    "x": flash.x,
                    "y": flash.y,
                    "shown": flash.shown,
                    "usual": flash.usual,
                })).collect::<Vec<_>>(),
            });
        }
        let exposure = self.reference.as_ref().map_or_else(
            || shown_exposure(&mean),
            |reference| shown_exposure(&reference.light),
        );
        if let Some(reference) = &self.reference {
            report["shownAt"] = json!(exposure);
            report["comparison"] = self.compared(reference, &mean);
        }
        if let Some(path) = &self.arguments.linear {
            let mut image = LinearImage::new(self.size.0, self.size.1);
            image.set_rgb("", Precision::Whole, &mean);
            image.set("deviation.V", Precision::Half, deviation);
            if let Some(worst) = &self.worst {
                image.set_rgb("worst", Precision::Half, &worst.light);
            }
            image.write_exr(path)?;
            write_png(
                &path.with_extension("png"),
                self.size,
                &shown(&mean, exposure),
            )?;
            if let (Some(reference), false) = (&self.reference, self.moving) {
                let map = |light: &[[f32; 3]]| error_map(light, &reference.light, 0.5 / exposure);
                write_png(&path.with_extension("error.png"), self.size, &map(&mean))?;
                if let Some(WorstFrame { light, .. }) = &self.worst {
                    let named = |kind: &str| path.with_extension(kind);
                    write_png(&named("worst.png"), self.size, &shown(light, exposure))?;
                    write_png(&named("worst-error.png"), self.size, &map(light))?;
                }
            }
            report["path"] = json!(path.display().to_string());
        }
        Ok(report)
    }

    fn compared(&self, reference: &Reference, mean: &[[f32; 3]]) -> serde_json::Value {
        let compared = LinearComparison {
            size: self.size,
            reference: &reference.light,
            reference_error: Some(&reference.error),
        };
        let still = |region: Option<&Region>| {
            // Frames that move share no pixels to average.
            (!self.moving).then(|| compared.over(mean, region))
        };
        json!({
            "reference": self.arguments.compared.as_ref().map(|path| path.display().to_string()),
            "meanFrame": still(None),
            "worstBlocks": (!self.moving).then(|| compared.worst_blocks(mean, WORST_BLOCKS)),
            "singleFrame": single_frame(&self.errors),
            "worstFrame": self.worst.as_ref().map(|worst| json!({
                "frame": worst.frame,
                "reference": worst.reference.display().to_string(),
                "block": worst.block,
                "absent": worst.absent,
                "covered": worst.covered,
            })),
            "regions": self.arguments.regions.iter().zip(&self.region_errors).map(
                |(region, errors)| json!({
                    "region": region,
                    "meanFrame": still(Some(region)),
                    "singleFrame": single_frame(errors),
                }),
            ).collect::<Vec<_>>(),
        })
    }
}

/// One frame's own error, of `errors` a frame each: the usual frame's and the
/// worst's. The relative ones are of the frames whose reference has light.
fn single_frame(errors: &[LinearError]) -> serde_json::Value {
    let mean = |values: &[f64]| {
        (!values.is_empty()).then(|| values.iter().sum::<f64>() / values.len() as f64)
    };
    let sorted = |mut values: Vec<f64>| {
        values.sort_by(f64::total_cmp);
        values
    };
    let of = |value: fn(&LinearError) -> f64| errors.iter().map(value).collect::<Vec<_>>();
    let rmse = sorted(of(|error| error.rmse));
    let relative_bias: Vec<f64> = errors.iter().filter_map(|e| e.relative_bias).collect();
    let relative_rmse = sorted(errors.iter().filter_map(|e| e.relative_rmse).collect());
    json!({
        "reference": mean(&of(|error| error.reference)),
        "luminanceBiasMean": mean(&of(|error| error.luminance_bias)),
        "rmseMedian": rmse.get(rmse.len() / 2),
        "rmseWorst": rmse.last(),
        "relativeBiasMean": mean(&relative_bias),
        "relativeRmseMedian": relative_rmse.get(relative_rmse.len() / 2),
        "relativeRmseWorst": relative_rmse.last(),
        "framesOfBlackReference": errors.len() - relative_rmse.len(),
    })
}

fn block_mean(map: &[f32], (width, height): (u32, u32), block: &BlockError) -> Option<f64> {
    let side = render_verify::linear::BLOCK;
    let (mut sum, mut count) = (0.0, 0.0);
    for y in block.y..(block.y + side).min(height) {
        for x in block.x..(block.x + side).min(width) {
            sum += f64::from(*map.get((y * width + x) as usize)?);
            count += 1.0;
        }
    }
    Some(sum / count)
}

/// The exposure that keeps `SHOWN_SHARE` of the lit pixels below white.
fn shown_exposure(light: &[[f32; 3]]) -> f32 {
    let mut lit: Vec<f32> = light.iter().map(luminance).filter(|v| *v > 0.0).collect();
    if lit.is_empty() {
        return 1.0;
    }
    let at = ((lit.len() - 1) as f64 * SHOWN_SHARE) as usize;
    let (_, brightest, _) = lit.select_nth_unstable_by(at, f32::total_cmp);
    1.0 / *brightest
}

fn write_png(path: &Path, (width, height): (u32, u32), rgba: &[u8]) -> Result<(), String> {
    std::fs::write(path, encode_png(width, height, rgba)?)
        .map_err(|error| format!("{}: {error}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn taken(flags: &[&str]) -> Result<LightArguments, String> {
        let mut light = LightArguments::default();
        let mut rest = flags.iter().map(|flag| (*flag).to_owned());
        while let Some(argument) = rest.next() {
            assert!(light.take(&argument, &mut rest)?, "{argument}");
        }
        Ok(light)
    }

    #[test]
    fn a_reference_takes_its_samples_in_batches() {
        let light = taken(&["--reference", "r.exr", "--reference-spp", "1000"]).unwrap();
        let request = light.request((64, 32));
        assert!(request.samples * request.batches >= 1000);
        assert!(request.batches >= 2);
        let direct = taken(&["--reference-direct", "--reference-batches", "4"]).unwrap();
        assert_eq!(direct.request((64, 32)).surfaces, 1);
        assert_eq!(direct.request((64, 32)).batches, 4);
    }

    #[test]
    fn moving_frames_need_a_reference_each() {
        let one = taken(&["--compare-reference", "r.exr"]).unwrap();
        assert!(one.check(60, false).is_ok());
        assert!(one.check(60, true).is_err());
        assert!(one.check(0, false).is_err());
        let each = taken(&["--compare-reference", "r-{frame}.exr"]).unwrap();
        assert!(each.check(60, true).is_ok());
        assert_eq!(
            at_frame(Path::new("r-{frame}.exr"), 7),
            PathBuf::from("r-0007.exr")
        );
        let few = taken(&["--variance-frames", "8"]).unwrap();
        assert_eq!(few.first_measured(60), 53);
        assert_eq!(few.first_measured(4), 1);
    }

    const SIZE: (u32, u32) = (32, 16);
    const PIXELS: usize = 512;

    /// A pose's reference, of one light, with the masks where its right block
    /// is.
    fn pose(light: [f32; 3], absent: f32, covered: f32) -> LinearImage {
        let mut image = LinearImage::new(SIZE.0, SIZE.1);
        image.set_rgb("", Precision::Whole, &[light; PIXELS]);
        image.set_rgb(ERROR, Precision::Whole, &[[0.0; 3]; PIXELS]);
        for (name, share) in [("absent.V", absent), ("covered.V", covered)] {
            let right = |at: usize| if at % 32 < 16 { 0.0 } else { share };
            image.set(name, Precision::Half, (0..PIXELS).map(right).collect());
        }
        image
    }

    /// The comparison of a moving view's frames, each of one light, with the
    /// references of its poses.
    fn moving(poses: &[LinearImage], lights: &[f32], flags: &[&str]) -> serde_json::Value {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("r-{frame}.exr");
        let mut arguments = taken(flags).unwrap();
        for (frame, pose) in (1..).zip(poses) {
            pose.write_exr(&at_frame(&path, frame)).unwrap();
        }
        arguments.compared = Some(path);
        let mut measured = Measured::new(&arguments, 1, true);
        for (frame, &light) in (1..).zip(lights) {
            let drawn = [[light, light, light, 1.0]; PIXELS];
            measured.measure(SIZE, &drawn, frame).unwrap();
        }
        measured.finish().unwrap()["comparison"].take()
    }

    #[test]
    fn a_moving_views_worst_frame_keeps_its_own_reference_and_masks() {
        // The left block is right in every frame; the first frame's is not
        // on the right, where only its own pose has a surface the rays lack.
        let mut first = pose([1.0; 3], 1.0, 0.5);
        let mut light = first.rgb("").unwrap();
        for (at, light) in light.iter_mut().enumerate() {
            if at % 32 >= 16 {
                *light = [5.0; 3];
            }
        }
        first.set_rgb("", Precision::Whole, &light);
        let second = pose([1.0; 3], 0.0, 0.0);
        let compared = moving(&[first, second], &[1.0, 1.0], &[]);
        let worst = &compared["worstFrame"];
        assert_eq!(
            (&worst["frame"], &worst["block"]["x"]),
            (&json!(1), &json!(16))
        );
        assert!(worst["reference"].as_str().unwrap().ends_with("r-0001.exr"));
        assert_eq!(
            (&worst["absent"], &worst["covered"]),
            (&json!(1.0), &json!(0.5))
        );
    }

    #[test]
    fn light_that_leaks_into_a_region_of_black_reference_is_an_error() {
        let shadow = ["--region", "shadow=0,0,16,16"];
        let black = || pose([0.0; 3], 0.0, 0.0);
        let compared = moving(&[black(), black()], &[1.0, 3.0], &shadow);
        for frames in [
            &compared["singleFrame"],
            &compared["regions"][0]["singleFrame"],
        ] {
            let of = |name: &str| frames[name].as_f64().unwrap();
            assert!((of("luminanceBiasMean") - 2.0).abs() < 1e-6, "{frames}");
            assert!((of("rmseWorst") - 3.0).abs() < 1e-6, "{frames}");
            for name in [
                "relativeBiasMean",
                "relativeRmseMedian",
                "relativeRmseWorst",
            ] {
                assert!(frames[name].is_null(), "{name}: {frames}");
            }
            assert_eq!(frames["framesOfBlackReference"], 2);
        }
        // Where one pose has light, the relative error is of that one.
        let compared = moving(&[black(), pose([1.0; 3], 0.0, 0.0)], &[1.0, 1.5], &shadow);
        let frames = &compared["regions"][0]["singleFrame"];
        assert!((frames["relativeBiasMean"].as_f64().unwrap() - 0.5).abs() < 1e-6);
        assert_eq!(frames["framesOfBlackReference"], 1);
    }

    #[test]
    fn a_region_is_a_name_and_four_numbers() {
        let light = taken(&["--region", "wall=10,20,30,40"]).unwrap();
        assert_eq!(light.regions[0].name, "wall");
        assert_eq!(light.regions[0].height, 40);
        assert!(taken(&["--region", "10,20,30,40"]).is_err());
        assert!(taken(&["--region", "wall=1,2,3"]).is_err());
    }
}
