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
//! bodies and appearances still alive keep rendering with them until both are
//! disposed, at which point the retired materials and their internal textures
//! release cleanly.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{mpsc, Arc, Condvar, Mutex};

use parahuman_core::{
    build_character_glb, fit_rest, glb::srgb_to_linear_rgb, iris_texture_key, skin_texture_key,
    AssembleOptions, BodySurface, CharacterGlbOptions, CharacterRecipe, EyeGaze, EyeLookState,
    FittedRig, Gender, GlbMaterialKind, GlbMaterialSlot, Lod, NpcArchetype, ParahumanBundle,
    PortraitAnimController, PortraitMood, RgbaTexture, TargetJoint, EXPRESSION_NAMES,
};
use render_model::{
    animation_rig_bind_rest, compose_rig_local_matrix, AnimatedMeshEmbeddedMaterialSlot,
    AnimationRigJoint, AnimationRigRestJoint, AnimationRigSignature, MeshBoundsDescriptor,
    TextureEncoding,
};
use runtime_diagnostics::{
    RuntimeDiagnosticDisposition, RuntimeDiagnosticEvent, RuntimeDiagnosticSeverity,
};

use super::*;

/// How many textures of each kind a bundle keeps.
const KEPT_TEXTURES: usize = 64;

/// The side of a composited iris texture, as Asset Studio draws it.
const IRIS_TEXTURE_SIZE: u32 = 128;

/// How many built bodies a bundle keeps: creating one of them again (a
/// respawn, a level of detail swapped back) takes it as it is.
const KEPT_BODIES: usize = 16;

/// Lookup key for a character bundle's shared Engine materials (slot 0 skin
/// textures, irises, wardrobe pieces optionally tinted per beard colour, and
/// garment shells).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum CharacterMaterialKey {
    Skin {
        bundle: u64,
        skin_key: u64,
        nearest: bool,
    },
    Iris {
        bundle: u64,
        iris_key: u64,
        nearest: bool,
    },
    Piece {
        bundle: u64,
        index: usize,
        tint_srgb: Option<[u8; 3]>,
    },
    /// A garment shell: its garments-index texture (by index) or none, its
    /// colour, optional shadow-preserving dye tint, and whether it is plate armour.
    Garment {
        bundle: u64,
        texture: Option<usize>,
        color_srgb: [u8; 3],
        tint_srgb: Option<[u8; 3]>,
        nearest: bool,
        armor: bool,
    },
}

impl CharacterMaterialKey {
    fn bundle(&self) -> u64 {
        match *self {
            Self::Skin { bundle, .. }
            | Self::Iris { bundle, .. }
            | Self::Piece { bundle, .. }
            | Self::Garment { bundle, .. } => bundle,
        }
    }
}

/// A body's eyes as a gaze turns them: its two eye joints by `ReadJoints`
/// index, and how a look turns them in their rest frames.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct CharacterEyes {
    joints: [u32; 2],
    gaze: EyeGaze,
}

impl CharacterEyes {
    /// The two eye joints turned to `look` (clamped to the bundle's limits),
    /// over whatever the clips and the product's controls posed them to.
    pub(crate) fn overrides(&self, look: EyeLookState) -> [JointOverride; 2] {
        let turns = self.gaze.turns(look);
        [0, 1].map(|eye| JointOverride {
            joint: self.joints[eye],
            space: PoseSpace::Local,
            additive: true,
            rotation: Some(turns[eye]),
            translation: None,
            scale: None,
            weight: 1.0,
        })
    }
}

/// A body built into a call, by its mesh: what reading it returns, its eyes
/// when it has them, the garments it left out for `SoftBodies`, and the
/// material each would be baked with, on the bundle's garment texture the
/// body holds.
#[derive(Clone)]
pub(crate) struct CharacterBodyState {
    pub(crate) body: NativeCharacterBody,
    pub(crate) eyes: Option<CharacterEyes>,
    soft: Arc<[SoftGarment]>,
    soft_looks: Vec<NativeMaterialRequest>,
}

/// A garment a body left out for `SoftBodies`, as `ReadSoftGarment` hands it
/// over: in the body's model space at its fitted rest, its attachments
/// indexing joints as `ReadJoints` lists them.
pub(crate) struct SoftGarment {
    slot: String,
    id: String,
    /// What it draws with, as a baked garment of its kind would.
    look: GlbMaterialKind,
    particles: Vec<NativeCharacterSoftParticle>,
    triangles: Vec<NativeCharacterSoftTriangle>,
    attachments: Vec<NativeDynamicsSoftBodyJointAttachment>,
}

/// Decoded clip-pack rest pose (`TargetJoint`s in model space) and its
/// `mixamorig:Hips` rest height.
type ClipPackRest = (Vec<TargetJoint>, f32);

/// The bundles the product opened, by handle, and the bodies building off
/// the update on a bounded worker pool.
#[derive(Default)]
pub(crate) struct CharacterLibrary {
    bundles: BTreeMap<u64, OpenBundle>,
    /// Decoded clip-pack rest poses and monotonic IDs by clip pack content
    /// identity, so creating a crowd against one clip pack decodes its GLB
    /// once instead of per body.
    rests: BTreeMap<String, (u64, Arc<ClipPackRest>)>,
    next_rest: u64,
    next: u64,
    pool: Option<CharacterBuildPool>,
    pending: BTreeMap<u64, PendingBodyBuild>,
    /// Bodies taken in, by their creating call's preparation batch and the
    /// batch their mesh was defined with, until the renderer has prepared
    /// that one.
    settling: Vec<(u64, u64)>,
    failed_builds: u64,
    reported_warnings: BTreeSet<String>,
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
    #[cfg(test)]
    active: usize,
    closed: bool,
}

/// Bounded background worker pool for deferred character body assembly.
struct CharacterBuildPool {
    queue: Arc<(Mutex<PoolQueue>, Condvar)>,
    #[cfg(test)]
    idle: Arc<Condvar>,
    results: mpsc::Receiver<(u64, Result<BuiltBody, CsharpEngineServicesError>)>,
    /// What a replayed session built before the recorded one had.
    early: Vec<(u64, Result<BuiltBody, CsharpEngineServicesError>)>,
    workers: Vec<std::thread::JoinHandle<()>>,
    /// Where the call that orders a body builds it, in a module without
    /// workers (`job.rs`).
    here: Option<mpsc::Sender<(u64, Result<BuiltBody, CsharpEngineServicesError>)>>,
}

impl CharacterBuildPool {
    fn new(threads: bool) -> Result<Self, std::io::Error> {
        let count = match threads {
            true => std::thread::available_parallelism()
                .map_or(1, usize::from)
                .clamp(1, 4),
            false => 0,
        };
        let queue = Arc::new((
            Mutex::new(PoolQueue {
                jobs: VecDeque::new(),
                #[cfg(test)]
                active: 0,
                closed: false,
            }),
            Condvar::new(),
        ));
        #[cfg(test)]
        let idle = Arc::new(Condvar::new());
        let (tx, rx) = mpsc::channel();
        let mut workers = Vec::with_capacity(count);
        for index in 0..count {
            let queue = Arc::clone(&queue);
            #[cfg(test)]
            let idle = Arc::clone(&idle);
            let tx = tx.clone();
            let handle = std::thread::Builder::new()
                .name(format!("rusty-character-body-{index}"))
                .spawn(move || {
                    crate::worker_priority::below_normal();
                    loop {
                        let job = {
                            let (lock, work_cvar) = &*queue;
                            let mut guard =
                                lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                            loop {
                                if guard.closed {
                                    break None;
                                }
                                if let Some(job) = guard.jobs.pop_front() {
                                    #[cfg(test)]
                                    {
                                        guard.active += 1;
                                    }
                                    break Some(job);
                                }
                                guard = work_cvar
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
                        let sent = tx.send((job.mesh, built)).is_ok();
                        #[cfg(test)]
                        {
                            let (lock, _) = &*queue;
                            let mut guard =
                                lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                            guard.active = guard.active.saturating_sub(1);
                            if guard.jobs.is_empty() && guard.active == 0 {
                                idle.notify_all();
                            }
                        }
                        if !sent {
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
            #[cfg(test)]
            idle,
            results: rx,
            early: Vec::new(),
            workers,
            here: (!threads).then_some(tx),
        })
    }

    fn submit(&self, job: QueuedBodyJob) {
        if let Some(built) = &self.here {
            let _ = built.send((job.mesh, build_body(&job.order)));
            return;
        }
        let (lock, work_cvar) = &*self.queue;
        let mut guard = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.jobs.push_back(job);
        work_cvar.notify_one();
    }

    #[cfg(test)]
    fn wait_until_idle(&self) {
        let (lock, _) = &*self.queue;
        let mut guard = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        while !guard.jobs.is_empty() || guard.active > 0 {
            guard = self
                .idle
                .wait(guard)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
        }
    }

    #[cfg(test)]
    fn worker_count(&self) -> usize {
        self.workers.len()
    }
}

impl Drop for CharacterBuildPool {
    fn drop(&mut self) {
        {
            let (lock, work_cvar) = &*self.queue;
            let mut guard = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.jobs.clear();
            guard.closed = true;
            work_cvar.notify_all();
        }
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
    }
}

struct OpenBundle {
    bundle: Arc<ParahumanBundle>,
    /// The overlays layered onto it, by their manifests' content paths as
    /// the product wrote them, in the order they were applied.
    overlays: Vec<String>,
    /// Whether a body has been ordered from it. Its caches and shared
    /// materials then hold what it read, so it takes no more overlays.
    built: bool,
    /// Shared with the builds running off the call.
    textures: Arc<BundleTextures>,
    /// Bodies built from it, by what they were built from, oldest first.
    bodies: VecDeque<(BodyKey, BuiltBody)>,
}

/// The raw RGBA8 textures a bundle made last, never encoded.
#[derive(Default)]
struct BundleTextures {
    /// By `skin_texture_key`.
    skins: KeptTextures<u64>,
    /// By `iris_texture_key`.
    irises: KeptTextures<u64>,
    /// Dyed garments and wardrobe pieces, by image and swatch.
    dyed: KeptTextures<DyeKey>,
}

/// Textures by what they show, oldest first.
type KeptTextures<K> = Mutex<VecDeque<(K, KeptTexture)>>;

/// A raw RGBA8 texture; its pixels are shared with the resource made of it.
#[derive(Clone)]
struct KeptTexture {
    size: [u32; 2],
    rgba: crate::ContentBytes,
    nearest: bool,
}

/// Which of a bundle's images a dyed texture was made from.
#[derive(Clone, Copy, PartialEq)]
enum DyedImage {
    /// A wardrobe piece's own image.
    Piece(usize),
    /// An entry of the garments index.
    Garment(usize),
}

/// A dyed texture, by image and swatch.
type DyeKey = (DyedImage, [u8; 3]);

/// What a body is built from, beside its bundle: equal keys build equal
/// bodies.
#[derive(Clone, PartialEq, Eq)]
struct BodyKey {
    recipe: u64,
    lod: Lod,
    /// Monotonic id for the clip pack's content identity.
    rest_id: u64,
    skin_texture_size: u32,
    nearest: bool,
}

impl BodyKey {
    /// Path-safe unique name for a body built from `bundle` with this key,
    /// composed directly from the fields that distinguish it.
    fn name(&self, bundle: u64) -> String {
        let lod = match self.lod {
            Lod::Low => "low",
            Lod::Medium => "med",
        };
        format!(
            "parahuman-body-{bundle}-{:016x}-{lod}-{}-{}-{}",
            self.recipe,
            self.rest_id,
            self.skin_texture_size,
            u8::from(self.nearest),
        )
    }
}

/// Everything a body is built from, owned, so it builds off the call.
struct BodyOrder {
    /// The body's resource name ([`BodyKey::name`]).
    name: String,
    bundle: Arc<ParahumanBundle>,
    textures: Arc<BundleTextures>,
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
    /// The bundle the body came from, kept so a deferred body finishing after
    /// `CloseBundle` can still bind its piece materials.
    bundle: Arc<ParahumanBundle>,
    /// The dyed textures its slots and soft garments draw with, or why an
    /// image could not be dyed. The body holds them itself: the bundle's
    /// cache may have dropped them by the time it is bound.
    dyed: Arc<[(DyeKey, Result<KeptTexture, String>)]>,
    /// Optional composited raw RGBA8 skin texture for slot 0 (keyed by
    /// `skin_texture_key`, `nearest`).
    skin: Option<(u64, KeptTexture, bool)>,
    /// The composited raw RGBA8 iris texture for the iris slot (keyed by
    /// `iris_texture_key`), and whether it samples nearest.
    iris: (u64, KeptTexture, bool),
    /// Its eyes, when its bundle maps eye joints.
    eyes: Option<CharacterEyes>,
    /// The garments it left out for `SoftBodies`.
    soft: Arc<[SoftGarment]>,
    /// Material slots reported by [`parahuman_core::build_character_glb`].
    materials: Vec<GlbMaterialSlot>,
    /// Non-fatal warnings surfaced by `parahuman-core` during assembly.
    warnings: Vec<String>,
    height: f32,
    hips_scale: f32,
    recipe_key: u64,
}

/// The texture kept under `key`, or the one `make` makes, kept.
fn kept_texture<K: PartialEq>(
    kept: &KeptTextures<K>,
    key: K,
    make: impl FnOnce() -> parahuman_core::Result<RgbaTexture>,
) -> parahuman_core::Result<KeptTexture> {
    let lock = || kept.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((_, texture)) = lock().iter().find(|(kept, _)| *kept == key) {
        return Ok(texture.clone());
    }
    let made = make()?;
    let texture = KeptTexture {
        size: [made.width, made.height],
        rgba: made.rgba.into(),
        nearest: made.nearest,
    };
    let mut kept = lock();
    if kept.len() == KEPT_TEXTURES {
        kept.pop_front();
    }
    kept.push_back((key, texture.clone()));
    Ok(texture)
}

impl BuiltBody {
    /// The dyed texture `kind` draws with; `None` when it draws undyed.
    fn dyed(&self, kind: &GlbMaterialKind) -> Option<Result<KeptTexture, String>> {
        let key = dye_key(&self.bundle, kind)?;
        let (_, dyed) = self.dyed.iter().find(|(kept, _)| *kept == key)?;
        Some(dyed.clone())
    }
}

/// The image a material slot dyes, and with what; `None` when it draws undyed.
fn dye_key(bundle: &ParahumanBundle, kind: &GlbMaterialKind) -> Option<DyeKey> {
    match kind {
        GlbMaterialKind::WardrobePiece { piece, tint_srgb } => {
            let image = bundle.wardrobe_pieces[*piece].material.texture.as_ref()?;
            let png = detect_texture_encoding(&image.mime_type).0 == TextureEncoding::PngRgba8;
            Some((DyedImage::Piece(*piece), dye(*tint_srgb).filter(|_| png)?))
        }
        GlbMaterialKind::Garment {
            texture_file,
            tint_srgb,
            ..
        } => {
            let index = garment_index(bundle, texture_file.as_deref()?)?;
            Some((DyedImage::Garment(index), dye(*tint_srgb)?))
        }
        _ => None,
    }
}

/// The texture of `key`, by Asset Studio's shadow-preserving `dye_tint_rgba`.
/// Dyeing one garment takes tens of milliseconds, so only the build of a body
/// does it.
fn dyed_texture(
    bundle: &ParahumanBundle,
    textures: &BundleTextures,
    key: DyeKey,
) -> parahuman_core::Result<KeptTexture> {
    kept_texture(&textures.dyed, key, || {
        let (image, rgb) = key;
        let (name, png) = match image {
            DyedImage::Piece(index) => {
                let piece = &bundle.wardrobe_pieces[index];
                let image = piece.material.texture.as_ref();
                (
                    format!("{}/{}", piece.slot, piece.id),
                    image.map(|image| image.bytes.as_slice()),
                )
            }
            DyedImage::Garment(index) => {
                let file = &bundle.garments.textures[index].file;
                (file.clone(), bundle.garment_texture_bytes(file))
            }
        };
        let (width, height, mut rgba) =
            parahuman_core::face_compose::decode_png_rgba(&name, png.unwrap_or_default())?;
        parahuman_core::dye_tint_rgba(&mut rgba, rgb);
        #[cfg(test)]
        GARMENTS_DYED.set(GARMENTS_DYED.get() + 1);
        Ok(RgbaTexture {
            width,
            height,
            rgba,
            nearest: false,
        })
    })
}

/// The swatch `tint` dyes with: white leaves an image as it is.
fn dye(tint: Option<[u8; 3]>) -> Option<[u8; 3]> {
    tint.filter(|&rgb| rgb != [255, 255, 255])
}

fn garment_index(bundle: &ParahumanBundle, file: &str) -> Option<usize> {
    let mut files = bundle.garments.textures.iter();
    files.position(|entry| entry.file == file)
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
        fingerprint_joints.push(AnimationRigRestJoint {
            id: id.clone(),
            local_rest_matrix: compose_rig_local_matrix(
                rig.local_translations[j].map(f64::from),
                rig.local_rotations[j].map(f64::from),
                [1.0, 1.0, 1.0],
            ),
            inverse_bind_matrix: rig.inverse_binds[j].map(f64::from),
        });
        joints.push(AnimationRigJoint { id, parent });
    }
    joints.sort_by(|left, right| left.id.cmp(&right.id));
    AnimationRigSignature {
        joints,
        bind_rest: animation_rig_bind_rest(&fingerprint_joints),
    }
}

/// Builds and directly admits a body, on whichever thread creates it.
fn build_body(order: &BodyOrder) -> Result<BuiltBody, CsharpEngineServicesError> {
    #[cfg(test)]
    crate::appearance::CHARACTER_BODY_BUILDS.with(|count| count.set(count.get() + 1));
    let skin = match order.skin_texture_size {
        0 => None,
        size => {
            let key = skin_texture_key(&order.recipe, size);
            let texture = kept_texture(&order.textures.skins, key, || {
                order.bundle.compose_skin(&order.recipe, size)
            })
            .map_err(|error| character_error("CSHARP_CHARACTERS_SKIN", error.to_string()))?;
            // The request forces nearest; otherwise the recipe's face layers
            // decide (an `amiga-pixel` skin samples nearest).
            let nearest = order.nearest || texture.nearest;
            Some((key, texture, nearest))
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
                headless: false,
                ..AssembleOptions::default()
            },
        )
        .map_err(|error| character_error("CSHARP_CHARACTERS_BODY", error.to_string()))?;
    let (target, pack_hips) = (&order.rest.0, order.rest.1);
    let rig = fit_rest(&mut character.body, &character.skinning, target)
        .map_err(|error| character_error("CSHARP_CHARACTERS_REST", error.to_string()))?;
    rig.repose_worn(&mut character.wardrobe);
    rig.repose_eyeballs(&mut character.eyes);
    rig.repose_garments(&mut character.garments);
    let iris = {
        let key = iris_texture_key(&order.recipe, IRIS_TEXTURE_SIZE);
        let texture = kept_texture(&order.textures.irises, key, || {
            order.bundle.compose_iris(&order.recipe, IRIS_TEXTURE_SIZE)
        })
        .map_err(|error| character_error("CSHARP_CHARACTERS_SKIN", error.to_string()))?;
        let nearest = order.nearest || texture.nearest;
        (key, texture, nearest)
    };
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
    let built_glb = build_character_glb(CharacterGlbOptions {
        body: &character.body,
        skinning: &character.skinning,
        rig: &rig,
        surface: BodySurface::Color(skin_color),
        worn: &character.wardrobe,
        pieces: &order.bundle.wardrobe_pieces,
        piece_textures: false,
        face: face.as_ref(),
        eyes: Some(&character.eyes),
        // The iris, and each garment shell, draw with the bundle's shared
        // Engine materials (`bind_body`), not textures embedded per body.
        iris_png: None,
        iris_nearest: false,
        garments: Some(&character.garments),
        garment_textures: None,
    });
    let path = format!(
        "parahuman/bodies/{:016x}-{}.glb",
        character.recipe_hash,
        match order.lod {
            Lod::Low => "low",
            Lod::Medium => "medium",
        }
    );

    let bounds = MeshBoundsDescriptor {
        min: built_glb.bounds_min,
        max: built_glb.bounds_max,
    };
    let embedded_material_slots = built_glb
        .materials
        .iter()
        .map(|slot| AnimatedMeshEmbeddedMaterialSlot {
            slot: slot.slot as u16,
            source_material_slot: slot.slot as u16,
        })
        .collect();
    let signature = rig_signature(&rig);
    // Pose controls index joints as `ReadJoints` lists them: the signature's
    // joints, ordered by name.
    let read_index = |joint: u16| {
        let id = &rig.joint_ids[usize::from(joint)];
        signature
            .joints
            .iter()
            .position(|listed| &listed.id == id)
            .expect("the signature lists every rig joint") as u32
    };
    let eyes = rig
        .eye_gaze(&order.bundle.bone_map.eye_look_limits_deg)
        .map(|gaze| CharacterEyes {
            joints: gaze.joints.map(read_index),
            gaze,
        });
    let mut warnings = character.warnings;
    for wanted in &order.recipe.solved_slots {
        let held = character.garments.rigid.iter().any(|garment| {
            garment.held.is_some()
                && [&garment.slot, &garment.garment, &garment.id]
                    .iter()
                    .any(|name| name.eq_ignore_ascii_case(wanted))
        });
        if !held {
            warnings.push(format!(
                "solved slot `{wanted}`: the body has no soft-capable garment there, and nothing is solved"
            ));
        }
    }
    for wanted in &order.recipe.soft_slots {
        let names = |slot: &str, garment: &str, id: &str| {
            [slot, garment, id]
                .iter()
                .any(|name| name.eq_ignore_ascii_case(wanted))
        };
        let soft = character
            .garments
            .soft
            .iter()
            .any(|g| names(&g.slot, &g.garment, &g.id));
        if let Some(baked) = character
            .garments
            .rigid
            .iter()
            .find(|g| !soft && names(&g.slot, &g.garment, &g.id))
        {
            warnings.push(format!(
                "soft slot `{wanted}`: garment `{}` is not soft-capable and stays baked into the body",
                baked.id
            ));
        }
    }
    let soft: Arc<[SoftGarment]> = character
        .garments
        .soft
        .iter()
        .map(|garment| SoftGarment {
            slot: garment.slot.clone(),
            id: garment.id.clone(),
            look: GlbMaterialKind::Garment {
                id: garment.id.clone(),
                slot: garment.slot.clone(),
                texture_file: garment.texture_file.clone(),
                nearest: garment.nearest,
                color_srgb: garment.color_srgb,
                tint_srgb: garment.tint_srgb,
            },
            particles: (0..garment.positions.len() / 3)
                .map(|v| NativeCharacterSoftParticle {
                    position: NativeVec3 {
                        x: garment.positions[v * 3],
                        y: garment.positions[v * 3 + 1],
                        z: garment.positions[v * 3 + 2],
                    },
                    uv: NativeVec2 {
                        x: garment.uvs.get(v * 2).copied().unwrap_or_default(),
                        y: garment.uvs.get(v * 2 + 1).copied().unwrap_or_default(),
                    },
                    pin_weight: garment.pin_weights.get(v).copied().unwrap_or_default(),
                })
                .collect(),
            triangles: garment
                .indices
                .as_chunks::<3>()
                .0
                .iter()
                .map(|&[a, b, c]| NativeCharacterSoftTriangle { a, b, c })
                .collect(),
            attachments: garment
                .attachments
                .iter()
                .map(|attachment| NativeDynamicsSoftBodyJointAttachment {
                    particle: attachment.vertex,
                    joint: read_index(attachment.joint),
                    offset: NativeVec3 {
                        x: attachment.joint_offset[0],
                        y: attachment.joint_offset[1],
                        z: attachment.joint_offset[2],
                    },
                })
                .collect(),
        })
        .collect();
    let mut dyed = Vec::<(DyeKey, Result<KeptTexture, String>)>::new();
    let worn = built_glb.materials.iter().map(|slot| &slot.kind);
    for kind in worn.chain(soft.iter().map(|garment| &garment.look)) {
        let Some(key) = dye_key(&order.bundle, kind) else {
            continue;
        };
        if !dyed.iter().any(|(made, _)| *made == key) {
            let texture = dyed_texture(&order.bundle, &order.textures, key);
            dyed.push((key, texture.map_err(|error| error.to_string())));
        }
    }
    let resource = CsharpRenderResource::admit_engine_animated_mesh_direct(
        format!("content/{path}"),
        crate::ContentBytes::from(built_glb.bytes),
        &order.name,
        signature,
        built_glb.optional_joint_ids,
        embedded_material_slots,
        bounds,
    );

    let landmarks = &character.landmarks;
    Ok(BuiltBody {
        resource,
        bundle: Arc::clone(&order.bundle),
        dyed: dyed.into(),
        skin,
        iris,
        eyes,
        soft,
        materials: built_glb.materials,
        warnings,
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

/// Identifies a wardrobe texture's encoding from the glTF image's declared
/// `mimeType` alone (never from magic bytes).
fn detect_texture_encoding(mime: &str) -> (TextureEncoding, &'static str) {
    if mime.eq_ignore_ascii_case("image/jpeg") {
        (TextureEncoding::Jpeg, "jpg")
    } else if mime.eq_ignore_ascii_case("image/webp") {
        (TextureEncoding::Webp, "webp")
    } else {
        (TextureEncoding::PngRgba8, "png")
    }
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
        wind_bow: 0.0,
        water: Default::default(),
        translucent_shadow: false,
        sinks_under_snow: false,
        billboard: Default::default(),
        screen_reflection: 0.0,
        foliage: Default::default(),
        refraction: 0.0,
        shadow_transmission: NativeVec3::default(),
    }
}

impl RuntimeAppearanceBridge {
    /// Publishes each distinct non-fatal character warning once through the
    /// Engine's runtime diagnostics sink when one is bound.
    fn report_character_warning(&mut self, message: impl Into<String>) {
        let message = message.into();
        if !self.characters.reported_warnings.insert(message.clone()) {
            return;
        }
        if let Some(sink) = self.diagnostics_sink.as_ref() {
            let event = RuntimeDiagnosticEvent::new(
                RuntimeDiagnosticSeverity::Warning,
                RuntimeDiagnosticDisposition::Degraded,
                "characters",
                "CSHARP_CHARACTERS_WARNING",
                message,
            );
            let _ = sink.publish(event);
        }
    }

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
        self.open_character_bundle_from_retained(manifest)
    }

    fn open_character_bundle_from_content(
        &mut self,
        request: NativeCharacterBundleFromContentRequest,
    ) -> Result<NativeCharacterBundleHandle, CsharpEngineServicesError> {
        let manifest = self.content_reference(request.manifest)?;
        self.open_character_bundle_from_retained(manifest)
    }

    fn open_character_bundle_from_retained(
        &mut self,
        manifest: crate::content::RetainedContent,
    ) -> Result<NativeCharacterBundleHandle, CsharpEngineServicesError> {
        let path = manifest.path;
        let dir = path.rsplit_once('/').map_or("", |(dir, _)| dir).to_owned();
        let mut read_error = None;
        let bundle = ParahumanBundle::load(|file| {
            if read_error.is_some() {
                return None;
            }
            if file == "manifest.json" {
                return Some(manifest.bytes.clone());
            }
            match manifest.files.get(&join(&dir, file)) {
                Ok(bytes) => bytes,
                Err(error) => {
                    read_error = Some(error);
                    None
                }
            }
        });
        if let Some(error) = read_error {
            return Err(error);
        }
        let bundle = bundle.map_err(|error| {
            character_error(
                "CSHARP_CHARACTERS_BUNDLE",
                format!("`{path}` is not a parahuman-data/1 bundle the Engine reads: {error}"),
            )
        })?;
        for warning in &bundle.warnings {
            self.report_character_warning(warning.clone());
        }
        self.characters.next += 1;
        let handle = self.characters.next;
        self.characters.bundles.insert(
            handle,
            OpenBundle {
                bundle: Arc::new(bundle),
                overlays: Vec::new(),
                built: false,
                textures: Default::default(),
                bodies: VecDeque::new(),
            },
        );
        Ok(NativeCharacterBundleHandle { value: handle })
    }

    /// Layers a `parahuman-overlay/1` pack onto a bundle that has built no
    /// body. The builder's warnings are reported and the call goes on; an
    /// overlay the builder cannot read refuses the call.
    fn extend_character_bundle(
        &mut self,
        request: &NativeCharacterBundleOverlayRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        // SAFETY: the borrowed path is copied before the direct call returns.
        let path = unsafe {
            borrowed_utf8(
                request.path.bytes,
                request.path.len,
                "character overlay path",
            )?
        }
        .to_owned();
        let manifest = self.content_path(&path)?;
        self.extend_character_bundle_from_retained(request.bundle, manifest)
    }

    fn extend_character_bundle_from_content(
        &mut self,
        request: &NativeCharacterBundleOverlayFromContentRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let manifest = self.content_reference(request.manifest)?;
        self.extend_character_bundle_from_retained(request.bundle, manifest)
    }

    fn extend_character_bundle_from_retained(
        &mut self,
        bundle_handle: NativeCharacterBundleHandle,
        manifest: crate::content::RetainedContent,
    ) -> Result<(), CsharpEngineServicesError> {
        let path = manifest.path;
        let handle = bundle_handle.value;
        let open = self.character_bundle(bundle_handle)?;
        if open.built {
            return Err(character_error(
                "CSHARP_CHARACTERS_OVERLAY",
                format!(
                    "`{path}` comes after the bundle's first body (it layers {:?}); reopen the bundle to layer a different set of overlays",
                    open.overlays
                ),
            ));
        }
        // Taken out of the bundles while the overlay reads its content source.
        let mut open = self
            .characters
            .bundles
            .remove(&handle)
            .expect("the bundle was found above");
        let reported = open.bundle.warnings.len();
        let dir = path.rsplit_once('/').map_or("", |(dir, _)| dir);
        let mut read_error = None;
        // No body holds the bundle before the first one is ordered.
        let extended = Arc::get_mut(&mut open.bundle)
            .expect("no body holds a bundle that has built none")
            .extend_with_overlay(|file| {
                if read_error.is_some() {
                    return None;
                }
                if file == "manifest.json" {
                    return Some(manifest.bytes.clone());
                }
                match manifest.files.get(&join(dir, file)) {
                    Ok(bytes) => bytes,
                    Err(error) => {
                        read_error = Some(error);
                        None
                    }
                }
            });
        let warnings = open.bundle.warnings[reported..].to_vec();
        if read_error.is_none() && extended.is_ok() {
            open.overlays.push(path.clone());
        }
        self.characters.bundles.insert(handle, open);
        for warning in warnings {
            self.report_character_warning(warning);
        }
        if let Some(error) = read_error {
            return Err(error);
        }
        extended.map_err(|error| {
            character_error(
                "CSHARP_CHARACTERS_OVERLAY",
                format!("`{path}` is not a parahuman-overlay/1 pack the Engine reads: {error}"),
            )
        })
    }

    /// Closes a bundle and drops its lookup caches. Shared skin and wardrobe
    /// materials still referenced by live bodies or appearances remain alive
    /// until both are disposed, then release automatically; materials already
    /// unreferenced are destroyed immediately.
    fn close_character_bundle(
        &mut self,
        bundle: NativeCharacterBundleHandle,
    ) -> Result<(), CsharpEngineServicesError> {
        self.character_bundle(bundle)?;
        let call = &mut self.call;
        let state = &mut call.state;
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
            .retain(|&(b, _, _), _| b != bundle.value);
        state
            .character_garment_textures
            .retain(|&(b, _, _), _| b != bundle.value);
        if !retiring.is_empty() {
            state.retired_character_materials.extend(retiring);
        }
        reap_retired_character_materials(state);
        release_unowned_internal_resources(state);
        call.reconcile_resources = true;
        self.characters.bundles.remove(&bundle.value);
        Ok(())
    }

    /// Shared Engine material for a composited raw RGBA8 skin texture (slot 0),
    /// keyed by `(bundle, skin_key, nearest)`.
    fn skin_material(
        &mut self,
        bundle: u64,
        skin_key: u64,
        texture: &KeptTexture,
        nearest: bool,
    ) -> Result<u64, CsharpEngineServicesError> {
        let key = CharacterMaterialKey::Skin {
            bundle,
            skin_key,
            nearest,
        };
        let name = format!(
            "parahuman-skin-{bundle}-{skin_key:016x}-{}",
            if nearest { "n" } else { "l" }
        );
        let path = format!("content/parahuman/bundle-{bundle}/skin/{skin_key:016x}.rgba8");
        self.raw_texture_material(key, name, path, texture, nearest, 0.8)
    }

    /// Shared Engine material for a composited raw RGBA8 iris texture, keyed
    /// by `(bundle, iris_key, nearest)`; glossy, as Asset Studio draws it.
    fn iris_material(
        &mut self,
        bundle: u64,
        iris_key: u64,
        texture: &KeptTexture,
        nearest: bool,
    ) -> Result<u64, CsharpEngineServicesError> {
        let key = CharacterMaterialKey::Iris {
            bundle,
            iris_key,
            nearest,
        };
        let name = format!(
            "parahuman-iris-{bundle}-{iris_key:016x}-{}",
            if nearest { "n" } else { "l" }
        );
        let path = format!("content/parahuman/bundle-{bundle}/iris/{iris_key:016x}.rgba8");
        self.raw_texture_material(key, name, path, texture, nearest, 0.12)
    }

    /// The bundle's shared material under `key`, drawing a composited raw
    /// RGBA8 texture; made on first use.
    fn raw_texture_material(
        &mut self,
        key: CharacterMaterialKey,
        name: String,
        path: String,
        texture: &KeptTexture,
        nearest: bool,
        roughness: f32,
    ) -> Result<u64, CsharpEngineServicesError> {
        let bundle = key.bundle();
        let bundle_open = self.characters.bundles.contains_key(&bundle);
        if bundle_open {
            if let Some(&material) = self.call.state.character_materials.get(&key) {
                return Ok(material);
            }
        }
        if texture.size.contains(&0) {
            return Err(character_error(
                "CSHARP_CHARACTERS_SKIN",
                "a composited texture must have nonzero width and height",
            ));
        }
        let filter = if nearest {
            NativeTextureFilter::Nearest
        } else {
            NativeTextureFilter::Linear
        };
        let resource = CsharpRenderResource::admit_engine_texture(
            path,
            texture.rgba.clone(),
            &name,
            texture.size,
            TextureEncoding::RawRgba8,
            filter,
            NativeTextureWrap::Clamp,
            NativeTextureColorSpace::Srgb,
        );
        let tex_handle = self.call.state.render_resources.stage(resource)?;
        let white = NativeColor {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
        };
        let built = self.build_material(default_material_request(
            white, tex_handle, white, roughness, 0.0, false,
        ))?;
        let material = self.install_material(built).value;
        let state = &mut self.call.state;
        if bundle_open {
            state.character_materials.insert(key, material);
        } else {
            state.retired_character_materials.insert(material);
        }
        Ok(material)
    }

    /// Shared Engine material `bundle` draws its wardrobe piece `(index, tint_srgb)`
    /// with, made on first use. A dyed texture is shared by every body of the
    /// bundle with that swatch.
    fn piece_material(
        &mut self,
        bundle: u64,
        body: &BuiltBody,
        kind: &GlbMaterialKind,
        index: usize,
        tint_srgb: Option<[u8; 3]>,
    ) -> Result<u64, CsharpEngineServicesError> {
        let key = CharacterMaterialKey::Piece {
            bundle,
            index,
            tint_srgb,
        };
        let bundle_open = self.characters.bundles.contains_key(&bundle);
        if bundle_open {
            if let Some(&material) = self.call.state.character_materials.get(&key) {
                return Ok(material);
            }
        }
        let piece = &body.bundle.wardrobe_pieces[index];
        let surface = &piece.material;
        let mut baked_dye_in_texture = false;
        let texture = match &surface.texture {
            Some(image) => {
                let (encoding, ext) = detect_texture_encoding(&image.mime_type);
                let dye_rgb = dye(tint_srgb).filter(|_| encoding == TextureEncoding::PngRgba8);
                let tex_key = (bundle, index, dye_rgb);
                let existing = bundle_open
                    .then(|| {
                        let state = &self.call.state;
                        state.character_piece_textures.get(&tex_key).copied()
                    })
                    .flatten()
                    .filter(|&handle| self.call.state.render_resources.get(handle).is_some());
                if let Some(handle) = existing {
                    if dye_rgb.is_some() {
                        baked_dye_in_texture = true;
                    }
                    handle
                } else {
                    let filter = if image.nearest {
                        NativeTextureFilter::NearestMipmapped
                    } else {
                        NativeTextureFilter::Linear
                    };
                    let dyed = body.dyed(kind).and_then(|dyed| match dyed {
                        Ok(dyed) => Some(dyed),
                        Err(error) => {
                            self.report_character_warning(format!(
                                "wardrobe piece `{}/{}` PNG decode for dye tint failed: {error}",
                                piece.slot, piece.id
                            ));
                            None
                        }
                    });
                    let resource = if let Some(dyed) = dyed {
                        baked_dye_in_texture = true;
                        let rgb = dye_rgb.expect("a dyed texture has its swatch");
                        let tag = format!("{:02x}{:02x}{:02x}", rgb[0], rgb[1], rgb[2]);
                        let name = format!("parahuman-piece-{bundle}-{index}-{tag}");
                        CsharpRenderResource::admit_engine_texture(
                            format!(
                                "content/parahuman/bundle-{bundle}/wardrobe/{}/{}-{tag}.rgba",
                                piece.slot, piece.id
                            ),
                            dyed.rgba,
                            &name,
                            dyed.size,
                            TextureEncoding::RawRgba8,
                            filter,
                            NativeTextureWrap::Repeat,
                            NativeTextureColorSpace::Srgb,
                        )
                    } else {
                        let dimensions =
                            render_model::encoded_image_dimensions(encoding, &image.bytes)
                                .unwrap_or_else(|error| {
                                    self.report_character_warning(format!(
                                        "wardrobe piece `{}/{}` texture header unreadable: {error}",
                                        piece.slot, piece.id
                                    ));
                                    [0, 0]
                                });
                        let name = format!("parahuman-piece-{bundle}-{index}");
                        CsharpRenderResource::admit_engine_texture(
                            format!(
                                "content/parahuman/bundle-{bundle}/wardrobe/{}/{}.{ext}",
                                piece.slot, piece.id
                            ),
                            crate::ContentBytes::from(image.bytes.as_slice()),
                            &name,
                            dimensions,
                            encoding,
                            filter,
                            NativeTextureWrap::Repeat,
                            NativeTextureColorSpace::Srgb,
                        )
                    };
                    let handle = self.call.state.render_resources.stage(resource)?;
                    if bundle_open {
                        let store_key = if baked_dye_in_texture {
                            tex_key
                        } else {
                            (bundle, index, None)
                        };
                        self.call
                            .state
                            .character_piece_textures
                            .insert(store_key, handle);
                    }
                    handle
                }
            }
            None => 0,
        };
        let white = NativeColor {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
        };
        // Textured tintable PNGs already have shadow-preserving dye tinting
        // applied in `texture`; untextured or non-PNG pieces replace
        // `base_color` RGB directly (preserving alpha).
        let color = if baked_dye_in_texture {
            NativeColor {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: surface.base_color[3],
            }
        } else {
            match tint_srgb {
                Some(rgb) => {
                    let [r, g, b] = srgb_to_linear_rgb(rgb);
                    NativeColor {
                        r,
                        g,
                        b,
                        a: surface.base_color[3],
                    }
                }
                None => {
                    let [r, g, b, a] = surface.base_color;
                    NativeColor { r, g, b, a }
                }
            }
        };
        let built = self.build_material(default_material_request(
            color,
            texture,
            white,
            surface.roughness,
            surface.metallic,
            surface.double_sided,
        ))?;
        let material = self.install_material(built).value;
        let state = &mut self.call.state;
        if bundle_open {
            state.character_materials.insert(key, material);
        } else {
            state.retired_character_materials.insert(material);
        }
        Ok(material)
    }

    /// Shared Engine material `bundle` draws a garment shell with, as
    /// [`Self::garment_request`] describes it. Made on first use.
    fn garment_material(
        &mut self,
        bundle: u64,
        body: &BuiltBody,
        kind: &GlbMaterialKind,
    ) -> Result<u64, CsharpEngineServicesError> {
        let GlbMaterialKind::Garment {
            slot,
            color_srgb,
            tint_srgb,
            nearest,
            ..
        } = kind
        else {
            unreachable!("only garment slots draw with garment materials");
        };
        let key = CharacterMaterialKey::Garment {
            bundle,
            texture: self.garment_texture_index(&body.bundle, kind),
            color_srgb: *color_srgb,
            tint_srgb: *tint_srgb,
            nearest: *nearest,
            armor: slot == "armor",
        };
        let bundle_open = self.characters.bundles.contains_key(&bundle);
        if bundle_open {
            if let Some(&material) = self.call.state.character_materials.get(&key) {
                return Ok(material);
            }
        }
        let request = self.garment_request(bundle, body, kind)?;
        let built = self.build_material(request)?;
        let material = self.install_material(built).value;
        let state = &mut self.call.state;
        if bundle_open {
            state.character_materials.insert(key, material);
        } else {
            state.retired_character_materials.insert(material);
        }
        Ok(material)
    }

    /// The garments-index texture a garment names, warning when the index
    /// lacks its file.
    fn garment_texture_index(
        &mut self,
        source: &ParahumanBundle,
        kind: &GlbMaterialKind,
    ) -> Option<usize> {
        let GlbMaterialKind::Garment {
            id,
            slot,
            texture_file,
            ..
        } = kind
        else {
            return None;
        };
        let file = texture_file.as_deref()?;
        let index = garment_index(source, file);
        if index.is_none() {
            self.report_character_warning(format!(
                "garment `{slot}/{id}` texture `{file}` is not in the bundle's garments index; it draws in its colour"
            ));
        }
        index
    }

    /// The material a garment shell draws with: its garments-index texture
    /// (one GPU texture per file and bundle, shared across colours) or its
    /// colour alone, rough two-sided cloth or metallic plate as
    /// `parahuman-core`'s GLB writes it.
    fn garment_request(
        &mut self,
        bundle: u64,
        body: &BuiltBody,
        kind: &GlbMaterialKind,
    ) -> Result<NativeMaterialRequest, CsharpEngineServicesError> {
        let GlbMaterialKind::Garment {
            slot,
            nearest,
            color_srgb,
            tint_srgb,
            ..
        } = kind
        else {
            unreachable!("only garment slots draw with garment materials");
        };
        let texture = match self.garment_texture_index(&body.bundle, kind) {
            Some(index) => self.garment_texture(bundle, body, kind, index, *nearest, *tint_srgb)?,
            None => 0,
        };
        let armor = slot == "armor";
        let [r, g, b] = srgb_to_linear_rgb(*color_srgb);
        let white = NativeColor {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
        };
        let (roughness, metalness) = if armor { (0.35, 0.65) } else { (0.85, 0.0) };
        Ok(default_material_request(
            NativeColor { r, g, b, a: 1.0 },
            texture,
            white,
            roughness,
            metalness,
            !armor,
        ))
    }

    /// The bundle's texture for garments-index entry `index`, admitted once
    /// per `(bundle, index, tint_srgb)`, dyed as raw RGBA8 when it has a
    /// swatch, so crowds sharing the swatch share one GPU texture.
    fn garment_texture(
        &mut self,
        bundle: u64,
        body: &BuiltBody,
        kind: &GlbMaterialKind,
        index: usize,
        nearest: bool,
        tint_srgb: Option<[u8; 3]>,
    ) -> Result<u64, CsharpEngineServicesError> {
        let dye_rgb = dye(tint_srgb);
        let tex_key = (bundle, index, dye_rgb);
        let bundle_open = self.characters.bundles.contains_key(&bundle);
        if bundle_open {
            let call = &self.call;
            if let Some(&handle) = call.state.character_garment_textures.get(&tex_key) {
                if call.state.render_resources.get(handle).is_some() {
                    return Ok(handle);
                }
            }
        }
        let file = &body.bundle.garments.textures[index].file;
        let bytes = body.bundle.garment_texture_bytes(file).unwrap_or_default();
        let filter = if nearest {
            NativeTextureFilter::NearestMipmapped
        } else {
            NativeTextureFilter::Linear
        };
        let dyed = body.dyed(kind).and_then(|dyed| match dyed {
            Ok(dyed) => Some(dyed),
            Err(error) => {
                self.report_character_warning(format!(
                    "garment texture `{file}` PNG decode for dye tint failed: {error}"
                ));
                None
            }
        });
        let resource = if let Some(dyed) = dyed {
            let rgb = dye_rgb.expect("a dyed texture has its swatch");
            let tag = format!("{:02x}{:02x}{:02x}", rgb[0], rgb[1], rgb[2]);
            CsharpRenderResource::admit_engine_texture(
                format!("content/parahuman/bundle-{bundle}/garments/{file}-{tag}.rgba"),
                dyed.rgba,
                &format!("parahuman-garment-{bundle}-{index}-{tag}"),
                dyed.size,
                TextureEncoding::RawRgba8,
                filter,
                NativeTextureWrap::Clamp,
                NativeTextureColorSpace::Srgb,
            )
        } else {
            let dimensions =
                render_model::encoded_image_dimensions(TextureEncoding::PngRgba8, bytes)
                    .unwrap_or_else(|error| {
                        self.report_character_warning(format!(
                            "garment texture `{file}` header unreadable: {error}"
                        ));
                        [0, 0]
                    });
            CsharpRenderResource::admit_engine_texture(
                format!("content/parahuman/bundle-{bundle}/garments/{file}"),
                crate::ContentBytes::from(bytes),
                &format!("parahuman-garment-{bundle}-{index}"),
                dimensions,
                TextureEncoding::PngRgba8,
                filter,
                NativeTextureWrap::Clamp,
                NativeTextureColorSpace::Srgb,
            )
        };
        let handle = self.call.state.render_resources.stage(resource)?;
        if bundle_open {
            self.call
                .state
                .character_garment_textures
                .insert(tex_key, handle);
        }
        Ok(handle)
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
    /// the pack's content identity alongside its monotonic rest id.
    fn clip_pack_rest(
        &mut self,
        pack: NativeRenderResourceHandle,
    ) -> Result<(Arc<ClipPackRest>, u64), CsharpEngineServicesError> {
        let resource = self.resource(pack.value)?;
        if resource.kind() != CsharpRenderResourceKind::AnimationClipPack {
            return Err(character_error(
                "CSHARP_CHARACTERS_REST",
                "a body is fitted to an admitted animation clip pack",
            ));
        }
        let identity = resource.identity().to_owned();
        if let Some((rest_id, cached)) = self.characters.rests.get(&identity) {
            return Ok((Arc::clone(cached), *rest_id));
        }
        let decoded = Arc::new(clip_rig_rest(resource.bytes())?);
        self.characters.next_rest += 1;
        let rest_id = self.characters.next_rest;
        self.characters
            .rests
            .insert(identity, (rest_id, Arc::clone(&decoded)));
        Ok((decoded, rest_id))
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
        .ok_or_else(|| {
            character_error(
                "CSHARP_CHARACTERS_REST",
                "the clip pack has no `mixamorig:Hips` joint",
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
        let mut recipe = CharacterRecipe::from_bytes(recipe_bytes).map_err(|error| {
            character_error(
                "CSHARP_CHARACTERS_RECIPE",
                format!("the recipe is not a parahuman/1 recipe: {error}"),
            )
        })?;
        // SAFETY: the borrowed slots are read before the direct call returns.
        let soft_slots = unsafe {
            borrowed_utf8(
                request.soft_slots.bytes,
                request.soft_slots.len,
                "character soft slots",
            )?
        };
        // SAFETY: as above.
        let solved_slots = unsafe {
            borrowed_utf8(
                request.solved_slots.bytes,
                request.solved_slots.len,
                "character solved slots",
            )?
        };
        // The body's slots are its recipe's: they are part of what it is
        // built from, and of its key.
        for (asked, slots) in [
            (soft_slots, &mut recipe.soft_slots),
            (solved_slots, &mut recipe.solved_slots),
        ] {
            for slot in asked.split(',').map(str::trim) {
                if !slot.is_empty() && !slots.iter().any(|kept| kept == slot) {
                    slots.push(slot.to_owned());
                }
            }
        }
        let lod = match request.lod {
            NativeCharacterLod::Low => Lod::Low,
            NativeCharacterLod::Medium => Lod::Medium,
        };
        let (rest, rest_id) = self.clip_pack_rest(request.rest_from)?;
        let key = BodyKey {
            recipe: recipe.cache_key(),
            lod,
            rest_id,
            skin_texture_size: request.skin_texture_size,
            nearest: request.nearest,
        };
        let open = self.character_bundle(request.bundle)?;
        open.built = true;
        let name = key.name(request.bundle.value);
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
            name,
            bundle: Arc::clone(&open.bundle),
            textures: Arc::clone(&open.textures),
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
        let state = &mut self.call.state;
        let (mesh, fresh) = state
            .render_resources
            .reserve(&format!("animated-mesh-resource/{}", order.name))?;
        if !fresh {
            return self.read_character_body(NativeRenderResourceHandle { value: mesh });
        }
        if self.characters.pool.is_none() {
            match CharacterBuildPool::new(crate::job::WORKERS) {
                Ok(pool) => self.characters.pool = Some(pool),
                Err(error) => {
                    self.call.state.render_resources.release_reserved(mesh);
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
            soft_garments: 0,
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
        if self.characters.pending.is_empty() {
            return;
        }
        let finished = self.characters.pool.as_mut().map(|pool| {
            runtime_replay::arrivals("body", &pool.results, &mut pool.early, |(mesh, _)| *mesh)
        });
        for (mesh, built) in finished.unwrap_or_default() {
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
                    self.call.state.render_resources.fail(mesh, error);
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
        if !self.call.state.render_resources.fill(mesh, resource) {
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
        let state = &self.call.state;
        if let Some(kept) = state.character_bodies.get(&mesh.value) {
            return Ok(kept.body);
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
                soft_garments: 0,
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

    /// Binds a body's mesh to its skin and worn-piece materials from the
    /// `BuiltGlb` material table (even if its bundle closed while a deferred
    /// build was in flight), and surfaces any assembly warnings.
    fn bind_body(
        &mut self,
        bundle: u64,
        mesh: NativeRenderResourceHandle,
        body: &BuiltBody,
    ) -> Result<NativeCharacterBody, CsharpEngineServicesError> {
        for warning in &body.warnings {
            self.report_character_warning(warning.clone());
        }
        let built = NativeCharacterBody {
            mesh,
            ready: true,
            height: body.height,
            hips_scale: body.hips_scale,
            recipe_key: body.recipe_key,
            soft_garments: body.soft.len() as u32,
        };
        let soft_looks = body
            .soft
            .iter()
            .map(|garment| self.garment_request(bundle, body, &garment.look))
            .collect::<Result<Vec<_>, _>>()?;
        let held: BTreeSet<u64> = soft_looks
            .iter()
            .map(|look| look.texture.value)
            .filter(|&texture| texture != 0)
            .collect();
        let state = &mut self.call.state;
        state.set_held(Holder::CharacterBody, mesh.value, held);
        state.character_bodies.insert(
            mesh.value,
            CharacterBodyState {
                body: built,
                eyes: body.eyes,
                soft: Arc::clone(&body.soft),
                soft_looks,
            },
        );
        let mut defaults = Vec::with_capacity(body.materials.len());
        for slot in &body.materials {
            let slot_index = u16::try_from(slot.slot).expect("a body has few material slots");
            match &slot.kind {
                GlbMaterialKind::Skin => {
                    if let Some((skin_key, skin_tex, nearest)) = &body.skin {
                        let material = self.skin_material(bundle, *skin_key, skin_tex, *nearest)?;
                        defaults.push((slot_index, material));
                    }
                }
                GlbMaterialKind::WardrobePiece { piece, tint_srgb } => {
                    let material =
                        self.piece_material(bundle, body, &slot.kind, *piece, *tint_srgb)?;
                    defaults.push((slot_index, material));
                }
                GlbMaterialKind::EyeIris => {
                    let (iris_key, iris, nearest) = &body.iris;
                    let material = self.iris_material(bundle, *iris_key, iris, *nearest)?;
                    defaults.push((slot_index, material));
                }
                kind @ GlbMaterialKind::Garment { .. } => {
                    let material = self.garment_material(bundle, body, kind)?;
                    defaults.push((slot_index, material));
                }
                // Untextured: they draw with the colours the GLB gives them.
                GlbMaterialKind::Mouth | GlbMaterialKind::EyeSclera => {}
            }
        }
        if !defaults.is_empty() {
            self.call
                .state
                .animated_default_materials
                .insert(mesh.value, defaults);
        }
        Ok(built)
    }
}

unsafe extern "C" fn open_bundle(
    context: *mut c_void,
    request: *const NativeCharacterBundleRequest,
    result: *mut NativeCharacterBundleHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| {
            let request = *request;
            {
                bridge.open_character_bundle(request)
            }
        },
    )
}

unsafe extern "C" fn open_bundle_from_content(
    context: *mut c_void,
    request: *const NativeCharacterBundleFromContentRequest,
    result: *mut NativeCharacterBundleHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| {
            let request = *request;
            {
                bridge.open_character_bundle_from_content(request)
            }
        },
    )
}

unsafe extern "C" fn extend_bundle(
    context: *mut c_void,
    request: *const NativeCharacterBundleOverlayRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.extend_character_bundle(&*request),
    )
}

unsafe extern "C" fn extend_bundle_from_content(
    context: *mut c_void,
    request: *const NativeCharacterBundleOverlayFromContentRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| {
            bridge.extend_character_bundle_from_content(&*request)
        },
    )
}

unsafe extern "C" fn close_bundle(
    context: *mut c_void,
    bundle: NativeCharacterBundleHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.close_character_bundle(bundle),
    )
}

unsafe extern "C" fn generate_recipe(
    context: *mut c_void,
    request: *const NativeCharacterRecipeRequest,
    result: *mut NativeByteResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| {
            let request = *request;
            {
                bridge.generate_character_recipe(request)
            }
        },
    )
}

unsafe extern "C" fn create_body(
    context: *mut c_void,
    request: *const NativeCharacterBodyRequest,
    result: *mut NativeCharacterBody,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| {
            let request = *request;
            {
                bridge.create_character_body(request)
            }
        },
    )
}

unsafe extern "C" fn read_body(
    context: *mut c_void,
    mesh: NativeRenderResourceHandle,
    result: *mut NativeCharacterBody,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.read_character_body(mesh),
    )
}

/// A portrait the Engine plays on an animation instance: parahuman's
/// portrait controller, played on unscaled host time, where its eight
/// expressions fall among the instance's morph weights, and where its eyes
/// dart.
#[derive(Clone)]
pub(crate) struct Portrait {
    controller: PortraitAnimController,
    /// Each expression's place among the mesh's morph targets.
    places: [Option<usize>; 8],
    /// Its expressions' weights there.
    weights: [f32; 8],
    /// Where its eyes dart, relative to the head.
    look: EyeLookState,
}

impl Portrait {
    /// Plays on by `elapsed` host seconds.
    pub(crate) fn play(&mut self, elapsed: f64) {
        let frame = self.controller.tick(elapsed as f32);
        self.weights = frame.weights;
        self.look = frame.eye_look;
    }

    /// Where its eyes dart, relative to the head.
    pub(crate) fn look(&self) -> EyeLookState {
        self.look
    }

    /// Its expressions' weights, taken whole, in place of `pose`'s own; every
    /// other target keeps the weight and share it has there, or none.
    pub(crate) fn weigh(&self, pose: &mut AnimatedMeshPose) {
        let (weights, shares) = (&mut pose.morph_weights, &mut pose.morph_shares);
        shares.resize(weights.len(), 1.0);
        for (place, weight) in self.places.iter().zip(self.weights) {
            if let Some(place) = *place {
                if weights.len() <= place {
                    weights.resize(place + 1, 0.0);
                    shares.resize(place + 1, 0.0);
                }
                weights[place] = weight;
                shares[place] = 1.0;
            }
        }
    }
}

impl RuntimeAppearanceBridge {
    pub(super) fn set_character_portrait(
        &mut self,
        request: &NativeCharacterPortraitRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let handle = request.instance.value;
        let state = &self.call.state;
        let instance = state.animation_instances.get(&handle).ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_ANIMATION_INSTANCE",
                "animation instance is not live",
            )
        })?;
        let fresh = match &instance.portrait {
            Some(_) => None,
            None => {
                let resource = instance.resource;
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
                // Its eyes dart on the body's eye joints, when it has them.
                controller.eye_dart = state
                    .character_bodies
                    .get(&resource)
                    .is_some_and(|kept| kept.eyes.is_some());
                Some(Box::new(Portrait {
                    controller,
                    places,
                    weights: [0.0; 8],
                    look: EyeLookState::default(),
                }))
            }
        };
        let state = &mut self.call.state;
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
        let state = &mut self.call.state;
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

impl RuntimeAppearanceBridge {
    /// Where an instance's eyes look, relative to its head.
    pub(super) fn set_character_gaze(
        &mut self,
        request: &NativeCharacterGazeRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let (yaw_deg, pitch_deg) = (request.yaw_degrees, request.pitch_degrees);
        // A snapshot cannot carry a NaN turn.
        if !yaw_deg.is_finite() || !pitch_deg.is_finite() {
            return Err(character_error(
                "CSHARP_CHARACTERS_GAZE",
                "a gaze is a finite yaw and pitch",
            ));
        }
        let state = &mut self.call.state;
        let instance = state
            .animation_instances
            .get_mut(&request.instance.value)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_ANIMATION_INSTANCE",
                    "animation instance is not live",
                )
            })?;
        let has_eyes = state
            .character_bodies
            .get(&instance.resource)
            .is_some_and(|kept| kept.eyes.is_some());
        if !has_eyes {
            return Err(character_error(
                "CSHARP_CHARACTERS_GAZE",
                "the instance's mesh is not a character body with eyes",
            ));
        }
        instance.gaze = EyeLookState { yaw_deg, pitch_deg };
        Ok(())
    }

    /// One of a ready body's soft garments, borrowed until the next call.
    fn read_character_soft_garment(
        &mut self,
        request: &NativeCharacterSoftGarmentRequest,
    ) -> Result<NativeCharacterSoftGarmentResult, CsharpEngineServicesError> {
        let state = &self.call.state;
        let soft = match state.character_bodies.get(&request.body.value) {
            Some(kept) => Arc::clone(&kept.soft),
            None => {
                self.read_character_body(request.body)?;
                return Err(character_error(
                    "CSHARP_CHARACTERS_BODY_PREPARING",
                    "the body is not built yet",
                ));
            }
        };
        let garment = soft.get(request.index as usize).ok_or_else(|| {
            character_error(
                "CSHARP_CHARACTERS_SOFT_GARMENT",
                format!(
                    "soft garment {} of a body with {}",
                    request.index,
                    soft.len()
                ),
            )
        })?;
        let utf8 = |text: &str| NativeUtf8Slice {
            bytes: text.as_ptr(),
            len: text.len(),
        };
        let result = NativeCharacterSoftGarmentResult {
            slot: utf8(&garment.slot),
            id: utf8(&garment.id),
            particles: garment.particles.as_ptr(),
            particles_len: garment.particles.len(),
            triangles: garment.triangles.as_ptr(),
            triangles_len: garment.triangles.len(),
            attachments: garment.attachments.as_ptr(),
            attachments_len: garment.attachments.len(),
        };
        // The body's garments outlive its mesh's release until the next call.
        self.borrowed.hold(soft);
        Ok(result)
    }

    /// A material of the caller's drawing one of a ready body's soft
    /// garments as the body would bake it, on the bundle's garment texture,
    /// which the body holds until it is released.
    fn create_character_soft_garment_material(
        &mut self,
        request: &NativeCharacterSoftGarmentRequest,
    ) -> Result<NativeMaterialHandle, CsharpEngineServicesError> {
        let state = &self.call.state;
        let (look, count) = match state.character_bodies.get(&request.body.value) {
            Some(kept) => (
                kept.soft_looks.get(request.index as usize).copied(),
                kept.soft_looks.len(),
            ),
            None => {
                self.read_character_body(request.body)?;
                return Err(character_error(
                    "CSHARP_CHARACTERS_BODY_PREPARING",
                    "the body is not built yet",
                ));
            }
        };
        let look = look.ok_or_else(|| {
            character_error(
                "CSHARP_CHARACTERS_SOFT_GARMENT",
                format!("soft garment {} of a body with {count}", request.index),
            )
        })?;
        let built = self.build_material(look)?;
        Ok(self.install_material(built))
    }
}

unsafe extern "C" fn set_gaze(
    context: *mut c_void,
    request: *const NativeCharacterGazeRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.set_character_gaze(&*request),
    )
}

unsafe extern "C" fn read_soft_garment(
    context: *mut c_void,
    request: *const NativeCharacterSoftGarmentRequest,
    result: *mut NativeCharacterSoftGarmentResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| {
            let request = *request;
            {
                bridge.read_character_soft_garment(&request)
            }
        },
    )
}

unsafe extern "C" fn create_soft_garment_material(
    context: *mut c_void,
    request: *const NativeCharacterSoftGarmentRequest,
    result: *mut NativeMaterialHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| {
            let request = *request;
            {
                bridge.create_character_soft_garment_material(&request)
            }
        },
    )
}

unsafe extern "C" fn set_portrait(
    context: *mut c_void,
    request: *const NativeCharacterPortraitRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.set_character_portrait(&*request),
    )
}

unsafe extern "C" fn clear_portrait(
    context: *mut c_void,
    instance: NativeAnimationInstanceHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.clear_character_portrait(instance),
    )
}

pub(crate) fn api(bridge: &mut RuntimeAppearanceBridge) -> NativeCharactersApi {
    NativeCharactersApi {
        context: (bridge as *mut RuntimeAppearanceBridge).cast(),
        open_bundle,
        open_bundle_from_content,
        extend_bundle,
        extend_bundle_from_content,
        close_bundle,
        generate_recipe,
        create_body,
        read_body,
        set_portrait,
        clear_portrait,
        set_gaze,
        read_soft_garment,
        create_soft_garment_material,
        // The caller's soft garment materials are materials as any other.
        destroy_soft_garment_material: destroy_material,
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::composition::ABI_OK;

    /// A Mixamo clip pack resting with its arms near horizontal, unlike the
    /// synthetic figure's 45-degree A-pose.
    const PACK: &[u8] =
        include_bytes!("../../../../../fixtures/csharp-cloak-comparison/content/mage.clips.glb");
    const MANIFEST: &str = "people/parahuman/manifest.json";
    /// The synthetic overlay's manifest, beside the bundle in content.
    const OVERLAY: &str = "people/overlay/manifest.json";

    fn utf8(value: &str) -> NativeUtf8Slice {
        NativeUtf8Slice {
            bytes: value.as_ptr(),
            len: value.len(),
        }
    }

    /// The synthetic parahuman bundle without `skip`, its overlay, and the
    /// clip pack.
    fn content(skip: &str) -> BTreeMap<String, crate::ContentBytes> {
        let mut content: BTreeMap<String, crate::ContentBytes> =
            parahuman_core::synthetic::bundle_files()
                .into_iter()
                .filter(|(path, _)| path != skip)
                .map(|(path, bytes)| (format!("people/parahuman/{path}"), bytes.into()))
                .collect();
        content.extend(
            parahuman_core::synthetic::overlay_files()
                .into_iter()
                .map(|(path, bytes)| (format!("people/overlay/{path}"), bytes.into())),
        );
        content.insert("mage.clips.glb".to_owned(), crate::ContentBytes::from(PACK));
        content
    }

    /// The synthetic parahuman bundle and the clip pack, as content.
    pub(crate) fn characters_content_for_test() -> BTreeMap<String, crate::ContentBytes> {
        content("")
    }

    /// A `Medium` synthetic body as object 7, published in the open call.
    pub(crate) fn body_for_test(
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
        instance
    }

    /// [`body_for_test`] with a talking, blinking `Happy` portrait; its morph
    /// weights are in `EXPRESSION_NAMES` order.
    pub(crate) fn portrait_for_test(
        bridge: &mut RuntimeAppearanceBridge,
    ) -> NativeAnimationInstanceHandle {
        let instance = body_for_test(bridge);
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
        let mut bridge = RuntimeAppearanceBridge::over_content(
            RuntimeAppearanceCatalog::default(),
            content(skip),
        );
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
            soft_slots: utf8(""),
            solved_slots: utf8(""),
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
        let resource = bridge.resource(created.mesh.value).unwrap();
        assert_eq!(resource.kind(), CsharpRenderResourceKind::AnimatedMesh);
        let rig = resource.animated_mesh().unwrap().rig.as_ref().unwrap();
        assert_eq!(
            rig.joints.len(),
            24,
            "synthetic body carries 22 Mixamo joints plus LeftEye/RightEye"
        );
        assert!(rig.joints.iter().any(|j| j.id == "mixamorig:LeftEye"));
        assert!(rig.joints.iter().any(|j| j.id == "mixamorig:RightEye"));
        assert!(
            created.height > 1.0 && created.hips_scale > 0.0,
            "{created:?}"
        );
        // The 22-joint clip pack lacks eye joints; JointNames binds the 22 body
        // joints and leaves the eyes at rest.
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
            .expect("the 24-joint body binds the 22-joint clip pack by joint names");
        let shown = appearance(&mut bridge, created.mesh);
        let instance = bridge
            .create_animation_instance(NativeAnimationInstanceRequest {
                appearance: shown,
                object_id: 42,
            })
            .expect("animation instance on 24-joint body");
        let fact = super::super::tests::appearance_fact(shown);
        unsafe { bridge.stage_snapshot(&fact, 1) }.unwrap();
        let mut world = render_presentation::PresentationWorld::default();
        bridge.settle_call();
        super::super::animation_pose::settle_call_posed(&mut bridge, &mut world, 0.25);
        bridge.begin_call();
        bridge.destroy_animation_instance(instance).unwrap();
    }

    /// A body created again (a respawn, a level of detail swapped back) is
    /// the one its bundle kept, even after its mesh was released; any
    /// difference in what it is built from builds another.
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
        assert_ne!(engine.identity, product.identity, "named, not hashed");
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

    /// Waits for the bodies building and takes them in with the next call.
    fn take_in_built(bridge: &mut RuntimeAppearanceBridge) {
        if let Some(pool) = &bridge.characters.pool {
            pool.wait_until_idle();
        }
        bridge.end_call();
        bridge.begin_call();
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
        // Defined off the update, with a later batch: the creating batch
        // completes once the renderer has prepared it.
        let defined = bridge.preparation_batch();
        assert!(defined > 1);
        bridge.settle_call();
        assert!(bridge.call.render_ops().into_iter().any(|op| matches!(
            op,
            RenderDiff::DefineAnimatedMesh { asset } if asset.deferred
        )));
        bridge.warn_missing_references();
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

        // Two owners, both released.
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
        assert_eq!(bridge.resource_preparation().completed_batch, 1);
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
        let mut bridge =
            RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), files);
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
        // Real 4x2 JPEG encoded by Pillow (decodable end-to-end by jpeg_decoder).
        const REAL_JPEG_4X2: &[u8] = &[
            255, 216, 255, 224, 0, 16, 74, 70, 73, 70, 0, 1, 1, 0, 0, 1, 0, 1, 0, 0, 255, 219, 0,
            67, 0, 8, 6, 6, 7, 6, 5, 8, 7, 7, 7, 9, 9, 8, 10, 12, 20, 13, 12, 11, 11, 12, 25, 18,
            19, 15, 20, 29, 26, 31, 30, 29, 26, 28, 28, 32, 36, 46, 39, 32, 34, 44, 35, 28, 28, 40,
            55, 41, 44, 48, 49, 52, 52, 52, 31, 39, 57, 61, 56, 50, 60, 46, 51, 52, 50, 255, 219,
            0, 67, 1, 9, 9, 9, 12, 11, 12, 24, 13, 13, 24, 50, 33, 28, 33, 50, 50, 50, 50, 50, 50,
            50, 50, 50, 50, 50, 50, 50, 50, 50, 50, 50, 50, 50, 50, 50, 50, 50, 50, 50, 50, 50, 50,
            50, 50, 50, 50, 50, 50, 50, 50, 50, 50, 50, 50, 50, 50, 50, 50, 50, 50, 50, 50, 50, 50,
            255, 192, 0, 17, 8, 0, 2, 0, 4, 3, 1, 34, 0, 2, 17, 1, 3, 17, 1, 255, 196, 0, 31, 0, 0,
            1, 5, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 255,
            196, 0, 181, 16, 0, 2, 1, 3, 3, 2, 4, 3, 5, 5, 4, 4, 0, 0, 1, 125, 1, 2, 3, 0, 4, 17,
            5, 18, 33, 49, 65, 6, 19, 81, 97, 7, 34, 113, 20, 50, 129, 145, 161, 8, 35, 66, 177,
            193, 21, 82, 209, 240, 36, 51, 98, 114, 130, 9, 10, 22, 23, 24, 25, 26, 37, 38, 39, 40,
            41, 42, 52, 53, 54, 55, 56, 57, 58, 67, 68, 69, 70, 71, 72, 73, 74, 83, 84, 85, 86, 87,
            88, 89, 90, 99, 100, 101, 102, 103, 104, 105, 106, 115, 116, 117, 118, 119, 120, 121,
            122, 131, 132, 133, 134, 135, 136, 137, 138, 146, 147, 148, 149, 150, 151, 152, 153,
            154, 162, 163, 164, 165, 166, 167, 168, 169, 170, 178, 179, 180, 181, 182, 183, 184,
            185, 186, 194, 195, 196, 197, 198, 199, 200, 201, 202, 210, 211, 212, 213, 214, 215,
            216, 217, 218, 225, 226, 227, 228, 229, 230, 231, 232, 233, 234, 241, 242, 243, 244,
            245, 246, 247, 248, 249, 250, 255, 196, 0, 31, 1, 0, 3, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0,
            0, 0, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 255, 196, 0, 181, 17, 0, 2, 1, 2, 4,
            4, 3, 4, 7, 5, 4, 4, 0, 1, 2, 119, 0, 1, 2, 3, 17, 4, 5, 33, 49, 6, 18, 65, 81, 7, 97,
            113, 19, 34, 50, 129, 8, 20, 66, 145, 161, 177, 193, 9, 35, 51, 82, 240, 21, 98, 114,
            209, 10, 22, 36, 52, 225, 37, 241, 23, 24, 25, 26, 38, 39, 40, 41, 42, 53, 54, 55, 56,
            57, 58, 67, 68, 69, 70, 71, 72, 73, 74, 83, 84, 85, 86, 87, 88, 89, 90, 99, 100, 101,
            102, 103, 104, 105, 106, 115, 116, 117, 118, 119, 120, 121, 122, 130, 131, 132, 133,
            134, 135, 136, 137, 138, 146, 147, 148, 149, 150, 151, 152, 153, 154, 162, 163, 164,
            165, 166, 167, 168, 169, 170, 178, 179, 180, 181, 182, 183, 184, 185, 186, 194, 195,
            196, 197, 198, 199, 200, 201, 202, 210, 211, 212, 213, 214, 215, 216, 217, 218, 226,
            227, 228, 229, 230, 231, 232, 233, 234, 242, 243, 244, 245, 246, 247, 248, 249, 250,
            255, 218, 0, 12, 3, 1, 0, 2, 17, 3, 17, 0, 63, 0, 179, 69, 20, 87, 204, 159, 80, 127,
            255, 217,
        ];
        // Real 3x2 lossless WebP (decodable end-to-end by image_webp).
        const REAL_WEBP_3X2: &[u8] = &[
            0x52, 0x49, 0x46, 0x46, 0x1e, 0x00, 0x00, 0x00, 0x57, 0x45, 0x42, 0x50, 0x56, 0x50,
            0x38, 0x4c, 0x11, 0x00, 0x00, 0x00, 0x2f, 0x02, 0x40, 0x00, 0x00, 0x07, 0x50, 0x8f,
            0x22, 0x17, 0xa5, 0xff, 0x81, 0x88, 0xe8, 0x7f, 0x00, 0x00,
        ];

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
            patch_piece_image(&boots_glb, REAL_JPEG_4X2, "image/jpeg").into(),
        );
        files.insert(
            "people/parahuman/wardrobe/hair/box.glb".to_owned(),
            patch_piece_image(&hair_glb, REAL_WEBP_3X2, "image/webp").into(),
        );

        let mut bridge =
            RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), files);
        bridge.begin_call();
        let bundle = open(&mut bridge);
        let pack = pack(&mut bridge);
        let recipe = shod(&mut bridge, bundle);
        let created = bridge
            .create_character_body(body(bundle, &recipe, pack))
            .unwrap();
        let shown = appearance(&mut bridge, created.mesh);
        let mats = bound(&bridge, shown);
        assert_eq!(mats.len(), 3, "boots, hair and iris");
        let state = &bridge.call.state;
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
            encodings.contains(&(TextureEncoding::Jpeg, 4, 2)),
            "JPEG piece texture must not be silently dropped: {encodings:?}"
        );
        assert!(
            encodings.contains(&(TextureEncoding::Webp, 3, 2)),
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
        r1.garment_textures.clear();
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
        // Each appearance binds slot 0 (raw RGBA8 skin), the tinted beard and
        // the iris.
        assert_eq!(m1.len(), 3);
        assert_eq!(m2.len(), 3);
        // Distinct beard dye tints produce distinct shadow-preserving RawRgba8
        // piece textures; repeating the first tint reuses its cached texture.
        assert_ne!(m1, m2);
        assert_eq!(
            bridge.call.state.character_piece_textures.len(),
            2,
            "two distinct beard dye tints admit two shadow-preserving piece textures"
        );
        let mut r3 = r1.clone();
        r3.params
            .insert("body.height".to_owned(), serde_json::json!(1.75));
        let b3 = bridge
            .create_character_body(NativeCharacterBodyRequest {
                skin_texture_size: 32,
                ..body(bundle, &serde_json::to_vec(&r3).unwrap(), pack)
            })
            .unwrap();
        let _a3 = appearance(&mut bridge, b3.mesh);
        let state = &bridge.call.state;
        assert_eq!(
            state.character_piece_textures.len(),
            2,
            "repeating an existing dye swatch reuses the cached tinted piece texture"
        );
        // Skin, dye-tinted beard and iris textures use RawRgba8.
        let raw_rgba8 = m1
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
        assert_eq!(raw_rgba8, 3, "skin, dye-tinted beard and iris use RawRgba8");
    }

    /// [`bridge`] whose first garment texture takes a dye.
    fn dyeing_bridge() -> RuntimeAppearanceBridge {
        let mut files = content("");
        let index_key = "people/parahuman/garments/index.json".to_owned();
        let mut doc: serde_json::Value =
            serde_json::from_slice(files.get(&index_key).unwrap().as_ref()).unwrap();
        doc["textures"][0]["tintable"] = serde_json::json!(true);
        files.insert(
            index_key,
            crate::ContentBytes::from(serde_json::to_vec(&doc).unwrap()),
        );
        let mut bridge =
            RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), files);
        bridge.begin_call();
        bridge
    }

    /// More bodies than the bundle keeps dyed textures for, all built before
    /// any is taken in: each binds with the texture its build made.
    #[test]
    fn a_deferred_batch_with_more_swatches_than_are_kept_dyes_nothing_as_it_is_taken_in() {
        let mut bridge = dyeing_bridge();
        let bundle = open(&mut bridge);
        let pack = pack(&mut bridge);
        let plain = CharacterRecipe::from_bytes(&recipe(&mut bridge, bundle)).unwrap();
        let bodies = KEPT_TEXTURES + 1;
        for swatch in 0..bodies {
            let mut recipe = plain.clone();
            recipe
                .garment_tints
                .insert("top".to_owned(), format!("#4f7c{swatch:02x}"));
            let recipe = serde_json::to_vec(&recipe).unwrap();
            let created = bridge.create_character_body(NativeCharacterBodyRequest {
                deferred: true,
                ..body(bundle, &recipe, pack)
            });
            assert!(!created.unwrap().ready);
        }
        bridge.characters.pool.as_ref().unwrap().wait_until_idle();
        let dyed_here = GARMENTS_DYED.get();
        take_in_built(&mut bridge);
        assert_eq!(GARMENTS_DYED.get(), dyed_here);
        assert_eq!(
            bridge.call.state.character_garment_textures.len(),
            bodies,
            "each swatch is a texture of its own"
        );
    }

    #[test]
    fn garment_dye_tinting_caches_raw_rgba8_textures_per_swatch() {
        let mut bridge = dyeing_bridge();
        let bundle = open(&mut bridge);
        let pack = pack(&mut bridge);

        let mut r1 = CharacterRecipe::from_bytes(&recipe(&mut bridge, bundle)).unwrap();
        r1.garment_tints
            .insert("top".to_owned(), "#4f7c54".to_owned());
        let mut r2 = r1.clone();
        r2.garment_tints
            .insert("top".to_owned(), "#8f4b3c".to_owned());
        let mut r3 = r1.clone();
        r3.params
            .insert("body.height".to_owned(), serde_json::json!(1.72));

        let b1 = bridge
            .create_character_body(body(bundle, &serde_json::to_vec(&r1).unwrap(), pack))
            .unwrap();
        let r2 = serde_json::to_vec(&r2).unwrap();
        let b2 = bridge
            .create_character_body(NativeCharacterBodyRequest {
                deferred: true,
                ..body(bundle, &r2, pack)
            })
            .unwrap();
        bridge.characters.pool.as_ref().unwrap().wait_until_idle();
        let textures = Arc::clone(&bridge.character_bundle(bundle).unwrap().textures);
        assert_eq!(
            textures.dyed.lock().unwrap().len(),
            2,
            "a deferred body's garments are dyed where it is built"
        );
        take_in_built(&mut bridge);
        let b3 = bridge
            .create_character_body(body(bundle, &serde_json::to_vec(&r3).unwrap(), pack))
            .unwrap();
        let a1 = appearance(&mut bridge, b1.mesh);
        let a2 = appearance(&mut bridge, b2.mesh);
        let a3 = appearance(&mut bridge, b3.mesh);
        let m1 = bound(&bridge, a1);
        let m2 = bound(&bridge, a2);
        let m3 = bound(&bridge, a3);

        let state = &bridge.call.state;
        assert_eq!(
            state.character_garment_textures.len(),
            2,
            "two distinct dye swatches admit two cached garment textures; repeating swatch 1 reuses it"
        );
        // Both dye-tinted garment textures must be uploaded as RawRgba8 with distinct RGB payloads.
        let mut payloads: Vec<Vec<u8>> = state
            .character_garment_textures
            .values()
            .map(|h| {
                let resource = state
                    .render_resources
                    .get(*h)
                    .expect("garment texture resource");
                let p = resource
                    .texture()
                    .and_then(|t| t.payload.as_ref())
                    .expect("garment texture payload");
                assert_eq!(p.encoding, TextureEncoding::RawRgba8);
                resource.bytes().to_vec()
            })
            .collect();
        assert_eq!(payloads.len(), 2);
        let p2 = payloads.pop().unwrap();
        let p1 = payloads.pop().unwrap();
        assert_ne!(p1, p2, "distinct dye swatches must produce distinct pixels");

        // Bodies 1 and 3 share the same tunic garment texture handle (same swatch).
        let garment_tex = |mats: &[u64]| -> u64 {
            mats.iter()
                .flat_map(|m| state.material_resources.get(*m).unwrap().iter().copied())
                .find(|h| state.character_garment_textures.values().any(|g| g == h))
                .expect("garment texture handle")
        };
        assert_eq!(garment_tex(&m1), garment_tex(&m3));
        assert_ne!(garment_tex(&m1), garment_tex(&m2));
    }

    /// The generated recipe wearing the synthetic boots and hair, and no
    /// garments.
    fn shod(bridge: &mut RuntimeAppearanceBridge, bundle: NativeCharacterBundleHandle) -> Vec<u8> {
        let mut recipe = CharacterRecipe::from_bytes(&recipe(bridge, bundle)).unwrap();
        recipe.garment_textures.clear();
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
        let state = &bridge.call.state;
        state
            .appearance_materials
            .get(&appearance.value)
            .into_iter()
            .flatten()
            .copied()
            .collect()
    }

    #[test]
    fn a_recipe_s_skin_mode_picks_its_skin_and_iris_filtering_and_its_sclera() {
        let mut bridge = bridge("");
        let bundle = open(&mut bridge);
        let pack = pack(&mut bridge);
        // A generated recipe is `amiga-pixel`, sampled nearest; the request
        // leaves `Nearest` unset.
        let pixel = recipe(&mut bridge, bundle);
        let parsed = CharacterRecipe::from_bytes(&pixel).unwrap();
        assert_eq!(parsed.face_layers.skin_mode, "amiga-pixel");
        let mut smooth = parsed.clone();
        smooth.face_layers.skin_mode = "smooth".to_owned();
        smooth.face_layers.nearest = false;
        let smooth = serde_json::to_vec(&smooth).unwrap();
        let request = |recipe: &[u8]| NativeCharacterBodyRequest {
            skin_texture_size: 16,
            ..body(bundle, recipe, pack)
        };
        let made = |bridge: &mut RuntimeAppearanceBridge, recipe: &[u8]| {
            let created = bridge.create_character_body(request(recipe)).unwrap();
            let shown = appearance(bridge, created.mesh);
            let materials = bound(bridge, shown);
            let state = &bridge.call.state;
            let kinds: Vec<CharacterMaterialKey> = materials
                .iter()
                .filter_map(|material| {
                    state
                        .character_materials
                        .iter()
                        .find(|(_, made)| *made == material)
                        .map(|(key, _)| *key)
                })
                .collect();
            let skin = kinds.iter().find_map(|kind| match kind {
                CharacterMaterialKey::Skin { nearest, .. } => Some(*nearest),
                _ => None,
            });
            let iris = kinds.iter().find_map(|kind| match kind {
                CharacterMaterialKey::Iris { nearest, .. } => Some(*nearest),
                _ => None,
            });
            let resource = bridge.resource(created.mesh.value).unwrap();
            let glb = ::animation_pose::decode_glb(resource.bytes()).unwrap();
            let sclera = glb
                .document
                .materials()
                .find(|material| material.name() == Some("eye/sclera"))
                .expect("a body with eyes has a sclera");
            let pbr = sclera.pbr_metallic_roughness();
            (skin, iris, pbr.base_color_factor(), pbr.roughness_factor())
        };

        let (skin, iris, color, roughness) = made(&mut bridge, &pixel);
        assert_eq!((skin, iris), (Some(true), Some(true)));
        // Asset Studio's warm matte sclera, (218, 210, 200) at roughness 0.42.
        assert!((roughness - 0.42).abs() < 1e-6, "{roughness}");
        assert!(color[0] > color[2], "warm: {color:?}");

        let (skin, iris, color, roughness) = made(&mut bridge, &smooth);
        assert_eq!((skin, iris), (Some(false), Some(false)));
        assert!((roughness - 0.15).abs() < 1e-6, "{roughness}");
        assert!(color[0] - color[2] < 0.05, "neutral: {color:?}");

        // A request for nearest still samples the smooth recipe nearest.
        let created = bridge
            .create_character_body(NativeCharacterBodyRequest {
                nearest: true,
                ..request(&smooth)
            })
            .unwrap();
        let shown = appearance(&mut bridge, created.mesh);
        let state = &bridge.call.state;
        assert!(bound(&bridge, shown).iter().any(|material| state
            .character_materials
            .iter()
            .any(|(key, made)| made == material
                && matches!(key, CharacterMaterialKey::Iris { nearest: true, .. }))));
    }

    fn extend(
        bridge: &mut RuntimeAppearanceBridge,
        bundle: NativeCharacterBundleHandle,
        path: &str,
    ) -> Result<(), CsharpEngineServicesError> {
        bridge.extend_character_bundle(&NativeCharacterBundleOverlayRequest {
            bundle,
            path: utf8(path),
        })
    }

    /// The character materials `shown` is bound to, by their keys.
    fn bound_keys(
        bridge: &RuntimeAppearanceBridge,
        shown: NativeAppearanceHandle,
    ) -> Vec<CharacterMaterialKey> {
        let state = &bridge.call.state;
        bound(bridge, shown)
            .iter()
            .filter_map(|material| {
                state
                    .character_materials
                    .iter()
                    .find(|(_, made)| *made == material)
                    .map(|(key, _)| *key)
            })
            .collect()
    }

    #[test]
    fn an_overlay_adds_a_tuck_crown_hat_tints_hair_and_textures_v2_and_v1_garments() {
        use parahuman_core::synthetic::SKIRT_UV_V1;

        let mut bridge = bridge("");
        let bundle = open(&mut bridge);
        let pack = pack(&mut bridge);
        extend(&mut bridge, bundle, OVERLAY).expect("the synthetic overlay layers on");
        let layered = &bridge.characters.bundles[&bundle.value].bundle;
        let piece = |slot: &str, id: &str| {
            layered
                .wardrobe
                .pieces
                .iter()
                .position(|piece| piece.slot == slot && piece.id == id)
                .unwrap()
        };
        let (hat, hair) = (piece("hat", "synth-hat"), piece("hair", "box"));

        let mut recipe = CharacterRecipe::from_bytes(&recipe(&mut bridge, bundle)).unwrap();
        recipe.wardrobe = [("hat", "synth-hat"), ("hair", "box")]
            .into_iter()
            .map(|(slot, id)| (slot.to_owned(), id.to_owned()))
            .collect();
        recipe.garment_textures = [("top", "synth-tunic"), ("bottom", "synth-skirt")]
            .into_iter()
            .map(|(slot, id)| (slot.to_owned(), id.to_owned()))
            .collect();
        for (key, value) in [
            ("style.hairColor", "#a03020"),
            ("outfit.bottom", "long-skirt"),
            ("outfit.armor", "none"),
            ("outfit.cloak", "none"),
        ] {
            recipe
                .params
                .insert(key.to_owned(), serde_json::json!(value));
        }
        let recipe = serde_json::to_vec(&recipe).unwrap();
        let created = bridge
            .create_character_body(body(bundle, &recipe, pack))
            .expect("the overlaid body is admitted");
        let shown = appearance(&mut bridge, created.mesh);
        let keys = bound_keys(&bridge, shown);

        // `tuck-crown` keeps the hair under the hat, tinted the recipe's
        // colour, each on a piece material of its own.
        let tint = |index: usize| {
            keys.iter().find_map(|key| match *key {
                CharacterMaterialKey::Piece {
                    index: worn,
                    tint_srgb,
                    ..
                } if worn == index => Some(tint_srgb),
                _ => None,
            })
        };
        assert_eq!(tint(hat), Some(None), "{keys:?}");
        assert_eq!(tint(hair), Some(Some([0xa0, 0x30, 0x20])), "{keys:?}");

        // The overlay's v2 tunic texture replaces the base's pixelated one
        // and samples smooth; its v1 skirt texture is pixel art.
        let mut garments: Vec<bool> = keys
            .iter()
            .filter_map(|key| match *key {
                CharacterMaterialKey::Garment {
                    texture: Some(_),
                    nearest,
                    ..
                } => Some(nearest),
                _ => None,
            })
            .collect();
        garments.sort();
        assert_eq!(garments, [false, true], "{keys:?}");

        // The skirt draws on the shell's `uv_v1`, as its v1 texture is laid out.
        let resource = bridge.resource(created.mesh.value).unwrap();
        let glb = ::animation_pose::decode_glb(resource.bytes()).unwrap();
        let skirt = glb
            .document
            .meshes()
            .flat_map(|mesh| mesh.primitives())
            .find(|primitive| primitive.material().name() == Some("garment/skirt:long"))
            .expect("the long skirt is drawn");
        let uvs: Vec<f32> = skirt
            .reader(|_| glb.blob.as_deref())
            .read_tex_coords(0)
            .expect("the skirt has uvs")
            .into_f32()
            .flatten()
            .collect();
        assert_eq!(uvs, SKIRT_UV_V1);
    }

    #[test]
    fn an_overlay_after_the_first_body_or_one_the_builder_cannot_read_is_refused() {
        let mut files = content("");
        files.remove("people/overlay/garments/tunic/overlay-tunic.png");
        let mut bridge =
            RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), files);
        let sink = runtime_diagnostics::RuntimeDiagnosticsSink::new(Default::default())
            .expect("diagnostics sink");
        bridge.bind_diagnostics_sink(sink.clone());
        bridge.begin_call();
        let bundle = open(&mut bridge);
        let pack = pack(&mut bridge);

        // A missing texture warns and the overlay goes on; later calls layer
        // again, as a product's second overlay would.
        extend(&mut bridge, bundle, OVERLAY).expect("a missing texture warns");
        assert!(sink
            .snapshot()
            .events
            .iter()
            .any(|event| event.code() == "CSHARP_CHARACTERS_WARNING"
                && event.message().contains("overlay-tunic.png")));
        extend(&mut bridge, bundle, OVERLAY).expect("a later overlay layers on");

        let recipe = recipe(&mut bridge, bundle);
        bridge
            .create_character_body(body(bundle, &recipe, pack))
            .unwrap();
        let late = extend(&mut bridge, bundle, OVERLAY).unwrap_err();
        assert_eq!(late.code(), "CSHARP_CHARACTERS_OVERLAY");
        assert!(late.to_string().contains(OVERLAY), "{late}");

        // Reopened, the bundle takes overlays again; one whose piece has no
        // GLB is refused, as a bundle's would be.
        let mut files = content("");
        files.remove("people/overlay/wardrobe/hat/synth-hat.glb");
        let mut bridge =
            RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), files);
        bridge.begin_call();
        let bundle = open(&mut bridge);
        let broken = extend(&mut bridge, bundle, OVERLAY).unwrap_err();
        assert_eq!(broken.code(), "CSHARP_CHARACTERS_OVERLAY");
        let absent = extend(&mut bridge, bundle, "people/elsewhere/manifest.json").unwrap_err();
        assert_eq!(absent.code(), "CSHARP_RENDER_RESOURCE_UNKNOWN");
        bridge.close_character_bundle(bundle).unwrap();
        let closed = extend(&mut bridge, bundle, OVERLAY).unwrap_err();
        assert_eq!(closed.code(), "CSHARP_CHARACTERS_BUNDLE");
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
        // Another body: the same wardrobe on a darker skin.
        let mut darker = CharacterRecipe::from_bytes(&recipe).unwrap();
        darker
            .params
            .insert("style.skinTone".to_owned(), serde_json::json!("#5a3824"));
        let second = bridge
            .create_character_body(body(bundle, &serde_json::to_vec(&darker).unwrap(), pack))
            .unwrap();
        assert_ne!(first.mesh, second.mesh);

        // Also queue a deferred body with skin texture before closing the bundle
        // to verify it still binds its materials if it finishes after CloseBundle.
        let deferred = bridge
            .create_character_body(NativeCharacterBodyRequest {
                deferred: true,
                skin_texture_size: 32,
                ..body(bundle, &recipe, pack)
            })
            .unwrap();
        assert!(!deferred.ready);

        let shown = appearance(&mut bridge, first.mesh);
        let also = appearance(&mut bridge, second.mesh);
        let pieces = bound(&bridge, shown);
        assert_eq!(pieces.len(), 3, "boots, hair and iris");
        assert_eq!(pieces, bound(&bridge, also));
        let state = &bridge.call.state;
        let textures: Vec<u64> = pieces
            .iter()
            .flat_map(|material| state.material_resources.get(*material).unwrap().clone())
            .collect();
        assert_eq!(
            textures.len(),
            3,
            "one texture per piece and one iris, shared by the bodies"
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

        // CloseBundle succeeds immediately even while bodies & appearances are live!
        bridge
            .close_character_bundle(bundle)
            .expect("CloseBundle must succeed while appearances are live");
        let state = &bridge.call.state;
        assert!(state.character_materials.is_empty());
        assert!(
            pieces.iter().all(|m| state.materials.contains_key(m)),
            "retired materials stay alive while bodies/appearances reference them"
        );
        assert!(
            textures
                .iter()
                .all(|texture| state.render_resources.get(*texture).is_some()),
            "retired piece textures stay alive while bodies/appearances reference them"
        );

        // Creating a NEW appearance on an existing body AFTER CloseBundle still
        // binds the exact same wardrobe/skin materials (never drops to 0).
        let late = appearance(&mut bridge, first.mesh);
        assert_eq!(
            bound(&bridge, late),
            pieces,
            "a new appearance on an existing body keeps its bound materials after CloseBundle"
        );

        // Taking in the deferred body AFTER CloseBundle still binds its skin + piece materials.
        take_in_built(&mut bridge);
        let built_deferred = bridge.read_character_body(deferred.mesh).unwrap();
        assert!(built_deferred.ready);
        let late_deferred = appearance(&mut bridge, deferred.mesh);
        assert_eq!(
            bound(&bridge, late_deferred).len(),
            4,
            "deferred body finishing after CloseBundle still binds skin + boots + hair + iris"
        );

        // Disposing appearances alone keeps retired materials alive for live bodies.
        bridge.destroy_appearance(shown).unwrap();
        bridge.destroy_appearance(also).unwrap();
        bridge.destroy_appearance(late).unwrap();
        bridge.destroy_appearance(late_deferred).unwrap();
        let state = &bridge.call.state;
        assert!(
            pieces.iter().all(|m| state.materials.contains_key(m)),
            "live bodies still hold their default materials"
        );

        // Disposing the bodies cleans up all retired materials and internal textures.
        bridge.destroy_resource(first.mesh).unwrap();
        bridge.destroy_resource(second.mesh).unwrap();
        bridge.destroy_resource(deferred.mesh).unwrap();
        let state = &bridge.call.state;
        assert!(pieces.iter().all(|m| !state.materials.contains_key(m)));
        assert!(textures
            .iter()
            .all(|texture| state.render_resources.get(*texture).is_none()));
        assert!(state.retired_character_materials.is_empty());
    }

    #[test]
    fn parahuman_core_warnings_surface_through_diagnostics_sink() {
        let mut files = content("");
        // Alter schema string so bundle load warns instead of refusing.
        let manifest = String::from_utf8(files["people/parahuman/manifest.json"].to_vec()).unwrap();
        let warned_manifest = manifest.replace("parahuman-data/1", "parahuman-data/99");
        files.insert(
            "people/parahuman/manifest.json".to_owned(),
            warned_manifest.into_bytes().into(),
        );
        let mut bridge =
            RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), files);
        let sink = runtime_diagnostics::RuntimeDiagnosticsSink::new(Default::default())
            .expect("diagnostics sink");
        bridge.bind_diagnostics_sink(sink.clone());
        bridge.begin_call();
        let bundle = open(&mut bridge);
        let pack = pack(&mut bridge);
        let mut r = CharacterRecipe::from_bytes(&recipe(&mut bridge, bundle)).unwrap();
        r.wardrobe
            .insert("hair".to_owned(), "nonexistent-hair".to_owned());
        let _ = bridge
            .create_character_body(body(bundle, &serde_json::to_vec(&r).unwrap(), pack))
            .expect("missing wardrobe piece warns rather than refusing");
        let events = sink.snapshot().events;
        assert!(
            events
                .iter()
                .any(|e| e.code() == "CSHARP_CHARACTERS_WARNING"
                    && e.message().contains("parahuman-data/99")),
            "bundle schema warning must surface through diagnostics sink: {events:?}"
        );
        assert!(
            events
                .iter()
                .any(|e| e.code() == "CSHARP_CHARACTERS_WARNING"
                    && e.message().contains("nonexistent-hair")),
            "missing wardrobe piece warning must surface through diagnostics sink: {events:?}"
        );
    }

    /// The morph weights `call` leaves object 7's node.
    fn weights(call: &RuntimeAppearanceCall) -> Vec<f32> {
        super::super::controls_for_test(call).morph_weights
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
        let weigh = |bridge: &mut RuntimeAppearanceBridge, weights: &[f32], shares: &[f32]| {
            bridge.set_animation_morph_weights(&NativeAnimationMorphWeightsRequest {
                instance,
                weights: weights.as_ptr(),
                weights_len: weights.len(),
                shares: shares.as_ptr(),
                shares_len: shares.len(),
            })
        };
        // glTF weights may be negative or past 1: they pass as given.
        let own = [0.5, 2.0, -1.0, 0.0];
        weigh(&mut bridge, &own, &[0.5]).unwrap();
        // A snapshot cannot carry a NaN, so it is refused and the last
        // weights and shares stand.
        for refused in [f32::NAN, f32::INFINITY] {
            for (weights, shares) in [([0.5, refused], [1.0, 1.0]), ([0.5, 0.5], [1.0, refused])] {
                let error = weigh(&mut bridge, &weights, &shares).unwrap_err();
                assert_eq!(error.code(), "CSHARP_ANIMATION_POSE");
            }
        }
        bridge.settle_call();
        assert_eq!(weights(&bridge.call), own);
        let shares = |bridge: &RuntimeAppearanceBridge| {
            super::super::controls_for_test(&bridge.call).morph_shares
        };
        assert_eq!(shares(&bridge), [0.5]);
        super::super::animation_pose::settle_call_posed(&mut bridge, &mut world, 0.0);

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
        // Calls that advance host time but no world time, as while gameplay
        // time is held.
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
            bridge.settle_call();
            let weights = weights(&bridge.call);
            assert_eq!(weights.len(), 8);
            assert_eq!((weights[smile], weights[furrow]), (0.85, 0.25));
            assert_eq!(shares(&bridge), [1.0; 8], "a portrait takes them whole");
            blinked |= weights[blink] > 0.9;
            mouth.push(weights[open]);
            super::super::animation_pose::settle_call_posed(&mut bridge, &mut world, 0.0);
            if time > 2.0 {
                break;
            }
            time += 0.05;
            host(&mut bridge);
        }
        assert!(blinked, "it blinks within two seconds");
        let (low, high) = mouth
            .iter()
            .fold((1.0f32, 0.0f32), |(l, h), &m| (l.min(m), h.max(m)));
        assert!(
            high - low > 0.3,
            "its mouth moves as it talks: {low}..{high}"
        );

        // Silent and without blinks, it holds its mood and stays still.
        bridge.begin_call();
        bridge
            .set_character_portrait(&NativeCharacterPortraitRequest {
                auto_blink: false,
                ..portrait(0.0)
            })
            .unwrap();
        bridge.settle_call();
        let held = weights(&bridge.call);
        assert_eq!((held[blink], held[open]), (0.0, 0.0));
        super::super::animation_pose::settle_call_posed(&mut bridge, &mut world, 0.0);
        host(&mut bridge);
        bridge.settle_call();
        assert_eq!(weights(&bridge.call), held);
        super::super::animation_pose::settle_call_posed(&mut bridge, &mut world, 0.0);

        // Cleared, the instance's own weights return.
        bridge.begin_call();
        bridge.clear_character_portrait(instance).unwrap();
        bridge.settle_call();
        assert_eq!(weights(&bridge.call), own);
        super::super::animation_pose::settle_call_posed(&mut bridge, &mut world, 0.0);

        // A Low body has no face for a portrait.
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

    /// The joint overrides `call` leaves object 7's node.
    fn overrides(call: &RuntimeAppearanceCall) -> Vec<JointOverride> {
        super::super::controls_for_test(call).overrides
    }

    #[test]
    fn a_body_draws_its_eyes_and_garments_on_shared_materials_and_its_eyes_turn_within_limits() {
        let mut bridge = bridge("");
        let mut world = render_presentation::PresentationWorld::default();
        let bundle = open(&mut bridge);
        let pack = pack(&mut bridge);
        // The generated guard wears the synthetic tunic.
        let recipe = recipe(&mut bridge, bundle);
        assert!(CharacterRecipe::from_bytes(&recipe)
            .unwrap()
            .garment_textures
            .contains_key("top"));
        let low = |recipe: &[u8]| NativeCharacterBodyRequest {
            lod: NativeCharacterLod::Low,
            ..body(bundle, recipe, pack)
        };
        let created = bridge.create_character_body(low(&recipe)).unwrap();
        let mut darker = CharacterRecipe::from_bytes(&recipe).unwrap();
        darker
            .params
            .insert("style.skinTone".to_owned(), serde_json::json!("#5a3824"));
        let darker = serde_json::to_vec(&darker).unwrap();
        let other = bridge.create_character_body(low(&darker)).unwrap();
        assert_ne!(created.mesh, other.mesh);

        // A Low body carries its eyeballs and its rigid tunic: the iris and
        // the tunic draw with the bundle's materials, shared by both bodies.
        let shown = appearance(&mut bridge, created.mesh);
        let also = appearance(&mut bridge, other.mesh);
        let materials = bound(&bridge, shown);
        assert_eq!(materials, bound(&bridge, also));
        let state = &bridge.call.state;
        let kinds: Vec<CharacterMaterialKey> = materials
            .iter()
            .map(|material| {
                *state
                    .character_materials
                    .iter()
                    .find(|(_, made)| *made == material)
                    .expect("a bundle material")
                    .0
            })
            .collect();
        assert!(
            kinds
                .iter()
                .any(|kind| matches!(kind, CharacterMaterialKey::Iris { .. })),
            "{kinds:?}"
        );
        assert!(
            kinds.iter().any(|kind| matches!(
                kind,
                CharacterMaterialKey::Garment {
                    texture: Some(_),
                    armor: false,
                    ..
                }
            )),
            "{kinds:?}"
        );
        let textures: Vec<(TextureEncoding, u32, u32)> = materials
            .iter()
            .flat_map(|material| state.material_resources.get(*material).unwrap().clone())
            .map(|texture| {
                let texture = state
                    .render_resources
                    .get(texture)
                    .unwrap()
                    .texture()
                    .unwrap();
                (
                    texture.payload.as_ref().unwrap().encoding,
                    texture.width,
                    texture.height,
                )
            })
            .collect();
        assert!(
            textures.contains(&(
                TextureEncoding::RawRgba8,
                IRIS_TEXTURE_SIZE,
                IRIS_TEXTURE_SIZE
            )),
            "{textures:?}"
        );
        assert!(
            textures.contains(&(TextureEncoding::PngRgba8, 2, 2)),
            "the tunic's garment texture: {textures:?}"
        );
        assert_eq!(state.character_garment_textures.len(), 1);

        // A gaze turns the two eye joints, as `ReadJoints` lists them, held
        // within the bundle's limits.
        let joints = bridge.read_animation_joints(created.mesh).unwrap();
        // SAFETY: the result borrows bridge storage until the next call.
        let ids: Vec<String> =
            unsafe { std::slice::from_raw_parts(joints.joints, joints.joints_len) }
                .iter()
                .map(|joint| {
                    let id = unsafe { std::slice::from_raw_parts(joint.id.bytes, joint.id.len) };
                    String::from_utf8(id.to_vec()).unwrap()
                })
                .collect();
        let instance = bridge
            .create_animation_instance(NativeAnimationInstanceRequest {
                appearance: shown,
                object_id: 7,
            })
            .unwrap();
        let fact = super::super::tests::appearance_fact(shown);
        unsafe { bridge.stage_snapshot(&fact, 1) }.unwrap();
        let gaze = |yaw_degrees: f32, pitch_degrees: f32| NativeCharacterGazeRequest {
            instance,
            yaw_degrees,
            pitch_degrees,
        };
        let mut look = |bridge: &mut RuntimeAppearanceBridge, yaw_deg: f32| {
            bridge.set_character_gaze(&gaze(yaw_deg, 0.0)).unwrap();
            bridge.settle_call();
            let overrides = overrides(&bridge.call);
            super::super::animation_pose::settle_call_posed(bridge, &mut world, 0.0);
            bridge.begin_call();
            overrides
        };
        let turned = look(&mut bridge, 20.0);
        let eyes: Vec<&str> = turned
            .iter()
            .map(|turn| ids[turn.joint as usize].as_str())
            .collect();
        assert_eq!(eyes, ["mixamorig:LeftEye", "mixamorig:RightEye"]);
        assert!(turned
            .iter()
            .all(|turn| turn.space == PoseSpace::Local && turn.additive && turn.weight == 1.0));
        let limit = look(&mut bridge, 26.0);
        assert_ne!(turned, limit);
        assert_eq!(look(&mut bridge, 90.0), limit, "held at the limit");
        assert_eq!(look(&mut bridge, 0.0), [], "ahead: no turn");
        let refused = bridge.set_character_gaze(&gaze(f32::NAN, 0.0)).unwrap_err();
        assert_eq!(refused.code(), "CSHARP_CHARACTERS_GAZE");

        // Released while its object shows it, the body keeps its gaze.
        let turned = look(&mut bridge, 20.0);
        assert!(!turned.is_empty());
        bridge.destroy_appearance(shown).unwrap();
        bridge.settle_call();
        assert_eq!(overrides(&bridge.call), turned);
    }

    #[test]
    fn a_solved_slot_keeps_its_garment_in_the_body_marked_for_the_renderer() {
        let mut bridge = bridge("");
        let bundle = open(&mut bridge);
        let pack = pack(&mut bridge);
        let mut cloaked = CharacterRecipe::from_bytes(&recipe(&mut bridge, bundle)).unwrap();
        cloaked
            .garment_textures
            .insert("cloak".to_owned(), "synth-cloak".to_owned());
        let cloaked = serde_json::to_vec(&cloaked).unwrap();
        let slots = |slots: &'static str| NativeCharacterBodyRequest {
            solved_slots: utf8(slots),
            ..body(bundle, &cloaked, pack)
        };
        let plain = bridge.create_character_body(slots("")).unwrap();
        let solved = bridge.create_character_body(slots("cloak")).unwrap();
        assert_ne!(solved.mesh, plain.mesh, "they are part of the body's key");
        assert_eq!(solved.soft_garments, 0);
        let bodies = &bridge.characters.bundles[&bundle.value].bodies;
        let warnings: Vec<usize> = bodies.iter().map(|(_, body)| body.warnings.len()).collect();
        assert_eq!(warnings[0], warnings[1]);
        // Trousers the character does not wear.
        bridge.create_character_body(slots("trousers")).unwrap();
        let bodies = &bridge.characters.bundles[&bundle.value].bodies;
        assert!(bodies.back().unwrap().1.warnings[0].contains("solved slot `trousers`"));
    }

    #[test]
    fn a_soft_slot_leaves_its_garment_out_of_the_body_for_soft_bodies() {
        let mut bridge = bridge("");
        let bundle = open(&mut bridge);
        let pack = pack(&mut bridge);
        let mut cloaked = CharacterRecipe::from_bytes(&recipe(&mut bridge, bundle)).unwrap();
        cloaked
            .garment_textures
            .insert("cloak".to_owned(), "synth-cloak".to_owned());
        let cloaked = serde_json::to_vec(&cloaked).unwrap();
        let slots = |slots: &'static str| NativeCharacterBodyRequest {
            soft_slots: utf8(slots),
            ..body(bundle, &cloaked, pack)
        };
        // The garments the body its bundle built last drew.
        let garments = |bridge: &RuntimeAppearanceBridge| {
            let open = &bridge.characters.bundles[&bundle.value];
            open.bodies
                .back()
                .unwrap()
                .1
                .materials
                .iter()
                .filter(|slot| matches!(slot.kind, GlbMaterialKind::Garment { .. }))
                .map(|slot| slot.name.clone())
                .collect::<Vec<_>>()
        };

        // Rigid by default: the cloak is baked into the body.
        let rigid = bridge.create_character_body(slots("")).unwrap();
        assert_eq!(rigid.soft_garments, 0);
        assert!(garments(&bridge).contains(&"garment/cloak".to_owned()));

        // Opted in, the cloak is left out and handed over; the tunic stays.
        let soft = bridge.create_character_body(slots(" cloak ,")).unwrap();
        assert_ne!(
            soft.mesh, rigid.mesh,
            "soft slots are part of the body's key"
        );
        assert_eq!(soft.soft_garments, 1);
        assert_eq!(garments(&bridge), ["garment/tunic"]);
        let joints = bridge.read_animation_joints(soft.mesh).unwrap();
        // SAFETY: the result borrows bridge storage until the next call.
        let ids: Vec<String> =
            unsafe { std::slice::from_raw_parts(joints.joints, joints.joints_len) }
                .iter()
                .map(|joint| {
                    let id = unsafe { std::slice::from_raw_parts(joint.id.bytes, joint.id.len) };
                    String::from_utf8(id.to_vec()).unwrap()
                })
                .collect();
        let read = bridge
            .read_character_soft_garment(&NativeCharacterSoftGarmentRequest {
                body: soft.mesh,
                index: 0,
            })
            .unwrap();
        // SAFETY: the result borrows bridge storage until the next call.
        let (slot, particles, triangles, attachments) = unsafe {
            (
                std::str::from_utf8(std::slice::from_raw_parts(read.slot.bytes, read.slot.len))
                    .unwrap()
                    .to_owned(),
                std::slice::from_raw_parts(read.particles, read.particles_len).to_vec(),
                std::slice::from_raw_parts(read.triangles, read.triangles_len).to_vec(),
                std::slice::from_raw_parts(read.attachments, read.attachments_len).to_vec(),
            )
        };
        assert_eq!(slot, "cloak");
        assert_eq!(particles.len(), 4);
        assert_eq!(triangles.len(), 2);
        assert!(triangles.iter().all(|t| [t.a, t.b, t.c]
            .iter()
            .all(|&i| (i as usize) < particles.len())));
        // The synthetic cloak pins its top edge to the upper spine, its hem
        // to the hips: each attachment names that joint as `ReadJoints` does,
        // offset from it in its frame.
        assert!(!attachments.is_empty());
        for attachment in &attachments {
            let joint = ids[attachment.joint as usize].as_str();
            assert!(
                ["mixamorig:Spine2", "mixamorig:Spine"].contains(&joint),
                "{joint}"
            );
            assert!(particles[attachment.particle as usize].pin_weight > 0.01);
        }

        let past = bridge
            .read_character_soft_garment(&NativeCharacterSoftGarmentRequest {
                body: soft.mesh,
                index: 1,
            })
            .unwrap_err();
        assert_eq!(past.code(), "CSHARP_CHARACTERS_SOFT_GARMENT");

        // The cloak's material is the caller's, drawing the bundle's cloak
        // texture as the rigid body bakes it; the body holds the texture.
        let material = bridge
            .create_character_soft_garment_material(&NativeCharacterSoftGarmentRequest {
                body: soft.mesh,
                index: 0,
            })
            .unwrap();
        let state = &bridge.call.state;
        let held = state.material_resources.0[&material.value].clone();
        assert_eq!(held.len(), 1, "the cloak's texture");
        let texture = *held.first().unwrap();
        assert!(state
            .character_garment_textures
            .values()
            .any(|&shared| shared == texture));
        let baked = state.animated_default_materials[&rigid.mesh.value]
            .iter()
            .any(|&(_, baked)| state.material_resources.0[&baked].contains(&texture));
        assert!(baked, "the rigid body bakes its cloak on the same texture");
        let past = bridge
            .create_character_soft_garment_material(&NativeCharacterSoftGarmentRequest {
                body: soft.mesh,
                index: 1,
            })
            .unwrap_err();
        assert_eq!(past.code(), "CSHARP_CHARACTERS_SOFT_GARMENT");

        // A body made after the bundle closes still has the texture.
        let alive = |bridge: &RuntimeAppearanceBridge| {
            bridge.call.state.render_resources.get(texture).is_some()
        };
        bridge.close_character_bundle(bundle).unwrap();
        bridge.destroy_resource(rigid.mesh).unwrap();
        bridge.destroy_material(material).unwrap();
        assert!(alive(&bridge), "the soft body holds its garment's texture");
        let after = bridge
            .create_character_soft_garment_material(&NativeCharacterSoftGarmentRequest {
                body: soft.mesh,
                index: 0,
            })
            .unwrap();
        bridge.destroy_resource(soft.mesh).unwrap();
        assert!(alive(&bridge), "the caller's material holds it too");
        bridge.destroy_material(after).unwrap();
        // Released with the call that lets go of its last holder.
        bridge.settle_call();
        assert!(
            bridge.call.state.render_resources.get(texture).is_none(),
            "the texture retires with the bundle"
        );
    }

    #[test]
    fn binding_24_joint_body_to_22_joint_pack_warns_only_on_missing_required_joints() {
        // Rename one required joint (`mixamorig:Head`) in a copy of PACK to confirm
        // missing required joints still warn while optional eye joints stay silent.
        let mut pack_missing_head = PACK.to_vec();
        let json_len = u32::from_le_bytes(pack_missing_head[12..16].try_into().unwrap()) as usize;
        let mut doc: serde_json::Value =
            serde_json::from_slice(&pack_missing_head[20..20 + json_len]).unwrap();
        let bin_off = 20 + json_len;
        let bin_len =
            u32::from_le_bytes(pack_missing_head[bin_off..bin_off + 4].try_into().unwrap())
                as usize;
        let bin = pack_missing_head[bin_off + 8..bin_off + 8 + bin_len].to_vec();
        for node in doc["nodes"].as_array_mut().unwrap() {
            if node.get("name").and_then(|v| v.as_str()) == Some("mixamorig:Head") {
                node["name"] = serde_json::json!("mixamorig:HeadRenamed");
            }
        }
        let mut text = serde_json::to_vec(&doc).unwrap();
        while !text.len().is_multiple_of(4) {
            text.push(b' ');
        }
        let total = 12 + 8 + text.len() + 8 + bin.len();
        pack_missing_head.clear();
        pack_missing_head.extend_from_slice(b"glTF");
        pack_missing_head.extend_from_slice(&2u32.to_le_bytes());
        pack_missing_head.extend_from_slice(&(total as u32).to_le_bytes());
        pack_missing_head.extend_from_slice(&(text.len() as u32).to_le_bytes());
        pack_missing_head.extend_from_slice(b"JSON");
        pack_missing_head.extend_from_slice(&text);
        pack_missing_head.extend_from_slice(&(bin.len() as u32).to_le_bytes());
        pack_missing_head.extend_from_slice(b"BIN\0");
        pack_missing_head.extend_from_slice(&bin);

        let mut files = content("");
        files.insert(
            "missing_head.clips.glb".to_owned(),
            crate::ContentBytes::from(pack_missing_head),
        );

        let mut bridge =
            RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), files);
        let sink = runtime_diagnostics::RuntimeDiagnosticsSink::new(Default::default())
            .expect("diagnostics sink");
        bridge.bind_diagnostics_sink(sink.clone());
        bridge.begin_call();

        let bundle = open(&mut bridge);
        let pack_22 = pack(&mut bridge);
        let pack_bad = bridge
            .open_animation_clip_pack(&NativeAnimationClipPackResourceRequest {
                path: utf8("missing_head.clips.glb"),
            })
            .expect("pack missing Head still opens");
        let recipe = recipe(&mut bridge, bundle);
        let created = bridge
            .create_character_body(body(bundle, &recipe, pack_22))
            .expect("body builds");

        // Binding 24-joint body (22 required + 2 optional eyes) to 22-joint pack publishes 0 warnings.
        bridge
            .associate_clip_pack(
                &NativeAnimationClipPackAssociationRequest {
                    primary_mesh: created.mesh,
                    clip_pack: pack_22,
                    producer: utf8("fixture"),
                    license: utf8("CC0-1.0"),
                },
                AnimationClipPackBinding::JointNames,
            )
            .expect("22-joint pack binds");
        let rig_warnings: Vec<_> = sink
            .snapshot()
            .events
            .iter()
            .filter(|e| e.code() == "CSHARP_ANIMATION_CLIP_PACK_RIG")
            .map(|e| e.message().to_owned())
            .collect();
        assert!(
            rig_warnings.is_empty(),
            "optional eye joints must not emit CSHARP_ANIMATION_CLIP_PACK_RIG: {rig_warnings:?}"
        );

        // Binding to a pack missing a required joint (`mixamorig:Head`) still warns naming it,
        // and still excludes the optional eye joints from the missing list.
        bridge
            .associate_clip_pack(
                &NativeAnimationClipPackAssociationRequest {
                    primary_mesh: created.mesh,
                    clip_pack: pack_bad,
                    producer: utf8("fixture"),
                    license: utf8("CC0-1.0"),
                },
                AnimationClipPackBinding::JointNames,
            )
            .expect("pack missing Head still binds");
        let rig_warnings: Vec<_> = sink
            .snapshot()
            .events
            .iter()
            .filter(|e| e.code() == "CSHARP_ANIMATION_CLIP_PACK_RIG")
            .map(|e| e.message().to_owned())
            .collect();
        assert_eq!(rig_warnings.len(), 1, "warnings={rig_warnings:?}");
        assert!(
            rig_warnings[0].contains("mixamorig:Head"),
            "missing required joint should be named: {}",
            rig_warnings[0]
        );
        assert!(
            !rig_warnings[0].contains("LeftEye") && !rig_warnings[0].contains("RightEye"),
            "optional eye joints should not be listed as missing: {}",
            rig_warnings[0]
        );
    }

    #[test]
    fn open_and_extend_bundle_from_separate_rpak_containers_and_build_bundles() {
        use parahuman_core::synthetic::SKIRT_UV_V1;
        use std::fs;

        let dir = tempfile::tempdir().expect("tempdir");
        // 1. Pack the synthetic base bundle under a subdirectory (`art/base/...`)
        //    into one `.rpak` container, and the synthetic overlay at container root
        //    (`manifest.json`...) into a separate `.rpak` container.
        let base_dir = dir.path().join("base-src");
        for (rel, bytes) in parahuman_core::synthetic::bundle_files() {
            let full = base_dir.join("art/base").join(&rel);
            fs::create_dir_all(full.parent().unwrap()).unwrap();
            fs::write(&full, bytes).unwrap();
        }
        let overlay_dir = dir.path().join("overlay-src");
        for (rel, bytes) in parahuman_core::synthetic::overlay_files() {
            let full = overlay_dir.join(&rel);
            fs::create_dir_all(full.parent().unwrap()).unwrap();
            fs::write(&full, bytes).unwrap();
        }
        let base_pak = dir.path().join("base.rpak");
        let overlay_pak = dir.path().join("overlay.rpak");

        // Loose product content carries ONLY the clip pack — no parahuman files at all!
        let mut loose = BTreeMap::new();
        loose.insert("mage.clips.glb".to_owned(), crate::ContentBytes::from(PACK));
        let mut content_bridge = crate::content::RuntimeContentBridge::new(loose.clone());
        let content_api = crate::content::api(&mut content_bridge);

        let pack_pak = |src: &std::path::Path, out: &std::path::Path| {
            let mut receipt: NativeOperationErrorReceipt = unsafe { std::mem::zeroed() };
            let status = unsafe {
                (content_api.pack_container)(
                    content_api.context,
                    &NativeContentContainerPackRequest {
                        directory: utf8(src.to_str().unwrap()),
                        output: utf8(out.to_str().unwrap()),
                        compress: true,
                    },
                    &mut receipt,
                )
            };
            assert_eq!(status, ABI_OK, "pack_container({}) failed", out.display());
        };
        pack_pak(&base_dir, &base_pak);
        pack_pak(&overlay_dir, &overlay_pak);

        let mut bridge =
            RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), loose);
        bridge.bind_content(&content_bridge);
        bridge.begin_call();
        let characters_api = api(&mut bridge);

        let open_pak = |path: &std::path::Path| -> NativeContentBundleHandle {
            let path = path.to_str().unwrap();
            let mut handle = NativeContentBundleHandle::default();
            let mut receipt: NativeOperationErrorReceipt = unsafe { std::mem::zeroed() };
            let status = unsafe {
                (content_api.open_container)(
                    content_api.context,
                    &NativeContentContainerOpenRequest { path: utf8(path) },
                    &mut handle,
                    &mut receipt,
                )
            };
            assert_eq!(status, ABI_OK, "open_container({path}) failed");
            handle
        };
        let open_ref =
            |pak: NativeContentBundleHandle, rel: &str| -> NativeContentReferenceHandle {
                let mut handle = NativeContentReferenceHandle::default();
                let mut receipt: NativeOperationErrorReceipt = unsafe { std::mem::zeroed() };
                let status = unsafe {
                    (content_api.open_bundle_reference)(
                        content_api.context,
                        &NativeContentBundleReferenceRequest {
                            bundle: pak,
                            path: utf8(rel),
                        },
                        &mut handle,
                        &mut receipt,
                    )
                };
                assert_eq!(status, ABI_OK, "open_bundle_reference({rel}) failed");
                handle
            };

        let base_bundle = open_pak(&base_pak);
        let overlay_bundle = open_pak(&overlay_pak);
        let base_ref = open_ref(base_bundle, "art/base/manifest.json");
        let overlay_ref = open_ref(overlay_bundle, "manifest.json");

        // Open base bundle from `.rpak` container and extend from separate overlay `.rpak`.
        let mut chars_handle = NativeCharacterBundleHandle::default();
        let mut receipt: NativeOperationErrorReceipt = unsafe { std::mem::zeroed() };
        let status = unsafe {
            (characters_api.open_bundle_from_content)(
                characters_api.context,
                &NativeCharacterBundleFromContentRequest { manifest: base_ref },
                &mut chars_handle,
                &mut receipt,
            )
        };
        assert_eq!(status, ABI_OK, "open_bundle_from_content failed");

        let status = unsafe {
            (characters_api.extend_bundle_from_content)(
                characters_api.context,
                &NativeCharacterBundleOverlayFromContentRequest {
                    bundle: chars_handle,
                    manifest: overlay_ref,
                },
                &mut receipt,
            )
        };
        assert_eq!(status, ABI_OK, "extend_bundle_from_content failed");

        // Closing the ContentReferences and ContentBundles immediately leaves the
        // loaded CharacterBundleHandle completely self-contained.
        unsafe {
            assert_eq!(
                (content_api.destroy_reference)(
                    content_api.context,
                    base_ref,
                    std::ptr::null_mut()
                ),
                ABI_OK
            );
            assert_eq!(
                (content_api.destroy_reference)(
                    content_api.context,
                    overlay_ref,
                    std::ptr::null_mut()
                ),
                ABI_OK
            );
            assert_eq!(
                (content_api.destroy_bundle)(
                    content_api.context,
                    base_bundle,
                    std::ptr::null_mut()
                ),
                ABI_OK
            );
            assert_eq!(
                (content_api.destroy_bundle)(
                    content_api.context,
                    overlay_bundle,
                    std::ptr::null_mut()
                ),
                ABI_OK
            );
        }

        // Stale ContentReference is refused with CSHARP_RENDER_CONTENT_REFERENCE.
        assert_eq!(
            bridge
                .open_character_bundle_from_content(NativeCharacterBundleFromContentRequest {
                    manifest: base_ref,
                })
                .unwrap_err()
                .code(),
            "CSHARP_RENDER_CONTENT_REFERENCE"
        );
        assert_eq!(
            bridge
                .extend_character_bundle_from_content(
                    &NativeCharacterBundleOverlayFromContentRequest {
                        bundle: chars_handle,
                        manifest: overlay_ref,
                    }
                )
                .unwrap_err()
                .code(),
            "CSHARP_RENDER_CONTENT_REFERENCE"
        );

        // Build a body using the overlay's `synth-hat` (`tuck-crown`), tintable hair,
        // v2 tunic, v1 `skirt:long`, and overlay iris.
        let pack = pack(&mut bridge);
        let recipe = br##"{
            "schema": "parahuman/1",
            "params": {
                "outfit.top": "tunic",
                "outfit.bottom": "long-skirt",
                "style.hairColor": "#b87333"
            },
            "wardrobe": { "hat": "synth-hat", "hair": "box" },
            "garmentTextures": { "top": "synth-tunic", "bottom": "synth-skirt" }
        }"##;
        let created = bridge
            .create_character_body(body(chars_handle, recipe, pack))
            .expect("body builds from container bundle + container overlay");
        let resource = bridge.resource(created.mesh.value).unwrap();
        let glb = ::animation_pose::decode_glb(resource.bytes()).unwrap();
        let names: Vec<_> = glb
            .document
            .materials()
            .filter_map(|m| m.name().map(str::to_owned))
            .collect();
        assert!(
            names.iter().any(|n| n == "hat/synth-hat"),
            "overlay hat missing: {names:?}"
        );
        assert!(
            names.iter().any(|n| n == "garment/skirt:long"),
            "overlay skirt missing: {names:?}"
        );
        // Verify skirt:long picked the v1 UV set declared by the overlay texture.
        let skirt_uv = glb
            .document
            .meshes()
            .flat_map(|m| m.primitives())
            .find(|p| p.material().name() == Some("garment/skirt:long"))
            .expect("skirt primitive")
            .reader(|_| glb.blob.as_deref())
            .read_tex_coords(0)
            .expect("skirt UVs")
            .into_f32()
            .flatten()
            .collect::<Vec<_>>();
        assert_eq!(skirt_uv, SKIRT_UV_V1);

        // Extending after the first body is refused with CSHARP_CHARACTERS_OVERLAY,
        // and extending an unknown bundle is refused with CSHARP_CHARACTERS_BUNDLE.
        let overlay_bundle_2 = open_pak(&overlay_pak);
        let overlay_ref_2 = open_ref(overlay_bundle_2, "manifest.json");
        assert_eq!(
            bridge
                .extend_character_bundle_from_content(
                    &NativeCharacterBundleOverlayFromContentRequest {
                        bundle: chars_handle,
                        manifest: overlay_ref_2,
                    }
                )
                .unwrap_err()
                .code(),
            "CSHARP_CHARACTERS_OVERLAY"
        );
        assert_eq!(
            bridge
                .extend_character_bundle_from_content(
                    &NativeCharacterBundleOverlayFromContentRequest {
                        bundle: NativeCharacterBundleHandle { value: 99_999 },
                        manifest: overlay_ref_2,
                    }
                )
                .unwrap_err()
                .code(),
            "CSHARP_CHARACTERS_BUNDLE"
        );
    }
}
