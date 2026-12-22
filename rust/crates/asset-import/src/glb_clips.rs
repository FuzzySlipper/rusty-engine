//! The animation clips of a GLB: what a clip descriptor and a rig signature
//! state of them. Playback decodes them itself, in `animation-pose`.

use std::collections::{BTreeMap, BTreeSet};

use gltf::animation::{util::ReadOutputs, Interpolation, Property};

use crate::glb_mesh::{all_finite, check_name, embedded_blob, fault, unit_quaternion, SceneNode};
use crate::import_mode::ImportMode;
use crate::{glb_document::ParsedGltf, ImportCode, ImportDiagnostic};

const TICKS_PER_SECOND: u64 = 1_000_000;
const MAX_DURATION_TICKS: u64 = 3_600 * TICKS_PER_SECOND;
/// Keyframe timestamps one GLB's clips hold together (every channel's input
/// accessor, counted per channel). With the value budget below this bounds
/// what decoding a GLB's clips costs. Clip and channel counts are not
/// limited: a game character with 50 to 80 joints and several hundred clips
/// of a few seconds at 30 fps is one GLB (a 60-joint, 715-clip guard is about
/// 2.6 million keyframes and 9.5 million values). A larger animation set
/// splits into clip packs, which have no total limit.
const MAX_KEYFRAMES: usize = 16_000_000;
/// Output components (3 per translation or scale key, 4 per rotation key,
/// tripled for cubic splines) one GLB's clips hold together: at most 128 MiB
/// as the pose evaluation keeps them.
const MAX_VALUES: usize = 32_000_000;

pub(crate) struct Clip {
    pub(crate) name: String,
    pub(crate) duration_seconds: f32,
    pub(crate) channels: usize,
    pub(crate) keyframes: usize,
    /// Each translation channel's target node and its values.
    pub(crate) translations: Vec<(usize, Vec<[f64; 3]>)>,
}

/// Reads the clips, whose channels target `nodes`. `required` perceives a
/// document without any.
pub(crate) fn read_clips(
    parsed: &ParsedGltf<'_>,
    nodes: &[SceneNode<'_>],
    required: bool,
    mode: &mut ImportMode,
) -> Result<Vec<Clip>, ImportDiagnostic> {
    let blob = embedded_blob(parsed)?;
    if required && parsed.document.animations().next().is_none() {
        mode.perceived(fault(
            ImportCode::InvalidAnimation,
            "source.animations",
            "a clip pack needs at least one named clip",
        ))?;
    }
    let nodes: BTreeMap<usize, &SceneNode<'_>> =
        nodes.iter().map(|node| (node.node.index(), node)).collect();
    let mut names = BTreeSet::new();
    let (mut keyframes, mut components) = (0usize, 0usize);
    let mut clips = Vec::new();
    for animation in parsed.document.animations() {
        let path = format!("source.animations[{}]", animation.index());
        check_name(animation.name(), || format!("{path}.name"), mode)?;
        let Some(name) = animation.name() else {
            // The renderer plays a clip by its glTF name, so a trusted
            // import leaves out a clip without one: nothing could play it.
            mode.perceived(fault(
                ImportCode::InvalidAnimation,
                format!("{path}.name"),
                "every imported animation clip must have a stable non-empty name",
            ))?;
            continue;
        };
        if !names.insert(name) {
            // A trusted import lists both; the renderer plays one of them.
            mode.perceived(fault(
                ImportCode::InvalidAnimation,
                format!("{path}.name"),
                format!("duplicate animation clip name {name:?}"),
            ))?;
        }
        let mut clip = Clip {
            name: name.to_owned(),
            duration_seconds: 0.0,
            channels: 0,
            keyframes: 0,
            translations: Vec::new(),
        };
        let mut duration = 0u64;
        let mut targets = BTreeSet::new();
        for channel in animation.channels() {
            let path = format!("{path}.channels[{}]", channel.index());
            let property = channel.target().property();
            let target = channel.target().node().index();
            // A trusted import leaves out a channel it has no target for.
            let Some(node) = nodes.get(&target) else {
                mode.perceived(fault(
                    ImportCode::InvalidAnimation,
                    format!("{path}.target.node"),
                    "animation channel targets a node outside the selected scene",
                ))?;
                continue;
            };
            // A trusted import keeps both channels and the matrix node's
            // channel; nothing it measures samples them.
            if !targets.insert((target, property as u8)) {
                mode.perceived(fault(
                    ImportCode::InvalidAnimation,
                    format!("{path}.target"),
                    "one clip cannot define duplicate channels for one node property",
                ))?;
            }
            let morphs = property == Property::MorphTargetWeights;
            if node.matrix && !morphs {
                mode.perceived(fault(
                    ImportCode::UnsupportedFeature,
                    format!("{path}.target.node"),
                    "TRS animation of a matrix-authored node is not supported",
                ))?;
            }
            if morphs && node.morph_weights.is_empty() {
                // ... and leaves out weights for no targets.
                mode.perceived(fault(
                    ImportCode::InvalidAnimation,
                    format!("{path}.target.path"),
                    "weight channel targets a node without morph targets",
                ))?;
                continue;
            }
            let sampler = channel.sampler();
            let keys = sampler.input().count();
            if keys == 0 {
                // ... and a channel without keys, which has no end.
                mode.perceived(fault(
                    ImportCode::InvalidAnimation,
                    format!("{path}.sampler.input"),
                    "animation channel contains no timestamps",
                ))?;
                continue;
            }
            let cubic = sampler.interpolation() == Interpolation::CubicSpline;
            let (per_key, width) = match property {
                Property::Translation | Property::Scale => (1, 3),
                Property::Rotation => (1, 4),
                Property::MorphTargetWeights => (node.morph_weights.len(), 1),
            };
            let outputs = keys
                .saturating_mul(if cubic { 3 } else { 1 })
                .saturating_mul(per_key);
            keyframes = keyframes.saturating_add(keys);
            if keyframes > MAX_KEYFRAMES {
                mode.perceived(fault(
                    ImportCode::ResourceLimit,
                    "source.animations",
                    format!("total keyframe count exceeds {MAX_KEYFRAMES}"),
                ))?;
            }
            components = components.saturating_add(outputs.saturating_mul(width));
            if components > MAX_VALUES {
                mode.perceived(fault(
                    ImportCode::ResourceLimit,
                    "source.animations.values",
                    format!("total output component count exceeds {MAX_VALUES}"),
                ))?;
            }
            if sampler.output().count() != outputs {
                // Nothing a trusted import measures samples the values.
                mode.perceived(fault(
                    ImportCode::MalformedSource,
                    format!("{path}.sampler.output"),
                    format!(
                        "accessor count must be {outputs}; found {}",
                        sampler.output().count()
                    ),
                ))?;
            }
            let reader = channel.reader(|_| Some(blob));
            let times = reader.read_inputs().ok_or_else(|| {
                fault(
                    ImportCode::MalformedSource,
                    format!("{path}.sampler.input"),
                    "animation input accessor could not be read",
                )
            })?;
            let end = if mode.checks_each_value() {
                check_times(times, &path)?
            } else {
                times.last().map(ticks)
            };
            duration = duration.max(end.unwrap_or(0));
            // Only translations are kept; the rest are read to check them.
            if mode.checks_each_value() || property == Property::Translation {
                let values = reader.read_outputs().ok_or_else(|| {
                    fault(
                        ImportCode::MalformedSource,
                        format!("{path}.sampler.output"),
                        "animation output accessor could not be read",
                    )
                })?;
                if let Some(translations) = read_values(values, cubic, &path, mode)? {
                    clip.translations.push((target, translations));
                }
            }
            clip.channels += 1;
            clip.keyframes += keys;
        }
        if clip.channels == 0 {
            // A trusted import lists the clip, which moves nothing.
            mode.perceived(fault(
                ImportCode::InvalidAnimation,
                format!("{path}.channels"),
                "animation clip contains no channels",
            ))?;
        }
        clip.duration_seconds = duration as f32 / TICKS_PER_SECOND as f32;
        clips.push(clip);
    }
    Ok(clips)
}

/// A key's time in ticks, saturating.
fn ticks(seconds: f32) -> u64 {
    (f64::from(seconds) * TICKS_PER_SECOND as f64).round() as u64
}

/// The last key's time. Each is refused unless the keys are finite,
/// non-negative, strictly increasing and stay distinct and within the longest
/// clip once quantized.
fn check_times(
    times: impl Iterator<Item = f32>,
    path: &str,
) -> Result<Option<u64>, ImportDiagnostic> {
    let mut last = None;
    for (index, seconds) in times.enumerate() {
        let tick = ticks(seconds);
        if !seconds.is_finite() || seconds < 0.0 || last.is_some_and(|last| tick <= last) {
            return Err(fault(
                ImportCode::InvalidAnimation,
                format!("{path}.sampler.input[{index}]"),
                "animation timestamps must be finite, non-negative, and strictly increasing in microseconds",
            ));
        }
        if tick > MAX_DURATION_TICKS {
            return Err(fault(
                ImportCode::ResourceLimit,
                format!("{path}.sampler.input[{index}]"),
                format!("timestamp exceeds {MAX_DURATION_TICKS} microseconds"),
            ));
        }
        last = Some(tick);
    }
    Ok(last)
}

/// A channel's values when they are translations, all checked by a tool.
fn read_values(
    outputs: ReadOutputs<'_>,
    cubic: bool,
    path: &str,
    mode: &ImportMode,
) -> Result<Option<Vec<[f64; 3]>>, ImportDiagnostic> {
    let checked = mode.checks_each_value();
    let (finite, translations) = match outputs {
        ReadOutputs::Translations(values) => {
            let values: Vec<_> = values.map(|value| value.map(f64::from)).collect();
            (!checked || all_finite(&values), Some(values))
        }
        ReadOutputs::Scales(values) => (
            values.flatten().all(|component| component.is_finite()),
            None,
        ),
        ReadOutputs::Rotations(values) => (
            // A cubic spline's tangents are not rotations.
            values.into_f32().enumerate().all(|(index, value)| {
                value.iter().all(|component| component.is_finite())
                    && ((cubic && index % 3 != 1)
                        || unit_quaternion(value.map(f64::from)).is_some())
            }),
            None,
        ),
        ReadOutputs::MorphTargetWeights(values) => {
            (values.into_f32().all(|weight| weight.is_finite()), None)
        }
    };
    if !finite {
        return Err(fault(
            ImportCode::InvalidAnimation,
            format!("{path}.sampler.output"),
            "animation output must contain finite values, and rotations with a length",
        ));
    }
    Ok(translations)
}
