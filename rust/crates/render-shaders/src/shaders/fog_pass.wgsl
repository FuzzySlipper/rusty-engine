// The volumetric fog over a world view's solid surfaces and its background
// (render-wgpu `volumetric_fog.rs`), once they and all that reads them are
// drawn and before anything blends over them (`rusty::fog_reach`): each
// sample of the linear HDR target is dimmed by the fog's transmittance and
// lit by the light the fog scatters toward the camera, and the fog covers the
// background, which holds nothing yet, by its opacity. Premultiplied "over"
// does both.

#import rusty::depth::depth_empty
#import rusty::view::frame
#import rusty::fog_reach::{distance_at, fog_to}

@group(2) @binding(30) var scene_depth: texture_depth_2d;
@group(2) @binding(31) var scene_depth_multisampled: texture_depth_multisampled_2d;

// A surface reads the grid a cell nearer than itself, so a cell it cuts
// through, partly behind it (and lit there, past a wall's shadow), does not
// leak in as rings.
const SURFACE_BIAS: f32 = 1.0;

fn fog_over(position: vec2<f32>, z: f32) -> vec4<f32> {
    var distance = frame.volumetric_fog.x;
    if !depth_empty(z) {
        distance = distance_at(position, z);
    }
    let fog = fog_to(position, distance, SURFACE_BIAS);
    return vec4<f32>(fog.rgb, 1.0 - fog.a);
}

struct Cover {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) turn: u32,
};

// The whole view, `turn` times over (`fs_fog_multisampled`).
@vertex
fn vs_fog(@builtin(vertex_index) index: u32, @builtin(instance_index) turn: u32) -> Cover {
    let xy = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u)) * 2.0 - 1.0;
    return Cover(vec4<f32>(xy, 0.0, 1.0), turn);
}

@fragment
fn fs_fog(in: Cover) -> @location(0) vec4<f32> {
    return fog_over(in.position.xy, textureLoad(scene_depth, vec2<i32>(in.position.xy), 0));
}

// The most depths of a pixel's samples that are fogged apart: the last turn
// takes every sample left.
const TURNS: u32 = 3u;
// Samples whose depths differ by a smaller share stand as far off: less than
// a cell apart.
const ALIKE: f32 = 0.02;

struct Samples {
    @location(0) color: vec4<f32>,
    @builtin(sample_mask) mask: u32,
};

// Each turn fogs the samples of a pixel at one depth: inside a surface the
// first takes them all, and the others nothing.
@fragment
fn fs_fog_multisampled(in: Cover) -> Samples {
    let pixel = vec2<i32>(in.position.xy);
    let samples = textureNumSamples(scene_depth_multisampled);
    var left = (1u << samples) - 1u;
    var out: Samples;
    var z = 0.0;
    for (var turn = 0u; turn <= in.turn; turn++) {
        if left == 0u {
            discard;
            return out;
        }
        z = textureLoad(scene_depth_multisampled, pixel, i32(countTrailingZeros(left)));
        out.mask = 0u;
        for (var sample = 0u; sample < samples; sample++) {
            let own = textureLoad(scene_depth_multisampled, pixel, i32(sample));
            if (left & (1u << sample)) != 0u && (turn + 1u == TURNS || abs(own - z) <= ALIKE * max(own, z)) {
                out.mask |= 1u << sample;
            }
        }
        left &= ~out.mask;
    }
    out.color = fog_over(in.position.xy, z);
    return out;
}
