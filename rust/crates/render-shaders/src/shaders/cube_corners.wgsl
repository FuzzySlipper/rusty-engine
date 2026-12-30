// The corners of a mesh of cubes' faces, for the build of what the ray scene
// holds of it (render-wgpu `cube_corners.rs`).

#import rusty::cubes::{cube_place, CUBE_HEADER}

@group(0) @binding(2) var<storage, read> cube_pages: array<vec4<u32>>;

struct Job {
    // The mesh's first 64-byte block.
    mesh: u32,
    // The first of the faces to read, and how many.
    first: u32,
    faces: u32,
    // The first of the corners to write.
    at: u32,
};

@group(0) @binding(0) var<uniform> job: Job;
// Three floats a corner, four corners a face.
@group(0) @binding(1) var<storage, read_write> corners: array<f32>;

@compute @workgroup_size(64)
fn cs_corners(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= job.faces {
        return;
    }
    let index = job.first + id.x;
    let first = job.mesh << 2u;
    let pair = cube_pages[first + CUBE_HEADER + (index >> 1u)];
    let face = select(pair.xy, pair.zw, (index & 1u) != 0u);
    let header = cube_pages[first];
    let base = vec3<f32>(bitcast<vec3<i32>>(header.xyz));
    for (var corner = 0u; corner < 4u; corner++) {
        let along = select(0.0, 1.0, corner == 1u || corner == 2u);
        let place = (base + cube_place(face, along, f32(corner >> 1u))) * bitcast<f32>(header.w);
        let at = (job.at + id.x * 4u + corner) * 3u;
        corners[at] = place.x;
        corners[at + 1u] = place.y;
        corners[at + 2u] = place.z;
    }
}
