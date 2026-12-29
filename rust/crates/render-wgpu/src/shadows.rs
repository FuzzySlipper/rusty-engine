//! Shadow maps for lights that request them, when the host enables shadows
//! (`RendererSettingsDescriptor::shadows`; products opt in through their manifest).
//!
//! Each shadowed light takes layers of the shadow atlas: four cascades for a
//! directional light, one layer for a spot light, six for a point light. A
//! layer is a square tile of 256 to 2048 texels (the light's resolution, else
//! 512, or 1024 for a cascade) in a 2048² page of one depth texture array;
//! pages are cut into tiles of one size and grow with the lights that ask.
//! Every shown scene part casts and every lit part receives, so a new object
//! needs no shadow setup. Each layer draws only the casters inside its view
//! and, for a point or spot light with a range, inside that range. With a
//! budget (`RendererSettingsDescriptor::shadow_budget`), only the lights
//! `choose` keeps cast so; the lamps left out cast through tiles of 64 texels,
//! which keep their light behind walls. So do those whose layers would take
//! more pages than the device's texture arrays have layers.
//!
//! The shadow cameras: spot lights over twice the cone angle; point lights
//! over six 90° faces; both with near 0.5 and far = range, or 500 without
//! one. Casters render both their faces with a slope-scaled depth bias (in an
//! ambient light's sky layer, single-sided parts their back faces alone).
//! Receivers look a layer up from one and a half of its texels along their
//! normal (two and a half for a soft light), then take a 3×3 PCF (5×5 for a
//! soft light) with linear comparison filtering, kept inside the layer's
//! tile.
//!
//! What stands nearer a spot or point light than that casts through a second
//! view of the layer, from 0.01 to 0.5, into the same tile at the map's
//! nearest depth: everything past 0.5 behind it is in its shadow. Only faces
//! toward the light cast there, so the shell of a lantern around its lamp,
//! seen from within, does not shut it in, nor do the solid cells of a voxel
//! volume it is in. Sprites, rigs, splats and scatter copies cast through the
//! first view alone.
//!
//! A directional light's cascades follow each world view's camera. They split
//! the view depth from the camera's near plane to the light's range (100 m by
//! default, never past the camera's far plane) with a practical split. Each
//! cascade is an orthographic box around the bounding sphere of its slice of
//! the camera frustum, so turning the camera keeps its size, with its centre
//! snapped to whole texels so moving the camera does not shimmer. It reaches
//! 500 toward the light, so casters outside the slice still cast into it.
//! Receivers pick a cascade by view depth and blend into the next over the
//! last tenth of each; past the last there is no shadow. With
//! `steady_sun_shadows` they are squares held to the world instead
//! (`sun_squares.rs`).
//!
//! An ambient light that requests shadows casts one sky layer: straight down
//! from 250 above its place over a ±32 box, snapped to its texels
//! so a light that follows the player does not shimmer. Its light reaches a
//! fragment as the sky does, scaled by a wider 5×5 PCF, so ground under rock
//! (a cave, an overhang, a roofed room) loses it and open ground keeps it.
//!
//! A layer is re-rendered only when its view changed or a caster in it was
//! added, removed, moved or posed; a light changing colour or intensity
//! re-renders nothing. Cascades change view as the camera moves, squares now
//! and then. Under a view that holds, only the rectangle a caster's change
//! reaches is drawn again (`shadow_area.rs`).
//!
//! Past the layers' capacity the views buffer and layer uniform hold the
//! camera slot, which the ambient occlusion pre-pass writes a view's camera
//! into so the caster shaders draw the view's depth
//! (`ambient_occlusion.rs`), then a slot for each layer's near view.

use std::collections::HashSet;

use glam::camera::rh::view::look_to_mat4;
use glam::{Mat3, Mat4, Vec2, Vec3, Vec4};
use render_model::{
    LightDescriptor, LightShadowIntent, LightShadowSettings, RenderHandle, RenderLayer,
};

use crate::batch::{self, Casters, Frustum};
use crate::camera::CameraMatrices;
use crate::depth;
use crate::ids::{IdMap, PartSet};
use crate::shadow_area::Stale;
use crate::shadow_readers::Readers;
use crate::tables::{Aabb, PartId, Parts};
use crate::target::DEPTH_FORMAT;

/// The atlas page side: every layer is a square tile of a page.
pub(crate) const PAGE_SIZE: u32 = 2048;
/// The smallest layer; a resolution rounds up to a power of two between
/// this and a page.
const MIN_LAYER_SIZE: u32 = SMALL_LAYER_SIZE;
/// The least a light may ask for.
const MIN_ASKED_SIZE: u32 = 256;
/// A layer of a lamp that a budget, or the device's pages, leave out: enough
/// that its light stays behind walls.
const SMALL_LAYER_SIZE: u32 = 64;
/// The most of those: what one page holds, 170 point lamps' faces.
const SMALL_LAYERS: u32 = (PAGE_SIZE / SMALL_LAYER_SIZE).pow(2);
/// Layer sizes by light kind when the light names none.
const DEFAULT_LAYER_SIZE: u32 = 512;
const DEFAULT_CASCADE_SIZE: u32 = 1024;
/// What is nearer a lamp than this casts by its faces toward it alone: here,
/// through a layer's near view, and where rays trace it (`ray.wgsl`
/// `LAMP_NEAR`).
const SHADOW_NEAR: f32 = 0.5;
/// Where a layer's near view starts (`ray.wgsl` `LAMP_SKIN`).
const NEAR_VIEW_NEAR: f32 = 0.01;
/// The shadow lane (`Light.extra.w`) of a light that casts and has no layer:
/// no layer to what reads a shadow map, a light to trace to what rays light
/// (`ray_direct.rs`).
pub(crate) const CASTS_UNMAPPED: f32 = 0.5;
pub(crate) const SHADOW_FAR: f32 = 500.0;
/// How many times as long as over level ground a copy's shadow is taken to
/// fall, for ground that drops away, when the copy stands past the sun's reach.
const SHADOW_STRETCH: f32 = 2.0;
/// A directional light's cascades, as `lighting.wgsl` reads them.
pub(crate) const CASCADES: u32 = 4;
/// How far from the camera a directional light's shadow reaches without a
/// range.
pub(crate) const DIRECTIONAL_SHADOW_DISTANCE: f32 = 100.0;
/// Split placement between logarithmic (1) and uniform (0).
const CASCADE_SPLIT_LAMBDA: f32 = 0.75;
const SKY_HALF_EXTENT: f32 = 32.0;

/// The middle of the square an ambient light looks down over, and half its
/// side.
pub(crate) fn sky_square(
    range: Option<f32>,
    shadow: &LightShadowSettings,
    world: &Mat4,
) -> (Vec3, f32) {
    let centre = world.transform_point3(crate::convert::vec3(shadow.sky_centre));
    (centre, range.unwrap_or(SKY_HALF_EXTENT))
}

/// How far above its place an ambient light's sky layer looks
/// down from; it sees as far below.
const SKY_HEIGHT: f32 = 250.0;
/// Fewer texels a metre than this show no plant swaying in the wind.
const SWAY_TEXELS: f32 = 20.0;
/// Dynamic uniform offsets must be 256-byte aligned.
const LAYER_UNIFORM_STRIDE: u64 = 256;

/// A layer's size in the atlas and its receivers' filter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LayerSettings {
    pub size: u32,
    /// Receivers take 5×5 samples rather than 3×3.
    pub soft: bool,
}

impl LayerSettings {
    fn of(light: &LightDescriptor, default_size: u32) -> Self {
        let settings = light.shadow_settings();
        let size = match settings.resolution {
            0 => default_size,
            resolution => resolution
                .clamp(MIN_ASKED_SIZE, PAGE_SIZE)
                .next_power_of_two(),
        };
        Self {
            size,
            soft: settings.soft,
        }
    }
}

/// What places a shadow layer's camera.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum LayerSource {
    /// A view its light fixes: a spot light, a point light's face or an
    /// ambient light's sky, with the sphere a light with a range reaches
    /// (nothing outside it casts into the layer).
    Fixed {
        view_proj: Mat4,
        /// A spot or point light's view of what is nearer than `SHADOW_NEAR`.
        near: Option<Mat4>,
        reach: Option<(Vec3, f32)>,
        settings: LayerSettings,
    },
    /// Cascade `index` of the directional light in light row `row`, which
    /// `fit` places as the camera moves.
    Cascade {
        direction: Vec3,
        distance: f32,
        index: u32,
        row: u32,
        settings: LayerSettings,
        fit: Fit,
    },
    /// Map `index` of how high the ground's shadow stands under the
    /// directional light in light row `row`, whose cascades reach `distance`
    /// (`terrain_horizon.rs` draws it). No caster draws into it.
    Horizon {
        direction: Vec3,
        distance: f32,
        index: u32,
        row: u32,
    },
}

/// What a directional light's cascade follows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Fit {
    /// A slice of each world view (`cascade_view`).
    View,
    /// The world: a square about the camera, one of `count`
    /// (`sun_squares.rs`).
    World { count: u32 },
    /// A slice of each backdrop view (`frame.rs` `backdrop_camera`), and the
    /// backdrop's parts cast into it.
    Backdrop,
}

impl LayerSource {
    /// A directional light's direction and range, of a cascade the world is
    /// drawn with.
    pub fn world_sun(&self) -> Option<(Vec3, f32)> {
        match *self {
            Self::Cascade {
                fit: Fit::Backdrop, ..
            } => None,
            Self::Cascade {
                direction,
                distance,
                ..
            } => Some((direction, distance)),
            Self::Fixed { .. } | Self::Horizon { .. } => None,
        }
    }

    pub fn settings(&self) -> LayerSettings {
        match self {
            Self::Fixed { settings, .. } | Self::Cascade { settings, .. } => *settings,
            Self::Horizon { .. } => LayerSettings {
                size: crate::terrain_horizon::SIZE,
                soft: false,
            },
        }
    }

    /// The same cascade or map of the same sun, whose light row another light
    /// may have moved.
    fn same_but_row(&self, other: &Self) -> bool {
        let mut moved = *other;
        match (self, &mut moved) {
            (Self::Cascade { row, .. }, Self::Cascade { row: to, .. })
            | (Self::Horizon { row, .. }, Self::Horizon { row: to, .. }) => *to = *row,
            _ => return false,
        }
        *self == moved
    }

    /// Both are the same cascade of the same light row.
    fn same_cascade(&self, other: &Self) -> bool {
        matches!(
            (self, other),
            (
                Self::Cascade { index, row, fit, .. },
                Self::Cascade { index: other_index, row: other_row, fit: other_fit, .. },
            ) if index == other_index && row == other_row && fit == other_fit
        ) || matches!(
            (self, other),
            (
                Self::Horizon { index, row, .. },
                Self::Horizon { index: other_index, row: other_row, .. },
            ) if index == other_index && row == other_row
        )
    }
}

/// What a shadow layer takes of the selected scatter copies
/// (`ShadowLayer::copy_view`): those in its view within `reach` of `from`, its
/// light, or for a cascade the camera, or whose own shadow `falls` back.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct CopyView {
    pub view_proj: Mat4,
    pub from: Vec3,
    pub reach: f32,
    /// A cascade's: which copies past the sun's reach cast back within it.
    pub falls: Option<Falls>,
    /// How many texels its map has to a metre: over the distance from its
    /// light when it `spreads`.
    pub texels: f32,
    pub spreads: bool,
    pub cascade: Option<u32>,
    /// How far from the camera a cascade serves; 0 for another layer.
    pub end: f32,
}

/// A copy's shadow falls along `direction` for `length` times how far the
/// copy reaches from its foot, and counts where it meets the sphere `onto`,
/// which a cascade's view is fitted about, before the plane `until`, where a
/// slice of the camera's view ends.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Falls {
    pub direction: Vec3,
    pub length: f32,
    pub onto: (Vec3, f32),
    pub until: Vec4,
}

impl Falls {
    /// Whether a copy in `bounds` that reaches `reach` from its foot may
    /// shade what the cascade serves: none that stands too far toward the
    /// light does, nor past where the slice ends unless it falls back.
    pub fn may_shade(&self, bounds: &Aabb, reach: f32) -> bool {
        let (onto, radius) = self.onto;
        let far = self.length * reach;
        let begins = self.direction.dot(onto) - radius - far;
        let back = self.until.truncate().dot(self.direction).max(0.0) * far;
        batch::reaches(&self.direction.extend(-begins), bounds)
            && batch::reaches(&(self.until + Vec4::W * back), bounds)
    }
}

/// The layers a light casts through; empty for a light that casts none.
/// `row` is the light's row in the lights buffer.
/// `squares`: a directional light's are held to the world.
pub(crate) fn light_layers(
    light: &LightDescriptor,
    world: &Mat4,
    row: u32,
    squares: bool,
) -> Vec<LayerSource> {
    if light.shadow_intent() != LightShadowIntent::Requested {
        return Vec::new();
    }
    let far = |range: &Option<f32>| range.unwrap_or(SHADOW_FAR);
    let settings = LayerSettings::of(light, DEFAULT_LAYER_SIZE);
    let reach = |position: &[f32; 3], range: &Option<f32>| {
        range.map(|range| {
            (
                world.transform_point3(crate::convert::vec3(*position)),
                range,
            )
        })
    };
    match light {
        LightDescriptor::Ambient { enabled: false, .. }
        | LightDescriptor::Hemisphere { .. }
        | LightDescriptor::Directional { enabled: false, .. }
        | LightDescriptor::Point { enabled: false, .. }
        | LightDescriptor::Spot { enabled: false, .. } => Vec::new(),
        LightDescriptor::Ambient { range, shadow, .. } => {
            // The light's range is the square's half extent; the layer
            // looks down from a height in the same proportion, so a wider
            // sky keeps the default's depth range per metre.
            let (centre, half_extent) = sky_square(*range, shadow, world);
            let height = SKY_HEIGHT * half_extent / SKY_HALF_EXTENT;
            let texel = 2.0 * half_extent / settings.size as f32;
            let centre = (centre / texel).round() * texel;
            let projection = depth::orthographic(half_extent, half_extent, 0.0, 2.0 * height);
            let eye = centre + Vec3::Y * height;
            vec![LayerSource::Fixed {
                view_proj: projection * look_at(eye, centre),
                near: None,
                reach: None,
                settings,
            }]
        }
        LightDescriptor::Directional {
            direction, range, ..
        } => {
            let direction = world
                .transform_vector3(crate::convert::vec3(*direction))
                .normalize_or(Vec3::NEG_Y);
            let distance = range.unwrap_or(DIRECTIONAL_SHADOW_DISTANCE);
            let settings = LayerSettings::of(light, DEFAULT_CASCADE_SIZE);
            let (cascades, fit) = if squares {
                let count = crate::sun_squares::count(distance, settings.size);
                (count, Fit::World { count })
            } else {
                (CASCADES, Fit::View)
            };
            (0..cascades)
                .map(|index| LayerSource::Cascade {
                    direction,
                    distance,
                    index,
                    row,
                    settings,
                    fit,
                })
                .collect()
        }
        LightDescriptor::Spot {
            position,
            direction,
            range,
            outer_angle_radians,
            ..
        } => {
            let position_local = crate::convert::vec3(*position);
            let eye = world.transform_point3(position_local);
            let target = world
                .transform_point3(position_local + crate::convert::vec3(*direction).normalize());
            let angle = (outer_angle_radians * 2.0).min(std::f32::consts::PI - 1e-3);
            let view = look_at(eye, target);
            vec![LayerSource::Fixed {
                view_proj: depth::perspective(angle, 1.0, SHADOW_NEAR, far(range)) * view,
                near: Some(depth::perspective(angle, 1.0, NEAR_VIEW_NEAR, SHADOW_NEAR) * view),
                reach: reach(position, range),
                settings,
            }]
        }
        LightDescriptor::Point {
            position, range, ..
        } => {
            let eye = world.transform_point3(crate::convert::vec3(*position));
            let angle = std::f32::consts::FRAC_PI_2;
            let projection = depth::perspective(angle, 1.0, SHADOW_NEAR, far(range));
            let near = depth::perspective(angle, 1.0, NEAR_VIEW_NEAR, SHADOW_NEAR);
            CUBE_FACES
                .iter()
                .map(|(forward, up)| look_to_mat4(eye, *forward, *up))
                .map(|view| LayerSource::Fixed {
                    view_proj: projection * view,
                    near: Some(near * view),
                    reach: reach(position, range),
                    settings,
                })
                .collect()
        }
    }
}

/// A directional light's cascades in the backdrop, for its backdrop copy in
/// light row `row`: as `layers`, its own, have it, fitted over the whole of
/// the backdrop camera's depth range.
pub(crate) fn backdrop_cascades(layers: &[LayerSource], row: u32) -> Vec<LayerSource> {
    let Some((direction, _)) = layers.iter().find_map(LayerSource::world_sun) else {
        return Vec::new();
    };
    let settings = layers[0].settings();
    (0..CASCADES)
        .map(|index| LayerSource::Cascade {
            direction,
            distance: f32::INFINITY,
            index,
            row,
            settings,
            fit: Fit::Backdrop,
        })
        .collect()
}

/// The far view depth of each cascade: a practical split from `near` to
/// `far`.
pub(crate) fn cascade_splits(near: f32, far: f32) -> [f32; CASCADES as usize] {
    let near = near.max(1e-3);
    let far = far.max(near * 1.001);
    std::array::from_fn(|index| {
        let fraction = (index + 1) as f32 / CASCADES as f32;
        let logarithmic = near * (far / near).powf(fraction);
        let uniform = near + (far - near) * fraction;
        CASCADE_SPLIT_LAMBDA * logarithmic + (1.0 - CASCADE_SPLIT_LAMBDA) * uniform
    })
}

/// A cascade's view-projection: an orthographic box looking along
/// `direction` around the bounding sphere of `camera`'s frustum between view
/// depths `from` and `to`, its centre snapped to whole texels of a `size`
/// map, reaching `toward_light` further toward the light (`SHADOW_FAR` in
/// the world), so casters outside the slice still cast into it.
pub(crate) fn cascade_view(
    direction: Vec3,
    camera: &CameraMatrices,
    from: f32,
    to: f32,
    size: u32,
    toward_light: f32,
) -> Mat4 {
    // The slice's corners in view space, by depth along each frustum edge.
    let inverse = camera.projection.inverse();
    let (near, far, _) = depth::near_far(&camera.projection);
    let radial = |depth: f32| {
        let t = (depth - near) / (far - near);
        [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)]
            .iter()
            .map(|&(x, y)| {
                let a = inverse.project_point3(Vec3::new(x, y, depth::NEAR));
                let b = inverse.project_point3(Vec3::new(x, y, depth::FAR));
                a.lerp(b, t).truncate().length()
            })
            .fold(0.0f32, f32::max)
    };
    let (from_radius, to_radius) = (radial(from), radial(to));
    // The sphere's centre lies on the view axis, at the depth equidistant
    // from both ends' corners (or the far end, when that is nearer).
    let centre_depth = (((to * to + to_radius * to_radius)
        - (from * from + from_radius * from_radius))
        / (2.0 * (to - from)))
        .clamp(from, to);
    let radius = (from_radius.powi(2) + (centre_depth - from).powi(2))
        .max(to_radius.powi(2) + (to - centre_depth).powi(2))
        .sqrt();
    let forward = -camera.view.row(2).truncate();
    let centre = camera.eye + forward * centre_depth;
    let light = look_at(Vec3::ZERO, direction);
    let texel = 2.0 * radius / size as f32;
    let at = light.transform_point3(centre);
    let (x, y) = (
        (at.x / texel).round() * texel,
        (at.y / texel).round() * texel,
    );
    let projection = depth::orthographic_around(
        Vec2::new(x, y),
        Vec2::splat(radius),
        -(at.z + radius + toward_light),
        -(at.z - radius),
    );
    projection * light
}

/// A light that requests a shadow: its light row, the layers it would cast
/// through, and what a shadow budget weighs.
pub(crate) struct ShadowCandidate {
    pub light: RenderHandle,
    pub row: u32,
    pub layers: Vec<LayerSource>,
    pub priority: i32,
    /// A point or spot light's position; a directional or ambient light
    /// counts as nearest.
    pub position: Option<Vec3>,
    /// The light's backdrop copy's row, when it also casts in the backdrop
    /// (its layers then end with `backdrop_cascades`).
    pub backdrop_row: Option<u32>,
    /// How far its world cascades reached, when rays trace its shadows in
    /// their place (`ray_shadows.rs`): its layers are then only its
    /// backdrop cascades.
    pub ray_reach: Option<f32>,
}

/// What a candidate casts with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Casts {
    /// Layers as large as it asks.
    Full,
    /// A lamp left out of those: small ones.
    Small,
    Nothing,
}

impl ShadowCandidate {
    /// Its layers when it casts so.
    pub fn sources(&self, casts: Casts) -> impl Iterator<Item = LayerSource> + '_ {
        (self.layers.iter().copied())
            .filter(move |_| casts != Casts::Nothing)
            .map(move |mut source| {
                if let (Casts::Small, LayerSource::Fixed { settings, .. }) = (casts, &mut source) {
                    settings.size = SMALL_LAYER_SIZE;
                }
                source
            })
    }
}

/// How much nearer a light that already casts counts, so the choice does
/// not flicker as the camera moves.
const CASTING_HYSTERESIS: f32 = 1.0;

/// Layers of each size, from 64 to 2048.
type SizeCounts = [u32; 6];

fn count_layers(counts: &mut SizeCounts, candidate: &ShadowCandidate, casts: Casts) {
    for layer in candidate.sources(casts) {
        let size = layer.settings().size;
        counts[(size / MIN_LAYER_SIZE).trailing_zeros() as usize] += 1;
    }
}

/// The pages layers of `counts`' sizes take packed afresh: a page holds
/// tiles of one size.
fn packed_pages(counts: &SizeCounts) -> u32 {
    counts
        .iter()
        .enumerate()
        .map(|(index, count)| {
            let side = PAGE_SIZE / (MIN_LAYER_SIZE << index);
            count.div_ceil(side * side)
        })
        .sum()
}

/// What each candidate casts with. In full, those whose layers fit `pages` atlas pages (the
/// device's texture array layers) packed afresh, and with a budget, at
/// most that many layers casters draw into. All of them where they fit; else by priority
/// (higher first), then distance from `eye` (a light in `casting` counted
/// CASTING_HYSTERESIS nearer), each while its layers still fit. The lamps left
/// out cast through small layers, in that order while one page holds those and
/// the device has it.
pub(crate) fn choose(
    candidates: &[ShadowCandidate],
    budget: Option<u32>,
    pages: u32,
    eye: Vec3,
    casting: &HashSet<RenderHandle>,
) -> Vec<Casts> {
    if budget.is_none() {
        let mut all = SizeCounts::default();
        for candidate in candidates {
            count_layers(&mut all, candidate, Casts::Full);
        }
        if packed_pages(&all) <= pages {
            return vec![Casts::Full; candidates.len()];
        }
    }
    let budget = budget.unwrap_or(u32::MAX);
    let distance = |candidate: &ShadowCandidate| {
        let distance = candidate
            .position
            .map_or(0.0, |position| position.distance(eye));
        if casting.contains(&candidate.light) {
            distance - CASTING_HYSTERESIS
        } else {
            distance
        }
    };
    let mut order: Vec<usize> = (0..candidates.len()).collect();
    order.sort_by(|&a, &b| {
        let (a, b) = (&candidates[a], &candidates[b]);
        b.priority
            .cmp(&a.priority)
            .then(distance(a).total_cmp(&distance(b)))
    });
    let mut chosen = vec![Casts::Nothing; candidates.len()];
    let (mut used, mut counts) = (0, SizeCounts::default());
    for &index in &order {
        let layers = candidates[index]
            .layers
            .iter()
            .filter(|layer| !matches!(layer, LayerSource::Horizon { .. }))
            .count() as u32;
        let mut with = counts;
        count_layers(&mut with, &candidates[index], Casts::Full);
        if used + layers <= budget && packed_pages(&with) <= pages {
            chosen[index] = Casts::Full;
            used += layers;
            counts = with;
        }
    }
    for index in order {
        if chosen[index] == Casts::Full || candidates[index].position.is_none() {
            continue;
        }
        let mut with = counts;
        count_layers(&mut with, &candidates[index], Casts::Small);
        if with[0] <= SMALL_LAYERS && packed_pages(&with) <= pages {
            chosen[index] = Casts::Small;
            counts = with;
        }
    }
    chosen
}

/// Point light faces in the order `lighting.wgsl`'s `point_face` selects them.
const CUBE_FACES: [(Vec3, Vec3); 6] = [
    (Vec3::X, Vec3::NEG_Y),
    (Vec3::NEG_X, Vec3::NEG_Y),
    (Vec3::Y, Vec3::Z),
    (Vec3::NEG_Y, Vec3::NEG_Z),
    (Vec3::Z, Vec3::NEG_Y),
    (Vec3::NEG_Z, Vec3::NEG_Y),
];

/// A camera look-at with up +Y, falling back to +Z when the view is
/// vertical.
pub(crate) fn look_at(eye: Vec3, target: Vec3) -> Mat4 {
    let forward = (target - eye).normalize_or(Vec3::NEG_Z);
    let up = if forward.y.abs() > 0.999 {
        Vec3::Z
    } else {
        Vec3::Y
    };
    look_to_mat4(eye, forward, up)
}

/// Where a layer lives in the shadow atlas: a square of `size` texels at
/// (`x`, `y`) in array layer `page`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct Tile {
    pub page: u32,
    pub x: u32,
    pub y: u32,
    pub size: u32,
}

impl Tile {
    /// The whole page: its pass may clear the attachment.
    pub fn is_page(&self) -> bool {
        self.size == PAGE_SIZE
    }
}

/// One shadow layer's view, its tile, and the casters drawn into it.
pub(crate) struct ShadowLayer {
    pub source: LayerSource,
    /// The source's view, or the cascade's last fit (zero before one).
    pub view_proj: Mat4,
    /// How deep in the view the cascade ends, at its last fit; how far about
    /// the camera a square reaches.
    pub end: f32,
    /// The frame (`Renderer::shadow_frame`) since when a square's view is not
    /// the one the first world view of a frame wants.
    pub waits_since: Option<u64>,
    /// Another world view had the square drawn about itself.
    pub taken: bool,
    /// No tile yet (size 0) until `set_layers` places it.
    pub tile: Tile,
    /// Casters inside the view and reach, offset into the instance buffer:
    /// the static ones. A layer keeps the casters whose stage reads time
    /// (`timed`), and a light's layer those that have moved (posed, moved,
    /// added), in `dynamic`, after these in the buffer.
    pub casters: Casters,
    pub dynamic: Casters,
    /// Tinted-shadow glass casters for sun cascades (`SHADOW_TINT`), drawn
    /// into the cascade's sun-tint atlas after the opaque depth pass.
    pub tinted: crate::batch::DrawList,
    /// The view the layer was last rendered with: a cascade keeps its
    /// static casters' depth in the cache only while its view holds still.
    pub drawn_view: Mat4,
    /// Where its lists start in the instance buffer, and whether its view is
    /// new since its casters were listed.
    pub casters_base: u32,
    pub refit: bool,
    /// The caster candidates listed in `dynamic` where the view holds them:
    /// those that moved, by the frame they last did (`Renderer::shadow_frame`),
    /// which stay dynamic while they are within the light's reach, and those
    /// whose stage reads time.
    pub moving: IdMap<PartId, u64>,
    pub timed_parts: PartSet,
    /// What the static cache holds for this layer: its static casters'
    /// depth, rendered for this tile, view and list.
    pub cached: Option<CachedStatic>,
    /// Where the static casters are no longer as the cache holds them.
    pub recast: Stale,
    /// Where the view, tile or a caster changed since the layer was rendered.
    pub stale: Stale,
    /// A caster's stage reads time (a product caster stage, wind): the
    /// layer redraws as presentation time moves. Set with its lists.
    pub timed: bool,
    /// The sprites and parts rigs that cast into the layer
    /// (`Renderer::prepare_sprite_casters`), drawn over its mesh casters,
    /// and what placed them (their rows, frames and poses): when that
    /// changes, the layer is stale.
    pub sprites: Vec<crate::effects::SpriteCaster>,
    pub sprite_signature: Vec<u32>,
    /// Splat instances cast into the layer (`Renderer::prepare_splat_casters`),
    /// drawn over its mesh casters as sprites are, and a signature of where
    /// and how they stand: a change makes the layer stale. 0 for none,
    /// odd for some, `UNDRAWN_SPLATS` for a layer whose Gaussians did not
    /// draw.
    pub splat_casters: bool,
    pub splat_signature: u64,
    /// A horizon map's view, from above (`terrain_horizon.rs`); a light's
    /// casters have none of it, so `view_proj` stays zero.
    pub map: Mat4,
    /// The last world cascade's: the first horizon map's layer, and how many
    /// are drawn.
    pub horizon: [u32; 2],
    /// What reads the layer in the view being drawn, and in any view of the
    /// frame (`shadow_readers.rs`).
    pub readers: Readers,
    pub read: Readers,
    /// A casting scatter run stands where the layer sees
    /// (`ShadowMaps::meet_copies`), which a cascade always counts as.
    pub meets_copies: bool,
}

/// A splat signature no listing has (they are 0 or odd): the layer is drawn
/// again whatever its splat casters are next.
pub(crate) const UNDRAWN_SPLATS: u64 = 2;

/// The static casters' depth a layer's tile in the static cache holds, by
/// where it was rendered and from what view: a layer with another renders it
/// again whole, and else what of it is out of date (`ShadowLayer::recast`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct CachedStatic {
    pub tile: Tile,
    pub view_proj: Mat4,
}

/// A page of the static cache, laid out as its page of the atlas: each layer
/// with moving casters keeps its static casters' depth at its own tile,
/// restored before those casters redraw (`shadow_restore.wgsl`).
pub(crate) struct CachePage {
    pub view: wgpu::TextureView,
    pub bind_group: wgpu::BindGroup,
}

/// The sun-tint atlas for cascade layers (`Rgba8Unorm`, laid out identically
/// to the depth atlas pages so each cascade's tile maps 1:1). Allocated only
/// while tinted-shadow casters exist.
struct SunTintAtlas {
    array_view: wgpu::TextureView,
    page_views: Vec<wgpu::TextureView>,
    side: u32,
    pages: u32,
}

/// The shadow atlas (pages of one depth array), each layer's view and tile,
/// and the per-layer uniform the caster pass selects its view with.
pub(crate) struct ShadowMaps {
    pub array_view: wgpu::TextureView,
    pub sampler: wgpu::Sampler,
    /// `rusty::types::ShadowView` per layer.
    pub views_buffer: wgpu::Buffer,
    page_views: Vec<wgpu::TextureView>,
    /// The pages' side: 1 for the placeholder before any layer.
    side: u32,
    /// The tile size each page is cut into; 0 for a page no layer uses.
    page_sizes: Vec<u32>,
    /// Layers the views buffer and layer uniform hold.
    layer_capacity: u32,
    pub layer_bind_group: wgpu::BindGroup,
    /// Layers in use.
    pub layers: Vec<ShadowLayer>,
    /// A product's caster stage drew the maps, at presentation `time`: the
    /// world's layers, then the backdrop's (each rendered in its own pass).
    pub timed: [bool; 2],
    pub time: [f64; 2],
    /// The static cache, by page of the atlas: made once a layer there has
    /// moving casters, one a frame (`Renderer::encode_shadows`). A new atlas
    /// drops it.
    cache: Vec<Option<CachePage>>,
    /// 1×1×1 white stand-in bound when no tinted-shadow casters exist.
    sun_tint_stand_in: wgpu::TextureView,
    /// Lazily allocated cascade sun-tint atlas matching the depth atlas pages.
    sun_tint: Option<SunTintAtlas>,
}

impl ShadowLayer {
    pub(crate) fn new(source: LayerSource) -> Self {
        Self {
            source,
            view_proj: match source {
                LayerSource::Fixed { view_proj, .. } => view_proj,
                LayerSource::Cascade { .. } | LayerSource::Horizon { .. } => Mat4::ZERO,
            },
            end: 0.0,
            waits_since: None,
            taken: false,
            tile: Tile::default(),
            casters: Casters::default(),
            dynamic: Casters::default(),
            tinted: crate::batch::DrawList::default(),
            drawn_view: Mat4::ZERO,
            casters_base: 0,
            refit: true,
            moving: IdMap::default(),
            timed_parts: PartSet::default(),
            cached: None,
            recast: Stale::Whole,
            stale: Stale::Whole,
            timed: false,
            sprites: Vec::new(),
            sprite_signature: Vec::new(),
            splat_casters: false,
            splat_signature: 0,
            map: Mat4::ZERO,
            horizon: [0; 2],
            readers: Readers::default(),
            read: Readers::default(),
            meets_copies: true,
        }
    }

    /// The layer's light as a camera that places sprites and parts rigs
    /// (`effects.rs` `facing_model`, `rig_camera`): a cascade's and an
    /// ambient sky's orthographic, looking along the light, so an upright
    /// plane turns to face where the light comes from; a spot light's or a
    /// point light's face at the light, so it turns toward the lamp.
    pub fn light_camera(&self) -> CameraMatrices {
        let inverse = self.view_proj.inverse();
        let (eye, forward, projection) = match self.source {
            LayerSource::Cascade { direction, .. } => (Vec3::ZERO, direction, Mat4::IDENTITY),
            LayerSource::Fixed { .. } | LayerSource::Horizon { .. } => {
                // A perspective view's centre maps to clip w = 0.
                let centre = inverse * glam::Vec4::Z;
                if centre.w.abs() > 1e-6 {
                    let eye = centre.truncate() / centre.w;
                    let ahead = inverse.project_point3(Vec3::new(0.0, 0.0, 0.5));
                    (
                        eye,
                        (ahead - eye).normalize_or(Vec3::NEG_Z),
                        depth::perspective(
                            std::f32::consts::FRAC_PI_2,
                            1.0,
                            SHADOW_NEAR,
                            SHADOW_FAR,
                        ),
                    )
                } else {
                    (Vec3::ZERO, Vec3::NEG_Y, Mat4::IDENTITY)
                }
            }
        };
        CameraMatrices {
            view_proj: self.view_proj,
            view: look_at(eye, eye + forward),
            projection,
            eye,
        }
    }

    pub fn reach(&self) -> Option<(Vec3, f32)> {
        match self.source {
            LayerSource::Fixed { reach, .. } => reach,
            LayerSource::Cascade { .. } | LayerSource::Horizon { .. } => None,
        }
    }

    /// An ambient light's sky: a view its light fixes that does not spread.
    pub fn is_sky(&self) -> bool {
        matches!(self.source, LayerSource::Fixed { .. }) && !self.spreads()
    }

    /// Its view widens with the distance from its light.
    fn spreads(&self) -> bool {
        self.view_proj.row(3).truncate() != Vec3::ZERO
    }

    /// Its view of what is nearer its light than `SHADOW_NEAR`.
    pub fn near_view(&self) -> Option<Mat4> {
        match self.source {
            LayerSource::Fixed { near, .. } => near,
            LayerSource::Cascade { .. } | LayerSource::Horizon { .. } => None,
        }
    }

    /// The instances its lists take in the instance buffer.
    pub fn instances(&self) -> u32 {
        self.casters.instances() + self.dynamic.instances() + self.tinted.instances()
    }

    /// The parts of its lists in the instance buffer.
    pub fn listed(&self) -> impl Iterator<Item = PartId> + '_ {
        self.casters
            .ids()
            .chain(self.dynamic.ids())
            .chain(self.tinted.ids.iter().copied())
    }

    pub fn is_horizon(&self) -> bool {
        matches!(self.source, LayerSource::Horizon { .. })
    }

    pub fn is_cascade(&self) -> bool {
        matches!(self.source, LayerSource::Cascade { .. })
    }

    /// What it takes of the selected scatter copies (`scatter_select.rs`) that
    /// `camera` sees; `None` for a layer that takes none, or without a view.
    pub fn copy_view(&self, camera: &CameraMatrices) -> Option<CopyView> {
        if !self.takes_copies() || !self.has_view() {
            return None;
        }
        let spreads = self.spreads();
        let (from, reach, cascade) = match self.source {
            LayerSource::Cascade {
                distance, index, ..
            } => (camera.eye, distance, Some(index)),
            LayerSource::Fixed {
                reach: Some((light, reach)),
                ..
            } => (light, reach, None),
            LayerSource::Fixed { reach: None, .. } => (self.stands(), f32::MAX, None),
            LayerSource::Horizon { .. } => return None,
        };
        Some(CopyView {
            view_proj: self.view_proj,
            from,
            reach,
            falls: self.falls(camera),
            texels: self.texels_a_metre(),
            spreads,
            cascade,
            end: cascade.map_or(0.0, |_| self.end),
        })
    }

    /// How a cascade's copies shade what it serves.
    fn falls(&self, camera: &CameraMatrices) -> Option<Falls> {
        let LayerSource::Cascade { direction, fit, .. } = self.source else {
            return None;
        };
        let direction = direction.normalize_or(Vec3::NEG_Y);
        // Its view ends where the sphere does (`cascade_view`).
        let radius = self.view_proj.row(0).truncate().length().recip();
        let end = (self.view_proj.inverse()).project_point3(Vec3::new(0.0, 0.0, depth::FAR));
        Some(Falls {
            direction,
            length: SHADOW_STRETCH / (-direction.y).max(1e-3),
            onto: (end - direction * radius, radius),
            until: match fit {
                Fit::World { .. } => Vec4::W,
                Fit::View | Fit::Backdrop => {
                    let back = camera.view.row(2).truncate();
                    back.extend(self.end - back.dot(camera.eye))
                }
            },
        })
    }

    /// Where its view is from: of one that does not spread, its middle.
    fn stands(&self) -> Vec3 {
        if !self.spreads() {
            return self
                .view_proj
                .inverse()
                .project_point3(Vec3::new(0.0, 0.0, 0.5));
        }
        // All that the view's x, y and w are 0 of.
        let rows = [0, 1, 3].map(|row| self.view_proj.row(row));
        let across = Mat3::from_cols_array_2d(&rows.map(|row| row.truncate().to_array()));
        across.transpose().inverse() * -Vec3::from_array(rows.map(|row| row.w))
    }

    /// Texels its map has to a metre across, a metre from its light where
    /// its view spreads.
    fn texels_a_metre(&self) -> f32 {
        0.5 * self.tile.size as f32 * self.view_proj.row(0).truncate().length()
    }

    /// Where on its map `bounds` may shade.
    pub fn under(&self, bounds: &Aabb) -> Stale {
        Stale::under(bounds, &self.view_proj, self.tile.size)
    }

    /// The render layer whose parts cast into it.
    pub fn casters_of(&self) -> RenderLayer {
        if self.is_backdrop() {
            RenderLayer::Backdrop
        } else {
            RenderLayer::Scene
        }
    }

    /// A cascade fitted to the backdrop, drawn by its casters.
    pub fn is_backdrop(&self) -> bool {
        matches!(
            self.source,
            LayerSource::Cascade {
                fit: Fit::Backdrop,
                ..
            }
        )
    }

    /// A sun's square (`sun_squares.rs`): its view holds for many frames.
    pub fn is_square(&self) -> bool {
        matches!(
            self.source,
            LayerSource::Cascade {
                fit: Fit::World { .. },
                ..
            }
        )
    }

    /// Whether its map is fine enough for more than walls. A small one holds
    /// the meshes that stand still, as they were when it was drawn, whatever
    /// time and the wind bend. It leaves out what moves, and the selected
    /// scatter copies, sprites and splat figures: each of those would cost
    /// every lamp past the budget something in every frame.
    pub fn is_fine(&self) -> bool {
        self.tile.size > SMALL_LAYER_SIZE
    }

    /// What its static cache holds once drawn as it is.
    pub fn held(&self) -> CachedStatic {
        CachedStatic {
            tile: self.tile,
            view_proj: self.view_proj,
        }
    }

    /// What of its static cache is drawn again.
    pub fn recast(&self) -> Stale {
        match self.cached {
            Some(held) if held == self.held() => self.recast,
            _ => Stale::Whole,
        }
    }

    /// The selected scatter copies cast into it.
    pub fn takes_copies(&self) -> bool {
        self.is_fine() && self.meets_copies && !self.is_backdrop() && !self.is_horizon()
    }

    /// A square whose static cache holds the selected scatter copies as well:
    /// they are as the camera saw them when it was drawn, which it stays near
    /// enough to. Where copies `sway`, only a square whose texels are too
    /// wide to show it.
    pub fn keeps_copies(&self, sway: bool) -> bool {
        self.is_square() && (!sway || self.texels_a_metre() < SWAY_TEXELS)
    }

    /// Whether the selected scatter copies redraw it as the wind moves them.
    pub fn follows_copies(&self) -> bool {
        self.takes_copies() && !self.keeps_copies(true)
    }

    /// A cascade has a view once a world view fitted it.
    pub fn has_view(&self) -> bool {
        self.view_proj != Mat4::ZERO
    }

    /// The layer's `rusty::types::ShadowView` row.
    fn row(&self) -> [f32; VIEW_ROW_FLOATS] {
        let mut row = [0.0; VIEW_ROW_FLOATS];
        let view = if self.is_horizon() {
            self.map
        } else {
            self.view_proj
        };
        row[..16].copy_from_slice(&view.to_cols_array());
        let page = PAGE_SIZE as f32;
        let tile = self.tile;
        row[16..20].copy_from_slice(&[
            tile.x as f32 / page,
            tile.y as f32 / page,
            tile.size as f32 / page,
            tile.page as f32,
        ]);
        let soft = if self.source.settings().soft {
            1.0
        } else {
            0.0
        };
        let [first, maps] = self.horizon.map(|value| value as f32);
        row[20..24].copy_from_slice(&[soft, tile.size as f32, first, maps]);
        row
    }

    /// The row its near view draws with: no tile, since nothing looks it up,
    /// which tells a caster that writes its own depth to write the nearest.
    fn near_row(&self) -> [f32; VIEW_ROW_FLOATS] {
        let mut row = [0.0; VIEW_ROW_FLOATS];
        row[..16].copy_from_slice(&self.near_view().unwrap_or(Mat4::ZERO).to_cols_array());
        row
    }
}

/// Floats per `rusty::types::ShadowView`: the view, the tile, the filter,
/// the origin.
const VIEW_ROW_FLOATS: usize = 16 + 4 + 4 + 4;
/// The view slots of a view's own cameras (`view.rs` `DepthCamera`).
pub(crate) const CAMERA_SLOTS: u32 = 3;

impl ShadowMaps {
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layer_layout: &wgpu::BindGroupLayout,
    ) -> Self {
        Self::with_capacity(device, queue, layer_layout, 0, 1)
    }

    fn with_capacity(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layer_layout: &wgpu::BindGroupLayout,
        pages: u32,
        layer_capacity: u32,
    ) -> Self {
        let (array_view, page_views, side) = Self::atlas(device, pages);
        let (views_buffer, layer_bind_group) = Self::slots(device, layer_layout, layer_capacity);
        let stand_in_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("render-wgpu sun tint stand-in"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: crate::pipelines::SUN_TINT_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            stand_in_tex.as_image_copy(),
            &[255u8; 4],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4),
                rows_per_image: Some(1),
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        let sun_tint_stand_in = stand_in_tex.create_view(&wgpu::TextureViewDescriptor {
            label: Some("render-wgpu sun tint stand-in"),
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });
        Self {
            array_view,
            sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("render-wgpu shadow comparison"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                compare: Some(depth::NO_FARTHER),
                ..Default::default()
            }),
            views_buffer,
            page_views,
            side,
            page_sizes: Vec::new(),
            layer_capacity,
            layer_bind_group,
            layers: Vec::new(),
            timed: [false; 2],
            time: [0.0; 2],
            cache: (0..pages).map(|_| None).collect(),
            sun_tint_stand_in,
            sun_tint: None,
        }
    }

    /// An atlas of `pages`: the array, each page, and the pages' side.
    fn atlas(
        device: &wgpu::Device,
        pages: u32,
    ) -> (wgpu::TextureView, Vec<wgpu::TextureView>, u32) {
        // A placeholder before any layer is read is one texel.
        let side = if pages == 0 { 1 } else { PAGE_SIZE };
        let pages = pages.max(1);
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("render-wgpu shadow atlas"),
            size: wgpu::Extent3d {
                width: side,
                height: side,
                depth_or_array_layers: pages,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let array_view = texture.create_view(&wgpu::TextureViewDescriptor {
            label: Some("render-wgpu shadow atlas"),
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });
        let page_views = (0..pages)
            .map(|page| {
                texture.create_view(&wgpu::TextureViewDescriptor {
                    label: Some("render-wgpu shadow page"),
                    dimension: Some(wgpu::TextureViewDimension::D2),
                    base_array_layer: page,
                    array_layer_count: Some(1),
                    ..Default::default()
                })
            })
            .collect();
        (array_view, page_views, side)
    }

    /// The views buffer and the layer uniform's bind group for
    /// `layer_capacity` layers.
    fn slots(
        device: &wgpu::Device,
        layer_layout: &wgpu::BindGroupLayout,
        layer_capacity: u32,
    ) -> (wgpu::Buffer, wgpu::BindGroup) {
        // Past the layers' slots a view's camera, that as jittered, and the
        // layers' near views.
        let slots = 2 * layer_capacity + CAMERA_SLOTS;
        let views_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("render-wgpu shadow views"),
            size: u64::from(slots) * (VIEW_ROW_FLOATS * 4) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut indices = vec![0u8; (u64::from(slots) * LAYER_UNIFORM_STRIDE) as usize];
        for layer in 0..slots {
            let at = (u64::from(layer) * LAYER_UNIFORM_STRIDE) as usize;
            indices[at..at + 4].copy_from_slice(&layer.to_le_bytes());
        }
        let layer_uniform = crate::gpu::buffer_init(
            device,
            &wgpu::util::BufferInitDescriptor {
                label: Some("render-wgpu shadow layer"),
                contents: &indices,
                usage: wgpu::BufferUsages::UNIFORM,
            },
        );
        let layer_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("render-wgpu shadow layer"),
            layout: layer_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &layer_uniform,
                    offset: 0,
                    size: wgpu::BufferSize::new(16),
                }),
            }],
        });
        (views_buffer, layer_bind_group)
    }

    /// Hold the layers' sources and place each in the atlas. Those there were
    /// keep their casters and their tiles (`keep_layers`), wherever in
    /// `sources` they stand now. The per-layer buffers grow as needed,
    /// and the pages once a view reads a layer in them (`hold_read`).
    /// Returns whether the texture or buffers were replaced (the frame bind
    /// group must be rebuilt) and whether any layer changed (casters must be
    /// culled again).
    pub fn set_layers(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layer_layout: &wgpu::BindGroupLayout,
        sources: &[LayerSource],
    ) -> (bool, bool) {
        let (mut layers, changed) = keep_layers(std::mem::take(&mut self.layers), sources);
        let mut page_sizes = std::mem::take(&mut self.page_sizes);
        // Lights of another place: no layer has a map to lose, so they are
        // placed from the first page on, and the pages past theirs go.
        let undrawn = |layer: &ShadowLayer| layer.stale == Stale::Whole && layer.cached.is_none();
        let anew = layers.iter().all(undrawn);
        if anew {
            unplace(&mut layers, &mut page_sizes);
        }
        let most = device.limits().max_texture_array_layers;
        let placed = place_within(&mut layers, &mut page_sizes, most);
        self.page_sizes = page_sizes;
        self.layers = layers;
        let spare = anew && self.page_views.len() > self.page_sizes.len().next_power_of_two();
        if spare {
            self.make_atlas(device, 0);
        }
        let replaced = self.hold(device, layer_layout, 0) || spare;
        if changed || placed || replaced {
            self.write_views(queue);
        }
        (replaced, changed)
    }

    /// Hold the pages of the layers the view being drawn reads
    /// (`ShadowLayer::readers`). Returns whether the texture and buffers
    /// were replaced, as `set_layers` does.
    pub fn hold_read(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layer_layout: &wgpu::BindGroupLayout,
    ) -> bool {
        let pages = self
            .layers
            .iter()
            .filter(|layer| !layer.readers.is_empty())
            .map(|layer| layer.tile.page + 1)
            .max()
            .unwrap_or(0);
        let replaced = self.hold(device, layer_layout, pages);
        if replaced {
            self.write_views(queue);
        }
        replaced
    }

    /// Make the texture anew when it holds fewer than `pages` pages, and the
    /// buffers when they hold fewer layers than there are: whether either was.
    /// The maps drawn outlast new buffers.
    fn hold(
        &mut self,
        device: &wgpu::Device,
        layer_layout: &wgpu::BindGroupLayout,
        pages: u32,
    ) -> bool {
        // The placeholder holds none.
        let held = if self.side == PAGE_SIZE {
            self.page_views.len() as u32
        } else {
            0
        };
        let needed = self.layers.len() as u32;
        let (more_pages, more_layers) = (pages > held, needed > self.layer_capacity);
        if more_layers {
            self.layer_capacity = needed.next_power_of_two();
            (self.views_buffer, self.layer_bind_group) =
                Self::slots(device, layer_layout, self.layer_capacity);
        }
        if more_pages {
            // Rounded up within the device's array layers.
            let most = device.limits().max_texture_array_layers;
            let pages = pages.next_power_of_two().min(most.max(pages));
            self.make_atlas(device, pages);
            // A new texture holds nothing.
            for layer in &mut self.layers {
                layer.stale = Stale::Whole;
                layer.cached = None;
            }
        }
        more_pages || more_layers
    }

    /// An atlas of `pages` in place of the one there is, with nothing drawn.
    fn make_atlas(&mut self, device: &wgpu::Device, pages: u32) {
        (self.array_view, self.page_views, self.side) = Self::atlas(device, pages);
        self.cache = (0..pages).map(|_| None).collect();
        self.sun_tint = None;
        (self.timed, self.time) = ([false; 2], [0.0; 2]);
    }

    /// Ensure the cascade sun-tint atlas matches the depth atlas when `needed`,
    /// or release it back to the 1×1 white stand-in when not. Returns whether
    /// the frame bind group must be rebuilt.
    pub fn ensure_sun_tint(&mut self, device: &wgpu::Device, needed: bool) -> bool {
        if !needed || self.side != PAGE_SIZE {
            return self.sun_tint.take().is_some();
        }
        let pages = self.page_views.len() as u32;
        if self
            .sun_tint
            .as_ref()
            .is_some_and(|atlas| atlas.side == self.side && atlas.pages == pages)
        {
            return false;
        }
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("render-wgpu sun tint atlas"),
            size: wgpu::Extent3d {
                width: self.side,
                height: self.side,
                depth_or_array_layers: pages,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: crate::pipelines::SUN_TINT_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let array_view = texture.create_view(&wgpu::TextureViewDescriptor {
            label: Some("render-wgpu sun tint atlas"),
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });
        let page_views = (0..pages)
            .map(|page| {
                texture.create_view(&wgpu::TextureViewDescriptor {
                    label: Some("render-wgpu sun tint page"),
                    dimension: Some(wgpu::TextureViewDimension::D2),
                    base_array_layer: page,
                    array_layer_count: Some(1),
                    ..Default::default()
                })
            })
            .collect();
        self.sun_tint = Some(SunTintAtlas {
            array_view,
            page_views,
            side: self.side,
            pages,
        });
        // Every cascade must draw into the brand-new tint atlas.
        for layer in &mut self.layers {
            if layer.is_cascade() {
                layer.stale = Stale::Whole;
            }
        }
        true
    }

    pub fn sun_tint_view(&self) -> &wgpu::TextureView {
        self.sun_tint
            .as_ref()
            .map_or(&self.sun_tint_stand_in, |atlas| &atlas.array_view)
    }

    pub fn sun_tint_page(&self, page: u32) -> Option<&wgpu::TextureView> {
        self.sun_tint
            .as_ref()
            .and_then(|atlas| atlas.page_views.get(page as usize))
    }

    /// Write every layer's view.
    fn write_views(&self, queue: &wgpu::Queue) {
        if !self.layers.is_empty() {
            let floats: Vec<f32> = self.layers.iter().flat_map(ShadowLayer::row).collect();
            queue.write_buffer(&self.views_buffer, 0, bytemuck::cast_slice(&floats));
            let floats: Vec<f32> = self.layers.iter().flat_map(ShadowLayer::near_row).collect();
            queue.write_buffer(
                &self.views_buffer,
                u64::from(self.near_slot(0)) * (VIEW_ROW_FLOATS * 4) as u64,
                bytemuck::cast_slice(&floats),
            );
        }
    }

    /// The layers `parts` cast into draw them again: their surfaces moved
    /// within their bounds, so no list differs.
    pub fn recast(&mut self, parts: &Parts, surfaces: &PartSet) {
        for layer in &mut self.layers {
            for id in surfaces.iter() {
                let cast = layer.casters.holds(id);
                if cast || layer.dynamic.holds(id) {
                    let under = layer.under(parts.cull_bounds(id));
                    layer.stale.add(under);
                    if cast {
                        layer.recast.add(under);
                    }
                }
            }
        }
    }

    /// Which lights' layers see one of the casting scatter `runs`
    /// (`ScatterSelect::cast_boxes`), for those with a new view, or all of them
    /// once the runs `changed`. One that no longer does draws again without.
    pub fn meet_copies<'a>(&mut self, runs: impl Iterator<Item = &'a Aabb>, changed: bool) {
        let runs: Vec<&Aabb> = runs.collect();
        for layer in &mut self.layers {
            let LayerSource::Fixed { reach, .. } = layer.source else {
                continue;
            };
            if !(changed || layer.refit) || !layer.is_fine() {
                continue;
            }
            let frustum = Frustum::new(&layer.view_proj);
            let meets = runs.iter().any(|run| {
                reach.is_none_or(|reach| batch::meets(run, reach)) && frustum.intersects(run)
            });
            if std::mem::replace(&mut layer.meets_copies, meets) && !meets {
                layer.stale = Stale::Whole;
            }
        }
    }

    /// The layers the selected scatter copies cast into draw them again.
    pub fn recast_scatter(&mut self) {
        for layer in &mut self.layers {
            if !layer.takes_copies() {
                continue;
            }
            layer.stale = Stale::Whole;
            if layer.is_square() {
                layer.recast = Stale::Whole;
            }
        }
    }

    /// The maps that look over the world from above, as they were last drawn:
    /// a sky's, then the sun's from its nearest cascade out.
    pub fn surfaces(&self) -> Vec<crate::particles::Surface> {
        let drawn = |layer: &&ShadowLayer| {
            layer.tile.size > 0 && !layer.is_backdrop() && layer.drawn_view != Mat4::ZERO
        };
        let maps = |of: fn(&ShadowLayer) -> bool| {
            (self.layers.iter())
                .filter(drawn)
                .filter(move |layer| of(layer))
        };
        maps(ShadowLayer::is_sky)
            .chain(maps(ShadowLayer::is_cascade))
            .map(|layer| crate::particles::Surface {
                view_proj: layer.drawn_view,
                first: [layer.tile.x, layer.tile.y],
                page: Some(layer.tile.page),
                size: [layer.tile.size as f32; 2],
            })
            .collect()
    }

    /// Write one layer's view after a cascade fit.
    pub fn write_view(&self, queue: &wgpu::Queue, layer: usize) {
        queue.write_buffer(
            &self.views_buffer,
            (layer * VIEW_ROW_FLOATS * 4) as u64,
            bytemuck::cast_slice(&self.layers[layer].row()),
        );
    }

    /// Caster ids across layers.
    pub fn caster_instances(&self) -> u32 {
        self.layers.iter().map(ShadowLayer::instances).sum()
    }

    /// Make page `page` of the static cache.
    pub fn add_cache_page(
        &mut self,
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        page: u32,
    ) {
        let view = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("render-wgpu shadow static cache"),
                size: wgpu::Extent3d {
                    width: self.side,
                    height: self.side,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: DEPTH_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("render-wgpu shadow static cache"),
            layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            }],
        });
        self.cache[page as usize] = Some(CachePage { view, bind_group });
    }

    /// The static cache's page `page`, once made.
    pub fn cache_page(&self, page: u32) -> Option<&CachePage> {
        self.cache[page as usize].as_ref()
    }

    /// The static cache's GPU bytes; 0 before a layer has moving casters.
    pub fn cache_bytes(&self) -> u64 {
        self.cache.iter().flatten().count() as u64 * self.page_bytes()
    }

    /// The depth pages' GPU bytes, every allocated page included.
    pub fn atlas_bytes(&self) -> u64 {
        self.page_views.len() as u64 * self.page_bytes()
    }

    fn page_bytes(&self) -> u64 {
        let texel = u64::from(
            DEPTH_FORMAT
                .block_copy_size(Some(wgpu::TextureAspect::DepthOnly))
                .unwrap_or(4),
        );
        u64::from(self.side) * u64::from(self.side) * texel
    }

    /// Pages of the layers the last frame read.
    pub fn pages(&self) -> usize {
        let read = self.layers.iter().filter(|layer| !layer.read.is_empty());
        let pages: HashSet<u32> = read.map(|layer| layer.tile.page).collect();
        pages.len()
    }

    pub fn page_view(&self, page: u32) -> &wgpu::TextureView {
        &self.page_views[page as usize]
    }

    pub fn layer_offset(layer: u32) -> u32 {
        (u64::from(layer) * LAYER_UNIFORM_STRIDE) as u32
    }

    /// The view slot of the camera of a view's `DepthCamera`, after the
    /// layers' capacity.
    pub fn camera_slot(&self, camera: u32) -> u32 {
        debug_assert!(camera < CAMERA_SLOTS);
        self.layer_capacity + camera
    }

    /// The view slot of layer `layer`'s near view.
    pub fn near_slot(&self, layer: u32) -> u32 {
        self.layer_capacity + CAMERA_SLOTS + layer
    }

    /// Put a view's camera in `slot` for a depth pre-pass, which projects
    /// from the eye as the world pass does. `to_kept` is the scale and the
    /// offset from its pixels to those of the faces the view keeps
    /// (`rusty::types` `ShadowView`).
    pub fn write_camera(
        &self,
        queue: &wgpu::Queue,
        slot: u32,
        camera: &CameraMatrices,
        to_kept: glam::Vec4,
    ) {
        let mut row = [0.0; VIEW_ROW_FLOATS];
        row[..16].copy_from_slice(&camera.relative_view_proj().to_cols_array());
        row[20..24].copy_from_slice(&to_kept.to_array());
        row[24..].copy_from_slice(&camera.eye.extend(1.0).to_array());
        queue.write_buffer(
            &self.views_buffer,
            u64::from(slot) * (VIEW_ROW_FLOATS * 4) as u64,
            bytemuck::cast_slice(&row),
        );
    }
}

/// The layers of `sources`, in their order: of the `layers` there were, each
/// that a source names again, and new ones, which are stale. So a lamp that
/// comes on, goes out or takes a smaller shadow has its own maps drawn alone,
/// not those of every lamp after it too. Returns whether any layer is new,
/// gone or at another place.
fn keep_layers(layers: Vec<ShadowLayer>, sources: &[LayerSource]) -> (Vec<ShadowLayer>, bool) {
    let mut changed = layers.len() != sources.len();
    let mut old: Vec<Option<ShadowLayer>> = layers.into_iter().map(Some).collect();
    // Lights keep their order, so what follows the last one found is most
    // often the next.
    let mut next = 0;
    let kept = (sources.iter().enumerate())
        .map(|(index, source)| {
            let find = |same: &dyn Fn(&LayerSource) -> bool| {
                (next..old.len())
                    .chain(0..next)
                    .find(|&at| old[at].as_ref().is_some_and(|layer| same(&layer.source)))
            };
            // A turning sun or a new range keeps the cascade: the next fit
            // gives it a view, and re-renders it only if that view changed.
            let found = find(&|held| held == source)
                .or_else(|| find(&|held| held.same_but_row(source)))
                .or_else(|| find(&|held| held.same_cascade(source)));
            let Some(at) = found else {
                changed = true;
                return ShadowLayer::new(*source);
            };
            changed |= at != index;
            next = at + 1;
            let mut layer = old[at].take().expect("found");
            layer.source = *source;
            layer
        })
        .collect();
    (kept, changed)
}

/// [`place`], within `most` pages: where tiles kept where they were leave
/// pages part used past it, every layer is placed afresh, in the pages
/// `choose` kept them within.
fn place_within(layers: &mut [ShadowLayer], page_sizes: &mut Vec<u32>, most: u32) -> bool {
    let placed = place(layers, page_sizes);
    if page_sizes.len() as u32 <= most {
        return placed;
    }
    unplace(layers, page_sizes);
    place(layers, page_sizes)
}

/// Every page is free, and no layer keeps its tile, which another may take.
fn unplace(layers: &mut [ShadowLayer], page_sizes: &mut Vec<u32>) {
    page_sizes.clear();
    for layer in layers {
        layer.tile = Tile::default();
    }
}

/// Give every layer without a tile of its size one, keeping the others'
/// tiles: the first free tile of a page cut to that size, else a page no
/// layer uses, else a new page. A layer that moves is stale. Returns
/// whether any tile changed.
fn place(layers: &mut [ShadowLayer], page_sizes: &mut Vec<u32>) -> bool {
    let size_of = |layer: &ShadowLayer| layer.source.settings().size;
    let mut used: HashSet<(u32, u32, u32)> = layers
        .iter()
        .filter(|layer| {
            layer.tile.size == size_of(layer)
                && page_sizes.get(layer.tile.page as usize) == Some(&layer.tile.size)
        })
        .map(|layer| (layer.tile.page, layer.tile.x, layer.tile.y))
        .collect();
    let mut changed = false;
    for layer in layers.iter_mut() {
        let size = size_of(layer);
        if layer.tile.size == size && used.contains(&(layer.tile.page, layer.tile.x, layer.tile.y))
        {
            continue;
        }
        let free = |page: u32, used: &HashSet<(u32, u32, u32)>| {
            let side = PAGE_SIZE / size;
            (0..side * side)
                .map(|index| (page, index % side * size, index / side * size))
                .find(|tile| !used.contains(tile))
        };
        let tile = (0..page_sizes.len() as u32)
            .filter(|&page| page_sizes[page as usize] == size)
            .find_map(|page| free(page, &used))
            .or_else(|| {
                // A page whose tiles nobody uses is recut to this size.
                let page = (0..page_sizes.len() as u32)
                    .find(|&page| !used.iter().any(|tile| tile.0 == page))?;
                page_sizes[page as usize] = size;
                Some((page, 0, 0))
            })
            .unwrap_or_else(|| {
                page_sizes.push(size);
                (page_sizes.len() as u32 - 1, 0, 0)
            });
        used.insert(tile);
        layer.tile = Tile {
            page: tile.0,
            x: tile.1,
            y: tile.2,
            size,
        };
        layer.stale = Stale::Whole;
        // Another layer may take the old tile's place in the static cache.
        layer.cached = None;
        changed = true;
    }
    // Pages no layer uses keep their place, cut to nothing.
    for (page, size) in page_sizes.iter_mut().enumerate() {
        if !used.iter().any(|tile| tile.0 == page as u32) {
            *size = 0;
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn directional(direction: [f32; 3], intent: LightShadowIntent) -> LightDescriptor {
        LightDescriptor::Directional {
            color: [1.0; 3],
            intensity: 1.0,
            enabled: true,
            direction,
            range: None,
            shadow_intent: intent,
            shadow: Default::default(),
        }
    }

    /// The cascade tests' map size.
    const SIZE: u32 = 512;

    fn fixed_view(source: &LayerSource) -> Mat4 {
        match source {
            LayerSource::Fixed { view_proj, .. } => *view_proj,
            LayerSource::Cascade { .. } | LayerSource::Horizon { .. } => panic!("a fixed layer"),
        }
    }

    #[test]
    fn only_requested_lights_cast() {
        let layers = |light: &LightDescriptor| light_layers(light, &Mat4::IDENTITY, 0, false).len();
        assert_eq!(
            layers(&directional([0.0, -1.0, 0.0], LightShadowIntent::Disabled)),
            0
        );
        assert_eq!(
            layers(&directional([0.0, -1.0, 0.0], LightShadowIntent::Requested)),
            CASCADES as usize
        );
        let point = LightDescriptor::Point {
            color: [1.0; 3],
            intensity: 1.0,
            enabled: true,
            position: [0.0, 2.0, 0.0],
            range: Some(8.0),
            decay: 2.0,
            shadow_intent: LightShadowIntent::Requested,
            shadow: Default::default(),
        };
        assert_eq!(layers(&point), 6);
        let ambient = |shadow_intent| LightDescriptor::Ambient {
            color: [1.0; 3],
            intensity: 1.0,
            enabled: true,
            shadow_intent,
            shadow: Default::default(),
            range: None,
        };
        assert_eq!(layers(&ambient(LightShadowIntent::Disabled)), 0);
        assert_eq!(layers(&ambient(LightShadowIntent::Requested)), 1);
    }

    #[test]
    fn an_ambient_light_range_sets_the_sky_square_it_looks_down_over() {
        let sky = |range| LightDescriptor::Ambient {
            color: [1.0; 3],
            intensity: 1.0,
            enabled: true,
            range,
            shadow_intent: LightShadowIntent::Requested,
            shadow: Default::default(),
        };
        let covers = |range, x: f32| {
            let view = fixed_view(&light_layers(&sky(range), &Mat4::IDENTITY, 0, false)[0]);
            let clip = view.project_point3(Vec3::new(x, 0.0, 0.0));
            clip.x.abs() <= 1.0 && (0.0..=1.0).contains(&clip.z)
        };
        assert!(covers(None, 30.0), "the default square is 64 m a side");
        assert!(!covers(None, 40.0));
        assert!(
            covers(Some(100.0), 90.0),
            "the range is the square's half side"
        );
        assert!(!covers(Some(100.0), 110.0));
        assert!(!covers(Some(8.0), 10.0), "a room-sized sky");
    }

    #[test]
    fn an_ambient_sky_layer_looks_down_over_its_place_snapped_to_texels() {
        let ambient = LightDescriptor::Ambient {
            color: [1.0; 3],
            intensity: 1.0,
            enabled: true,
            shadow_intent: LightShadowIntent::Requested,
            shadow: Default::default(),
            range: None,
        };
        let at = |x: f32| {
            fixed_view(
                &light_layers(
                    &ambient,
                    &Mat4::from_translation(Vec3::new(x, 4.0, 0.0)),
                    0,
                    false,
                )[0],
            )
        };
        // Higher is nearer the sky.
        let view = at(10.0);
        let high = view.project_point3(Vec3::new(10.0, 20.0, 0.0));
        let low = view.project_point3(Vec3::new(10.0, -20.0, 0.0));
        assert!(high.x.abs() < 1e-4 && high.y.abs() < 1e-4);
        assert!(1.0 > high.z && high.z > low.z && low.z > 0.0);
        let edge = view.project_point3(Vec3::new(10.0 + 31.0, 0.0, 0.0));
        assert!(edge.x.abs().max(edge.y.abs()) < 1.0);
        // Moving less than half a texel (1/8) keeps the same layer.
        assert_eq!(at(10.0), at(10.05));
        // A light without a parent says itself where its sky is.
        let placed = LightDescriptor::Ambient {
            color: [1.0; 3],
            intensity: 1.0,
            enabled: true,
            shadow_intent: LightShadowIntent::Requested,
            shadow: LightShadowSettings {
                sky_centre: [10.0, 4.0, 0.0],
                ..Default::default()
            },
            range: None,
        };
        assert_eq!(
            fixed_view(&light_layers(&placed, &Mat4::IDENTITY, 0, false)[0]),
            view
        );
    }

    fn camera(position: Vec3, yaw: f32) -> CameraMatrices {
        let pose = crate::camera::CameraPose {
            position,
            orientation: glam::Quat::from_rotation_y(-yaw.to_radians()),
        };
        crate::camera::camera_matrices(
            pose,
            &render_host_contracts::RendererCameraProjection::Perspective {
                fov_y_degrees: 60.0,
                near: 0.1,
                far: 400.0,
            },
            16.0 / 9.0,
        )
    }

    fn layer(size: u32) -> ShadowLayer {
        ShadowLayer::new(LayerSource::Fixed {
            view_proj: Mat4::IDENTITY,
            near: None,
            reach: None,
            settings: LayerSettings { size, soft: false },
        })
    }

    #[test]
    fn layers_share_pages_by_size_and_keep_their_tiles() {
        let mut pages = Vec::new();
        // Seventeen 512 layers fill one page of sixteen and start another;
        // a 2048 layer takes a page of its own.
        let mut layers: Vec<ShadowLayer> = (0..17).map(|_| layer(512)).collect();
        layers.push(layer(PAGE_SIZE));
        assert!(place(&mut layers, &mut pages));
        assert_eq!(pages, vec![512, 512, PAGE_SIZE]);
        assert_eq!(
            (layers[15].tile.page, layers[15].tile.x, layers[15].tile.y),
            (0, 1536, 1536)
        );
        assert_eq!((layers[16].tile.page, layers[16].tile.x), (1, 0));
        assert!(layers[17].tile.is_page());
        // Placing again moves nothing and leaves the layers clean.
        for layer in &mut layers {
            layer.stale = Stale::No;
        }
        assert!(!place(&mut layers, &mut pages));
        assert!(layers.iter().all(|layer| !layer.stale.any()));
        // A layer that grows moves alone; the page the big layer leaves is
        // recut for the next size that needs one.
        layers[3] = layer(1024);
        layers.truncate(17);
        assert!(place(&mut layers, &mut pages));
        assert_eq!(layers[3].tile.size, 1024);
        assert_eq!(pages[layers[3].tile.page as usize], 1024);
        assert!(layers
            .iter()
            .enumerate()
            .all(|(index, layer)| layer.stale.any() == (index == 3)));
        assert_eq!(pages.len(), 3, "the freed page was reused: {pages:?}");
    }

    /// More pages than any test lights take.
    const PAGES: u32 = 256;

    /// #11841 review R11841-4: five 1024 layers take a page and a quarter;
    /// the first grown to 2048 leaves its tile's page part used and needs a
    /// third page. Within two, every layer is placed afresh: five distinct
    /// tiles, the 2048 one a page of its own.
    #[test]
    fn a_repack_within_the_devices_pages_gives_every_layer_its_own_tile() {
        let mut layers: Vec<ShadowLayer> = (0..5).map(|_| layer(1024)).collect();
        let mut pages = Vec::new();
        place_within(&mut layers, &mut pages, 2);
        assert_eq!(pages, [1024, 1024]);
        layers[0] = layer(2048);
        assert!(place_within(&mut layers, &mut pages, 2));
        assert_eq!(pages.len(), 2, "{pages:?}");
        let tiles: HashSet<(u32, u32, u32)> = layers
            .iter()
            .map(|layer| (layer.tile.page, layer.tile.x, layer.tile.y))
            .collect();
        assert_eq!(
            tiles.len(),
            5,
            "{:?}",
            layers.iter().map(|l| l.tile).collect::<Vec<_>>()
        );
        assert!(layers.iter().all(|layer| {
            layer.tile.size == layer.source.settings().size
                && pages[layer.tile.page as usize] == layer.tile.size
        }));
    }

    /// A light `x` metres along that asks for `faces` layers.
    fn lamp(raw: u64, x: f32, faces: usize, size: u32) -> ShadowCandidate {
        ShadowCandidate {
            light: RenderHandle::new(raw),
            row: raw as u32,
            layers: (0..faces).map(|_| layer(size).source).collect(),
            priority: 0,
            position: Some(Vec3::new(x, 0.0, 0.0)),
            backdrop_row: None,
            ray_reach: None,
        }
    }

    /// #11841: the atlas's pages are one texture array's layers. Lights
    /// whose layers fit the device's, packed afresh, all cast; past them,
    /// the priority and nearer lights cast, as under a budget.
    #[test]
    fn the_devices_array_layers_keep_the_lights_whose_pages_fit() {
        use Casts::{Full, Nothing, Small};
        let none = HashSet::new();
        // Two point lamps' twelve 512 faces share a page; a 2048 spot takes
        // one of its own.
        let fit = [
            lamp(1, 1.0, 6, 512),
            lamp(2, 2.0, 6, 512),
            lamp(3, 3.0, 1, 2048),
        ];
        assert_eq!(choose(&fit, None, 2, Vec3::ZERO, &none), [Full; 3]);
        // A second 2048 spot needs a third page. Nearest first: the spot
        // that would take it is left out, and the farthest lamp, whose faces
        // share the 512 page, still casts.
        let over = [
            lamp(1, 4.0, 6, 512),
            lamp(2, 2.0, 6, 512),
            lamp(3, 3.0, 1, 2048),
            lamp(4, 1.0, 1, 2048),
        ];
        assert_eq!(
            choose(&over, None, 2, Vec3::ZERO, &none),
            [Full, Full, Nothing, Full]
        );
        // With a budget of twelve layers too, that lamp is past it. With two
        // pages more the spot casts, and the lamp through small layers.
        assert_eq!(
            choose(&over, Some(12), 2, Vec3::ZERO, &none),
            [Nothing, Full, Nothing, Full]
        );
        assert_eq!(
            choose(&over, Some(12), 4, Vec3::ZERO, &none),
            [Small, Full, Full, Full]
        );
    }

    #[test]
    fn small_layers_fill_one_page() {
        use Casts::{Full, Nothing, Small};
        let mut lamps: Vec<_> = (0..200).map(|n| lamp(n, n as f32, 6, 512)).collect();
        lamps.push(ShadowCandidate {
            position: None,
            ..lamp(200, 0.0, 4, 2048)
        });
        let chosen = choose(&lamps, Some(12), PAGES, Vec3::ZERO, &HashSet::new());
        let count = |casts| chosen.iter().filter(|chosen| **chosen == casts).count();
        // The sun and a lamp, 170 lamps more, and the farthest without.
        assert_eq!((count(Full), count(Small), count(Nothing)), (2, 170, 29));
        assert_eq!((chosen[170], chosen[171]), (Small, Nothing));
    }

    #[test]
    fn a_budget_keeps_priority_then_the_nearest_lights() {
        use Casts::{Full, Small};
        let lamp = |raw, x, priority| ShadowCandidate {
            priority,
            ..lamp(raw, x, 6, 512)
        };
        let candidates = [lamp(1, 10.0, 0), lamp(2, 3.0, 0), lamp(3, 20.0, 1)];
        let none = HashSet::new();
        assert_eq!(
            choose(&candidates, None, PAGES, Vec3::ZERO, &none),
            [Full; 3]
        );
        // Room for two lamps: the priority one, then the nearer.
        assert_eq!(
            choose(&candidates, Some(12), PAGES, Vec3::ZERO, &none),
            [Small, Full, Full]
        );
        // A lamp casting keeps its place against one slightly nearer.
        let near_tie = [lamp(1, 5.5, 0), lamp(2, 5.0, 0)];
        let casting = HashSet::from([RenderHandle::new(1)]);
        assert_eq!(
            choose(&near_tie, Some(6), PAGES, Vec3::ZERO, &casting),
            [Full, Small]
        );
        assert_eq!(
            choose(&near_tie, Some(6), PAGES, Vec3::ZERO, &none),
            [Small, Full]
        );
    }

    #[test]
    fn cascades_split_the_view_depth_up_to_the_shadow_distance() {
        let splits = cascade_splits(0.1, 100.0);
        assert!(
            splits.windows(2).all(|pair| pair[0] < pair[1]),
            "{splits:?}"
        );
        assert!((splits[3] - 100.0).abs() < 1e-3);
        // The first cascade covers the near field closely.
        assert!(splits[0] < 10.0, "{splits:?}");
        // An f32 projection holds its far plane only to about
        // far² / near × f32::EPSILON (0.2 here).
        let (near, far, _) = depth::near_far(&camera(Vec3::ZERO, 0.0).projection);
        assert!(
            (near - 0.1).abs() < 1e-4 && (far - 400.0).abs() < 0.5,
            "{near} {far}"
        );
    }

    #[test]
    fn a_cascade_covers_its_slice_of_the_view_without_shimmering() {
        let sun = Vec3::new(-0.4, -1.0, 0.3).normalize();
        let view = camera(Vec3::new(3.0, 1.7, -2.0), 30.0);
        let (from, to) = (6.0, 15.0);
        let cascade = cascade_view(sun, &view, from, to, SIZE, SHADOW_FAR);
        // Every corner of the slice falls inside the box.
        let inverse = view.view_proj.inverse();
        let (near, far, _) = depth::near_far(&view.projection);
        for depth in [from, to] {
            let ndc_z = view
                .projection
                .project_point3(Vec3::new(0.0, 0.0, -depth))
                .z;
            for (x, y) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
                let corner = inverse.project_point3(Vec3::new(x, y, ndc_z));
                let shadow = cascade.project_point3(corner);
                assert!(
                    shadow.x.abs() <= 1.0
                        && shadow.y.abs() <= 1.0
                        && (0.0..=1.0).contains(&shadow.z),
                    "{depth} m corner at {shadow:?}"
                );
            }
        }
        assert!(near < from && to < far);
        // A caster far toward the sun still lands in the depth range.
        let centre = view.eye + Vec3::new(0.0, 0.0, -10.0);
        let caster = cascade.project_point3(centre - sun * 300.0).z;
        assert!(caster > cascade.project_point3(centre).z && caster < depth::NEAR);

        // Turning the camera keeps the box's size; moving it shifts a fixed
        // world point by whole texels only.
        let turned = cascade_view(sun, &camera(view.eye, 75.0), from, to, SIZE, SHADOW_FAR);
        assert!((turned.x_axis.x - cascade.x_axis.x).abs() < 1e-6);
        let texels = |m: Mat4| m.project_point3(Vec3::new(4.0, 0.0, -9.0)) * (SIZE as f32 / 2.0);
        for step in [0.013, 0.21, 0.5, 1.37] {
            let moved = cascade_view(
                sun,
                &camera(view.eye + Vec3::new(step, 0.0, step * 0.5), 30.0),
                from,
                to,
                SIZE,
                SHADOW_FAR,
            );
            let shift = texels(moved) - texels(cascade);
            assert!(
                (shift.x - shift.x.round()).abs() < 1e-2
                    && (shift.y - shift.y.round()).abs() < 1e-2,
                "a {step} m move shifts the map by {shift:?} texels"
            );
        }
    }
}
