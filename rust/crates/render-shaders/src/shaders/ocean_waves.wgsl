// The sea's waves (render-wgpu `ocean/waves.rs`): each wave band's initial
// spectrum moved to one time and transformed to the surface over the band's
// patch by an inverse FFT, a row pass then a column pass, one workgroup to
// a line. What the sea is (its spectrum, its frequencies, its conventions)
// is `svc-ocean`'s; this evaluates it.
//
// Four complex transforms give a band's eight real fields, a pair each:
//   0: the displacement's x, and the height
//   1: the displacement's z, and how its x changes along z
//   2: the height's slope along x and along z
//   3: how the displacement's x changes along x and its z along z

struct WaveParams {
    // The transform's side (64, 128 or 256) and its base-2 logarithm.
    size: vec4<u32>,
    // x: the sea's time as a 32-bit fraction of its period. As bits of an
    // f32, y: how far the sea has come from its old conditions to its new
    // ones; z: the chop; w: the sea's depth, metres.
    sea: vec4<u32>,
    // Per band: x the patch's side in metres.
    bands: array<vec4<f32>, 8>,
};

@group(0) @binding(0) var<uniform> params: WaveParams;
// Per band, row and column in transform order: the wave's amplitude under the
// old conditions and the new ones, and its whole turns in the sea's period.
@group(0) @binding(1) var<storage, read> amplitudes: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read> turns: array<u32>;
// The rows transformed, for the columns: fields 0 and 1, then 2 and 3.
@group(0) @binding(3) var<storage, read_write> rows: array<vec4<f32>>;

const PI: f32 = 3.141592653589793;
const TURN: f32 = 2.3283064365386963e-10;
const SIDE: u32 = 256u;
const THREADS: u32 = 64u;

var<workgroup> line_a: array<vec4<f32>, SIDE>;
var<workgroup> line_b: array<vec4<f32>, SIDE>;

fn turned(z: vec2<f32>, by: vec2<f32>) -> vec2<f32> {
    return vec2<f32>(z.x * by.x - z.y * by.y, z.x * by.y + z.y * by.x);
}

// Two complex numbers, each times `by`.
fn turned2(z: vec4<f32>, by: vec2<f32>) -> vec4<f32> {
    return vec4<f32>(turned(z.xy, by), turned(z.zw, by));
}

// Two complex numbers, each times i.
fn quarter(z: vec4<f32>) -> vec4<f32> {
    return vec4<f32>(-z.y, z.x, -z.w, z.z);
}

// `index`'s `size.y` bits reversed.
fn reversed(index: u32) -> u32 {
    return reverseBits(index) >> (32u - params.size.y);
}

// The line's inverse transform goes from its bits reversed, two bits to a
// stage. A side with an odd one out (128) pairs its neighbours first.
fn pairs(thread: u32) {
    if (params.size.y & 1u) == 0u {
        return;
    }
    for (var b = thread; b < params.size.x / 2u; b += THREADS) {
        let a0 = line_a[2u * b];
        let a1 = line_a[2u * b + 1u];
        line_a[2u * b] = a0 + a1;
        line_a[2u * b + 1u] = a0 - a1;
        let b0 = line_b[2u * b];
        let b1 = line_b[2u * b + 1u];
        line_b[2u * b] = b0 + b1;
        line_b[2u * b + 1u] = b0 - b1;
    }
}

// Thread `thread`'s butterflies of radix-4 stage `stage`.
fn butterflies(thread: u32, stage: u32) {
    let n = params.size.x;
    let quarter_span = 1u << (2u * stage + (params.size.y & 1u));
    for (var b = thread; b < n / 4u; b += THREADS) {
        let k = b & (quarter_span - 1u);
        let first = ((b - k) << 2u) + k;
        let angle = 2.0 * PI * f32(k) / f32(4u * quarter_span);
        let w1 = vec2<f32>(cos(angle), sin(angle));
        let w2 = vec2<f32>(cos(2.0 * angle), sin(2.0 * angle));
        let w3 = vec2<f32>(cos(3.0 * angle), sin(3.0 * angle));
        let at = vec4<u32>(first, first + quarter_span, first + 2u * quarter_span, first + 3u * quarter_span);
        {
            let x0 = line_a[at.x];
            let x1 = turned2(line_a[at.z], w1);
            let x2 = turned2(line_a[at.y], w2);
            let x3 = turned2(line_a[at.w], w3);
            let even = x0 + x2;
            let odd = x0 - x2;
            let sum = x1 + x3;
            let across = quarter(x1 - x3);
            line_a[at.x] = even + sum;
            line_a[at.y] = odd + across;
            line_a[at.z] = even - sum;
            line_a[at.w] = odd - across;
        }
        {
            let x0 = line_b[at.x];
            let x1 = turned2(line_b[at.z], w1);
            let x2 = turned2(line_b[at.y], w2);
            let x3 = turned2(line_b[at.w], w3);
            let even = x0 + x2;
            let odd = x0 - x2;
            let sum = x1 + x3;
            let across = quarter(x1 - x3);
            line_b[at.x] = even + sum;
            line_b[at.y] = odd + across;
            line_b[at.z] = even - sum;
            line_b[at.w] = odd - across;
        }
    }
}

// Wave `index`'s amplitude as the conditions stand.
fn amplitude(index: u32) -> vec2<f32> {
    let both = amplitudes[index];
    return mix(both.xy, both.zw, bitcast<f32>(params.sea.y));
}

// The band's four transforms at wave (`i`, `j`) of its lattice, at the
// time: fields 0 and 1 in the first, 2 and 3 in the second.
struct Fields {
    a: vec4<f32>,
    b: vec4<f32>,
};

fn fields(band: u32, i: u32, j: u32) -> Fields {
    let n = params.size.x;
    let here = (band * n + j) * n + i;
    let opposite = (band * n + (n - j) % n) * n + (n - i) % n;
    let place = vec2<i32>(vec2<u32>(i, j));
    let wrapped = select(place, place - i32(n), place >= vec2<i32>(i32(n / 2u)));
    let k = vec2<f32>(wrapped) * (2.0 * PI / params.bands[band].x);
    let length_k = length(k);
    // The product wraps at whole turns, however long the sea has run.
    let angle = 2.0 * PI * TURN * f32(turns[here] * params.sea.x);
    let turn = vec2<f32>(cos(angle), sin(angle));
    let ahead = turned(amplitude(here), vec2<f32>(turn.x, -turn.y));
    let mirrored = amplitude(opposite);
    let behind = turned(vec2<f32>(mirrored.x, -mirrored.y), turn);
    let h = 0.5 * (ahead + behind);
    let ih = vec2<f32>(-h.y, h.x);
    let unit = select(vec2<f32>(0.0), k / max(length_k, 1e-12), length_k > 0.0);
    // Displaced toward the crests, i k/|k| h, in the orbits the depth widens:
    // times the chop and coth(|k| d).
    let chop = bitcast<f32>(params.sea.z) / tanh(max(min(length_k * bitcast<f32>(params.sea.w), 20.0), 1e-6));
    let dx = ih * unit.x * chop;
    let dz = ih * unit.y * chop;
    let dxx = -h * k.x * unit.x * chop;
    let dzz = -h * k.y * unit.y * chop;
    let dxz = -h * k.y * unit.x * chop;
    let hx = ih * k.x;
    let hz = ih * k.y;
    // Two real fields f and g transform together as f + i g.
    var out: Fields;
    out.a = vec4<f32>(dx.x - h.y, dx.y + h.x, dz.x - dxz.y, dz.y + dxz.x);
    out.b = vec4<f32>(hx.x - hz.y, hx.y + hz.x, dxx.x - dzz.y, dxx.y + dzz.x);
    return out;
}

@compute @workgroup_size(64)
fn cs_rows(@builtin(local_invocation_index) thread: u32, @builtin(workgroup_id) group: vec3<u32>) {
    let n = params.size.x;
    let row = group.x;
    let band = group.y;
    for (var x = thread; x < n; x += THREADS) {
        let wave = fields(band, reversed(x), row);
        line_a[x] = wave.a;
        line_b[x] = wave.b;
    }
    workgroupBarrier();
    pairs(thread);
    workgroupBarrier();
    for (var stage = 0u; stage < 4u; stage++) {
        if stage < params.size.y / 2u {
            butterflies(thread, stage);
        }
        workgroupBarrier();
    }
    for (var x = thread; x < n; x += THREADS) {
        let at = 2u * ((band * n + row) * n + x);
        rows[at] = line_a[x];
        rows[at + 1u] = line_b[x];
    }
}

// The surface over each band's patch, a layer a band, by texel (x, z):
// the displacement (x, y, z) and its cross change; the slopes along x and
// z and the displacement's own changes along them; the slopes' squares,
// whose mips say how rough what they average is, and the cross change.
@group(1) @binding(0) var displacement: texture_storage_2d_array<rgba16float, write>;
@group(1) @binding(1) var gradient: texture_storage_2d_array<rgba16float, write>;
@group(1) @binding(2) var moments: texture_storage_2d_array<rgba16float, write>;

@compute @workgroup_size(64)
fn cs_columns(@builtin(local_invocation_index) thread: u32, @builtin(workgroup_id) group: vec3<u32>) {
    let n = params.size.x;
    let column = group.x;
    let band = group.y;
    for (var z = thread; z < n; z += THREADS) {
        let at = 2u * ((band * n + reversed(z)) * n + column);
        line_a[z] = rows[at];
        line_b[z] = rows[at + 1u];
    }
    workgroupBarrier();
    pairs(thread);
    workgroupBarrier();
    for (var stage = 0u; stage < 4u; stage++) {
        if stage < params.size.y / 2u {
            butterflies(thread, stage);
        }
        workgroupBarrier();
    }
    for (var z = thread; z < n; z += THREADS) {
        let texel = vec2<u32>(column, z);
        let a = line_a[z];
        let b = line_b[z];
        textureStore(displacement, texel, band, vec4<f32>(a.x, a.y, a.z, a.w));
        textureStore(gradient, texel, band, b);
        textureStore(moments, texel, band, vec4<f32>(b.x * b.x, b.y * b.y, a.w, 0.0));
    }
}
