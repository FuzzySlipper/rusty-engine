//! What the scene is drawn under: its sky, weather, light and finish.
//!
//! [`SceneEnvironment`] is the one description of it. The presentation world
//! and the renderer each keep one, and change it only with [`EnvironmentOp`]s.
//! [`scene_environment!`] declares each setting once: its line there is its
//! field, its operation, how that operation is applied, and how a snapshot
//! replays it.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::{
    AtmosphereDescriptor, AutoExposureDescriptor, BackdropDescriptor, BloomDescriptor,
    CloudLightDescriptor, CloudRegionDescriptor, CloudsDescriptor, ColorGradingDescriptor,
    DecalAtlasDescriptor, DecalDescriptor, FogDescriptor, FogFieldDescriptor, FogRegionDescriptor,
    FogStirrerDescriptor, FogVolumeDescriptor, GroundMarksDescriptor, ImageEffectDescriptor,
    IndirectLightDescriptor, MoonDescriptor, OceanDescriptor, OceanDryVolumeDescriptor,
    PowderSmokeDescriptor, PrecipitationDescriptor, RendererSettingsDescriptor,
    SkyBackgroundDescriptor, SkyLightDescriptor, SnowDescriptor, StarsDescriptor,
    SunShaftsDescriptor, ToneMappingDescriptor, VolumetricFogDescriptor, WaterBodyDescriptor,
    WaterBodyId, WeatherMapDescriptor, WetnessDescriptor, WindDescriptor, MOON_SLOTS,
};

/// What is drawn behind the scene.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum SceneBackground {
    /// Nothing selected: the Engine's default clear colour.
    #[default]
    Default,
    Color([f32; 4]),
    Sky(SkyBackgroundDescriptor),
}

/// Replaces `current` with `value`; whether they differed.
fn set<T: Clone + PartialEq>(current: &mut T, value: &T) -> bool {
    let changed = current != value;
    if changed {
        current.clone_from(value);
    }
    changed
}

/// Places `value` under `key`; whether another or none was there.
fn place<K: Clone + Ord, V: Clone + PartialEq>(
    placed: &mut BTreeMap<K, V>,
    key: &K,
    value: &V,
) -> bool {
    let changed = placed.get(key) != Some(value);
    if changed {
        placed.insert(key.clone(), value.clone());
    }
    changed
}

/// Declares [`EnvironmentOp`] and [`SceneEnvironment`]:
///
/// - `settings`: one value each, replaced by its operation. A snapshot
///   replays those that differ from their default.
/// - `placed`: values by id, with an operation that places one and one that
///   removes it.
/// - `other_fields` and `other_operations`: what is neither, whose replay is
///   [`SceneEnvironment::other_operations`].
macro_rules! scene_environment {
    (
        settings {$(
            $(#[$setting_doc:meta])*
            $setting:ident: $setting_type:ty = $Set:ident { $set_value:ident },
        )*}
        placed {$(
            $(#[$placed_doc:meta])*
            $placed:ident: $id:ty => $placed_type:ty =
                $Place:ident { $place_value:ident } / $Remove:ident,
        )*}
        other_fields {$(
            $(#[$field_doc:meta])*
            $field:ident: $field_type:ty,
        )*}
        other_operations($environment:ident) {$(
            $(#[$op_doc:meta])*
            $Op:ident {$(
                $(#[$op_attribute:meta])*
                $op_field:ident: $op_type:ty,
            )*} => $apply:expr,
        )*}
    ) => {
        /// One change to the [`SceneEnvironment`].
        #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
        #[serde(
            rename_all = "camelCase",
            rename_all_fields = "camelCase",
            deny_unknown_fields
        )]
        pub enum EnvironmentOp {
            $(
                $(#[$setting_doc])*
                $Set { $set_value: $setting_type },
            )*
            $(
                /// Places or replaces the one with this id.
                $(#[$placed_doc])*
                $Place { id: $id, $place_value: $placed_type },
                /// Removes the one with this id.
                $Remove { id: $id },
            )*
            $(
                $(#[$op_doc])*
                $Op {$(
                    $(#[$op_attribute])*
                    $op_field: $op_type,
                )*},
            )*
        }

        /// What the scene is drawn under. The default is an environment
        /// nothing has been selected in.
        #[derive(Debug, Clone, Default, PartialEq)]
        pub struct SceneEnvironment {
            $(
                $(#[$setting_doc])*
                pub $setting: $setting_type,
            )*
            $(
                $(#[$placed_doc])*
                pub $placed: BTreeMap<$id, $placed_type>,
            )*
            $(
                $(#[$field_doc])*
                pub $field: $field_type,
            )*
        }

        impl SceneEnvironment {
            /// Makes one change; whether it changed anything.
            pub fn apply(&mut self, op: &EnvironmentOp) -> bool {
                let $environment = self;
                match op {
                    $(EnvironmentOp::$Set { $set_value } => {
                        set(&mut $environment.$setting, $set_value)
                    })*
                    $(
                        EnvironmentOp::$Place { id, $place_value } => {
                            place(&mut $environment.$placed, id, $place_value)
                        }
                        EnvironmentOp::$Remove { id } => {
                            $environment.$placed.remove(id).is_some()
                        }
                    )*
                    $(EnvironmentOp::$Op { $($op_field),* } => $apply,)*
                }
            }

            /// The changes that make this environment of a default one.
            pub fn operations(&self) -> Vec<EnvironmentOp> {
                let mut ops = self.other_operations();
                $(if self.$setting != <$setting_type>::default() {
                    ops.push(EnvironmentOp::$Set {
                        $set_value: self.$setting.clone(),
                    });
                })*
                $(for (id, value) in &self.$placed {
                    ops.push(EnvironmentOp::$Place {
                        id: *id,
                        $place_value: value.clone(),
                    });
                })*
                ops
            }
        }
    };
}

scene_environment! {
    settings {
        /// The world's distance fog; None is without.
        fog: Option<FogDescriptor> = SetFog { fog },
        tone_mapping: ToneMappingDescriptor = SetToneMapping { tone_mapping },
        /// The world's bloom; None is without.
        bloom: Option<BloomDescriptor> = SetBloom { bloom },
        /// Auto exposure; None is without.
        auto_exposure: Option<AutoExposureDescriptor> = SetAutoExposure { auto_exposure },
        /// The world's colour grading; None is without.
        color_grading: Option<ColorGradingDescriptor> = SetColorGrading { color_grading },
        /// The atmosphere: height fog, sun haze and the sun in the sky; None
        /// is without.
        atmosphere: Option<AtmosphereDescriptor> = SetAtmosphere { atmosphere },
        /// Sun shafts; None is without.
        sun_shafts: Option<SunShaftsDescriptor> = SetSunShafts { sun_shafts },
        /// The star field in the sky; None is without.
        stars: Option<StarsDescriptor> = SetStars { stars },
        /// The scene's wind; None is still.
        wind: Option<WindDescriptor> = SetWind { wind },
        /// The sky's cloud layer; None is a sky clear of clouds.
        clouds: Option<CloudsDescriptor> = SetClouds { clouds },
        /// How wet the scene's surfaces are; None is dry.
        wetness: Option<WetnessDescriptor> = SetWetness { wetness },
        /// The snow lying on the scene's surfaces; None is bare.
        snow: Option<SnowDescriptor> = SetSnow { snow },
        /// The weather over the land, which the clouds, the ground fog and
        /// the wet ground are read from; None is the scene's own cloud layer
        /// and wetness everywhere.
        weather_map: Option<WeatherMapDescriptor> = SetWeatherMap { map },
        /// The volumetric fog's medium.
        volumetric_fog: VolumetricFogDescriptor = SetVolumetricFog { fog },
        /// The textures decals sample; None draws each decal in its tint.
        decal_atlas: Option<DecalAtlasDescriptor> = SetDecalAtlas { atlas },
        /// The precipitation around the camera; None is without.
        precipitation: Option<PrecipitationDescriptor> = SetPrecipitation { precipitation },
        /// The powder smoke in the open air; None is without.
        powder_smoke: Option<PowderSmokeDescriptor> = SetPowderSmoke { smoke },
        /// The image effect over each primary view's finished picture; None
        /// is without.
        image_effect: Option<ImageEffectDescriptor> = SetImageEffect { effect },
        /// The indirect light volume; None is without.
        indirect_light: Option<IndirectLightDescriptor> = SetIndirectLight { indirect_light },
        /// The sky's light: the background as an environment; None is
        /// without.
        sky_light: Option<SkyLightDescriptor> = SetSkyLight { sky_light },
        /// The sea; None is without.
        ocean: Option<OceanDescriptor> = SetOcean { ocean },
        /// The bed and shelter around the sea's shores, in the sea's own
        /// coordinates; None is open water of the sea's depth (or
        /// `ocean_outer_coast` if set).
        ocean_coast: Option<Arc<svc_ocean::Coast>> = SetOceanCoast { coast },
        /// The coarse outer coast used beyond `ocean_coast`'s margin, in the
        /// sea's own coordinates; None is open water past `ocean_coast`.
        ocean_outer_coast: Option<Arc<svc_ocean::Coast>> = SetOceanOuterCoast { coast },
        /// The soft grounds and the grid of the marks in them; None is
        /// without.
        ground_marks: Option<GroundMarksDescriptor> = SetGroundMarks { marks },
    }
    placed {
        /// The cloud regions over the cloud layer.
        cloud_regions: u32 => CloudRegionDescriptor =
            SetCloudRegion { region } / RemoveCloudRegion,
        /// The lights within the clouds.
        cloud_lights: u32 => CloudLightDescriptor = SetCloudLight { light } / RemoveCloudLight,
        /// The fog volumes.
        fog_volumes: u32 => FogVolumeDescriptor = SetFogVolume { volume } / RemoveFogVolume,
        /// The fog regions the volumetric fog moves.
        fog_regions: u32 => FogRegionDescriptor = SetFogRegion { region } / RemoveFogRegion,
        /// What the cells of the fog regions of the same ids rest at.
        fog_fields: u32 => FogFieldDescriptor = SetFogField { field } / RemoveFogField,
        /// The stirrers moving the fog regions.
        fog_stirrers: u32 => FogStirrerDescriptor =
            SetFogStirrer { stirrer } / RemoveFogStirrer,
        /// The spaces the sea stays out of.
        ocean_dry_volumes: u32 => OceanDryVolumeDescriptor =
            PlaceOceanDryVolume { volume } / RemoveOceanDryVolume,
        /// The waters of voxel places and water fields.
        water_bodies: WaterBodyId => WaterBodyDescriptor = SetWaterBody { body } / RemoveWaterBody,
        /// The tiles of marks in soft ground.
        mark_tiles: svc_ground_marks::TileKey => Arc<svc_ground_marks::Marks> =
            SetMarkTile { tile } / RemoveMarkTile,
        /// The decals.
        decals: u64 => DecalDescriptor = SetDecal { decal } / RemoveDecal,
    }
    other_fields {
        background: SceneBackground,
        /// The moons in the sky by slot.
        moons: [Option<MoonDescriptor>; MOON_SLOTS],
        /// The backdrop layer's links: every view's (None) and each camera's
        /// own.
        backdrops: BTreeMap<Option<String>, BackdropDescriptor>,
        /// The renderer settings the product selected at runtime; None while
        /// its manifest's initial values stand.
        renderer_settings: Option<RendererSettingsDescriptor>,
    }
    other_operations(environment) {
        SetSkyBackground {
            background: Option<SkyBackgroundDescriptor>,
        } => set(
            &mut environment.background,
            &background
                .clone()
                .map_or(SceneBackground::Default, SceneBackground::Sky),
        ),
        /// Selects one opaque retained viewport clear color and clears any
        /// selected sky.
        SetBackgroundColor {
            color: [f32; 4],
        } => set(&mut environment.background, &SceneBackground::Color(*color)),
        /// Selects the moon in slot `slot` (below `MOON_SLOTS`); None takes
        /// it away.
        SetMoon {
            slot: u32,
            moon: Option<MoonDescriptor>,
        } => environment
            .moons
            .get_mut(*slot as usize)
            .is_some_and(|current| set(current, moon)),
        /// Links the `Backdrop` layer to the world views of camera `camera`,
        /// or with None to every view without a link of its own; a None link
        /// removes it.
        SetBackdrop {
            #[serde(default, skip_serializing_if = "Option::is_none")]
            camera: Option<String>,
            backdrop: Option<BackdropDescriptor>,
        } => match backdrop {
            Some(backdrop) => place(&mut environment.backdrops, camera, backdrop),
            None => environment.backdrops.remove(camera).is_some(),
        },
        /// Selects the renderer's settings: its pipeline features and
        /// quality.
        SetRendererSettings {
            settings: RendererSettingsDescriptor,
        } => set(&mut environment.renderer_settings, &Some(*settings)),
    }
}

impl SceneEnvironment {
    /// Whether the scene has fog a view finishes by distance: its own, or
    /// what may lie on the land.
    pub fn has_distance_fog(&self) -> bool {
        self.fog.is_some() || self.weather_map.is_some()
    }

    /// Whether there is powder smoke in the air, not only word of how it is
    /// to look.
    pub fn has_powder_smoke(&self) -> bool {
        (self.powder_smoke.as_ref()).is_some_and(|smoke| !smoke.clouds.0.is_empty())
    }

    /// The textures the environment draws with.
    pub fn textures(&self) -> impl Iterator<Item = &String> {
        let sky = match &self.background {
            SceneBackground::Sky(sky) => Some(sky),
            _ => None,
        };
        let blend = sky.and_then(|sky| sky.blend.as_ref());
        let atlases = self.decal_atlas.iter().chain(
            self.decals
                .values()
                .filter_map(|decal| decal.atlas.as_ref()),
        );
        sky.map(|sky| &sky.texture)
            .into_iter()
            .chain(blend.map(|blend| &blend.texture))
            .chain(
                self.moons
                    .iter()
                    .flatten()
                    .filter_map(|moon| moon.texture.as_ref()),
            )
            .chain(self.stars.iter().filter_map(|stars| stars.band.as_ref()))
            .chain(atlases.flat_map(|atlas| {
                [&atlas.color, &atlas.normals, &atlas.emission]
                    .into_iter()
                    .flatten()
            }))
            .chain(
                self.image_effect
                    .iter()
                    .flat_map(|effect| effect.textures.iter().flatten()),
            )
    }

    /// The replay of what the declaration names under `other_fields`.
    fn other_operations(&self) -> Vec<EnvironmentOp> {
        let mut ops = vec![match &self.background {
            SceneBackground::Default => EnvironmentOp::SetSkyBackground { background: None },
            SceneBackground::Sky(sky) => EnvironmentOp::SetSkyBackground {
                background: Some(sky.clone()),
            },
            SceneBackground::Color(color) => EnvironmentOp::SetBackgroundColor { color: *color },
        }];
        for (slot, moon) in self.moons.iter().enumerate() {
            if moon.is_some() {
                ops.push(EnvironmentOp::SetMoon {
                    slot: slot as u32,
                    moon: moon.clone(),
                });
            }
        }
        for (camera, backdrop) in &self.backdrops {
            ops.push(EnvironmentOp::SetBackdrop {
                camera: camera.clone(),
                backdrop: Some(*backdrop),
            });
        }
        if let Some(settings) = self.renderer_settings {
            ops.push(EnvironmentOp::SetRendererSettings { settings });
        }
        ops
    }
}
