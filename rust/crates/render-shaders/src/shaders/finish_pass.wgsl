// The finish pass: the view's world, drawn in linear HDR and premultiplied
// by its coverage, finished (`rusty::finish::finish_linear`, fog by the
// depth buffer's distance) and composited over the background the view drew
// first. A multisampled world's edges are finished sample by sample and
// then averaged, so a bright surface's edge resolves as its finished colour
// does.
// The analytic fog of a pixel is that of its depth, which is the solid scene's.
// In a view with that fog, what blends leaves its light, its cover and what the
// fog in front of it hides of both (`rusty::distance_fog` `Apart`), and
// `fs_finish_apart` fogs it by those, and what is behind it by the depth.
// With volumetric fog (`volumetric_fog.wgsl`) the world comes here with that
// fog in it (`fog_pass.wgsl`, `rusty::fog_reach`), in linear light before
// exposure, covering the background by its opacity.
// A backdrop (`Frame.backdrop`) is fogged at its world-equivalent distance.
// The analytic fog begins where the volumetric fog ends (`params.fog.w`), so
// a surface is never fogged by both. The fog lying on the land is laid over
// both, and over the background too (`under_ground_fog`).

#import rusty::depth::{DEPTH_FAR, depth_empty}
#import rusty::view::{frame, world_equivalent}
#import rusty::finish::{finish_linear, toned}
#import rusty::distance_fog::{fog_color, visibility}
#import rusty::land_weather::ground_fog_left
#import rusty::eye_water::in_eye_water
#import rusty::types::NO_MOTION

struct FinishParams {
    // The view's viewport in target pixels: x, y, width, height.
    viewport: vec4<f32>,
    // x: the largest value the target holds (1 for a normalized target, so
    // each sample is clamped before the samples are averaged, as a
    // multisampled resolve of the target would); yz: the target's size.
    output: vec4<f32>,
    // x: bloom intensity (0 for none); y: 1 when auto exposure scales the
    // exposure; z: sun shafts' strength (0 for none).
    post: vec4<f32>,
    // x: 1 when the view drew volumetric fog; y: pixels of what the blended
    // draws left to one of the target; w: where the analytic fog
    // begins along each ray, metres (the volumetric fog's reach, which
    // replaces it nearer; 0 from the eye).
    fog: vec4<f32>,
};

@group(1) @binding(0) var<uniform> params: FinishParams;
@group(1) @binding(1) var scene: texture_2d<f32>;
@group(1) @binding(2) var scene_depth: texture_depth_2d;
@group(1) @binding(3) var scene_depth_multisampled: texture_depth_multisampled_2d;
@group(1) @binding(4) var scene_multisampled: texture_multisampled_2d<f32>;
// The view's bloom (`post.wgsl`), at half its viewport's resolution, and
// its sampler.
@group(1) @binding(5) var bloom: texture_2d<f32>;
@group(1) @binding(6) var bloom_sampler: sampler;
// Auto exposure's adapted value (1×1).
@group(1) @binding(7) var adapted: texture_2d<f32>;
// The view's sun shafts (`post.wgsl`), at half its viewport's resolution.
@group(1) @binding(8) var shafts: texture_2d<f32>;

// What the view's blended draws left (`rusty::distance_fog` `Apart`).
@group(2) @binding(0) var blended_light: texture_2d<f32>;
@group(2) @binding(1) var blended_hidden: texture_2d<f32>;
@group(2) @binding(2) var blended_covers: texture_2d<f32>;
@group(2) @binding(3) var blended_light_multisampled: texture_multisampled_2d<f32>;
@group(2) @binding(4) var blended_hidden_multisampled: texture_multisampled_2d<f32>;
@group(2) @binding(5) var blended_covers_multisampled: texture_multisampled_2d<f32>;

// Any depth between the planes: the way through a pixel.
const AHEAD: f32 = 0.001;

@vertex
fn vs_finish(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let xy = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u)) * 2.0 - 1.0;
    return vec4<f32>(xy, 0.0, 1.0);
}

// A backdrop's way in the world.
fn world_ray(along: vec3<f32>) -> vec3<f32> {
    if frame.backdrop.w > 0.0 {
        return world_equivalent(along) - world_equivalent(vec3<f32>(0.0));
    }
    return along;
}

// A ray this long goes on past everything.
const ENDLESS: f32 = 1e6;

// How much the fog on the land leaves of what stands at `depth` in the pixel,
// or of the background behind it all.
fn left_by_ground_fog(position: vec4<f32>, depth: f32) -> f32 {
    if frame.modes.y == 0u || in_eye_water((position.xy - params.viewport.xy) / params.viewport.zw) {
        return 1.0;
    }
    if depth_empty(depth) {
        return ground_fog_left(normalize(way_to(position, AHEAD)) * ENDLESS);
    }
    return ground_fog_left(world_ray(way_to(position, depth)));
}

// A finished and premultiplied pixel with that fog over it.
fn under_ground_fog(seen: vec4<f32>, position: vec4<f32>, left: f32) -> vec4<f32> {
    if left >= 1.0 {
        return seen;
    }
    return mix(vec4<f32>(fog_color(way_to(position, AHEAD)), 1.0), seen, left);
}

// What of the way `along` from the camera the analytic fog takes: past the
// volumetric fog's reach, within which that stands in for it, never both.
fn fogged_ray(along: vec3<f32>) -> vec3<f32> {
    var ray = world_ray(along);
    let reach = length(ray);
    if params.fog.w > 0.0 && reach > 0.0 {
        ray = ray * (max(reach - params.fog.w, 0.0) / reach);
    }
    return ray;
}

// A premultiplied colour and the glow over it, seen `along` from the camera
// (zero: not fogged): through the analytic fog and finished, premultiplied.
fn seen_from(color: vec4<f32>, glow: vec3<f32>, along: vec3<f32>, exposure: f32) -> vec3<f32> {
    let ceiling = vec3<f32>(params.output.x);
    let ray = fogged_ray(along);
    if params.fog.x > 0.5 && all(ray == vec3<f32>(0.0)) {
        // With volumetric fog, what covers part of the background is mostly
        // light in the air: finished as light over a dark background, it
        // meets the fog over a dark surface beside it.
        return min(finish_linear((color.rgb + glow) * exposure, ray), ceiling);
    }
    let linear = color.rgb / color.a + glow;
    var seen = min(finish_linear(linear * exposure, ray), ceiling) * color.a;
    if glows() && color.a < 1.0 {
        seen += glow_alone(glow, exposure) * (1.0 - color.a);
    }
    return seen;
}

fn glows() -> bool {
    return params.post.x > 0.0 || params.post.z > 0.0;
}

// The added light over the background.
fn glow_alone(glow: vec3<f32>, exposure: f32) -> vec3<f32> {
    return min(finish_linear(glow * exposure, vec3<f32>(0.0)), vec3<f32>(params.output.x));
}

// One premultiplied sample at its depth, with the pixel's bloom and sun
// shafts added as light: finished and premultiplied again, that light over
// the background finished alone where the sample does not cover it.
fn finished(color: vec4<f32>, position: vec4<f32>, depth: f32, glow: vec3<f32>, exposure: f32) -> vec4<f32> {
    let left = left_by_ground_fog(position, depth);
    if color.a <= 0.0 {
        var alone = vec3<f32>(0.0);
        if glows() {
            alone = glow_alone(glow, exposure);
        }
        return under_ground_fog(vec4<f32>(alone, 0.0), position, left);
    }
    var ray = vec3<f32>(0.0);
    if !depth_empty(depth) && frame.modes.y != 0u {
        ray = air_to(position, depth);
    }
    return under_ground_fog(vec4<f32>(seen_from(color, glow, ray, exposure), color.a), position, left);
}

// From the camera to what stands at `depth` in the pixel.
fn way_to(position: vec4<f32>, depth: f32) -> vec3<f32> {
    let uv = (position.xy - params.viewport.xy) / params.viewport.zw;
    let world = frame.inv_view_proj * vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, depth, 1.0);
    return world.xyz / world.w - frame.camera.xyz;
}

// The same through the air: none where the eye looks from inside the water of a
// place.
fn air_to(position: vec4<f32>, depth: f32) -> vec3<f32> {
    if in_eye_water((position.xy - params.viewport.xy) / params.viewport.zw) {
        return vec3<f32>(0.0);
    }
    return way_to(position, depth);
}

// Shares this unlike come of the targets' precision (six bits a channel, five
// for blue), not of the fog.
const LIKE_SHARES: f32 = 0.02;

fn shown(light: vec3<f32>, exposure: f32) -> vec3<f32> {
    return min(toned(light * exposure), vec3<f32>(params.output.x));
}

// The same sample where something that blends lies over it, whose `light` and
// `hidden` (`rusty::distance_fog` `Apart`) are what the fog leaves to it: the
// rest of the sample's light is of what stands at its depth, and takes the fog
// there. Each is finished by what it adds to the other, so that together, in no
// fog, they are the sample finished as one.
fn finished_apart(
    color: vec4<f32>, position: vec4<f32>, depth: f32, glow: vec3<f32>, exposure: f32, light: vec4<f32>, hidden: vec4<f32>,
) -> vec4<f32> {
    let drawn = dot(light.rgb, vec3<f32>(1.0));
    if color.a <= 0.0 || (light.a <= 0.0 && drawn <= 0.0) {
        return finished(color, position, depth, glow, exposure);
    }
    var behind = 0.0;
    if !depth_empty(depth) {
        let ray = fogged_ray(air_to(position, depth));
        behind = select(1.0 - visibility(ray), 0.0, all(ray == vec3<f32>(0.0)));
    }
    let out_of_ground_fog = left_by_ground_fog(position, depth);
    behind = 1.0 - (1.0 - behind) * out_of_ground_fog;
    // As `seen_from` finishes the light of what volumetric fog covers.
    let cover = select(color.a, 1.0, params.fog.x > 0.5 && depth_empty(depth));
    let rest = max(color.rgb - light.rgb, vec3<f32>(0.0));
    let clear = clamp(1.0 - dot(hidden.rgb, vec3<f32>(1.0)) / max(drawn, 1e-6), 0.0, 1.0);
    // What is behind takes room in the tone curve from the light over it as far
    // as the fog shows it: none where the fog hides it, and all of it where the
    // two stand in the same fog, which so lies over them finished as one.
    let beyond = rest * min((1.0 - behind) / max(clear, 1e-6), 1.0);
    let under = shown(beyond / cover + glow, exposure);
    var own = (shown((beyond + light.rgb) / cover + glow, exposure) - under) * clear;
    // Colours that the fog hides unlike shares of: what is left of them is of
    // another colour than all of it was.
    let left = max(light.rgb - hidden.rgb, vec3<f32>(0.0));
    if any(abs(left - light.rgb * clear) > vec3<f32>(LIKE_SHARES * drawn)) {
        own += shown((beyond + left) / cover + glow, exposure) - shown((beyond + light.rgb * clear) / cover + glow, exposure);
    }
    let others = shown(rest / cover + glow, exposure);
    var seen = max(others * (1.0 - behind) + own, vec3<f32>(0.0)) * cover;
    // The fog that lies before what covers, and before the rest.
    let hides = min(hidden.a, light.a) + max(color.a - light.a, 0.0) * behind;
    seen += fog_color(way_to(position, AHEAD)) * hides;
    if cover < 1.0 && glows() {
        seen += glow_alone(glow, exposure) * (1.0 - cover);
    }
    // And what no draw covers.
    let open = (1.0 - color.a) * (1.0 - out_of_ground_fog);
    seen += fog_color(way_to(position, AHEAD)) * open;
    return vec4<f32>(seen, color.a + open);
}

// The pixel's added light: its bloom and its sun shafts in the sun's
// colour (zero without either), from the view's own targets, which span its
// viewport.
fn glow_at(position: vec4<f32>) -> vec3<f32> {
    let uv = (position.xy - params.viewport.xy) / params.viewport.zw;
    var glow = vec3<f32>(0.0);
    if params.post.x > 0.0 {
        glow = textureSampleLevel(bloom, bloom_sampler, uv, 0.0).rgb * params.post.x;
    }
    if params.post.z > 0.0 {
        let rays = textureSampleLevel(shafts, bloom_sampler, uv, 0.0).r;
        glow += frame.sun_color.rgb * min(frame.sun_color.w, 1.0) * rays * params.post.z;
    }
    return glow;
}

// The exposure scale auto exposure has adapted to (1 without it).
fn adapted_exposure() -> f32 {
    if params.post.y > 0.5 {
        return textureLoad(adapted, vec2<u32>(0u), 0).r;
    }
    return 1.0;
}

@fragment
fn fs_finish(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let pixel = vec2<u32>(position.xy);
    let color = textureLoad(scene, pixel, 0);
    let glow = glow_at(position);
    let result = finished(color, position, textureLoad(scene_depth, pixel, 0), glow, adapted_exposure());
    if result.a <= 0.0 && all(result.rgb <= vec3<f32>(0.0)) {
        discard;
    }
    return result;
}

// Depths of one pixel's samples this close lie on one surface: their fog
// differs by a fraction of a pixel's.
const SAME_DEPTH: f32 = 1e-5;

// Inside a surface every sample has its colour (and, under analytic fog,
// nearly its depth): one finish serves them all. Edges finish each sample.
fn alike(pixel: vec2<u32>) -> bool {
    let samples = textureNumSamples(scene_multisampled);
    let fogged = frame.modes.y != 0u;
    let first = textureLoad(scene_multisampled, pixel, 0);
    let first_depth = textureLoad(scene_depth_multisampled, pixel, 0);
    var same = true;
    for (var sample = 1u; sample < samples; sample = sample + 1u) {
        same = same && all(textureLoad(scene_multisampled, pixel, i32(sample)) == first);
        if fogged {
            let depth = textureLoad(scene_depth_multisampled, pixel, i32(sample));
            same = same && abs(depth - first_depth) <= SAME_DEPTH;
        }
    }
    return same;
}

// A pixel of a multisampled view: finished once where its samples are alike.
fn finished_samples(pixel: vec2<u32>, position: vec4<f32>, glow: vec3<f32>, exposure: f32) -> vec4<f32> {
    let samples = textureNumSamples(scene_multisampled);
    if alike(pixel) {
        let first = textureLoad(scene_multisampled, pixel, 0);
        return finished(first, position, textureLoad(scene_depth_multisampled, pixel, 0), glow, exposure);
    }
    var sum = vec4<f32>(0.0);
    for (var sample = 0u; sample < samples; sample = sample + 1u) {
        let color = textureLoad(scene_multisampled, pixel, i32(sample));
        let depth = textureLoad(scene_depth_multisampled, pixel, i32(sample));
        sum += finished(color, position, depth, glow, exposure);
    }
    return sum / f32(samples);
}

@fragment
fn fs_finish_multisampled(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let result = finished_samples(vec2<u32>(position.xy), position, glow_at(position), adapted_exposure());
    if result.a <= 0.0 && all(result.rgb <= vec3<f32>(0.0)) {
        discard;
    }
    return result;
}

// The finish of a view whose blended draws left what they are fogged by. Most
// of a view's pixels have none of it: those are known by the light alone and
// finished as in any view, without reading the rest.
@fragment
fn fs_finish_apart(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let pixel = vec2<u32>(position.xy);
    // Ray Reconstruction's picture is larger than what the view drew.
    let at = vec2<u32>(position.xy * params.fog.y);
    let color = textureLoad(scene, pixel, 0);
    let depth = textureLoad(scene_depth, pixel, 0);
    let glow = glow_at(position);
    let exposure = adapted_exposure();
    let covers = textureLoad(blended_covers, at, 0).xy;
    let light = vec4<f32>(textureLoad(blended_light, at, 0).rgb, covers.x);
    var result: vec4<f32>;
    if all(light == vec4<f32>(0.0)) {
        result = finished(color, position, depth, glow, exposure);
    } else {
        let hidden = vec4<f32>(textureLoad(blended_hidden, at, 0).rgb, covers.y);
        result = finished_apart(color, position, depth, glow, exposure, light, hidden);
    }
    if result.a <= 0.0 && all(result.rgb <= vec3<f32>(0.0)) {
        discard;
    }
    return result;
}

fn hidden_multisampled(pixel: vec2<u32>, sample: i32) -> vec4<f32> {
    return vec4<f32>(
        textureLoad(blended_hidden_multisampled, pixel, sample).rgb,
        textureLoad(blended_covers_multisampled, pixel, sample).y);
}

fn light_multisampled(pixel: vec2<u32>, sample: i32) -> vec4<f32> {
    return vec4<f32>(
        textureLoad(blended_light_multisampled, pixel, sample).rgb,
        textureLoad(blended_covers_multisampled, pixel, sample).x);
}

// Whether what blends left nothing in any of the pixel's samples.
fn nothing_blended(pixel: vec2<u32>) -> bool {
    var nothing = true;
    for (var sample = 0; sample < i32(textureNumSamples(blended_light_multisampled)); sample++) {
        nothing = nothing && all(light_multisampled(pixel, sample) == vec4<f32>(0.0));
    }
    return nothing;
}

// `alike`, in what the blended draws left as well: the edge of black glass
// before a black wall is in that alone.
fn alike_apart(pixel: vec2<u32>) -> bool {
    if !alike(pixel) {
        return false;
    }
    let light = light_multisampled(pixel, 0);
    let hidden = hidden_multisampled(pixel, 0);
    var same = true;
    for (var sample = 1; sample < i32(textureNumSamples(scene_multisampled)); sample++) {
        same = same && all(light_multisampled(pixel, sample) == light)
            && all(hidden_multisampled(pixel, sample) == hidden);
    }
    return same;
}

@fragment
fn fs_finish_apart_multisampled(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let pixel = vec2<u32>(position.xy);
    let glow = glow_at(position);
    let exposure = adapted_exposure();
    var result: vec4<f32>;
    if nothing_blended(pixel) {
        result = finished_samples(pixel, position, glow, exposure);
    } else {
        // As many samples as differ, as `finished_samples`.
        var finishes = textureNumSamples(scene_multisampled);
        if alike_apart(pixel) {
            finishes = 1u;
        }
        var sum = vec4<f32>(0.0);
        for (var index = 0u; index < finishes; index++) {
            let sample = i32(index);
            sum += finished_apart(
                textureLoad(scene_multisampled, pixel, sample), position, textureLoad(scene_depth_multisampled, pixel, sample),
                glow, exposure, light_multisampled(pixel, sample), hidden_multisampled(pixel, sample));
        }
        result = sum / f32(finishes);
    }
    if result.a <= 0.0 && all(result.rgb <= vec3<f32>(0.0)) {
        discard;
    }
    return result;
}

// Clearing a viewport of the HDR target: transparent, at the far plane.
@vertex
fn vs_clear(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let xy = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u)) * 2.0 - 1.0;
    return vec4<f32>(xy, DEPTH_FAR, 1.0);
}

@fragment
fn fs_clear() -> @location(0) vec4<f32> {
    return vec4<f32>(0.0);
}

// The same over a world target with its motion target (render-wgpu
// `motion.rs`): no motion of its own, as the world pass clears it.
struct ClearedMotion {
    @location(0) color: vec4<f32>,
    @location(1) motion: vec4<f32>,
};

@fragment
fn fs_clear_motion() -> ClearedMotion {
    return ClearedMotion(vec4<f32>(0.0), vec4<f32>(NO_MOTION, NO_MOTION, 0.0, 0.0));
}

// The same with the guide targets after the motion, cleared to nothing as
// the world pass clears them.
struct ClearedGuides {
    @location(0) color: vec4<f32>,
    @location(1) motion: vec4<f32>,
    @location(2) diffuse_albedo: vec4<f32>,
    @location(3) specular_albedo: vec4<f32>,
    @location(4) normal_roughness: vec4<f32>,
};

@fragment
fn fs_clear_guides() -> ClearedGuides {
    return ClearedGuides(
        vec4<f32>(0.0),
        vec4<f32>(NO_MOTION, NO_MOTION, 0.0, 0.0),
        vec4<f32>(0.0),
        vec4<f32>(0.0),
        vec4<f32>(0.0),
    );
}
