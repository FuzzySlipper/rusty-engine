#define_import_path rusty::polar

// The rotation nearest a 3×3 matrix: the orthogonal factor of its polar
// decomposition m = R·P, P symmetric. A skinned splat's joints blend
// linearly (`splat_common` `blended_rows`); where they turn apart the blend
// shears and shrinks, and R is the turn without either, so a Gaussian keeps
// its shape and a card its size and the normal they carry stays a unit
// vector at a right angle to them (#11886).
//
// Newton's iteration X ← (γX + X⁻ᵀ/γ) / 2, γ = |det X|^(−1/3), which
// converges quadratically from any invertible m and takes a rotation times
// a scale to the rotation in one step: a Gaussian whose joints agree stops
// after it. A 90° bend between two joints takes three steps, a 170° one
// five. A blend that collapses (its determinant near zero, two joints
// turned half a turn apart) has no rotation of its own and keeps its
// columns' directions.
fn polar_rotation(m: mat3x3<f32>) -> mat3x3<f32> {
    var x = m;
    for (var step = 0; step < 6; step++) {
        // X⁻ᵀ · det X: its columns the crossed pairs of X's.
        let cofactor = mat3x3<f32>(cross(x[1], x[2]), cross(x[2], x[0]), cross(x[0], x[1]));
        let det = dot(x[0], cofactor[0]);
        if abs(det) < 1e-12 {
            return mat3x3<f32>(
                x[0] / max(length(x[0]), 1e-8),
                x[1] / max(length(x[1]), 1e-8),
                x[2] / max(length(x[2]), 1e-8),
            );
        }
        let scale = pow(abs(det), -1.0 / 3.0);
        let next = (x * scale + cofactor * (1.0 / (scale * det))) * 0.5;
        let change = (next[0] - x[0]) * (next[0] - x[0]) + (next[1] - x[1]) * (next[1] - x[1])
            + (next[2] - x[2]) * (next[2] - x[2]);
        x = next;
        // The error left after a step is about its change squared.
        if change.x + change.y + change.z < 1e-6 {
            break;
        }
    }
    return x;
}
