#define_import_path rusty::eye

#import rusty::depth::near_plane

// Where a projection looks from. A card and a voxel volume are drawn through
// rays from it, for the camera's perspective and a sun's parallel light alike.

// The point three planes share: zero in each.
fn common_zero(a: vec4<f32>, b: vec4<f32>, c: vec4<f32>) -> vec4<f32> {
    return vec4<f32>(
        dot(a.yzw, cross(b.yzw, c.yzw)),
        -dot(a.xzw, cross(b.xzw, c.xzw)),
        dot(a.xyw, cross(b.xyw, c.xyw)),
        -dot(a.xyz, cross(b.xyz, c.xyz)),
    );
}

// The eye of `to_clip`, in the space it projects: where its x, y and w are
// all zero. A point (w 1), or for parallel rays the direction toward the eye
// (w 0). `view`: a view's projection, not a shadow map's.
fn projection_eye(to_clip: mat4x4<f32>, view: bool) -> vec4<f32> {
    let rows = transpose(to_clip);
    let eye = common_zero(rows[0], rows[1], rows[3]);
    if all(rows[3].xyz == vec3<f32>(0.0)) {
        // The rays go on beyond the near plane.
        let toward = normalize(eye.xyz);
        let beyond = near_plane(rows[2], rows[3], view);
        return vec4<f32>(toward * select(1.0, -1.0, dot(beyond.xyz, toward) > 0.0), 0.0);
    }
    return vec4<f32>(eye.xyz / eye.w, 1.0);
}
