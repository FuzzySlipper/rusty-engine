//! What the scene is drawn under: its sky, weather, light and finish.
//!
//! [`SceneEnvironment`] is the one description of it. The presentation world
//! and the renderer each keep one, and change it only with [`EnvironmentOp`]s.
//! A new setting takes an operation, a field, and its line in
//! [`SceneEnvironment::apply`] and [`SceneEnvironment::operations`].

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{
    AtmosphereDescriptor, AutoExposureDescriptor, BackdropDescriptor, BloomDescriptor,
    CloudRegionDescriptor, CloudsDescriptor, ColorGradingDescriptor, DecalAtlasDescriptor,
    DecalDescriptor, FogDescriptor, FogRegionDescriptor, FogStirrerDescriptor, FogVolumeDescriptor,
    ImageEffectDescriptor, IndirectLightDescriptor, MoonDescriptor, PrecipitationDescriptor,
    RendererSettingsDescriptor, SkyBackgroundDescriptor, SkyLightDescriptor, SnowDescriptor,
    StarsDescriptor, SunShaftsDescriptor, ToneMappingDescriptor, VolumetricFogDescriptor,
    WetnessDescriptor, WindDescriptor, MOON_SLOTS,
};

/// One change to the [`SceneEnvironment`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "op",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum EnvironmentOp {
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
        stars: Option<StarsDescriptor>,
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
}

/// What is drawn behind the scene.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum SceneBackground {
    /// Nothing selected: the Engine's default clear colour.
    #[default]
    Default,
    Color([f32; 4]),
    Sky(SkyBackgroundDescriptor),
}

/// What the scene is drawn under. The default is an environment nothing has
/// been selected in.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SceneEnvironment {
    pub background: SceneBackground,
    pub fog: Option<FogDescriptor>,
    pub tone_mapping: ToneMappingDescriptor,
    pub bloom: Option<BloomDescriptor>,
    pub auto_exposure: Option<AutoExposureDescriptor>,
    pub color_grading: Option<ColorGradingDescriptor>,
    pub atmosphere: Option<AtmosphereDescriptor>,
    pub sun_shafts: Option<SunShaftsDescriptor>,
    /// The moons in the sky by slot.
    pub moons: [Option<MoonDescriptor>; MOON_SLOTS],
    pub stars: Option<StarsDescriptor>,
    pub wind: Option<WindDescriptor>,
    /// The sky's cloud layer.
    pub clouds: Option<CloudsDescriptor>,
    /// How wet the scene's surfaces are.
    pub wetness: Option<WetnessDescriptor>,
    /// The snow lying on the scene's surfaces.
    pub snow: Option<SnowDescriptor>,
    /// The backdrop layer's links: every view's (None) and each camera's own.
    pub backdrops: BTreeMap<Option<String>, BackdropDescriptor>,
    /// The cloud regions over the cloud layer.
    pub cloud_regions: BTreeMap<u32, CloudRegionDescriptor>,
    /// The volumetric fog's medium.
    pub volumetric_fog: VolumetricFogDescriptor,
    pub fog_volumes: BTreeMap<u32, FogVolumeDescriptor>,
    /// The fog regions the volumetric fog moves, and the stirrers moving them.
    pub fog_regions: BTreeMap<u32, FogRegionDescriptor>,
    pub fog_stirrers: BTreeMap<u32, FogStirrerDescriptor>,
    pub decal_atlas: Option<DecalAtlasDescriptor>,
    pub decals: BTreeMap<u64, DecalDescriptor>,
    /// The precipitation around the camera.
    pub precipitation: Option<PrecipitationDescriptor>,
    /// The image effect over each primary view.
    pub image_effect: Option<ImageEffectDescriptor>,
    pub indirect_light: Option<IndirectLightDescriptor>,
    /// The sky's light: the background as an environment.
    pub sky_light: Option<SkyLightDescriptor>,
    /// The renderer settings the product selected at runtime; None while its
    /// manifest's initial values stand.
    pub renderer_settings: Option<RendererSettingsDescriptor>,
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

impl SceneEnvironment {
    /// Makes one change; whether it changed anything.
    pub fn apply(&mut self, op: &EnvironmentOp) -> bool {
        match op {
            EnvironmentOp::SetSkyBackground { background } => set(
                &mut self.background,
                &background
                    .clone()
                    .map_or(SceneBackground::Default, SceneBackground::Sky),
            ),
            EnvironmentOp::SetBackgroundColor { color } => {
                set(&mut self.background, &SceneBackground::Color(*color))
            }
            EnvironmentOp::SetToneMapping { tone_mapping } => {
                set(&mut self.tone_mapping, tone_mapping)
            }
            EnvironmentOp::SetFog { fog } => set(&mut self.fog, fog),
            EnvironmentOp::SetBloom { bloom } => set(&mut self.bloom, bloom),
            EnvironmentOp::SetAutoExposure { auto_exposure } => {
                set(&mut self.auto_exposure, auto_exposure)
            }
            EnvironmentOp::SetColorGrading { color_grading } => {
                set(&mut self.color_grading, color_grading)
            }
            EnvironmentOp::SetAtmosphere { atmosphere } => set(&mut self.atmosphere, atmosphere),
            EnvironmentOp::SetSunShafts { sun_shafts } => set(&mut self.sun_shafts, sun_shafts),
            EnvironmentOp::SetStars { stars } => set(&mut self.stars, stars),
            EnvironmentOp::SetWind { wind } => set(&mut self.wind, wind),
            EnvironmentOp::SetClouds { clouds } => set(&mut self.clouds, clouds),
            EnvironmentOp::SetWetness { wetness } => set(&mut self.wetness, wetness),
            EnvironmentOp::SetSnow { snow } => set(&mut self.snow, snow),
            EnvironmentOp::SetPrecipitation { precipitation } => {
                set(&mut self.precipitation, precipitation)
            }
            EnvironmentOp::SetIndirectLight { indirect_light } => {
                set(&mut self.indirect_light, indirect_light)
            }
            EnvironmentOp::SetSkyLight { sky_light } => set(&mut self.sky_light, sky_light),
            EnvironmentOp::SetMoon { slot, moon } => self
                .moons
                .get_mut(*slot as usize)
                .is_some_and(|current| set(current, moon)),
            EnvironmentOp::SetBackdrop { camera, backdrop } => match backdrop {
                Some(backdrop) => place(&mut self.backdrops, camera, backdrop),
                None => self.backdrops.remove(camera).is_some(),
            },
            EnvironmentOp::SetCloudRegion { id, region } => {
                place(&mut self.cloud_regions, id, region)
            }
            EnvironmentOp::RemoveCloudRegion { id } => self.cloud_regions.remove(id).is_some(),
            EnvironmentOp::SetVolumetricFog { fog } => set(&mut self.volumetric_fog, fog),
            EnvironmentOp::SetFogVolume { id, volume } => place(&mut self.fog_volumes, id, volume),
            EnvironmentOp::RemoveFogVolume { id } => self.fog_volumes.remove(id).is_some(),
            EnvironmentOp::SetFogRegion { id, region } => place(&mut self.fog_regions, id, region),
            EnvironmentOp::RemoveFogRegion { id } => self.fog_regions.remove(id).is_some(),
            EnvironmentOp::SetFogStirrer { id, stirrer } => {
                place(&mut self.fog_stirrers, id, stirrer)
            }
            EnvironmentOp::RemoveFogStirrer { id } => self.fog_stirrers.remove(id).is_some(),
            EnvironmentOp::SetDecal { id, decal } => place(&mut self.decals, id, decal),
            EnvironmentOp::RemoveDecal { id } => self.decals.remove(id).is_some(),
            EnvironmentOp::SetDecalAtlas { atlas } => set(&mut self.decal_atlas, atlas),
            EnvironmentOp::SetImageEffect { effect } => set(&mut self.image_effect, effect),
            EnvironmentOp::SetRendererSettings { settings } => {
                set(&mut self.renderer_settings, &Some(*settings))
            }
        }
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

    /// The changes that make this environment of a default one.
    pub fn operations(&self) -> Vec<EnvironmentOp> {
        let mut ops = vec![match &self.background {
            SceneBackground::Default => EnvironmentOp::SetSkyBackground { background: None },
            SceneBackground::Sky(sky) => EnvironmentOp::SetSkyBackground {
                background: Some(sky.clone()),
            },
            SceneBackground::Color(color) => EnvironmentOp::SetBackgroundColor { color: *color },
        }];
        if self.tone_mapping != ToneMappingDescriptor::NONE {
            ops.push(EnvironmentOp::SetToneMapping {
                tone_mapping: self.tone_mapping,
            });
        }
        if self.fog.is_some() {
            ops.push(EnvironmentOp::SetFog { fog: self.fog });
        }
        if self.bloom.is_some() {
            ops.push(EnvironmentOp::SetBloom { bloom: self.bloom });
        }
        if self.auto_exposure.is_some() {
            ops.push(EnvironmentOp::SetAutoExposure {
                auto_exposure: self.auto_exposure,
            });
        }
        if self.color_grading.is_some() {
            ops.push(EnvironmentOp::SetColorGrading {
                color_grading: self.color_grading,
            });
        }
        if self.atmosphere.is_some() {
            ops.push(EnvironmentOp::SetAtmosphere {
                atmosphere: self.atmosphere,
            });
        }
        if self.sun_shafts.is_some() {
            ops.push(EnvironmentOp::SetSunShafts {
                sun_shafts: self.sun_shafts,
            });
        }
        for (slot, moon) in self.moons.iter().enumerate() {
            if moon.is_some() {
                ops.push(EnvironmentOp::SetMoon {
                    slot: slot as u32,
                    moon: moon.clone(),
                });
            }
        }
        if self.stars.is_some() {
            ops.push(EnvironmentOp::SetStars {
                stars: self.stars.clone(),
            });
        }
        if self.wind.is_some() {
            ops.push(EnvironmentOp::SetWind { wind: self.wind });
        }
        if self.clouds.is_some() {
            ops.push(EnvironmentOp::SetClouds {
                clouds: self.clouds,
            });
        }
        if self.wetness.is_some() {
            ops.push(EnvironmentOp::SetWetness {
                wetness: self.wetness,
            });
        }
        if self.snow.is_some() {
            ops.push(EnvironmentOp::SetSnow { snow: self.snow });
        }
        for (camera, backdrop) in &self.backdrops {
            ops.push(EnvironmentOp::SetBackdrop {
                camera: camera.clone(),
                backdrop: Some(*backdrop),
            });
        }
        for (id, region) in &self.cloud_regions {
            ops.push(EnvironmentOp::SetCloudRegion {
                id: *id,
                region: *region,
            });
        }
        if self.volumetric_fog != VolumetricFogDescriptor::DEFAULT {
            let fog = self.volumetric_fog;
            ops.push(EnvironmentOp::SetVolumetricFog { fog });
        }
        for (id, volume) in &self.fog_volumes {
            ops.push(EnvironmentOp::SetFogVolume {
                id: *id,
                volume: *volume,
            });
        }
        for (id, region) in &self.fog_regions {
            ops.push(EnvironmentOp::SetFogRegion {
                id: *id,
                region: *region,
            });
        }
        for (id, stirrer) in &self.fog_stirrers {
            ops.push(EnvironmentOp::SetFogStirrer {
                id: *id,
                stirrer: *stirrer,
            });
        }
        if self.decal_atlas.is_some() {
            ops.push(EnvironmentOp::SetDecalAtlas {
                atlas: self.decal_atlas.clone(),
            });
        }
        for (id, decal) in &self.decals {
            ops.push(EnvironmentOp::SetDecal {
                id: *id,
                decal: decal.clone(),
            });
        }
        if self.precipitation.is_some() {
            ops.push(EnvironmentOp::SetPrecipitation {
                precipitation: self.precipitation,
            });
        }
        if self.image_effect.is_some() {
            ops.push(EnvironmentOp::SetImageEffect {
                effect: self.image_effect.clone(),
            });
        }
        if self.indirect_light.is_some() {
            ops.push(EnvironmentOp::SetIndirectLight {
                indirect_light: self.indirect_light,
            });
        }
        if self.sky_light.is_some() {
            ops.push(EnvironmentOp::SetSkyLight {
                sky_light: self.sky_light,
            });
        }
        if let Some(settings) = self.renderer_settings {
            ops.push(EnvironmentOp::SetRendererSettings { settings });
        }
        ops
    }
}
