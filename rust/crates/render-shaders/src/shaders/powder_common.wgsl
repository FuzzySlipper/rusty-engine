// Powder smoke (render-wgpu `powder.rs`): what its cells hold and where they
// are. Boxes of cells, from the finest to the coarsest, are in one texture,
// stacked along its depth: some round the eye, one over all of the smoke.

#define_import_path rusty::powder

const LEVELS: u32 = 5u;
const CELLS: vec3<u32> = vec3<u32>(64u, 32u, 64u);
// Cells to a brick's side, and a box's bricks.
const BRICK: u32 = 8u;
const BRICKS: vec3<u32> = vec3<u32>(8u, 4u, 8u);
const BOX_BRICKS: u32 = 256u;

struct Level {
    // xyz: its low corner; w: the side of a cell, metres.
    corner: vec4<f32>,
    // The same in the frame before.
    before: vec4<f32>,
};

struct Powder {
    levels: array<Level, 5>,
    // rgb: the share of light the smoke scatters; w: how much of it goes
    // on forward (Henyey-Greenstein).
    albedo: vec4<f32>,
    // x: the stirrers; y: seconds since the frame before; z: 1 where the
    // cells of the frame before hold; w: this frame's phase of the steps, or
    // 1 for a still.
    now: vec4<f32>,
    // xyz: how far the wind has taken smoke at two metres' height, metres;
    // w: how strongly its thickness billows.
    drifted: vec4<f32>,
    // xyz: the wind, metres per second; w: no smoke is further from the eye.
    wind: vec4<f32>,
    // The frame before: its view and eye, and the weight of its picture.
    previous_view_proj: mat4x4<f32>,
    previous_eye: vec4<f32>,
    // xy: the reduced picture's size, zw: one over the view's.
    size: vec4<f32>,
    // The view's place in its target: xy its first pixel, zw its size.
    viewport: vec4<f32>,
    // xyz: where one is; w: its radius. Then its velocity, and how much it
    // clears.
    stirrers: array<vec4<f32>, 64>,
};

@group(1) @binding(0) var<uniform> powder: Powder;
@group(1) @binding(5) var smooth_sampler: sampler;
// x: the smoke's thickness, per metre; y: that its billows are told by; w:
// how far it is parted.
@group(1) @binding(6) var cells: texture_3d<f32>;

// Where `p` is in box `level`, in cells.
fn box_place(level: u32, p: vec3<f32>) -> vec3<f32> {
    let corner = powder.levels[level].corner;
    return (p - corner.xyz) / corner.w;
}

// The finest box from `least` on that holds `p`, `margin` cells inside its
// sides, or LEVELS.
fn box_of(p: vec3<f32>, least: u32, margin: f32) -> u32 {
    for (var level = least; level < LEVELS; level += 1u) {
        let at = box_place(level, p);
        if all(at > vec3<f32>(margin)) && all(at < vec3<f32>(CELLS) - margin) {
            return level;
        }
    }
    return LEVELS;
}

// Where a place of box `level`, in cells, is in the texture.
fn texel(level: u32, at: vec3<f32>) -> vec3<f32> {
    let inside = clamp(at, vec3<f32>(0.5), vec3<f32>(CELLS) - 0.5);
    return vec3<f32>(inside.xy, inside.z + f32(level * CELLS.z)) / vec3<f32>(vec2<f32>(CELLS.xy), f32(CELLS.z * LEVELS));
}

// The smoke at `p`, per metre, from box `least` on.
fn smoke_at(p: vec3<f32>, least: u32) -> f32 {
    let level = box_of(p, least, 0.5);
    if level >= LEVELS {
        return 0.0;
    }
    return textureSampleLevel(cells, smooth_sampler, texel(level, box_place(level, p)), 0.0).x;
}

// The smoke between `p` and `far` metres on, in steps that grow.
fn smoke_toward(p: vec3<f32>, way: vec3<f32>, far: f32, level: u32, steps: u32) -> f32 {
    var step = powder.levels[level].corner.w;
    var at = 0.0;
    var taken = 0.0;
    for (var index = 0u; index < steps && at < far; index += 1u) {
        let long = min(step, far - at);
        // Where a step is all smoke, what is seen of it is its skin, which has
        // little over it.
        taken += min(smoke_at(p + way * (at + 0.5 * long), level) * long, 3.0);
        at += long;
        step *= 1.7;
    }
    return taken;
}
