#define_import_path rusty::random

// Four independent random words of four counters (PCG4D, Jarzynski and Olano
// 2020, "Hash Functions for GPU Rendering"): the same counters give the same
// words on every device.
fn random_words(counters: vec4<u32>) -> vec4<u32> {
    var v = counters * 1664525u + 1013904223u;
    v.x += v.y * v.w;
    v.y += v.z * v.x;
    v.z += v.x * v.y;
    v.w += v.y * v.z;
    v ^= v >> vec4<u32>(16u);
    v.x += v.y * v.w;
    v.y += v.z * v.x;
    v.z += v.x * v.y;
    v.w += v.y * v.z;
    return v;
}

// As numbers in [0, 1), of 24 bits each.
fn random_unit(counters: vec4<u32>) -> vec4<f32> {
    return vec4<f32>(random_words(counters) >> vec4<u32>(8u)) / 16777216.0;
}
