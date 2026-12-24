// The finish pass: the view's world, drawn in linear HDR and premultiplied
// by its coverage, finished (`rusty::finish::finish_linear`, fog by the
// depth buffer's distance) and composited over the background the view drew
// first. A multisampled world's edges are finished sample by sample and
// then averaged, so a bright surface's edge resolves as its finished colour
// does.
// Blended surfaces take the fog of what lies behind them; over the
// background, where the depth buffer holds nothing, they are not fogged.
// With volumetric fog (`volumetric_fog.wgsl`), each surface is first seen
// through the fog in front of it: dimmed by its transmittance and lit by the
// light it scatters toward the camera, in linear light before exposure; the
// background is seen through the grid's whole depth.
// A backdrop (`Frame.backdrop`) is fogged at its world-equivalent distance.
// The analytic fog begins where the volumetric fog ends (`params.fog.w`), so
// a surface is never fogged by both.

#import rusty::depth::{DEPTH_FAR, depth_empty}
#import rusty::view::{frame, world_equivalent}
#import rusty::finish::finish_linear
#import rusty::types::NO_MOTION

struct FinishParams {
    // The view's viewport in target pixels: x, y, width, height.
    viewport: vec4<f32>,
    // x: the largest value the target holds (1 for a normalized target, so
    // each sample is clamped before the samples are averaged, as a
    // multisampled resolve of the target would); yz: the target's size.
    output: vec4<f32>,
    // x: bloom intensity (0 for none); y: 1 when auto exposure scales the
    // exposure; z: sun shafts' strength (0 for none); w: 1 when the view
    // drew powder smoke.
    post: vec4<f32>,
    // x: 1 when the view drew volumetric fog; y: the grid's reach in
    // metres; z: its depth in cells; w: where the analytic fog begins along
    // each ray, metres (the volumetric fog's reach, which replaces it
    // nearer; 0 from the eye).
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
// The view's volumetric fog: rgb the light scattered toward the camera, a
// the transmittance, by cell column and quadratic depth.
@group(1) @binding(9) var fog_grid: texture_3d<f32>;
@group(1) @binding(10) var fog_sampler: sampler;
// The view's powder smoke (`powder_view.wgsl`): what it covers, and x how far
// off it stands.
@group(1) @binding(11) var powder: texture_2d<f32>;
@group(1) @binding(12) var powder_distance: texture_2d<f32>;

const POWDER_NOWHERE: f32 = 60000.0;
// Any depth between the planes: the way through a pixel.
const POWDER_AHEAD: f32 = 0.001;

// The fog between the camera and `distance` metres along the pixel at
// `position`: scattered light and transmittance. Inside the first cell it
// grows from none. A surface reads the grid a cell nearer than itself,
// so a cell it cuts through, partly behind it (and lit there, past a wall's
// shadow), does not leak in as rings.
const SURFACE_BIAS: f32 = 1.0;

fn fog_at(position: vec4<f32>, distance: f32) -> vec4<f32> {
    let uv = (position.xy - params.viewport.xy) / params.viewport.zw;
    let slices = params.fog.z;
    var depth = sqrt(clamp(distance / params.fog.y, 0.0, 1.0)) * slices;
    if distance < params.fog.y {
        depth = max(depth - SURFACE_BIAS, 0.0);
    }
    let cell = textureSampleLevel(fog_grid, fog_sampler, vec3<f32>(uv, (max(depth, 1.0) - 0.5) / slices), 0.0);
    return mix(vec4<f32>(0.0, 0.0, 0.0, 1.0), cell, clamp(depth, 0.0, 1.0));
}

@vertex
fn vs_finish(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let xy = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u)) * 2.0 - 1.0;
    return vec4<f32>(xy, 0.0, 1.0);
}

// Linear light seen `ray` from the camera (zero: not fogged), through the
// fogs and finished.
fn seen_from(light: vec3<f32>, along: vec3<f32>, position: vec4<f32>, exposure: f32) -> vec3<f32> {
    var ray = along;
    if frame.backdrop.w > 0.0 {
        // A backdrop's distance in the world.
        ray = world_equivalent(ray) - world_equivalent(vec3<f32>(0.0));
    }
    let reach = length(ray);
    var linear = light;
    if params.fog.x > 0.5 && reach > 0.0 {
        let fog = fog_at(position, reach);
        linear = linear * fog.a + fog.rgb;
    }
    // The analytic fog takes the ray only past the volumetric fog's
    // reach: within it the volumetric fog stands in for it, never both.
    if params.fog.w > 0.0 && reach > 0.0 {
        ray = ray * (max(reach - params.fog.w, 0.0) / reach);
    }
    return min(finish_linear(linear * exposure, ray), vec3<f32>(params.output.x));
}

// The powder smoke over a pixel: how much of what is seen there it is, and
// how far off it stands.
fn powder_at(uv: vec2<f32>) -> vec2<f32> {
    if params.post.w < 0.5 {
        return vec2<f32>(0.0);
    }
    let size = vec2<f32>(textureDimensions(powder_distance));
    let far = textureLoad(powder_distance, vec2<i32>(min(uv * size, size - 1.0)), 0).x;
    // Where it stands nowhere there is its shade alone.
    let cover = textureSampleLevel(powder, bloom_sampler, uv, 0.0).a;
    return vec2<f32>(select(cover, 0.0, far >= POWDER_NOWHERE), far);
}

// One premultiplied sample at its depth, with the pixel's bloom and sun
// shafts added as light: finished and premultiplied again, that light over
// the background finished alone where the sample does not cover it.
fn finished(color: vec4<f32>, position: vec4<f32>, depth: f32, glow: vec3<f32>, exposure: f32) -> vec4<f32> {
    let ceiling = vec3<f32>(params.output.x);
    let volumetric = params.fog.x > 0.5;
    var result = vec4<f32>(0.0);
    if color.a > 0.0 {
        let fogged = frame.modes.y != 0u || volumetric;
        let uv = (position.xy - params.viewport.xy) / params.viewport.zw;
        let screen = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
        var ray = vec3<f32>(0.0);
        if !depth_empty(depth) && fogged {
            let world = frame.inv_view_proj * vec4<f32>(screen, depth, 1.0);
            ray = world.xyz / world.w - frame.camera.xyz;
        }
        let linear = color.rgb / color.a + glow;
        var rgb = seen_from(linear, ray, position, exposure);
        let smoke = powder_at(uv);
        if fogged && smoke.x > 0.0 {
            // What of the pixel is smoke is fogged at the smoke's distance.
            let ahead = frame.inv_view_proj * vec4<f32>(screen, POWDER_AHEAD, 1.0);
            let toward = normalize(ahead.xyz / ahead.w - frame.camera.xyz);
            let share = select(smoke.x, 1.0, depth_empty(depth));
            rgb = mix(rgb, seen_from(linear, toward * smoke.y, position, exposure), share);
        }
        result = vec4<f32>(rgb * color.a, color.a);
    }
    if (params.post.x > 0.0 || params.post.z > 0.0 || volumetric) && color.a < 1.0 {
        // Over the background: the added light, and the fog's whole depth,
        // which hides the background by its opacity.
        var light = glow;
        var opacity = 0.0;
        if volumetric {
            let fog = fog_at(position, params.fog.y);
            light += fog.rgb;
            opacity = 1.0 - fog.a;
        }
        let uncovered = 1.0 - color.a;
        result += vec4<f32>(min(finish_linear(light * exposure, vec3<f32>(0.0)), ceiling) * uncovered, opacity * uncovered);
    }
    return result;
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

@fragment
fn fs_finish_multisampled(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let pixel = vec2<u32>(position.xy);
    let glow = glow_at(position);
    let exposure = adapted_exposure();
    let samples = textureNumSamples(scene_multisampled);
    // Inside a surface every sample has its colour (and, under fog, nearly
    // its depth): one finish serves them all. Edges finish each sample.
    let fogged = frame.modes.y != 0u || params.fog.x > 0.5;
    let first = textureLoad(scene_multisampled, pixel, 0);
    let first_depth = textureLoad(scene_depth_multisampled, pixel, 0);
    var alike = true;
    for (var sample = 1u; sample < samples; sample = sample + 1u) {
        alike = alike && all(textureLoad(scene_multisampled, pixel, i32(sample)) == first);
        if fogged {
            let depth = textureLoad(scene_depth_multisampled, pixel, i32(sample));
            alike = alike && abs(depth - first_depth) <= SAME_DEPTH;
        }
    }
    var result: vec4<f32>;
    if alike {
        result = finished(first, position, first_depth, glow, exposure);
    } else {
        var sum = vec4<f32>(0.0);
        for (var sample = 0u; sample < samples; sample = sample + 1u) {
            let color = textureLoad(scene_multisampled, pixel, i32(sample));
            let depth = textureLoad(scene_depth_multisampled, pixel, i32(sample));
            sum += finished(color, position, depth, glow, exposure);
        }
        result = sum / f32(samples);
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
