#define_import_path rusty::clouds

// The cloud layer's shape, shared by the sky's cloud pass (`sky.wgsl`
// `fs_clouds`) and the light it casts on the ground (`cloud_light`): the
// same noise over the same drifting plane, so a cloud overhead and its
// shadow below agree.

#import rusty::view::{frame, cloud_ground}
#import rusty::land_weather::{has_weather_map, weather_at}
#import rusty::weather_map::{WEATHER_COVER, WEATHER_KIND, WEATHER_BASE, WEATHER_TOP, WEATHER_DARKNESS}

// A uniform value in [0, 1) for a cell of the cloud plane (pcg2d).
fn cloud_hash(cell: vec2<i32>) -> f32 {
    var v = vec2<u32>(bitcast<u32>(cell.x), bitcast<u32>(cell.y)) * 1664525u + 1013904223u;
    v.x += v.y * 1664525u;
    v.y += v.x * 1664525u;
    v ^= v >> vec2<u32>(16u);
    v.x += v.y * 1664525u;
    v.y += v.x * 1664525u;
    v ^= v >> vec2<u32>(16u);
    return f32(v.y >> 8u) / 16777216.0;
}

// Smooth value noise over the cloud plane, in [0, 1].
fn cloud_noise(p: vec2<f32>) -> f32 {
    let cell = vec2<i32>(floor(p));
    let f = fract(p);
    let w = f * f * (3.0 - 2.0 * f);
    let a = cloud_hash(cell);
    let b = cloud_hash(cell + vec2<i32>(1, 0));
    let c = cloud_hash(cell + vec2<i32>(0, 1));
    let d = cloud_hash(cell + vec2<i32>(1, 1));
    return mix(mix(a, b, w.x), mix(c, d, w.x), w.y);
}

// How much cloud is at `p` (in clouds) for a layer of this `coverage`:
// `octaves` octaves of noise (at most four), cut at the coverage with a soft
// edge. Toward the horizon (`detail` toward 0) a pixel spans many clouds, so
// the fine octaves fade and the edge softens rather than shimmer.
fn cloud_cover(p: vec2<f32>, detail: f32, coverage: f32, octaves: i32) -> f32 {
    var sum = 0.0;
    var total = 0.0;
    var amplitude = 0.5;
    var at = p;
    for (var octave = 0; octave < octaves; octave++) {
        let weight = amplitude * mix(1.0, detail, f32(octave) / 3.0);
        sum += cloud_noise(at) * weight;
        total += weight;
        at = at * 2.03 + vec2<f32>(17.1, 9.4);
        amplitude *= 0.5;
    }
    let shape = sum / total;
    let threshold = 1.0 - coverage;
    let soft = mix(0.45, 0.15, detail);
    return smoothstep(threshold - 0.02, threshold + soft, shape) * step(0.0001, coverage);
}

// How much cloud the sky holds over world (x, z) `xz`, and of what shape:
// x the layer's coverage, raised by each cloud region (full within two
// thirds of its radius, fading over the rest), drifting with the region; y
// how dark the undersides are; z how tall the volumetric clouds stand there,
// metres; w their kind (`cloud_profile`). A region's shape takes over from
// the layer's as its coverage does. Where the scene has a weather map it says
// all of it.
fn cloud_coverage(xz: vec2<f32>) -> vec4<f32> {
    if has_weather_map() {
        return vec4<f32>(
            weather_at(xz, WEATHER_COVER), weather_at(xz, WEATHER_DARKNESS),
            weather_at(xz, WEATHER_TOP) - weather_at(xz, WEATHER_BASE), weather_at(xz, WEATHER_KIND));
    }
    var coverage = frame.clouds.x;
    var darkness = 0.0;
    var thickness = frame.cloud_shape.x;
    var kind = frame.cloud_shape.y;
    let regions = u32(frame.cloud_drift.z);
    for (var index = 0u; index < regions; index = index + 1u) {
        let region = cloud_ground.regions[index];
        let center = region.center_radius.xy;
        let radius = region.center_radius.z;
        let inside = 1.0 - smoothstep(radius * 0.66, radius, distance(xz, center));
        let amount = region.center_radius.w * inside;
        coverage = max(coverage, amount);
        darkness = max(darkness, region.shape.z * inside);
        thickness = mix(thickness, region.shape.x, inside);
        kind = mix(kind, region.shape.y, inside);
    }
    return vec4<f32>(min(coverage, 1.0), darkness, thickness, kind);
}

// How far the flat layer's detail reaches for a cloud of `kind`: a stratus
// sheet shows little of the fine octaves.
fn cloud_kind_detail(detail: f32, kind: f32) -> f32 {
    return detail * mix(0.35, 1.0, min(kind, 1.0));
}

// What share of a directional light reaches `position` through the cloud
// layer (`Frame.clouds`): the layer is met where the ray toward the light
// (`toward`, unit) crosses its altitude, and a cloud there lets through only
// `CLOUD_SHADE` of the light. Under a full overcast every point is shaded;
// under a broken sky the shade drifts across the ground with the clouds. A
// light at or below the horizon is not shaded here.
const CLOUD_SHADE: f32 = 0.2;
// The sky's flat layer (`sky.wgsl` `fs_clouds`) draws its noise in these
// octaves, with detail by how steeply the ray rises. The shade takes the
// same noise along the ray toward the light, with that detail, but only its
// broadest octaves (a fragment cost): the cloud seen toward the sun is the
// cloud that shades, though a thin wisp of the finer octaves casts none.
const CLOUD_OCTAVES: i32 = 4;
const CLOUD_SHADE_OCTAVES: i32 = 2;
fn cloud_detail(rise: f32) -> f32 {
    return smoothstep(0.04, 0.4, rise);
}
fn cloud_light(position: vec3<f32>, toward: vec3<f32>) -> f32 {
#ifdef INDOORS
    return 1.0;
#else
    if frame.clouds.z == 0.0 || toward.y <= 0.0 {
        return 1.0;
    }
    if frame.cloud_drift.w > 0.0 {
        return marched_shade(position, toward);
    }
    let plane = position.xz + toward.xz * ((frame.clouds.y - position.y) / max(toward.y, 0.05));
    let coverage = cloud_coverage(plane);
    if coverage.x <= 0.0 {
        return 1.0;
    }
    let detail = cloud_kind_detail(cloud_detail(toward.y), coverage.w);
    let p = (plane - frame.cloud_drifted.xy) / frame.clouds.z;
    let cover = cloud_cover(p, detail, coverage.x, CLOUD_SHADE_OCTAVES);
    // A storm's dark cloud lets less through.
    return mix(1.0, CLOUD_SHADE * (1.0 - 0.6 * coverage.y), cover);
#endif
}

// The volumetric clouds' shade: made on the plane at the world's zero, along
// each light, from the clouds the sky draws (`cloud_weather.wgsl`
// `cs_shade`), so a point reads where the ray through it meets that plane.
fn marched_shade(position: vec3<f32>, toward: vec3<f32>) -> f32 {
    var light = 0u;
    if dot(toward, cloud_ground.toward[1].xyz) > dot(toward, cloud_ground.toward[0].xyz) {
        light = 1u;
    }
    let at = position.xz - toward.xz * ((position.y - frame.cloud_drifted.z) / max(toward.y, 0.05));
    let there = cloud_shade_at(at);
    // A storm's dark cloud lets less through.
    return mix(CLOUD_SHADE * (1.0 - 0.6 * there.w), 1.0, there[light]);
}

// The shade map (`cloud_ground`) at the world's `at`: the share of each
// light that comes through, how hard it rains, how dark the cloud is.
fn cloud_shade_at(at: vec2<f32>) -> vec4<f32> {
    var level = 0u;
    var map = cloud_ground.maps[0];
    if any(abs((at - map.xy) / map.z - 0.5) > vec2<f32>(0.49)) {
        level = 1u;
        map = cloud_ground.maps[1];
    }
    let side = cloud_ground.start.y;
    let texel = clamp((at - map.xy) / map.z, vec2<f32>(0.0), vec2<f32>(1.0)) * f32(side) - 0.5;
    let low = clamp(vec2<i32>(floor(texel)), vec2<i32>(0), vec2<i32>(i32(side) - 2));
    let part = clamp(texel - vec2<f32>(low), vec2<f32>(0.0), vec2<f32>(1.0));
    let first = cloud_ground.start.x + (level * side + u32(low.y)) * side + u32(low.x);
    let near = mix(unpack4x8unorm(cloud_ground.shade[first]), unpack4x8unorm(cloud_ground.shade[first + 1u]), part.x);
    let far = mix(unpack4x8unorm(cloud_ground.shade[first + side]), unpack4x8unorm(cloud_ground.shade[first + side + 1u]), part.x);
    return mix(near, far, part.y);
}

// The sky's sun's light (`Frame.sun`) reaching cloud at `position`, both
// cloud paths' sunlight. Without a twilight (`Frame.cloud_shape.z`, radians)
// it fades out as the sun reaches the horizon. With one the cloud stays lit
// in full while the sun is up, and below the horizon until it sinks that far
// under a cloud at the layer's altitude: higher cloud sees it longer, as
// over the curve of the ground (a cloud at altitude h sees a sun d down
// while d < √(2h / R)), so its light lasts the twilight times √(h / the
// layer's altitude). It reddens as its light crosses more air, then fades.
const TWILIGHT_EXTINCTION: vec3<f32> = vec3<f32>(0.3, 1.5, 3.6);
const TWILIGHT_FADE: f32 = 0.5;
fn cloud_sunlight(position: vec3<f32>) -> vec3<f32> {
    let sun = frame.sun_color.rgb * min(frame.sun_color.w, 1.5) * frame.sun.w;
    let twilight = frame.cloud_shape.z;
    if twilight <= 0.0 {
        return sun * smoothstep(-0.05, 0.15, frame.sun.y);
    }
    let below = -asin(clamp(frame.sun.y, -1.0, 1.0));
    let zero = frame.cloud_drifted.z;
    let reach = twilight * sqrt(max(position.y - zero, 1.0) / max(frame.clouds.y - zero, 1.0));
    let depth = clamp(below / reach, 0.0, 1.0);
    return sun * exp(-TWILIGHT_EXTINCTION * depth) * (1.0 - smoothstep(TWILIGHT_FADE, 1.0, depth));
}

// The lights within the clouds (`CameraView.SetCloudLight`, and a storm's
// `Glow`) as they reach `position` through the cloud about them: rgb their
// light, spread as light that has been scattered over and over is, and of
// which a tenth is left at their reach.
struct CloudLamps {
    light: vec3<f32>,
    // Toward them, the strongest the most.
    toward: vec3<f32>,
};

const LAMP_FALL: f32 = 2.3;

fn cloud_lamps(position: vec3<f32>) -> CloudLamps {
    var all: CloudLamps;
    let count = u32(frame.cloud_shape.w);
    for (var index = 0u; index < count; index++) {
        let lamp = cloud_ground.lamps[index];
        let away = lamp.place.xyz - position;
        let reached = away * vec3<f32>(lamp.place.w, lamp.color.w, lamp.place.w);
        let far = dot(reached, reached);
        if far > 3.0 {
            continue;
        }
        // To nothing at the last, not cut off there.
        let light = lamp.color.rgb * (exp(-LAMP_FALL * far) - exp(-LAMP_FALL * 3.0));
        all.light += light;
        all.toward += away * (dot(abs(light), vec3<f32>(1.0)) / max(length(away), 1.0));
    }
    return all;
}

// The moons' light on the clouds, as one light (`Frame.moon_light`): each
// gives its `light_intensity` times its colour, fading out as it reaches the
// horizon; none without a moon or their light.
fn cloud_moonlight() -> vec3<f32> {
    return frame.moon_light_color.rgb;
}
