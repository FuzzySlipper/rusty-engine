use serde::{Deserialize, Serialize};

use crate::{
    AnimatedMeshAsset, AnimatedMeshPlaybackCommand, LightDescriptor, MaterialInstanceParameters,
    MeshPayloadDescriptor, RenderMaterialDescriptor, ShaderDescriptor, SpriteAtlasDescriptor,
    SpriteInstanceDescriptor, StaticMeshAsset, StaticMeshInstanceDescriptor, TextureDescriptor,
};

/// Authored camera-relative sky presentation.
///
/// The referenced retained texture is interpreted as one equirectangular
/// panorama. It contributes no environment lighting, collision, or picking.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SkyBackgroundDescriptor {
    pub texture: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blend: Option<SkyBackgroundBlend>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SkyBackgroundBlend {
    pub texture: String,
    pub amount: f32,
}

impl SkyBackgroundDescriptor {
    pub fn validate(&self) -> Result<(), crate::RenderAssetError> {
        crate::validate_asset_id(&self.texture, crate::RenderAssetKind::Texture)?;
        if let Some(blend) = &self.blend {
            crate::validate_asset_id(&blend.texture, crate::RenderAssetKind::Texture)?;
            if !blend.amount.is_finite() || !(0.0..=1.0).contains(&blend.amount) {
                return Err(crate::RenderAssetError::InvalidSkyBlendAmount);
            }
        }
        Ok(())
    }
}

/// What a product's environment value's check found. Product requests are
/// trusted, so a finite value outside the range a field documents is drawn
/// as given and named here (`Ok(Some)`), to warn of once. A value is
/// refused (`Err`) where going on would break: any value that is not
/// finite, since the retained description keeps it and a scene snapshot
/// cannot write it as JSON, besides what state the renderer keeps (auto
/// exposure, the cloud and volumetric fog histories, the fog regions'
/// cells, the sky's light capture with the probe bake and the ray-traced
/// light cache that read it) would hold; a finite value those divide by or
/// overflow on; and a count past what a draw or texture holds. Upper bounds
/// are a look the product chooses, not a limit.
pub type EnvironmentCheck = Result<Option<&'static str>, &'static str>;

/// The first of `perceived` whose condition holds.
fn first_perceived(perceived: &[(bool, &'static str)]) -> Option<&'static str> {
    perceived
        .iter()
        .find_map(|&(holds, what)| holds.then_some(what))
}

fn finite(values: &[f32]) -> bool {
    values.iter().all(|value| value.is_finite())
}

fn negative(values: &[f32]) -> bool {
    values.iter().any(|value| *value < 0.0)
}

/// Distance fog over everything drawn in the world (not the background),
/// blended toward `color` after exposure and tone mapping, by distance from
/// the camera.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum FogDescriptor {
    /// None before `start`, full at `end` and beyond.
    Linear {
        color: [f32; 3],
        start: f32,
        end: f32,
    },
    /// Remaining visibility `exp(-density × distance)`.
    Exponential { color: [f32; 3], density: f32 },
    /// Remaining visibility `exp(-(density × distance)²)`.
    ExponentialSquared { color: [f32; 3], density: f32 },
}

impl FogDescriptor {
    pub fn color(&self) -> [f32; 3] {
        match self {
            Self::Linear { color, .. }
            | Self::Exponential { color, .. }
            | Self::ExponentialSquared { color, .. } => *color,
        }
    }

    /// Refuses a value that is not finite. A negative colour, linear fog
    /// that is not `0 <= start < end` and exponential fog whose density is
    /// not above 0 are drawn as given: each frame's finish fogs with them.
    pub fn check(&self) -> EnvironmentCheck {
        let (in_range, values) = match *self {
            Self::Linear { start, end, .. } => (start >= 0.0 && end > start, [start, end]),
            Self::Exponential { density, .. } | Self::ExponentialSquared { density, .. } => {
                (density > 0.0, [density, density])
            }
        };
        if !finite(&self.color()) || !finite(&values) {
            return Err("fog values must be finite");
        }
        Ok(first_perceived(&[
            (negative(&self.color()), "the fog colour is negative"),
            (
                !in_range,
                "linear fog is not 0 <= start < end, or exponential fog's density is not above 0",
            ),
        ]))
    }
}

/// How lit colour maps to the output: a linear exposure multiplier, then an
/// operator. The background is not tone mapped.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ToneMappingDescriptor {
    pub operator: ToneMappingOperator,
    pub exposure: f32,
}

impl ToneMappingDescriptor {
    /// Exposure 1 and no operator: colour is clamped as the target encodes it.
    pub const NONE: Self = Self {
        operator: ToneMappingOperator::None,
        exposure: 1.0,
    };
}

impl Default for ToneMappingDescriptor {
    fn default() -> Self {
        Self::NONE
    }
}

/// Bloom: the world's light above `threshold` (a soft knee below it)
/// spreads into a glow added at `intensity` (0 or more) before exposure and
/// tone mapping.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BloomDescriptor {
    pub threshold: f32,
    pub intensity: f32,
}

impl BloomDescriptor {
    /// Refuses a value that is not finite. A negative threshold is drawn as
    /// given, and an intensity at or below 0 is no bloom.
    pub fn check(&self) -> EnvironmentCheck {
        if !finite(&[self.threshold, self.intensity]) {
            return Err("bloom values must be finite");
        }
        Ok(first_perceived(&[(
            self.threshold < 0.0,
            "the bloom threshold is negative",
        )]))
    }
}

/// Auto exposure: the exposure scale moves toward the one that brings the
/// world's log-average luminance to `target_luminance`, within
/// `min_exposure..=max_exposure`, closing `1 - e^(-speed·t)` of the gap in
/// `t` presentation seconds. The tone mapping exposure multiplies it. A
/// world lit darker than middle grey by design sets a target near its own
/// sunlit average, so only what is darker than that adapts.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AutoExposureDescriptor {
    pub speed: f32,
    pub min_exposure: f32,
    pub max_exposure: f32,
    /// Snapshots written before it aim at middle grey.
    #[serde(default = "AutoExposureDescriptor::middle_grey")]
    pub target_luminance: f32,
}

impl AutoExposureDescriptor {
    /// The luminance a world is exposed to by photographic convention.
    pub const MIDDLE_GREY: f32 = 0.18;

    fn middle_grey() -> f32 {
        Self::MIDDLE_GREY
    }

    /// Refuses a value that is not finite and a negative speed, which
    /// extrapolates the adapted exposure, kept from frame to frame
    /// (`post.wgsl` `fs_adapt`), toward infinity. A speed of 0 (the exposure
    /// holds), a target or range end at or below 0 (the adaptation floors
    /// the exposure it moves toward at 1e-6) and a range out of order are
    /// drawn as given.
    pub fn check(&self) -> EnvironmentCheck {
        if !finite(&[
            self.speed,
            self.target_luminance,
            self.min_exposure,
            self.max_exposure,
        ]) || self.speed < 0.0
        {
            return Err("auto exposure values must be finite and its speed not negative");
        }
        Ok(first_perceived(&[
            (
                self.speed == 0.0,
                "the auto exposure speed is 0, so the exposure holds",
            ),
            (
                self.target_luminance <= 0.0,
                "the auto exposure target luminance is not above 0",
            ),
            (
                self.min_exposure <= 0.0 || self.max_exposure <= 0.0,
                "an end of the auto exposure range is not above 0",
            ),
            (
                self.max_exposure < self.min_exposure,
                "the auto exposure range's maximum is below its minimum",
            ),
        ]))
    }
}

/// Colour grading with the tone mapping, after exposure and before the
/// operator. Each control runs from -1 to 1, 0 leaving the colour as it is:
/// `temperature` cools (toward blue) or warms (toward yellow) the white
/// point, `tint` shifts it toward green or magenta, `contrast` scales the
/// distance from middle grey (from flat at -1 to doubled at 1), and
/// `saturation` scales the distance from grey (from none at -1 to doubled
/// at 1).
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ColorGradingDescriptor {
    pub temperature: f32,
    pub tint: f32,
    pub contrast: f32,
    pub saturation: f32,
}

/// The air: distance fog thinning with height and brightening toward the
/// sun, and the sun drawn in the sky. The sky's sun (its disc and halo, the
/// haze toward it, sun shafts and the light on the clouds) is the brightest
/// enabled directional light of the world, unless `sky_sun_direction` places
/// it. Zero leaves each part out.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AtmosphereDescriptor {
    /// The height (render world y) where the fog has its set density.
    pub fog_base_height: f32,
    /// The height over which the fog thins by `e`; 0 for fog of one
    /// density at every height.
    pub fog_falloff_height: f32,
    /// Linear RGB the fog turns toward when looking at the sun.
    pub haze_color: [f32; 3],
    /// How tightly the haze gathers around the sun (a power of the cosine
    /// between the view ray and the sun); 0 for no haze.
    pub haze_exponent: f32,
    /// The sun disc's angular radius in degrees; 0 for none.
    pub sun_radius_degrees: f32,
    /// The glow around the sun; 0 for none.
    pub sun_halo: f32,
    /// The disc's radiance in the sun's colour, linear HDR (0 or more),
    /// whatever the light's intensity. 0 draws the disc and halo at the
    /// light's intensity, at most 1, and bloom does not see
    /// them; above 0 the sky shows them at up to full brightness, and bloom
    /// spreads the disc at this radiance and the halo at `sun_halo` where
    /// nothing in the world or the clouds covers them.
    #[serde(default)]
    pub sun_radiance: f32,
    /// Toward the sun in the sky, in world space (any length); zero takes
    /// the brightest enabled directional light's direction, colour and
    /// intensity. A product whose ground light differs from the sun it
    /// shows (a twilight light kept above the horizon) places the sky's sun
    /// here, below the horizon if need be.
    #[serde(default)]
    pub sky_sun_direction: [f32; 3],
    /// The sky's sun's linear RGB, when `sky_sun_direction` places it.
    #[serde(default)]
    pub sky_sun_color: [f32; 3],
    /// The sky's sun's intensity, when `sky_sun_direction` places it.
    #[serde(default)]
    pub sky_sun_intensity: f32,
}

impl AtmosphereDescriptor {
    /// Refuses a value that is not finite: besides each frame's fog, the
    /// sky's sun lights the volumetric clouds, whose history keeps it, and
    /// the disc is drawn into the sky's light capture, which the probe bake
    /// and the ray-traced light cache keep. Negative values are drawn as
    /// given; a sky sun direction without length takes the brightest light,
    /// and a falloff, haze exponent or radiance at or below 0 is that part
    /// left out.
    pub fn check(&self) -> EnvironmentCheck {
        if !finite(&self.haze_color)
            || !finite(&self.sky_sun_direction)
            || !finite(&self.sky_sun_color)
            || !finite(&[
                self.fog_base_height,
                self.fog_falloff_height,
                self.haze_exponent,
                self.sun_radius_degrees,
                self.sun_halo,
                self.sun_radiance,
                self.sky_sun_intensity,
            ])
        {
            return Err("atmosphere values must be finite");
        }
        Ok(first_perceived(&[(
            negative(&self.haze_color)
                || negative(&self.sky_sun_color)
                || negative(&[
                    self.sky_sun_intensity,
                    self.sun_radius_degrees,
                    self.sun_halo,
                ]),
            "the atmosphere's haze colour, sky sun or sun disc is negative",
        )]))
    }
}

/// Sun shafts: the sky around the sun, blurred along rays from it, so light
/// streams past whatever stands in front of it. `intensity` scales the
/// light added (0 or more); `length` is how far the rays reach from the sun,
/// as a fraction of the way to each pixel (0 takes the Engine's default).
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SunShaftsDescriptor {
    pub intensity: f32,
    pub length: f32,
}

impl SunShaftsDescriptor {
    /// Refuses a value that is not finite. An intensity at or below 0 is no
    /// shafts, and a length that is not above 0 the default.
    pub fn check(&self) -> EnvironmentCheck {
        if !finite(&[self.intensity, self.length]) {
            return Err("sun shafts values must be finite");
        }
        Ok(None)
    }
}

/// The moon in the sky, apart from the sun: a disc of `radius_degrees`
/// toward `direction` (world space, any length), its lit part `radiance`
/// times `color` (linear HDR). `phase` is the lit fraction, 0 (new) to 1
/// (full); the lit limb turns toward the sky's sun. `earthshine` (0 to 1)
/// lights the dark part by that share of the radiance, and `halo` adds a
/// glow a few degrees wide of that strength. `light_intensity` lights the
/// clouds from the moon in its colour, a second light beside the sky's sun;
/// 0 lights nothing. `texture` draws an image on the disc, by the region
/// `uv_min` to `uv_max` (equal for the whole image).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MoonDescriptor {
    pub direction: [f32; 3],
    pub radius_degrees: f32,
    pub color: [f32; 3],
    pub radiance: f32,
    pub phase: f32,
    pub earthshine: f32,
    pub halo: f32,
    #[serde(default)]
    pub light_intensity: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub texture: Option<String>,
    #[serde(default)]
    pub uv_min: [f32; 2],
    #[serde(default)]
    pub uv_max: [f32; 2],
}

/// How many moons a sky holds. A higher slot stands in front of a lower one.
pub const MOON_SLOTS: usize = 4;

impl MoonDescriptor {
    /// Refuses a value that is not finite: the moon lights the volumetric
    /// clouds, whose history keeps it, and its disc is drawn into the sky's
    /// light capture, which the probe bake and the ray-traced light cache
    /// keep. Negative values are drawn as given; a direction without length
    /// places the moon nowhere.
    pub fn check(&self) -> EnvironmentCheck {
        let values = [
            self.radius_degrees,
            self.radiance,
            self.phase,
            self.earthshine,
            self.halo,
            self.light_intensity,
        ];
        if !finite(&values)
            || !finite(&self.direction)
            || !finite(&self.color)
            || !finite(&self.uv_min)
            || !finite(&self.uv_max)
        {
            return Err("a moon's values must be finite");
        }
        Ok(first_perceived(&[(
            negative(&self.color)
                || negative(&[
                    self.radius_degrees,
                    self.radiance,
                    self.halo,
                    self.light_intensity,
                ]),
            "a moon's radius, colour, radiance, halo or light is negative",
        )]))
    }
}

/// The scene's wind, which materials with the wind feature
/// (`RenderMaterialDescriptor::wind`) and product displace stages sway in.
/// `direction` is over the ground (world x, z; any length, normalized when
/// read); `strength` (0 or more) scales every material's bend and flutter;
/// `gust` (0 to 1) is the share of the lean that rises and falls in gusts
/// rather than holding steady.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WindDescriptor {
    pub direction: [f32; 2],
    pub strength: f32,
    pub gust: f32,
}

impl WindDescriptor {
    /// Refuses a value that is not finite: the ray-traced scene's
    /// instances lean in the wind, and an acceleration structure built over
    /// non-finite transforms is not defined. A direction without length
    /// leans nothing, and a strength at or below 0 is no wind.
    pub fn check(&self) -> EnvironmentCheck {
        if !finite(&self.direction) || !finite(&[self.strength, self.gust]) {
            return Err("the wind's direction, strength and gust must be finite");
        }
        Ok(None)
    }

    /// The direction at unit length.
    pub fn unit_direction(&self) -> [f32; 2] {
        let [x, z] = self.direction;
        let length = (x * x + z * z).sqrt().max(f32::MIN_POSITIVE);
        [x / length, z / length]
    }
}

/// How wet the scene's surfaces are, after rain (`CameraView.SetWetness`):
/// `wetness` (0 to 1) darkens the diffuse colour and lowers roughness of lit
/// surfaces under the open sky, most on up-facing ones; `puddles` (0 to 1)
/// gathers standing water in patches on flat ground as the surfaces wet;
/// `frozen` (0 to 1) turns the puddles to ice from their edges in.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WetnessDescriptor {
    pub wetness: f32,
    pub puddles: f32,
    #[serde(default)]
    pub frozen: f32,
}

/// Snow lying on the scene's surfaces (`CameraView.SetSnow`): `amount`, from
/// 0 to 1, covers lit surfaces that face up and stand under the open sky in
/// `color` (linear), its edge broken by world-space noise. A
/// `texels_per_metre` above 0 steps the cover's edge on a world grid of that
/// density, so it reads as painted pixels; 0 blends it smoothly.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SnowDescriptor {
    pub amount: f32,
    pub color: [f32; 3],
    pub texels_per_metre: f32,
}

/// The backdrop's link to the world (`CameraView.SetBackdrop`): parts in
/// the `Backdrop` layer are drawn behind the world, after the sky and clouds,
/// by a camera with each world view's rotation and field of view at
/// `origin + (eye - anchor) / scale` in backdrop space. `anchor` is a point
/// of the world, in the same local frame as the cameras (it moves with them
/// on an origin rebase); `origin` is where it lies in the backdrop; `scale` is
/// world metres per backdrop unit (1: the backdrop is at world scale, 1000: a
/// 1:1000 miniature). Fog and the cloud layer's shade reach the backdrop at
/// its world-equivalent distance and place.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BackdropDescriptor {
    pub anchor: [f64; 3],
    pub origin: [f64; 3],
    pub scale: f64,
}

impl BackdropDescriptor {
    /// Finite points and a scale above 0.
    pub fn valid(&self) -> bool {
        self.anchor
            .iter()
            .chain(&self.origin)
            .all(|value| value.is_finite())
            && self.scale.is_finite()
            && self.scale > 0.0
    }

    /// Where a world eye stands in the backdrop.
    pub fn eye(&self, world: [f64; 3]) -> [f64; 3] {
        std::array::from_fn(|axis| {
            self.origin[axis] + (world[axis] - self.anchor[axis]) / self.scale
        })
    }
}

impl WetnessDescriptor {
    /// Refuses a value that is not finite. A wetness at or below 0 is no
    /// wetness.
    pub fn check(&self) -> EnvironmentCheck {
        if !finite(&[self.wetness, self.puddles, self.frozen]) {
            return Err("wetness values must be finite");
        }
        Ok(None)
    }
}

/// A cloud region (`CameraView.SetCloudRegion`): where the sky holds more
/// cloud than the layer's coverage, such as a weather front's storm. Its
/// coverage (0 to 1) fills a disc of `radius` metres around `center` (world
/// x, z), fading over its outer third, drifting at `drift` metres per second;
/// `darkness` (0 to 1) darkens its clouds' undersides, for a storm. The cloud
/// layer and its shade on the ground take the most cloud of the layer and
/// every region, flat or volumetric.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CloudRegionDescriptor {
    pub center: [f32; 2],
    pub radius: f32,
    pub coverage: f32,
    pub darkness: f32,
    pub drift: [f32; 2],
    /// The clouds it holds (`CloudKind`), in place of the layer's within it.
    #[serde(default)]
    pub kind: CloudKind,
    /// How tall its volumetric clouds stand from the layer's altitude, in
    /// metres (0: the layer's thickness): a towering storm front beside a
    /// thin overcast at the same base.
    #[serde(default)]
    pub thickness: f32,
}

impl CloudRegionDescriptor {
    /// The most cloud regions drawn, the lowest ids first.
    pub const MAX_REGIONS: usize = 32;

    /// Refuses a value that is not finite and a radius of 0 (its fade is
    /// 0/0 at the centre): the cloud and volumetric fog histories keep what
    /// the region gives. A negative radius (an inverted fade) is drawn as
    /// given; a thickness that is not above 0 takes the layer's.
    pub fn check(&self) -> EnvironmentCheck {
        if !finite(&self.center)
            || !finite(&self.drift)
            || !finite(&[self.radius, self.coverage, self.darkness, self.thickness])
            || self.radius == 0.0
        {
            return Err("a cloud region's values must be finite and its radius other than 0");
        }
        Ok(first_perceived(&[(
            self.radius < 0.0,
            "a cloud region's radius is negative",
        )]))
    }
}

/// The participating medium volumetric fog lights (`CameraView.SetVolumetricFog`):
/// how much fog there is everywhere, what colour it scatters and which way,
/// and how far the fog grid reaches. Fog volumes (`FogVolumeDescriptor`) add
/// to it where they stand. It draws only while the renderer's
/// `volumetric_fog` setting is on.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VolumetricFogDescriptor {
    /// Extinction per metre at `base_height` (0 or more): 0 fills no air,
    /// so only fog volumes draw.
    pub density: f32,
    /// The colour the fog scatters, linear (0 or more a channel).
    pub albedo: [f32; 3],
    /// Henyey–Greenstein anisotropy (-1 to 1): positive scatters forward,
    /// so fog glows looking toward a light and shafts read against it.
    pub anisotropy: f32,
    /// The height `density` holds at, in world units.
    pub base_height: f32,
    /// Density falls by e every this many metres up; 0 is one density
    /// everywhere.
    pub falloff_height: f32,
    /// How far from the camera the fog grid reaches, metres (above 0).
    pub distance: f32,
    /// How much of the ambient and sky light the fog scatters (0 or more).
    pub ambient: f32,
}

impl VolumetricFogDescriptor {
    /// No medium, volumes only, reaching 96 m.
    pub const DEFAULT: Self = Self {
        density: 0.0,
        albedo: [1.0, 1.0, 1.0],
        anisotropy: 0.4,
        base_height: 0.0,
        falloff_height: 0.0,
        distance: 96.0,
        ambient: 1.0,
    };

    /// Refuses a value that is not finite and a distance of 0: the fog
    /// history keeps what the medium scatters and its reprojection divides
    /// by the distance. A negative density, albedo, ambient or distance and
    /// an anisotropy outside `-1..=1` (which the camera view clamps: past it
    /// the phase is negative, and its square overflows) are drawn as given;
    /// a density at or below 0 is no medium and a falloff that is not above
    /// 0 one density everywhere.
    pub fn check(&self) -> EnvironmentCheck {
        if !finite(&self.albedo)
            || !finite(&[
                self.density,
                self.anisotropy,
                self.base_height,
                self.falloff_height,
                self.distance,
                self.ambient,
            ])
            || self.distance == 0.0
        {
            return Err("volumetric fog values must be finite and its distance other than 0");
        }
        Ok(first_perceived(&[
            (
                negative(&self.albedo) || self.ambient < 0.0 || self.distance < 0.0,
                "volumetric fog's albedo, ambient or distance is negative",
            ),
            (
                !(-1.0..=1.0).contains(&self.anisotropy),
                "volumetric fog's anisotropy is outside -1 to 1, and drawn clamped to it",
            ),
        ]))
    }
}

impl Default for VolumetricFogDescriptor {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// The shape of a fog volume.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FogVolumeShape {
    Box,
    Ellipsoid,
}

/// A projected decal (`CameraView.SetDecal`): a mark the world pass lays
/// over the opaque surfaces inside a box, projected down its own -y axis.
/// Positions are in the renderer's world space, as a fog volume's. The box
/// stands at `center`, turned by `rotation` (a unit quaternion x, y, z, w),
/// `size` metres along its own x, y and z; its x and z span the region
/// `uv_rect` (u0, v0, u1, v1) of the decal atlas (`SetDecalAtlas`), v
/// growing toward the box's +z. `atlas` names the decal's own atlas, whose
/// region it draws; without one it draws the scene's (`SetDecalAtlas`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DecalDescriptor {
    pub center: [f32; 3],
    pub rotation: [f32; 4],
    pub size: [f32; 3],
    pub uv_rect: [f32; 4],
    /// Linear tint (rgb) times the atlas, and its opacity (a).
    pub color: [f32; 4],
    /// The roughness where the decal covers (above 0), or 0 to keep the
    /// surface's.
    pub roughness: f32,
    /// How strongly the normal atlas bends the surface (0: not at all).
    pub normal_strength: f32,
    /// Linear light it emits where it covers (may exceed 1), times the
    /// emission atlas or, without one, the colour atlas; added after the
    /// surface is lit. Zero for a decal that emits none.
    #[serde(default)]
    pub emission: [f32; 3],
    /// Fade out surfaces that turn away from the box's +y, so steep faces
    /// do not show the projection smeared along them.
    pub angle_falloff: bool,
    /// Also lay over vegetation copies, and over animated meshes.
    pub on_vegetation: bool,
    pub on_animated: bool,
    /// The Engine presentation seconds between which it fades out, and
    /// after which it is gone; both 0 for a decal that stays.
    pub fade_start: f64,
    pub fade_end: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub atlas: Option<DecalAtlasDescriptor>,
}

impl DecalDescriptor {
    /// The most decals a scene holds.
    pub const MAX_DECALS: usize = 4096;
}

/// The textures decals sample (`CameraView.SetDecalAtlas`, or a decal's
/// own): the atlas their regions come from, by texture id, and a normal
/// atlas and an emission atlas laid out the same. A decal's own atlas
/// without a colour texture (its image released) draws the decal's colour,
/// not the camera's atlas.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DecalAtlasDescriptor {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub normals: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emission: Option<String>,
}

/// A fog volume (`CameraView.SetFogVolume`): a box or ellipsoid of fog the
/// volumetric fog adds to its medium, for a valley bank, a dust wall or a
/// cave's mist. Positions are in the renderer's world space, as an indirect
/// light volume's. Its density fades to nothing over `edge` of its half
/// extent inward from its boundary, and breaks up with 3D noise drifting at
/// `noise_velocity`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FogVolumeDescriptor {
    pub shape: FogVolumeShape,
    pub center: [f32; 3],
    /// Half the size along each axis, metres (above 0).
    pub half_extents: [f32; 3],
    /// Turn about the vertical axis, degrees.
    pub yaw_degrees: f32,
    /// Extinction per metre at its heart (0 or more).
    pub density: f32,
    /// The colour it scatters, linear (0 or more a channel).
    pub albedo: [f32; 3],
    /// Light it gives off per unit of density, linear (0 or more a
    /// channel): a glowing storm or an arcane haze.
    pub emission: [f32; 3],
    /// The share of the half extent over which the edge fades (0 to 1).
    pub edge: f32,
    /// The size of one noise cell, metres (0: no noise).
    pub noise_scale: f32,
    /// How much the noise thins it (0 to 1).
    pub noise_strength: f32,
    /// The noise's drift, metres per second.
    pub noise_velocity: [f32; 3],
}

impl FogVolumeDescriptor {
    /// The most fog volumes drawn, the lowest ids first.
    pub const MAX_VOLUMES: usize = 64;

    /// Refuses a value that is not finite: the fog history keeps what the
    /// volume scatters and gives off. A negative albedo or emission is drawn
    /// as given; any other value out of its range draws nothing where it
    /// lands (`volumetric_fog.wgsl` adds a volume only where its amount is
    /// above 0).
    pub fn check(&self) -> EnvironmentCheck {
        if !finite(&self.center)
            || !finite(&self.half_extents)
            || !finite(&self.albedo)
            || !finite(&self.emission)
            || !finite(&self.noise_velocity)
            || !finite(&[
                self.yaw_degrees,
                self.density,
                self.edge,
                self.noise_scale,
                self.noise_strength,
            ])
        {
            return Err("a fog volume's values must be finite");
        }
        Ok(first_perceived(&[(
            negative(&self.albedo) || negative(&self.emission),
            "a fog volume's albedo or emission is negative",
        )]))
    }
}

/// A fog region (`CameraView.SetFogRegion`): a box of mist, like a box fog
/// volume, whose medium the Engine moves. It keeps a grid of cells
/// `cell_size` metres across over the box, each holding a flow and a
/// density factor that rests at 1. The flow carries both, so a stirrer
/// (`FogStirrerDescriptor`) passing through parts and clears the mist and
/// leaves a wake the flow carries off; over `settle_seconds` the density
/// refills and the flow returns to `current`. The region's noise drifts
/// with `current` and bends where the flow strays from it. It is lit and
/// added to the medium like a fog volume; positions are in the renderer's
/// world space.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FogRegionDescriptor {
    pub center: [f32; 3],
    /// Half the size along each axis, metres (above 0).
    pub half_extents: [f32; 3],
    /// Turn about the vertical axis, degrees.
    pub yaw_degrees: f32,
    /// One cell's size, metres (above 0); at most `MAX_CELLS_PER_AXIS` cells
    /// along each axis and `MAX_CELLS` in all.
    pub cell_size: f32,
    /// Extinction per metre at rest (0 or more).
    pub density: f32,
    /// The colour it scatters, linear (0 or more a channel).
    pub albedo: [f32; 3],
    /// Light it gives off per unit of density, linear (0 or more a channel).
    pub emission: [f32; 3],
    /// The share of the half extent over which the edge fades (0 to 1).
    pub edge: f32,
    /// The size of one noise cell, metres (0: no noise).
    pub noise_scale: f32,
    /// How much the noise thins it (0 to 1).
    pub noise_strength: f32,
    /// The flow at rest, metres per second.
    pub current: [f32; 3],
    /// How long a disturbance takes to settle, seconds (above 0): about two
    /// thirds of it is gone after this long.
    pub settle_seconds: f32,
}

impl FogRegionDescriptor {
    /// The most fog regions drawn, the lowest ids first.
    pub const MAX_REGIONS: usize = 8;
    /// The most cells along one axis of a region.
    pub const MAX_CELLS_PER_AXIS: u32 = 128;
    /// The most cells in one region.
    pub const MAX_CELLS: u32 = 131_072;
    /// The most cells in a scene's regions together; regions past it, in id
    /// order, are not drawn.
    pub const MAX_SCENE_CELLS: u32 = 262_144;

    /// Its cells along each axis: enough to cover the box, at least 2.
    pub fn cells(&self) -> [u32; 3] {
        self.half_extents.map(|half| {
            (2.0 * half / self.cell_size)
                .ceil()
                .clamp(2.0, u32::MAX as f32) as u32
        })
    }

    /// Refuses a value that is not finite, a half extent of 0 or one whose
    /// double is not finite (the flow divides by it), and more than
    /// `MAX_CELLS_PER_AXIS` cells along an axis (the cell counts are u32
    /// products and offsets): the region's cells keep its flow. Negative
    /// half extents, a cell size at or below 0, more than `MAX_CELLS` cells
    /// (a region drawn while the scene's `MAX_SCENE_CELLS` hold it) and a
    /// negative albedo or emission are drawn as given; the rest is as a fog
    /// volume's.
    pub fn check(&self) -> EnvironmentCheck {
        if !finite(&self.center)
            || !finite(&self.current)
            || !finite(&self.albedo)
            || !finite(&self.emission)
            || !finite(&[
                self.yaw_degrees,
                self.cell_size,
                self.density,
                self.edge,
                self.noise_scale,
                self.noise_strength,
                self.settle_seconds,
            ])
            || self
                .half_extents
                .iter()
                .any(|half| !(2.0 * half).is_finite() || *half == 0.0)
        {
            return Err("a fog region's values must be finite and its half extents other than 0");
        }
        let cells = self.cells();
        if cells.iter().any(|&n| n > Self::MAX_CELLS_PER_AXIS) {
            return Err("a fog region holds at most 128 cells along an axis");
        }
        Ok(first_perceived(&[
            (
                negative(&self.half_extents),
                "a fog region's half extents are negative",
            ),
            (
                self.cell_size <= 0.0,
                "a fog region's cell size is not above 0",
            ),
            (
                cells.iter().product::<u32>() > Self::MAX_CELLS,
                "a fog region holds more than 131072 cells, and is drawn only while the scene's 262144 hold it",
            ),
            (
                negative(&self.albedo) || negative(&self.emission),
                "a fog region's albedo or emission is negative",
            ),
        ]))
    }
}

/// A fog stirrer (`CameraView.SetFogStirrer`): a moving body in the fog
/// regions it overlaps, a sphere of `radius` metres at `position` moving at
/// `velocity` (metres per second, as the product knows it). `push`, from 0
/// to 1, is how strongly it drags the flow round it, so the mist parts
/// ahead and swirls in behind; `clear`, from 0 to 1, how much it empties
/// the mist inside it, leaving a wake that fills back in. A still stirrer
/// that clears is a clear pocket.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FogStirrerDescriptor {
    pub position: [f32; 3],
    pub velocity: [f32; 3],
    /// Metres (above 0).
    pub radius: f32,
    pub push: f32,
    pub clear: f32,
}

impl FogStirrerDescriptor {
    /// The most fog stirrers that stir, the lowest ids first.
    pub const MAX_STIRRERS: usize = 32;

    /// Refuses a value that is not finite: the fog regions' cells keep the
    /// flow and clearing it stirs. A radius at or below 0 stirs nothing.
    pub fn check(&self) -> EnvironmentCheck {
        if !finite(&self.position)
            || !finite(&self.velocity)
            || !finite(&[self.radius, self.push, self.clear])
        {
            return Err("a fog stirrer's values must be finite");
        }
        Ok(None)
    }
}

/// What falls in a precipitation volume (`PrecipitationDescriptor`): thin
/// streaks stretched along their velocity (rain), or round flakes facing
/// the camera (snow, ash, glitter).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PrecipitationShape {
    Streak,
    Flake,
}

/// Precipitation around the camera: `drops` (at most `MAX_DROPS`; 0 draws
/// none) fall at `velocity` (world metres per second, wind included)
/// through a box `radius` metres to each side of the camera and `height`
/// metres above and below it, which wraps as the camera moves so the drops
/// stay put in the world. Each is `size` metres across; a streak is as
/// long as it travels in `streak_seconds`. `color` is linear radiance (0
/// or more a channel) and alpha (0 to 1), added to the frame when
/// `additive`, else blended over it. No drop falls where an ambient light's
/// sky layer says the sky is closed overhead. `pixel_size` above 0 draws the
/// drops as hard blocks of that many output pixels on a screen grid; 0 draws
/// them smooth.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PrecipitationDescriptor {
    pub drops: u32,
    pub shape: PrecipitationShape,
    pub velocity: [f32; 3],
    pub size: f32,
    pub streak_seconds: f32,
    pub color: [f32; 4],
    pub additive: bool,
    pub radius: f32,
    pub height: f32,
    #[serde(default)]
    pub pixel_size: f32,
}

impl PrecipitationDescriptor {
    /// The most drops one volume draws: the draw's instance count.
    pub const MAX_DROPS: u32 = 200_000;

    /// Refuses more than `MAX_DROPS` (the draw's instance count) and a
    /// value that is not finite. The rest reaches only each frame's world
    /// pass, so a size that is not above 0, a negative streak time, colour
    /// or pixel size, an alpha outside `0..=1` and a radius or height under
    /// 1 m are drawn as given.
    pub fn check(&self) -> EnvironmentCheck {
        if self.drops > Self::MAX_DROPS {
            return Err("precipitation draws at most 200000 drops");
        }
        if !finite(&self.velocity)
            || !finite(&self.color)
            || !finite(&[
                self.size,
                self.streak_seconds,
                self.radius,
                self.height,
                self.pixel_size,
            ])
        {
            return Err("precipitation values must be finite");
        }
        let in_range = self.size > 0.0
            && self.streak_seconds >= 0.0
            && !negative(&self.color[..3])
            && (0.0..=1.0).contains(&self.color[3])
            && self.radius >= 1.0
            && self.height >= 1.0
            && self.pixel_size >= 0.0;
        Ok(first_perceived(&[(
            !in_range,
            "precipitation values are outside their ranges",
        )]))
    }
}

/// A product image effect over each primary view's finished picture: a
/// defined `ShaderDescriptor` whose WGSL defines `fn image_effect`, its own
/// values (`effect_parameter(0..3)` in WGSL) and up to two of its own
/// textures (`effect_texture_a`, `effect_texture_b`; white when absent).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ImageEffectDescriptor {
    pub shader: String,
    pub parameters: [[f32; 4]; 4],
    #[serde(default)]
    pub textures: [Option<String>; 2],
}

/// What clouds a layer or a region holds, which shapes the volumetric
/// clouds by height (`clouds.wgsl` `cloud_profile`): a thin flat sheet, heaped
/// clouds with flat bottoms, or towering storm cells.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CloudKind {
    Stratus,
    #[default]
    Cumulus,
    Cumulonimbus,
}

impl CloudKind {
    /// Where the kind sits on the profile the shaders blend: stratus 0,
    /// cumulus 1, cumulonimbus 2.
    pub fn profile(self) -> f32 {
        match self {
            Self::Stratus => 0.0,
            Self::Cumulus => 1.0,
            Self::Cumulonimbus => 2.0,
        }
    }
}

/// A cloud layer drawn over the sky panorama or clear colour and lit by the
/// sun. `coverage`
/// (0 to 1) is how much of the sky it covers; `drift` is its velocity over
/// the ground (world x, z) in metres per second; `altitude` is the height
/// of the layer and `scale` the size of one cloud, both in metres, which
/// together set how large clouds look and how they shrink toward the
/// horizon; `color` (linear, 0 or more a channel) tints the light they
/// take. The volumetric clouds stand from `altitude` up by `thickness`
/// metres (0: six tenths of the altitude), shaped by `kind`.
/// `twilight_degrees` (0 or more) is how far below the horizon the sky's
/// sun still lights the clouds
/// overhead, from below and reddening as it sinks; 0 lights them only while
/// the sun is up.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CloudsDescriptor {
    pub coverage: f32,
    pub drift: [f32; 2],
    pub altitude: f32,
    pub scale: f32,
    pub color: [f32; 3],
    #[serde(default)]
    pub thickness: f32,
    #[serde(default)]
    pub kind: CloudKind,
    #[serde(default)]
    pub twilight_degrees: f32,
    /// The side of the flat layer's cells, metres in the cloud plane, each
    /// one flat colour moving with the clouds; 0 draws it smooth.
    #[serde(default)]
    pub pixel_metres: f32,
    /// How many shades the flat layer takes between lit and shadowed cloud,
    /// and between clear and full cover; 0 leaves them smooth.
    #[serde(default)]
    pub shade_steps: u32,
    /// How sharply the volumetric clouds' density rises from their rims:
    /// the gain on the noise above the coverage's threshold (`clouds.wgsl`
    /// `cloud_density`); 0 takes the default, 3. Higher draws crisper rims,
    /// lower softer ones.
    #[serde(default)]
    pub edge_sharpness: f32,
    /// How much a finer noise octave eats into the volumetric clouds' thin
    /// rims as the view sees them (0 none; about 1 strong); their dense
    /// cores keep their shape.
    #[serde(default)]
    pub detail_erosion: f32,
}

impl CloudsDescriptor {
    /// Refuses a value that is not finite and a scale of 0 (the noise
    /// divides by it): the cloud and volumetric fog histories and the sky's
    /// light capture keep what the clouds give. An altitude at or below 0, a
    /// negative scale and a negative colour are drawn as given; a
    /// thickness, twilight, cell size, edge sharpness or detail erosion at
    /// or below 0 is that part's default or none.
    pub fn check(&self) -> EnvironmentCheck {
        if !finite(&self.drift)
            || !finite(&self.color)
            || !finite(&[
                self.coverage,
                self.altitude,
                self.scale,
                self.thickness,
                self.twilight_degrees,
                self.pixel_metres,
                self.edge_sharpness,
                self.detail_erosion,
            ])
            || self.scale == 0.0
        {
            return Err("cloud values must be finite and their scale other than 0");
        }
        Ok(first_perceived(&[
            (
                self.altitude <= 0.0,
                "the cloud layer's altitude is not above 0",
            ),
            (
                self.scale < 0.0 || negative(&self.color),
                "the cloud layer's scale or colour is negative",
            ),
        ]))
    }
}

/// Which light the ambient rows give inside an indirect light volume.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IndirectAmbient {
    /// The ambient light is the sky's: the volume's probes see it where the
    /// world opens to it and it reaches nothing enclosed.
    #[default]
    Sky,
    /// The ambient light is a flat floor that stays everywhere; the probes
    /// add the hemisphere, bounce and emission over it.
    Floor,
}

/// Indirect light: one irradiance probe volume the Engine bakes from the
/// scene's own geometry and lights and the standard shader samples as the
/// ambient term where it covers a fragment (render-wgpu `probes.rs`). The
/// box is `center ± extent`; probes sit `spacing` apart; `bounces` passes of
/// light (1 sees direct-lit surfaces and the sky, each further pass one more
/// bounce).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IndirectLightDescriptor {
    pub center: [f32; 3],
    /// Half the box's side on each axis.
    pub extent: [f32; 3],
    pub spacing: f32,
    pub bounces: u32,
    #[serde(default)]
    pub ambient: IndirectAmbient,
}

impl IndirectLightDescriptor {
    pub const MIN_SPACING: f32 = 0.5;
    pub const MAX_SPACING: f32 = 8.0;
    pub const MAX_BOUNCES: u32 = 4;
    /// The most probes one volume may hold (64³).
    pub const MAX_PROBES: u64 = 262_144;
    /// The most probes along one axis: the three colour channels stack along
    /// the volume texture's depth and stay within any adapter's 3D texture size.
    pub const MAX_AXIS: u64 = 512;

    /// Probes per axis for the box and spacing; one past `u64::MAX` stays
    /// there, so a spacing tiny for its extent reads as too many probes.
    pub fn dims(&self) -> [u64; 3] {
        [0, 1, 2].map(|axis| {
            ((2.0 * self.extent[axis] / self.spacing).floor() as u64)
                .saturating_add(1)
                .max(2)
        })
    }

    /// Refuses a centre, extent or spacing that is not finite (the retained
    /// description keeps it), a spacing at or below 0 (the probe lattice
    /// divides by it), more than
    /// `MAX_BOUNCES` bounces (bake passes over every brick) and more than
    /// `MAX_PROBES` probes or `MAX_AXIS` along an axis (the volume's
    /// allocation and 3D texture). A negative extent (two probes on that
    /// axis) and a spacing outside `MIN_SPACING..=MAX_SPACING` are drawn as
    /// given, and 0 bounces bakes one.
    pub fn check(&self) -> EnvironmentCheck {
        if !finite(&self.center)
            || !finite(&self.extent)
            || !self.spacing.is_finite()
            || self.spacing <= 0.0
            || self.bounces > Self::MAX_BOUNCES
            || self.dims().iter().any(|dim| *dim > Self::MAX_AXIS)
            || self.dims().iter().product::<u64>() > Self::MAX_PROBES
        {
            return Err("indirect light needs a finite centre and extent, a finite spacing above 0, at most 4 bounces and at most 262,144 probes, 512 along an axis");
        }
        Ok(first_perceived(&[
            (
                negative(&self.extent),
                "the indirect light extent is negative",
            ),
            (
                !(Self::MIN_SPACING..=Self::MAX_SPACING).contains(&self.spacing),
                "the indirect light spacing is outside 0.5 to 8 m",
            ),
        ]))
    }
}

/// The sky's light: the background (a sky panorama, two blended, or the
/// clear colour) lights the world as an environment, its radiance scaled by
/// `intensity` (0 or more).
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SkyLightDescriptor {
    pub intensity: f32,
}

impl SkyLightDescriptor {
    /// Refuses an intensity that is not finite: the probe bake, the
    /// volumetric fog history and the ray-traced light cache keep the sky's
    /// light. One at or below 0 is no sky light.
    pub fn check(&self) -> EnvironmentCheck {
        if !self.intensity.is_finite() {
            return Err("sky light intensity must be finite");
        }
        Ok(None)
    }
}

impl ColorGradingDescriptor {
    /// Refuses a control that is not finite. One outside -1 to 1 is drawn
    /// as given: each frame's finish grades with it.
    pub fn check(&self) -> EnvironmentCheck {
        let controls = [self.temperature, self.tint, self.contrast, self.saturation];
        if !finite(&controls) {
            return Err("colour grading controls must be finite");
        }
        Ok(first_perceived(&[(
            !controls.iter().all(|value| (-1.0..=1.0).contains(value)),
            "a colour grading control is outside -1 to 1",
        )]))
    }
}

/// Which pass darkens where surfaces meet (`RendererSettingsDescriptor`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AmbientOcclusionMode {
    #[default]
    Disabled,
    /// From the view's depth: what the view shows occludes.
    ScreenSpace,
    /// From the voxel chunks' distance fields: the world around a surface
    /// occludes, on screen or off.
    DistanceField,
    /// Short rays against the ray scene: everything shown occludes, on
    /// screen or off. Needs a device made for it, as
    /// [`RendererSettingsDescriptor::ray_traced`] says.
    RayTraced,
}

/// How finely volumetric fog is computed (`RendererSettingsDescriptor`):
/// off (only the analytic distance fog), or a froxel grid lit by the scene's
/// lights and shadows at low or high resolution.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum VolumetricFogQuality {
    #[default]
    Off,
    Low,
    High,
}

/// How the sky's clouds are drawn (`RendererSettingsDescriptor`): the flat
/// layer, or raymarched clouds with thickness at low or high quality.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum VolumetricCloudsQuality {
    #[default]
    Off,
    Low,
    High,
}

/// How water and reflecting materials (`RenderMaterialDescriptor::
/// screen_reflection`) reflect the scene (`RendererSettingsDescriptor`):
/// the sky's light and the probes alone, or also what the view shows, found
/// by marching the reflected ray across the view's depth at low (the
/// default) or high quality, the sky and probes taking over where the ray
/// leaves the view.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ScreenReflectionsQuality {
    Off,
    #[default]
    Low,
    High,
}

/// Where indirect light comes from (`RendererSettingsDescriptor`): the
/// probe volume and the sky's light, or rays traced from each pixel and
/// denoised by DLSS Ray Reconstruction, in `Antialiasing::Dlss` frames.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GlobalIllumination {
    #[default]
    Off,
    RayTraced,
}

/// How the desktop window shows (`RendererSettingsDescriptor`): a window
/// of its own size, maximized within the monitor's work area, or covering
/// the monitor at the desktop's resolution with no frame (borderless
/// fullscreen). Streamed output has no window.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WindowMode {
    Windowed,
    #[default]
    Maximized,
    Fullscreen,
}

impl WindowMode {
    pub const ALL: [Self; 3] = [Self::Windowed, Self::Maximized, Self::Fullscreen];

    /// Its text form: `windowed`, `maximized` or `fullscreen`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Windowed => "windowed",
            Self::Maximized => "maximized",
            Self::Fullscreen => "fullscreen",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.name() == name)
    }
}

/// How the primary destination smooths its edges
/// (`RendererSettingsDescriptor::antialiasing`): several samples a pixel
/// (MSAA), or a temporal upscale stage that gathers jittered frames at the
/// render scale into the output (render-wgpu `upscale.rs`): the Engine's
/// TAAU (`temporal`) on every GPU, or NVIDIA DLSS (`dlss`) on RTX cards in
/// builds with it, which draws TAAU where refused. One setting holds them
/// all, so a temporal stage and MSAA exclude each other. Written as its
/// text form (`off`, `2x`, `4x`, `temporal`, `dlss`); settings written when
/// it was a sample count read as that count.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Antialiasing {
    Off,
    Msaa2,
    #[default]
    Msaa4,
    Temporal,
    Dlss,
}

impl Antialiasing {
    /// Every value, in a menu's order.
    pub const ALL: [Self; 5] = [
        Self::Off,
        Self::Msaa2,
        Self::Msaa4,
        Self::Temporal,
        Self::Dlss,
    ];

    /// Samples per pixel of the primary destination: one under a temporal
    /// stage.
    pub const fn samples(self) -> u32 {
        match self {
            Self::Off | Self::Temporal | Self::Dlss => 1,
            Self::Msaa2 => 2,
            Self::Msaa4 => 4,
        }
    }

    /// Whether a temporal stage draws it (`temporal` or `dlss`); the render
    /// scale then picks its mode (`TEMPORAL_MODES`).
    pub const fn temporal(self) -> bool {
        matches!(self, Self::Temporal | Self::Dlss)
    }

    /// The text form: `off`, `2x`, `4x`, `temporal` or `dlss`.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Msaa2 => "2x",
            Self::Msaa4 => "4x",
            Self::Temporal => "temporal",
            Self::Dlss => "dlss",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|value| value.name() == name)
    }

    /// The MSAA value drawing `samples` a pixel.
    pub fn from_samples(samples: u32) -> Option<Self> {
        match samples {
            1 => Some(Self::Off),
            2 => Some(Self::Msaa2),
            4 => Some(Self::Msaa4),
            _ => None,
        }
    }
}

impl Serialize for Antialiasing {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.name())
    }
}

impl<'de> Deserialize<'de> for Antialiasing {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Written {
            Name(String),
            Samples(u32),
        }
        match Written::deserialize(deserializer)? {
            Written::Name(name) => Self::from_name(&name).ok_or_else(|| {
                serde::de::Error::custom(format!(
                    "antialiasing {name}: expected off, 2x, 4x, temporal or dlss"
                ))
            }),
            Written::Samples(samples) => Self::from_samples(samples).ok_or_else(|| {
                serde::de::Error::custom(format!("antialiasing {samples}: expected 1, 2 or 4"))
            }),
        }
    }
}

/// The temporal stages' named render scales
/// (`RendererSettingsDescriptor::render_scale` under `Antialiasing::Temporal`
/// or `Antialiasing::Dlss`): native-resolution anti-aliasing (DLAA under
/// DLSS), then the usual upscaling quality modes. Any scale within range
/// draws; these are the ones a menu names.
pub const TEMPORAL_MODES: [(&str, f32); 5] = [
    ("native", 1.0),
    ("quality", 0.67),
    ("balanced", 0.58),
    ("performance", 0.5),
    ("ultraPerformance", 0.33),
];

/// Ambient occlusion as a product selects it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AmbientOcclusionSettings {
    pub mode: AmbientOcclusionMode,
    /// 0 draws without occlusion; 1 is the full occlusion.
    pub strength: f32,
    /// How far a surface darkens its neighbours, in world units.
    pub radius: f32,
}

impl AmbientOcclusionSettings {
    pub const DEFAULT: Self = Self {
        mode: AmbientOcclusionMode::Disabled,
        strength: 1.0,
        radius: 0.75,
    };

    /// A finite strength and a finite positive radius. A strength at or
    /// below 0 is no occlusion, and the passes take at most 1.
    pub fn valid(&self) -> bool {
        self.strength.is_finite() && self.radius.is_finite() && self.radius > 0.0
    }
}

impl Default for AmbientOcclusionSettings {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Renderer-wide settings a product selects: which pipeline features draw
/// and at what quality. The product manifest supplies the initial values
/// and the `RendererSettings` service changes them at runtime; the renderer
/// realizes each where the device can and reports what it refused.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RendererSettingsDescriptor {
    /// Render shadow maps for lights whose shadow intent requests them.
    pub shadows: bool,
    /// With `shadows`, the brightest casting sun also shadows the backdrop
    /// (`SetBackdrop`) through cascades of its own. Settings written before
    /// it existed have it on.
    #[serde(default = "enabled")]
    pub backdrop_shadows: bool,
    /// At most this many shadow layers at once, the requesting lights
    /// chosen by priority then distance from the camera; `None` for no
    /// limit.
    pub shadow_budget: Option<u32>,
    pub ambient_occlusion: AmbientOcclusionSettings,
    /// How the primary destination smooths its edges: 1, 2 or 4 samples a
    /// pixel, or a temporal stage (TAAU or DLSS).
    pub antialiasing: Antialiasing,
    /// The fraction of the primary destination's size the world, viewmodel,
    /// labels and effects draw at before being upscaled into it: 0.33 to 1
    /// (`TEMPORAL_MODES` names the temporal stages').
    pub render_scale: f32,
    /// Window output waits for the display's refresh before presenting.
    pub vsync: bool,
    /// How the desktop window shows. Settings written before it existed
    /// open maximized.
    #[serde(default)]
    pub window_mode: WindowMode,
    /// Bin each world view's lights into view-frustum clusters before
    /// shading, instead of shading every light per fragment. On by default.
    pub clustered_lighting: bool,
    /// Test each view's opaque parts against its frustum on the GPU and
    /// draw them indirectly, instead of building the draw list on the CPU.
    pub gpu_culling: bool,
    /// Drop opaque parts and scattered copies (grass, plants, trees) hidden
    /// behind a world view's opaque depth before they draw. Settings
    /// written before it existed have it off.
    #[serde(default)]
    pub occlusion_culling: bool,
    /// Light the fog medium and fog volumes in a froxel grid: shafts,
    /// glows and banks the analytic fog cannot draw. Settings written
    /// before it existed have it off.
    #[serde(default)]
    pub volumetric_fog: VolumetricFogQuality,
    /// Draw the cloud layer as raymarched clouds with thickness, lit
    /// through themselves, instead of a flat sheet. Settings written before
    /// it existed have it off.
    #[serde(default)]
    pub volumetric_clouds: VolumetricCloudsQuality,
    /// Water materials reflect what the view shows, in screen space.
    /// Settings written before it existed have it off.
    #[serde(default)]
    pub screen_reflections: ScreenReflectionsQuality,
    /// The sun's shadows traced as rays against the scene in place of its
    /// shadow cascades. Takes effect on a device made while it is on (a
    /// GPU with ray queries); settings written before it existed have it
    /// off.
    #[serde(default)]
    pub ray_traced_shadows: bool,
    /// Trace the world's indirect light in place of the probe volume and
    /// the sky's light. Takes effect on a device made while it is on, in
    /// frames DLSS Ray Reconstruction can denoise; settings written before
    /// it existed have it off.
    #[serde(default)]
    pub global_illumination: GlobalIllumination,
    /// Widen the standard shade stage's specular roughness by how fast the
    /// shading normal turns across the pixel, so glossy highlights on
    /// ripples and curves stay put instead of popping between pixels. On by
    /// default; settings written before it existed have it on.
    #[serde(default = "enabled")]
    pub specular_antialiasing: bool,
    /// How many levels sharper (negative) or softer (positive) than its
    /// footprint a minified splat card reads its atlas: −2 to 1, drawn
    /// clamped there. 0 is the smoothest and shimmers least; the default,
    /// −0.5, keeps a far figure's eyes and ink. Settings written before it
    /// existed have the default.
    #[serde(default = "default_splat_card_level_bias")]
    pub splat_card_level_bias: f32,
}

fn enabled() -> bool {
    true
}

fn default_splat_card_level_bias() -> f32 {
    RendererSettingsDescriptor::DEFAULT.splat_card_level_bias
}

impl RendererSettingsDescriptor {
    /// The smallest render scale: the temporal stage's ultra-performance
    /// mode.
    pub const MIN_RENDER_SCALE: f32 = 0.33;

    /// The range `splat_card_level_bias` draws within.
    pub const SPLAT_CARD_LEVEL_BIAS: std::ops::RangeInclusive<f32> = -2.0..=1.0;

    pub const DEFAULT: Self = Self {
        shadows: false,
        backdrop_shadows: true,
        shadow_budget: None,
        ambient_occlusion: AmbientOcclusionSettings::DEFAULT,
        antialiasing: Antialiasing::Msaa4,
        render_scale: 1.0,
        vsync: true,
        window_mode: WindowMode::Maximized,
        clustered_lighting: true,
        gpu_culling: false,
        occlusion_culling: false,
        volumetric_fog: VolumetricFogQuality::Off,
        volumetric_clouds: VolumetricCloudsQuality::Off,
        screen_reflections: ScreenReflectionsQuality::Low,
        ray_traced_shadows: false,
        global_illumination: GlobalIllumination::Off,
        specular_antialiasing: true,
        splat_card_level_bias: -0.5,
    };

    /// Whether a ray-traced setting is on: a device made for these settings
    /// asks for ray queries, which some GPUs charge startup time and memory
    /// for, so a device made without them refuses these settings.
    pub fn ray_traced(&self) -> bool {
        self.ray_traced_shadows
            || self.ambient_occlusion.mode == AmbientOcclusionMode::RayTraced
            || self.global_illumination != GlobalIllumination::Off
    }

    /// Valid occlusion values, a render scale within range and a finite
    /// splat card level bias (drawn clamped to its range).
    pub fn valid(&self) -> bool {
        self.ambient_occlusion.valid()
            && self.render_scale.is_finite()
            && (Self::MIN_RENDER_SCALE..=1.0).contains(&self.render_scale)
            && self.splat_card_level_bias.is_finite()
    }
}

impl Default for RendererSettingsDescriptor {
    fn default() -> Self {
        Self::DEFAULT
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ToneMappingOperator {
    /// Clamp to the target's range.
    #[default]
    None,
    /// Khronos PBR Neutral: base colours stay true, highlights compress.
    Neutral,
    /// ACES filmic (Stephen Hill's fit): film-like contrast and roll-off.
    AcesFilmic,
    /// Exact below a knee; above it the colour rolls off with its hue kept.
    Rolloff,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RenderHandle(u64);

impl RenderHandle {
    pub const fn new(raw: u64) -> Self {
        Self(raw)
    }

    pub const fn raw(self) -> u64 {
        self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Transform {
    pub translation: [f32; 3],
    /// Quaternion in `[x, y, z, w]` order.
    pub rotation: [f32; 4],
    pub scale: [f32; 3],
}

impl Transform {
    pub const IDENTITY: Self = Self {
        translation: [0.0, 0.0, 0.0],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0, 1.0, 1.0],
    };
}

impl Default for Transform {
    fn default() -> Self {
        Self::IDENTITY
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum Geometry {
    /// Transform-only hierarchy node with no drawable geometry.
    Group,
    Cube,
    Sphere,
    Quad,
    Point,
    Line {
        a: [f32; 3],
        b: [f32; 3],
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Material {
    pub color: [f32; 4],
    pub wireframe: bool,
}

impl Material {
    pub const DEFAULT: Self = Self {
        color: [1.0, 1.0, 1.0, 1.0],
        wireframe: false,
    };
}

impl Default for Material {
    fn default() -> Self {
        Self::DEFAULT
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RenderLayer {
    #[default]
    Scene,
    Debug,
    Ui,
    Viewmodel,
    /// Drawn behind the world by the backdrop camera (`SetBackdrop`), in
    /// backdrop coordinates: no shadows, probes or world lights but the
    /// directional, ambient and hemisphere ones.
    Backdrop,
}

impl RenderLayer {
    pub fn is_scene(&self) -> bool {
        *self == Self::Scene
    }
}

/// Whether a part casts shadows. Receiving is unchanged; `None` keeps a
/// water plane, glass or a fog card out of every shadow layer and saves the
/// caster cost of small clutter.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ShadowCasting {
    #[default]
    Cast,
    None,
}

impl ShadowCasting {
    pub fn is_cast(&self) -> bool {
        *self == Self::Cast
    }
}

/// Authority provenance remains raw identity data at this border. The renderer
/// may report it in a pick, but cannot turn it into gameplay authority.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RenderMetadata {
    pub source_entity: Option<u64>,
    pub source_scene_node: Option<u64>,
    pub tags: Vec<String>,
    pub label: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RenderNode {
    pub geometry: Geometry,
    pub material: Material,
    pub transform: Transform,
    pub visible: bool,
    pub layer: RenderLayer,
    /// Whether the node's parts cast shadows (`Cast` by default).
    #[serde(default, skip_serializing_if = "ShadowCasting::is_cast")]
    pub shadow_casting: ShadowCasting,
    pub metadata: RenderMetadata,
}

impl RenderNode {
    pub fn new(geometry: Geometry) -> Self {
        Self {
            geometry,
            material: Material::DEFAULT,
            transform: Transform::IDENTITY,
            visible: true,
            layer: RenderLayer::Scene,
            shadow_casting: ShadowCasting::Cast,
            metadata: RenderMetadata::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "op",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
// A retained op is as large as a material definition; the ops are applied
// and retained, not kept in bulk, so the size is not worth an indirection.
#[allow(clippy::large_enum_variant)]
pub enum RenderDiff {
    /// Select a named joint within this node's retained animated-mesh parent.
    /// Local TRS remains relative to that joint; None restores the parent root.
    SetParentJoint {
        handle: RenderHandle,
        joint: Option<String>,
    },
    Create {
        handle: RenderHandle,
        parent: Option<RenderHandle>,
        node: RenderNode,
    },
    Update {
        handle: RenderHandle,
        transform: Option<Transform>,
        material: Option<Material>,
        visible: Option<bool>,
        metadata: Option<RenderMetadata>,
    },
    Destroy {
        handle: RenderHandle,
    },
    /// Replace what a primitive or static mesh instance draws. A static
    /// mesh instance keeps its asset's material slots and its overrides, and
    /// draws the payload's groups with them: a deformed mesh, such as a soft
    /// body's surface each step.
    ReplaceMeshPayload {
        handle: RenderHandle,
        payload: MeshPayloadDescriptor,
    },
    /// Replace only the distance field of a primitive's replaced payload: a
    /// voxel chunk whose neighbour changed within the field's reach keeps
    /// its mesh.
    /// Replaces a payload mesh's distance field alone; `None` drops it (the
    /// scene stopped building fields).
    ReplaceMeshDistanceField {
        handle: RenderHandle,
        field: Option<crate::MeshDistanceField>,
    },
    CreateLight {
        handle: RenderHandle,
        parent: Option<RenderHandle>,
        light: LightDescriptor,
    },
    UpdateLight {
        handle: RenderHandle,
        light: LightDescriptor,
    },
    DefineMaterial {
        material: RenderMaterialDescriptor,
    },
    ReleaseMaterial {
        id: String,
    },
    SetMaterialInstanceParameters {
        handle: RenderHandle,
        slot: u16,
        parameters: Option<MaterialInstanceParameters>,
    },
    DefineTexture {
        texture: TextureDescriptor,
    },
    ReleaseTexture {
        id: String,
    },
    DefineShader {
        shader: ShaderDescriptor,
    },
    ReleaseShader {
        id: String,
    },
    SetSkyBackground {
        background: Option<SkyBackgroundDescriptor>,
    },
    /// Selects one opaque retained viewport clear color and clears any selected sky.
    SetBackgroundColor {
        color: [f32; 4],
    },
    /// Selects the world's distance fog; None turns it off.
    SetFog {
        fog: Option<FogDescriptor>,
    },
    SetToneMapping {
        tone_mapping: ToneMappingDescriptor,
    },
    /// Selects the world's bloom; None turns it off.
    SetBloom {
        bloom: Option<BloomDescriptor>,
    },
    /// Selects auto exposure; None turns it off.
    SetAutoExposure {
        auto_exposure: Option<AutoExposureDescriptor>,
    },
    /// Selects the world's colour grading; None turns it off.
    SetColorGrading {
        color_grading: Option<ColorGradingDescriptor>,
    },
    /// Selects the atmosphere: height fog, sun haze and the sun in the sky;
    /// None turns it off.
    SetAtmosphere {
        atmosphere: Option<AtmosphereDescriptor>,
    },
    /// Selects sun shafts; None turns them off.
    SetSunShafts {
        sun_shafts: Option<SunShaftsDescriptor>,
    },
    /// Selects the moon in slot `slot` (below `MOON_SLOTS`); None takes it
    /// away.
    SetMoon {
        slot: u32,
        moon: Option<MoonDescriptor>,
    },
    /// Selects the star field in the sky; None takes it away.
    SetStars {
        stars: Option<crate::StarsDescriptor>,
    },
    /// Selects the scene's wind; None stills it.
    SetWind {
        wind: Option<WindDescriptor>,
    },
    /// Selects the sky's cloud layer; None clears the sky of clouds.
    SetClouds {
        clouds: Option<CloudsDescriptor>,
    },
    /// Selects how wet the scene's surfaces are; None dries them.
    SetWetness {
        wetness: Option<WetnessDescriptor>,
    },
    /// Selects the snow lying on the scene's surfaces; None clears it.
    SetSnow {
        snow: Option<SnowDescriptor>,
    },
    /// Links the `Backdrop` layer to the world views of camera `camera`, or
    /// with None to every view without a link of its own; a None link
    /// removes it.
    SetBackdrop {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        camera: Option<String>,
        backdrop: Option<BackdropDescriptor>,
    },
    /// Places or replaces cloud region `id`.
    SetCloudRegion {
        id: u32,
        region: CloudRegionDescriptor,
    },
    /// Removes cloud region `id`.
    RemoveCloudRegion {
        id: u32,
    },
    /// Selects the volumetric fog's medium.
    SetVolumetricFog {
        fog: VolumetricFogDescriptor,
    },
    /// Places or replaces fog volume `id`.
    SetFogVolume {
        id: u32,
        volume: FogVolumeDescriptor,
    },
    /// Removes fog volume `id`.
    RemoveFogVolume {
        id: u32,
    },
    /// Places or replaces fog region `id`.
    SetFogRegion {
        id: u32,
        region: FogRegionDescriptor,
    },
    /// Removes fog region `id`.
    RemoveFogRegion {
        id: u32,
    },
    /// Places or moves fog stirrer `id`.
    SetFogStirrer {
        id: u32,
        stirrer: FogStirrerDescriptor,
    },
    /// Removes fog stirrer `id`.
    RemoveFogStirrer {
        id: u32,
    },
    /// Places or replaces decal `id`.
    SetDecal {
        id: u64,
        decal: DecalDescriptor,
    },
    /// Removes decal `id`.
    RemoveDecal {
        id: u64,
    },
    /// Selects the textures decals sample; None draws each decal in its
    /// tint.
    SetDecalAtlas {
        atlas: Option<DecalAtlasDescriptor>,
    },
    /// Selects the precipitation around the camera; None stops it.
    SetPrecipitation {
        precipitation: Option<PrecipitationDescriptor>,
    },
    /// Selects the image effect over each primary view's finished picture;
    /// None removes it.
    SetImageEffect {
        effect: Option<ImageEffectDescriptor>,
    },
    /// The indirect light volume; `None` turns it off.
    SetIndirectLight {
        indirect_light: Option<IndirectLightDescriptor>,
    },
    /// Selects the sky's light; None turns it off.
    SetSkyLight {
        sky_light: Option<SkyLightDescriptor>,
    },
    /// Selects the renderer's settings: its pipeline features and quality.
    SetRendererSettings {
        settings: RendererSettingsDescriptor,
    },
    /// Replaces the named overlay set; an empty set removes it.
    SetOverlaySet {
        name: String,
        set: crate::OverlaySetDescriptor,
    },
    DefineSpriteAtlas {
        atlas: SpriteAtlasDescriptor,
    },
    ReleaseSpriteAtlas {
        id: String,
    },
    DefineStaticMesh {
        asset: StaticMeshAsset,
    },
    ReleaseStaticMesh {
        asset: String,
    },
    DefineAnimatedMesh {
        asset: AnimatedMeshAsset,
    },
    ReleaseAnimatedMesh {
        asset: String,
    },
    CreateStaticMeshInstance {
        handle: RenderHandle,
        parent: Option<RenderHandle>,
        instance: StaticMeshInstanceDescriptor,
    },
    CreateAnimatedMeshInstance {
        handle: RenderHandle,
        parent: Option<RenderHandle>,
        instance: crate::AnimatedMeshInstanceDescriptor,
    },
    /// The focus `handle`'s child nodes morph their meshes about
    /// (`MeshMorph`): a point (x, z) in `handle`'s own space, such as where
    /// a heightfield's rings centre. None draws them unmorphed.
    SetMorphFocus {
        handle: RenderHandle,
        focus: Option<[f64; 2]>,
    },
    /// Many copies of a static mesh drawn as one node (`scatter`): grass,
    /// stones and flowers the Engine placed over a piece of ground.
    CreateScatterPatch {
        handle: RenderHandle,
        parent: Option<RenderHandle>,
        patch: crate::ScatterPatchDescriptor,
    },
    SetAnimatedMeshInspection {
        handle: RenderHandle,
        inspection: crate::AnimatedMeshInspection,
    },
    /// Replaces the instance's product shader value
    /// (`Surface.instance_parameter`).
    SetAnimatedMeshInstanceParameter {
        handle: RenderHandle,
        parameter: [f32; 4],
    },
    /// Replaces how the instance's Gaussian splats draw.
    SetSplatAppearance {
        handle: RenderHandle,
        appearance: crate::SplatAppearance,
    },
    /// Replaces the tints of the instance's splat Gaussian groups; empty
    /// draws every group as baked.
    SetSplatGroupTints {
        handle: RenderHandle,
        tints: Vec<crate::SplatGroupTint>,
    },
    /// Chooses the colour set the instance's Gaussians draw; 0 is their
    /// base colours.
    SetSplatColorSet {
        handle: RenderHandle,
        set: u32,
    },
    SetAnimatedMeshPlayback {
        handle: RenderHandle,
        playback: AnimatedMeshPlaybackCommand,
    },
    /// Replaces the instance's pose controls (`AnimatedMeshPose`); the
    /// default value clears them.
    SetAnimatedMeshPose {
        handle: RenderHandle,
        pose: crate::AnimatedMeshPose,
    },
    /// The pose the Engine evaluated for the instance, replacing the last
    /// one: what realizers draw it in.
    SetEvaluatedPose {
        handle: RenderHandle,
        pose: crate::EvaluatedPose,
    },
    CreateSprite {
        handle: RenderHandle,
        parent: Option<RenderHandle>,
        sprite: SpriteInstanceDescriptor,
    },
    UpdateSprite {
        handle: RenderHandle,
        frame: Option<u32>,
        tint: Option<[f32; 4]>,
        render_order: Option<i32>,
        visible: Option<bool>,
        emission_intensity: Option<f32>,
    },
    /// Many sprites from one atlas drawn as one node (`sprite_batch`):
    /// vegetation or crowds a product places as one unit.
    CreateSpriteBatch {
        handle: RenderHandle,
        parent: Option<RenderHandle>,
        batch: crate::SpriteBatchDescriptor,
    },
    /// Defines or replaces a parts rig's drawing (`parts_rig`).
    DefinePartsRig {
        asset: crate::PartsRigAsset,
    },
    ReleasePartsRig {
        asset: String,
    },
    /// A parts rig drawn on one plane facing the camera; it draws nothing
    /// until its first pose.
    CreatePartsRig {
        handle: RenderHandle,
        parent: Option<RenderHandle>,
        rig: crate::PartsRigInstanceDescriptor,
    },
    /// The pose the Engine evaluated for one view of a parts rig (its index
    /// in the rig's `views`), replacing that view's last one: what realizers
    /// draw the view in.
    SetPartsRigPose {
        handle: RenderHandle,
        view: u32,
        pose: crate::PartsRigPose,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RenderFrameDiff {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publication: Option<RenderFramePublication>,
    pub ops: Vec<RenderDiff>,
}

/// Optional monotonic publication identity for one independently ordered
/// retained stream. The operation count makes a clipped chunk update reject
/// before any renderer state changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RenderFramePublication {
    pub stream: String,
    pub base_revision: u64,
    pub revision: u64,
    pub operation_count: u32,
}

impl RenderFrameDiff {
    pub fn new() -> Self {
        Self::default()
    }

    /// Every mesh payload the frame carries, to move inline streams into
    /// resources (`pack_mesh_resources`).
    pub fn mesh_payloads_mut(&mut self) -> impl Iterator<Item = &mut crate::MeshPayloadDescriptor> {
        self.ops.iter_mut().flat_map(|op| {
            let payloads: Vec<&mut crate::MeshPayloadDescriptor> = match op {
                RenderDiff::ReplaceMeshPayload { payload, .. } => vec![payload],
                RenderDiff::DefineStaticMesh { asset } => vec![&mut asset.payload],
                // Listed so that a new op carrying a payload is added here.
                RenderDiff::SetParentJoint { .. }
                | RenderDiff::SetMorphFocus { .. }
                | RenderDiff::ReplaceMeshDistanceField { .. }
                | RenderDiff::Create { .. }
                | RenderDiff::Update { .. }
                | RenderDiff::Destroy { .. }
                | RenderDiff::CreateLight { .. }
                | RenderDiff::UpdateLight { .. }
                | RenderDiff::DefineMaterial { .. }
                | RenderDiff::ReleaseMaterial { .. }
                | RenderDiff::SetMaterialInstanceParameters { .. }
                | RenderDiff::DefineTexture { .. }
                | RenderDiff::ReleaseTexture { .. }
                | RenderDiff::DefineShader { .. }
                | RenderDiff::ReleaseShader { .. }
                | RenderDiff::SetSkyBackground { .. }
                | RenderDiff::SetBackgroundColor { .. }
                | RenderDiff::SetFog { .. }
                | RenderDiff::SetToneMapping { .. }
                | RenderDiff::SetBloom { .. }
                | RenderDiff::SetAutoExposure { .. }
                | RenderDiff::SetColorGrading { .. }
                | RenderDiff::SetAtmosphere { .. }
                | RenderDiff::SetSunShafts { .. }
                | RenderDiff::SetMoon { .. }
                | RenderDiff::SetStars { .. }
                | RenderDiff::SetWind { .. }
                | RenderDiff::SetClouds { .. }
                | RenderDiff::SetWetness { .. }
                | RenderDiff::SetSnow { .. }
                | RenderDiff::SetBackdrop { .. }
                | RenderDiff::SetCloudRegion { .. }
                | RenderDiff::RemoveCloudRegion { .. }
                | RenderDiff::SetVolumetricFog { .. }
                | RenderDiff::SetFogVolume { .. }
                | RenderDiff::RemoveFogVolume { .. }
                | RenderDiff::SetFogRegion { .. }
                | RenderDiff::RemoveFogRegion { .. }
                | RenderDiff::SetFogStirrer { .. }
                | RenderDiff::RemoveFogStirrer { .. }
                | RenderDiff::SetDecal { .. }
                | RenderDiff::RemoveDecal { .. }
                | RenderDiff::SetDecalAtlas { .. }
                | RenderDiff::SetPrecipitation { .. }
                | RenderDiff::SetImageEffect { .. }
                | RenderDiff::SetIndirectLight { .. }
                | RenderDiff::SetSkyLight { .. }
                | RenderDiff::SetRendererSettings { .. }
                | RenderDiff::SetOverlaySet { .. }
                | RenderDiff::DefineSpriteAtlas { .. }
                | RenderDiff::ReleaseSpriteAtlas { .. }
                | RenderDiff::ReleaseStaticMesh { .. }
                | RenderDiff::DefineAnimatedMesh { .. }
                | RenderDiff::ReleaseAnimatedMesh { .. }
                | RenderDiff::CreateStaticMeshInstance { .. }
                | RenderDiff::CreateAnimatedMeshInstance { .. }
                | RenderDiff::CreateScatterPatch { .. }
                | RenderDiff::SetAnimatedMeshInspection { .. }
                | RenderDiff::SetSplatAppearance { .. }
                | RenderDiff::SetSplatGroupTints { .. }
                | RenderDiff::SetSplatColorSet { .. }
                | RenderDiff::SetAnimatedMeshInstanceParameter { .. }
                | RenderDiff::SetAnimatedMeshPlayback { .. }
                | RenderDiff::SetAnimatedMeshPose { .. }
                | RenderDiff::SetEvaluatedPose { .. }
                | RenderDiff::CreateSprite { .. }
                | RenderDiff::CreateSpriteBatch { .. }
                | RenderDiff::UpdateSprite { .. }
                | RenderDiff::DefinePartsRig { .. }
                | RenderDiff::ReleasePartsRig { .. }
                | RenderDiff::CreatePartsRig { .. }
                | RenderDiff::SetPartsRigPose { .. } => Vec::new(),
            };
            payloads
        })
    }

    /// A frame of operations the Engine built from admitted values. Each
    /// value was validated where it entered the Engine; the frame is not
    /// validated again on its way to the renderer.
    pub fn from_ops(ops: Vec<RenderDiff>) -> Self {
        Self {
            publication: None,
            ops,
        }
    }

    pub fn push(&mut self, operation: RenderDiff) {
        self.ops.push(operation);
    }

    pub fn len(&self) -> usize {
        self.ops.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ops.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum RenderFrameError {
    PublicationOperationCount { expected: u32, actual: usize },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_snapshot_written_before_auto_exposure_had_a_target_aims_at_middle_grey() {
        let auto: AutoExposureDescriptor =
            serde_json::from_str(r#"{"speed":0.05,"minExposure":1.0,"maxExposure":2.5}"#).unwrap();
        assert_eq!(auto.target_luminance, AutoExposureDescriptor::MIDDLE_GREY);
        assert_eq!(auto.check(), Ok(None));
        assert!(AutoExposureDescriptor {
            target_luminance: 0.0,
            ..auto
        }
        .check()
        .is_ok_and(|perceived| perceived.is_some()));
    }

    #[test]
    fn a_spacing_tiny_for_its_extent_is_too_many_probes_not_an_overflow() {
        let volume = IndirectLightDescriptor {
            center: [0.0; 3],
            extent: [1.0; 3],
            spacing: 1e-19,
            bounces: 1,
            ambient: IndirectAmbient::Sky,
        };
        assert_eq!(volume.dims(), [u64::MAX; 3]);
        assert!(volume.check().is_err());
        let fine = IndirectLightDescriptor {
            spacing: 0.25,
            ..volume
        };
        assert_eq!(fine.dims(), [9; 3]);
        assert!(fine.check().is_ok_and(|perceived| perceived.is_some()));
    }

    #[test]
    fn camera_relative_viewmodel_layer_round_trips_without_backend_vocabulary() {
        let mut node = RenderNode::new(Geometry::Group);
        node.layer = RenderLayer::Viewmodel;
        let frame = RenderFrameDiff::from_ops(vec![RenderDiff::Create {
            handle: RenderHandle::new(8),
            parent: None,
            node,
        }]);

        let json = serde_json::to_string(&frame).unwrap();
        assert!(json.contains("\"layer\":\"viewmodel\""));
        assert_eq!(
            serde_json::from_str::<RenderFrameDiff>(&json).unwrap(),
            frame
        );
    }
}
