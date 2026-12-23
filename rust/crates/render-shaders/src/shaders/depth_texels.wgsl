#define_import_path rusty::depth_texels

#import rusty::depth::DEPTH_FAR

// A view's surfaces read back from its depth texture, for the passes that
// shade from depth alone (ambient occlusion). `region` is the view's part
// of the texture: xy its origin, zw its size, in texels.

// The region's texel nearest `texel`.
fn region_texel(region: vec4<u32>, texel: vec2<i32>) -> vec2<i32> {
    return clamp(texel, vec2<i32>(region.xy), vec2<i32>(region.xy + region.zw) - 1);
}

// The depth at the region's texel nearest `texel`.
fn region_depth(depth_map: texture_depth_2d, region: vec4<u32>, texel: vec2<i32>) -> f32 {
    return textureLoad(depth_map, region_texel(region, texel), 0);
}

// `depth`, read for the texel beside another, or the far plane's where the
// region ends before it: `region_depth` gives the texel's own depth there, and
// a neighbour as deep as it stands for a surface facing the camera.
fn depth_beside(region: vec4<u32>, texel: vec2<i32>, depth: f32) -> f32 {
    return select(depth, DEPTH_FAR, any(region_texel(region, texel) != texel));
}

// View-space position of a texel centre of the region at `depth`.
fn region_position(region: vec4<u32>, inv_projection: mat4x4<f32>, texel: vec2<f32>, depth: f32) -> vec3<f32> {
    let uv = (texel + 0.5 - vec2<f32>(region.xy)) / vec2<f32>(region.zw);
    let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    let view = inv_projection * vec4<f32>(ndc, depth, 1.0);
    return view.xyz / view.w;
}

// The view-space normal at `centre` from its depth neighbours, taking the
// shallower difference on each axis so a depth edge does not tilt it.
fn reconstruct_normal(
    centre: vec3<f32>,
    left: vec3<f32>,
    right: vec3<f32>,
    up: vec3<f32>,
    down: vec3<f32>,
) -> vec3<f32> {
    let to_right = right - centre;
    let to_left = centre - left;
    let dx = select(to_left, to_right, abs(to_right.z) < abs(to_left.z));
    let to_down = down - centre;
    let to_up = centre - up;
    let dy = select(to_up, to_down, abs(to_down.z) < abs(to_up.z));
    var normal = normalize(cross(dy, dx));
    if normal.z < 0.0 {
        normal = -normal;
    }
    return normal;
}
