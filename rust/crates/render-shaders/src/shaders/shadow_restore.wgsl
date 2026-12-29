// A shadow layer's static casters' depth, restored into its atlas tile from
// the static cache (render-wgpu `shadows.rs`) before only its moving casters
// draw over it. A page of the cache has the layout of its page of the atlas,
// so a tile's texel is the same texel there.

#import rusty::depth::DEPTH_FAR

@group(0) @binding(0) var cache: texture_depth_2d;

@vertex
fn vs_restore(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let xy = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u)) * 2.0 - 1.0;
    return vec4<f32>(xy, 0.0, 1.0);
}

// Clearing one tile: a triangle at its far plane.
@vertex
fn vs_clear_tile(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let xy = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u)) * 2.0 - 1.0;
    return vec4<f32>(xy, DEPTH_FAR, 1.0);
}

@fragment
fn fs_restore(@builtin(position) clip: vec4<f32>) -> @builtin(frag_depth) f32 {
    return textureLoad(cache, vec2<i32>(clip.xy), 0);
}

// Clearing a sun-tint cascade tile or stale rect back to white transmittance.
@fragment
fn fs_clear_tint() -> @location(0) vec4<f32> {
    return vec4<f32>(1.0);
}
