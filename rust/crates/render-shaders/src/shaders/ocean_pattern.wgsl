// Foam's lace (render-wgpu `ocean.rs`), made once: a repeating texture of
// bubble rafts and the threads between them. It holds each texel's rank from
// 0 to 1, about evenly spread, so foam drawn below a cover covers that share.

@group(0) @binding(0) var pattern: texture_storage_2d<rgba16float, write>;
@group(0) @binding(1) var finer: texture_2d<f32>;

fn scrambled(cell: vec2<i32>, seed: u32) -> vec2<f32> {
    var h = vec3<u32>(bitcast<vec2<u32>>(cell), seed);
    h = h * 1664525u + 1013904223u;
    h.x += h.y * h.z;
    h.y += h.z * h.x;
    h.z += h.x * h.y;
    h ^= h >> vec3<u32>(16u);
    h.x += h.y * h.z;
    h.y += h.z * h.x;
    return vec2<f32>(h.xy & vec2<u32>(0xffffu)) / 65535.0;
}

// The gap between the nearest and next nearest of points scattered one to a
// cell, `cells` to the repeat: 0 on the lines between bubbles.
fn bubbles(uv: vec2<f32>, cells: i32, seed: u32) -> f32 {
    let p = uv * f32(cells);
    let cell = vec2<i32>(floor(p));
    var nearest = 9.0;
    var next = 9.0;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let other = cell + vec2<i32>(x, y);
            let at = vec2<f32>(other) + scrambled((other % cells + cells) % cells, seed);
            let d = distance(at, p);
            if d < nearest {
                next = nearest;
                nearest = d;
            } else {
                next = min(next, d);
            }
        }
    }
    return next - nearest;
}

fn cloud(uv: vec2<f32>, cells: i32, seed: u32) -> f32 {
    let p = uv * f32(cells);
    let cell = vec2<i32>(floor(p));
    let t = smoothstep(vec2<f32>(0.0), vec2<f32>(1.0), fract(p));
    var corners: array<f32, 4>;
    for (var corner = 0; corner < 4; corner++) {
        let other = cell + vec2<i32>(corner & 1, corner >> 1u);
        corners[corner] = scrambled((other % cells + cells) % cells, seed).x;
    }
    return mix(mix(corners[0], corners[1], t.x), mix(corners[2], corners[3], t.x), t.y);
}

@compute @workgroup_size(8, 8)
fn cs_pattern(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = vec2<f32>(textureDimensions(pattern));
    var uv = (vec2<f32>(id.xy) + 0.5) / size;
    // The water between has stirred it.
    let stir = vec2<f32>(cloud(uv, 5, 11u) + 0.5 * cloud(uv, 11, 12u), cloud(uv, 5, 13u) + 0.5 * cloud(uv, 11, 14u)) - 0.75;
    uv += stir * 0.07;
    let threads = 1.0 - smoothstep(0.0, 0.42, bubbles(uv, 7, 1u));
    let finer_threads = 1.0 - smoothstep(0.0, 0.5, bubbles(uv, 17, 2u));
    let froth = 1.0 - smoothstep(0.0, 0.6, bubbles(uv, 43, 3u));
    let body = 0.55 * cloud(uv, 6, 4u) + 0.3 * cloud(uv, 13, 5u) + 0.15 * cloud(uv, 31, 6u);
    let mixed = 0.42 * threads + 0.26 * finer_threads + 0.14 * froth + 0.5 * body;
    // Spread evenly over 0 to 1.
    let rank = smoothstep(0.12, 0.92, mixed);
    textureStore(pattern, id.xy, vec4<f32>(rank, 0.0, 0.0, 1.0));
}

@compute @workgroup_size(8, 8)
fn cs_coarser(@builtin(global_invocation_id) id: vec3<u32>) {
    let at = vec2<i32>(2u * id.xy);
    let mean = 0.25 * (textureLoad(finer, at, 0) + textureLoad(finer, at + vec2<i32>(1, 0), 0)
        + textureLoad(finer, at + vec2<i32>(0, 1), 0) + textureLoad(finer, at + vec2<i32>(1, 1), 0));
    textureStore(pattern, id.xy, mean);
}
