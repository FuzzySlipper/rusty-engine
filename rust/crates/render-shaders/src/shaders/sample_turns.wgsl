#define_import_path rusty::sample_turns

// What is laid over a multisampled view by its depth is drawn over it `TURNS`
// times, each time over the samples of a pixel that stand equally far off:
// at an edge both what is before it and what is behind have their own.

// The most depths of a pixel's samples that are told apart: the last turn
// takes every sample left. render-wgpu `volumetric_fog::PASS_TURNS`.
const TURNS: u32 = 3u;
// Samples whose depths differ by a smaller share stand as far off: less than
// a cell of the fog's apart.
const ALIKE: f32 = 0.02;

struct Turn {
    z: f32,
    // None: no sample is left for it.
    mask: u32,
};

// Each turn takes the samples of a pixel at one depth: inside a surface the
// first takes them all, and the others nothing.
fn turn_of(depths: texture_depth_multisampled_2d, pixel: vec2<i32>, turn: u32) -> Turn {
    let samples = textureNumSamples(depths);
    var left = (1u << samples) - 1u;
    var out = Turn(0.0, 0u);
    for (var at = 0u; at <= turn; at++) {
        if left == 0u {
            return Turn(0.0, 0u);
        }
        out.z = textureLoad(depths, pixel, i32(countTrailingZeros(left)));
        out.mask = 0u;
        for (var sample = 0u; sample < samples; sample++) {
            let own = textureLoad(depths, pixel, i32(sample));
            if (left & (1u << sample)) != 0u && (at + 1u == TURNS || abs(own - out.z) <= ALIKE * max(own, out.z)) {
                out.mask |= 1u << sample;
            }
        }
        left &= ~out.mask;
    }
    return out;
}
