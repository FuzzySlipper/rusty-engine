// Rays walked through one voxel volume (`rusty::volume`): each ray's first
// solid cell, or with cells that can be seen through (MASK) one of the faces
// it meets, for tests that compare the walk with a plain one.

#import rusty::volume::{volume_grid, volume_trace, volume_sight, volume_next, volume_corner_light, VolumeHit}

struct Ray {
    // A point the ray passes through, in cells, and the time it starts at
    // (w), along `direction` from there; whether it sees out of the solid
    // cells it starts in (w odd), and after how many faces the one asked for
    // comes (w's half).
    point: vec4<f32>,
    direction: vec4<f32>,
};

struct Hit {
    // The cell, and the axis of the face the ray entered it by (3 for none).
    cell: vec3<i32>,
    axis: u32,
    // The hit's point; w its time.
    point: vec4<f32>,
    // Its palette entry, and 1 for a hit.
    entry: u32,
    found: u32,
    side: f32,
    // How light the corners around it leave it.
    light: f32,
};

struct Volume {
    // `Part.palette` of the volume.
    words: vec4<u32>,
};

@group(0) @binding(0) var<uniform> walked: Volume;
@group(0) @binding(1) var<storage, read> rays: array<Ray>;
@group(0) @binding(2) var<storage, read_write> hits: array<Hit>;

@compute @workgroup_size(64)
fn cs_walk(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= arrayLength(&rays) {
        return;
    }
    let ray = rays[id.x];
    let grid = volume_grid(walked.words);
    let asked = u32(ray.direction.w);
    let sees_out = (asked & 1u) != 0u;
#ifdef SEEN_THROUGH
    var sight = volume_sight(grid, ray.point.xyz, ray.direction.xyz, ray.point.w, sees_out);
    var hit: VolumeHit;
    for (var face = 0u; face <= asked >> 1u; face++) {
        hit = volume_next(grid, ray.point.xyz, ray.direction.xyz, &sight);
    }
#else
    let hit = volume_trace(grid, ray.point.xyz, ray.direction.xyz, ray.point.w, sees_out);
#endif
    hits[id.x] = Hit(hit.cell, hit.axis, vec4<f32>(hit.point, hit.time), hit.entry, u32(hit.found), hit.side,
        volume_corner_light(grid, hit));
}
