//! The modules the renderer makes for itself: the same ones whatever is
//! drawn with them, so the build composes them (`build.rs`, which reads this
//! list too). What a material's features make is composed as it is wanted.

use render_shaders::{Entry, Features};

/// `rays`: with those of the ray scene, which no browser has.
pub(crate) fn own(rays: bool) -> Vec<(Entry, Features)> {
    let mut own = Vec::new();
    // Every renderer as it starts (`a_renderer_starts_without_composing`).
    own.extend(plain(&[
        Entry::Sky,
        Entry::Stars,
        Entry::ShadowRestore,
        Entry::SkyLight,
        Entry::VolumetricFog,
        Entry::FogPass,
        Entry::FogRegion,
        Entry::Splats,
        Entry::SplatLight,
        Entry::SplatCards,
        Entry::SplatBase,
        Entry::ScatterSelect,
        Entry::TerrainDerive,
        Entry::DistanceField,
        Entry::Skin,
        Entry::AmbientOcclusion,
        Entry::Cull,
        Entry::CullOccluders,
        Entry::LightClusters,
        Entry::Hiz,
        Entry::Finish,
        Entry::Post,
        Entry::WaterDepth,
        Entry::Effects,
        Entry::Precipitation,
        Entry::Compose,
        Entry::Particles,
        Entry::Debris,
    ]));
    // One as its scene first has something for it, on the thread that draws.
    own.extend(plain(&[
        Entry::ProbeTexels,
        Entry::Upscale,
        Entry::Labels,
        Entry::CloudNoise,
        Entry::CloudWeather,
        Entry::ImpostorBake,
        Entry::SplatCaster,
        Entry::TerrainHorizon,
        Entry::EyeWaterLight,
        Entry::PowderCells,
        Entry::PowderView,
        Entry::OceanWaves,
        Entry::OceanFoam,
        Entry::OceanMips,
        Entry::OceanPattern,
        Entry::OceanUnder,
    ]));
    let apart = Features::FOG_APART | Features::MOTION;
    own.push((Entry::Labels, Features::ONE_SAMPLE));
    own.push((Entry::Precipitation, Features::MOTION));
    own.extend(each(
        Entry::Effects,
        &[
            Features::MOTION,
            Features::SUBMERGED,
            Features::FOG_APART,
            apart,
            Features::HELD,
        ],
    ));
    own.extend(each(
        Entry::PowderView,
        &[Features::MOTION, Features::FOG_APART, apart],
    ));
    own.extend(each(Entry::Splats, &[Features::FOG_APART]));
    own.extend(each(
        Entry::SplatLight,
        &[Features::FOG_APART, Features::HELD],
    ));
    own.extend(each(
        Entry::OceanSurface,
        &[Features::WATER, Features::WATER | Features::MOTION],
    ));
    if !rays {
        return own;
    }
    own.extend(plain(&[
        Entry::RayInstances,
        Entry::TerrainBoxes,
        Entry::CubeCorners,
        Entry::OceanRays,
        Entry::RayGiComposite,
    ]));
    // With and without the glass on the way to the sun (`slow_passes.rs`).
    for entry in [
        Entry::RayMask,
        Entry::RayDirect,
        Entry::RayGi,
        Entry::VolumetricFog,
    ] {
        own.extend(each(entry, &[Features::RAY_TRACE, Features::GLASS_RAYS]));
    }
    for entry in [Entry::RayGlow, Entry::RayParticles] {
        own.push((entry, Features::RAY_TRACE));
    }
    for entry in [Entry::EyeWaterLight, Entry::PowderCells, Entry::PowderView] {
        own.push((entry, Features::GLASS_RAYS));
    }
    own.push((Entry::Effects, Features::OWN_SUN));
    own.push((Entry::SplatLight, Features::OWN_SUN));
    own.push((Entry::OceanMirror, Features::RAY_REFLECTION));
    own
}

fn plain(entries: &[Entry]) -> impl Iterator<Item = (Entry, Features)> + '_ {
    entries.iter().map(|entry| (*entry, Features::default()))
}

fn each(entry: Entry, features: &[Features]) -> impl Iterator<Item = (Entry, Features)> + '_ {
    features.iter().map(move |features| (entry, *features))
}
