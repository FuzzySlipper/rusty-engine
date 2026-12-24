// A heightfield tile's page (`rusty::terrain`) made from its samples
// (render-wgpu `terrain_pages.rs`): each vertex's normal from its padded
// neighbours, where it morphs to on the coarser ring's surface, each cell's
// diagonal and whether it draws, and whose material its triangles are. The
// arithmetic is `svc_heightfield`'s.

#import rusty::terrain::{
    pack_tint, pack_upward, TERRAIN_ACROSS, TERRAIN_DATA, TERRAIN_DETAIL, TERRAIN_DOWN, TERRAIN_DRAWN, TERRAIN_FALLING, TERRAIN_HOLE,
    TERRAIN_WEIGHTS,
}

// One tile's words (`terrain_pages::Job`): the numbers below, then its
// samples from the words the offsets name; an offset of 0 is a stream it has
// none of.
struct Job {
    base: u32,
    // Cells, and the page's flags.
    cells: u32,
    width: f32,
    skirt: f32,
    stride: u32,
    // Whether it is the water's page.
    water_page: u32,
    ratio: u32,
    coarser_cells: u32,
    offset: vec2<u32>,
    heights: u32,
    coarser_heights: u32,
    water: u32,
    coarser_water: u32,
    colors: u32,
    weights: u32,
    materials: u32,
    data: u32,
    // The tile's materials in order, and how many.
    owners: u32,
    owner_count: u32,
    samples: array<u32>,
};

@group(0) @binding(0) var<storage, read> job: Job;
// The texture its page starts in, and the next.
@group(0) @binding(1) var pages: texture_storage_2d<rgba32uint, write>;
@group(0) @binding(2) var pages_after: texture_storage_2d<rgba32uint, write>;

fn write_texel(at: u32, texel: vec4<u32>) {
    let line = at / TERRAIN_ACROSS;
    let place = vec2<u32>(at % TERRAIN_ACROSS, line % TERRAIN_DOWN);
    if line / TERRAIN_DOWN == job.base / TERRAIN_ACROSS / TERRAIN_DOWN {
        textureStore(pages, place, texel);
    } else {
        textureStore(pages_after, place, texel);
    }
}

// A square of heights with one more sample on every side.
struct Grid {
    start: u32,
    cells: u32,
    width: f32,
};

fn height_at(grid: Grid, at: vec2<i32>) -> f32 {
    let place = vec2<u32>(at + 1);
    return bitcast<f32>(job.samples[grid.start + place.y * (grid.cells + 3u) + place.x]);
}

fn slope(before: f32, here: f32, after: f32, width: f32) -> f32 {
    let has_before = before > TERRAIN_HOLE;
    let has_after = after > TERRAIN_HOLE;
    var rise = 0.0;
    if has_before && has_after {
        rise = (after - before) / 2.0;
    } else if has_after {
        rise = after - here;
    } else if has_before {
        rise = here - before;
    }
    return rise / width;
}

fn normal_at(grid: Grid, at: vec2<i32>) -> vec3<f32> {
    let here = height_at(grid, at);
    if here <= TERRAIN_HOLE {
        return vec3<f32>(0.0, 1.0, 0.0);
    }
    let x = slope(height_at(grid, at - vec2<i32>(1, 0)), here, height_at(grid, at + vec2<i32>(1, 0)), grid.width);
    let z = slope(height_at(grid, at - vec2<i32>(0, 1)), here, height_at(grid, at + vec2<i32>(0, 1)), grid.width);
    return vec3<f32>(-x, 1.0, -z) / sqrt(x * x + 1.0 + z * z);
}

// The heights of a cell's corners a, b, c, d.
fn corners_of(grid: Grid, cell: vec2<i32>) -> vec4<f32> {
    return vec4<f32>(
        height_at(grid, cell),
        height_at(grid, cell + vec2<i32>(1, 0)),
        height_at(grid, cell + vec2<i32>(0, 1)),
        height_at(grid, cell + vec2<i32>(1, 1)),
    );
}

fn falls(h: vec4<f32>) -> bool {
    return abs(h.x - h.w) <= abs(h.y - h.z);
}

fn corner_weights(falling: bool, at: vec2<f32>) -> vec4<f32> {
    let u = at.x;
    let v = at.y;
    if falling {
        if v >= u {
            return vec4<f32>(1.0 - v, 0.0, v - u, u);
        }
        return vec4<f32>(1.0 - u, u - v, 0.0, v);
    }
    if u + v <= 1.0 {
        return vec4<f32>(1.0 - u - v, u, v, 0.0);
    }
    return vec4<f32>(0.0, 1.0 - v, 1.0 - u, u + v - 1.0);
}

struct Goal {
    // Height change by the morph's end.
    change: f32,
    normal: vec3<f32>,
};

// Where a vertex of height `here` and normal `normal` goes on `grid`, the
// coarser ring's ground or water over `ground`'s triangles: nowhere, where a
// corner that carries it is a hole.
fn goal_on(grid: Grid, ground: Grid, vertex: vec2<u32>, here: f32, normal: vec3<f32>) -> Goal {
    let still = Goal(0.0, normal);
    let units = job.offset + vertex;
    let whole = units / job.ratio;
    let part = units % job.ratio;
    // On a cell's near side where it falls between two, and past the last
    // cell on its far side.
    let last = whole >= vec2<u32>(grid.cells);
    if any(last & (part != vec2<u32>(0u))) || any(whole > vec2<u32>(grid.cells)) {
        return still;
    }
    let cell = vec2<i32>(select(whole, vec2<u32>(grid.cells - 1u), last));
    let across = select(vec2<f32>(part) / f32(job.ratio), vec2<f32>(1.0), last);
    let within = all(across > vec2<f32>(0.0)) && all(across < vec2<f32>(1.0));
    let floor_heights = corners_of(ground, cell);
    let heights = corners_of(grid, cell);
    let weights = corner_weights(falls(floor_heights), across);
    var height = 0.0;
    var goal = vec3<f32>(0.0);
    for (var corner = 0u; corner < 4u; corner++) {
        let weight = weights[corner];
        if weight == 0.0 && !within {
            continue;
        }
        if heights[corner] <= TERRAIN_HOLE || floor_heights[corner] <= TERRAIN_HOLE {
            return still;
        }
        height += heights[corner] * weight;
        goal += normal_at(grid, cell + vec2<i32>(i32(corner & 1u), i32(corner >> 1u))) * weight;
    }
    return Goal(height - here, normalize(goal));
}

// A vertex's material as a place in the tile's list, which is in order.
fn owner_of(vertex: vec2<u32>) -> u32 {
    if job.materials == 0u {
        return 0u;
    }
    let material = job.samples[job.materials + vertex.y * ((job.cells & 0xffffu) + 1u) + vertex.x];
    var low = 0u;
    var high = job.owner_count;
    while low + 1u < high {
        let middle = (low + high) / 2u;
        if job.samples[job.owners + middle] <= material {
            low = middle;
        } else {
            high = middle;
        }
    }
    return low;
}

// The one most of a triangle's corners have, else the highest
// (`svc_heightfield::triangle_material`).
fn vote(corners: vec3<u32>) -> u32 {
    if corners.x == corners.y || corners.x == corners.z {
        return corners.x;
    }
    if corners.y == corners.z {
        return corners.y;
    }
    return max(max(corners.x, corners.y), corners.z);
}

@compute @workgroup_size(8, 8)
fn cs_derive(@builtin(global_invocation_id) id: vec3<u32>) {
    let cells = job.cells & 0xffffu;
    let side = cells + 1u;
    let vertex = id.xy;
    if any(vertex >= vec2<u32>(side)) {
        return;
    }
    if all(vertex == vec2<u32>(0u)) {
        write_texel(job.base, vec4<u32>(job.cells, bitcast<u32>(job.width), bitcast<u32>(job.skirt), job.stride));
        // No cell of it is drawn as patches (`rusty::ground_patch`).
        write_texel(job.base + 1u + side * side * job.stride, vec4<u32>(0u));
    }
    let index = vertex.y * side + vertex.x;
    let place = vec2<i32>(vertex);
    let ground = Grid(job.heights, cells, job.width);
    let coarser = Grid(job.coarser_heights, job.coarser_cells, job.width * f32(job.ratio));
    let height = height_at(ground, place);
    let normal = normal_at(ground, place);
    var goal = Goal(0.0, normal);
    if job.ratio != 0u && height > TERRAIN_HOLE {
        goal = goal_on(coarser, coarser, vertex, height, normal);
    }
    // The cell at the vertex's far side, where there is one.
    let has_cell = all(vertex < vec2<u32>(cells));
    var bits = 0u;
    var falling = false;
    if has_cell {
        let heights = corners_of(ground, place);
        falling = falls(heights);
        bits = select(0u, TERRAIN_FALLING, falling);
        if all(heights > vec4<f32>(TERRAIN_HOLE)) {
            bits |= TERRAIN_DRAWN;
        }
    }
    let at = job.base + 1u + index * job.stride;
    if job.water_page != 0u {
        let water = Grid(job.water, cells, job.width);
        let level = height_at(water, place);
        let up = normal_at(water, place);
        var rise = Goal(0.0, up);
        if job.coarser_water != 0u && level > TERRAIN_HOLE {
            rise = goal_on(Grid(job.coarser_water, job.coarser_cells, coarser.width), coarser, vertex, level, up);
        }
        if has_cell && !all(corners_of(water, place) > vec4<f32>(TERRAIN_HOLE)) {
            bits &= ~TERRAIN_DRAWN;
        }
        write_texel(at, vec4<u32>(bitcast<u32>(level), bitcast<u32>(rise.change), pack_upward(up) | bits, pack_upward(rise.normal)));
        write_texel(at + 1u, vec4<u32>(bitcast<u32>(level - height), bitcast<u32>(rise.change - goal.change), 0u, 0u));
        if (job.cells & TERRAIN_DATA) != 0u {
            let data = job.data + index * 4u;
            write_texel(at + 2u, vec4<u32>(job.samples[data], job.samples[data + 1u], job.samples[data + 2u], job.samples[data + 3u]));
        }
        return;
    }
    write_texel(at, vec4<u32>(bitcast<u32>(height), bitcast<u32>(goal.change), pack_upward(normal) | bits, pack_upward(goal.normal)));
    var next = at + 1u;
    if (job.cells & TERRAIN_DETAIL) != 0u {
        var color = vec4<f32>(1.0);
        if job.colors != 0u {
            let from_word = job.colors + index * 4u;
            color = bitcast<vec4<f32>>(vec4<u32>(job.samples[from_word], job.samples[from_word + 1u], job.samples[from_word + 2u], job.samples[from_word + 3u]));
        }
        let own = owner_of(vertex);
        var owners = 0u;
        if has_cell {
            let b = owner_of(vertex + vec2<u32>(1u, 0u));
            let c = owner_of(vertex + vec2<u32>(0u, 1u));
            let d = owner_of(vertex + vec2<u32>(1u, 1u));
            let first = select(vec3<u32>(own, c, b), vec3<u32>(own, c, d), falling);
            let second = select(vec3<u32>(b, c, d), vec3<u32>(own, d, b), falling);
            owners = vote(first) | (vote(second) << 12u);
        }
        write_texel(next, vec4<u32>(pack_tint(color), owners, own));
        next += 1u;
    }
    if (job.cells & TERRAIN_WEIGHTS) != 0u {
        let weights = job.weights + index * 4u;
        write_texel(next, vec4<u32>(job.samples[weights], job.samples[weights + 1u], job.samples[weights + 2u], job.samples[weights + 3u]));
    }
}
