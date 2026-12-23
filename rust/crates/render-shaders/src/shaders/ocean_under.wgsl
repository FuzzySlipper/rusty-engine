// The water between the eye and what it sees (render-wgpu `ocean.rs`), over
// the finished view: each pixel's ray from where it starts in the water (the
// eye, or the wall of the dry hold it is in) to what it meets. First what the
// water keeps of the light (a multiply), then what it adds.
//
// A pixel is under water where the near plane there is, so a wave across the
// lens splits the view at its surface.

#import rusty::types::PI
#import rusty::depth::{DEPTH_NEAR, depth_empty, depth_farther}
#import rusty::view::{frame, lights, sky_specular, sky_sampler, shadow_views}
#import rusty::lighting::{sky_irradiance_along, cascade_visibility}
#import rusty::ocean::{ocean, ocean_over, ocean_shore, ocean_dry, ocean_dry_exit, ocean_caustics, ocean_caustics_over, ocean_depths}

@group(2) @binding(30) var scene_depth: texture_depth_2d;
@group(2) @binding(31) var scene_depth_multisampled: texture_depth_multisampled_2d;

struct UnderOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) ndc: vec2<f32>,
};

@vertex
fn vs_under(@builtin(vertex_index) vertex: u32) -> UnderOut {
    let uv = vec2<f32>(f32((vertex << 1u) & 2u), f32(vertex & 2u));
    var out: UnderOut;
    out.ndc = uv * 2.0 - 1.0;
    out.clip = vec4<f32>(out.ndc, 0.0, 1.0);
    return out;
}

// A pixel's way through the water.
struct Way {
    // 0 in air, 1 in water, between them across the waterline.
    wet: f32,
    // Where the water starts along the ray and how much of it there is.
    enters: f32,
    length: f32,
    ray: vec3<f32>,
    // What it meets, from the camera.
    end: vec3<f32>,
    open: bool,
};

fn from_camera(ndc: vec2<f32>, depth: f32) -> vec3<f32> {
    let point = frame.inv_view_proj * vec4<f32>(ndc, depth, 1.0);
    return point.xyz / point.w - frame.camera.xyz;
}

// How near the near plane is to the surface, in metres, for the ray's end to
// decide its side.
const LENS_WATER: f32 = 0.04;

// Whether a ray that starts `above` metres over the surface, beside it, is in
// the water. The drawn surface is flat between its corners, so there it misses the waves' real
// height by a little, which the near plane shows large. The ray never crosses
// the drawn surface: it starts on the side it ends on.
fn starts_wet(out: Way, above: f32) -> bool {
    if out.open {
        return out.ray.y < 0.0;
    }
    if ocean_dry(out.end, 0.02) {
        return false;
    }
    let distance = length(out.end);
    let over = out.end.y - ocean_over(out.end.xz).z;
    if abs(over) > 0.02 + 0.01 * distance {
        return over < 0.0;
    }
    // What it meets at the waterline farther off may be either side of it.
    if distance > 2.0 {
        return above < 0.0;
    }
    // It ends at the surface: from the side it was on just before.
    let before = out.end - out.ray * min(0.1, 0.5 * distance);
    return before.y - ocean_over(before.xz).z < over;
}

fn way(ndc: vec2<f32>, depth: f32) -> Way {
    var out: Way;
    let near = from_camera(ndc, DEPTH_NEAR);
    out.end = from_camera(ndc, depth);
    out.open = depth_empty(depth);
    out.ray = normalize(out.end);
    let reach = select(length(out.end), 1e4, out.open);
    out.enters = ocean_dry_exit(out.ray);
    out.length = max(reach - out.enters, 0.0);
    let start = select(near, out.ray * out.enters, out.enters > 0.0);
    let above = start.y - ocean_over(start.xz).z;
    // The waterline's film of water, a few pixels wide on the lens.
    let film = max(length(near) * 0.004, 1e-5);
    out.wet = 1.0 - smoothstep(-film, film, above);
    if out.enters > 0.0 {
        out.wet = step(above, 0.0);
    } else if abs(above) < LENS_WATER {
        out.wet = select(0.0, 1.0, starts_wet(out, above));
    }
    if out.length < 0.01 || ocean_shore(start.xz).sea < 0.5 || (out.enters == 0.0 && ocean_dry(near, 0.0)) {
        out.wet = 0.0;
    }
    // Seen from a hold, what is this close to it is the hull's planking.
    if out.enters > 0.0 && !out.open && ocean_dry(out.end, 0.3) {
        out.wet = 0.0;
    }
    return out;
}

// Steps along a ray for the shafts of sunlight, the same for every pixel: so
// many that the light runs from one to the next without a dither between
// them. A step takes the light over this share of its stretch.
const SHAFT_STEPS: u32 = 48u;
const SHAFT_BLUR: f32 = 0.25;

// The daylight on the sea overhead: the sun's and the sky's, level.
fn daylight() -> vec3<f32> {
    let up = vec3<f32>(0.0, 1.0, 0.0);
    var light = frame.sun_color.rgb * frame.sun_color.w * max(frame.sun.y, 0.0) * frame.sun.w;
    if frame.sky_light.x > 0.0 {
        light += max(sky_irradiance_along(up), vec3<f32>(0.0)) * frame.sky_light.x;
    } else {
        for (var slot = 0u; slot < min(frame.counts.x, 8u); slot++) {
            let light_row = lights[frame.counts.y + slot];
            if light_row.color_kind.w < 1.5 {
                light += light_row.color_kind.rgb;
            }
        }
    }
    return light;
}

fn kept(way: Way) -> vec4<f32> {
    if way.wet <= 0.0 {
        return vec4<f32>(1.0);
    }
    var share = exp(-ocean.absorption.rgb * way.length);
    // The waves' light plays on what stands in the water.
    if !way.open {
        let over = ocean_over(way.end.xz + frame.sun.xz * 0.5 * max(ocean.level.x - way.end.y, 0.0) / max(frame.sun.y, 0.3));
        let depth = over.z - way.end.y;
        if depth > 0.02 {
            share *= ocean_caustics(over.xy, ocean_shore(way.end.xz).calm, depth) * exp(-ocean.absorption.rgb * depth * 0.5);
        }
    }
    return vec4<f32>(mix(vec3<f32>(1.0), share, way.wet), 1.0);
}

fn added(way: Way) -> vec4<f32> {
    if way.wet <= 0.0 {
        return vec4<f32>(0.0);
    }
    let light = daylight();
    let absorption = ocean.absorption.rgb;
    let deep = max(ocean.level.x - way.ray.y * way.enters, 0.0);
    // Light from overhead fades with the depth of each step along the ray;
    // integrated whole.
    let along = absorption * (1.0 - min(way.ray.y, 0.95));
    var water = ocean_depths(light, way.ray) * (1.0 - exp(-along * way.length)) * exp(-absorption * deep * 0.8);
    // Shafts of sunlight through the waves, toward the sun.
    let toward = max(dot(way.ray, frame.sun.xyz), 0.0);
    let phase = 0.25 + 2.2 * pow(toward, 6.0);
    let far = min(way.length, 28.0);
    let slant = frame.sun.xz * 0.75 / max(frame.sun.y, 0.3);
    // How far over the surface the light moves a metre along the ray.
    let sweep = length(way.ray.xz - slant * way.ray.y);
    // Steps of equal shares of the light that comes through the water ahead
    // of them: short near the eye, long where little is left to see.
    let fades = max(absorption.g, 0.01);
    let whole = 1.0 - exp(-fades * far);
    var shafts = 0.0;
    var total = 0.0;
    for (var step = 0u; step < SHAFT_STEPS; step++) {
        let share_here = (f32(step) + 0.5) / f32(SHAFT_STEPS);
        let left = 1.0 - whole * share_here;
        let along_ray = -log(left) / fades;
        let at = way.ray * (way.enters + along_ray);
        let depth = ocean.level.x - at.y;
        if depth <= 0.0 {
            continue;
        }
        let stretch = whole / (f32(SHAFT_STEPS) * fades * left);
        let share = exp(-absorption.g * depth);
        shafts += (ocean_caustics_over(at.xz + slant * depth, vec4<f32>(1.0), min(depth, 14.0) + 1.5, SHAFT_BLUR * sweep * stretch) - 0.85) * share;
        total += share;
    }
    shafts = max(shafts / max(total, 1e-3), 0.0);
    let sun = frame.sun_color.rgb * frame.sun_color.w * frame.sun.w * clamp(frame.sun.y * 4.0, 0.0, 1.0);
    water += (ocean.water.rgb + ocean.crest.rgb) * sun * shafts * phase * (1.0 - exp(-absorption * far)) * exp(-absorption * deep * 0.6);
    let covered = 1.0 - exp(-absorption.g * way.length);
    return vec4<f32>(water, covered) * way.wet;
}

// The farthest of a pixel's samples: an edge's pixel takes the water of what
// lies behind it, whose light it would otherwise keep whole.
fn farthest(pixel: vec2<i32>) -> f32 {
    var depth = DEPTH_NEAR;
    for (var sample = 0u; sample < textureNumSamples(scene_depth_multisampled); sample++) {
        depth = depth_farther(depth, textureLoad(scene_depth_multisampled, pixel, sample));
    }
    return depth;
}

@fragment
fn fs_kept(in: UnderOut) -> @location(0) vec4<f32> {
    return kept(way(in.ndc, textureLoad(scene_depth, vec2<i32>(in.clip.xy), 0)));
}

@fragment
fn fs_kept_multisampled(in: UnderOut) -> @location(0) vec4<f32> {
    return kept(way(in.ndc, farthest(vec2<i32>(in.clip.xy))));
}

@fragment
fn fs_added(in: UnderOut) -> @location(0) vec4<f32> {
    return added(way(in.ndc, textureLoad(scene_depth, vec2<i32>(in.clip.xy), 0)));
}

@fragment
fn fs_added_multisampled(in: UnderOut) -> @location(0) vec4<f32> {
    return added(way(in.ndc, farthest(vec2<i32>(in.clip.xy))));
}
