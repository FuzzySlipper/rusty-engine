// The temporal upscale stage, TAAU (render-wgpu `upscale.rs`): each output
// pixel gathers the jittered frames the primary views drew at render
// resolution into a history kept at output resolution.
//
// Per output pixel, `fs_resolve`:
// - reconstructs this frame's colour from the 3×3 render pixels around it,
//   each weighted by how near its jittered sample stands to the pixel's
//   centre, and takes their colour box (`gather`);
// - follows the motion back to where the pixel stood in the previous frame:
//   its own motion, unless one of those 3×3 shows a nearer surface (so a
//   moving edge carries its own motion over the background it uncovers; the
//   viewmodel, drawn against a depth of its own, is nearest of all) or
//   something that blends over the same surface, which has no depth of its
//   own to say it is nearer: a bubble's thin rim, a spark (`leads`);
// - samples the history there (a sharp bicubic), and clips it towards the
//   mean to the neighbourhood's colour box in YCoCg, so what the history
//   holds that this frame no longer shows does not linger;
// - drops the history where what it shows now was hidden then: behind a wall
//   until a hole opened in it, or behind whatever moved off. The surface
//   stood deeper in the previous frame than anything that frame saw around
//   there (`seen`);
// - blends the two by how much history the pixel has gathered and how well
//   this frame sampled it, keeping fewer frames while it moves and fewest
//   where it lands between the history's texels (each such resampling
//   softens it, which swaying grass and leaves pile up frame after frame),
//   taking at least the reactive mask's share of
//   this frame (`rusty::motion`: water's ripples and reflections, labels
//   and overlay lines), and half where a pixel has no motion of its own
//   (`rusty::types::NO_MOTION`). Such pixels keep that little history: they
//   cannot ghost far. Where the mask says the pixel was drawn without the
//   jitter (labels, overlay lines), this frame's colour is the picture
//   where it stands.
//
// Where the output has at least twice the picture's pixels, several of its
// pixels stand over one 3×3: `fs_gather` then gathers it once a render pixel,
// in a pass of its own, and `fs_resolve_gathered` reads that. It weighs only
// the 2×2 render pixels nearest: any other stands at least 1.4 output pixels
// off and has 1/600 of a near one's weight.
//
// Colour works in the finished picture's linear values (it was already tone
// mapped by the finish pass), averaged as a multisample resolve averages
// them. The history's alpha is how many frames' worth of samples it holds.
// `fs_sharpen` then lightly sharpens the history into the output, limited
// by each pixel's neighbours so it never rings.

#import rusty::depth::{DEPTH_NEAR, depth_empty, depth_farther}
#import rusty::types::{NO_MOTION_AT_LEAST, REACTIVE_JITTERED}

struct Params {
    // xy: the render resolution; zw: the output resolution, in pixels.
    sizes: vec4<f32>,
    // xy: this frame's jitter in render pixels, x right and y down; z: 1
    // when the history no longer holds; w: the sharpening, 0 to 1.
    frame: vec4<f32>,
};

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var picture: texture_2d<f32>;
@group(0) @binding(2) var picture_depth: texture_depth_2d;
@group(0) @binding(3) var motion: texture_2d<f32>;
@group(0) @binding(4) var history: texture_2d<f32>;
@group(0) @binding(5) var history_sampler: sampler;
// The viewmodel passes' own depth (far where they drew nothing): the world's
// depth survives them in `picture_depth`.
@group(0) @binding(6) var viewmodel_depth: texture_depth_2d;
// The deepest the previous frame saw within the render pixels around each
// output pixel, as `rusty::motion::surface_motion_output` measures nearness:
// the depth, and more than the near plane's on the viewmodel.
@group(0) @binding(7) var seen: texture_2d<f32>;
// What `fs_gather` wrote (`Gathered`).
@group(1) @binding(0) var gathered_middle: texture_2d<f32>;
@group(1) @binding(1) var gathered_reach: texture_2d<f32>;
@group(1) @binding(2) var gathered_motion: texture_2d<f32>;

// The most frames' worth of samples the history holds: its share of a still
// pixel is at least 1 - 1/16.
const HISTORY_FRAMES: f32 = 16.0;
// While the pixel moves, fewer: each frame's resampling of the history
// softens it a little.
const MOVING_HISTORY_FRAMES: f32 = 8.0;
// Output pixels of motion at which the history holds its moving frames.
const MOVING_PIXELS: f32 = 4.0;
// While it moves and lands halfway between the history's texels, fewer
// still.
const BETWEEN_HISTORY_FRAMES: f32 = 4.0;
// Output pixels of motion from which landing between texels counts: below
// it the pixel holds still, and its history lands on its texel.
const LANDING_PIXELS: f32 = 0.05;
// The history's bicubic (Keys): sharper than Catmull-Rom's -0.5, so the
// resampling each moving frame softens the history less; the clip box
// bounds its overshoot.
const HISTORY_CUBIC: f32 = -0.75;
// This frame's least share of a pixel with no motion of its own.
const NO_MOTION_SHARE: f32 = 0.5;
// How far the clip box reaches beyond the neighbourhood's mean, in its
// standard deviations.
const BOX_DEVIATIONS: f32 = 1.25;
// How much less near than all that was seen a surface must have stood to
// count as hidden: its share of the distance, above the rounding of both.
const HIDDEN: f32 = 0.01;
// How much less far a neighbour must stand to be another surface before the
// pixel's own, as a share of the distance.
const BEFORE: f32 = 0.05;

struct FullscreenOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_fullscreen(@builtin(vertex_index) index: u32) -> FullscreenOut {
    let xy = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u)) * 2.0 - 1.0;
    var out: FullscreenOut;
    out.clip = vec4<f32>(xy, 1.0, 1.0);
    out.uv = vec2<f32>(xy.x * 0.5 + 0.5, 0.5 - xy.y * 0.5);
    return out;
}

fn ycocg(rgb: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        0.25 * rgb.r + 0.5 * rgb.g + 0.25 * rgb.b,
        0.5 * rgb.r - 0.5 * rgb.b,
        -0.25 * rgb.r + 0.5 * rgb.g - 0.25 * rgb.b,
    );
}

fn rgb_of(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(c.x + c.y - c.z, c.x + c.z, c.x - c.y - c.z);
}

// The Keys cubic's weight at `distance` texels (below 2) from the sample.
fn cubic(distance: vec2<f32>) -> vec2<f32> {
    let a = HISTORY_CUBIC;
    let d = distance;
    let near = ((a + 2.0) * d - (a + 3.0)) * d * d + 1.0;
    let far = ((a * d - 5.0 * a) * d + 8.0 * a) * d - 4.0 * a;
    return select(far, near, d <= vec2<f32>(1.0));
}

// The history at `uv`, bicubic through five bilinear taps (the four corner
// taps' weights are small and left out).
fn history_at(uv: vec2<f32>) -> vec4<f32> {
    let size = params.sizes.zw;
    let position = uv * size;
    let centre = floor(position - 0.5) + 0.5;
    let f = position - centre;
    let w0 = cubic(1.0 + f);
    let w1 = cubic(f);
    let w2 = cubic(1.0 - f);
    let w3 = cubic(2.0 - f);
    let w12 = w1 + w2;
    let at12 = (centre + w2 / w12) / size;
    let at0 = (centre - 1.0) / size;
    let at3 = (centre + 2.0) / size;
    let sum = textureSampleLevel(history, history_sampler, vec2<f32>(at12.x, at0.y), 0.0) * (w12.x * w0.y)
        + textureSampleLevel(history, history_sampler, vec2<f32>(at0.x, at12.y), 0.0) * (w0.x * w12.y)
        + textureSampleLevel(history, history_sampler, at12, 0.0) * (w12.x * w12.y)
        + textureSampleLevel(history, history_sampler, vec2<f32>(at3.x, at12.y), 0.0) * (w3.x * w12.y)
        + textureSampleLevel(history, history_sampler, vec2<f32>(at12.x, at3.y), 0.0) * (w12.x * w3.y);
    let total = w12.x * w0.y + w0.x * w12.y + w12.x * w12.y + w3.x * w12.y + w12.x * w3.y;
    return max(sum / total, vec4<f32>(0.0));
}

// `history` clipped towards `mean` into the box `mean ± extent`.
fn clipped(history: vec3<f32>, mean: vec3<f32>, extent: vec3<f32>) -> vec3<f32> {
    let offset = history - mean;
    let reach = abs(offset) / max(extent, vec3<f32>(1e-4));
    let furthest = max(reach.x, max(reach.y, reach.z));
    if furthest > 1.0 {
        return mean + offset / furthest;
    }
    return history;
}

fn no_motion(value: vec2<f32>) -> bool {
    return max(abs(value.x), abs(value.y)) >= NO_MOTION_AT_LEAST;
}

// How near what the view shows at `texel` stands: a viewmodel nearer than any
// world.
fn depth_at(texel: vec2<i32>) -> f32 {
    let viewmodel = textureLoad(viewmodel_depth, texel, 0);
    return select(viewmodel + DEPTH_NEAR, textureLoad(picture_depth, texel, 0), depth_empty(viewmodel));
}

// Whether something that blends wrote its motion over a surface's
// (`rusty::motion` `motion_output`). Water does too, but marks the mask.
fn blended(motion: vec4<f32>) -> bool {
    return motion.w >= 1.0 && motion.z <= 0.0;
}

// Whether a neighbour's motion `a` leads over the one held, `b`, where both
// stand at one depth: any motion over none, and what blends over a surface
// over the surface, the one that moves most first.
fn leads(a: vec4<f32>, b: vec4<f32>) -> bool {
    if no_motion(a.xy) || no_motion(b.xy) {
        return no_motion(b.xy) && !no_motion(a.xy);
    }
    return blended(a) && (!blended(b) || dot(a.xy, a.xy) > dot(b.xy, b.xy));
}

// What the 3×3 render pixels around one have in common.
struct Gathered {
    // xyz: the middle of the 3×3's colour box in YCoCg; w: 1 where what
    // leads them is of the world, 0 on the viewmodel.
    @location(0) middle: vec4<f32>,
    // xyz: how far the box reaches from its middle; w: the deepest of them.
    @location(1) reach: vec4<f32>,
    // xy and w: the motion that leads them (`rusty::motion`); z: the least
    // share of this frame the middle one takes, by its reactive mask, or for
    // want of a motion of its own.
    @location(2) motion: vec4<f32>,
};

// `light` and `closest` take what `weighed` makes of the same nine for the
// output pixel at `centre`.
fn gather(
    own: vec2<i32>,
    centre: vec2<f32>,
    light: ptr<function, vec4<f32>>,
    closest: ptr<function, f32>,
) -> Gathered {
    let last = vec2<i32>(params.sizes.xy) - 1;
    var first = vec3<f32>(0.0);
    var second = vec3<f32>(0.0);
    var low = vec3<f32>(1e9);
    var high = vec3<f32>(-1e9);
    var depth = depth_at(own);
    let itself = textureLoad(motion, own, 0);
    var moved = itself;
    var deepest = 2.0 * DEPTH_NEAR;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let texel = clamp(own + vec2<i32>(x, y), vec2<i32>(0), last);
            let shown = textureLoad(picture, texel, 0).rgb;
            *light += weighed(shown, texel, centre, closest);
            let color = ycocg(shown);
            first += color;
            second += color * color;
            low = min(low, color);
            high = max(high, color);
            let at = depth_at(texel);
            deepest = depth_farther(deepest, at);
            let there = textureLoad(motion, texel, 0);
            // What stands before the pixel's own surface; and on that
            // surface, what blends over it, which has no depth to say so.
            if at > depth * (1.0 + BEFORE) || (at >= depth * (1.0 - BEFORE) && leads(there, moved)) {
                depth = at;
                moved = there;
            }
        }
    }
    let mean = first / 9.0;
    let extent = sqrt(max(second / 9.0 - mean * mean, vec3<f32>(0.0))) * BOX_DEVIATIONS;
    let box_low = max(mean - extent, low);
    let box_high = min(mean + extent, high);
    return Gathered(
        vec4<f32>(0.5 * (box_low + box_high), select(0.0, 1.0, depth <= DEPTH_NEAR)),
        vec4<f32>(0.5 * (box_high - box_low), deepest),
        vec4<f32>(
            moved.xy,
            select(clamp(itself.z, 0.0, 1.0), NO_MOTION_SHARE, no_motion(itself.xy)),
            moved.w,
        ),
    );
}

@fragment
fn fs_gather(in: FullscreenOut) -> Gathered {
    // A render pixel has no one output pixel to weigh them for.
    var light = vec4<f32>(0.0);
    var closest = 0.0;
    return gather(vec2<i32>(in.clip.xy), vec2<f32>(0.0), &light, &closest);
}

struct Resolved {
    // The new history: its colour and its frames.
    @location(0) history: vec4<f32>,
    // What the next frame reads as `seen`.
    @location(1) seen: f32,
};

// The picture's sample `color` at `texel` over the output pixel at `centre`
// (in render pixels): its colour by its weight, and the weight.
fn weighed(color: vec3<f32>, texel: vec2<i32>, centre: vec2<f32>, closest: ptr<function, f32>) -> vec4<f32> {
    let scale = params.sizes.zw / params.sizes.xy;
    // Below render scale 1 the kernel widens with the render pixels, so
    // this frame's colour stays smooth between its sparser samples.
    let widening = max(scale.x, 1.0);
    // The sample's distance in output pixels: this frame weighs most where
    // its samples fall. Render pixel i's stands at i + 0.5 - jitter.
    let offset = (vec2<f32>(texel) + 0.5 - params.frame.xy - centre) * scale;
    let distance = dot(offset, offset);
    *closest = min(*closest, distance);
    let weight = exp(-4.58 * distance / widening);
    return vec4<f32>(color * weight, weight);
}

// The render pixel whose sample is nearest the output pixel at `centre`.
fn nearest_texel(centre: vec2<f32>) -> vec2<i32> {
    return clamp(vec2<i32>(floor(centre + params.frame.xy)), vec2<i32>(0), vec2<i32>(params.sizes.xy) - 1);
}

// `sampled_light`: this frame's colour by its weights, and their sum;
// `closest`: how near its nearest sample stands, squared.
fn resolve(in: FullscreenOut, sampled_light: vec4<f32>, closest: f32, around: Gathered) -> Resolved {
    let render_size = params.sizes.xy;
    let output_size = params.sizes.zw;
    let scale = output_size / render_size;
    var moved = around.motion.xy;
    var current: vec3<f32>;
    if sampled_light.w > 1e-4 {
        current = ycocg(sampled_light.rgb / sampled_light.w);
    } else {
        // The weights vanish (no sample within reach): the nearest's colour
        // carries.
        current = ycocg(textureLoad(picture, nearest_texel(in.uv * render_size), 0).rgb);
    }
    // How well this frame samples the pixel: 1 for a sample on its centre.
    let sampled = exp(-2.29 * closest);

    // The pixel's own motion says whether it has any, and its reactive mask
    // how much of this frame it takes; the dilated motion says where it
    // came from.
    let reactive = around.motion.z;
    // Above `REACTIVE_JITTERED` the mask says the pixel was drawn without
    // the jitter (labels, overlay lines): this frame's colour is the
    // picture where it stands, which the jittered reconstruction would
    // soften and make shimmer.
    let unjittered = clamp((reactive - REACTIVE_JITTERED) / (1.0 - REACTIVE_JITTERED), 0.0, 1.0);
    if unjittered > 0.0 {
        let standing = ycocg(textureSampleLevel(picture, history_sampler, in.uv, 0.0).rgb);
        current = mix(current, standing, unjittered);
    }
    var stood = around.motion.w;
    if no_motion(moved) {
        moved = vec2<f32>(0.0);
        stood = 1.0;
    }
    let previous_uv = in.uv - moved / render_size;
    let moved_pixels = length(moved * scale);

    var frames = 0.0;
    var held = current;
    let inside = all(previous_uv >= vec2<f32>(0.0)) && all(previous_uv <= vec2<f32>(1.0));
    let there = clamp(vec2<i32>(previous_uv * output_size), vec2<i32>(0), vec2<i32>(output_size) - 1);
    // The viewmodel is before everything.
    let hidden = around.middle.w > 0.5 && stood < textureLoad(seen, there, 0).r * (1.0 - HIDDEN);
    if params.frame.z < 0.5 && inside && !hidden {
        let previous = history_at(previous_uv);
        held = clipped(ycocg(previous.rgb), around.middle.xyz, around.reach.xyz);
        frames = previous.a;
    }
    let moving = mix(HISTORY_FRAMES, MOVING_HISTORY_FRAMES, clamp(moved_pixels / MOVING_PIXELS, 0.0, 1.0));
    // How far between the history's texels the pixel lands: 1 halfway.
    let landed = fract(previous_uv * output_size - 0.5);
    let between = 4.0 * max(landed.x * (1.0 - landed.x), landed.y * (1.0 - landed.y));
    let most = mix(moving, BETWEEN_HISTORY_FRAMES, between * clamp(moved_pixels / LANDING_PIXELS, 0.0, 1.0));
    var gathered = min(frames + sampled, most);
    var share = 1.0;
    if frames > 0.0 {
        share = sampled / max(gathered, 1e-4);
    }
    if reactive > 0.0 {
        share = max(share, reactive);
        gathered = min(gathered, 1.0 / reactive);
    }
    let color = rgb_of(mix(held, current, share));
    return Resolved(vec4<f32>(max(color, vec3<f32>(0.0)), gathered), around.reach.w);
}

// The history, which `fs_sharpen` brings to the output.
@fragment
fn fs_resolve(in: FullscreenOut) -> Resolved {
    let centre = in.uv * params.sizes.xy;
    var light = vec4<f32>(0.0);
    var closest = 1e9;
    let around = gather(nearest_texel(centre), centre, &light, &closest);
    return resolve(in, light, closest, around);
}

@fragment
fn fs_resolve_gathered(in: FullscreenOut) -> Resolved {
    let centre = in.uv * params.sizes.xy;
    let nearest = nearest_texel(centre);
    let corner = vec2<i32>(floor(centre + params.frame.xy - 0.5));
    let last = vec2<i32>(params.sizes.xy) - 1;
    var light = vec4<f32>(0.0);
    var closest = 1e9;
    for (var y = 0; y <= 1; y++) {
        for (var x = 0; x <= 1; x++) {
            let texel = clamp(corner + vec2<i32>(x, y), vec2<i32>(0), last);
            light += weighed(textureLoad(picture, texel, 0).rgb, texel, centre, &closest);
        }
    }
    let around = Gathered(
        textureLoad(gathered_middle, nearest, 0),
        textureLoad(gathered_reach, nearest, 0),
        textureLoad(gathered_motion, nearest, 0),
    );
    return resolve(in, light, closest, around);
}

// The history into the output, sharpened by `params.frame.w` with a lobe
// its four neighbours bound: never past their darkest or brightest.
@fragment
fn fs_sharpen(in: FullscreenOut) -> @location(0) vec4<f32> {
    let pixel = vec2<i32>(in.clip.xy);
    let last = vec2<i32>(params.sizes.zw) - 1;
    let c = textureLoad(history, pixel, 0).rgb;
    let n = textureLoad(history, clamp(pixel + vec2<i32>(0, -1), vec2<i32>(0), last), 0).rgb;
    let s = textureLoad(history, clamp(pixel + vec2<i32>(0, 1), vec2<i32>(0), last), 0).rgb;
    let w = textureLoad(history, clamp(pixel + vec2<i32>(-1, 0), vec2<i32>(0), last), 0).rgb;
    let e = textureLoad(history, clamp(pixel + vec2<i32>(1, 0), vec2<i32>(0), last), 0).rgb;
    let low = min(c, min(min(n, s), min(w, e)));
    let high = max(c, max(max(n, s), max(w, e)));
    // The most negative lobe that keeps every channel within [low, high]
    // reached from either side.
    let from_low = low / max(4.0 * high, vec3<f32>(1e-4));
    let from_high = (1.0 - high) / min(4.0 * low - 4.0, vec3<f32>(-1e-4));
    let limit = max(-from_low, from_high);
    let lobe = clamp(max(limit.r, max(limit.g, limit.b)), -0.1875, 0.0) * params.frame.w;
    let sharpened = (c + lobe * (n + s + w + e)) / (1.0 + 4.0 * lobe);
    return vec4<f32>(clamp(sharpened, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
}
