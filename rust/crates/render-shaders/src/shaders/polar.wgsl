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
// after it. A 90° bend between two joints takes three steps, a 179.95° one
// six. m must keep its orientation (`blend_turn`): from a determinant below
// zero it converges to a reflection.
fn polar_rotation(m: mat3x3<f32>) -> mat3x3<f32> {
    var x = m;
    for (var step = 0; step < 6; step++) {
        // X⁻ᵀ · det X: its columns the crossed pairs of X's.
        let cofactor = mat3x3<f32>(cross(x[1], x[2]), cross(x[2], x[0]), cross(x[0], x[1]));
        let det = dot(x[0], cofactor[0]);
        if abs(det) < 1e-12 {
            break;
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

// The turn of a blend of joints: the rotation nearest `blend`, or, where the
// blend keeps no orientation of its own, that of `heaviest`, the joint
// weighed most in it. Joints a half turn apart at equal weights blend to a
// singular matrix (identity and a half turn about x to diag(1, 0, 0)), and
// three half turns about x, y and z to −I/3, turned inside out: neither has a
// nearest rotation that would not flatten a splat or mirror it (#11886).
// Its determinant must stand above a hundred-thousandth of a rotation's at
// the blend's size, which two joints at equal weights pass up to a 179.8°
// bend.
fn blend_turn(blend: mat3x3<f32>, heaviest: mat3x3<f32>) -> mat3x3<f32> {
    let size = (dot(blend[0], blend[0]) + dot(blend[1], blend[1]) + dot(blend[2], blend[2])) / 3.0;
    if determinant(blend) > 1e-5 * size * sqrt(size) {
        return polar_rotation(blend);
    }
    return polar_rotation(heaviest);
}
