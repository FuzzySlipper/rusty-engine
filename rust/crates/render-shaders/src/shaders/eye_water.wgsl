#define_import_path rusty::eye_water

// The water of a voxel place that the view's eye is in, or at the surface of
// (`Frame.eye_water`, render-wgpu `eye_water.rs`): what a pixel's ray goes
// through before all else. A pixel's ray starts at the near plane, in the
// water where the plane is under the surface as that is drawn; so while the
// eye is at the surface the water ends in a line across the picture, and the
// rest of the picture is the air's.
//
// In the water a thing keeps what its material leaves of the light behind its
// surface, and the water adds its own colour by its depth, as it does seen
// from above (`world.wgsl` `water_surface`), lit by the light where it is
// (`eye_water_light.wgsl`). Solid things and the background take it in a pass
// of its own (`eye_water_pass.wgsl`) and what blends as it draws
// (`rusty::fog_reach`). Places here are metres from the eye.

#import rusty::view::frame

// `HEIGHTS` and `LIGHTS` in render-wgpu.
const HEIGHTS: i32 = 5;
const LIGHTS: vec3<i32> = vec3<i32>(8, 5, 8);
// Looks at the water's light along a ray.
const LOOKS: u32 = 4u;

fn eye_water_corner(at: vec2<i32>) -> f32 {
    let index = at.x + HEIGHTS * at.y;
    return frame.eye_water.heights[index / 4][index % 4];
}

// How high the surface is drawn over a place near the eye: on the triangles
// of `flow-water`'s mesh.
fn eye_water_height(at: vec2<f32>) -> f32 {
    let last = f32(HEIGHTS - 1);
    let along = clamp((at - frame.eye_water.corner.xy) / frame.eye_water.corner.z, vec2<f32>(0.0), vec2<f32>(last));
    let low = min(floor(along), vec2<f32>(last - 1.0));
    let part = along - low;
    let first = vec2<i32>(low);
    let near = eye_water_corner(first);
    let far = eye_water_corner(first + 1);
    if part.y > part.x {
        let side = eye_water_corner(first + vec2<i32>(0, 1));
        return near + part.y * (side - near) + part.x * (far - side);
    }
    let side = eye_water_corner(first + vec2<i32>(1, 0));
    return near + part.x * (side - near) + part.y * (far - side);
}

// Where the ray at `uv` across the view starts.
fn eye_water_start(uv: vec2<f32>) -> vec3<f32> {
    return frame.eye_water.near.xyz + frame.eye_water.near_right.xyz * uv.x + frame.eye_water.near_down.xyz * uv.y;
}

fn in_eye_water(uv: vec2<f32>) -> bool {
    if frame.eye_water.takes.w <= 0.0 {
        return false;
    }
    let start = eye_water_start(uv);
    return start.y < eye_water_height(start.xz);
}

// How far the ray at `uv`, which starts in the water, goes in it before it
// comes out through the surface or leaves the place.
fn eye_water_reach(uv: vec2<f32>) -> f32 {
    let start = eye_water_start(uv);
    let ray = normalize(start);
    let sides = select(frame.eye_water.low.xyz, frame.eye_water.high.xyz, ray > vec3<f32>(0.0));
    let ways = sides / select(ray, vec3<f32>(1e-6), abs(ray) < vec3<f32>(1e-6));
    var reach = min(min(abs(ways.x), abs(ways.y)), abs(ways.z));
    if ray.y > 0.0 {
        reach = min(reach, max(eye_water_height(start.xz), 0.0) / ray.y);
    }
    return max(reach, length(start));
}

// The light on the water at a place, of a unit of its colour: between the
// places it was found at, by those that are in the water.
fn eye_water_light(at: vec3<f32>) -> vec3<f32> {
    let last = vec3<f32>(LIGHTS - 1);
    let from_corner = (at - frame.eye_water.light_corner.xyz) * vec3<f32>(1.0, -1.0, 1.0);
    let along = clamp(from_corner / frame.eye_water.light_corner.w, vec3<f32>(0.0), last);
    let low = min(floor(along), last - 1.0);
    let part = along - low;
    let first = vec3<i32>(low);
    var sum = vec4<f32>(0.0);
    for (var index = 0; index < 8; index++) {
        let corner = vec3<i32>(index & 1, (index >> 1u) & 1, index >> 2u);
        let place = first + corner;
        let near = mix(1.0 - part, part, vec3<f32>(corner));
        let found = frame.eye_water.light[place.x + LIGHTS.x * (place.y + LIGHTS.y * place.z)];
        // A place in a wall is a last resort.
        let weight = near.x * near.y * near.z * (found.w + 1e-4) + 1e-9;
        sum += vec4<f32>(found.rgb, 1.0) * weight;
    }
    return sum.rgb / sum.a;
}

struct Through {
    // The light the water adds.
    added: vec3<f32>,
    // The share it leaves of what is behind.
    kept: vec3<f32>,
};

// `length` metres of the water from `start` on along `ray`.
fn through_eye_water(start: vec3<f32>, ray: vec3<f32>, length: f32) -> Through {
    let water = frame.eye_water.takes;
    let clear = exp(-length * water.w);
    let hides = 1.0 - clear;
    var light = vec3<f32>(0.0);
    for (var look = 0u; look < LOOKS; look++) {
        // Each stands for as much of what the water hides.
        let share = (f32(look) + 0.5) / f32(LOOKS);
        light += eye_water_light(start - ray * log(1.0 - hides * share) / water.w);
    }
    let color = mix(frame.eye_water.shallow.rgb, frame.eye_water.deep.rgb, hides);
    return Through(color * light / f32(LOOKS) * hides, clear * exp(-water.rgb * length));
}

// The water before what is `distance` metres from the eye along the ray at
// `uv`, which starts in it.
fn eye_water_before(uv: vec2<f32>, distance: f32) -> Through {
    let ray = normalize(eye_water_start(uv));
    return through_eye_water(vec3<f32>(0.0), ray, min(distance, eye_water_reach(uv)));
}
