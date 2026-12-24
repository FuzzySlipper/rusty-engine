// Picks points of what glows ahead of the passes that aim rays at it
// (render-wgpu `ray_glow.rs`): each of `GLOW_TILES` tiles holds
// `GLOW_TILE_SAMPLES` of them, spread evenly over all that glows by how much of
// the aim each source and each of its pieces is due. A pixel or a path reads
// its candidates from one tile (`rusty::ray_lights` `glow_sample`), so finding
// them in the list costs the frame once.

#import rusty::ray::{glow_words, ray_indices, ray_params, ray_parts}
#import rusty::ray_hit::{aimed_at, pooled_vec3}
#import rusty::ray_lights::{glow_place, glow_sources, rand_f, rand_vec2f, GlowSample, GlowSource, GLOW_CLOSED, GLOW_FACE, GLOW_SHEET, GLOW_TILE_SAMPLES}
#import rusty::volume::{unpack_cell, volume_grid, VolumeHit}
#import rusty::volume_material::volume_surface

// Of a mesh, where each triangle's share of its area starts, of 2^32; of a
// volume two words a face (render-wgpu `volumes.rs` `GlowingFace`).
@group(2) @binding(3) var<storage, read> glow_pieces: array<u32>;
@group(2) @binding(4) var<storage, read_write> picked: array<GlowSample>;

// The step between two samples' places on their pieces, which spreads any run
// of them evenly (the R2 sequence).
const SPREAD: vec2<f32> = vec2<f32>(0.7548777, 0.5698403);

@compute @workgroup_size(256)
fn pick_glow(@builtin(global_invocation_id) id: vec3<u32>) {
    let at = glow_place(id.y, id.x);
    let frame = u32(ray_params.shape.y) * 0x85EBCA6Bu;
    var tile_rng = (id.y * 0x9E3779B9u) ^ frame;
    let start = rand_vec2f(&tile_rng);
    var rng = (at * 0x9E3779B9u) ^ frame;
    let aim = (f32(id.x) + rand_f(&rng)) / f32(GLOW_TILE_SAMPLES);
    let numbers = fract(start + f32(id.x) * SPREAD);

    // The last source to start by there: one of no share starts where the next
    // does.
    var source_at = 0u;
    var end = arrayLength(&glow_sources);
    while end - source_at > 1u {
        let middle = (source_at + end) / 2u;
        if glow_sources[middle].share.x <= aim {
            source_at = middle;
        } else {
            end = middle;
        }
    }
    let source = glow_sources[source_at];
    // `aim` has 24 bits, too few for a triangle of thousands in one source of
    // hundreds: the rest are drawn.
    let within = clamp((aim - source.share.x + rand_f(&rng) * 5.9604645e-8) / source.share.y, 0.0, 0.99999994);
    let pieces = source.kind.y;
    if source.kind.w != 0u {
        let face = source.kind.z + 2u * min(u32(within * f32(pieces)), pieces - 1u);
        let listed = vec2<u32>(glow_pieces[face], glow_pieces[face + 1u]);
        picked[at] = pick_face(source, listed, source.share.y / f32(pieces), numbers);
        return;
    }
    let wanted = u32(within * 4294967296.0);
    var triangle = 0u;
    end = pieces;
    while end - triangle > 1u {
        let middle = (triangle + end) / 2u;
        if glow_pieces[source.kind.z + middle] <= wanted {
            triangle = middle;
        } else {
            end = middle;
        }
    }
    // The last ends where 2^32 is 0 again.
    var next = 0u;
    if triangle + 1u < pieces {
        next = glow_pieces[source.kind.z + triangle + 1u];
    }
    let share = next - glow_pieces[source.kind.z + triangle];
    let chance = select(f32(share) / 4294967296.0, 1.0, share == 0u);
    var kind = GLOW_SHEET;
    if source.share.z != 0.0 {
        kind = GLOW_CLOSED + source_at;
    }
    picked[at] = pick_triangle(source, triangle, source.share.y * chance, numbers, kind);
}

// The point of the mesh's `triangle` that two numbers in [0, 1) pick, uniform
// over it, the triangle picked by `chance`.
fn pick_triangle(source: GlowSource, triangle: u32, chance: f32, numbers: vec2<f32>, kind: u32) -> GlowSample {
    let part = ray_parts[source.kind.x];
    let first = part.slots.x + triangle * 3u;
    var corners: array<vec3<f32>, 3>;
    for (var corner = 0u; corner < 3u; corner++) {
        let local = vec4<f32>(pooled_vec3(part.slots.y + ray_indices[first + corner], 0u), 1.0);
        corners[corner] = vec3<f32>(dot(source.row_x, local), dot(source.row_y, local), dot(source.row_z, local));
    }
    var random = numbers;
    if random.x + random.y > 1.0 {
        random = 1.0 - random;
    }
    let along = corners[1] - corners[0];
    let across = corners[2] - corners[0];
    let edges = cross(along, across) * select(1.0, source.share.z, source.share.z != 0.0);
    let wide = length(edges);
    let words = glow_words(edges / max(wide, 1e-12), part.emission.rgb);
    return GlowSample(
        corners[0] + along * random.x + across * random.y,
        0.5 * wide / chance,
        words.x,
        words.y,
        kind,
        aimed_at(part, part.emission.rgb),
    );
}

// The point of a voxel volume's glowing face `listed` that two numbers in
// [0, 1) pick, the face picked by `chance`, with the light a ray that meets it
// there finds (`resolve_volume`).
fn pick_face(source: GlowSource, listed: vec2<u32>, chance: f32, numbers: vec2<f32>) -> GlowSample {
    let part = ray_parts[source.kind.x];
    let axis = (listed.y & 7u) >> 1u;
    let up = (listed.y & 1u) == 0u;
    let u = (axis + 1u) % 3u;
    let v = (axis + 2u) % 3u;
    let cell = unpack_cell(listed.x);
    var point = vec3<f32>(cell);
    point[axis] += select(0.0, 1.0, up);
    point[u] += numbers.x;
    point[v] += numbers.y;
    let side = select(-1.0, 1.0, up);
    var normal = vec3<f32>(0.0);
    normal[axis] = side;
    let still = vec3<f32>(0.0);
    let hit = VolumeHit(true, cell, axis, side, 0.0, point, listed.y >> 3u, false, false);
    let emission = volume_surface(volume_grid(part.slots), hit, normal, still, still, part.tile.xyz).surface.emission;
    let place = vec4<f32>(point, 1.0);
    let edge_u = vec3<f32>(source.row_x[u], source.row_y[u], source.row_z[u]);
    let edge_v = vec3<f32>(source.row_x[v], source.row_y[v], source.row_z[v]);
    let out = vec3<f32>(source.row_x[axis], source.row_y[axis], source.row_z[axis]) * side;
    let edges = cross(edge_u, edge_v);
    let area = length(edges);
    let words = glow_words(edges * sign(dot(edges, out)) / max(area, 1e-12), emission);
    return GlowSample(
        vec3<f32>(dot(source.row_x, place), dot(source.row_y, place), dot(source.row_z, place)),
        area / chance,
        words.x,
        words.y,
        GLOW_FACE,
        aimed_at(part, emission),
    );
}
