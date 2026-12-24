//! Canonical facts the runtime hands the renderer.
//!
//! These values describe view composition (cameras, render targets, views and
//! presentations) and render output jobs. They do not assign gameplay meaning,
//! choose storage policy, or provide a generic command protocol.

#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};

/// The longest side of an offscreen target: wgpu's default
/// `max_texture_dimension_2d`, which every supported adapter meets.
pub const MAX_RENDERER_TARGET_DIMENSION: u32 = 8_192;
/// The pixels one composition's offscreen targets hold together.
const MAX_RENDERER_TARGET_PIXELS: u64 = 8_388_608;

/// How a running world's presentation time moves between committed calls:
/// frames draw at the committed time plus what host time has owed the world
/// since, up to two and a half steps past it, so what moves with presentation time
/// (clouds, wind sway, product shaders' `frame.time`) moves every frame
/// rather than once per step, and by as much as the time between the frames.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PresentationLead {
    /// World seconds realtime admission already owed when the call observed
    /// host time: up to a step and a quarter.
    pub owed_seconds: f64,
    /// World seconds per host second (the gameplay rate).
    pub rate: f64,
    /// One fixed step, in seconds.
    pub step_seconds: f64,
    /// The host observation `owed_seconds` was measured at (host monotonic
    /// nanoseconds). A later call that brings the same one, such as a debug
    /// command between observations, leaves the frames' clock running from
    /// where that observation's call anchored it.
    pub observed_ns: u64,
}

impl PresentationLead {
    /// World seconds past the committed time a frame shows, `since` host
    /// seconds after the call.
    pub fn ahead(&self, since: f64) -> f64 {
        (self.owed_seconds + since.max(0.0) * self.rate).min(self.furthest())
    }

    /// The furthest a frame runs past the committed time: two and a half
    /// steps. A call can leave a step and a quarter owed, and the next comes a
    /// step after it, or a little later. At a limit of one step in all the
    /// frames' time stands still for as long as was owed, at every call, and
    /// frames shown evenly move unevenly (#12329).
    pub fn furthest(&self) -> f64 {
        2.5 * self.step_seconds
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RendererCameraPose {
    pub position: [f64; 3],
    pub pitch_degrees: f64,
    pub yaw_degrees: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RendererCameraBasis {
    pub forward: [f64; 3],
    pub right: [f64; 3],
    pub up: [f64; 3],
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum RendererCameraProjection {
    Perspective {
        #[serde(rename = "fovYDegrees")]
        fov_y_degrees: f64,
        near: f64,
        far: f64,
    },
    Orthographic {
        #[serde(rename = "verticalSize")]
        vertical_size: f64,
        near: f64,
        far: f64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RendererCameraInterpolation {
    Position,
    Pose,
}

/// Renderer-owned retained sampling metadata for an opt-in camera update.
/// Camera state remains authoritative at its published descriptor; this only
/// describes how the host may present it between product updates.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RendererCameraMotion {
    pub sample_id: String,
    pub sample_time_seconds: f64,
    pub delay_seconds: f64,
    pub interpolation: RendererCameraInterpolation,
    pub cut: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RendererCompositionCamera {
    pub id: String,
    pub pose: RendererCameraPose,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub basis: Option<RendererCameraBasis>,
    pub projection: RendererCameraProjection,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub motion: Option<RendererCameraMotion>,
    /// The viewmodel layer's vertical field of view in degrees; 0 (the
    /// default) draws it with the camera's own projection.
    #[serde(
        default,
        skip_serializing_if = "is_zero",
        rename = "viewmodelFovYDegrees"
    )]
    pub viewmodel_fov_y_degrees: f64,
}

impl RendererCompositionCamera {
    /// The camera's axes in the world: right, up, and the way it looks.
    /// Yaw 0 looks down -z, positive yaw turns toward +x and positive pitch
    /// looks up; an explicit basis overrides yaw and pitch. Realizers place
    /// their views by the same axes.
    pub fn axes(&self) -> [[f64; 3]; 3] {
        fn normalized(v: [f64; 3]) -> Option<[f64; 3]> {
            let length = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
            (length > 1e-12).then(|| v.map(|c| c / length))
        }
        fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
            [
                a[1] * b[2] - a[2] * b[1],
                a[2] * b[0] - a[0] * b[2],
                a[0] * b[1] - a[1] * b[0],
            ]
        }
        match &self.basis {
            Some(basis) => {
                let forward = normalized(basis.forward).unwrap_or([0.0, 0.0, -1.0]);
                let right = normalized(cross(forward, basis.up)).unwrap_or([1.0, 0.0, 0.0]);
                [right, cross(right, forward), forward]
            }
            None => {
                let (sin_yaw, cos_yaw) = self.pose.yaw_degrees.to_radians().sin_cos();
                let (sin_pitch, cos_pitch) = self.pose.pitch_degrees.to_radians().sin_cos();
                [
                    [cos_yaw, 0.0, sin_yaw],
                    [-sin_pitch * sin_yaw, cos_pitch, sin_pitch * cos_yaw],
                    [sin_yaw * cos_pitch, sin_pitch, -cos_yaw * cos_pitch],
                ]
            }
        }
    }
}

fn is_zero(value: &f64) -> bool {
    *value == 0.0
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RendererTargetColor {
    Rgba8Srgb,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RendererTargetDepth {
    Depth24,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RendererTargetSampling {
    Linear,
    Nearest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RendererCompositionTarget {
    pub id: String,
    pub revision: u64,
    pub width: u32,
    pub height: u32,
    pub color: RendererTargetColor,
    pub depth: RendererTargetDepth,
    pub sampling: RendererTargetSampling,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RendererViewport {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum RendererViewTarget {
    Primary,
    Offscreen {
        #[serde(rename = "targetId")]
        target_id: String,
        #[serde(rename = "targetRevision")]
        target_revision: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RendererCompositionView {
    pub id: String,
    pub camera_id: String,
    pub target: RendererViewTarget,
    pub viewport: RendererViewport,
    pub order: u64,
    /// A product UI element this primary view follows: while the page
    /// reports a rect under this name, the view draws there instead of at
    /// `viewport`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub viewport_anchor: Option<String>,
}

/// Named rects the product UI reports for anchored views, normalized to the
/// presentation surface like [`RendererViewport`].
pub type RendererViewportAnchors = std::collections::BTreeMap<String, RendererViewport>;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RendererCompositionPresentation {
    pub id: String,
    pub source_target_id: String,
    pub source_target_revision: u64,
    pub destination: RendererPrimaryDestination,
    pub order: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RendererPrimaryDestination {
    pub kind: RendererPrimaryDestinationKind,
    pub viewport: RendererViewport,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RendererPrimaryDestinationKind {
    Primary,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RendererViewComposition {
    pub cameras: Vec<RendererCompositionCamera>,
    pub targets: Vec<RendererCompositionTarget>,
    pub views: Vec<RendererCompositionView>,
    pub presentations: Vec<RendererCompositionPresentation>,
}

// Whoever admits a fact checks it with these where it enters: the C# camera
// service checks a product's camera, target or view once, not the whole
// composition after each change.
//
// A product's camera is trusted. These refuse only what would break the
// renderer: a non-finite or degenerate pose or projection makes a non-finite
// view or projection matrix, which persists in temporal history and auto
// exposure after the product fixes it and spoils the light clusters'
// ln(far / near) and the shadow cascades for the whole view (InvalidNumber),
// a non-finite viewport edge escapes the renderer's clamp to its surface and
// makes a scissor rectangle past it (InvalidNumber), and a target extent
// outside 1..=MAX_RENDERER_TARGET_DIMENSION is a wgpu texture validation
// error (InvalidDimension); each wgpu validation error panics. Anything else
// they perceive the renderer draws as given, clamping a viewport to its
// surface and substituting an axis for a zero one, so the service warns and
// goes on (OutOfRange, LimitExceeded).

/// Finite once the renderer narrows it to `f32`, as it draws: a finite
/// `f64` past `f32::MAX` becomes infinite there.
fn drawn_finite(value: f64) -> bool {
    (value as f32).is_finite()
}

impl RendererCameraPose {
    pub fn validate(&self) -> Result<(), RendererHostContractError> {
        if self.position.into_iter().all(drawn_finite)
            && drawn_finite(self.pitch_degrees)
            && drawn_finite(self.yaw_degrees)
        {
            Ok(())
        } else {
            Err(RendererHostContractError::InvalidNumber)
        }
    }
}

impl RendererCameraBasis {
    pub fn validate(&self) -> Result<(), RendererHostContractError> {
        let values = self.forward.into_iter().chain(self.right).chain(self.up);
        if !values.clone().all(drawn_finite) {
            return Err(RendererHostContractError::InvalidNumber);
        }
        let length = |axis: [f64; 3]| axis.into_iter().map(|value| value * value).sum::<f64>();
        // The renderer looks down -Z and takes +X across for a zero axis.
        if length(self.forward) > f64::EPSILON && length(self.up) > f64::EPSILON {
            Ok(())
        } else {
            Err(RendererHostContractError::OutOfRange)
        }
    }
}

impl RendererCameraProjection {
    pub fn validate(&self) -> Result<(), RendererHostContractError> {
        let (measure, near, far) = match *self {
            RendererCameraProjection::Perspective {
                fov_y_degrees,
                near,
                far,
            } => (fov_y_degrees, near, far),
            RendererCameraProjection::Orthographic {
                vertical_size,
                near,
                far,
            } => (vertical_size, near, far),
        };
        // As the renderer narrows them to `f32`, where planes a hair apart
        // in `f64` meet and divide by zero.
        let (measure, near, far) = (measure as f32, near as f32, far as f32);
        if !(measure.is_finite()
            && measure != 0.0
            && near.is_finite()
            && near > 0.0
            && far.is_finite()
            && far > near)
        {
            return Err(RendererHostContractError::InvalidNumber);
        }
        // A negative field of view or height draws the view mirrored.
        if measure > 0.0 {
            Ok(())
        } else {
            Err(RendererHostContractError::OutOfRange)
        }
    }
}

impl RendererViewport {
    /// The renderer clamps a viewport to its surface, with at least one pixel
    /// each way, so one outside 0..1 or empty is drawn clamped. A
    /// non-finite edge escapes that clamp (`min` and `max` pass over NaN) and
    /// makes a scissor rectangle past the surface, a wgpu validation error.
    pub fn validate(&self) -> Result<(), RendererHostContractError> {
        if ![self.x, self.y, self.width, self.height]
            .into_iter()
            .all(drawn_finite)
        {
            return Err(RendererHostContractError::InvalidNumber);
        }
        if self.x >= 0.0
            && self.y >= 0.0
            && self.width > 0.0
            && self.height > 0.0
            && self.x + self.width <= 1.0
            && self.y + self.height <= 1.0
        {
            Ok(())
        } else {
            Err(RendererHostContractError::OutOfRange)
        }
    }
}

impl RendererCompositionTarget {
    pub fn validate(&self) -> Result<(), RendererHostContractError> {
        if self.width == 0
            || self.height == 0
            || self.width > MAX_RENDERER_TARGET_DIMENSION
            || self.height > MAX_RENDERER_TARGET_DIMENSION
        {
            return Err(RendererHostContractError::InvalidDimension);
        }
        Ok(())
    }
}

/// The offscreen targets one composition names fit the renderer's pixel
/// budget together. Over it, they are allocated anyway.
pub fn validate_target_pixels<'a>(
    targets: impl IntoIterator<Item = &'a RendererCompositionTarget>,
) -> Result<(), RendererHostContractError> {
    let mut pixels = 0_u64;
    for target in targets {
        pixels = pixels
            .checked_add(u64::from(target.width) * u64::from(target.height))
            .ok_or(RendererHostContractError::LimitExceeded)?;
    }
    if pixels > MAX_RENDERER_TARGET_PIXELS {
        return Err(RendererHostContractError::LimitExceeded);
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RendererHostContractError {
    /// Perceived: the renderer goes on past it.
    LimitExceeded,
    /// Perceived: the renderer goes on past it.
    OutOfRange,
    /// Refused: a non-finite view or projection matrix.
    InvalidNumber,
    /// Refused: a wgpu texture extent.
    InvalidDimension,
}

impl RendererHostContractError {
    /// Whether the renderer would break on what was perceived, so the
    /// request is refused rather than warned of.
    pub fn refuses(&self) -> bool {
        matches!(self, Self::InvalidNumber | Self::InvalidDimension)
    }
}

mod render_output;
pub use render_output::*;

#[cfg(test)]
mod tests {
    use super::PresentationLead;

    /// Frames 23.7 ms apart over 60 Hz calls show times 23.7 ms apart,
    /// however much of a step the calls find owed.
    #[test]
    fn evenly_spaced_frames_show_evenly_spaced_times() {
        const STEP: f64 = 1.0 / 60.0;
        const FRAME: f64 = 0.0237;
        for owed_steps in [0.0, 0.5, 0.95, 1.25] {
            let lead = PresentationLead {
                owed_seconds: owed_steps * STEP,
                rate: 1.0,
                step_seconds: STEP,
                observed_ns: 0,
            };
            let shown = |frame: u32| {
                let at = f64::from(frame) * FRAME;
                let call = (at / STEP).floor();
                call * STEP + lead.ahead(at - call * STEP)
            };
            for frame in 1..200 {
                let step = shown(frame) - shown(frame - 1);
                assert!((step - FRAME).abs() < 1e-9, "{owed_steps} owed: {step}");
            }
        }
    }
}
