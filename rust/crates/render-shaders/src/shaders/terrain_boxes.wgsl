// The boxes a heightfield page is to the ray scene (render-wgpu
// `ray_scene.rs`): one for each block of its cells, from the least to the
// greatest height its vertices have anywhere in their morph. A block with
// nothing of the part's material in it is no box.

#import rusty::terrain::{terrain_texel, TERRAIN_DETAIL, TERRAIN_DRAWN}

struct Job {
    // The page's first texel, and the material's place in it.
    base: u32,
    owner: u32,
    // Its first box.
    first: u32,
    // Its blocks along a side.
    blocks: u32,
    // The bits of what is not a number, which a shader cannot spell.
    nothing: u32,
};

@group(0) @binding(0) var<uniform> job: Job;
// Six floats a box: its least corner, then its greatest.
@group(0) @binding(1) var<storage, read_write> boxes: array<f32>;

// `rusty::terrain_ray::TERRAIN_BLOCK`.
const BLOCK: u32 = 4u;

@compute @workgroup_size(8, 8)
fn cs_boxes(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= vec2<u32>(job.blocks)) {
        return;
    }
    let header = terrain_texel(job.base);
    let cells = header.x & 0xffffu;
    let width = bitcast<f32>(header.y);
    let row = (cells + 1u) * header.w;
    let detailed = (header.x & TERRAIN_DETAIL) != 0u;
    let low = id.xy * BLOCK;
    let high = min(low + BLOCK, vec2<u32>(cells));
    var drawn = false;
    var range = vec2<f32>(3.4e38, -3.4e38);
    for (var z = low.y; z < high.y; z++) {
        for (var x = low.x; x < high.x; x++) {
            let at = job.base + 1u + z * row + x * header.w;
            let near = terrain_texel(at);
            if (near.z & TERRAIN_DRAWN) == 0u {
                continue;
            }
            if detailed {
                let owners = terrain_texel(at + 1u).z;
                if (owners & 0xfffu) != job.owner && ((owners >> 12u) & 0xfffu) != job.owner {
                    continue;
                }
            }
            drawn = true;
            let right = terrain_texel(at + header.w);
            let far = terrain_texel(at + row);
            let across = terrain_texel(at + row + header.w);
            let heights = bitcast<vec4<f32>>(vec4<u32>(near.x, right.x, far.x, across.x));
            let goals = heights + bitcast<vec4<f32>>(vec4<u32>(near.y, right.y, far.y, across.y));
            let lows = min(heights, goals);
            let highs = max(heights, goals);
            range = vec2<f32>(
                min(range.x, min(min(lows.x, lows.y), min(lows.z, lows.w))),
                max(range.y, max(max(highs.x, highs.y), max(highs.z, highs.w))),
            );
        }
    }
    let at = (job.first + id.y * job.blocks + id.x) * 6u;
    // Room for the last bits a walk of the cells may round by.
    let room = 1e-4 * (width * f32(cells) + max(abs(range.x), abs(range.y)));
    let least_corner = vec3<f32>(f32(low.x) * width, range.x, f32(low.y) * width) - room;
    let most_corner = vec3<f32>(f32(high.x) * width, range.y, f32(high.y) * width) + room;
    // A box whose x is no number is never met.
    boxes[at] = select(bitcast<f32>(job.nothing), least_corner.x, drawn);
    boxes[at + 1u] = least_corner.y;
    boxes[at + 2u] = least_corner.z;
    boxes[at + 3u] = most_corner.x;
    boxes[at + 4u] = most_corner.y;
    boxes[at + 5u] = most_corner.z;
}
