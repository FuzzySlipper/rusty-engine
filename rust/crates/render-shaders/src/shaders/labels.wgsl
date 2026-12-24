// Billboard labels: one screen-space quad per label, placed in NDC
// on the CPU, over the view's finished picture. A label in the world stands in
// the view's volumetric fog at its anchor's distance; one of the screen, with
// a distance of 0, in none.

#import rusty::depth::depth_behind
#import rusty::view::frame
#import rusty::finish::finish_linear
#import rusty::fog_reach::fog_along
#import rusty::distance_fog::{fog_color, hidden_along}

struct LabelInstance {
    // Left, top, right, bottom in NDC.
    @location(0) rect: vec4<f32>,
    // Anchor pixel x, y, anchor depth, and 1 to hide the label when the scene
    // covers its anchor (`Occluded`).
    @location(1) anchor: vec4<f32>,
    // The view's area in the target: x, y, width, height.
    @location(2) area: vec4<f32>,
    // x: the anchor's distance in the fog, metres, or 0 for no fog; y: 1 when
    // auto exposure scales the exposure; z: the most the target holds.
    @location(3) fog: vec4<f32>,
}

struct LabelVarying {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    // The label's rect in target pixels: left, top, right, bottom.
    @location(1) @interpolate(flat) rect: vec4<f32>,
    @location(2) @interpolate(flat) area: vec4<f32>,
    @location(3) @interpolate(flat) fog: vec4<f32>,
}

@group(1) @binding(0) var label_image: texture_2d<f32>;
@group(1) @binding(1) var label_sampler: sampler;
#ifdef ONE_SAMPLE
@group(2) @binding(0) var scene_depth: texture_depth_2d;
#else
@group(2) @binding(0) var scene_depth: texture_depth_multisampled_2d;
#endif
// Auto exposure's adapted value (1×1).
@group(2) @binding(1) var adapted: texture_2d<f32>;

fn scene_samples() -> u32 {
#ifdef ONE_SAMPLE
    return 1u;
#else
    return textureNumSamples(scene_depth);
#endif
}

// The image is single-sample; the scene's depth has 1, 2 or 4 samples a pixel at the standard positions. A label covers the samples
// of its pixel that its rect holds (and, depth-tested, that it is no
// farther than the scene at), as a quad rasterized at those samples and
// resolved would.
fn sample_position(index: u32, samples: u32) -> vec2<f32> {
    if samples == 1u {
        return vec2<f32>(0.5, 0.5);
    }
    if samples == 2u {
        return select(vec2<f32>(0.25, 0.25), vec2<f32>(0.75, 0.75), index == 0u);
    }
    switch index {
        case 0u: { return vec2<f32>(0.375, 0.125); }
        case 1u: { return vec2<f32>(0.875, 0.375); }
        case 2u: { return vec2<f32>(0.125, 0.625); }
        default: { return vec2<f32>(0.625, 0.875); }
    }
}

@vertex
fn vs_label(@builtin(vertex_index) index: u32, instance: LabelInstance) -> LabelVarying {
    let corner = vec2<f32>(f32(index & 1u), f32(index >> 1u));
    let size = vec2<f32>(textureDimensions(scene_depth));
    var out: LabelVarying;
    // Left and top are whole pixels; the quad reaches a pixel past the
    // right and bottom so partly covered pixels there are shaded.
    let pixels = vec4<f32>(
        (instance.rect.x + 1.0) * 0.5 * size.x,
        (1.0 - instance.rect.y) * 0.5 * size.y,
        (instance.rect.z + 1.0) * 0.5 * size.x,
        (1.0 - instance.rect.w) * 0.5 * size.y,
    );
    out.rect = pixels;
    out.area = instance.area;
    out.fog = instance.fog;
    let reach = vec2<f32>(pixels.z + 1.0, pixels.w + 1.0);
    let extent = max(pixels.zw - pixels.xy, vec2<f32>(1e-6));
    out.uv = corner * (reach - pixels.xy) / extent;
    let at = mix(pixels.xy, reach, corner);
    out.position = vec4<f32>(
        at.x / size.x * 2.0 - 1.0,
        1.0 - at.y / size.y * 2.0,
        clamp(instance.anchor.z, 0.0, 1.0),
        1.0,
    );
    if instance.anchor.w > 0.5 {
        let target_size = vec2<i32>(size);
        let pixel = vec2<i32>(floor(instance.anchor.xy));
        if all(pixel >= vec2<i32>(0)) && all(pixel < target_size)
            && depth_behind(instance.anchor.z, textureLoad(scene_depth, pixel, 0)) {
            // Outside the planes: the whole quad clips away.
            out.position = vec4<f32>(0.0, 0.0, -1.0, 1.0);
        }
    }
    return out;
}

// The share of the pixel's samples the label covers.
fn coverage(in: LabelVarying, depth_tested: bool) -> f32 {
    let pixel = floor(in.position.xy);
    let samples = scene_samples();
    var covered = 0u;
    for (var index = 0u; index < samples; index = index + 1u) {
        let at = pixel + sample_position(index, samples);
        var inside = all(at >= in.rect.xy) && all(at < in.rect.zw);
        if inside && depth_tested {
            inside = !depth_behind(in.position.z, textureLoad(scene_depth, vec2<i32>(pixel), index));
        }
        covered = covered + u32(inside);
    }
    return f32(covered) / f32(samples);
}

// A label's colour, of the finished picture, behind the fog in front of its
// anchor.
fn fogged_label(color: vec3<f32>, in: LabelVarying) -> vec3<f32> {
    if in.fog.x <= 0.0 {
        return color;
    }
    let uv = (in.position.xy - in.area.xy) / in.area.zw;
    let near = volumetric_label(color, in, uv);
    if frame.modes.y == 0u {
        return near;
    }
    // The distance fog lies over the finished picture, and over the volumetric
    // fog, past which it begins.
    let ahead = frame.inv_view_proj * vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, in.position.z, 1.0);
    let ray = ahead.xyz / ahead.w - frame.camera.xyz;
    return mix(near, fog_color(ray), hidden_along(ray));
}

// What the volumetric fog hides of it shows that fog, finished as the picture's
// own light was.
fn volumetric_label(color: vec3<f32>, in: LabelVarying, uv: vec2<f32>) -> vec3<f32> {
    if frame.volumetric_fog.x <= 0.0 {
        return color;
    }
    let fog = fog_along(uv, in.fog.x, 0.0);
    let hidden = 1.0 - fog.a;
    if hidden <= 1e-4 {
        return color;
    }
    var light = fog.rgb / hidden;
    if in.fog.y > 0.5 {
        light *= textureLoad(adapted, vec2<u32>(0u), 0).r;
    }
    return mix(color, min(finish_linear(light, vec3<f32>(0.0)), vec3<f32>(in.fog.z)), hidden);
}

// The label's premultiplied colour over the samples it covers. A
// depth-tested label (`tested`) also covers only the samples it is no
// farther than the scene at (its quad is at its anchor's depth).
fn label_color(in: LabelVarying, tested: bool) -> vec4<f32> {
    let texel = textureSample(label_image, label_sampler, in.uv);
    return vec4<f32>(fogged_label(texel.rgb, in) * texel.a, texel.a) * coverage(in, tested);
}

@fragment
fn fs_label(in: LabelVarying) -> @location(0) vec4<f32> {
    return label_color(in, false);
}

@fragment
fn fs_label_tested(in: LabelVarying) -> @location(0) vec4<f32> {
    return label_color(in, true);
}

// Under a temporal stage's motion target (render-wgpu `motion.rs`): the
// label also marks the reactive mask by its opacity, as
// `rusty::types::REACTIVE_OVERLAY`, so the stage keeps none of its history
// there and it never smears with what moves behind it.
struct ReactiveLabel {
    @location(0) color: vec4<f32>,
    @location(1) mask: vec4<f32>,
}

const REACTIVE_OVERLAY: f32 = 1.0;

fn reactive(color: vec4<f32>) -> ReactiveLabel {
    return ReactiveLabel(color, vec4<f32>(0.0, 0.0, REACTIVE_OVERLAY, color.a));
}

@fragment
fn fs_label_reactive(in: LabelVarying) -> ReactiveLabel {
    return reactive(label_color(in, false));
}

@fragment
fn fs_label_tested_reactive(in: LabelVarying) -> ReactiveLabel {
    return reactive(label_color(in, true));
}
