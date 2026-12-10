//! Wardrobe pieces fitted to a body: boots, pauldrons, bracers, a belt, a
//! helmet or hair.
//!
//! This is Asset Studio's wardrobe fitter (`parahuman-wardrobe.ts`) on the
//! body's MPFB2 rest. Each piece is reshaped to the body it sits on (boots
//! meet rings sampled on the leg at the ankle and at the cuff, bracers fit
//! rings sampled on the forearm, the rest fill boxes about their joint) and
//! then rides one joint rigidly, as Asset Studio attaches it to one bone.
//! Boots ride the foot below the ankle and the shin above it, so the toe
//! follows the foot.

use serde_json::Value;

use crate::catalogs::{WardrobeFitSpec, WardrobeIndexEntry};
use crate::error::{Error, Result};
use crate::morph::compute_smooth_normals;

/// Asset Studio fits wardrobe to a 1.68 m body and scales by height.
const REFERENCE_HEIGHT_M: f32 = 1.68;
/// The boot's long axis turns this far outward, as a relaxed foot does.
const BOOT_TOE_OUT_DEG: f32 = 8.8;
/// The skin below a boot's cuff, less this much, is hidden under it.
const BOOT_SKIN_OVERLAP_M: f32 = 0.025;
/// Boots blend from the foot to the shin over this height above the ankle.
const BOOT_ANKLE_BLEND_M: f32 = 0.08;

/// A piece's surface, as its GLB's first material describes it.
#[derive(Debug, Clone)]
pub struct PieceMaterial {
    /// Linear RGBA.
    pub base_color: [f32; 4],
    pub metallic: f32,
    pub roughness: f32,
    pub double_sided: bool,
    pub texture: Option<PieceTexture>,
}

/// The base-colour image of a piece, as stored in its GLB.
#[derive(Debug, Clone)]
pub struct PieceTexture {
    pub bytes: Vec<u8>,
    pub mime_type: String,
    /// The GLB samples it with nearest magnification.
    pub nearest: bool,
}

/// A wardrobe piece read from its GLB, in the piece's own frame.
#[derive(Debug, Clone)]
pub struct WardrobePiece {
    pub slot: String,
    pub id: String,
    pub fit: WardrobeFitSpec,
    pub positions: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    pub indices: Vec<u32>,
    pub material: PieceMaterial,
}

impl WardrobePiece {
    /// Reads the piece `entry` names from its GLB bytes: every primitive of
    /// every mesh node, merged, with the first primitive's material.
    pub fn read(entry: &WardrobeIndexEntry, glb: &[u8]) -> Result<Self> {
        let path = || format!("wardrobe/{}", entry.file);
        let fail = |message: &str| Error::Glb {
            path: path(),
            message: message.to_owned(),
        };
        let (json, bin) = glb_chunks(glb).ok_or_else(|| fail("not a GLB"))?;
        let doc: Value = serde_json::from_slice(json)?;
        let mut positions = Vec::new();
        let mut uvs = Vec::new();
        let mut indices = Vec::new();
        let mut material = None;
        let meshes = doc["nodes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|node| node["mesh"].as_u64());
        for mesh in meshes {
            for primitive in doc["meshes"][mesh as usize]["primitives"]
                .as_array()
                .into_iter()
                .flatten()
            {
                if primitive["mode"].as_u64().is_some_and(|mode| mode != 4) {
                    continue;
                }
                let read = |accessor: &Value| read_accessor(&doc, bin, accessor);
                let base = positions.len() as u32;
                let p = read(&primitive["attributes"]["POSITION"])
                    .ok_or_else(|| fail("a primitive has no readable POSITION"))?;
                let count = p.len() / 3;
                let t = read(&primitive["attributes"]["TEXCOORD_0"])
                    .unwrap_or_else(|| vec![0.0; count * 2]);
                if t.len() != count * 2 {
                    return Err(fail("TEXCOORD_0 does not match POSITION"));
                }
                positions.extend(p.as_chunks::<3>().0.iter().copied());
                uvs.extend(t.as_chunks::<2>().0.iter().copied());
                match read(&primitive["indices"]) {
                    Some(list) => indices.extend(list.iter().map(|&i| base + i as u32)),
                    None => indices.extend(base..base + count as u32),
                }
                if material.is_none() {
                    material = Some(read_material(&doc, bin, &primitive["material"]));
                }
            }
        }
        if indices.is_empty() || indices.iter().any(|&i| i as usize >= positions.len()) {
            return Err(fail("no triangles"));
        }
        Ok(Self {
            slot: entry.slot.clone(),
            id: entry.id.clone(),
            fit: entry.fit.clone().unwrap_or_default(),
            positions,
            uvs,
            indices,
            material: material.expect("a piece with triangles has a primitive"),
        })
    }
}

/// Which side of the body a paired piece sits on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}

/// One fitted piece (one side of a pair) in the body's MPFB2 rest, skinned
/// to the body's joints as the body is.
#[derive(Debug, Clone)]
pub struct WornPart {
    /// The piece's index in the bundle's wardrobe.
    pub piece: usize,
    pub side: Option<Side>,
    pub positions: Vec<f32>,
    pub normals: Vec<f32>,
    pub uvs: Vec<f32>,
    pub indices: Vec<u32>,
    pub joints_4: Vec<[u16; 4]>,
    pub weights_4: Vec<[f32; 4]>,
}

/// A body's fitted wardrobe.
#[derive(Debug, Clone, Default)]
pub struct Worn {
    pub parts: Vec<WornPart>,
    /// Body triangles whose centre is below this height are hidden under
    /// boots.
    pub skin_cut_y: Option<f32>,
}

/// What the fitter reads of a body in its MPFB2 rest.
pub struct BodyRest<'a> {
    /// Skin vertex positions (`skin_verts * 3`), the full-detail surface the
    /// leg and forearm rings are sampled on.
    pub skin: &'a [f32],
    pub joint_ids: &'a [String],
    pub joint_rest: &'a [[f32; 3]],
    /// Standing height in metres.
    pub height: f32,
}

impl BodyRest<'_> {
    fn joint(&self, name: &str) -> Option<(u16, [f32; 3])> {
        let j = self.joint_ids.iter().position(|id| id == name)?;
        Some((j as u16, self.joint_rest[j]))
    }

    fn skin_points(&self) -> impl Iterator<Item = [f32; 3]> + '_ {
        self.skin.as_chunks::<3>().0.iter().copied()
    }
}

/// Fits `equipped` pieces (indices into `pieces`) to `body`. A helmet
/// leaves hair off; a slot without the joints it rides is left off.
pub fn fit_wardrobe(body: &BodyRest<'_>, pieces: &[WardrobePiece], equipped: &[usize]) -> Worn {
    let hs = body.height / REFERENCE_HEIGHT_M;
    let helmet = equipped.iter().any(|&p| pieces[p].slot == "helmet");
    let mut worn = Worn::default();
    for &index in equipped {
        let piece = &pieces[index];
        let part = |side, mut geometry: Geometry, joint: u16| {
            geometry.finish();
            let count = geometry.positions.len();
            WornPart {
                piece: index,
                side,
                positions: geometry.positions.into_flattened(),
                normals: geometry.normals,
                uvs: geometry.uvs.into_flattened(),
                indices: geometry.indices,
                joints_4: vec![[joint, 0, 0, 0]; count],
                weights_4: vec![[1.0, 0.0, 0.0, 0.0]; count],
            }
        };
        match piece.slot.as_str() {
            "boots" => {
                let (Some(foot), Some(shin), Some(right_foot), Some(right_shin)) = (
                    body.joint("mixamorig:LeftFoot"),
                    body.joint("mixamorig:LeftLeg"),
                    body.joint("mixamorig:RightFoot"),
                    body.joint("mixamorig:RightLeg"),
                ) else {
                    continue;
                };
                let (left, height) = fit_boot(piece, body, hs, foot.1, shin.1);
                let right = left.mirrored();
                worn.skin_cut_y = Some(height - BOOT_SKIN_OVERLAP_M * hs);
                for (side, geometry, (foot, ankle), shin) in [
                    (Side::Left, left, foot, shin.0),
                    (Side::Right, right, right_foot, right_shin.0),
                ] {
                    let blend_top = ankle[1] + BOOT_ANKLE_BLEND_M * hs;
                    let mut part = part(Some(side), geometry, foot);
                    for (v, p) in part.positions.as_chunks::<3>().0.iter().enumerate() {
                        let w = smoothstep(ankle[1], blend_top, p[1]);
                        part.joints_4[v] = [foot, shin, 0, 0];
                        part.weights_4[v] = [1.0 - w, w, 0.0, 0.0];
                    }
                    worn.parts.push(part);
                }
            }
            "bracers" => {
                let (Some(elbow), Some(wrist), Some(right)) = (
                    body.joint("mixamorig:LeftForeArm"),
                    body.joint("mixamorig:LeftHand"),
                    body.joint("mixamorig:RightForeArm"),
                ) else {
                    continue;
                };
                let left = fit_bracer(piece, body, hs, elbow.1, wrist.1);
                let mirrored = left.mirrored();
                worn.parts.push(part(Some(Side::Left), left, elbow.0));
                worn.parts.push(part(Some(Side::Right), mirrored, right.0));
            }
            "pauldrons" => {
                let (Some(arm), Some(right)) = (
                    body.joint("mixamorig:LeftArm"),
                    body.joint("mixamorig:RightArm"),
                ) else {
                    continue;
                };
                let target = joint_box(arm.1, [-0.095, -0.04, -0.095], [0.105, 0.085, 0.095], hs);
                let left = fit_box(piece, target, hs);
                let mirrored = left.mirrored();
                worn.parts.push(part(Some(Side::Left), left, arm.0));
                worn.parts.push(part(Some(Side::Right), mirrored, right.0));
            }
            "belt" => {
                let Some(hips) = body.joint("mixamorig:Hips") else {
                    continue;
                };
                let target = joint_box(hips.1, [-0.18, -0.04, -0.13], [0.18, 0.06, 0.13], hs);
                worn.parts
                    .push(part(None, fit_box(piece, target, hs), hips.0));
            }
            "helmet" | "hair" => {
                if piece.slot == "hair" && helmet {
                    continue;
                }
                let Some(head) = body.joint("mixamorig:Head") else {
                    continue;
                };
                let target = if piece.slot == "helmet" {
                    joint_box(head.1, [-0.105, -0.038, -0.115], [0.105, 0.188, 0.115], hs)
                } else {
                    joint_box(head.1, [-0.112, -0.065, -0.125], [0.112, 0.195, 0.110], hs)
                };
                worn.parts
                    .push(part(None, fit_box(piece, target, hs), head.0));
            }
            _ => {}
        }
    }
    worn
}

/// Drops the triangles of `indices` whose centre lies below `y`.
pub fn cut_below(indices: &mut Vec<u32>, positions: &[f32], y: f32) {
    let height = |i: u32| positions[i as usize * 3 + 1];
    let mut kept = Vec::with_capacity(indices.len());
    for tri in indices.as_chunks::<3>().0 {
        if (height(tri[0]) + height(tri[1]) + height(tri[2])) / 3.0 >= y {
            kept.extend_from_slice(tri);
        }
    }
    *indices = kept;
}

/// A piece's triangles while it is being fitted.
#[derive(Debug, Clone)]
struct Geometry {
    positions: Vec<[f32; 3]>,
    uvs: Vec<[f32; 2]>,
    indices: Vec<u32>,
    normals: Vec<f32>,
}

impl Geometry {
    /// The piece, turned to the left side when it was authored on the right,
    /// and rotated by its fit's Euler angles.
    fn oriented(piece: &WardrobePiece) -> Self {
        let mut geometry = Self {
            positions: piece.positions.clone(),
            uvs: piece.uvs.clone(),
            indices: piece.indices.clone(),
            normals: Vec::new(),
        };
        if piece.fit.source_side.as_deref() == Some("R") {
            geometry = geometry.mirrored();
        }
        geometry
    }

    fn rotate(&mut self, degrees: [f32; 3]) {
        let rotation = euler_xyz(degrees);
        for p in &mut self.positions {
            *p = mat3_mul(&rotation, *p);
        }
    }

    /// Reflected across x = 0, with its winding turned back outward.
    fn mirrored(&self) -> Self {
        let mut mirrored = self.clone();
        for p in &mut mirrored.positions {
            p[0] = -p[0];
        }
        for tri in mirrored.indices.as_chunks_mut::<3>().0 {
            tri.swap(1, 2);
        }
        mirrored
    }

    fn bounds(&self) -> ([f32; 3], [f32; 3]) {
        let (mut min, mut max) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
        for p in &self.positions {
            for a in 0..3 {
                min[a] = min[a].min(p[a]);
                max[a] = max[a].max(p[a]);
            }
        }
        (min, max)
    }

    fn finish(&mut self) {
        let flat = self.positions.as_flattened();
        self.normals = compute_smooth_normals(flat, &self.indices);
    }
}

/// Asset Studio's `buildFittedBootGeoms` for the left boot: scaled to the
/// fit's height, width and length, turned out, its sole on the ground, its
/// ankle and cuff bands moved onto the leg's, its cuff flared. Returns the
/// boot and its height.
fn fit_boot(
    piece: &WardrobePiece,
    body: &BodyRest<'_>,
    hs: f32,
    ankle: [f32; 3],
    knee: [f32; 3],
) -> (Geometry, f32) {
    let fit = &piece.fit;
    let mut boot = Geometry::oriented(piece);
    boot.rotate(fit.rot_deg);
    let (min, max) = boot.bounds();
    let extent = sub(max, min);
    let height = fit.target_height_m.unwrap_or(0.375) * hs;
    let width = fit.target_width_m.unwrap_or(0.168) * hs;
    let length = fit.target_length_m.unwrap_or(0.300) * hs;
    let scale = [
        width / extent[0].max(1e-4),
        height / extent[1].max(1e-4),
        length / extent[2].max(1e-4),
    ];
    let (sin, cos) = BOOT_TOE_OUT_DEG.to_radians().sin_cos();

    let mut ankle_band = Centroid::default();
    let mut cuff_band = Centroid::default();
    for p in &mut boot.positions {
        let (x, y, z) = (p[0] * scale[0], (p[1] - min[1]) * scale[1], p[2] * scale[2]);
        *p = [cos * x + sin * z, y, -sin * x + cos * z];
        if (0.16 * height..=0.30 * height).contains(&y) {
            ankle_band.add(p[0], p[2]);
        }
        if (0.80 * height..=height).contains(&y) {
            cuff_band.add(p[0], p[2]);
        }
    }
    let boot_ankle = ankle_band.mean().unwrap_or([0.0, 0.0]);
    let boot_cuff = cuff_band.mean().unwrap_or(boot_ankle);

    let offset = fit.offset_m.unwrap_or([0.0, 0.0005, 0.0]);
    let (ox, oy, oz) = (offset[0] * hs, offset[1], offset[2] * hs);
    let leg_ring = |low: f32, high: f32| {
        let mut ring = Centroid::default();
        for p in body.skin_points() {
            if p[0] > 0.02 && (low..=high).contains(&p[1]) {
                ring.add(p[0], p[2]);
            }
        }
        ring.mean()
    };
    let leg_ankle = leg_ring(0.065 * hs, 0.11 * hs);
    let leg_cuff = leg_ring(height - 0.03 * hs, height + 0.04 * hs);
    let target_ankle = match leg_ankle {
        Some([x, z]) => [x + ox, z + oz],
        None => [ankle[0] + 0.008 * hs + ox, ankle[2] + 0.005 * hs + oz],
    };
    let target_cuff = match leg_cuff {
        Some([x, z]) => [x + ox, z + oz],
        None => {
            let t = ((0.9 * height - ankle[1]) / (knee[1] - ankle[1]).max(1e-4)).clamp(0.0, 1.0);
            [
                ankle[0] + t * (knee[0] - ankle[0]) + ox,
                ankle[2] + t * (knee[2] - ankle[2]) - 0.022 * hs + oz,
            ]
        }
    };
    let ankle_shift = [
        target_ankle[0] - boot_ankle[0],
        target_ankle[1] - boot_ankle[1],
    ];
    let cuff_shift = [
        target_cuff[0] - (boot_cuff[0] + ankle_shift[0]),
        target_cuff[1] - (boot_cuff[1] + ankle_shift[1]),
    ];
    let flare = fit.cuff_flare.unwrap_or(0.14);

    for p in &mut boot.positions {
        let y = p[1] + oy;
        let shear = smoothstep(0.18 * height, 0.90 * height, y);
        let mut x = p[0] + ankle_shift[0] + shear * cuff_shift[0];
        let mut z = p[2] + ankle_shift[1] + shear * cuff_shift[1];
        if flare != 0.0 {
            let cuff = 1.0 + flare * smoothstep(0.54 * height, 0.96 * height, y);
            let axis_x = target_ankle[0] + shear * (target_cuff[0] - target_ankle[0]);
            let axis_z = target_ankle[1] + shear * (target_cuff[1] - target_ankle[1]);
            x = axis_x + (x - axis_x) * cuff;
            z = axis_z + (z - axis_z) * cuff;
        }
        *p = [x, y, z];
    }
    (boot, height)
}

/// Asset Studio's `buildFittedBracerGeoms` for the left bracer: a tube
/// centred on its own axis, laid along the forearm between rings sampled
/// on the skin, sized to clear them.
fn fit_bracer(
    piece: &WardrobePiece,
    body: &BodyRest<'_>,
    hs: f32,
    elbow: [f32; 3],
    wrist: [f32; 3],
) -> Geometry {
    let fit = &piece.fit;
    let mut bracer = Geometry::oriented(piece);
    bracer.rotate(fit.rot_deg);
    let (min, max) = bracer.bounds();
    let tall = (max[1] - min[1]).max(1e-4);
    let mid = 0.5 * (min[1] + max[1]);

    // Normalized to unit height, then centred on the tube's own axis.
    let mut low = Centroid::default();
    let mut high = Centroid::default();
    for p in &mut bracer.positions {
        *p = [p[0] / tall, (p[1] - mid) / tall, p[2] / tall];
        if (-0.44..=-0.14).contains(&p[1]) {
            low.add(p[0], p[2]);
        }
        if (0.06..=0.30).contains(&p[1]) {
            high.add(p[0], p[2]);
        }
    }
    let low = low.mean().unwrap_or([0.0, 0.0]);
    let high = high.mean().unwrap_or(low);
    let mut proximal_radii = Vec::new();
    let mut distal_radii = Vec::new();
    for p in &mut bracer.positions {
        let t = smoothstep(-0.32, 0.22, p[1]);
        p[0] -= low[0] + t * (high[0] - low[0]);
        p[2] -= low[1] + t * (high[1] - low[1]);
        let r = p[0].hypot(p[2]);
        if (-0.44..=-0.14).contains(&p[1]) {
            distal_radii.push(r);
        }
        if (0.06..=0.30).contains(&p[1]) {
            proximal_radii.push(r);
        }
    }
    let bracer_proximal = percentile(&mut proximal_radii, 0.75).unwrap_or(0.28);
    let bracer_distal = percentile(&mut distal_radii, 0.75).unwrap_or(bracer_proximal);

    let forearm = sample_forearm(body, elbow, wrist);
    let ey = normalize(sub(forearm.proximal, forearm.distal));
    let hint = [0.85, 0.45, 0.25];
    let ez = normalize(sub(hint, scale3(ey, dot(hint, ey))));
    let ex = normalize(cross(ey, ez));

    let bone = length3(sub(wrist, elbow));
    let scale_mult = fit.scale_mult.unwrap_or([1.0; 3]);
    let long = fit.target_length_m.unwrap_or((0.185 * hs).min(bone * 0.68));
    let clearance = fit.radial_clearance_m.unwrap_or(0.008) * hs;
    let radial = ((forearm.proximal_radius + clearance) / bracer_proximal.max(1e-4))
        .max((forearm.distal_radius + clearance) / bracer_distal.max(1e-4));
    let centre = scale3(add(forearm.proximal, forearm.distal), 0.5);
    let offset = scale3(fit.offset_m.unwrap_or([0.0; 3]), hs);
    for p in &mut bracer.positions {
        let (x, y, z) = (
            p[0] * radial * scale_mult[0],
            p[1] * long * scale_mult[1],
            p[2] * radial * scale_mult[2],
        );
        *p = add(
            add(
                add(scale3(ex, x), scale3(ey, y)),
                add(scale3(ez, z), centre),
            ),
            offset,
        );
    }
    bracer
}

struct Forearm {
    proximal: [f32; 3],
    distal: [f32; 3],
    proximal_radius: f32,
    distal_radius: f32,
}

/// Asset Studio's `sampleSkinnedLeftForearm`: the forearm's centre and
/// 90th-percentile radius near the elbow and near the wrist.
fn sample_forearm(body: &BodyRest<'_>, elbow: [f32; 3], wrist: [f32; 3]) -> Forearm {
    let bone = sub(wrist, elbow);
    let bone_length = length3(bone).max(1e-5);
    let axis = scale3(bone, 1.0 / bone_length);
    let mut proximal = Vec::new();
    let mut distal = Vec::new();
    for p in body.skin_points() {
        if p[0] < 0.05 {
            continue;
        }
        let rel = sub(p, elbow);
        let along = dot(rel, axis);
        let t = along / bone_length;
        if !(0.22..=0.90).contains(&t) {
            continue;
        }
        let radius = length3(sub(rel, scale3(axis, along)));
        if t <= 0.42 && radius < 0.085 {
            proximal.push(p);
        } else if t >= 0.72 && radius < 0.075 {
            distal.push(p);
        }
    }
    let ring = |points: &[[f32; 3]]| {
        if points.len() < 8 {
            return None;
        }
        let centre = scale3(
            points.iter().fold([0.0; 3], |sum, &p| add(sum, p)),
            1.0 / points.len() as f32,
        );
        let mut radii: Vec<f32> = points
            .iter()
            .map(|&p| {
                let rel = sub(p, centre);
                length3(sub(rel, scale3(axis, dot(rel, axis))))
            })
            .collect();
        Some((centre, percentile(&mut radii, 0.9)?))
    };
    let (proximal, proximal_radius) =
        ring(&proximal).unwrap_or((add(elbow, scale3(bone, 0.28)), 0.056));
    let (distal, distal_radius) = ring(&distal).unwrap_or((add(elbow, scale3(bone, 0.82)), 0.039));
    Forearm {
        proximal,
        distal,
        proximal_radius,
        distal_radius,
    }
}

/// Asset Studio's `buildFittedBoxGeoms`: the piece centred, rotated, scaled
/// to fill `target` (times its fit's scale), and moved onto it.
fn fit_box(piece: &WardrobePiece, target: ([f32; 3], [f32; 3]), hs: f32) -> Geometry {
    let fit = &piece.fit;
    let mut geometry = Geometry::oriented(piece);
    let (min, max) = geometry.bounds();
    let centre = scale3(add(min, max), 0.5);
    for p in &mut geometry.positions {
        *p = sub(*p, centre);
    }
    geometry.rotate(fit.rot_deg);
    let (min, max) = geometry.bounds();
    let extent = sub(max, min);
    let target_extent = sub(target.1, target.0);
    let scale_mult = fit.scale_mult.unwrap_or([1.05; 3]);
    let scale: [f32; 3] =
        std::array::from_fn(|a| target_extent[a] * scale_mult[a] / extent[a].max(1e-4));
    for p in &mut geometry.positions {
        *p = [p[0] * scale[0], p[1] * scale[1], p[2] * scale[2]];
    }
    let (min, max) = geometry.bounds();
    let shift = add(
        sub(
            scale3(add(target.0, target.1), 0.5),
            scale3(add(min, max), 0.5),
        ),
        scale3(fit.offset_m.unwrap_or([0.0; 3]), hs),
    );
    for p in &mut geometry.positions {
        *p = add(*p, shift);
    }
    geometry
}

fn joint_box(joint: [f32; 3], low: [f32; 3], high: [f32; 3], hs: f32) -> ([f32; 3], [f32; 3]) {
    (add(joint, scale3(low, hs)), add(joint, scale3(high, hs)))
}

/// The mean of points in the x-z plane, when there are at least six.
#[derive(Default)]
struct Centroid {
    sum: [f32; 2],
    count: usize,
}

impl Centroid {
    fn add(&mut self, x: f32, z: f32) {
        self.sum[0] += x;
        self.sum[1] += z;
        self.count += 1;
    }

    fn mean(&self) -> Option<[f32; 2]> {
        (self.count >= 6).then(|| {
            [
                self.sum[0] / self.count as f32,
                self.sum[1] / self.count as f32,
            ]
        })
    }
}

fn percentile(values: &mut [f32], fraction: f32) -> Option<f32> {
    if values.is_empty() {
        return None;
    }
    values.sort_by(f32::total_cmp);
    let at = ((values.len() as f32 * fraction) as usize).min(values.len() - 1);
    Some(values[at])
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0).max(1e-6)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// three.js `Euler(x, y, z, 'XYZ')` as a rotation matrix (rows).
fn euler_xyz(degrees: [f32; 3]) -> [[f32; 3]; 3] {
    let (sx, cx) = degrees[0].to_radians().sin_cos();
    let (sy, cy) = degrees[1].to_radians().sin_cos();
    let (sz, cz) = degrees[2].to_radians().sin_cos();
    [
        [cy * cz, -cy * sz, sy],
        [cx * sz + sx * cz * sy, cx * cz - sx * sz * sy, -sx * cy],
        [sx * sz - cx * cz * sy, sx * cz + cx * sz * sy, cx * cy],
    ]
}

fn mat3_mul(m: &[[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|r| dot(m[r], v))
}

fn add(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn scale3(a: [f32; 3], s: f32) -> [f32; 3] {
    [a[0] * s, a[1] * s, a[2] * s]
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn length3(a: [f32; 3]) -> f32 {
    dot(a, a).sqrt()
}

fn normalize(a: [f32; 3]) -> [f32; 3] {
    let length = length3(a);
    if length > 1e-8 {
        scale3(a, 1.0 / length)
    } else {
        a
    }
}

/// The JSON and BIN chunks of a GLB.
fn glb_chunks(glb: &[u8]) -> Option<(&[u8], &[u8])> {
    let word = |at: usize| Some(u32::from_le_bytes(glb.get(at..at + 4)?.try_into().ok()?));
    if glb.get(0..4)? != b"glTF" {
        return None;
    }
    let json_length = word(12)? as usize;
    let json = glb.get(20..20 + json_length)?;
    let bin_at = 20 + json_length;
    let bin = match word(bin_at) {
        Some(length) => glb.get(bin_at + 8..bin_at + 8 + length as usize)?,
        None => &[],
    };
    Some((json, bin))
}

/// An accessor's components as `f32`: positions, texture coordinates or
/// indices.
fn read_accessor(doc: &Value, bin: &[u8], accessor: &Value) -> Option<Vec<f32>> {
    let accessor = &doc["accessors"][accessor.as_u64()? as usize];
    let view = &doc["bufferViews"][accessor["bufferView"].as_u64()? as usize];
    let components = match accessor["type"].as_str()? {
        "SCALAR" => 1,
        "VEC2" => 2,
        "VEC3" => 3,
        _ => return None,
    };
    let size = match accessor["componentType"].as_u64()? {
        5121 => 1,
        5123 => 2,
        5125 | 5126 => 4,
        _ => return None,
    };
    let kind = accessor["componentType"].as_u64()?;
    let count = accessor["count"].as_u64()? as usize;
    let start = view["byteOffset"].as_u64().unwrap_or(0) as usize
        + accessor["byteOffset"].as_u64().unwrap_or(0) as usize;
    let stride = view["byteStride"]
        .as_u64()
        .map_or(components * size, |s| s as usize);
    let mut out = Vec::with_capacity(count * components);
    for i in 0..count {
        for c in 0..components {
            let at = start + i * stride + c * size;
            let bytes = bin.get(at..at + size)?;
            out.push(match kind {
                5121 => f32::from(bytes[0]),
                5123 => f32::from(u16::from_le_bytes([bytes[0], bytes[1]])),
                5125 => u32::from_le_bytes(bytes.try_into().ok()?) as f32,
                _ => f32::from_le_bytes(bytes.try_into().ok()?),
            });
        }
    }
    Some(out)
}

fn read_material(doc: &Value, bin: &[u8], material: &Value) -> PieceMaterial {
    let material = material
        .as_u64()
        .map_or(&Value::Null, |m| &doc["materials"][m as usize]);
    let pbr = &material["pbrMetallicRoughness"];
    let factor = |value: &Value, default: f32| value.as_f64().map_or(default, |v| v as f32);
    let base_color = pbr["baseColorFactor"]
        .as_array()
        .filter(|c| c.len() == 4)
        .map_or([1.0; 4], |c| std::array::from_fn(|i| factor(&c[i], 1.0)));
    let texture = pbr["baseColorTexture"]["index"].as_u64().and_then(|t| {
        let texture = &doc["textures"][t as usize];
        let image = &doc["images"][texture["source"].as_u64()? as usize];
        let view = &doc["bufferViews"][image["bufferView"].as_u64()? as usize];
        let start = view["byteOffset"].as_u64().unwrap_or(0) as usize;
        let length = view["byteLength"].as_u64()? as usize;
        let nearest = texture["sampler"]
            .as_u64()
            .is_some_and(|s| doc["samplers"][s as usize]["magFilter"].as_u64() == Some(9728));
        Some(PieceTexture {
            bytes: bin.get(start..start + length)?.to_vec(),
            mime_type: image["mimeType"].as_str().unwrap_or("image/png").to_owned(),
            nearest,
        })
    });
    PieceMaterial {
        base_color,
        metallic: factor(&pbr["metallicFactor"], 1.0),
        roughness: factor(&pbr["roughnessFactor"], 1.0),
        double_sided: material["doubleSided"].as_bool().unwrap_or(false),
        texture,
    }
}
