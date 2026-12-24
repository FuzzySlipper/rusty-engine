//! What reads each shadow layer of a world view (`shadows.rs`).
//!
//! A layer draws only for a view that reads it, and only then does the atlas
//! hold its page. Opaque surfaces read none of a light whose light rays bring
//! them: direct light (`ray_direct.rs`), or for an ambient light's sky the
//! indirect light of paths (`ray_gi.rs`). Its layer then draws for what the
//! view still draws with maps where the light falls, for an ambient light's
//! sky also for the weather, or not at all. Each of those is a [`ShadowReader`], and
//! `Renderer::shadow_report` tells how many layers each kept in the last
//! frame, and how many it alone did.

use glam::{Mat4, Vec3};

use crate::batch::Frustum;
use crate::camera::CameraMatrices;
use crate::depth;
use crate::frame::ViewLayer;
use crate::shaders::Features;
use crate::shadows::ShadowLayer;
use crate::splats::SplatInstance;
use crate::tables::Aabb;
use crate::Renderer;

/// What reads shadow maps in a view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ShadowReader {
    /// Every surface of a view that does not trace the layer's light.
    Surfaces,
    /// The rain and the snow, and the surfaces they wet and cover, of how
    /// open the sky is under an ambient light.
    Weather,
    /// Lit blended parts: glass, water, fades.
    Blended,
    /// Lit sprites and parts rigs.
    Sprites,
    /// Lit splat figures.
    Splats,
    /// The sea, and the light under it.
    Sea,
    /// Lit particles.
    Particles,
    /// Volumetric fog.
    Fog,
    /// Powder smoke, and the ground it darkens.
    Smoke,
    /// The backdrop's surfaces, of its own cascades.
    Backdrop,
}

impl ShadowReader {
    pub const ALL: [Self; 10] = [
        Self::Surfaces,
        Self::Weather,
        Self::Blended,
        Self::Sprites,
        Self::Splats,
        Self::Sea,
        Self::Particles,
        Self::Fog,
        Self::Smoke,
        Self::Backdrop,
    ];

    /// Its name in the reports.
    pub fn name(self) -> &'static str {
        match self {
            Self::Surfaces => "surfaces",
            Self::Weather => "weather",
            Self::Blended => "blended",
            Self::Sprites => "sprites",
            Self::Splats => "splats",
            Self::Sea => "sea",
            Self::Particles => "particles",
            Self::Fog => "fog",
            Self::Smoke => "smoke",
            Self::Backdrop => "backdrop",
        }
    }
}

/// The readers of one layer.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Readers(u16);

impl Readers {
    pub fn add(&mut self, reader: ShadowReader) {
        self.0 |= 1 << reader as u16;
    }

    pub fn has(self, reader: ShadowReader) -> bool {
        self.0 & (1 << reader as u16) != 0
    }

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub fn join(&mut self, other: Self) {
        self.0 |= other.0;
    }
}

/// The layers a reader kept in the last frame, and those nothing else read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShadowReads {
    pub reader: ShadowReader,
    pub layers: u32,
    pub alone: u32,
}

/// Each reader's count over a frame's layers, those with none left out.
pub(crate) fn count(layers: &[ShadowLayer]) -> Vec<ShadowReads> {
    ShadowReader::ALL
        .into_iter()
        .filter_map(|reader| {
            let mut alone = Readers::default();
            alone.add(reader);
            let of = |wanted: &dyn Fn(Readers) -> bool| {
                layers.iter().filter(|layer| wanted(layer.read)).count() as u32
            };
            let layers = of(&|read| read.has(reader));
            (layers > 0).then(|| ShadowReads {
                reader,
                layers,
                alone: of(&|read| read == alone),
            })
        })
        .collect()
}

/// Whether something in `place` can read the layer. The ground's far shadow
/// has no bounds of its own.
fn meets(layer: &ShadowLayer, frustum: &Frustum, place: &Aabb) -> bool {
    layer.is_horizon()
        || layer.reach().is_none_or(|(centre, range)| {
            centre.clamp(place.min, place.max).distance_squared(centre) <= range * range
        }) && frustum.intersects(place)
}

/// The box around what a camera sees within `reach` metres of its eye.
fn seen_within(camera: &CameraMatrices, reach: f32) -> Aabb {
    let inverse = camera.view_proj.inverse();
    let mut seen = Aabb::EMPTY;
    for x in [-1.0, 1.0] {
        for y in [-1.0, 1.0] {
            let near = inverse.project_point3(Vec3::new(x, y, depth::NEAR));
            let deeper = inverse.project_point3(Vec3::new(x, y, 0.5));
            seen.include(near);
            seen.include(near + (deeper - near).normalize_or_zero() * reach);
        }
    }
    // The far side bulges past its corners.
    let forward = -camera.view.row(2).truncate();
    seen.include(camera.eye + forward * reach);
    seen
}

/// A box of half extents `half` turned about the vertical, around `centre`.
fn turned(centre: [f32; 3], half: [f32; 3], yaw_degrees: f32) -> Aabb {
    let half = Vec3::from(half);
    Aabb {
        min: -half,
        max: half,
    }
    .transformed(
        &(Mat4::from_translation(Vec3::from(centre))
            * Mat4::from_rotation_y(yaw_degrees.to_radians())),
    )
}

fn common(a: &Aabb, b: &Aabb) -> Aabb {
    let (min, max) = (a.min.max(b.min), a.max.min(b.max));
    if min.cmpgt(max).any() {
        Aabb::EMPTY
    } else {
        Aabb { min, max }
    }
}

/// What of a view may read shadow maps.
pub(crate) struct ViewReaders<'a> {
    pub camera: &'a CameraMatrices,
    /// Rays bring its opaque surfaces their direct light.
    pub direct: bool,
    /// Paths bring them their ambient light.
    pub indirect: bool,
    /// It draws rain or snow falling.
    pub precipitation: bool,
    /// Lit sprites and rigs.
    pub sprites: &'a [Aabb],
    pub splats: &'a [SplatInstance],
    /// A sea is in the view, and whether the eye is in it.
    pub sea: Option<bool>,
}

impl Renderer {
    /// Mark what reads each shadow layer in a view of `layer`: all of its
    /// surfaces, or where they trace the layer's light, what else of `view`
    /// it falls on. The offline `reference` traces every light, and only the
    /// weather on its surfaces reads a map (`encode_reference`).
    pub(crate) fn mark_shadow_readers(
        &mut self,
        layer: ViewLayer,
        reference: bool,
        view: &ViewReaders<'_>,
    ) {
        for shadow in &mut self.shadows.layers {
            shadow.readers = Readers::default();
        }
        if layer == ViewLayer::Viewmodel || self.shadows.layers.is_empty() {
            return;
        }
        let traced = |shadow: &ShadowLayer| match shadow.is_sky() {
            true => view.indirect,
            false => view.direct,
        };
        let places =
            (!reference && self.shadows.layers.iter().any(traced)).then(|| self.map_places(view));
        let weather = view.precipitation || self.weather_lies();
        for shadow in &mut self.shadows.layers {
            if shadow.is_backdrop() != (layer == ViewLayer::Backdrop) {
                continue;
            }
            if shadow.is_backdrop() {
                shadow.readers.add(ShadowReader::Backdrop);
            } else if !reference && !traced(shadow) {
                shadow.readers.add(ShadowReader::Surfaces);
            } else {
                if weather && shadow.is_sky() {
                    shadow.readers.add(ShadowReader::Weather);
                }
                let frustum = Frustum::new(&shadow.view_proj);
                for (reader, places) in places.iter().flatten() {
                    if places.iter().any(|place| meets(shadow, &frustum, place)) {
                        shadow.readers.add(*reader);
                    }
                }
            }
            shadow.read.join(shadow.readers);
        }
    }

    /// Whether surfaces are wet or under snow (`lighting.wgsl` `weathered`).
    fn weather_lies(&self) -> bool {
        let environment = &self.tables.environment;
        let wet = match &environment.weather_map {
            Some(map) => map.cells.reach.wet > 0.0,
            None => environment.wetness.is_some_and(|wet| wet.wetness > 0.0),
        };
        wet || environment.snow.is_some_and(|snow| snow.amount > 0.0)
    }

    /// Where each reader stands.
    fn map_places(&self, readers: &ViewReaders<'_>) -> [(ShadowReader, Vec<Aabb>); 7] {
        let list = &self.view_cache(ViewLayer::World).list;
        let parts = &self.tables.parts;
        let blended = list
            .batches
            .iter()
            .filter(|batch| {
                batch.pass.blends()
                    && !parts.state[batch.part as usize]
                        .class
                        .features
                        .contains(Features::UNLIT)
            })
            // A blended batch draws one part, or one run's copies.
            .map(|batch| *parts.cull_bounds(batch.part))
            .collect();
        let splats = (readers.splats.iter())
            .filter(|splat| splat.light.is_some())
            .map(|splat| splat.bounds)
            .collect();
        let particles = (self.particles.drawables())
            .filter(|look| look.descriptor.lit && !look.descriptor.backdrop)
            .map(|look| Aabb {
                min: look.low,
                max: look.high,
            })
            .collect();
        let smoke = (self.tables.environment.powder_smoke.iter())
            .flat_map(|smoke| smoke.clouds.0.iter())
            .filter(|_| self.powder.is_some())
            .map(crate::powder::bounds)
            .collect();
        let sea = match readers.sea {
            // The light falls through the water to whatever depth is seen.
            Some(true) => vec![Aabb {
                min: Vec3::splat(-f32::MAX / 4.0),
                max: Vec3::splat(f32::MAX / 4.0),
            }],
            Some(false) => self
                .ocean
                .as_ref()
                .and_then(|ocean| ocean.heights(self.presentation_time))
                .map(|(low, high)| Aabb {
                    min: Vec3::new(
                        -crate::shadows::SHADOW_FAR * 1e3,
                        low,
                        -crate::shadows::SHADOW_FAR * 1e3,
                    ),
                    max: Vec3::new(
                        crate::shadows::SHADOW_FAR * 1e3,
                        high,
                        crate::shadows::SHADOW_FAR * 1e3,
                    ),
                })
                .into_iter()
                .collect(),
            None => Vec::new(),
        };
        [
            (ShadowReader::Blended, blended),
            (ShadowReader::Sprites, readers.sprites.to_vec()),
            (ShadowReader::Splats, splats),
            (ShadowReader::Sea, sea),
            (ShadowReader::Particles, particles),
            (ShadowReader::Fog, self.fog_places(readers.camera)),
            (ShadowReader::Smoke, smoke),
        ]
    }

    /// Where the volumetric fog a world view draws has any fog to light.
    fn fog_places(&self, camera: &CameraMatrices) -> Vec<Aabb> {
        let Some(reach) = self.volumetric_fog_reach() else {
            return Vec::new();
        };
        let environment = &self.tables.environment;
        let seen = seen_within(camera, reach);
        if environment.volumetric_fog.density > 0.0 {
            return vec![seen];
        }
        let volumes = (environment.fog_volumes.values())
            .map(|volume| turned(volume.center, volume.half_extents, volume.yaw_degrees));
        let regions = (environment.fog_regions.values())
            .map(|region| turned(region.center, region.half_extents, region.yaw_degrees));
        volumes
            .chain(regions)
            .map(|place| common(&place, &seen))
            .filter(|place| !place.is_empty())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_camera_sees_a_box_as_deep_as_it_reaches() {
        let view =
            glam::camera::rh::view::look_to_mat4(Vec3::new(1.0, 2.0, 3.0), Vec3::NEG_Z, Vec3::Y);
        let projection = depth::perspective(1.0, 1.5, 0.1, 500.0);
        let camera = CameraMatrices {
            view_proj: projection * view,
            view,
            projection,
            eye: Vec3::new(1.0, 2.0, 3.0),
        };
        let seen = seen_within(&camera, 20.0);
        assert!((seen.min.z - (3.0 - 20.0)).abs() < 0.2, "{seen:?}");
        assert!(seen.max.z < 3.0);
        assert!(seen.min.x < -5.0 && seen.max.x > 7.0, "{seen:?}");
    }

    #[test]
    fn fog_out_of_sight_reads_nothing() {
        let near = turned([0.0; 3], [2.0, 1.0, 1.0], 90.0);
        assert!((near.max - Vec3::new(1.0, 1.0, 2.0)).abs().max_element() < 1e-5);
        let far = turned([10.0, 0.0, 0.0], [1.0; 3], 0.0);
        assert!(common(&near, &far).is_empty());
    }
}
