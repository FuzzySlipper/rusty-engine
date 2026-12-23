// The next mip level of the sea's maps (render-wgpu `ocean/waves.rs`), a
// layer a band: each texel the mean of four, so a level holds the mean
// displacement, slope and squared slope of what it stands for.

@group(0) @binding(0) var displacement: texture_2d_array<f32>;
@group(0) @binding(1) var gradient: texture_2d_array<f32>;
@group(0) @binding(2) var moments: texture_2d_array<f32>;
@group(0) @binding(3) var foam: texture_2d_array<f32>;
@group(0) @binding(4) var next_displacement: texture_storage_2d_array<rgba16float, write>;
@group(0) @binding(5) var next_gradient: texture_storage_2d_array<rgba16float, write>;
@group(0) @binding(6) var next_moments: texture_storage_2d_array<rgba16float, write>;
@group(0) @binding(7) var next_foam: texture_storage_2d_array<rgba16float, write>;

fn mean(map: texture_2d_array<f32>, at: vec2<u32>, band: u32) -> vec4<f32> {
    return 0.25 * (textureLoad(map, at, band, 0) + textureLoad(map, at + vec2<u32>(1u, 0u), band, 0)
        + textureLoad(map, at + vec2<u32>(0u, 1u), band, 0) + textureLoad(map, at + vec2<u32>(1u, 1u), band, 0));
}

@compute @workgroup_size(8, 8)
fn cs_mip(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= textureDimensions(next_displacement)) {
        return;
    }
    let at = 2u * id.xy;
    textureStore(next_displacement, id.xy, id.z, mean(displacement, at, id.z));
    textureStore(next_gradient, id.xy, id.z, mean(gradient, at, id.z));
    textureStore(next_moments, id.xy, id.z, mean(moments, at, id.z));
    textureStore(next_foam, id.xy, id.z, mean(foam, at, id.z));
}
