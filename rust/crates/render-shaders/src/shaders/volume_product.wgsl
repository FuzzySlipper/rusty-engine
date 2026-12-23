
// The faces of a voxel volume that have one material with a product's shader
// (MATERIAL_CELLS), in a draw of their own: the volume's box, as
// `volume_world.wgsl` draws it, whose fragments shade what `world.wgsl`, before
// this, shades of a mesh of the faces. The rest of the volume leaves them out.
//
// A product's shader may ask how anything changes over the pixel, as over a
// mesh's triangle, so the four pixels of a quad shade each face that any of
// them sees together, each where its own ray meets the face's plane, and keep
// the light of their own. That is one face for nearly every quad.

#import rusty::depth::DEPTH_NEAR
#import rusty::volume::{volume_grid, volume_row, volume_direction, volume_normal, volume_corner_light, volume_sight, volume_next, near_crossing, box_across, rays_across, kept_face, kept_hit, is_one_surface, Across, VolumeGrid, VolumeHit}
#import rusty::depth::near_plane
#import rusty::volume_view::{VolumeFragment, volume_vertex, depth_of, previous_of, cells_origin, follow_ray, hit_drawer, keeper, seen_faces, sample_face, samples_seeing, seen_place, blended_rays, blended_place}
#import rusty::volume_material::{face_place, face_seen, SEES_SHOWN, FACE_STOPS, FACE_BLENDED}
#ifdef BLENDED_CELLS

// The opaque world's depth, as `volume_world.wgsl` binds it.
@group(2) @binding(0) var scene_depth: texture_depth_2d;
#endif

@vertex
fn vs_world(
    @location(0) corner: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @builtin(instance_index) instance: u32,
) -> VolumeFragment {
    return volume_vertex(corner, normal, instance);
}

// The draw's own faces (`rusty::volume_material` `face_drawer`).
fn own_drawer(part: u32) -> u32 {
    return u32(parts[part].instance.y) + 2u;
}

// A mesh's fragment where the pixel's ray meets a face or its plane.
fn meshed(in: VolumeFragment, grid: VolumeGrid, hit: VolumeHit) -> VsOut {
    let row = parts[in.part];
    let normal = volume_normal(hit);
    var out: VsOut;
    out.clip = in.clip;
    out.world_position = (row.model * vec4<f32>(hit.point / row.emission.w, 1.0)).xyz;
    out.normal = mat3x3<f32>(row.normal_x.xyz, row.normal_y.xyz, row.normal_z.xyz) * normal;
    out.part = in.part;
    out.color = vec4<f32>(1.0, 1.0, 1.0, volume_corner_light(grid, hit));
    let place = hit.point + cells_origin(in.part);
#ifdef TRIPLANAR
    out.texture_position = place;
    out.texture_normal = normal;
    out.uv = face_place(normal, 0u, place).uv;
#else
    out.uv = face_place(normal, volume_row(grid.palette + hit.entry).w & 3u, place).uv;
#endif
#ifdef MOTION
    out.previous = previous_of(in, vec4<f32>(hit.point, 1.0));
#endif
    return out;
}

// The quad ------------------------------------------------------------------

// The face a quad's pixels shade next: the first of the pixels' own, each its
// `next` or 0 where it has no more, and 0 once none has.
fn quad_face(pixel: vec2<f32>, next: vec2<u32>) -> vec2<u32> {
    let place = vec2<u32>(pixel) & vec2<u32>(1u);
    let toward = 1.0 - 2.0 * vec2<f32>(place);
    // In halves, which a float holds and subtracts exactly.
    let own = vec4<f32>(vec4<u32>(next.x & 0xffffu, next.x >> 16u, next.y & 0xffffu, next.y >> 16u));
    let across = own + dpdxFine(own) * toward.x;
    let along = own + dpdyFine(own) * toward.y;
    let opposite = along + dpdxFine(along) * toward.x;
    let index = place.x + place.y * 2u;
    var all = array<vec4<f32>, 4>(own, own, own, own);
    all[index ^ 1u] = across;
    all[index ^ 2u] = along;
    all[index ^ 3u] = opposite;
    for (var at = 0u; at < 4u; at++) {
        let halves = vec4<u32>(all[at] + 0.5);
        if any(halves.xy != vec2<u32>(0u)) {
            return vec2<u32>(halves.x | (halves.y << 16u), halves.z | (halves.w << 16u));
        }
    }
    return vec2<u32>(0u);
}

// What `world.wgsl` makes of a face at the pixel's middle, where its own ray
// meets the face's plane.
fn face_color(in: VolumeFragment, grid: VolumeGrid, face: vec2<u32>) -> vec4<f32> {
    let hit = kept_hit(grid, face, in.point, volume_direction(in.point, in.eye));
#ifdef BLENDED_CELLS
    return world_color(meshed(in, grid, hit), !hit.back, false, false);
#else
    return world_color(meshed(in, grid, hit), !hit.back, false, true);
#endif
}

#ifndef BLENDED_CELLS
struct CellsOut {
    @location(0) color: vec4<f32>,
#ifdef MOTION
    @location(1) motion: vec4<f32>,
#endif
#ifdef GUIDES
    // As `OpaqueOut`.
    @location(2) diffuse_albedo: vec4<f32>,
    @location(3) specular_albedo: vec4<f32>,
    @location(4) normal_roughness: vec4<f32>,
#endif
    @builtin(frag_depth) depth: f32,
    @builtin(sample_mask) covers: u32,
};

@fragment
#ifdef EARLY_DEPTH
@early_depth_test(less_equal)
#endif
fn fs_world_opaque(in: VolumeFragment) -> CellsOut {
    let box = box_across(in.point, in.clip_w);
    let grid = volume_grid(parts[in.part].palette);
    let seen = seen_faces(in, grid, box, own_drawer(in.part));
    var color = vec3<f32>(0.0);
    var remain = seen.covers;
#ifdef GUIDES
    var described: Surface;
#endif
    // A pixel has a face for each of its samples at most.
    for (var turn = 0u; turn < 16u; turn++) {
        let face = quad_face(in.clip.xy, select(vec2<u32>(0u), sample_face(seen, countTrailingZeros(remain)), remain != 0u));
        if face.x == 0u {
            break;
        }
        let these = samples_seeing(seen, face, remain);
        remain &= ~these;
        // In the cell its own ray meets.
        let shaded = face_color(in, grid, select(face, sample_face(seen, countTrailingZeros(these)), these != 0u));
        color += shaded.rgb * f32(countOneBits(these));
#ifdef GUIDES
        if these != 0u {
            described = guided;
        }
#endif
    }
    var out: CellsOut;
    out.covers = seen.covers;
    if seen.covers == 0u {
        discard;
        return out;
    }
    let place = seen_place(in, grid, box, seen);
    out.depth = clamp(depth_of(in, place), 0.0, 1.0);
    out.color = vec4<f32>(color / f32(countOneBits(seen.covers)), 1.0);
#ifdef MOTION
    out.motion = surface_motion_output(in.clip, previous_of(in, place));
#endif
#ifdef GUIDES
    guided = described;
    var guides: OpaqueOut;
    write_guides(&guides);
    out.diffuse_albedo = guides.diffuse_albedo;
    out.specular_albedo = guides.specular_albedo;
    out.normal_roughness = guides.normal_roughness;
#endif
    return out;
}
#else
// The most blended faces a pixel shows, or its samples together where they do
// not see the same: those farther are left out.
const MOST_FACES: u32 = 16u;

@fragment
fn fs_world(in: VolumeFragment) -> BlendedOut {
    let box = box_across(in.point, in.clip_w);
    let grid = volume_grid(parts[in.part].palette);
    let looks = blended_rays(in, grid, textureLoad(scene_depth, vec2<i32>(in.clip.xy), 0));
    let drawer = own_drawer(in.part);
    let of_each = MOST_FACES / max(looks.samples, 1u);

    // The faces each ray meets, nearest first, and which there are.
    var faces: array<vec2<u32>, MOST_FACES>;
    var held = 0u;
    var nearest = vec4<f32>(0.0);
    for (var index = 0u; index < looks.samples; index++) {
        follow_ray(in, index, looks.samples);
        let rays = rays_across(box, blended_place(index, looks.samples), in.eye);
        let direction = volume_direction(rays.point, rays.eye);
        let start = near_crossing(rays.point, direction, near_plane(in.clip_z, in.clip_w, true));
        var sight = volume_sight(grid, rays.point, direction, start, true);
        var count = 0u;
        while count < of_each {
            let hit = volume_next(grid, rays.point, direction, &sight);
            let place = vec4<f32>(hit.point, 1.0);
            if !hit.found || depth_behind(depth_of(in, place), looks.behind) {
                break;
            }
            let means = face_seen(grid, hit, rays, cells_origin(in.part), SEES_SHOWN);
            if means == FACE_STOPS {
                break;
            }
            if means != FACE_BLENDED || hit_drawer(grid, hit) != drawer {
                continue;
            }
            nearest = select(nearest, place, held == 0u);
            faces[index * of_each + count] = kept_face(keeper(in.part), hit, true);
            held |= 1u << (index * of_each + count);
            count++;
        }
    }

    var colors: array<vec4<f32>, MOST_FACES>;
    var remain = held;
    for (var turn = 0u; turn < 4u * MOST_FACES; turn++) {
        var next = vec2<u32>(0u);
        if remain != 0u {
            next = faces[countTrailingZeros(remain)];
        }
        let face = quad_face(in.clip.xy, next);
        if face.x == 0u {
            break;
        }
        var own = face;
        var these = 0u;
        for (var left = remain; left != 0u; left &= left - 1u) {
            let index = countTrailingZeros(left);
            if is_one_surface(face, faces[index]) {
                own = select(own, faces[index], these == 0u);
                these |= 1u << index;
            }
        }
        remain &= ~these;
        let shaded = face_color(in, grid, own);
        for (var left = these; left != 0u; left &= left - 1u) {
            colors[countTrailingZeros(left)] = shaded;
        }
    }

    var out: BlendedOut;
    if held == 0u {
        discard;
        return out;
    }
    // Each through those before it, as `volume_world.wgsl` `blended_faces`.
    var light = vec3<f32>(0.0);
    var covers = 0.0;
    for (var index = 0u; index < looks.samples; index++) {
        var through = 1.0;
        for (var at = index * of_each; at < (index + 1u) * of_each && (held & (1u << at)) != 0u; at++) {
            let alpha = saturate(colors[at].a);
            light += colors[at].rgb * (through * alpha);
            through *= 1.0 - alpha;
        }
        covers += 1.0 - through;
    }
    if covers <= 0.0 {
        discard;
        return out;
    }
    out.color = vec4<f32>(light / covers, covers / f32(looks.samples));
#ifdef MOTION
    out.motion = motion_output(in.clip, previous_of(in, nearest), out.color.a);
#endif
#ifdef SUBMERGED
    let row = parts[in.part];
    let place = (row.model * vec4<f32>(nearest.xyz / row.emission.w, 1.0)).xyz;
    out.color = vec4<f32>(out.color.rgb * submerged_light(place - frame.camera.xyz), out.color.a);
    out.surface = submerged_surface(min(depth_of(in, nearest), DEPTH_NEAR), out.color.a);
#endif
    return out;
}
#endif
