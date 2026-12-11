//! Parahuman characters (`parahuman-core`): the `Characters` service.
//!
//! A bundle is read once from product content and shared by every body built
//! from it. A body is assembled from its recipe, fitted to the rest of the
//! clip pack it names, written as a skinned GLB and admitted directly from
//! its in-memory rig, bounds and material slots (without re-parsing or hashing
//! the GLB). Composited skin textures stay as raw RGBA8 and are shared on
//! material slot 0 by their compositor inputs, skipping PNG encode/decode and
//! deduplicating GPU textures across a crowd; wardrobe piece textures are
//! shared per piece across bodies and tints.
//!
//! Deferred bodies build on a bounded worker pool (`1..=4` workers). A body's
//! mesh handle is reserved at once and refused until a later call takes the
//! built body in; its creating call's preparation batch completes once the
//! renderer has prepared it.
//!
//! Closing a bundle drops its lookup caches and retires its shared materials:
//! appearances still alive keep rendering with them until disposed, at which
//! point the retired materials and their internal textures release cleanly.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{mpsc, Arc, Condvar, Mutex};

use parahuman_core::{
    fit_rest, glb::srgb_to_linear_rgb, skin_texture_key, worn_material_pieces, write_body_glb,
    AssembleOptions, BodySurface, CharacterRecipe, FittedRig, Gender, Lod, NpcArchetype,
    ParahumanBundle, PortraitAnimController, PortraitMood, RgbaTexture, TargetJoint, WardrobePiece,
    WornMaterialEntry, EXPRESSION_NAMES,
};
use render_model::{
    animation_rig_fingerprint, AnimatedMeshEmbeddedMaterialSlot, AnimationBindRestConvention,
    AnimationRigFingerprintJoint, AnimationRigJoint, AnimationRigSignature,
    AnimationRootConvention, MeshBoundsDescriptor, TextureEncoding,
};

use super::*;

/// How many composited skin textures a bundle keeps.
const KEPT_SKIN_TEXTURES: usize = 64;

/// How many built bodies a bundle keeps: creating one of them again (a
/// respawn, a level of detail swapped back) takes it as it is.
const KEPT_BODIES: usize = 16;

/// Lookup key for a character bundle's shared Engine materials (slot 0 skin
/// textures and wardrobe pieces, optionally tinted per beard colour).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum CharacterMaterialKey {
    Skin {
        bundle: u64,
        skin_key: u64,
        nearest: bool,
    },
    Piece {
        bundle: u64,
        index: usize,
        tint_srgb: Option<[u8; 3]>,
    },
}

impl CharacterMaterialKey {
    fn bundle(&self) -> u64 {
        match *self {
            Self::Skin { bundle, .. } | Self::Piece { bundle, .. } => bundle,
        }
    }
}

/// Decoded clip-pack rest pose (`TargetJoint`s in model space) and its
/// `mixamorig:Hips` rest height.
type ClipPackRest = (Vec<TargetJoint>, f32);

/// The bundles the product opened, by handle, and the bodies building off
/// the update on a bounded worker pool.
#[derive(Default)]
pub(crate) struct CharacterLibrary {
    bundles: BTreeMap<u64, OpenBundle>,
    /// Decoded clip-pack rest poses by clip pack content identity, so creating
    /// a crowd against one clip pack decodes its GLB once instead of per body.
    rests: BTreeMap<String, Arc<ClipPackRest>>,
    next: u64,
    pool: Option<CharacterBuildPool>,
    pending: BTreeMap<u64, PendingBodyBuild>,
    /// Bodies taken in, by their creating call's preparation batch and the
    /// batch their mesh was defined with, until the renderer has prepared
    /// that one.
    settling: Vec<(u64, u64)>,
    failed_builds: u64,
}

struct PendingBodyBuild {
    bundle: u64,
    batch: u64,
    key: BodyKey,
}

struct QueuedBodyJob {
    mesh: u64,
    order: BodyOrder,
}

struct PoolQueue {
    jobs: VecDeque<QueuedBodyJob>,
    closed: bool,
}

/// Bounded background worker pool for deferred character body assembly.
struct CharacterBuildPool {
    queue: Arc<(Mutex<PoolQueue>, Condvar)>,
    results: mpsc::Receiver<(u64, Result<BuiltBody, CsharpEngineServicesError>)>,
    workers: Vec<std::thread::JoinHandle<()>>,
}

impl CharacterBuildPool {
    fn new() -> Result<Self, std::io::Error> {
        let count = std::thread::available_parallelism()
            .map_or(1, usize::from)
            .clamp(1, 4);
        let queue = Arc::new((
            Mutex::new(PoolQueue {
                jobs: VecDeque::new(),
                closed: false,
            }),
            Condvar::new(),
        ));
        let (tx, rx) = mpsc::channel();
        let mut workers = Vec::with_capacity(count);
        for index in 0..count {
            let queue = Arc::clone(&queue);
            let tx = tx.clone();
            let handle = std::thread::Builder::new()
                .name(format!("rusty-character-body-{index}"))
                .spawn(move || {
                    crate::worker_priority::below_normal();
                    loop {
                        let job = {
                            let (lock, cvar) = &*queue;
                            let mut guard =
                                lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                            loop {
                                if let Some(job) = guard.jobs.pop_front() {
                                    break Some(job);
                                }
                                if guard.closed {
                                    break None;
                                }
                                guard = cvar
                                    .wait(guard)
                                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                            }
                        };
                        let Some(job) = job else {
                            break;
                        };
                        let built = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            build_body(&job.order)
                        }))
                        .unwrap_or_else(|_| {
                            Err(character_error(
                                "CSHARP_CHARACTERS_BODY",
                                "the worker building the body panicked",
                            ))
                        });
                        if tx.send((job.mesh, built)).is_err() {
                            break;
                        }
                    }
                });
            match handle {
                Ok(worker) => workers.push(worker),
                Err(error) if workers.is_empty() => return Err(error),
                Err(_) => break,
            }
        }
        Ok(Self {
            queue,
            results: rx,
            workers,
        })
    }

    fn submit(&self, job: QueuedBodyJob) {
        let (lock, cvar) = &*self.queue;
        let mut guard = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.jobs.push_back(job);
        cvar.notify_one();
    }

    #[cfg(test)]
    fn worker_count(&self) -> usize {
        self.workers.len()
    }
}

impl Drop for CharacterBuildPool {
    fn drop(&mut self) {
        {
            let (lock, cvar) = &*self.queue;
            let mut guard = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.closed = true;
            cvar.notify_all();
        }
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
    }
}

struct OpenBundle {
    bundle: Arc<ParahumanBundle>,
    /// Composited raw RGBA8 skin textures by `skin_texture_key`, oldest first;
    /// shared with the builds running off the call.
    skin_textures: Arc<SkinTextures>,
    /// Bodies built from it, by what they were built from, oldest first.
    bodies: VecDeque<(BodyKey, BuiltBody)>,
}

/// The raw RGBA8 skin textures a bundle composed last, by the key of what they show.
type SkinTextures = Mutex<VecDeque<(u64, Arc<RgbaTexture>)>>;

/// Lightweight deterministic 256-bit (64 lowercase hex digits) mixer for
/// internal Engine resource identities — avoids pulling SHA-256 on trusted
/// internal keys.
struct FastIdentity([u64; 4]);

impl FastIdentity {
    fn new(domain: &[u8]) -> Self {
        let mut s = Self([
            0x243f_6a88_85a3_08d3,
            0x1319_8a2e_0370_7344,
            0xa409_3822_299f_31d0,
            0x082e_fa98_ec4e_6c89,
        ]);
        s.write(domain);
        s
    }

    fn write(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            let b = u64::from(byte);
            self.0[0] = (self.0[0] ^ b).wrapping_mul(0x1000_0000_01b3);
            self.0[1] = (self.0[1].rotate_left(7) ^ b.wrapping_mul(0x9e37_79b9_7f4a_7c15))
                .wrapping_mul(0xbf58_476d_1ce4_e5b9);
            self.0[2] =
                (self.0[2].rotate_right(11) ^ self.0[0]).wrapping_mul(0x94d0_49bb_1331_11eb);
            self.0[3] =
                (self.0[3].rotate_left(17) ^ self.0[1] ^ b).wrapping_mul(0x2545_f491_4f6c_dd1d);
        }
        // Domain-separate variable-length fields.
        self.write_u64(bytes.len() as u64);
    }

    fn write_u64(&mut self, value: u64) {
        let mut z = value.wrapping_add(0x9e37_79b9_7f4a_7c15);
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^= z >> 31;
        self.0[0] = (self.0[0] ^ z).wrapping_mul(0x1000_0000_01b3);
        self.0[1] = self.0[1].wrapping_add(z.rotate_left(13));
        self.0[2] ^= self.0[0].rotate_right(19).wrapping_add(z);
        self.0[3] = self.0[3].rotate_left(23) ^ self.0[1] ^ self.0[2];
    }

    fn finish_hex(mut self) -> String {
        for lane in 0..4 {
            let mut z = self.0[lane] ^ self.0[(lane + 1) & 3].rotate_left(29);
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            self.0[lane] = z ^ (z >> 31);
        }
        format!(
            "{:016x}{:016x}{:016x}{:016x}",
            self.0[0], self.0[1], self.0[2], self.0[3]
        )
    }
}

/// What a body is built from, beside its bundle: equal keys build equal
/// bodies.
#[derive(Clone, PartialEq)]
struct BodyKey {
    recipe: u64,
    lod: Lod,
    /// The clip pack's content identity.
    rest: String,
    skin_texture_size: u32,
    nearest: bool,
}

impl BodyKey {
    /// Deterministic 64-hex resource identity for a body built from `bundle`
    /// with this key.
    fn identity(&self, bundle: u64) -> String {
        let mut id = FastIdentity::new(b"parahuman-body/2");
        id.write_u64(bundle);
        id.write_u64(self.recipe);
        id.write_u64(
            ((self.lod as u64) << 33)
                | (u64::from(self.nearest) << 32)
                | u64::from(self.skin_texture_size),
        );
        id.write(self.rest.as_bytes());
        id.finish_hex()
    }
}

/// Everything a body is built from, owned, so it builds off the call.
struct BodyOrder {
    /// The body's identity ([`BodyKey::identity`]).
    identity: String,
    bundle: Arc<ParahumanBundle>,
    skin_textures: Arc<SkinTextures>,
    recipe: CharacterRecipe,
    lod: Lod,
    /// The decoded rest pose and `mixamorig:Hips` height of the clip pack.
    rest: Arc<ClipPackRest>,
    skin_texture_size: u32,
    nearest: bool,
}

/// A body built and admitted directly, not yet installed into a call.
#[derive(Clone)]
struct BuiltBody {
    resource: CsharpRenderResource,
    /// Optional composited raw RGBA8 skin texture for slot 0 (keyed by
    /// `skin_texture_key`, `nearest`).
    skin: Option<(u64, Arc<RgbaTexture>, bool)>,
    /// The bundle's `(piece, tint_srgb)` behind each of the GLB's materials `1 + i`.
    pieces: Vec<WornMaterialEntry>,
    height: f32,
    hips_scale: f32,
    recipe_key: u64,
}

/// A composited raw RGBA8 skin texture, kept or freshly composited (never PNG-encoded).
fn skin_texture(
    bundle: &ParahumanBundle,
    kept: &SkinTextures,
    recipe: &CharacterRecipe,
    size: u32,
) -> Result<(u64, Arc<RgbaTexture>), CsharpEngineServicesError> {
    let key = skin_texture_key(recipe, size);
    let lock = || kept.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((_, texture)) = lock().iter().find(|(kept, _)| *kept == key) {
        return Ok((key, Arc::clone(texture)));
    }
    let texture = Arc::new(
        bundle
            .compose_skin(recipe, size)
            .map_err(|error| character_error("CSHARP_CHARACTERS_SKIN", error.to_string()))?,
    );
    let mut kept = lock();
    if kept.len() == KEPT_SKIN_TEXTURES {
        kept.pop_front();
    }
    kept.push_back((key, Arc::clone(&texture)));
    Ok((key, texture))
}

/// Column-major f64 TRS compose matching `asset_import::animated_glb::three_compose_matrix`.
fn compose_rig_local_matrix(translation: [f32; 3], rotation: [f32; 4]) -> [f64; 16] {
    let [x, y, z, w] = rotation.map(f64::from);
    let x2 = x + x;
    let y2 = y + y;
    let z2 = z + z;
    let xx = x * x2;
    let xy = x * y2;
    let xz = x * z2;
    let yy = y * y2;
    let yz = y * z2;
    let zz = z * z2;
    let wx = w * x2;
    let wy = w * y2;
    let wz = w * z2;
    [
        1.0 - (yy + zz),
        xy + wz,
        xz - wy,
        0.0,
        xy - wz,
        1.0 - (xx + zz),
        yz + wx,
        0.0,
        xz + wy,
        yz - wx,
        1.0 - (xx + yy),
        0.0,
        f64::from(translation[0]),
        f64::from(translation[1]),
        f64::from(translation[2]),
        1.0,
    ]
}

/// Builds the renderer's `AnimationRigSignature` directly from `FittedRig`
/// without re-parsing the GLB.
fn rig_signature(rig: &FittedRig) -> AnimationRigSignature {
    let n = rig.joint_ids.len();
    let mut fingerprint_joints = Vec::with_capacity(n);
    let mut joints = Vec::with_capacity(n);
    for j in 0..n {
        let id = rig.joint_ids[j].clone();
        let parent = rig.joint_parents[j].map(|p| rig.joint_ids[usize::from(p)].clone());
        fingerprint_joints.push(AnimationRigFingerprintJoint {
            id: id.clone(),
            parent: parent.clone(),
            local_rest_matrix: compose_rig_local_matrix(
                rig.local_translations[j],
                rig.local_rotations[j],
            ),
            inverse_bind_matrix: rig.inverse_binds[j].map(f64::from),
        });
        joints.push(AnimationRigJoint { id, parent });
    }
    joints.sort_by(|left, right| left.id.cmp(&right.id));
    let roots: Vec<String> = joints
        .iter()
        .filter(|joint| joint.parent.is_none())
        .map(|joint| joint.id.clone())
        .collect();
    let root_joint_id = roots
        .first()
        .cloned()
        .expect("a fitted rig has a structural root");
    let bind_rest_hash =
        animation_rig_fingerprint(&fingerprint_joints).expect("fitted rig matrices are finite");
    AnimationRigSignature {
        joints,
        bind_rest_hash,
        bind_rest_convention: AnimationBindRestConvention::LocalMatrixV1,
        root_convention: AnimationRootConvention::InPlace,
        root_joint_id,
        structural_root_ids: roots,
        designated_motion_root_ids: Vec::new(),
        authored_pose_translation_joint_ids: Vec::new(),
    }
}

fn extend_bounds(min: &mut [f32; 3], max: &mut [f32; 3], positions: &[f32]) {
    for p in positions.as_chunks::<3>().0 {
        for a in 0..3 {
            min[a] = min[a].min(p[a]);
            max[a] = max[a].max(p[a]);
        }
    }
}

/// Builds and directly admits a body, on whichever thread creates it.
fn build_body(order: &BodyOrder) -> Result<BuiltBody, CsharpEngineServicesError> {
    #[cfg(test)]
    crate::appearance::CHARACTER_BODY_BUILDS.with(|count| count.set(count.get() + 1));
    let skin = match order.skin_texture_size {
        0 => None,
        size => {
            let (key, texture) =
                skin_texture(&order.bundle, &order.skin_textures, &order.recipe, size)?;
            Some((key, texture, order.nearest))
        }
    };
    let mut character = order
        .bundle
        .assemble(
            &order.recipe,
            AssembleOptions {
                lod: order.lod,
                // Faces draw close up; a Low body's face is a few triangles.
                build_expressions: order.lod == Lod::Medium,
                compose_skin_size: None,
            },
        )
        .map_err(|error| character_error("CSHARP_CHARACTERS_BODY", error.to_string()))?;
    let (target, pack_hips) = (&order.rest.0, order.rest.1);
    let rig = fit_rest(&mut character.body, &character.skinning, target)
        .map_err(|error| character_error("CSHARP_CHARACTERS_REST", error.to_string()))?;
    rig.repose_worn(&mut character.wardrobe);
    let face = character
        .expressions
        .take()
        .map(|expressions| rig.fit_face(expressions, &character.skinning))
        .transpose()
        .map_err(|error| character_error("CSHARP_CHARACTERS_REST", error.to_string()))?;

    // Skin material slot 0 carries the recipe's fallback colour in the GLB
    // (zero PNG encode/decode); when `skin_texture_size > 0`, `bind_body`
    // attaches a shared raw RGBA8 Engine texture material on slot 0.
    let skin_color = linear_color(order.recipe.param_str("style.skinTone", "#d8a584"));
    let glb = write_body_glb(
        &character.body,
        &character.skinning,
        &rig,
        BodySurface::Color(skin_color),
        &character.wardrobe,
        &order.bundle.wardrobe_pieces,
        false,
        face.as_ref(),
    );
    let path = format!(
        "parahuman/bodies/{:016x}-{}.glb",
        character.recipe_hash,
        match order.lod {
            Lod::Low => "low",
            Lod::Medium => "medium",
        }
    );

    // Compute bounds, rig signature, and material slots directly from memory —
    // zero GLB JSON re-parse and zero SHA-256 hashing.
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    extend_bounds(&mut min, &mut max, &character.body.positions);
    for part in &character.wardrobe.parts {
        extend_bounds(&mut min, &mut max, &part.positions);
    }
    if let Some(face) = &face {
        extend_bounds(&mut min, &mut max, &face.mouth.positions);
    }
    let bounds = MeshBoundsDescriptor { min, max };
    let pieces = worn_material_pieces(&character.wardrobe);
    let total_materials = 1 + pieces.len() + usize::from(face.is_some());
    let embedded_material_slots = (0..total_materials)
        .map(|slot| AnimatedMeshEmbeddedMaterialSlot {
            slot: slot as u16,
            source_material_slot: slot as u16,
        })
        .collect();
    let resource = CsharpRenderResource::admit_engine_animated_mesh_direct(
        format!("content/{path}"),
        crate::ContentBytes::from(glb),
        &order.identity,
        rig_signature(&rig),
        embedded_material_slots,
        bounds,
    );

    let landmarks = &character.landmarks;
    Ok(BuiltBody {
        resource,
        skin,
        pieces,
        height: landmarks.bounds_max[1] - landmarks.bounds_min[1],
        hips_scale: rig.root_height() / pack_hips,
        recipe_key: character.recipe_hash,
    })
}

fn character_error(code: &'static str, detail: impl Into<String>) -> CsharpEngineServicesError {
    CsharpEngineServicesError::new(code, detail)
}

fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_owned()
    } else {
        format!("{dir}/{name}")
    }
}

/// Linear RGBA of a `#rrggbb` sRGB colour.
fn linear_color(hex: &str) -> [f32; 4] {
    let hex = hex.trim().trim_start_matches('#');
    let channel = |at: usize| {
        let value = hex
            .get(at..at + 2)
            .and_then(|digits| u8::from_str_radix(digits, 16).ok())
            .unwrap_or(200);
        let c = f32::from(value) / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    [channel(0), channel(2), channel(4), 1.0]
}

/// Identifies a wardrobe texture's encoding from its declared mime type or
/// magic bytes, without ever dropping valid JPEG/WebP images.
fn detect_texture_encoding(mime: &str, bytes: &[u8]) -> (TextureEncoding, &'static str) {
    if mime.eq_ignore_ascii_case("image/jpeg") || bytes.starts_with(b"\xFF\xD8\xFF") {
        (TextureEncoding::Jpeg, "jpg")
    } else if mime.eq_ignore_ascii_case("image/webp")
        || (bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP")
    {
        (TextureEncoding::Webp, "webp")
    } else {
        (TextureEncoding::PngRgba8, "png")
    }
}

/// Sniffs `[width, height]` from a PNG, JPEG, or WebP header without decoding
/// pixels; falls back to `[1, 1]` if header metadata is non-standard.
fn sniff_image_dimensions(encoding: TextureEncoding, bytes: &[u8]) -> [u32; 2] {
    match encoding {
        TextureEncoding::PngRgba8 => {
            if bytes.len() >= 24 && bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
                let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
                let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
                if w > 0 && h > 0 {
                    return [w, h];
                }
            }
        }
        TextureEncoding::Jpeg => {
            let mut i = 2usize;
            while i + 9 < bytes.len() {
                if bytes[i] != 0xFF {
                    break;
                }
                while i < bytes.len() && bytes[i] == 0xFF {
                    i += 1;
                }
                if i >= bytes.len() {
                    break;
                }
                let marker = bytes[i];
                i += 1;
                if matches!(marker, 0xD8 | 0xD9 | 0x01 | 0xD0..=0xD7) {
                    continue;
                }
                if i + 2 > bytes.len() {
                    break;
                }
                let len = u16::from_be_bytes([bytes[i], bytes[i + 1]]) as usize;
                if matches!(
                    marker,
                    0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF
                ) && i + 7 <= bytes.len()
                {
                    let h = u32::from(u16::from_be_bytes([bytes[i + 3], bytes[i + 4]]));
                    let w = u32::from(u16::from_be_bytes([bytes[i + 5], bytes[i + 6]]));
                    if w > 0 && h > 0 {
                        return [w, h];
                    }
                }
                if len < 2 || i + len > bytes.len() {
                    break;
                }
                i += len;
            }
        }
        TextureEncoding::Webp => {
            if bytes.len() >= 30 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
                match &bytes[12..16] {
                    b"VP8 " => {
                        let w = u32::from(u16::from_le_bytes([bytes[26], bytes[27]]) & 0x3FFF);
                        let h = u32::from(u16::from_le_bytes([bytes[28], bytes[29]]) & 0x3FFF);
                        if w > 0 && h > 0 {
                            return [w, h];
                        }
                    }
                    b"VP8L" if bytes.len() >= 25 => {
                        let bits = u32::from_le_bytes([bytes[21], bytes[22], bytes[23], bytes[24]]);
                        let w = (bits & 0x3FFF) + 1;
                        let h = ((bits >> 14) & 0x3FFF) + 1;
                        if w > 0 && h > 0 {
                            return [w, h];
                        }
                    }
                    b"VP8X" => {
                        let w = u32::from_le_bytes([bytes[24], bytes[25], bytes[26], 0]) + 1;
                        let h = u32::from_le_bytes([bytes[27], bytes[28], bytes[29], 0]) + 1;
                        if w > 0 && h > 0 {
                            return [w, h];
                        }
                    }
                    _ => {}
                }
            }
        }
        TextureEncoding::RawRgba8 => {}
    }
    [1, 1]
}

fn default_material_request(
    color: NativeColor,
    texture: u64,
    texture_tint: NativeColor,
    roughness: f32,
    metalness: f32,
    double_sided: bool,
) -> NativeMaterialRequest {
    NativeMaterialRequest {
        color,
        texture: NativeRenderResourceReference { value: texture },
        roughness,
        texture_tint,
        emission_color: NativeVec3::default(),
        emission_intensity: 0.0,
        double_sided,
        alpha_mode: NativeMaterialAlphaMode::Opaque,
        alpha_cutoff: 0.5,
        metalness,
        normal_map: NativeRenderResourceReference::default(),
        normal_scale: 1.0,
        triplanar_sharpness: 0.0,
        shader: Default::default(),
        texture_scale: NativeVec2::default(),
        texture_offset: NativeVec2::default(),
        stochastic_tiling: 0.0,
        unlit: false,
        emission_map: NativeRenderResourceReference::default(),
        occlusion_map: NativeRenderResourceReference::default(),
        orm_map: Default::default(),
        occlusion_strength: 0.0,
        flat_shading: false,
        keep_dry: false,
        wind_bend: 0.0,
        wind_flutter: 0.0,
        water: Default::default(),
        translucent_shadow: false,
        sinks_under_snow: false,
        billboard: Default::default(),
        screen_reflection: 0.0,
    }
}

impl RuntimeAppearanceBridge {
    fn open_character_bundle(
        &mut self,
        request: NativeCharacterBundleRequest,
    ) -> Result<NativeCharacterBundleHandle, CsharpEngineServicesError> {
        // SAFETY: the borrowed path is copied before the direct call returns.
        let path = unsafe {
            borrowed_utf8(
                request.path.bytes,
                request.path.len,
                "character bundle path",
            )?
        }
        .to_owned();
        let manifest = self.content_path(&path)?;
        let dir = path.rsplit_once('/').map_or("", |(dir, _)| dir).to_owned();
        let bundle = ParahumanBundle::load(|file| {
            if file == "manifest.json" {
                return Some(manifest.bytes.clone());
            }
            self.content_path(&join(&dir, file))
                .ok()
                .map(|content| content.bytes)
        })
        .map_err(|error| {
            character_error(
                "CSHARP_CHARACTERS_BUNDLE",
                format!("`{path}` is not a parahuman-data/1 bundle the Engine reads: {error}"),
            )
        })?;
        self.characters.next += 1;
        let handle = self.characters.next;
        self.characters.bundles.insert(
            handle,
            OpenBundle {
                bundle: Arc::new(bundle),
                skin_textures: Default::default(),
                bodies: VecDeque::new(),
            },
        );
        Ok(NativeCharacterBundleHandle { value: handle })
    }

    /// Closes a bundle and drops its lookup caches. Shared skin and wardrobe
    /// materials still referenced by live appearances remain alive until those
    /// appearances are disposed, then release automatically; materials already
    /// unreferenced are destroyed immediately.
    fn close_character_bundle(
        &mut self,
        bundle: NativeCharacterBundleHandle,
    ) -> Result<(), CsharpEngineServicesError> {
        self.character_bundle(bundle)?;
        let staged = self.staged_mut()?;
        let state = &mut staged.state;
        let mut retiring = Vec::new();
        state.character_materials.retain(|key, &mut material| {
            if key.bundle() == bundle.value {
                retiring.push(material);
                false
            } else {
                true
            }
        });
        state
            .character_piece_textures
            .retain(|&(b, _), _| b != bundle.value);
        if !retiring.is_empty() {
            let retired_set: BTreeSet<u64> = retiring.iter().copied().collect();
            for defaults in state.animated_default_materials.values_mut() {
                defaults.retain(|(_, mat)| !retired_set.contains(mat));
            }
            state
                .animated_default_materials
                .retain(|_, defaults| !defaults.is_empty());
            state.retired_character_materials.extend(retiring);
        }
        reap_retired_character_materials(state);
        release_unowned_internal_resources(state);
        staged.reconcile_resources = true;
        self.characters.bundles.remove(&bundle.value);
        Ok(())
    }

    /// Shared Engine material for a composited raw RGBA8 skin texture (slot 0),
    /// keyed by `(bundle, skin_key, nearest)`.
    fn skin_material(
        &mut self,
        bundle: u64,
        skin_key: u64,
        texture: &RgbaTexture,
        nearest: bool,
    ) -> Result<u64, CsharpEngineServicesError> {
        let key = CharacterMaterialKey::Skin {
            bundle,
            skin_key,
            nearest,
        };
        if let Some(&material) = self.staged_ref()?.state.character_materials.get(&key) {
            return Ok(material);
        }
        let mut id = FastIdentity::new(b"parahuman-skin/1");
        id.write_u64(bundle);
        id.write_u64(skin_key);
        id.write_u64(u64::from(nearest));
        let identity_hex = id.finish_hex();
        let filter = if nearest {
            NativeTextureFilter::Nearest
        } else {
            NativeTextureFilter::Linear
        };
        let resource = CsharpRenderResource::admit_engine_texture(
            format!("content/parahuman/bundle-{bundle}/skin/{skin_key:016x}.rgba8"),
            crate::ContentBytes::from(texture.rgba.clone()),
            &identity_hex,
            [texture.width, texture.height],
            TextureEncoding::RawRgba8,
            filter,
            NativeTextureWrap::Clamp,
            NativeTextureColorSpace::Srgb,
        );
        let tex_handle = self.staged_mut()?.state.render_resources.stage(resource)?;
        let white = NativeColor {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
        };
        let built = self.build_material(default_material_request(
            white, tex_handle, white, 0.8, 0.0, false,
        ))?;
        let material = self.install_material(built).value;
        self.staged_mut()?
            .state
            .character_materials
            .insert(key, material);
        Ok(material)
    }

    /// Shared Engine material `bundle` draws its wardrobe piece `(index, tint_srgb)`
    /// with, made on first use. One GPU texture per `(bundle, index)` is shared
    /// across all tint variants (e.g. different beard colours).
    fn piece_material(
        &mut self,
        bundle: u64,
        index: usize,
        tint_srgb: Option<[u8; 3]>,
        piece: &WardrobePiece,
    ) -> Result<u64, CsharpEngineServicesError> {
        let key = CharacterMaterialKey::Piece {
            bundle,
            index,
            tint_srgb,
        };
        if let Some(&material) = self.staged_ref()?.state.character_materials.get(&key) {
            return Ok(material);
        }
        let surface = &piece.material;
        let texture = match &surface.texture {
            Some(image) => {
                let existing = self
                    .staged_ref()?
                    .state
                    .character_piece_textures
                    .get(&(bundle, index))
                    .copied()
                    .filter(|&handle| {
                        self.staged_ref()
                            .ok()
                            .is_some_and(|s| s.state.render_resources.get(handle).is_some())
                    });
                if let Some(handle) = existing {
                    handle
                } else {
                    let (encoding, ext) = detect_texture_encoding(&image.mime_type, &image.bytes);
                    let dimensions = sniff_image_dimensions(encoding, &image.bytes);
                    let mut id = FastIdentity::new(b"parahuman-piece/1");
                    id.write_u64(bundle);
                    id.write_u64(index as u64);
                    id.write(piece.slot.as_bytes());
                    id.write(piece.id.as_bytes());
                    let identity_hex = id.finish_hex();
                    let filter = if image.nearest {
                        NativeTextureFilter::NearestMipmapped
                    } else {
                        NativeTextureFilter::Linear
                    };
                    let resource = CsharpRenderResource::admit_engine_texture(
                        format!(
                            "content/parahuman/bundle-{bundle}/wardrobe/{}/{}.{ext}",
                            piece.slot, piece.id
                        ),
                        crate::ContentBytes::from(image.bytes.as_slice()),
                        &identity_hex,
                        dimensions,
                        encoding,
                        filter,
                        NativeTextureWrap::Repeat,
                        NativeTextureColorSpace::Srgb,
                    );
                    let handle = self.staged_mut()?.state.render_resources.stage(resource)?;
                    self.staged_mut()?
                        .state
                        .character_piece_textures
                        .insert((bundle, index), handle);
                    handle
                }
            }
            None => 0,
        };
        let [r, g, b, a] = surface.base_color;
        let tint = match tint_srgb {
            Some(rgb) => {
                let [tr, tg, tb] = srgb_to_linear_rgb(rgb);
                NativeColor {
                    r: tr,
                    g: tg,
                    b: tb,
                    a: 1.0,
                }
            }
            None => NativeColor {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: 1.0,
            },
        };
        let built = self.build_material(default_material_request(
            NativeColor { r, g, b, a },
            texture,
            tint,
            surface.roughness,
            surface.metallic,
            surface.double_sided,
        ))?;
        let material = self.install_material(built).value;
        self.staged_mut()?
            .state
            .character_materials
            .insert(key, material);
        Ok(material)
    }

    fn character_bundle(
        &mut self,
        bundle: NativeCharacterBundleHandle,
    ) -> Result<&mut OpenBundle, CsharpEngineServicesError> {
        self.characters
            .bundles
            .get_mut(&bundle.value)
            .ok_or_else(|| character_error("CSHARP_CHARACTERS_BUNDLE", "the bundle is not open"))
    }

    fn generate_character_recipe(
        &mut self,
        request: NativeCharacterRecipeRequest,
    ) -> Result<NativeByteResult, CsharpEngineServicesError> {
        let archetype = match request.archetype {
            NativeNpcArchetype::Townsfolk => NpcArchetype::Townsfolk,
            NativeNpcArchetype::Guard => NpcArchetype::Guard,
            NativeNpcArchetype::Adventurer => NpcArchetype::Adventurer,
            NativeNpcArchetype::Noble => NpcArchetype::Noble,
        };
        let gender = match request.gender {
            NativeCharacterGender::Seeded => None,
            NativeCharacterGender::Female => Some(Gender::Female),
            NativeCharacterGender::Male => Some(Gender::Male),
        };
        let recipe = self.character_bundle(request.bundle)?.bundle.generate_npc(
            request.seed,
            archetype,
            gender,
        );
        let bytes: Arc<[u8]> = serde_json::to_vec(&recipe)
            .expect("a recipe serializes")
            .into();
        let result = NativeByteResult {
            bytes: bytes.as_ptr(),
            len: bytes.len(),
        };
        self.borrowed.hold(bytes);
        Ok(result)
    }

    /// The decoded rest pose and `mixamorig:Hips` height of `pack`, cached by
    /// the pack's content identity.
    fn clip_pack_rest(
        &mut self,
        pack: NativeRenderResourceHandle,
    ) -> Result<(Arc<ClipPackRest>, String), CsharpEngineServicesError> {
        let resource = self.resource(pack.value)?;
        if resource.kind() != CsharpRenderResourceKind::AnimationClipPack {
            return Err(character_error(
                "CSHARP_CHARACTERS_REST",
                "a body is fitted to an admitted animation clip pack",
            ));
        }
        let identity = resource.content_hash().to_owned();
        if let Some(cached) = self.characters.rests.get(&identity) {
            return Ok((Arc::clone(cached), identity));
        }
        let decoded = Arc::new(clip_rig_rest(resource.bytes())?);
        self.characters
            .rests
            .insert(identity.clone(), Arc::clone(&decoded));
        Ok((decoded, identity))
    }
}

/// The rest of a clip pack's Mixamo joints in model space (absorbing any
/// Mixamo root ancestor transform such as a 0.01 cm-to-m or Z-up Armature
/// wrapper), and its `mixamorig:Hips` rest height.
fn clip_rig_rest(pack: &[u8]) -> Result<ClipPackRest, CsharpEngineServicesError> {
    let rig = ::animation_pose::Rig::decode(pack)
        .map_err(|error| character_error("CSHARP_CHARACTERS_REST", error))?;
    let (joints, _above) = rig.rest_joints();
    let hips = joints
        .iter()
        .find(|joint| joint.name == "mixamorig:Hips")
        .map(|joint| joint.translation[1])
        .filter(|y| y.is_finite() && *y > 1e-4)
        .ok_or_else(|| {
            character_error(
                "CSHARP_CHARACTERS_REST",
                "the clip pack has no usable `mixamorig:Hips` joint",
            )
        })?;
    let target = joints
        .into_iter()
        .map(|joint| TargetJoint {
            name: joint.name,
            translation: joint.translation,
            rotation: joint.rotation,
        })
        .collect();
    Ok((target, hips))
}

impl RuntimeAppearanceBridge {
    fn create_character_body(
        &mut self,
        request: NativeCharacterBodyRequest,
    ) -> Result<NativeCharacterBody, CsharpEngineServicesError> {
        // SAFETY: the borrowed recipe is read before the direct call returns.
        let recipe_bytes = unsafe {
            borrowed_slice(request.recipe.bytes, request.recipe.len, "character recipe")?
        };
        let recipe = CharacterRecipe::from_bytes(recipe_bytes).map_err(|error| {
            character_error(
                "CSHARP_CHARACTERS_RECIPE",
                format!("the recipe is not a parahuman/1 recipe: {error}"),
            )
        })?;
        let lod = match request.lod {
            NativeCharacterLod::Low => Lod::Low,
            NativeCharacterLod::Medium => Lod::Medium,
        };
        let (rest, rest_identity) = self.clip_pack_rest(request.rest_from)?;
        let key = BodyKey {
            recipe: recipe.cache_key(),
            lod,
            rest: rest_identity,
            skin_texture_size: request.skin_texture_size,
            nearest: request.nearest,
        };
        let open = self.character_bundle(request.bundle)?;
        let identity = key.identity(request.bundle.value);
        let kept = open
            .bodies
            .iter()
            .find(|(kept, _)| *kept == key)
            .map(|(_, body)| body.clone());
        if let Some(body) = kept {
            return self.admit_body(request.bundle, body, request.deferred);
        }
        let open = self.character_bundle(request.bundle)?;
        let order = BodyOrder {
            identity,
            bundle: Arc::clone(&open.bundle),
            skin_textures: Arc::clone(&open.skin_textures),
            recipe,
            lod,
            rest,
            skin_texture_size: request.skin_texture_size,
            nearest: request.nearest,
        };
        if request.deferred {
            return self.build_body_deferred(request.bundle, key, order);
        }
        let body = build_body(&order)?;
        self.keep_body(request.bundle.value, key, &body);
        self.admit_body(request.bundle, body, false)
    }

    /// Keeps a built body in its bundle, if it is open.
    fn keep_body(&mut self, bundle: u64, key: BodyKey, body: &BuiltBody) {
        let Some(open) = self.characters.bundles.get_mut(&bundle) else {
            return;
        };
        if open.bodies.iter().any(|(kept, _)| *kept == key) {
            return;
        }
        if open.bodies.len() == KEPT_BODIES {
            open.bodies.pop_front();
        }
        open.bodies.push_back((key, body.clone()));
    }

    /// Reserves the body's mesh and queues it onto the bounded worker pool,
    /// with this call's preparation batch; a body of the same identity already
    /// open or building is that one.
    fn build_body_deferred(
        &mut self,
        bundle: NativeCharacterBundleHandle,
        key: BodyKey,
        order: BodyOrder,
    ) -> Result<NativeCharacterBody, CsharpEngineServicesError> {
        self.join_preparation_batch()?;
        let batch = self.preparation_batch();
        let state = &mut self.staged_mut()?.state;
        let (mesh, fresh) = state
            .render_resources
            .reserve(&format!("animated-mesh-resource/{}", order.identity))?;
        if !fresh {
            return self.read_character_body(NativeRenderResourceHandle { value: mesh });
        }
        if self.characters.pool.is_none() {
            match CharacterBuildPool::new() {
                Ok(pool) => self.characters.pool = Some(pool),
                Err(error) => {
                    self.staged_mut()?
                        .state
                        .render_resources
                        .release_reserved(mesh);
                    return Err(character_error(
                        "CSHARP_CHARACTERS_BODY",
                        format!("no worker thread to build the body: {error}"),
                    ));
                }
            }
        }
        let recipe_key = key.recipe;
        self.characters.pending.insert(
            mesh,
            PendingBodyBuild {
                bundle: bundle.value,
                batch,
                key,
            },
        );
        self.characters
            .pool
            .as_ref()
            .expect("pool initialized above")
            .submit(QueuedBodyJob { mesh, order });
        Ok(NativeCharacterBody {
            mesh: NativeRenderResourceHandle { value: mesh },
            ready: false,
            height: 0.0,
            hips_scale: 0.0,
            recipe_key,
        })
    }

    /// Takes in the bodies built since the last call, without waiting for
    /// any still building: each fills its reserved mesh, unless that was
    /// released, and is kept by its bundle.
    pub(crate) fn take_in_character_bodies(&mut self) {
        let drawn = self
            .renderer_preparation
            .map(|renderer| renderer.completed_batch);
        self.characters
            .settling
            .retain(|(_, defined)| drawn.is_some_and(|drawn| drawn < *defined));
        if self.characters.pending.is_empty() || self.staged.is_none() {
            return;
        }
        let mut finished = Vec::new();
        if let Some(pool) = &self.characters.pool {
            while let Ok(item) = pool.results.try_recv() {
                finished.push(item);
            }
        }
        for (mesh, built) in finished {
            let Some(build) = self.characters.pending.remove(&mesh) else {
                continue;
            };
            let filled = built.and_then(|body| {
                self.keep_body(build.bundle, build.key, &body);
                self.fill_body(build.bundle, mesh, body)
            });
            match filled {
                Ok(true) => {
                    if drawn.is_some() {
                        let defined = self.preparation_batch();
                        self.characters.settling.push((build.batch, defined));
                    }
                }
                Ok(false) => {}
                Err(error) => {
                    self.characters.failed_builds += 1;
                    if let Ok(call) = self.staged_mut() {
                        call.state.render_resources.fail(mesh, error);
                    }
                }
            }
        }
    }

    /// Puts a built body under its reserved mesh, defined off the update.
    /// False when the mesh is no longer waiting for it.
    fn fill_body(
        &mut self,
        bundle: u64,
        mesh: u64,
        body: BuiltBody,
    ) -> Result<bool, CsharpEngineServicesError> {
        let mut resource = body.resource.clone();
        resource.defer();
        if !self
            .staged_mut()?
            .state
            .render_resources
            .fill(mesh, resource)
        {
            return Ok(false);
        }
        self.define_deferred_animated_mesh(mesh)?;
        self.bind_body(bundle, NativeRenderResourceHandle { value: mesh }, &body)?;
        Ok(true)
    }

    /// The oldest preparation batch a character body is still building or
    /// settling for, how many are building, and how many builds failed.
    pub(crate) fn character_bodies_preparing(&self) -> (Option<u64>, u32, u64) {
        let library = &self.characters;
        let drawn = self
            .renderer_preparation
            .map(|renderer| renderer.completed_batch);
        let settling = library
            .settling
            .iter()
            .filter(|(_, defined)| drawn.is_some_and(|drawn| drawn < *defined))
            .map(|(batch, _)| *batch);
        let oldest = library
            .pending
            .values()
            .map(|build| build.batch)
            .chain(settling)
            .min();
        (oldest, library.pending.len() as u32, library.failed_builds)
    }

    /// A body by its mesh: built or still building.
    fn read_character_body(
        &self,
        mesh: NativeRenderResourceHandle,
    ) -> Result<NativeCharacterBody, CsharpEngineServicesError> {
        let state = self.staged_ref().map_or(&self.state, |call| &call.state);
        if let Some(body) = state.character_bodies.get(&mesh.value) {
            return Ok(*body);
        }
        if state.render_resources.is_preparing(mesh.value) {
            let recipe_key = self
                .characters
                .pending
                .get(&mesh.value)
                .map_or(0, |build| build.key.recipe);
            return Ok(NativeCharacterBody {
                mesh,
                ready: false,
                height: 0.0,
                hips_scale: 0.0,
                recipe_key,
            });
        }
        state.render_resources.resource(mesh.value)?;
        Err(character_error(
            "CSHARP_CHARACTERS_BODY",
            "the mesh is not a character body",
        ))
    }

    /// Admits a built body to the call, its skin and worn pieces drawing with
    /// the bundle's shared materials.
    fn admit_body(
        &mut self,
        bundle: NativeCharacterBundleHandle,
        body: BuiltBody,
        deferred: bool,
    ) -> Result<NativeCharacterBody, CsharpEngineServicesError> {
        let mesh = self.admit_imported_animated_mesh(body.resource.clone(), deferred)?;
        self.bind_body(bundle.value, mesh, &body)
    }

    /// A body's mesh drawing its skin (slot 0) and worn pieces (slots 1..N)
    /// with the bundle's shared materials when the bundle is still open.
    fn bind_body(
        &mut self,
        bundle: u64,
        mesh: NativeRenderResourceHandle,
        body: &BuiltBody,
    ) -> Result<NativeCharacterBody, CsharpEngineServicesError> {
        let built = NativeCharacterBody {
            mesh,
            ready: true,
            height: body.height,
            hips_scale: body.hips_scale,
            recipe_key: body.recipe_key,
        };
        self.staged_mut()?
            .state
            .character_bodies
            .insert(mesh.value, built);
        let Some(open) = self.characters.bundles.get(&bundle) else {
            return Ok(built);
        };
        let wardrobe = Arc::clone(&open.bundle);
        let mut defaults = Vec::with_capacity(body.pieces.len() + usize::from(body.skin.is_some()));
        if let Some((skin_key, skin_tex, nearest)) = &body.skin {
            let material = self.skin_material(bundle, *skin_key, skin_tex, *nearest)?;
            defaults.push((0, material));
        }
        // The GLB's material `1 + i` is `pieces[i]`; slot equals source slot.
        for (i, &entry) in body.pieces.iter().enumerate() {
            let material = self.piece_material(
                bundle,
                entry.piece,
                entry.tint_srgb,
                &wardrobe.wardrobe_pieces[entry.piece],
            )?;
            let source = u16::try_from(1 + i).expect("a body wears few pieces");
            let slot = self
                .resource(mesh.value)?
                .animated_mesh()
                .and_then(|asset| {
                    asset
                        .embedded_material_slots
                        .iter()
                        .find(|slot| slot.source_material_slot == source)
                })
                .map(|slot| slot.slot);
            if let Some(slot) = slot {
                defaults.push((slot, material));
            }
        }
        if !defaults.is_empty() {
            self.staged_mut()?
                .state
                .animated_default_materials
                .insert(mesh.value, defaults);
        }
        Ok(built)
    }
}

fn respond<T>(
    context: *mut c_void,
    result: *mut T,
    call: impl FnOnce(&mut RuntimeAppearanceBridge) -> Result<T, CsharpEngineServicesError>,
) -> i32 {
    if context.is_null() || result.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeAppearanceBridge>() };
    match call(bridge) {
        Ok(value) => {
            unsafe { *result = value };
            ABI_OK
        }
        Err(error) => {
            bridge.record_operation_error(error);
            0
        }
    }
}

unsafe extern "C" fn open_bundle(
    context: *mut c_void,
    request: *const NativeCharacterBundleRequest,
    result: *mut NativeCharacterBundleHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if request.is_null() {
            return 0;
        }
        // SAFETY: the request is read before the direct call returns.
        let request = unsafe { *request };
        respond(context, result, |bridge| {
            bridge.open_character_bundle(request)
        })
    })
}

unsafe extern "C" fn close_bundle(
    context: *mut c_void,
    bundle: NativeCharacterBundleHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        appearance_void(context, |bridge| bridge.close_character_bundle(bundle))
    })
}

unsafe extern "C" fn generate_recipe(
    context: *mut c_void,
    request: *const NativeCharacterRecipeRequest,
    result: *mut NativeByteResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if request.is_null() {
            return 0;
        }
        // SAFETY: the request is read before the direct call returns.
        let request = unsafe { *request };
        respond(context, result, |bridge| {
            bridge.generate_character_recipe(request)
        })
    })
}

unsafe extern "C" fn create_body(
    context: *mut c_void,
    request: *const NativeCharacterBodyRequest,
    result: *mut NativeCharacterBody,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if request.is_null() {
            return 0;
        }
        // SAFETY: the request is read before the direct call returns.
        let request = unsafe { *request };
        respond(context, result, |bridge| {
            bridge.create_character_body(request)
        })
    })
}

unsafe extern "C" fn read_body(
    context: *mut c_void,
    mesh: NativeRenderResourceHandle,
    result: *mut NativeCharacterBody,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        respond(context, result, |bridge| bridge.read_character_body(mesh))
    })
}

/// A portrait the Engine plays on an animation instance: parahuman's
/// portrait controller, played on unscaled host time, and where its eight
/// expressions fall among the instance's morph weights.
#[derive(Clone)]
pub(crate) struct Portrait {
    controller: PortraitAnimController,
    /// Each expression's place among the mesh's morph targets.
    places: [Option<usize>; 8],
    /// Its expressions' weights there.
    weights: [f32; 8],
}

impl Portrait {
    /// Plays on by `elapsed` host seconds.
    pub(crate) fn play(&mut self, elapsed: f64) {
        self.weights = self.controller.tick(elapsed as f32).weights;
    }

    /// Its expressions' weights in place of `weights`' own.
    pub(crate) fn weigh(&self, weights: &mut Vec<f32>) {
        for (place, weight) in self.places.iter().zip(self.weights) {
            if let Some(place) = *place {
                if weights.len() <= place {
                    weights.resize(place + 1, 0.0);
                }
                weights[place] = weight;
            }
        }
    }
}

impl RuntimeAppearanceBridge {
    fn set_character_portrait(
        &mut self,
        request: &NativeCharacterPortraitRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let handle = request.instance.value;
        let state = &self.staged_ref()?.state;
        let instance = state.animation_instances.get(&handle).ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_ANIMATION_INSTANCE",
                "animation instance is not live",
            )
        })?;
        let fresh = match &instance.portrait {
            Some(_) => None,
            None => {
                let resource = state
                    .animated_appearances
                    .get(&instance.appearance)
                    .copied()
                    .unwrap_or_default();
                let model = self.pose_model(resource)?;
                let targets = model.morph_targets();
                let places =
                    EXPRESSION_NAMES.map(|name| targets.iter().position(|target| target == name));
                if places.iter().all(Option::is_none) {
                    return Err(character_error(
                        "CSHARP_CHARACTERS_PORTRAIT",
                        "the instance's mesh has no facial expressions: a Medium body carries them",
                    ));
                }
                let mut controller = PortraitAnimController::new(handle);
                // Gaze waits on eyes in the bundle.
                controller.eye_dart = false;
                Some(Box::new(Portrait {
                    controller,
                    places,
                    weights: [0.0; 8],
                }))
            }
        };
        let state = &mut *self.staged_mut()?.state;
        let instance = state
            .animation_instances
            .get_mut(&handle)
            .expect("checked above");
        if let Some(fresh) = fresh {
            instance.portrait = Some(fresh);
        }
        let portrait = instance.portrait.as_mut().expect("set above");
        let controller = &mut portrait.controller;
        controller.set_mood(match request.mood {
            NativeCharacterMood::Neutral => PortraitMood::Neutral,
            NativeCharacterMood::Happy => PortraitMood::Happy,
            NativeCharacterMood::Stern => PortraitMood::Stern,
            NativeCharacterMood::Surprised => PortraitMood::Surprised,
            NativeCharacterMood::Angry => PortraitMood::Angry,
            NativeCharacterMood::Wink => PortraitMood::Wink,
        });
        let e = &request.expression;
        let added = [
            e.blink_left,
            e.blink_right,
            e.mouth_open,
            e.mouth_oh,
            e.mouth_smile,
            e.mouth_frown,
            e.brow_up,
            e.brow_furrow,
        ];
        for (base, added) in controller.base_weights.iter_mut().zip(added) {
            *base = (*base + added).clamp(0.0, 1.0);
        }
        controller.speech_level = request.speech_level.clamp(0.0, 1.0);
        controller.auto_blink = request.auto_blink;
        Ok(())
    }

    fn clear_character_portrait(
        &mut self,
        instance: NativeAnimationInstanceHandle,
    ) -> Result<(), CsharpEngineServicesError> {
        let state = &mut *self.staged_mut()?.state;
        let instance = state
            .animation_instances
            .get_mut(&instance.value)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_ANIMATION_INSTANCE",
                    "animation instance is not live",
                )
            })?;
        instance.portrait = None;
        Ok(())
    }
}

unsafe extern "C" fn set_portrait(
    context: *mut c_void,
    request: *const NativeCharacterPortraitRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if request.is_null() {
            return 0;
        }
        animation_void(context, |bridge| {
            bridge.set_character_portrait(unsafe { &*request })
        })
    })
}

unsafe extern "C" fn clear_portrait(
    context: *mut c_void,
    instance: NativeAnimationInstanceHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        animation_void(context, |bridge| bridge.clear_character_portrait(instance))
    })
}

pub(crate) fn api(bridge: &mut RuntimeAppearanceBridge) -> NativeCharactersApi {
    NativeCharactersApi {
        context: (bridge as *mut RuntimeAppearanceBridge).cast(),
        open_bundle,
        close_bundle,
        generate_recipe,
        create_body,
        read_body,
        set_portrait,
        clear_portrait,
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// A Mixamo clip pack resting with its arms near horizontal, unlike the
    /// synthetic figure's 45-degree A-pose.
    const PACK: &[u8] =
        include_bytes!("../../../../../fixtures/csharp-cloak-comparison/content/mage.clips.glb");
    const MANIFEST: &str = "people/parahuman/manifest.json";

    fn utf8(value: &str) -> NativeUtf8Slice {
        NativeUtf8Slice {
            bytes: value.as_ptr(),
            len: value.len(),
        }
    }

    /// The synthetic parahuman bundle without `skip`, and the clip pack.
    fn content(skip: &str) -> BTreeMap<String, crate::ContentBytes> {
        let mut content: BTreeMap<String, crate::ContentBytes> =
            parahuman_core::synthetic::bundle_files()
                .into_iter()
                .filter(|(path, _)| path != skip)
                .map(|(path, bytes)| (format!("people/parahuman/{path}"), bytes.into()))
                .collect();
        content.insert("mage.clips.glb".to_owned(), crate::ContentBytes::from(PACK));
        content
    }

    /// The synthetic parahuman bundle and the clip pack, as content.
    pub(crate) fn characters_content_for_test() -> BTreeMap<String, crate::ContentBytes> {
        content("")
    }

    /// A `Medium` synthetic body as object 7, published in the open call,
    /// with a talking, blinking `Happy` portrait; its morph weights are in
    /// `EXPRESSION_NAMES` order.
    pub(crate) fn portrait_for_test(
        bridge: &mut RuntimeAppearanceBridge,
    ) -> NativeAnimationInstanceHandle {
        let bundle = open(bridge);
        let pack = pack(bridge);
        let recipe = recipe(bridge, bundle);
        let created = bridge
            .create_character_body(body(bundle, &recipe, pack))
            .unwrap();
        let shown = appearance(bridge, created.mesh);
        let instance = bridge
            .create_animation_instance(NativeAnimationInstanceRequest {
                appearance: shown,
                object_id: 7,
            })
            .unwrap();
        let fact = super::super::tests::appearance_fact(shown);
        unsafe { bridge.stage_snapshot(&fact, 1) }.unwrap();
        bridge
            .set_character_portrait(&NativeCharacterPortraitRequest {
                instance,
                mood: NativeCharacterMood::Happy,
                expression: NativeCharacterExpression::default(),
                speech_level: 1.0,
                auto_blink: true,
            })
            .unwrap();
        instance
    }

    fn bridge(skip: &str) -> RuntimeAppearanceBridge {
        let mut bridge =
            RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), content(skip));
        bridge.begin_call();
        bridge
    }

    fn open(bridge: &mut RuntimeAppearanceBridge) -> NativeCharacterBundleHandle {
        bridge
            .open_character_bundle(NativeCharacterBundleRequest {
                path: utf8(MANIFEST),
            })
            .expect("the synthetic bundle opens")
    }

    fn pack(bridge: &mut RuntimeAppearanceBridge) -> NativeRenderResourceHandle {
        bridge
            .open_animation_clip_pack(&NativeAnimationClipPackResourceRequest {
                path: utf8("mage.clips.glb"),
            })
            .expect("the clip pack is admitted")
    }

    fn recipe(
        bridge: &mut RuntimeAppearanceBridge,
        bundle: NativeCharacterBundleHandle,
    ) -> Vec<u8> {
        let held = bridge
            .generate_character_recipe(NativeCharacterRecipeRequest {
                bundle,
                seed: 7,
                archetype: NativeNpcArchetype::Guard,
                gender: NativeCharacterGender::Seeded,
            })
            .expect("a recipe");
        // SAFETY: the bridge holds the recipe until its next call.
        unsafe { std::slice::from_raw_parts(held.bytes, held.len) }.to_vec()
    }

    fn body(
        bundle: NativeCharacterBundleHandle,
        recipe: &[u8],
        rest_from: NativeRenderResourceHandle,
    ) -> NativeCharacterBodyRequest {
        NativeCharacterBodyRequest {
            bundle,
            recipe: NativeByteSlice {
                bytes: recipe.as_ptr(),
                len: recipe.len(),
            },
            lod: NativeCharacterLod::Medium,
            rest_from,
            skin_texture_size: 0,
            nearest: false,
            deferred: false,
        }
    }

    #[test]
    fn a_generated_body_is_an_animated_mesh_the_clip_pack_binds_by_joint_names() {
        let mut bridge = bridge("");
        let bundle = open(&mut bridge);
        let pack = pack(&mut bridge);
        let recipe = recipe(&mut bridge, bundle);
        let created = bridge
            .create_character_body(body(bundle, &recipe, pack))
            .expect("the body is admitted");
        assert_eq!(
            bridge.resource(created.mesh.value).unwrap().kind(),
            CsharpRenderResourceKind::AnimatedMesh
        );
        assert!(
            created.height > 1.0 && created.hips_scale > 0.0,
            "{created:?}"
        );
        bridge
            .associate_clip_pack(
                &NativeAnimationClipPackAssociationRequest {
                    primary_mesh: created.mesh,
                    clip_pack: pack,
                    producer: utf8("fixture"),
                    license: utf8("CC0-1.0"),
                },
                AnimationClipPackBinding::JointNames,
            )
            .expect("the body rests as the pack does");
    }

    #[test]
    fn a_body_created_again_is_the_one_its_bundle_kept() {
        let builds = || crate::appearance::CHARACTER_BODY_BUILDS.with(std::cell::Cell::get);
        let mut bridge = bridge("");
        let bundle = open(&mut bridge);
        let pack = pack(&mut bridge);
        let recipe = recipe(&mut bridge, bundle);
        let before = builds();
        let first = bridge
            .create_character_body(body(bundle, &recipe, pack))
            .expect("a body");
        bridge.destroy_resource(first.mesh).expect("released");
        bridge.end_call();
        bridge.begin_call();
        let again = bridge
            .create_character_body(body(bundle, &recipe, pack))
            .expect("the kept body");
        assert_eq!(builds() - before, 1, "built once");
        assert_eq!(
            (again.height, again.hips_scale, again.recipe_key),
            (first.height, first.hips_scale, first.recipe_key)
        );
        let low = bridge
            .create_character_body(NativeCharacterBodyRequest {
                lod: NativeCharacterLod::Low,
                ..body(bundle, &recipe, pack)
            })
            .expect("a low body");
        assert_ne!(low.mesh.value, again.mesh.value);
        assert_eq!(builds() - before, 2, "another level of detail builds");
    }

    #[test]
    fn a_built_body_admits_as_its_product_import_measures_it_without_its_hash() {
        let mut bridge = bridge("");
        let bundle = open(&mut bridge);
        let pack = pack(&mut bridge);
        let recipe = recipe(&mut bridge, bundle);
        let created = bridge
            .create_character_body(body(bundle, &recipe, pack))
            .expect("a body");
        let engine = bridge.resource(created.mesh.value).unwrap();
        let product = CsharpRenderResource::admit_animated_mesh_for_test(
            engine.path().to_owned(),
            crate::ContentBytes::from(engine.bytes().to_vec()),
        );
        let (engine, product) = (
            engine.animated_mesh().unwrap(),
            product.animated_mesh().unwrap(),
        );
        assert_ne!(
            engine.content_hash, product.content_hash,
            "named, not hashed"
        );
        assert!(engine.embedded_material_slots.len() > 1, "skin and pieces");
        assert_eq!(
            engine.embedded_material_slots,
            product.embedded_material_slots
        );
        assert_eq!(engine.rig, product.rig);
        assert_eq!(engine.default_clip, product.default_clip);
        for (engine, product) in [
            (engine.bounds.min, product.bounds.min),
            (engine.bounds.max, product.bounds.max),
        ] {
            for (engine, product) in engine.into_iter().zip(product) {
                assert!((engine - product).abs() < 1e-5, "{engine} {product}");
            }
        }
    }

    /// Waits for all queued deferred bodies to complete and takes them in.
    fn take_in_built(bridge: &mut RuntimeAppearanceBridge) {
        while !bridge.characters.pending.is_empty() {
            bridge.end_call();
            bridge.begin_call();
            if !bridge.characters.pending.is_empty() {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        }
    }

    #[test]
    fn a_deferred_body_builds_off_the_call_and_its_mesh_waits_until_it_is_ready() {
        let mut bridge = bridge("");
        bridge.ingest_renderer_preparation(Some(crate::RendererPreparation {
            completed_batch: 0,
            pending: 0,
            failed: 0,
        }));
        let bundle = open(&mut bridge);
        let pack = pack(&mut bridge);
        let recipe = recipe(&mut bridge, bundle);
        let deferred = NativeCharacterBodyRequest {
            deferred: true,
            ..body(bundle, &recipe, pack)
        };
        let building = bridge.create_character_body(deferred).expect("a body");
        assert!(!building.ready);
        assert_eq!((building.height, building.hips_scale), (0.0, 0.0));
        let read = bridge.read_character_body(building.mesh).unwrap();
        assert!(!read.ready);
        assert_eq!(read.recipe_key, building.recipe_key);
        let preparation = bridge.resource_preparation();
        assert_eq!(
            (preparation.last_batch, preparation.completed_batch),
            (1, 0)
        );
        assert_eq!(preparation.pending_resources, 1);
        let refused = bridge
            .create_animated_mesh_appearance(NativeAnimatedMeshAppearanceRequest {
                resource: building.mesh,
            })
            .unwrap_err();
        assert_eq!(refused.code(), "CSHARP_CHARACTERS_BODY_PREPARING");
        let again = bridge
            .create_character_body(deferred)
            .expect("the same body");
        assert_eq!(again.mesh.value, building.mesh.value, "one body building");

        take_in_built(&mut bridge);
        let built = bridge.read_character_body(building.mesh).unwrap();
        assert!(built.ready);
        assert!(built.height > 1.0 && built.hips_scale > 0.0);
        assert_eq!(built.recipe_key, building.recipe_key);
        let shown = bridge
            .create_animated_mesh_appearance(NativeAnimatedMeshAppearanceRequest {
                resource: building.mesh,
            })
            .expect("a built body shows");
        let defined = bridge.preparation_batch();
        assert!(defined > 1);
        let call = bridge.take_staged_call();
        assert!(call.render_ops().into_iter().any(|op| matches!(
            op,
            RenderDiff::DefineAnimatedMesh { asset } if asset.deferred
        )));
        bridge.commit(call);
        bridge.begin_call();
        let preparation = bridge.resource_preparation();
        assert_eq!(preparation.completed_batch, 0);
        assert_eq!(preparation.pending_resources, 0);
        bridge.ingest_renderer_preparation(Some(crate::RendererPreparation {
            completed_batch: defined,
            pending: 0,
            failed: 0,
        }));
        assert_eq!(bridge.resource_preparation().completed_batch, defined);

        bridge.destroy_appearance(shown).expect("disposed");
        bridge.destroy_resource(building.mesh).expect("one");
        bridge.destroy_resource(building.mesh).expect("the other");
        assert!(bridge.read_character_body(building.mesh).is_err());
    }

    #[test]
    fn deferred_batch_of_twenty_bodies_runs_on_bounded_worker_pool() {
        let mut bridge = bridge("");
        let bundle = open(&mut bridge);
        let pack = pack(&mut bridge);
        let mut meshes = Vec::new();
        for seed in 100..120u64 {
            let held = bridge
                .generate_character_recipe(NativeCharacterRecipeRequest {
                    bundle,
                    seed,
                    archetype: NativeNpcArchetype::Townsfolk,
                    gender: NativeCharacterGender::Seeded,
                })
                .unwrap();
            let raw = unsafe { std::slice::from_raw_parts(held.bytes, held.len) }.to_vec();
            let created = bridge
                .create_character_body(NativeCharacterBodyRequest {
                    deferred: true,
                    skin_texture_size: 32,
                    ..body(bundle, &raw, pack)
                })
                .unwrap();
            assert!(!created.ready);
            meshes.push(created.mesh);
        }
        let workers = bridge.characters.pool.as_ref().unwrap().worker_count();
        assert!(
            (1..=4).contains(&workers),
            "pool must stay bounded to 1..=4 threads, got {workers}"
        );
        take_in_built(&mut bridge);
        for mesh in meshes {
            let built = bridge.read_character_body(mesh).unwrap();
            assert!(built.ready, "body {mesh:?} finished");
            assert!(built.height > 1.0);
        }
    }

    #[test]
    fn a_deferred_body_released_while_building_is_kept_by_its_bundle() {
        let mut bridge = bridge("");
        let bundle = open(&mut bridge);
        let pack = pack(&mut bridge);
        let recipe = recipe(&mut bridge, bundle);
        let deferred = NativeCharacterBodyRequest {
            deferred: true,
            ..body(bundle, &recipe, pack)
        };
        let building = bridge.create_character_body(deferred).expect("a body");
        bridge
            .destroy_resource(building.mesh)
            .expect("released at once");
        let refused = bridge.read_character_body(building.mesh).unwrap_err();
        assert_eq!(refused.code(), "CSHARP_RENDER_RESOURCE_HANDLE");
        take_in_built(&mut bridge);
        assert!(bridge.resource(building.mesh.value).is_err(), "not filled");
        assert!(bridge.resource_preparation().completed_batch >= 1);
        let kept = bridge
            .create_character_body(deferred)
            .expect("the kept body");
        assert!(kept.ready, "kept: ready at once");
        assert_ne!(kept.mesh.value, building.mesh.value);
    }

    #[test]
    fn a_failed_body_refuses_its_mesh_with_the_failure_until_released() {
        let mut registry = crate::render_resources::RenderResourceRegistry::default();
        let (handle, fresh) = registry.reserve("animated-mesh-resource/x").unwrap();
        assert!(fresh);
        assert_eq!(
            registry.resource(handle).unwrap_err().code(),
            "CSHARP_CHARACTERS_BODY_PREPARING"
        );
        registry.fail(handle, character_error("CSHARP_CHARACTERS_BODY", "broken"));
        assert_eq!(
            registry.resource(handle).unwrap_err().code(),
            "CSHARP_CHARACTERS_BODY"
        );
        assert!(registry.release_reserved(handle));
        assert_eq!(
            registry.resource(handle).unwrap_err().code(),
            "CSHARP_RENDER_RESOURCE_HANDLE"
        );
    }

    #[test]
    fn a_body_is_refused_a_missing_file_a_foreign_rest_a_bad_recipe_and_a_closed_bundle() {
        let mut missing = bridge("packs/skeleton.aspack");
        let refused = missing
            .open_character_bundle(NativeCharacterBundleRequest {
                path: utf8(MANIFEST),
            })
            .unwrap_err();
        assert_eq!(refused.code(), "CSHARP_CHARACTERS_BUNDLE");
        assert!(
            refused.to_string().contains("packs/skeleton.aspack"),
            "{refused}"
        );

        let mut bridge = bridge("");
        let bundle = open(&mut bridge);
        let pack = pack(&mut bridge);
        let recipe = recipe(&mut bridge, bundle);
        let created = bridge
            .create_character_body(body(bundle, &recipe, pack))
            .unwrap();
        let foreign = bridge
            .create_character_body(body(bundle, &recipe, created.mesh))
            .unwrap_err();
        assert_eq!(foreign.code(), "CSHARP_CHARACTERS_REST");
        let bad = bridge
            .create_character_body(body(bundle, b"{\"schema\": 3}", pack))
            .unwrap_err();
        assert_eq!(bad.code(), "CSHARP_CHARACTERS_RECIPE");
        bridge.close_character_bundle(bundle).unwrap();
        let closed = bridge
            .create_character_body(body(bundle, &recipe, pack))
            .unwrap_err();
        assert_eq!(closed.code(), "CSHARP_CHARACTERS_BUNDLE");
    }

    /// Wraps `PACK`'s root scene nodes under a Mixamo-style `Armature` parent
    /// node scaled by `0.01` and rotated +90 deg around X, compensating the
    /// root translation by 100x so world positions stay in metres.
    fn wrap_pack_with_mixamo_armature(pack_glb: &[u8]) -> Vec<u8> {
        let json_len = u32::from_le_bytes(pack_glb[12..16].try_into().unwrap()) as usize;
        let mut doc: serde_json::Value =
            serde_json::from_slice(&pack_glb[20..20 + json_len]).unwrap();
        let bin_off = 20 + json_len;
        let bin_len =
            u32::from_le_bytes(pack_glb[bin_off..bin_off + 4].try_into().unwrap()) as usize;
        let bin = &pack_glb[bin_off + 8..bin_off + 8 + bin_len];

        let old_roots: Vec<u64> = doc["scenes"][0]["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_u64().unwrap())
            .collect();
        let s = std::f64::consts::FRAC_1_SQRT_2;
        // Authentic Mixamo FBX->GLB export: every joint's local translation is
        // authored in centimetres (100x) and the top skeleton root sits under
        // an `Armature` node with scale 0.01 and +90 deg X (Z-up -> Y-up).
        for node in doc["nodes"].as_array_mut().unwrap().iter_mut() {
            if let Some(arr) = node.get("translation").and_then(|v| v.as_array()) {
                let t = [
                    arr[0].as_f64().unwrap() * 100.0,
                    arr[1].as_f64().unwrap() * 100.0,
                    arr[2].as_f64().unwrap() * 100.0,
                ];
                node["translation"] = serde_json::json!(t);
            }
        }
        for &r in &old_roots {
            let node = &mut doc["nodes"][r as usize];
            let t = node["translation"]
                .as_array()
                .map(|a| {
                    [
                        a[0].as_f64().unwrap(),
                        a[1].as_f64().unwrap(),
                        a[2].as_f64().unwrap(),
                    ]
                })
                .unwrap_or([0.0; 3]);
            // inv(rot +90 deg X) = rot -90 deg X maps (x, y, z) -> (x, z, -y).
            node["translation"] = serde_json::json!([t[0], t[2], -t[1]]);
            let q = node["rotation"]
                .as_array()
                .map(|a| {
                    [
                        a[0].as_f64().unwrap(),
                        a[1].as_f64().unwrap(),
                        a[2].as_f64().unwrap(),
                        a[3].as_f64().unwrap(),
                    ]
                })
                .unwrap_or([0.0, 0.0, 0.0, 1.0]);
            let (ax, ay, az, aw) = (-s, 0.0, 0.0, s);
            let new_q = [
                aw * q[0] + ax * q[3] + ay * q[2] - az * q[1],
                aw * q[1] - ax * q[2] + ay * q[3] + az * q[0],
                aw * q[2] + ax * q[1] - ay * q[0] + az * q[3],
                aw * q[3] - ax * q[0] - ay * q[1] - az * q[2],
            ];
            node["rotation"] = serde_json::json!(new_q);
        }
        let armature_index = doc["nodes"].as_array().unwrap().len();
        doc["nodes"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({
                "name": "Armature",
                "scale": [0.01, 0.01, 0.01],
                "rotation": [s, 0.0, 0.0, s],
                "children": old_roots,
            }));
        doc["scenes"][0]["nodes"] = serde_json::json!([armature_index]);

        let mut text = serde_json::to_vec(&doc).unwrap();
        while !text.len().is_multiple_of(4) {
            text.push(b' ');
        }
        let total = 12 + 8 + text.len() + 8 + bin.len();
        let mut out = Vec::with_capacity(total);
        out.extend_from_slice(b"glTF");
        out.extend_from_slice(&2u32.to_le_bytes());
        out.extend_from_slice(&(total as u32).to_le_bytes());
        out.extend_from_slice(&(text.len() as u32).to_le_bytes());
        out.extend_from_slice(b"JSON");
        out.extend_from_slice(&text);
        out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
        out.extend_from_slice(b"BIN\0");
        out.extend_from_slice(bin);
        out
    }

    #[test]
    fn clip_pack_with_scaled_and_rotated_ancestor_wrapper_fits_cleanly() {
        let mut files = content("");
        files.insert(
            "mixamo_cm.clips.glb".to_owned(),
            crate::ContentBytes::from(wrap_pack_with_mixamo_armature(PACK)),
        );
        let mut bridge = RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), files);
        bridge.begin_call();
        let bundle = open(&mut bridge);
        let scaled_pack = bridge
            .open_animation_clip_pack(&NativeAnimationClipPackResourceRequest {
                path: utf8("mixamo_cm.clips.glb"),
            })
            .expect("scaled clip pack opens");
        let recipe = recipe(&mut bridge, bundle);
        let created = bridge
            .create_character_body(body(bundle, &recipe, scaled_pack))
            .expect("Mixamo 0.01 scale + rotated Armature wrapper must fit without CSHARP_CHARACTERS_REST");
        assert!(created.height > 1.0 && created.hips_scale > 0.5 && created.hips_scale < 2.0);
    }

    #[test]
    fn non_png_wardrobe_piece_textures_are_admitted_without_dropping() {
        // Minimal valid 1x1 JPEG (SOI + APP0 + SOF0 1x1 + EOI) — tests magic/mime admission.
        let fake_jpeg: Vec<u8> = vec![
            0xFF, 0xD8, 0xFF, 0xC0, 0x00, 0x0B, 0x08, 0x00, 0x04, 0x00, 0x08, 0x01, 0x01, 0x11,
            0x00, 0xFF, 0xD9,
        ];
        // Minimal valid VP8X 16x12 WebP header.
        let mut fake_webp = Vec::new();
        fake_webp
            .extend_from_slice(b"RIFF\x16\x00\x00\x00WEBPVP8X\x0A\x00\x00\x00\x00\x00\x00\x00");
        fake_webp.extend_from_slice(&[15, 0, 0]); // width - 1 = 15 -> 16
        fake_webp.extend_from_slice(&[11, 0, 0]); // height - 1 = 11 -> 12

        let patch_piece_image = |glb: &[u8], image_bytes: &[u8], mime: &str| -> Vec<u8> {
            let json_len = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
            let mut doc: serde_json::Value =
                serde_json::from_slice(&glb[20..20 + json_len]).unwrap();
            let bin_off = 20 + json_len;
            let bin_len =
                u32::from_le_bytes(glb[bin_off..bin_off + 4].try_into().unwrap()) as usize;
            let mut bin = glb[bin_off + 8..bin_off + 8 + bin_len].to_vec();
            while !bin.len().is_multiple_of(4) {
                bin.push(0);
            }
            let offset = bin.len();
            bin.extend_from_slice(image_bytes);
            while !bin.len().is_multiple_of(4) {
                bin.push(0);
            }
            let bv_idx = doc["bufferViews"].as_array().unwrap().len();
            doc["bufferViews"]
                .as_array_mut()
                .unwrap()
                .push(serde_json::json!({
                    "buffer": 0,
                    "byteOffset": offset,
                    "byteLength": image_bytes.len(),
                }));
            doc["buffers"][0]["byteLength"] = serde_json::json!(bin.len());
            doc["images"][0]["bufferView"] = serde_json::json!(bv_idx);
            doc["images"][0]["mimeType"] = serde_json::json!(mime);
            let mut text = serde_json::to_vec(&doc).unwrap();
            while !text.len().is_multiple_of(4) {
                text.push(b' ');
            }
            let total = 12 + 8 + text.len() + 8 + bin.len();
            let mut out = Vec::with_capacity(total);
            out.extend_from_slice(b"glTF");
            out.extend_from_slice(&2u32.to_le_bytes());
            out.extend_from_slice(&(total as u32).to_le_bytes());
            out.extend_from_slice(&(text.len() as u32).to_le_bytes());
            out.extend_from_slice(b"JSON");
            out.extend_from_slice(&text);
            out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
            out.extend_from_slice(b"BIN\0");
            out.extend_from_slice(&bin);
            out
        };

        let mut files = content("");
        let boots_glb = files["people/parahuman/wardrobe/boots/box.glb"].clone();
        let hair_glb = files["people/parahuman/wardrobe/hair/box.glb"].clone();
        files.insert(
            "people/parahuman/wardrobe/boots/box.glb".to_owned(),
            patch_piece_image(&boots_glb, &fake_jpeg, "image/jpeg").into(),
        );
        files.insert(
            "people/parahuman/wardrobe/hair/box.glb".to_owned(),
            patch_piece_image(&hair_glb, &fake_webp, "image/webp").into(),
        );

        let mut bridge = RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), files);
        bridge.begin_call();
        let bundle = open(&mut bridge);
        let pack = pack(&mut bridge);
        let recipe = shod(&mut bridge, bundle);
        let created = bridge
            .create_character_body(body(bundle, &recipe, pack))
            .unwrap();
        let shown = appearance(&mut bridge, created.mesh);
        let mats = bound(&bridge, shown);
        assert_eq!(mats.len(), 2);
        let state = &bridge.staged_ref().unwrap().state;
        let encodings: Vec<(TextureEncoding, u32, u32)> = mats
            .iter()
            .flat_map(|m| state.material_resources.get(*m).unwrap().clone())
            .map(|res_handle| {
                let tex = state
                    .render_resources
                    .get(res_handle)
                    .unwrap()
                    .texture()
                    .unwrap();
                (
                    tex.payload.as_ref().unwrap().encoding,
                    tex.width,
                    tex.height,
                )
            })
            .collect();
        assert!(
            encodings.contains(&(TextureEncoding::Jpeg, 8, 4)),
            "JPEG piece texture must not be silently dropped: {encodings:?}"
        );
        assert!(
            encodings.contains(&(TextureEncoding::Webp, 16, 12)),
            "WebP piece texture must not be silently dropped: {encodings:?}"
        );
    }

    #[test]
    fn beard_tinting_shares_piece_texture_across_colors_and_skin_uses_raw_rgba8() {
        let mut bridge = bridge("");
        let bundle = open(&mut bridge);
        let pack = pack(&mut bridge);

        let mut r1 = CharacterRecipe::from_bytes(&recipe(&mut bridge, bundle)).unwrap();
        r1.wardrobe = BTreeMap::from([("beard".to_owned(), "box".to_owned())]);
        r1.face_layers.facial_hair_color = "#8a502b".to_owned();
        let mut r2 = r1.clone();
        r2.face_layers.facial_hair_color = "#231b18".to_owned();

        let b1 = bridge
            .create_character_body(NativeCharacterBodyRequest {
                skin_texture_size: 32,
                ..body(bundle, &serde_json::to_vec(&r1).unwrap(), pack)
            })
            .unwrap();
        let b2 = bridge
            .create_character_body(NativeCharacterBodyRequest {
                skin_texture_size: 32,
                ..body(bundle, &serde_json::to_vec(&r2).unwrap(), pack)
            })
            .unwrap();
        let a1 = appearance(&mut bridge, b1.mesh);
        let a2 = appearance(&mut bridge, b2.mesh);
        let m1 = bound(&bridge, a1);
        let m2 = bound(&bridge, a2);
        // Each appearance binds slot 0 (raw RGBA8 skin) + slot 1 (tinted beard).
        assert_eq!(m1.len(), 2);
        assert_eq!(m2.len(), 2);
        // Distinct beard tints produce distinct materials, sharing ONE beard texture resource.
        assert_ne!(m1, m2);
        let state = &bridge.staged_ref().unwrap().state;
        assert_eq!(
            state.character_piece_textures.len(),
            1,
            "two beard tints share one piece texture"
        );
        // Skin texture uses RawRgba8 (zero PNG round-trip).
        let raw_skins = m1
            .iter()
            .flat_map(|m| state.material_resources.get(*m).unwrap().clone())
            .filter(|h| {
                state
                    .render_resources
                    .get(*h)
                    .and_then(|r| r.texture())
                    .and_then(|t| t.payload.as_ref())
                    .is_some_and(|p| p.encoding == TextureEncoding::RawRgba8)
            })
            .count();
        assert_eq!(raw_skins, 1, "slot 0 skin uses RawRgba8");
    }

    /// The generated recipe wearing the synthetic boots and hair.
    fn shod(bridge: &mut RuntimeAppearanceBridge, bundle: NativeCharacterBundleHandle) -> Vec<u8> {
        let mut recipe = CharacterRecipe::from_bytes(&recipe(bridge, bundle)).unwrap();
        recipe.wardrobe = BTreeMap::from([
            ("boots".to_owned(), "box".to_owned()),
            ("hair".to_owned(), "box".to_owned()),
        ]);
        serde_json::to_vec(&recipe).unwrap()
    }

    fn appearance(
        bridge: &mut RuntimeAppearanceBridge,
        mesh: NativeRenderResourceHandle,
    ) -> NativeAppearanceHandle {
        bridge
            .create_animated_mesh_appearance(NativeAnimatedMeshAppearanceRequest { resource: mesh })
            .unwrap()
    }

    fn bound(bridge: &RuntimeAppearanceBridge, appearance: NativeAppearanceHandle) -> Vec<u64> {
        let state = &bridge.staged_ref().unwrap().state;
        state
            .appearance_materials
            .get(&appearance.value)
            .into_iter()
            .flatten()
            .copied()
            .collect()
    }

    #[test]
    fn close_bundle_succeeds_while_appearances_are_live_and_cleans_up_after_disposal() {
        let mut bridge = bridge("");
        let bundle = open(&mut bridge);
        let pack = pack(&mut bridge);
        let recipe = shod(&mut bridge, bundle);
        let first = bridge
            .create_character_body(body(bundle, &recipe, pack))
            .unwrap();
        let mut darker = CharacterRecipe::from_bytes(&recipe).unwrap();
        darker
            .params
            .insert("style.skinTone".to_owned(), serde_json::json!("#5a3824"));
        let second = bridge
            .create_character_body(body(bundle, &serde_json::to_vec(&darker).unwrap(), pack))
            .unwrap();
        assert_ne!(first.mesh, second.mesh);

        let shown = appearance(&mut bridge, first.mesh);
        let also = appearance(&mut bridge, second.mesh);
        let pieces = bound(&bridge, shown);
        assert_eq!(pieces.len(), 2, "boots and hair");
        assert_eq!(pieces, bound(&bridge, also));
        let state = &bridge.staged_ref().unwrap().state;
        let textures: Vec<u64> = pieces
            .iter()
            .flat_map(|material| state.material_resources.get(*material).unwrap().clone())
            .collect();
        assert_eq!(
            textures.len(),
            2,
            "one texture per piece, shared by the bodies"
        );

        // A product binding in the skin slot leaves the pieces' defaults.
        let skin = crate::appearance::deformed::material_for_test(&mut bridge);
        let bindings = [NativeMeshMaterialBinding {
            material_slot: 0,
            material: skin,
        }];
        unsafe {
            bridge.update_animated_mesh_materials(&NativeAnimatedMeshMaterialUpdateRequest {
                appearance: shown,
                bindings: bindings.as_ptr(),
                bindings_len: bindings.len(),
            })
        }
        .unwrap();
        let mut with_skin = pieces.clone();
        with_skin.push(skin.value);
        with_skin.sort_unstable();
        assert_eq!(bound(&bridge, shown), with_skin);

        // CloseBundle succeeds immediately even while appearances are wearing pieces!
        bridge
            .close_character_bundle(bundle)
            .expect("CloseBundle must succeed while appearances are live");
        let state = &bridge.staged_ref().unwrap().state;
        assert!(state.character_materials.is_empty());
        assert!(
            pieces.iter().all(|m| state.materials.contains_key(m)),
            "retired materials stay alive while appearances reference them"
        );
        assert!(
            textures
                .iter()
                .all(|texture| state.render_resources.get(*texture).is_some()),
            "retired piece textures stay alive while appearances reference them"
        );

        // Disposing the first appearance still keeps them alive for `also`.
        bridge.destroy_appearance(shown).unwrap();
        let state = &bridge.staged_ref().unwrap().state;
        assert!(pieces.iter().all(|m| state.materials.contains_key(m)));

        // Disposing the last appearance cleans up retired materials and their internal textures.
        bridge.destroy_appearance(also).unwrap();
        let state = &bridge.staged_ref().unwrap().state;
        assert!(pieces.iter().all(|m| !state.materials.contains_key(m)));
        assert!(textures
            .iter()
            .all(|texture| state.render_resources.get(*texture).is_none()));
        assert!(state.retired_character_materials.is_empty());

        // A body outliving its bundle draws its pieces in their factors.
        let late = appearance(&mut bridge, first.mesh);
        assert!(bound(&bridge, late).is_empty());
    }

    /// The morph weights each call sends for `instance`, if any.
    fn sent_weights(call: &RuntimeAppearanceCall) -> Option<Vec<f32>> {
        call.render_ops().into_iter().find_map(|op| match op {
            render_model::RenderDiff::SetAnimatedMeshPose { pose, .. } => Some(pose.morph_weights),
            _ => None,
        })
    }

    #[test]
    fn a_medium_body_names_its_expressions_and_a_portrait_blinks_and_talks_on_host_time() {
        let mut bridge = bridge("");
        let mut world = render_presentation::PresentationWorld::default();
        let bundle = open(&mut bridge);
        let pack = pack(&mut bridge);
        let recipe = recipe(&mut bridge, bundle);
        let created = bridge
            .create_character_body(body(bundle, &recipe, pack))
            .unwrap();
        let targets = bridge.read_animation_morph_targets(created.mesh).unwrap();
        // SAFETY: the result borrows bridge storage until the next call.
        let names: Vec<String> =
            unsafe { std::slice::from_raw_parts(targets.targets, targets.targets_len) }
                .iter()
                .map(|target| {
                    let name =
                        unsafe { std::slice::from_raw_parts(target.name.bytes, target.name.len) };
                    String::from_utf8(name.to_vec()).unwrap()
                })
                .collect();
        assert_eq!(names, EXPRESSION_NAMES);

        let shown = appearance(&mut bridge, created.mesh);
        let instance = bridge
            .create_animation_instance(NativeAnimationInstanceRequest {
                appearance: shown,
                object_id: 7,
            })
            .unwrap();
        let fact = super::super::tests::appearance_fact(shown);
        unsafe { bridge.stage_snapshot(&fact, 1) }.unwrap();
        let weigh = |bridge: &mut RuntimeAppearanceBridge, weights: &[f32]| {
            bridge.set_animation_morph_weights(&NativeAnimationMorphWeightsRequest {
                instance,
                weights: weights.as_ptr(),
                weights_len: weights.len(),
            })
        };
        let own = [0.5, 2.0, -1.0, 0.0];
        weigh(&mut bridge, &own).unwrap();
        for refused in [f32::NAN, f32::INFINITY] {
            let error = weigh(&mut bridge, &[0.5, refused]).unwrap_err();
            assert_eq!(error.code(), "CSHARP_ANIMATION_POSE");
        }
        let call = bridge.take_staged_call();
        assert_eq!(sent_weights(&call), Some(own.to_vec()));
        super::super::animation_pose::settle_call_posed(&mut bridge, call, &mut world, 0.0);

        let portrait = |speech_level| NativeCharacterPortraitRequest {
            instance,
            mood: NativeCharacterMood::Happy,
            expression: NativeCharacterExpression {
                brow_furrow: 0.25,
                ..Default::default()
            },
            speech_level,
            auto_blink: true,
        };
        let host = |bridge: &mut RuntimeAppearanceBridge| {
            bridge.begin_call_with_update(
                None,
                Some(crate::tween::TweenTime {
                    owed_world_seconds: None,
                    host_seconds: 0.05,
                }),
            );
        };
        host(&mut bridge);
        bridge.set_character_portrait(&portrait(1.0)).unwrap();
        let (smile, furrow, blink, open) = (4, 7, 0, 2);
        let mut blinked = false;
        let mut mouth = Vec::new();
        let mut time = 0.0;
        loop {
            let call = bridge.take_staged_call();
            if let Some(weights) = sent_weights(&call) {
                assert_eq!(weights.len(), 8);
                assert_eq!((weights[smile], weights[furrow]), (0.85, 0.25));
                blinked |= weights[blink] > 0.9;
                mouth.push(weights[open]);
            }
            super::super::animation_pose::settle_call_posed(&mut bridge, call, &mut world, 0.0);
            if time > 2.0 {
                break;
            }
            time += 0.05;
            host(&mut bridge);
        }
        assert!(blinked, "it blinks within two seconds");
        assert!(mouth.len() > 30, "sent {} times", mouth.len());
        let (low, high) = mouth
            .iter()
            .fold((1.0f32, 0.0f32), |(l, h), &m| (l.min(m), h.max(m)));
        assert!(
            high - low > 0.3,
            "its mouth moves as it talks: {low}..{high}"
        );

        bridge.begin_call();
        bridge
            .set_character_portrait(&NativeCharacterPortraitRequest {
                auto_blink: false,
                ..portrait(0.0)
            })
            .unwrap();
        let call = bridge.take_staged_call();
        let held = sent_weights(&call).unwrap();
        assert_eq!((held[blink], held[open]), (0.0, 0.0));
        super::super::animation_pose::settle_call_posed(&mut bridge, call, &mut world, 0.0);
        host(&mut bridge);
        let call = bridge.take_staged_call();
        assert_eq!(sent_weights(&call), None);
        super::super::animation_pose::settle_call_posed(&mut bridge, call, &mut world, 0.0);

        bridge.begin_call();
        bridge.clear_character_portrait(instance).unwrap();
        let call = bridge.take_staged_call();
        assert_eq!(sent_weights(&call), Some(own.to_vec()));
        super::super::animation_pose::settle_call_posed(&mut bridge, call, &mut world, 0.0);

        bridge.begin_call();
        let low = bridge
            .create_character_body(NativeCharacterBodyRequest {
                lod: NativeCharacterLod::Low,
                ..body(bundle, &recipe, pack)
            })
            .unwrap();
        let faceless = appearance(&mut bridge, low.mesh);
        let faceless = bridge
            .create_animation_instance(NativeAnimationInstanceRequest {
                appearance: faceless,
                object_id: 8,
            })
            .unwrap();
        let refused = bridge
            .set_character_portrait(&NativeCharacterPortraitRequest {
                instance: faceless,
                ..portrait(0.0)
            })
            .unwrap_err();
        assert_eq!(refused.code(), "CSHARP_CHARACTERS_PORTRAIT");
    }

    #[test]
    #[ignore = "local benchmark against PARAHUMAN_DATA_DIR"]
    fn benchmark_body_creation_against_local_bundle() {
        let dir = std::path::PathBuf::from(
            std::env::var("PARAHUMAN_DATA_DIR")
                .unwrap_or_else(|_| "/home/agent/dev/rusty-parahuman/data".to_owned()),
        );
        fn walk(
            root: &std::path::Path,
            cur: &std::path::Path,
            out: &mut BTreeMap<String, crate::ContentBytes>,
        ) {
            for entry in std::fs::read_dir(cur).unwrap() {
                let entry = entry.unwrap();
                let path = entry.path();
                if path.is_dir() {
                    walk(root, &path, out);
                } else {
                    let rel = path
                        .strip_prefix(root)
                        .unwrap()
                        .to_string_lossy()
                        .replace('\\', "/");
                    out.insert(
                        format!("people/parahuman/{rel}"),
                        std::fs::read(&path).unwrap().into(),
                    );
                }
            }
        }
        let mut files = BTreeMap::new();
        walk(&dir, &dir, &mut files);
        files.insert("mage.clips.glb".to_owned(), crate::ContentBytes::from(PACK));
        let mut bridge = RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), files);
        bridge.begin_call();
        let t_open = std::time::Instant::now();
        let bundle = open(&mut bridge);
        let open_ms = t_open.elapsed().as_secs_f64() * 1000.0;
        let pack = pack(&mut bridge);
        let recipes: Vec<Vec<u8>> = (1..=12u64)
            .map(|seed| {
                let held = bridge
                    .generate_character_recipe(NativeCharacterRecipeRequest {
                        bundle,
                        seed,
                        archetype: NativeNpcArchetype::Townsfolk,
                        gender: NativeCharacterGender::Seeded,
                    })
                    .unwrap();
                unsafe { std::slice::from_raw_parts(held.bytes, held.len) }.to_vec()
            })
            .collect();

        for (label, lod) in [
            ("Low", NativeCharacterLod::Low),
            ("Medium", NativeCharacterLod::Medium),
        ] {
            let t_cold = std::time::Instant::now();
            let mut total_bytes = 0usize;
            for r in &recipes {
                let created = bridge
                    .create_character_body(NativeCharacterBodyRequest {
                        lod,
                        skin_texture_size: 256,
                        ..body(bundle, r, pack)
                    })
                    .unwrap();
                total_bytes += bridge.resource(created.mesh.value).unwrap().bytes().len();
            }
            let cold_ms = t_cold.elapsed().as_secs_f64() * 1000.0;
            let t_cached = std::time::Instant::now();
            for r in &recipes {
                let _ = bridge
                    .create_character_body(NativeCharacterBodyRequest {
                        lod,
                        skin_texture_size: 256,
                        ..body(bundle, r, pack)
                    })
                    .unwrap();
            }
            let cached_ms = t_cached.elapsed().as_secs_f64() * 1000.0;
            eprintln!(
                "BENCH open={open_ms:.1}ms {label}: cold_12={cold_ms:.1}ms ({:.2}ms/body) cached_12={cached_ms:.2}ms ({:.3}ms/body) avg_glb={:.1}KB",
                cold_ms / 12.0,
                cached_ms / 12.0,
                total_bytes as f64 / 12.0 / 1024.0
            );
        }
    }
}
