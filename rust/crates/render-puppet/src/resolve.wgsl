// Catchlight draws premultiplied linear colour into an sRGB target. The
// Engine's sprites blend straight alpha, so this writes each texel's straight
// colour, and gives a transparent texel the alpha-weighted colour of its
// neighbours: a filtered sample across an edge then blends toward the
// figure's own colour rather than toward black.

@group(0) @binding(0) var drawn: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

const EMPTY: f32 = 1.0 / 510.0;

@fragment
fn fs_main(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let size = vec2<i32>(textureDimensions(drawn));
    let at = vec2<i32>(position.xy);
    let texel = textureLoad(drawn, at, 0);
    if texel.a > EMPTY {
        return vec4<f32>(min(texel.rgb / texel.a, vec3<f32>(1.0)), texel.a);
    }
    var colour = vec3<f32>(0.0);
    var weight = 0.0;
    for (var y = -1; y <= 1; y += 1) {
        for (var x = -1; x <= 1; x += 1) {
            let near = textureLoad(drawn, clamp(at + vec2<i32>(x, y), vec2<i32>(0), size - 1), 0);
            colour += near.rgb;
            weight += near.a;
        }
    }
    if weight > EMPTY {
        return vec4<f32>(min(colour / weight, vec3<f32>(1.0)), 0.0);
    }
    return vec4<f32>(0.0);
}
