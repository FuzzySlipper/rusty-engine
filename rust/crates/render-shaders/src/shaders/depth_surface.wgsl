#define_import_path rusty::depth_surface

// The surface a view's depth shows at a pixel, as places from the camera
// (`inverse` turns the depth's clip space into them, render-wgpu
// `ray_shadows::places_from_clip`), for the passes that trace from it.
// `viewport` is the view's part of the texture: xy its origin, zw its size,
// in pixels.

#import rusty::depth::{DEPTH_FAR, depth_empty}

struct DepthSurface {
    // From the camera.
    place: vec3<f32>,
    // Of the depth's own surface, facing the camera.
    normal: vec3<f32>,
};

// Where the depth `d` at `pixel`'s centre is from the camera.
fn depth_place(inverse: mat4x4<f32>, viewport: vec4<u32>, pixel: vec2<u32>, d: f32) -> vec3<f32> {
    // Clip space spans the viewport, not the whole target.
    let uv = (vec2<f32>(pixel) + 0.5 - vec2<f32>(viewport.xy)) / vec2<f32>(viewport.zw);
    let place = inverse * vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, d, 1.0);
    return place.xyz / place.w;
}

// The depth at `at`; past every other outside the viewport.
fn depth_beside(depth: texture_depth_2d, viewport: vec4<u32>, at: vec2<i32>) -> f32 {
    let low = vec2<i32>(viewport.xy);
    if any(at < low) || any(at >= low + vec2<i32>(viewport.zw)) {
        return DEPTH_FAR - 1.0;
    }
    return textureLoad(depth, at, 0);
}

// The step from `centre` to the neighbour along `axis` nearer it in depth,
// facing the positive direction: a step across an edge would bend the
// normal.
fn depth_tangent(
    depth: texture_depth_2d,
    inverse: mat4x4<f32>,
    viewport: vec4<u32>,
    pixel: vec2<u32>,
    centre: vec3<f32>,
    d: f32,
    axis: vec2<i32>,
) -> vec3<f32> {
    let ahead = vec2<i32>(pixel) + axis;
    let behind = vec2<i32>(pixel) - axis;
    let d_ahead = depth_beside(depth, viewport, ahead);
    let d_behind = depth_beside(depth, viewport, behind);
    if abs(d_ahead - d) <= abs(d_behind - d) && !depth_empty(d_ahead) {
        return depth_place(inverse, viewport, vec2<u32>(ahead), d_ahead) - centre;
    }
    if !depth_empty(d_behind) {
        return centre - depth_place(inverse, viewport, vec2<u32>(behind), d_behind);
    }
    return vec3<f32>(0.0);
}

// The surface at `pixel`, whose depth is `d`.
fn depth_surface(
    depth: texture_depth_2d,
    inverse: mat4x4<f32>,
    viewport: vec4<u32>,
    pixel: vec2<u32>,
    d: f32,
) -> DepthSurface {
    let place = depth_place(inverse, viewport, pixel, d);
    var normal = cross(
        depth_tangent(depth, inverse, viewport, pixel, place, d, vec2<i32>(0, 1)),
        depth_tangent(depth, inverse, viewport, pixel, place, d, vec2<i32>(1, 0)),
    );
    if dot(normal, normal) < 1e-20 {
        normal = -place;
    }
    return DepthSurface(place, normalize(select(-normal, normal, dot(normal, place) <= 0.0)));
}

// How wide `pixel` is at the depth `d`. A ray from the surface found there
// starts so far along itself, which moves no shadow's edge: a face narrower
// than two pixels may take its neighbour's normal, which leads along the face,
// not off it, and another face may show elsewhere in the pixel.
fn depth_pixel_width(inverse: mat4x4<f32>, viewport: vec4<u32>, pixel: vec2<u32>, d: f32) -> f32 {
    let beside = depth_place(inverse, viewport, pixel + vec2<u32>(1u, 0u), d);
    return distance(depth_place(inverse, viewport, pixel, d), beside);
}
