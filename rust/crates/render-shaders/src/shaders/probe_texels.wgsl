// Texels of the indirect light's probes put in their places in the volume's
// texture (render-wgpu `probes/pool.rs`): what a bake answers is thousands of
// them in hundreds of small runs all over it, in blocks that each go into one
// brick's slot.

@group(0) @binding(0) var probes: texture_storage_3d<rgba16float, write>;
// Of each its place in its block, four bits along x and y each and six of the
// layer, over them the block's number, and its four halves.
@group(0) @binding(1) var<storage, read> texels: array<array<u32, 3>>;
// Where each block begins, ten bits along x and y each and then the layer: out
// of the texture, where nothing is written, if its brick has gone.
@group(0) @binding(2) var<storage, read> firsts: array<u32>;

// What two halves hold, to the bit: a brick's slot is one. Only one too small
// to be normal may read as zero. (`unpack2x16float` needs a capability not
// every device has.)
fn two_halves(both: u32) -> vec2<f32> {
    let halves = vec2<u32>(both & 0xffffu, both >> 16u);
    let size = (halves & vec2<u32>(0x7fffu)) << vec2<u32>(13u);
    let sign = (halves & vec2<u32>(0x8000u)) << vec2<u32>(16u);
    return bitcast<vec2<f32>>(size | sign) * 0x1p112f;
}

@compute @workgroup_size(64)
fn cs_place(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= arrayLength(&texels) {
        return;
    }
    let texel = texels[id.x];
    let first = firsts[texel[0] >> 14u];
    let place = vec3<u32>(first & 0x3ffu, (first >> 10u) & 0x3ffu, first >> 20u)
        + vec3<u32>(texel[0] & 0xfu, (texel[0] >> 4u) & 0xfu, (texel[0] >> 8u) & 0x3fu);
    textureStore(probes, place, vec4<f32>(two_halves(texel[1]), two_halves(texel[2])));
}
