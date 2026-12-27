//! The lights within the clouds (`clouds.wgsl` `cloud_lamps`): those a
//! product sets (`CameraView.SetCloudLight`), such as a flash of lightning,
//! and the `Glow` of its storms.
//!
//! They change from one frame to the next, so nothing that is made over
//! frames holds them: not the light inside the clouds, nor a view's history
//! of its march. A view with some marches with pipelines of its own
//! (`sky.wgsl` `fs_clouds_march_lamps`), which write their light to a target
//! apart. It is added to the gathered clouds once those are kept for the next
//! frame (`fs_clouds_lamps`). A view without any draws as if there were none.

use glam::Vec2;
use render_model::{
    CloudKind, CloudLightDescriptor, CloudRegionDescriptor, CloudsDescriptor, SceneEnvironment,
};
use render_shaders::{Entry, Features};

use super::views::{covering, FAR_FORMAT, FORMAT};
use crate::frame::{layer_thickness, region_thickness};
use crate::pipelines::{standard, Layouts};

/// `CloudGround.lamps`: the product's lights and every region's glow.
const MOST: usize = CloudLightDescriptor::MAX_LIGHTS + CloudRegionDescriptor::MAX_REGIONS;
pub(crate) const LAMP_BYTES: u64 = 32 * MOST as u64;

/// How high the middle of a cloud is, of its height: where its light is
/// brightest.
const MIDDLE: f32 = 0.38;

/// The rows of the lights within the clouds of `layer` at presentation second
/// `time`: the storms' glow and, with `flashes`, the product's lights. In the
/// flat layer (not `volumetric`) those without a height of their own, and
/// every storm's, stand at its altitude.
pub(crate) fn rows(
    environment: &SceneEnvironment,
    layer: &CloudsDescriptor,
    time: f64,
    volumetric: bool,
    flashes: bool,
) -> Vec<[f32; 8]> {
    let row = |place: Vec2, height: f32, across: f32, up: f32, [r, g, b]: [f32; 3]| {
        [place.x, height, place.y, across, r, g, b, up]
    };
    let regions = || {
        (environment.cloud_regions.values())
            .take(CloudRegionDescriptor::MAX_REGIONS)
            .map(|region| (region, super::centre(region, time)))
    };
    let above = |height: f32| if volumetric { MIDDLE * height } else { 0.0 };
    let glows = regions()
        .filter(|(region, _)| region.kind == CloudKind::Cumulonimbus && region.glow != [0.0; 3])
        .map(|(region, centre)| {
            let height = region_thickness(region, Some(*layer)).max(1.0);
            let across = 1.7 / region.radius.abs();
            let middle = layer.altitude + above(height);
            row(centre, middle, across, 2.2 / height, region.glow)
        });
    let middle_over = |place: [f32; 2]| {
        if !volumetric {
            return layer.altitude;
        }
        let land = environment.weather_map.as_ref();
        // A storm keeps its tower over the land's weather; another region is
        // part of that.
        let tallest = regions()
            .filter(|(region, _)| land.is_none() || region.kind == CloudKind::Cumulonimbus)
            .filter(|(region, centre)| centre.distance(place.into()) < region.radius.abs())
            .map(|(region, _)| region_thickness(region, Some(*layer)))
            .reduce(f32::max);
        let [base, top] = match (tallest, land) {
            (Some(tallest), _) => [layer.altitude, layer.altitude + tallest],
            (None, Some(land)) => land.cloud_over(place, time),
            (None, None) => [layer.altitude, layer.altitude + layer_thickness(layer)],
        };
        base + MIDDLE * (top - base)
    };
    let lights = (environment.cloud_lights.values())
        .filter(|light| flashes && light.is_lit())
        .take(CloudLightDescriptor::MAX_LIGHTS)
        .map(|light| {
            let height = if light.height == 0.0 {
                middle_over(light.center)
            } else {
                light.ground + light.height
            };
            let part = 1.0 / light.reach;
            row(light.center.into(), height, part, part, light.color)
        });
    glows.chain(lights).collect()
}

/// A light within the clouds as `lit` compares it: a region's by its id, or
/// one of the product's.
pub(crate) type Lit = (bool, u32, [f32; 8]);

/// The lights within the clouds, for telling whether they changed. A storm's
/// place is none of it: its light moves with its cloud.
pub(crate) fn lit(environment: &SceneEnvironment) -> Vec<Lit> {
    let glows = (environment.cloud_regions.iter())
        .filter(|(_, region)| region.kind == CloudKind::Cumulonimbus && region.glow != [0.0; 3])
        .map(|(id, region)| {
            let [r, g, b] = region.glow;
            (false, *id, [r, g, b, 0.0, 0.0, 0.0, 0.0, 0.0])
        });
    let lights = (environment.cloud_lights.iter())
        .filter(|(_, light)| light.is_lit())
        .map(|(id, light)| {
            let ([r, g, b], [x, z]) = (light.color, light.center);
            (true, *id, [r, g, b, x, z, light.height, light.reach, 0.0])
        });
    glows.chain(lights).collect()
}

/// What draws them.
pub(crate) struct LampPipelines {
    /// The march, and that before the world, with their light in a target of
    /// its own.
    pub march: wgpu::RenderPipeline,
    pub before: wgpu::RenderPipeline,
    /// That light onto the gathered clouds.
    pub add: wgpu::RenderPipeline,
}

impl LampPipelines {
    /// What makes them, on any thread.
    pub fn maker(
        device: &wgpu::Device,
        layouts: &mut Layouts,
    ) -> impl FnOnce() -> Self + Send + 'static {
        let sky = standard((layouts.shaders).module(device, Entry::Sky, Features::default()));
        let device = device.clone();
        let own = &layouts.cloud_views;
        let marching = [&layouts.frame, &layouts.sky, &layouts.cloud_scape].map(Clone::clone);
        let [march, before, add] = [&own.march, &own.before, &own.lamps].map(Clone::clone);
        move || {
            let [frame, panorama, scape] = &marching;
            let marched = |entry, views| {
                let groups = [Some(frame), Some(panorama), Some(scape), Some(views)];
                let targets = [FORMAT, FAR_FORMAT, FORMAT].map(|format| Some(format.into()));
                covering(&device, &sky, entry, &groups, &targets)
            };
            // As bright as the cloud is opaque, whose opacity stays.
            let component = |src_factor| wgpu::BlendComponent {
                src_factor,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            };
            let onto = wgpu::ColorTargetState {
                format: FORMAT,
                blend: Some(wgpu::BlendState {
                    color: component(wgpu::BlendFactor::DstAlpha),
                    alpha: component(wgpu::BlendFactor::Zero),
                }),
                write_mask: wgpu::ColorWrites::ALL,
            };
            Self {
                march: marched("fs_clouds_march_lamps", &march),
                before: marched("fs_clouds_before_lamps", &before),
                add: covering(
                    &device,
                    &sky,
                    "fs_clouds_lamps",
                    &[None, None, None, Some(&add)],
                    &[Some(onto)],
                ),
            }
        }
    }
}
