use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LightShadowIntent {
    #[default]
    Disabled,
    Requested,
}

/// How a light's requested shadow renders (render-wgpu `shadows.rs`); the
/// default leaves every choice to the renderer.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LightShadowSettings {
    /// Texels on a side of each of the light's shadow layers: 256, 512,
    /// 1024 or 2048 (other values round up to one of them, at most 2048);
    /// 0 for the renderer's default for the light's kind.
    pub resolution: u32,
    /// Which requested shadows a shadow budget keeps: higher first, then
    /// nearer the camera.
    pub priority: i32,
    /// A wider, softer filter: 5×5 samples rather than 3×3.
    pub soft: bool,
    /// What an ambient light's square of sky is centred on, relative to the
    /// light's parent. Other kinds take their place from their descriptor.
    #[serde(default)]
    pub sky_centre: [f32; 3],
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum LightDescriptor {
    Ambient {
        color: [f32; 3],
        intensity: f32,
        enabled: bool,
        /// With a requested shadow, half the side of the square of sky the
        /// light looks down over, in metres; the renderer's default (32 m)
        /// when absent.
        #[serde(default)]
        range: Option<f32>,
        /// Requested: the light is the sky's, reaching a surface only where
        /// the sky above it is open (render-wgpu `shadows.rs`).
        shadow_intent: LightShadowIntent,
        #[serde(default)]
        shadow: LightShadowSettings,
    },
    /// Sky light from above and ground light from below, blended by how far
    /// a surface faces up: `color` is the sky's, `ground_color` the ground's.
    /// It casts no shadow.
    Hemisphere {
        color: [f32; 3],
        ground_color: [f32; 3],
        intensity: f32,
        enabled: bool,
    },
    Directional {
        color: [f32; 3],
        intensity: f32,
        enabled: bool,
        direction: [f32; 3],
        /// How far from the camera its requested shadow reaches; the
        /// renderer's default when absent (render-wgpu `shadows.rs`).
        range: Option<f32>,
        shadow_intent: LightShadowIntent,
        #[serde(default)]
        shadow: LightShadowSettings,
    },
    Point {
        color: [f32; 3],
        intensity: f32,
        enabled: bool,
        position: [f32; 3],
        range: Option<f32>,
        decay: f32,
        shadow_intent: LightShadowIntent,
        #[serde(default)]
        shadow: LightShadowSettings,
    },
    Spot {
        color: [f32; 3],
        intensity: f32,
        enabled: bool,
        position: [f32; 3],
        direction: [f32; 3],
        range: Option<f32>,
        decay: f32,
        outer_angle_radians: f32,
        penumbra: f32,
        shadow_intent: LightShadowIntent,
        #[serde(default)]
        shadow: LightShadowSettings,
    },
}

impl LightDescriptor {
    /// Checks a product's light. A light is trusted: this refuses only what
    /// would break the renderer, and returns what else it perceived, which
    /// the renderer draws as given.
    ///
    /// Refused: a non-finite colour, intensity, position, direction, range,
    /// decay or penumbra, a zero direction, a range at or below 0 and a spot
    /// angle at or below 0. Lights fit shadow cascades and clusters and feed
    /// auto exposure, so a NaN spoils the whole view and persists in its
    /// history: the shaders normalize the direction (`lighting.wgsl`), the
    /// penumbra's cosine bounds the cone's smoothstep, and the range and spot
    /// angle size the shadow projection (`shadows.rs`), which divides by a
    /// zero extent or field of view.
    ///
    /// Perceived: a negative colour, intensity or decay, a spot angle over
    /// 90 degrees and a penumbra outside 0 to 1. Colour and intensity have no
    /// upper bound: an HDR colour or a bright light is a look.
    pub fn validate(&self) -> Result<Option<LightDescriptorError>, LightDescriptorError> {
        let (color, intensity) = match self {
            Self::Ambient {
                color, intensity, ..
            }
            | Self::Hemisphere {
                color, intensity, ..
            }
            | Self::Directional {
                color, intensity, ..
            }
            | Self::Point {
                color, intensity, ..
            }
            | Self::Spot {
                color, intensity, ..
            } => (color, *intensity),
        };
        let mut perceived = validate_color(color)?;
        if !intensity.is_finite() {
            return Err(LightDescriptorError::InvalidIntensity);
        }
        if intensity < 0.0 {
            perceived.get_or_insert(LightDescriptorError::InvalidIntensity);
        }
        match self {
            Self::Ambient { range, shadow, .. } => {
                validate_position(shadow.sky_centre)?;
                if range.is_some_and(|value| !value.is_finite() || value <= 0.0) {
                    return Err(LightDescriptorError::InvalidRange);
                }
            }
            Self::Hemisphere { ground_color, .. } => {
                perceived = perceived.or(validate_color(ground_color)?);
            }
            Self::Directional {
                direction, range, ..
            } => {
                validate_direction(*direction)?;
                perceived = perceived.or(validate_range(*range)?);
            }
            Self::Point {
                position,
                range,
                decay,
                ..
            } => {
                validate_position(*position)?;
                perceived = perceived.or(validate_range(*range)?);
                perceived = perceived.or(validate_decay(*decay)?);
            }
            Self::Spot {
                position,
                direction,
                range,
                decay,
                outer_angle_radians,
                penumbra,
                ..
            } => {
                validate_position(*position)?;
                validate_direction(*direction)?;
                perceived = perceived.or(validate_range(*range)?);
                perceived = perceived.or(validate_decay(*decay)?);
                // The shadow projection divides by the half angle's sine,
                // which a zero or subnormal angle overflows.
                if !outer_angle_radians.is_normal() {
                    return Err(LightDescriptorError::InvalidSpotAngle);
                }
                // A wider cone lights the half space, and a negative one the
                // same cone; the shadow's field of view stops short of 180
                // degrees.
                if !(0.0..=std::f32::consts::FRAC_PI_2).contains(outer_angle_radians) {
                    perceived.get_or_insert(LightDescriptorError::InvalidSpotAngle);
                }
                // The inner cone's cosine is a smoothstep edge in the shading
                // and the probe bakes; an angle that overflows makes it NaN.
                if !(outer_angle_radians * (1.0 - penumbra)).is_finite() {
                    return Err(LightDescriptorError::InvalidPenumbra);
                }
                if !(0.0..=1.0).contains(penumbra) {
                    perceived.get_or_insert(LightDescriptorError::InvalidPenumbra);
                }
            }
        }
        Ok(perceived)
    }

    pub const fn shadow_settings(&self) -> LightShadowSettings {
        match self {
            Self::Ambient { shadow, .. }
            | Self::Directional { shadow, .. }
            | Self::Point { shadow, .. }
            | Self::Spot { shadow, .. } => *shadow,
            Self::Hemisphere { .. } => LightShadowSettings {
                resolution: 0,
                priority: 0,
                soft: false,
                sky_centre: [0.0; 3],
            },
        }
    }

    pub const fn shadow_intent(&self) -> LightShadowIntent {
        match self {
            Self::Ambient { shadow_intent, .. }
            | Self::Directional { shadow_intent, .. }
            | Self::Point { shadow_intent, .. }
            | Self::Spot { shadow_intent, .. } => *shadow_intent,
            Self::Hemisphere { .. } => LightShadowIntent::Disabled,
        }
    }
}

fn validate_position(position: [f32; 3]) -> Result<(), LightDescriptorError> {
    position
        .iter()
        .all(|value| value.is_finite())
        .then_some(())
        .ok_or(LightDescriptorError::InvalidPosition)
}

fn validate_direction(direction: [f32; 3]) -> Result<(), LightDescriptorError> {
    if !direction.iter().all(|value| value.is_finite()) {
        return Err(LightDescriptorError::InvalidDirection);
    }
    let length_squared = direction.iter().map(|value| value * value).sum::<f32>();
    (length_squared > f32::EPSILON)
        .then_some(())
        .ok_or(LightDescriptorError::InvalidDirection)
}

fn validate_color(color: &[f32; 3]) -> Result<Option<LightDescriptorError>, LightDescriptorError> {
    if !color.iter().all(|value| value.is_finite()) {
        return Err(LightDescriptorError::InvalidColor);
    }
    Ok(color
        .iter()
        .any(|value| *value < 0.0)
        .then_some(LightDescriptorError::InvalidColor))
}

/// A point, spot or directional light's range of 0 or less draws it
/// unranged in the shading; its shadow's far plane stays finite.
fn validate_range(
    range: Option<f32>,
) -> Result<Option<LightDescriptorError>, LightDescriptorError> {
    match range {
        Some(value) if !value.is_finite() => Err(LightDescriptorError::InvalidRange),
        Some(value) if value <= 0.0 => Ok(Some(LightDescriptorError::InvalidRange)),
        _ => Ok(None),
    }
}

/// A negative decay brightens with distance, which the attenuation's
/// floor keeps finite.
fn validate_decay(decay: f32) -> Result<Option<LightDescriptorError>, LightDescriptorError> {
    if !decay.is_finite() {
        return Err(LightDescriptorError::InvalidDecay);
    }
    Ok((decay < 0.0).then_some(LightDescriptorError::InvalidDecay))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LightDescriptorError {
    InvalidColor,
    InvalidIntensity,
    InvalidPosition,
    InvalidDirection,
    InvalidRange,
    InvalidDecay,
    InvalidSpotAngle,
    InvalidPenumbra,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_ordinary_light_kinds_validate() {
        let lights = [
            LightDescriptor::Ambient {
                color: [0.2, 0.3, 0.4],
                intensity: 0.5,
                enabled: true,
                shadow_intent: LightShadowIntent::Disabled,
                shadow: Default::default(),
                range: None,
            },
            LightDescriptor::Directional {
                color: [1.0, 0.9, 0.8],
                intensity: 2.0,
                enabled: true,
                direction: [-1.0, -2.0, -1.0],
                range: Some(80.0),
                shadow_intent: LightShadowIntent::Requested,
                shadow: Default::default(),
            },
            LightDescriptor::Point {
                color: [1.0, 0.4, 0.2],
                intensity: 4.0,
                enabled: true,
                position: [2.0, 3.0, 4.0],
                range: Some(12.0),
                decay: 2.0,
                shadow_intent: LightShadowIntent::Disabled,
                shadow: Default::default(),
            },
            LightDescriptor::Spot {
                color: [0.4, 0.6, 1.0],
                intensity: 6.0,
                enabled: true,
                position: [0.0, 8.0, 0.0],
                direction: [0.0, -1.0, 0.0],
                range: Some(20.0),
                decay: 2.0,
                outer_angle_radians: 0.7,
                penumbra: 0.25,
                shadow_intent: LightShadowIntent::Requested,
                shadow: Default::default(),
            },
        ];
        assert!(lights.iter().all(|light| light.validate() == Ok(None)));
    }

    #[test]
    fn bright_and_hdr_lights_are_accepted_negative_ones_perceived_and_non_finite_ones_refused() {
        let ambient = |color: [f32; 3], intensity: f32| LightDescriptor::Ambient {
            color,
            intensity,
            enabled: true,
            shadow_intent: LightShadowIntent::Disabled,
            shadow: Default::default(),
            range: None,
        };
        assert_eq!(ambient([4.0, 2.0, 1.0], 50_000.0).validate(), Ok(None));
        assert_eq!(
            ambient([1.0; 3], f32::NAN).validate(),
            Err(LightDescriptorError::InvalidIntensity)
        );
        assert_eq!(
            ambient([f32::INFINITY, 1.0, 1.0], 1.0).validate(),
            Err(LightDescriptorError::InvalidColor)
        );
        assert_eq!(
            ambient([-0.5, 1.0, 1.0], 1.0).validate(),
            Ok(Some(LightDescriptorError::InvalidColor))
        );
        assert_eq!(
            ambient([1.0; 3], -2.0).validate(),
            Ok(Some(LightDescriptorError::InvalidIntensity))
        );
    }

    #[test]
    fn a_ranged_light_below_zero_is_drawn_unranged_and_an_ambient_one_refused() {
        let point = |range| LightDescriptor::Point {
            color: [1.0; 3],
            intensity: 1.0,
            enabled: true,
            position: [0.0; 3],
            range: Some(range),
            decay: 2.0,
            shadow_intent: LightShadowIntent::Requested,
            shadow: Default::default(),
        };
        assert_eq!(
            point(0.0).validate(),
            Ok(Some(LightDescriptorError::InvalidRange))
        );
        assert_eq!(
            point(-4.0).validate(),
            Ok(Some(LightDescriptorError::InvalidRange))
        );
        assert_eq!(
            point(f32::INFINITY).validate(),
            Err(LightDescriptorError::InvalidRange)
        );
        let ambient = LightDescriptor::Ambient {
            color: [1.0; 3],
            intensity: 1.0,
            enabled: true,
            shadow_intent: LightShadowIntent::Requested,
            shadow: Default::default(),
            range: Some(0.0),
        };
        assert_eq!(ambient.validate(), Err(LightDescriptorError::InvalidRange));
    }

    #[test]
    fn a_spot_light_outside_its_ranges_is_drawn_as_given() {
        let spot = |decay: f32, outer_angle_radians: f32, penumbra: f32| LightDescriptor::Spot {
            color: [1.0; 3],
            intensity: 1.0,
            enabled: true,
            position: [0.0; 3],
            direction: [0.0, -1.0, 0.0],
            range: Some(10.0),
            decay,
            outer_angle_radians,
            penumbra,
            shadow_intent: LightShadowIntent::Requested,
            shadow: Default::default(),
        };
        assert_eq!(
            spot(-1.0, 0.5, 0.5).validate(),
            Ok(Some(LightDescriptorError::InvalidDecay))
        );
        assert_eq!(
            spot(2.0, 2.0, 0.5).validate(),
            Ok(Some(LightDescriptorError::InvalidSpotAngle))
        );
        assert_eq!(
            spot(2.0, 0.5, 1.5).validate(),
            Ok(Some(LightDescriptorError::InvalidPenumbra))
        );
        assert_eq!(
            spot(2.0, -0.5, 0.5).validate(),
            Ok(Some(LightDescriptorError::InvalidSpotAngle))
        );
        assert_eq!(
            spot(2.0, 0.0, 0.5).validate(),
            Err(LightDescriptorError::InvalidSpotAngle)
        );
        assert_eq!(
            spot(2.0, 1e-39, 0.5).validate(),
            Err(LightDescriptorError::InvalidSpotAngle)
        );
        assert_eq!(
            spot(2.0, 2.0, -3e38).validate(),
            Err(LightDescriptorError::InvalidPenumbra)
        );
        assert_eq!(
            spot(2.0, 0.5, f32::NAN).validate(),
            Err(LightDescriptorError::InvalidPenumbra)
        );
    }
}
