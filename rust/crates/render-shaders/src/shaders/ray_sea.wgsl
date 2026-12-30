#define_import_path rusty::ray_sea

// The sea as the rays of global illumination, reflections and the offline
// reference meet it. It is no part of the ray scene: a ray going down marches
// a map of the water around the camera (`ocean_rays.wgsl`), whose texels grow
// with their distance from it. A ray going up, or one that starts in the
// water, meets none.

#import rusty::ocean::{OceanDryVolume, ocean_dry_holds, OCEAN_DRY_VOLUMES, coast_sea_layered}
#import rusty::ray_sea_map::{sea_cell, SEA_LEVELS, SEA_NEAREST}
#import rusty::view::sky_sampler

struct RaySea {
    // xyz: the camera the map lies around; w: 1 while there is a sea to meet.
    eye: vec4<f32>,
    // x: the mean surface's height in the scene; y: how far from it waves
    // reach; z: the most looks a ray takes; w: dry volumes.
    level: vec4<f32>,
    // rgb: the share of light deep water sends back; w: foam's red.
    water: vec4<f32>,
    // rgb: absorption per metre; w: foam's green.
    absorption: vec4<f32>,
    // x: foam's blue; yz: the coast's samples each way; w: the mean surface's
    // height from the camera.
    foam: vec4<f32>,
    // `Ocean.coast`.
    coast: vec4<f32>,
    // `Ocean.outer_coast`.
    outer_coast: vec4<f32>,
    // `Ocean.outer_detail`.
    outer_detail: vec4<f32>,
    dry: array<OceanDryVolume, OCEAN_DRY_VOLUMES>,
};

@group(4) @binding(21) var<storage, read> ray_sea: RaySea;
@group(4) @binding(22) var ray_sea_map: texture_2d_array<f32>;
// `ocean_coast`.
@group(4) @binding(23) var ray_sea_coast: texture_2d<f32>;
// `ocean_outer_coast`.
@group(4) @binding(35) var ray_sea_outer_coast: texture_2d<f32>;

// Water nearer than this to a dry volume's sides is its hull's, metres.
const SEA_PLANKS: f32 = 0.02;
// The least the cosine between a wave's normal and the ray that meets it is.
const LEAST_FACING: f32 = 0.02;
// The share of a place that must be the sea's for a ray to meet it there.
const SEA_SHARE: f32 = 0.5;

// The finest level that holds `offset` from the camera.
fn sea_level_at(offset: vec2<f32>, side: f32) -> u32 {
    // Short of the last texel's middle, where filtering ends.
    let reach = 2.0 * max(abs(offset.x), abs(offset.y)) / (SEA_NEAREST * (1.0 - 1.0 / side));
    return u32(clamp(ceil(log2(max(reach, 1.0))), 0.0, f32(SEA_LEVELS - 1u)));
}

fn sea_texel(offset: vec2<f32>, layer: u32) -> vec4<f32> {
    let side = textureDimensions(ray_sea_map).x;
    let level = sea_level_at(offset, f32(side));
    let uv = 0.5 + offset / (sea_cell(level, side) * f32(side));
    return textureSampleLevel(ray_sea_map, sky_sampler, uv, level + layer * SEA_LEVELS, 0.0);
}

// How far `start`, a place from the camera, stands over the waves there.
fn over_sea(start: vec3<f32>) -> f32 {
    return ray_sea.eye.y + start.y - ray_sea.level.x - sea_texel(start.xz, 0u).x;
}

// Whether the water at `start`, a place from the camera, is the sea's: no
// other's by the coast, and in no hull.
fn is_sea(start: vec3<f32>) -> bool {
    let sea = coast_sea_layered(
        ray_sea_coast,
        ray_sea.coast,
        ray_sea.foam.yz,
        ray_sea.outer_detail.z > 0.5,
        ray_sea_outer_coast,
        ray_sea.outer_coast,
        ray_sea.outer_detail.xy,
        ray_sea.outer_detail.w > 0.5,
        ray_sea.foam.w,
        start.xz,
    );
    if sea < SEA_SHARE {
        return false;
    }
    for (var index = 0u; index < u32(ray_sea.level.w); index++) {
        if ocean_dry_holds(ray_sea.dry[index], start, SEA_PLANKS) {
            return false;
        }
    }
    return true;
}

// How far along `direction` from `origin` a ray meets the sea within
// `reach`; negative for not at all.
fn ray_sea_distance(origin: vec3<f32>, direction: vec3<f32>, reach: f32) -> f32 {
    if ray_sea.eye.w <= 0.0 || direction.y >= 0.0 {
        return -1.0;
    }
    let waves = ray_sea.level.y;
    let above = origin.y - ray_sea.level.x;
    let enters = max((above - waves) / -direction.y, 0.0);
    let leaves = min((above + waves) / -direction.y, reach);
    if enters >= leaves {
        return -1.0;
    }
    let start = origin - ray_sea.eye.xyz;
    var before = enters;
    var gap = over_sea(start + direction * enters);
    if gap <= 0.0 {
        return -1.0;
    }
    // A look a texel, as long as they last.
    let side = textureDimensions(ray_sea_map).x;
    let middle = start.xz + direction.xz * (0.5 * (enters + leaves));
    let cell = sea_cell(sea_level_at(middle, f32(side)), side);
    let across = (leaves - enters) * length(direction.xz);
    let looks = clamp(ceil(across / cell), 2.0, ray_sea.level.z);
    let step = (leaves - enters) / looks;
    for (var look = 1.0; look <= looks; look += 1.0) {
        var at = enters + step * look;
        var under = over_sea(start + direction * at);
        if under <= 0.0 {
            // Between the two, by where the line through them crosses; twice.
            for (var closer = 0u; closer < 2u; closer++) {
                let between = mix(before, at, clamp(gap / (gap - under), 0.0, 1.0));
                let there = over_sea(start + direction * between);
                if there > 0.0 {
                    before = between;
                    gap = there;
                } else {
                    at = between;
                    under = there;
                }
            }
            return select(-1.0, at, is_sea(start + direction * at));
        }
        before = at;
        gap = under;
    }
    return -1.0;
}

// The sea's surface where a ray met it.
struct SeaSurface {
    normal: vec3<f32>,
    // Of its shine, of all the slopes too fine for the map.
    roughness: f32,
    // The share of it that is foam.
    foam: f32,
};

fn ray_sea_surface(position: vec3<f32>, direction: vec3<f32>) -> SeaSurface {
    let offset = position.xz - ray_sea.eye.xz;
    let slopes = sea_texel(offset, 0u).yz;
    let rest = sea_texel(offset, 1u);
    let leaning = normalize(vec3<f32>(slopes.x, 1.0, slopes.y));
    // A ray sees the near side of a wave.
    let normal = normalize(leaning - direction * max(LEAST_FACING + dot(leaning, direction), 0.0));
    return SeaSurface(
        normal,
        sqrt(clamp(sqrt(rest.x), 0.012, 1.0)),
        rest.y,
    );
}
