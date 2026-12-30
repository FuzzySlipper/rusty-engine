#define_import_path rusty::volume_view

// What the world pass's draws of a voxel volume share (VOLUME, render-wgpu
// `volumes.rs`): the box around its solid cells and the rays of its fragments,
// and which faces a pixel shows, of those the view kept
// (`rusty::volume` `kept_face`).
//
// Of a volume's faces some draw apart from the rest, each by a draw of its
// own that leaves out the others' (`rusty::volume_material` `face_drawer`):
// those that reflect the scene, over a copy of what is drawn by then, and those
// of a material with a shader of its own (MATERIAL_CELLS).

#import rusty::view::{frame, parts, instances}
#ifdef MOTION
#import rusty::motion::{motion as drawn_motion, previous_model}
#endif
#import rusty::depth::near_plane
#import rusty::eye::projection_eye
#import rusty::volume::{volume_grid, cells_from, volume_corner, volume_direction, volume_trace, near_crossing, PixelRays, VolumeGrid, VolumeHit}
#ifdef SEEN_THROUGH
#import rusty::volume_material::{volume_see, SEES_SHOWN}
#ifdef CELLS_LEAVES
#import rusty::view::turned_dither
#import rusty::volume_material::foliage_ray
#endif
#endif
#ifndef REFERENCE
#import rusty::volume::{box_depth, screen_point, sample_place, kept_hit, kept_part, is_kept_of, NO_PART}
#ifdef BLENDED_CELLS
#import rusty::volume::{DEPTH_HAIR, DEPTH_HAIR_SHARE, volume_beside, kept_through, kept_clear}
#endif
#ifdef FACES_APART
#import rusty::volume::{kept_apart, volume_normal}
#import rusty::volume_material::face_drawer
#endif

// The view's kept faces, by target pixel. A view of several samples a pixel has
// a second level, by two by two pixels: which of their samples see the surface
// that the pixel's own ray does (`volume_edges.wgsl`).
@group(2) @binding(6) var volume_faces: texture_2d<u32>;
#endif

// What a fragment of the box knows.
struct VolumeFragment {
    @builtin(position) clip: vec4<f32>,
    // In cells of the volume (`VolumeCorner`).
    @location(0) point: vec3<f32>,
    @location(1) @interpolate(flat) part: u32,
    @location(2) @interpolate(flat) eye: vec4<f32>,
    // The rows of cells to clip space that give a hit's depth.
    @location(3) @interpolate(flat) clip_z: vec4<f32>,
    @location(4) @interpolate(flat) clip_w: vec4<f32>,
#ifdef MOTION
    // Cells to where they stood in the previous frame, as homogeneous target
    // pixels (`rusty::motion::target_pixel_of`): its rows.
    @location(5) @interpolate(flat) previous_x: vec4<f32>,
    @location(6) @interpolate(flat) previous_y: vec4<f32>,
    @location(7) @interpolate(flat) previous_z: vec4<f32>,
    @location(8) @interpolate(flat) previous_w: vec4<f32>,
#endif
    // The surface of an edge that is drawn: `EdgeSurface.covers`, then the face
    // (`volume_edges.wgsl`).
    @location(9) @interpolate(flat) edge: vec3<u32>,
};

// The cells of `part` to clip space.
fn cells_to_clip(part: u32) -> mat4x4<f32> {
    let row = parts[part];
    return frame.relative_view_proj * cells_from(row.model, 1.0 / row.emission.w, frame.camera.xyz);
}

// What every fragment of `part` knows.
fn volume_fragment(part: u32, to_clip: mat4x4<f32>) -> VolumeFragment {
    let rows = transpose(to_clip);
    var out: VolumeFragment;
    out.part = part;
    out.eye = projection_eye(to_clip);
    out.clip_z = rows[2];
    out.clip_w = rows[3];
#ifdef MOTION
    let previous = transpose(drawn_motion.to_pixels * drawn_motion.previous_view_proj
        * cells_from(previous_model(part), 1.0 / parts[part].emission.w, drawn_motion.previous_camera.xyz));
    out.previous_x = previous[0];
    out.previous_y = previous[1];
    out.previous_z = previous[2];
    out.previous_w = previous[3];
#endif
    return out;
}

// A vertex of the unit cube as one of the volume's box.
fn volume_vertex(corner: vec3<f32>, normal: vec3<f32>, instance: u32) -> VolumeFragment {
    let part = instances[instance];
    let to_clip = cells_to_clip(part);
    let placed = volume_corner(volume_grid(parts[part].palette), corner, normal, to_clip);
    var out = volume_fragment(part, to_clip);
    out.clip = placed.clip;
    out.point = placed.point;
    return out;
}

// How deep a place, in cells, is.
fn depth_of(in: VolumeFragment, place: vec4<f32>) -> f32 {
    return dot(in.clip_z, place) / dot(in.clip_w, place);
}

#ifdef MOTION
fn previous_of(in: VolumeFragment, place: vec4<f32>) -> vec4<f32> {
    return vec4<f32>(dot(in.previous_x, place), dot(in.previous_y, place), dot(in.previous_z, place),
        dot(in.previous_w, place));
}
#endif

// The texture-space cell of the volume's first.
fn cells_origin(part: u32) -> vec3<f32> {
    let row = parts[part];
    return vec3<f32>(row.normal_x.w, row.normal_y.w, row.normal_z.w);
}

// The rays that follow are sample `index` of a pixel's `samples`, or its own:
// which of them its leaves stop.
fn follow_ray(in: VolumeFragment, index: u32, samples: u32) {
#ifdef SEEN_THROUGH
#ifdef CELLS_LEAVES
    foliage_ray = vec3<f32>(turned_dither(in.clip.xy), f32(index), f32(samples));
#endif
#endif
}

// The first opaque face that `rays`, a pixel's or a sample's, meet from the
// time `start` on.
fn first_face(in: VolumeFragment, grid: VolumeGrid, rays: PixelRays, start: f32) -> VolumeHit {
    let direction = volume_direction(rays.point, rays.eye);
    let near = max(near_crossing(rays.point, direction, near_plane(in.clip_z, in.clip_w)), start);
#ifdef SEEN_THROUGH
    return volume_see(grid, rays, cells_origin(in.part), near, true, SEES_SHOWN);
#else
    return volume_trace(grid, rays.point, direction, near, true);
#endif
}

#ifndef REFERENCE
// Where a place among the target's pixels is in the view's clip space.
fn screen_place(pixel: vec2<f32>) -> vec2<f32> {
    let across = (pixel - frame.viewport.xy) / frame.viewport.zw;
    return vec2<f32>(across.x * 2.0 - 1.0, 1.0 - across.y * 2.0);
}

// The part of a volume that `draw` is of, for a surface of the volume's own
// part `whole` that `drawer` draws; none if that is another.
fn edge_part(whole: u32, drawer: u32, draw: u32) -> u32 {
#ifdef MATERIAL_CELLS
    if drawer != draw + 2u {
        return NO_PART;
    }
    // The volume's own part names one of those of one material's faces, by one
    // more than its place, and each of them the next.
    var next = u32(parts[whole].instance.z);
    while next != 0u {
        if u32(parts[next - 1u].instance.y) == draw {
            return next - 1u;
        }
        next = u32(parts[next - 1u].instance.z);
    }
    return NO_PART;
#else
#ifdef SCREEN_REFLECTION
    let is_drawn = drawer == DRAWER_REFLECTS;
#else
#ifdef REFLECTS_APART
    let is_drawn = drawer == DRAWER_OWN;
#else
    let is_drawn = drawer <= DRAWER_REFLECTS;
#endif
#endif
    return select(NO_PART, whole, is_drawn && u32(parts[whole].instance.y) == draw);
#endif
}

// A corner of two by two pixels with an edge, for one `surface` that is seen
// there (`volume_edges.wgsl` `EdgeSurface`), in the draw of the parts that have
// `draw` as their `Part.instance` y: a point on the ray through it, as deep as
// the box of its part draws.
fn edge_vertex(surface: vec4<u32>, draw: u32, vertex: u32) -> VolumeFragment {
    let part = edge_part(kept_part(surface.zw), surface.y >> 16u, draw);
    if part == NO_PART {
        var none: VolumeFragment;
        none.clip = vec4<f32>(0.0, 0.0, 0.0, 1.0);
        return none;
    }
    let to_clip = cells_to_clip(part);
    var out = volume_fragment(part, to_clip);
    let pixels = vec2<u32>(surface.x & 0xffffu, surface.x >> 16u) + vec2<u32>(vertex & 1u, vertex >> 1u);
    let place = screen_place(vec2<f32>(pixels * 2u));
    let rows = transpose(to_clip);
    let depth = box_depth(volume_grid(parts[part].palette), rows, out.eye);
    let point = screen_point(rows, place, depth);
    out.clip = vec4<f32>(place, depth, 1.0);
    out.point = point.xyz / point.w;
    out.edge = surface.yzw;
    return out;
}

// The samples of a pixel, among the sixteen of its two by two: the shift of
// their bits.
fn samples_shift(pixel: vec2<u32>) -> u32 {
    return ((pixel.x & 1u) + (pixel.y & 1u) * 2u) * 4u;
}

fn kept_at(pixel: vec2<i32>) -> vec3<u32> {
    return textureLoad(volume_faces, pixel, 0).xyz;
}

// The part that kept what the volume's rays met: the one of its opaque faces.
fn keeper(part: u32) -> u32 {
#ifdef BLENDED_CELLS
    return u32(parts[part].instance.x);
#else
#ifdef MATERIAL_CELLS
    return u32(parts[part].instance.x);
#else
    return part;
#endif
#endif
}

// The volume's own draw, that of the faces that reflect the scene, and none of
// this volume's.
const DRAWER_OWN: u32 = 0u;
const DRAWER_REFLECTS: u32 = 1u;
const DRAWER_NONE: u32 = 0xffffffffu;

// Which draw the face that was hit is one of.
fn hit_drawer(grid: VolumeGrid, hit: VolumeHit) -> u32 {
#ifdef FACES_APART
    return face_drawer(grid, hit.entry, volume_normal(hit));
#else
    return DRAWER_OWN;
#endif
}

// And that of a face that is kept.
fn drawer_of(in: VolumeFragment, grid: VolumeGrid, face: vec3<u32>) -> u32 {
    if !is_kept_of(face.xy, keeper(in.part)) {
        return DRAWER_NONE;
    }
#ifdef FACES_APART
    if kept_apart(face.xy) {
#ifdef CELLS_APART
        return hit_drawer(grid, kept_hit(face, in.point, volume_direction(in.point, in.eye)));
#else
        return DRAWER_REFLECTS;
#endif
    }
#endif
    return DRAWER_OWN;
}

#ifndef BLENDED_CELLS
// Which of its pixel's samples a fragment lights for the draw `drawer`: those
// that see the surface that the pixel's own ray met, `face`, if that is the
// draw's. What else they see draws after it (`edge_vertex`).
fn samples_kept(in: VolumeFragment, grid: VolumeGrid, face: vec3<u32>, drawer: u32) -> u32 {
    if drawer_of(in, grid, face) != drawer {
        return 0u;
    }
#ifdef ONE_SAMPLE
    return 1u;
#else
    let pixel = vec2<u32>(in.clip.xy);
    return (textureLoad(volume_faces, pixel / 2u, 1).x >> samples_shift(pixel)) & ((1u << frame.counts.z) - 1u);
#endif
}

// Which of them see the surface of an edge that is drawn.
fn samples_beside(in: VolumeFragment) -> u32 {
    return (in.edge.x >> samples_shift(vec2<u32>(in.clip.xy))) & 15u;
}

// Where in its pixel the midst of the samples `covers` is.
fn samples_midst(covers: u32) -> vec2<f32> {
    var midst = vec2<f32>(0.0);
    for (var left = covers; left != 0u; left &= left - 1u) {
        midst += sample_place(countTrailingZeros(left), frame.counts.z);
    }
    return midst / f32(countOneBits(covers));
}
#else
// By how many of its samples' rays a pixel looks for blended faces: by one
// through its middle for one, and by none for none.
fn blended_rays(in: VolumeFragment) -> u32 {
    let pixel = vec2<i32>(in.clip.xy);
    let own = kept_at(pixel).xy;
    let kept_by = keeper(in.part);
#ifndef ONE_SAMPLE
    // The edge of what is blended: every sample has a ray.
    let right = kept_at(pixel + vec2<i32>(1, 0)).xy;
    let left = kept_at(pixel - vec2<i32>(1, 0)).xy;
    let below = kept_at(pixel + vec2<i32>(0, 1)).xy;
    let above = kept_at(pixel - vec2<i32>(0, 1)).xy;
    let starts = kept_through(right, kept_by) || kept_through(left, kept_by)
        || kept_through(below, kept_by) || kept_through(above, kept_by);
    let ends = kept_clear(right, kept_by) || kept_clear(left, kept_by)
        || kept_clear(below, kept_by) || kept_clear(above, kept_by);
    if (starts && kept_clear(own, kept_by)) || (ends && kept_through(own, kept_by)) {
        return frame.counts.z;
    }
#endif
    return select(1u, 0u, kept_clear(own, kept_by));
}

// Whether the face that stopped a pixel's first ray is what `scene`, the depth
// of that sample, is of: somewhere in the pixel its plane is as deep. The
// volume's own cells stop each ray where they do, and the others may see past
// this one.
fn is_scene(in: VolumeFragment, hit: VolumeHit, rays: PixelRays, scene: f32) -> bool {
    let depth = depth_of(in, vec4<f32>(hit.point, 1.0));
    let right = depth_of(in, vec4<f32>(volume_beside(hit, rays.right, rays.eye), 1.0));
    let below = depth_of(in, vec4<f32>(volume_beside(hit, rays.below, rays.eye), 1.0));
    let hair = select(DEPTH_HAIR, depth * DEPTH_HAIR_SHARE, in.eye.w > 0.0);
    return abs(scene - depth) <= hair + abs(right - depth) + abs(below - depth);
}

// Where in its pixel ray `index` of so many is.
fn blended_place(index: u32, samples: u32) -> vec2<f32> {
    return select(sample_place(index, samples), vec2<f32>(0.0), samples == 1u);
}
#endif
#endif
