#define_import_path rusty::scene_reflection

// The view's screen-space reflection (`RendererSettings` ScreenReflections):
// a reflected ray marched across a copy of the opaque scene's depth, taking
// the copy's colour where it first passes behind the scene. The copy is the
// opaque pass's (render-wgpu `water.rs`): water reads it from its blended
// pass (WATER, `world.wgsl` `water_surface`), and a material that asks for
// screen reflections (SCREEN_REFLECTION) draws in a second opaque pass after
// it, so it never finds itself in the copy. `Frame.water` y is the march's
// steps (0: off), z its reach in metres.

#import rusty::depth::{depth_behind, depth_empty}
#import rusty::view::{frame, projected}

#ifdef WATER
// A water material draws blended, without the view's occlusion: its group 2
// is the opaque pass's depth instead, by target pixel: what lies behind the
// water's surface.
@group(2) @binding(0) var scene_depth: texture_depth_2d;
#ifdef SCENE_COLOR
// The opaque pass's colour (linear HDR; alpha its coverage), copied with
// the depth when a water reads the scene or the view reflects in its water;
// a 1×1 stand-in otherwise, which nothing reads.
@group(2) @binding(1) var scene_color: texture_2d<f32>;
@group(2) @binding(2) var scene_sampler: sampler;
#endif
#else ifdef GLASS_SCENE
// Thin glass refraction without screen reflections binds the opaque scene's
// depth and colour copies in place of the view's occlusion.
@group(2) @binding(0) var scene_depth: texture_depth_2d;
@group(2) @binding(1) var scene_color: texture_2d<f32>;
@group(2) @binding(2) var scene_sampler: sampler;
#endif

#ifdef SCREEN_REFLECTION
// A reflecting opaque material's group 2: the view's occlusion (0 to 2,
// `world.wgsl`), then the copies of the opaque pass drawn before it.
@group(2) @binding(3) var scene_depth: texture_depth_2d;
@group(2) @binding(4) var scene_color: texture_2d<f32>;
@group(2) @binding(5) var scene_sampler: sampler;

// Where the fragment shading is (`world.wgsl` `world_color` sets them before
// shading): the view's viewport in its target, pixels (xy origin, zw size);
// the fragment's target pixel in xy, and z the material's roughness limit.
var<private> reflection_viewport: vec4<f32>;
var<private> reflection_pixel: vec3<f32>;
// The way its face looks, whatever its normal map says.
var<private> reflection_face: vec3<f32>;
#endif

#ifdef SCENE_COLOR
// The scene's reflection, set before shading by water's stage or by
// `screen_reflection`: rgb the radiance the reflected ray meets, a the
// share of the reflection it stands for (0 where the march found nothing),
// the standard reflection taking the rest (`rusty::lighting`
// `standard_radiance`).
var<private> scene_reflection: vec4<f32>;
// How far along its ray `scene_reflection_of` last found the scene, metres.
var<private> reflection_way: f32;
// And where the view shows it, target pixels.
var<private> reflection_at: vec2<f32>;

// The view's viewport in its target, pixels (xy origin, zw size), from a
// fragment's place in it: `ndc` its normalized device xy, `pixel` its
// target position. Called in uniform control flow (screen derivatives).
fn viewport_of(ndc: vec2<f32>, pixel: vec2<f32>) -> vec4<f32> {
    let size = 2.0 / vec2<f32>(dpdx(ndc.x), -dpdy(ndc.y));
    return vec4<f32>(pixel - (ndc * vec2<f32>(0.5, -0.5) + 0.5) * size, size);
}

// Where world point `point` falls in the target, pixels, under the view's
// viewport; w below 0 behind the camera.
fn target_pixel(point: vec3<f32>, viewport: vec4<f32>) -> vec4<f32> {
    let clip = projected(point);
    let ndc = clip.xyz / clip.w;
    return vec4<f32>(viewport.xy + (ndc.xy * vec2<f32>(0.5, -0.5) + 0.5) * viewport.zw, ndc.z, clip.w);
}

// The world point the depth copy holds at target pixel `pixel`.
fn scene_point(pixel: vec2<f32>, viewport: vec4<f32>) -> vec3<f32> {
    return point_at(pixel, textureLoad(scene_depth, vec2<i32>(pixel), 0), viewport);
}

// The world point at depth `z` behind target pixel `pixel`.
fn point_at(pixel: vec2<f32>, z: f32, viewport: vec4<f32>) -> vec3<f32> {
    let ndc = ((pixel - viewport.xy) / viewport.zw - 0.5) * vec2<f32>(2.0, -2.0);
    let behind = frame.inv_view_proj * vec4<f32>(ndc, z, 1.0);
    return behind.xyz / behind.w;
}

// The opaque scene seen along the ray from `origin` in `direction`
// (`Frame.water`): the ray out to the march's reach, cut at the camera's
// plane and where it leaves the viewport, is marched across the depth copy
// in the march's steps, spread evenly over the screen and offset per pixel.
// Where it first passes behind the scene, by less than its step, the hit is
// refined by halving and the colour there taken, its weight fading toward
// the viewport's edges, the march's reach and what the copy does not
// cover. 0 where the ray leaves the viewport first or passes behind
// something thicker than its step.
fn scene_reflection_of(origin: vec3<f32>, direction: vec3<f32>, viewport: vec4<f32>, pixel: vec2<f32>) -> vec4<f32> {
    let steps = u32(frame.water.y);
    let reach = frame.water.z;
    let start = projected(origin);
    var end = projected(origin + direction * reach);
    var length = reach;
    if end.w < REFLECTION_NEAR {
        let cut = (start.w - REFLECTION_NEAR) / (start.w - end.w);
        end = mix(start, end, cut);
        length = reach * cut;
    }
    // Where the line leaves the viewport, as a share of it.
    let first = clip_pixel(start, viewport);
    let span = clip_pixel(end, viewport) - first;
    let low = viewport.xy + 0.5;
    let high = viewport.xy + viewport.zw - 0.5;
    var leave = 1.0;
    for (var axis = 0u; axis < 2u; axis = axis + 1u) {
        if span[axis] > 1e-4 {
            leave = min(leave, (high[axis] - first[axis]) / span[axis]);
        } else if span[axis] < -1e-4 {
            leave = min(leave, (low[axis] - first[axis]) / span[axis]);
        }
    }
    leave = clamp(leave, 0.0, 1.0);
    // Interleaved gradient noise: neighbouring pixels start their steps
    // apart, trading banding for fine noise.
    let jitter = fract(52.9829189 * fract(dot(pixel, vec2<f32>(0.06711056, 0.00583715))));
    var previous = 0.0;
    var previous_along = 0.0;
    for (var index = 0u; index < steps; index = index + 1u) {
        let share = leave * (f32(index) + jitter) / f32(steps);
        let at = ray_at(start, end, share, length, viewport);
        if depth_behind(at.z, textureLoad(scene_depth, vec2<i32>(at.xy), 0)) {
            // Behind the scene: a hit if within this step of its surface;
            // otherwise the ray went behind something whose far side the
            // view does not show.
            let gap = distance(origin + direction * at.w, frame.camera.xyz)
                - distance(scene_point(at.xy, viewport), frame.camera.xyz);
            if gap > max(at.w - previous_along, REFLECTION_THICKNESS) {
                return vec4<f32>(0.0);
            }
            var below = previous;
            var above = share;
            for (var refine = 0u; refine < 4u; refine = refine + 1u) {
                let middle = 0.5 * (below + above);
                let probe = ray_at(start, end, middle, length, viewport);
                if depth_behind(probe.z, textureLoad(scene_depth, vec2<i32>(probe.xy), 0)) {
                    above = middle;
                } else {
                    below = middle;
                }
            }
            let hit = ray_at(start, end, above, length, viewport);
            let colour = textureSampleLevel(scene_color, scene_sampler,
                hit.xy / vec2<f32>(textureDimensions(scene_color)), 0.0);
            let edge = min(min(hit.x - viewport.x, viewport.x + viewport.z - hit.x),
                min(hit.y - viewport.y, viewport.y + viewport.w - hit.y));
            let fade = smoothstep(0.0, REFLECTION_EDGE * min(viewport.z, viewport.w), edge)
                * (1.0 - smoothstep(0.75, 1.0, hit.w / reach)) * colour.a;
            reflection_way = hit.w;
            reflection_at = hit.xy;
            return vec4<f32>(colour.rgb / max(colour.a, 1e-4), fade);
        }
        previous = share;
        previous_along = at.w;
    }
    return vec4<f32>(0.0);
}

// Clip-space point `clip`'s target pixel under `viewport`.
fn clip_pixel(clip: vec4<f32>, viewport: vec4<f32>) -> vec2<f32> {
    return viewport.xy + (clip.xy / clip.w * vec2<f32>(0.5, -0.5) + 0.5) * viewport.zw;
}

// The point a share `share` of the way across the screen from the ray's
// clip-space `start` to `end`, `length` metres apart in the world: xy its
// target pixel under `viewport`, z its depth, w its distance along the ray
// (perspective-correct: 1 / w is linear across the screen).
fn ray_at(start: vec4<f32>, end: vec4<f32>, share: f32, length: f32, viewport: vec4<f32>) -> vec4<f32> {
    let along = share / end.w / mix(1.0 / start.w, 1.0 / end.w, share);
    let clip = mix(start, end, along);
    return vec4<f32>(clip_pixel(clip, viewport), clip.z / clip.w, along * length);
}

// The share of the viewport's smaller side over which a reflection fades
// into the standard one at its edges.
const REFLECTION_EDGE: f32 = 0.08;
// The least depth, metres, the reflected scene is taken to have behind its
// surface.
const REFLECTION_THICKNESS: f32 = 0.3;
// The nearest a reflected ray is followed toward the camera's plane, in
// clip w.
const REFLECTION_NEAR: f32 = 1e-3;

#ifdef GLASS_REFRACTION
// Nominal pane thickness for parallel slab parallax, metres.
const GLASS_THICKNESS: f32 = 0.04;
// Maximum background distance considered for angular normal-map bend, metres.
const GLASS_REFRACTION_DEPTH: f32 = 4.0;
// Maximum screen-space refraction offset as a share of the viewport's minor side.
const GLASS_REFRACTION_LIMIT: f32 = 0.05;

// Whether every texel of the 2×2 bilinear neighbourhood around `shifted` lies
// behind `surface_depth` (and matches background occupancy), so linear
// filtering never pulls a foreground mullion or edge into the refracted glass.
fn glass_shift_safe(shifted: vec2<f32>, viewport: vec4<f32>, surface_depth: f32, straight_empty: bool) -> bool {
    let low = vec2<i32>(viewport.xy);
    let high = vec2<i32>(viewport.xy + viewport.zw) - vec2<i32>(1);
    let base = vec2<i32>(floor(shifted - vec2<f32>(0.5)));
    for (var dy = 0; dy <= 1; dy++) {
        for (var dx = 0; dx <= 1; dx++) {
            let texel = clamp(base + vec2<i32>(dx, dy), low, high);
            let z = textureLoad(scene_depth, texel, 0);
            if !depth_behind(z, surface_depth) || (depth_empty(z) && !straight_empty) {
                return false;
            }
        }
    }
    return true;
}

// The opaque scene behind a thin refracting glass pane at `world_position`,
// whose geometric face normal is `face_normal`, shading normal `normal`, and
// `refraction` in 0..1 (IOR 1..1.5). Returns premultiplied HDR linear colour
// and opaque coverage alpha.
fn glass_behind(
    world_position: vec3<f32>,
    face_normal: vec3<f32>,
    normal: vec3<f32>,
    refraction: f32,
    viewport: vec4<f32>,
    pixel: vec2<f32>,
    surface_depth: f32,
) -> vec4<f32> {
    var seen = pixel;
    let amount = clamp(refraction, 0.0, 1.0);
    if amount > 0.0 {
        let view = normalize(world_position - frame.camera.xyz);
        let face = select(face_normal, -face_normal, dot(view, face_normal) > 0.0);
        let front = select(normal, -normal, dot(view, normal) > 0.0);
        let ior = 1.0 + 0.5 * amount;
        let entered = refract(view, front, 1.0 / ior);
        let exited = refract(entered, face, ior);
        let out_dir = select(entered, exited, dot(exited, exited) > 0.0);
        let lateral = entered * (GLASS_THICKNESS / max(-dot(entered, face), 0.25))
            - view * (GLASS_THICKNESS / max(-dot(view, face), 0.25));
        let straight_z = textureLoad(scene_depth, vec2<i32>(pixel), 0);
        let straight_empty = depth_empty(straight_z);
        let straight_world = point_at(pixel, straight_z, viewport);
        let behind_dist = select(
            min(distance(straight_world, world_position), GLASS_REFRACTION_DEPTH),
            GLASS_REFRACTION_DEPTH,
            straight_empty,
        );
        let at = target_pixel(world_position + lateral + out_dir * behind_dist, viewport);
        var offset = at.xy - pixel;
        let limit = GLASS_REFRACTION_LIMIT * min(viewport.z, viewport.w);
        offset = offset * min(1.0, limit / max(length(offset), 1e-4));
        let shifted = clamp(pixel + offset, viewport.xy + 0.5, viewport.xy + viewport.zw - 0.5);
        if at.w > 0.0 && glass_shift_safe(shifted, viewport, surface_depth, straight_empty) {
            seen = shifted;
        }
    }
    return textureSampleLevel(scene_color, scene_sampler,
        seen / vec2<f32>(textureDimensions(scene_color)), 0.0);
}

// Straight shaded glass colour composited over premultiplied refracted scene
// `behind`, matching `water_over_scene`: covers where the opaque copy covers
// and blends over the background where it does not.
fn glass_over_scene(color: vec4<f32>, behind: vec4<f32>) -> vec4<f32> {
    let covered = behind.a;
    let alpha = color.a + (1.0 - color.a) * covered;
    let rgb = (color.rgb * color.a + (1.0 - color.a) * behind.rgb) / max(alpha, 1e-4);
    return vec4<f32>(rgb, alpha);
}
#endif
#endif
