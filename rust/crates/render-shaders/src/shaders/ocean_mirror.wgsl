// What the sea mirrors that the view does not show (render-wgpu
// `ocean/mirror.rs`), over the drawn sea: rays for its pixels that are still
// to have one, and in place of the sky the surface gave them what the rays
// meet.
//
// The surface does not send them itself. Its triangles are slivers toward the
// horizon and its waves hide one another, so it shades a pixel several times
// over, and a ray costs more than all the rest it does there.
//
// Every second pixel sends one (`fs_trace`), as on a chessboard, into a target
// half as wide: pixels left out of a target of the view's own size would save
// little, for a GPU shades them in groups and waits for the slowest. The other
// pixels take what the pixels beside them met, most from the one that mirrors
// the most nearly the same way (`fs_fill`).

#import rusty::view::frame
#import rusty::lighting::traced_reflection
#import rusty::ray::{mirrored_of, Mirrored}

@group(2) @binding(30) var scene_depth: texture_depth_2d;
@group(2) @binding(31) var scene_depth_multisampled: texture_depth_multisampled_2d;
// `ocean_surface.wgsl` `mirrored`.
@group(3) @binding(0) var mirrored: texture_2d<u32>;
@group(3) @binding(1) var mirrored_multisampled: texture_multisampled_2d<u32>;
// What the rays met: rgb its light, a 1, or 0 where they met nothing.
@group(3) @binding(2) var traced: texture_2d<f32>;

// How far off what the sea mirrors is taken to stand, metres, where pixels
// beside each other show places apart: from a metre aside it is seen turned by
// a radian over this.
const MIRRORED_AWAY: f32 = 30.0;
// Ways this near, radians, count as the same: about a pixel's.
const SAME_WAY: f32 = 0.002;

@vertex
fn vs_mirror(@builtin(vertex_index) vertex: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((vertex << 1u) & 2u), f32(vertex & 2u));
    return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

// A pixel of the sea: what it keeps, and the samples of it that wait for a
// ray, 0 if none does.
struct Pixel {
    words: vec4<u32>,
    depth: f32,
    covers: u32,
};

fn waits(words: vec4<u32>) -> bool {
    return words.y >= 0x100u;
}

fn single(pixel: vec2<i32>) -> Pixel {
    let words = textureLoad(mirrored, pixel, 0);
    if !waits(words) {
        return Pixel();
    }
    return Pixel(words, textureLoad(scene_depth, pixel, 0), 1u);
}

// The first of its samples that waits stands for all that do.
fn multisampled(pixel: vec2<i32>) -> Pixel {
    var found = Pixel();
    for (var at = 0u; at < textureNumSamples(mirrored_multisampled); at++) {
        let words = textureLoad(mirrored_multisampled, pixel, at);
        if waits(words) {
            if found.covers == 0u {
                found = Pixel(words, textureLoad(scene_depth_multisampled, pixel, at), 0u);
            }
            found.covers |= 1u << at;
        }
    }
    return found;
}

fn place_of(pixel: vec2<i32>, depth: f32) -> vec3<f32> {
    let ndc = (vec2<f32>(pixel) + 0.5 - frame.viewport.xy) / frame.viewport.zw * vec2<f32>(2.0, -2.0)
        + vec2<f32>(-1.0, 1.0);
    let place = frame.inv_view_proj * vec4<f32>(ndc, depth, 1.0);
    return place.xyz / place.w;
}

// Of the two pixels a ray is sent for, the one it is sent for if both wait.
fn first_of(pair: vec2<i32>) -> vec2<i32> {
    return vec2<i32>(2 * pair.x + (pair.y & 1), pair.y);
}

fn other_of(pixel: vec2<i32>) -> vec2<i32> {
    return vec2<i32>(pixel.x ^ 1, pixel.y);
}

fn met_by(pixel: vec2<i32>, its: Pixel) -> vec4<f32> {
    if its.covers == 0u {
        discard;
    }
    let met = traced_reflection(place_of(pixel, its.depth), vec3<f32>(0.0, 1.0, 0.0), mirrored_of(its.words).toward);
    return vec4<f32>(met.rgb * met.a, met.a);
}

@fragment
fn fs_trace(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    var pixel = first_of(vec2<i32>(position.xy));
    var its = single(pixel);
    if its.covers == 0u {
        pixel = other_of(pixel);
        its = single(pixel);
    }
    return met_by(pixel, its);
}

@fragment
fn fs_trace_multisampled(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    var pixel = first_of(vec2<i32>(position.xy));
    var its = multisampled(pixel);
    if its.covers == 0u {
        pixel = other_of(pixel);
        its = multisampled(pixel);
    }
    return met_by(pixel, its);
}

// The four pixels beside one that no ray was sent for, `other_of` it first.
fn beside(pixel: vec2<i32>, at: u32) -> vec2<i32> {
    let other = other_of(pixel);
    switch at {
        case 0u: { return other; }
        case 1u: { return vec2<i32>(2 * pixel.x - other.x, pixel.y); }
        case 2u: { return pixel - vec2<i32>(0, 1); }
        default: { return pixel + vec2<i32>(0, 1); }
    }
}

fn met_at(pixel: vec2<i32>) -> vec4<f32> {
    return textureLoad(traced, vec2<i32>(pixel.x >> 1u, pixel.y), 0);
}

// The change to a pixel's colour if its rays met `met`.
fn change(mirror: Mirrored, met: vec4<f32>) -> vec4<f32> {
    return vec4<f32>((met.rgb - mirror.instead * met.a) * mirror.share, 0.0);
}

// The same from what the pixels beside it met.
fn filled(pixel: vec2<i32>, its: Pixel, near: array<Pixel, 4>) -> vec4<f32> {
    let mirror = mirrored_of(its.words);
    let place = place_of(pixel, its.depth);
    var others = near;
    var sum = vec4<f32>(0.0);
    var weights = 0.0;
    for (var at = 0u; at < 4u; at++) {
        if others[at].covers == 0u {
            continue;
        }
        let there = beside(pixel, at);
        let turned = distance(mirrored_of(others[at].words).toward, mirror.toward);
        let aside = distance(place_of(there, others[at].depth), place) / MIRRORED_AWAY;
        let apart = turned * turned + aside * aside + SAME_WAY * SAME_WAY;
        let weight = 1.0 / (apart * apart);
        sum += met_at(there) * weight;
        weights += weight;
    }
    return change(mirror, sum / weights);
}

@fragment
fn fs_fill(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let pixel = vec2<i32>(position.xy);
    let its = single(pixel);
    if its.covers == 0u {
        discard;
    }
    var near: array<Pixel, 4>;
    if ((pixel.x ^ pixel.y) & 1) != 0 {
        near[0] = single(beside(pixel, 0u));
    }
    // Its own ray, or the pair's, which was sent for it.
    if near[0].covers == 0u {
        return change(mirrored_of(its.words), met_at(pixel));
    }
    for (var at = 1u; at < 4u; at++) {
        near[at] = single(beside(pixel, at));
    }
    return filled(pixel, its, near);
}

struct Samples {
    @location(0) change: vec4<f32>,
    @builtin(sample_mask) covers: u32,
};

@fragment
fn fs_fill_multisampled(@builtin(position) position: vec4<f32>) -> Samples {
    let pixel = vec2<i32>(position.xy);
    let its = multisampled(pixel);
    if its.covers == 0u {
        discard;
    }
    var near: array<Pixel, 4>;
    if ((pixel.x ^ pixel.y) & 1) != 0 {
        near[0] = multisampled(beside(pixel, 0u));
    }
    if near[0].covers == 0u {
        return Samples(change(mirrored_of(its.words), met_at(pixel)), its.covers);
    }
    for (var at = 1u; at < 4u; at++) {
        near[at] = multisampled(beside(pixel, at));
    }
    return Samples(filled(pixel, its, near), its.covers);
}
