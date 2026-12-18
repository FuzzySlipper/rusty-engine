#define_import_path rusty::polar

// The rotation nearest a 3×3 matrix: the orthogonal factor of its polar
// decomposition m = R·P, P symmetric. A skinned splat's joints blend
// linearly (`splat_common` `blended_rows`); where they turn apart the blend
// shears and shrinks, and R is the turn without either, so a Gaussian keeps
// its shape and a card its size and the normal they carry stays a unit
// vector at a right angle to them (#11886).
//
// Newton's iteration X ← (γX + X⁻ᵀ/γ) / 2, γ = |det X|^(−1/3), from m
// scaled to a rotation's size (`unit_size`), which converges quadratically
// from any m of positive determinant and takes a rotation times a scale to
// the rotation in one step: a Gaussian whose joints agree stops after it. A
// 90° bend between two joints takes three steps, a 179.8° one five. After
// its first step every singular value is at least 1, so the determinant
// never falls toward zero. An m that keeps no orientation (a determinant of
// zero or below, where it would collapse or converge to a reflection) turns
// by nothing: `blend_turn` sends none.
fn polar_rotation(m: mat3x3<f32>) -> mat3x3<f32> {
    var x = unit_size(m);
    if determinant(x) <= 0.0 {
        return mat3x3<f32>(vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(0.0, 0.0, 1.0));
    }
    for (var step = 0; step < 6; step++) {
        // X⁻ᵀ · det X: its columns the crossed pairs of X's.
        let cofactor = mat3x3<f32>(cross(x[1], x[2]), cross(x[2], x[0]), cross(x[0], x[1]));
        let det = dot(x[0], cofactor[0]);
        let scale = pow(det, -1.0 / 3.0);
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

// `m` scaled to a rotation's size: its columns' squares summing to 3. All
// zero stays all zero.
fn unit_size(m: mat3x3<f32>) -> mat3x3<f32> {
    let size = (dot(m[0], m[0]) + dot(m[1], m[1]) + dot(m[2], m[2])) / 3.0;
    return m * inverseSqrt(max(size, 1e-30));
}

// The turn of a blend of joints: the rotation nearest `blend`, or, where the
// blend keeps no orientation of its own, that of `heaviest`, the joint
// weighed most in it. Joints a half turn apart at equal weights blend to a
// singular matrix (identity and a half turn about x to diag(1, 0, 0)), and
// three half turns about x, y and z to −I/3, turned inside out: neither has a
// nearest rotation that would not flatten a splat or mirror it (#11886).
// The blend, scaled to a rotation's size, must keep a determinant above a
// hundred-thousandth, which two joints at equal weights do up to a 179.8°
// bend. A blend of any size that does turns by its own rotation: four
// joints at equal weights, one unbent and three turned 179.9° about x, y
// and z, blend to columns 0.0006 long, and still turn as their blend.
fn blend_turn(blend: mat3x3<f32>, heaviest: mat3x3<f32>) -> mat3x3<f32> {
    let unit = unit_size(blend);
    if determinant(unit) > 1e-5 {
        return polar_rotation(unit);
    }
    return polar_rotation(heaviest);
}
