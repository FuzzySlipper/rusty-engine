// The sun's traced shadow on particles the scene lights (render-wgpu
// `ray_particles.rs`), after a view's rows are laid out (`particles.wgsl`
// `cs_rows`) and before they draw: rays from each toward the sun, one from
// the middle of each quarter of a billboard, or one from the middle of a
// cube. Which find it hidden goes into the row, a bit a quarter in the
// order of the quad's corners, and `effects.wgsl` lights each corner by its
// quarter's.

#import rusty::ray::{ray_clear, RAY_FAR}

struct Run {
    // xyz: toward the sun.
    toward: vec4<f32>,
    // x: the run's first row; y: its draw; z: 1 for cubes.
    rows: vec4<u32>,
};

@group(0) @binding(0) var<uniform> run: Run;
// `INSTANCE` vectors a row (`effects.wgsl` `ParticleIn`).
@group(0) @binding(1) var<storage, read_write> instances: array<vec4<f32>>;
// `ARGS` words a draw, the second its instances (`particles.wgsl`).
@group(0) @binding(2) var<storage, read> draws: array<u32>;

const INSTANCE: u32 = 6u;
const ARGS: u32 = 5u;
const EVERY_QUARTER: u32 = 15u;

fn hidden(place: vec3<f32>) -> bool {
    return !ray_clear(place, run.toward.xyz, RAY_FAR);
}

@compute @workgroup_size(64)
fn cs_sun(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= draws[run.rows.y * ARGS + 1u] {
        return;
    }
    let row = (run.rows.x + id.x) * INSTANCE;
    let center = instances[row];
    var shaded = 0u;
    // One as large on the screen however far it is has no place for its
    // corners but its middle's.
    if run.rows.z == 1u || center.w < 0.5 {
        shaded = select(0u, EVERY_QUARTER, hidden(center.xyz));
    } else {
        let across = 0.5 * instances[row + 2u].xyz;
        let up = 0.5 * instances[row + 3u].xyz;
        // Left out by `cs_rows`.
        if all(across == vec3<f32>(0.0)) && all(up == vec3<f32>(0.0)) {
            return;
        }
        for (var quarter = 0u; quarter < 4u; quarter++) {
            let side = vec2<f32>(vec2<u32>(quarter & 1u, quarter >> 1u)) * 2.0 - 1.0;
            let place = center.xyz + side.x * across + side.y * up;
            shaded |= select(0u, 1u << quarter, hidden(place));
        }
    }
    instances[row + 4u].z = f32(shaded);
}
