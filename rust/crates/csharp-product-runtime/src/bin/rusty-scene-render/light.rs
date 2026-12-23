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
            "sea": gaps.sea,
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
            "volumesLeftOut": gaps.volumes,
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

/// The measured frames' light, and how each lay from its reference.
pub struct Measured<'a> {
    arguments: &'a LightArguments,
    size: (u32, u32),
    first: u32,
    moving: bool,
    frames: LinearFrames,
    /// One for every frame that stands still.
    reference: Option<Reference>,
    errors: Vec<(LinearError, Option<BlockError>)>,
    /// By region, each frame's error.
    region_errors: Vec<Vec<LinearError>>,
    /// The frame with the farthest block, and its light.
    worst: Option<(u32, BlockError, Vec<[f32; 3]>)>,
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
        let size = (picture.width, picture.height);
        if self.frames.count() == 0 {
            self.size = size;
            self.frames = LinearFrames::new(size);
        }
        let light: Vec<[f32; 3]> = (0..)
            .zip(&picture.light)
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
        let block = compared.worst_blocks(&light, 1).first().copied();
        self.errors.push((compared.over(&light, None), block));
        for (errors, region) in self.region_errors.iter_mut().zip(&self.arguments.regions) {
            errors.push(compared.over(&light, Some(region)));
        }
        if let Some(block) = block {
            let farther = self
                .worst
                .as_ref()
                .is_none_or(|(_, held, _)| block.difference() > held.difference());
            if farther {
                self.worst = Some((frame, block, light));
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
            if let Some((_, _, worst)) = &self.worst {
                image.set_rgb("worst", Precision::Half, worst);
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
                if let Some((_, _, worst)) = &self.worst {
                    let named = |kind: &str| path.with_extension(kind);
                    write_png(&named("worst.png"), self.size, &shown(worst, exposure))?;
                    write_png(&named("worst-error.png"), self.size, &map(worst))?;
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
        // One frame's own error: the usual frame's and the worst's.
        let single = |errors: &[LinearError]| {
            let mut sorted: Vec<f64> = errors.iter().map(|error| error.relative_rmse).collect();
            sorted.sort_by(f64::total_cmp);
            json!({
                "relativeRmseMedian": sorted.get(sorted.len() / 2),
                "relativeRmseWorst": sorted.last(),
                "relativeBiasMean": errors.iter().map(|error| error.relative_bias).sum::<f64>()
                    / errors.len().max(1) as f64,
            })
        };
        let whole: Vec<LinearError> = self.errors.iter().map(|(error, _)| *error).collect();
        let still = |region: Option<&Region>| {
            // Frames that move share no pixels to average.
            (!self.moving).then(|| compared.over(mean, region))
        };
        json!({
            "reference": reference.path.display().to_string(),
            "meanFrame": still(None),
            "worstBlocks": (!self.moving).then(|| compared.worst_blocks(mean, WORST_BLOCKS)),
            "singleFrame": single(&whole),
            "worstFrame": self.worst.as_ref().map(|(frame, block, _)| {
                let inside = |map: &[f32]| block_mean(map, self.size, block);
                json!({
                    "frame": frame,
                    "block": block,
                    "absent": inside(&reference.absent),
                    "covered": inside(&reference.covered),
                })
            }),
            "regions": self.arguments.regions.iter().zip(&self.region_errors).map(
                |(region, errors)| json!({
                    "region": region,
                    "meanFrame": still(Some(region)),
                    "singleFrame": single(errors),
                }),
            ).collect::<Vec<_>>(),
        })
    }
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

    #[test]
    fn a_region_is_a_name_and_four_numbers() {
        let light = taken(&["--region", "wall=10,20,30,40"]).unwrap();
        assert_eq!(light.regions[0].name, "wall");
        assert_eq!(light.regions[0].height, 40);
        assert!(taken(&["--region", "10,20,30,40"]).is_err());
        assert!(taken(&["--region", "wall=1,2,3"]).is_err());
    }
}
