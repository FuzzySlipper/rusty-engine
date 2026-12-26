#define_import_path rusty::surroundings

// What the scene draws, for what flies about in it on the graphics card to
// meet: particles (`particles.wgsl`) and debris (`debris.wgsl`). It is known as
// the last frame's depths have it: the view's own, kept at half its size
// (`particles.wgsl` `cs_seen`), and where that does not see, the shadow maps
// that look down from the sky and from the sun. Render-wgpu
// `particles/card.rs` keeps them.

#import rusty::depth::depth_empty

struct Hit {
    // The share of the way to it; over 1 for none.
    time: f32,
    normal: vec3<f32>,
};

struct Surface {
    view_proj: mat4x4<f32>,
    inverse: mat4x4<f32>,
    // xy: its first texel; z: 1 for the view's own; w: its shadow page.
    first: vec4<f32>,
    // xy: its texels.
    size: vec4<f32>,
};

struct Surfaces {
    // x: how many views there are; y: how many sheets of water.
    count: vec4<u32>,
    // The heights the sea's surface is between, where one is shown.
    sea: vec4<f32>,
    views: array<Surface, 6>,
    // Each sheet's low x and z and high x and z, then its height.
    sheets: array<vec4<f32>, 32>,
};

@group(0) @binding(18) var<uniform> surfaces: Surfaces;
@group(0) @binding(19) var seen: texture_2d<f32>;
@group(0) @binding(20) var shadow_pages: texture_depth_2d_array;

fn surface_depth(view: u32, texel: vec2<i32>) -> f32 {
    let size = vec2<i32>(ceil(surfaces.views[view].size.xy));
    let first = surfaces.views[view].first;
    let at = clamp(texel, vec2<i32>(0), size - 1) + vec2<i32>(first.xy);
    if first.z > 0.5 {
        return textureLoad(seen, at, 0).x;
    }
    return textureLoad(shadow_pages, at, i32(first.w), 0);
}

// The place drawn at `texel`; far off where nothing is.
fn surface_place(view: u32, texel: vec2<i32>) -> vec3<f32> {
    // The view's own is of the first of the four pixels a texel stands for.
    let within = select(0.5, 0.25, surfaces.views[view].first.z > 0.5);
    let share = (vec2<f32>(texel) + within) / surfaces.views[view].size.xy;
    let place = surfaces.views[view].inverse
        * vec4<f32>(share.x * 2.0 - 1.0, 1.0 - share.y * 2.0, max(surface_depth(view, texel), 1e-7), 1.0);
    return place.xyz / place.w;
}

struct Under {
    // Whether the view looks at the place at all.
    seen: bool,
    // The surface there, by a place on it and the way up from it.
    surface: vec3<f32>,
    normal: vec3<f32>,
    // How far behind it the place is; before it, under 0.
    by: f32,
};

fn under(view: u32, place: vec3<f32>) -> Under {
    var out: Under;
    let clip = surfaces.views[view].view_proj * vec4<f32>(place, 1.0);
    let ndc = clip.xyz / clip.w;
    if clip.w <= 0.0 || any(abs(ndc) > vec3<f32>(1.0)) || ndc.z < 0.0 {
        return out;
    }
    out.seen = true;
    let texel = vec2<i32>(vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5) * surfaces.views[view].size.xy);
    let depth = surface_depth(view, texel);
    if depth_empty(depth) {
        out.by = -1e6;
        return out;
    }
    out.surface = surface_place(view, texel);
    // By the neighbour each way that lies nearer: the other may be of a thing
    // before or behind.
    let across = nearer_step(view, texel, vec2<i32>(1, 0), out.surface);
    let down = nearer_step(view, texel, vec2<i32>(0, 1), out.surface);
    let normal = cross(down, across);
    let long = length(normal);
    out.normal = select(vec3<f32>(0.0, 1.0, 0.0), normal / long, long > 0.0);
    out.by = dot(out.surface - place, out.normal);
    return out;
}

fn nearer_step(view: u32, texel: vec2<i32>, step: vec2<i32>, surface: vec3<f32>) -> vec3<f32> {
    let one = surface_place(view, texel + step) - surface;
    let other = surface - surface_place(view, texel - step);
    let last = vec2<i32>(ceil(surfaces.views[view].size.xy)) - 1;
    let ahead = all(texel + step <= last);
    let behind = all(texel - step >= vec2<i32>(0));
    return select(other, one, ahead && (!behind || dot(one, one) < dot(other, other)));
}

// Where the way from `begin` to `to` first meets what the scene draws. The
// first view that sees both ends answers.
fn sweep_scene(begin: vec3<f32>, to: vec3<f32>, radius: f32) -> Hit {
    let way = distance(begin, to);
    // The sea may have risen over one since, or shown it edge-on.
    let slack = select(0.05, 0.4, begin.y > surfaces.sea.x && begin.y < surfaces.sea.y);
    for (var view = 0u; view < surfaces.count.x; view += 1u) {
        let last = under(view, to);
        if !last.seen {
            continue;
        }
        let first = under(view, begin);
        if !first.seen || first.by > slack {
            continue;
        }
        if last.by <= 0.0 {
            return Hit(2.0, vec3<f32>(0.0));
        }
        // One that was behind the plane of what now hides it went past its
        // side, where this view does not see.
        let before = last.by - dot(begin - to, last.normal);
        if before > slack {
            continue;
        }
        let time = clamp(before / min(before - last.by, -1e-6), 0.0, 1.0);
        return Hit(max(time - radius / max(way, 1e-4), 0.0), last.normal);
    }
    return Hit(2.0, vec3<f32>(0.0));
}

// Where the way first comes down on one of the scene's flat waters.
fn sweep_waters(begin: vec3<f32>, to: vec3<f32>, radius: f32) -> Hit {
    var nearest = Hit(2.0, vec3<f32>(0.0));
    for (var index = 0u; index < surfaces.count.y; index += 1u) {
        let box = surfaces.sheets[index * 2u];
        let height = surfaces.sheets[index * 2u + 1u].x + radius;
        if begin.y < height - 0.05 || to.y >= height || to.y >= begin.y {
            continue;
        }
        let time = clamp((begin.y - height) / (begin.y - to.y), 0.0, 1.0);
        let at = mix(begin.xz, to.xz, time);
        if all(at >= box.xy) && all(at <= box.zw) && time < nearest.time {
            nearest = Hit(time, vec3<f32>(0.0, 1.0, 0.0));
        }
    }
    return nearest;
}

// The height of the sea's surface where the eye sees it at `place`, or
// `place`'s own.
fn sea_height(place: vec3<f32>) -> f32 {
    let at = under(0u, place);
    let sees = surfaces.views[0].first.z > 0.5 && at.seen && at.normal.y > 0.5;
    return select(place.y, at.surface.y, sees && abs(at.surface.y - place.y) < 0.3);
}
