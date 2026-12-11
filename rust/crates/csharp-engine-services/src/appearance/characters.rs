//! Parahuman characters (`parahuman`): the `Characters` service.
//!
//! A bundle is read once from product content and shared by every body built
//! from it. A body is assembled from its recipe, fitted to the rest of the
//! clip pack it names, written as a skinned GLB and admitted as an animated
//! mesh, the one form every reading of the scene decodes. The Engine wrote
//! the GLB, so it is named by its bundle and key rather than hashed, and
//! only decoded, not checked as product content is. Composited skin textures are kept by
//! their compositor inputs, so a crowd drawn from a small catalog composites
//! each texture once, and a bundle keeps the bodies it built last.
//!
//! A deferred body builds on a worker. Its mesh handle is reserved at once
//! and refused until a later call takes the built body in; its creating
//! call's preparation batch completes once the renderer has prepared it.
//!
//! A body's wardrobe is part of its GLB, each piece's material carrying its
//! factors alone. The bundle owns one Engine material per worn piece, with
//! the piece's texture, which the body's appearances take in those slots: a
//! crowd shares each piece's texture rather than carrying a copy per body.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};

use parahuman::{
    face_compose::encode_png_rgba, fit_rest, skin_texture_key, worn_material_pieces,
    write_body_glb, AssembleOptions, BodySurface, CharacterRecipe, Gender, Lod, NpcArchetype,
    ParahumanBundle, PortraitAnimController, PortraitMood, TargetJoint, WardrobePiece,
    EXPRESSION_NAMES,
};

use super::*;

/// How many composited skin textures a bundle keeps.
const KEPT_SKIN_TEXTURES: usize = 64;

/// How many built bodies a bundle keeps: creating one of them again (a
/// respawn, a level of detail swapped back) takes it as it is.
const KEPT_BODIES: usize = 16;

/// How far a clip rig's frames above its root joint, or its joints' scale,
/// may be from identity for a body to fit it.
const RIG_FRAME_TOLERANCE: f32 = 1e-3;

/// The bundles the product opened, by handle, and the bodies building off
/// the update.
#[derive(Default)]
pub(crate) struct CharacterLibrary {
    bundles: BTreeMap<u64, OpenBundle>,
    next: u64,
    builds: Vec<BodyBuild>,
    /// Bodies taken in, by their creating call's preparation batch and the
    /// batch their mesh was defined with, until the renderer has prepared
    /// that one.
    settling: Vec<(u64, u64)>,
    failed_builds: u64,
}

/// A deferred body building on a worker for its reserved mesh.
struct BodyBuild {
    bundle: u64,
    mesh: u64,
    /// The creating call's preparation batch.
    batch: u64,
    key: BodyKey,
    worker: std::thread::JoinHandle<Result<BuiltBody, CsharpEngineServicesError>>,
}

struct OpenBundle {
    bundle: Arc<ParahumanBundle>,
    /// Composited skin PNGs by `skin_texture_key`, oldest first; shared with
    /// the builds running off the call.
    skin_textures: Arc<SkinTextures>,
    /// Bodies built from it, by what they were built from, oldest first.
    bodies: VecDeque<(BodyKey, BuiltBody)>,
    /// Each worn piece's texture as an 8-bit RGBA PNG, `None` for a piece
    /// without one the bundle decodes; shared with the builds.
    piece_pngs: PiecePngs,
}

/// The skin textures a bundle composed last, by the key of what they show.
type SkinTextures = Mutex<VecDeque<(u64, Arc<[u8]>)>>;
type PiecePngs = Arc<Mutex<BTreeMap<usize, Option<Arc<[u8]>>>>>;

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
    /// The identity of a body built from the bundle open as `bundle` with
    /// this key, as the 64 lowercase hexadecimal digits a resource identity
    /// takes: the key, compressed.
    fn identity(&self, bundle: u64) -> String {
        use sha2::{Digest, Sha256};
        let mut hash = Sha256::new();
        hash.update(b"parahuman-body/1");
        hash.update(bundle.to_le_bytes());
        hash.update(self.recipe.to_le_bytes());
        hash.update([self.lod as u8, u8::from(self.nearest)]);
        hash.update(self.skin_texture_size.to_le_bytes());
        hash.update(self.rest.as_bytes());
        hash.finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }
}

/// Everything a body is built from, owned, so it builds off the call.
struct BodyOrder {
    /// The body's identity ([`BodyKey::identity`]).
    identity: String,
    bundle: Arc<ParahumanBundle>,
    skin_textures: Arc<SkinTextures>,
    piece_pngs: PiecePngs,
    recipe: CharacterRecipe,
    lod: Lod,
    /// The clip pack's body, whose rest the body is fitted to.
    rest: crate::ContentBytes,
    skin_texture_size: u32,
    nearest: bool,
}

/// A body built and imported, not yet admitted to a call.
#[derive(Clone)]
struct BuiltBody {
    resource: CsharpRenderResource,
    /// The bundle's piece behind each of the GLB's materials `1 + i`.
    pieces: Vec<usize>,
    height: f32,
    hips_scale: f32,
    recipe_key: u64,
}

/// A skin texture as a PNG, kept or composited.
fn skin_texture(
    bundle: &ParahumanBundle,
    kept: &SkinTextures,
    recipe: &CharacterRecipe,
    size: u32,
) -> Result<Arc<[u8]>, CsharpEngineServicesError> {
    let key = skin_texture_key(recipe, size);
    let lock = || kept.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((_, png)) = lock().iter().find(|(kept, _)| *kept == key) {
        return Ok(Arc::clone(png));
    }
    let texture = bundle
        .compose_skin(recipe, size)
        .map_err(|error| character_error("CSHARP_CHARACTERS_SKIN", error.to_string()))?;
    let png: Arc<[u8]> = encode_png_rgba(texture.width, texture.height, &texture.rgba).into();
    let mut kept = lock();
    if kept.len() == KEPT_SKIN_TEXTURES {
        kept.pop_front();
    }
    kept.push_back((key, Arc::clone(&png)));
    Ok(png)
}

/// A worn piece's texture as an 8-bit RGBA PNG, kept or made.
fn piece_png(bundle: &ParahumanBundle, kept: &PiecePngs, index: usize) -> Option<Arc<[u8]>> {
    let lock = || kept.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(png) = lock().get(&index) {
        return png.clone();
    }
    let png: Option<Arc<[u8]>> = bundle.wardrobe_pieces[index]
        .material
        .texture
        .as_ref()
        .and_then(|image| rgba_png(&image.bytes))
        .map(Into::into);
    lock().insert(index, png.clone());
    png
}

/// Builds and imports a body, on whichever thread creates it.
fn build_body(order: &BodyOrder) -> Result<BuiltBody, CsharpEngineServicesError> {
    #[cfg(test)]
    crate::appearance::CHARACTER_BODY_BUILDS.with(|count| count.set(count.get() + 1));
    let skin = match order.skin_texture_size {
        0 => None,
        size => Some(skin_texture(
            &order.bundle,
            &order.skin_textures,
            &order.recipe,
            size,
        )?),
    };
    let mut character = order
        .bundle
        .assemble(
            &order.recipe,
            AssembleOptions {
                lod: order.lod,
                // Faces draw close up; a Low body's face is a few
                // triangles.
                build_expressions: order.lod == Lod::Medium,
                compose_skin_size: None,
            },
        )
        .map_err(|error| character_error("CSHARP_CHARACTERS_BODY", error.to_string()))?;
    let (target, pack_hips) = clip_rig_rest(&order.rest)?;
    let rig = fit_rest(&mut character.body, &character.skinning, &target)
        .map_err(|error| character_error("CSHARP_CHARACTERS_REST", error.to_string()))?;
    rig.repose_worn(&mut character.wardrobe);
    let face = character
        .expressions
        .take()
        .map(|expressions| rig.fit_face(expressions, &character.skinning))
        .transpose()
        .map_err(|error| character_error("CSHARP_CHARACTERS_REST", error.to_string()))?;
    let surface = match &skin {
        Some(png) => BodySurface::Texture {
            png,
            nearest: order.nearest,
        },
        None => BodySurface::Color(linear_color(
            order.recipe.param_str("style.skinTone", "#d8a584"),
        )),
    };
    let glb = write_body_glb(
        &character.body,
        &character.skinning,
        &rig,
        surface,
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
    // The Engine wrote it: named by what it was made from, not hashed or
    // checked as product content is.
    let resource = CsharpRenderResource::admit_engine_animated_mesh(
        format!("content/{path}"),
        crate::ContentBytes::from(glb),
        &order.identity,
    )?;
    // The pieces' textures, for the bundle's materials of them.
    let pieces = worn_material_pieces(&character.wardrobe);
    for &piece in &pieces {
        piece_png(&order.bundle, &order.piece_pngs, piece);
    }
    let landmarks = &character.landmarks;
    Ok(BuiltBody {
        resource,
        pieces,
        height: landmarks.bounds_max[1] - landmarks.bounds_min[1],
        hips_scale: rig.root_height() / pack_hips,
        recipe_key: character.recipe_hash,
    })
}

/// `png` as an 8-bit RGBA PNG: as it is when it is one, else decoded and
/// encoded again. `None` when it is not a PNG the bundle decodes.
fn rgba_png(png: &[u8]) -> Option<Vec<u8>> {
    // IHDR's bit depth, colour type, compression, filter and interlace.
    if png.get(24..29) == Some(&[8, 6, 0, 0, 0]) {
        return Some(png.to_vec());
    }
    let (width, height, rgba) = parahuman::face_compose::decode_png_rgba("piece", png).ok()?;
    Some(encode_png_rgba(width, height, &rgba))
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
                piece_pngs: Default::default(),
                skin_textures: Default::default(),
                bodies: VecDeque::new(),
            },
        );
        Ok(NativeCharacterBundleHandle { value: handle })
    }

    /// Closes a bundle and disposes its piece materials, once no appearance
    /// wears them. Bodies built from it stay; appearances created after it
    /// closes draw their pieces in their GLB materials' factors alone.
    fn close_character_bundle(
        &mut self,
        bundle: NativeCharacterBundleHandle,
    ) -> Result<(), CsharpEngineServicesError> {
        self.character_bundle(bundle)?;
        let pieces = (bundle.value, 0)..=(bundle.value, usize::MAX);
        let materials: Vec<u64> = {
            let state = &self.staged_ref()?.state;
            let materials: Vec<u64> = state
                .character_piece_materials
                .range(pieces.clone())
                .map(|(_, &material)| material)
                .collect();
            if materials
                .iter()
                .any(|material| state.material_appearances.contains_key(material))
            {
                return Err(character_error(
                    "CSHARP_CHARACTERS_BUNDLE_IN_USE",
                    "dispose the appearances wearing this bundle's wardrobe pieces before closing it",
                ));
            }
            materials
        };
        for material in materials {
            self.destroy_material(NativeMaterialHandle { value: material })?;
        }
        let staged = self.staged_mut()?;
        let state = &mut staged.state;
        state
            .character_piece_materials
            .retain(|key, _| !pieces.contains(key));
        release_unowned_internal_resources(state);
        staged.reconcile_resources = true;
        self.characters.bundles.remove(&bundle.value);
        Ok(())
    }

    /// The Engine material `bundle` draws its wardrobe piece `index` with,
    /// made on first use: the piece's texture, staged as an internal
    /// resource the material holds, and its factors.
    fn piece_material(
        &mut self,
        bundle: u64,
        index: usize,
        piece: &WardrobePiece,
    ) -> Result<u64, CsharpEngineServicesError> {
        if let Some(&material) = self
            .staged_ref()?
            .state
            .character_piece_materials
            .get(&(bundle, index))
        {
            return Ok(material);
        }
        let surface = &piece.material;
        // Engine textures are 8-bit RGBA PNGs; a piece's image is turned into
        // one once per bundle.
        let png = self
            .characters
            .bundles
            .get(&bundle)
            .and_then(|open| piece_png(&open.bundle, &open.piece_pngs, index));
        let texture = match surface.texture.as_ref().zip(png) {
            Some((image, png)) => {
                let path = format!(
                    "parahuman/bundle-{bundle}/wardrobe/{}/{}.png",
                    piece.slot, piece.id
                );
                let bytes = crate::ContentBytes::from(png);
                let content = crate::content::RetainedContent {
                    path: path.clone(),
                    identity: Default::default(),
                    bytes: bytes.clone(),
                    transient: true,
                    files: crate::content::ContentFiles::snapshot(BTreeMap::from([(path, bytes)])),
                };
                let filter = if image.nearest {
                    NativeTextureFilter::NearestMipmapped
                } else {
                    NativeTextureFilter::Linear
                };
                let resource = self.imports.file(
                    content,
                    filter,
                    NativeTextureWrap::Repeat,
                    NativeTextureColorSpace::Srgb,
                    &[],
                )?;
                self.staged_mut()?.state.render_resources.stage(resource)?
            }
            None => 0,
        };
        let [r, g, b, a] = surface.base_color;
        let white = NativeColor {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
        };
        let built = self.build_material(NativeMaterialRequest {
            color: NativeColor { r, g, b, a },
            texture: NativeRenderResourceReference { value: texture },
            roughness: surface.roughness,
            texture_tint: white,
            emission_color: NativeVec3::default(),
            emission_intensity: 0.0,
            double_sided: surface.double_sided,
            alpha_mode: NativeMaterialAlphaMode::Opaque,
            alpha_cutoff: 0.5,
            metalness: surface.metallic,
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
        })?;
        let material = self.install_material(built).value;
        self.staged_mut()?
            .state
            .character_piece_materials
            .insert((bundle, index), material);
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

    /// The body of `pack`, an admitted clip pack, and its identity.
    fn clip_pack(
        &self,
        pack: NativeRenderResourceHandle,
    ) -> Result<(crate::ContentBytes, String), CsharpEngineServicesError> {
        let resource = self.resource(pack.value)?;
        if resource.kind() != CsharpRenderResourceKind::AnimationClipPack {
            return Err(character_error(
                "CSHARP_CHARACTERS_REST",
                "a body is fitted to an admitted animation clip pack",
            ));
        }
        Ok((resource.shared_bytes(), resource.content_hash().to_owned()))
    }
}

/// The rest of a clip pack's Mixamo joints, in the frames its clips set
/// them in, and its `mixamorig:Hips` rest height.
fn clip_rig_rest(pack: &[u8]) -> Result<(Vec<TargetJoint>, f32), CsharpEngineServicesError> {
    let rig = ::animation_pose::Rig::decode(pack)
        .map_err(|error| character_error("CSHARP_CHARACTERS_REST", error))?;
    let (joints, above) = rig.rest_joints();
    let identity_rotation = |q: [f32; 4]| (q[3].abs() - 1.0).abs() < RIG_FRAME_TOLERANCE;
    let unit_scale = |s: [f32; 3]| s.iter().all(|v| (v - 1.0).abs() < RIG_FRAME_TOLERANCE);
    if !identity_rotation(above.rotation) || !unit_scale(above.scale) {
        return Err(character_error(
            "CSHARP_CHARACTERS_REST",
            "the clip pack's skeleton hangs from a turned or scaled frame; a body fits a rig whose root joint is in model space",
        ));
    }
    if let Some(scaled) = joints.iter().find(|joint| !unit_scale(joint.scale)) {
        return Err(character_error(
            "CSHARP_CHARACTERS_REST",
            format!("the clip pack's joint `{}` is scaled at rest", scaled.name),
        ));
    }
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
        let (rest, rest_identity) = self.clip_pack(request.rest_from)?;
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
            piece_pngs: Arc::clone(&open.piece_pngs),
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

    /// Reserves the body's mesh and builds it on a worker, with this call's
    /// preparation batch; a body of the same identity already open or
    /// building is that one.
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
        let worker = std::thread::Builder::new()
            .name("rusty-character-body".to_owned())
            .spawn(move || {
                crate::worker_priority::below_normal();
                build_body(&order)
            });
        let worker = match worker {
            Ok(worker) => worker,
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
        };
        let recipe_key = key.recipe;
        self.characters.builds.push(BodyBuild {
            bundle: bundle.value,
            mesh,
            batch,
            key,
            worker,
        });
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
        if self.characters.builds.is_empty() || self.staged.is_none() {
            return;
        }
        let (finished, building): (Vec<_>, Vec<_>) = std::mem::take(&mut self.characters.builds)
            .into_iter()
            .partition(|build| build.worker.is_finished());
        self.characters.builds = building;
        for build in finished {
            let built = build.worker.join().unwrap_or_else(|_| {
                Err(character_error(
                    "CSHARP_CHARACTERS_BODY",
                    "the worker building the body panicked",
                ))
            });
            let filled = built.and_then(|body| {
                self.keep_body(build.bundle, build.key, &body);
                self.fill_body(build.bundle, build.mesh, body)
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
                        call.state.render_resources.fail(build.mesh, error);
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
            .builds
            .iter()
            .map(|build| build.batch)
            .chain(settling)
            .min();
        (oldest, library.builds.len() as u32, library.failed_builds)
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
                .builds
                .iter()
                .find(|build| build.mesh == mesh.value)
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

    /// Admits a built body to the call, its worn pieces drawing with the
    /// bundle's materials.
    fn admit_body(
        &mut self,
        bundle: NativeCharacterBundleHandle,
        body: BuiltBody,
        deferred: bool,
    ) -> Result<NativeCharacterBody, CsharpEngineServicesError> {
        let mesh = self.admit_imported_animated_mesh(body.resource.clone(), deferred)?;
        self.bind_body(bundle.value, mesh, &body)
    }

    /// A body's mesh drawing its worn pieces with the bundle's materials,
    /// when the bundle is still open, and readable as a body.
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
        // The GLB's material `1 + i` is piece `pieces[i]`; the admitted
        // asset says which embedded slot each GLB material became.
        let mut defaults = Vec::with_capacity(body.pieces.len());
        for (i, &piece) in body.pieces.iter().enumerate() {
            let material = self.piece_material(bundle, piece, &wardrobe.wardrobe_pieces[piece])?;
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
            parahuman::synthetic::bundle_files()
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

    /// Waits for the bodies building and takes them in with the next call.
    fn take_in_built(bridge: &mut RuntimeAppearanceBridge) {
        while !bridge
            .characters
            .builds
            .iter()
            .all(|build| build.worker.is_finished())
        {
            std::thread::yield_now();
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

        // Two owners, both released.
        bridge.destroy_appearance(shown).expect("disposed");
        bridge.destroy_resource(building.mesh).expect("one");
        bridge.destroy_resource(building.mesh).expect("the other");
        assert!(bridge.read_character_body(building.mesh).is_err());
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
    fn bodies_share_their_bundles_piece_materials_until_it_closes() {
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

        let refused = bridge.close_character_bundle(bundle).unwrap_err();
        assert_eq!(refused.code(), "CSHARP_CHARACTERS_BUNDLE_IN_USE");
        bridge.destroy_appearance(shown).unwrap();
        bridge.destroy_appearance(also).unwrap();
        bridge.close_character_bundle(bundle).unwrap();
        let state = &bridge.staged_ref().unwrap().state;
        assert!(pieces.iter().all(|m| !state.materials.contains_key(m)));
        assert!(textures
            .iter()
            .all(|texture| state.render_resources.get(*texture).is_none()));
        assert!(state.character_piece_materials.is_empty());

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
        // glTF weights may be negative or past 1: they pass as given.
        let own = [0.5, 2.0, -1.0, 0.0];
        weigh(&mut bridge, &own).unwrap();
        // A snapshot cannot carry a NaN, so it is refused and the last
        // weights stand.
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
            let call = bridge.take_staged_call();
            // A call that changes nothing sends nothing.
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

        // Silent and without blinks, it holds its mood and is not sent again.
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

        // Cleared, the instance's own weights return.
        bridge.begin_call();
        bridge.clear_character_portrait(instance).unwrap();
        let call = bridge.take_staged_call();
        assert_eq!(sent_weights(&call), Some(own.to_vec()));
        super::super::animation_pose::settle_call_posed(&mut bridge, call, &mut world, 0.0);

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
}
