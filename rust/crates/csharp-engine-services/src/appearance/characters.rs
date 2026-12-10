//! Parahuman characters (`parahuman`): the `Characters` service.
//!
//! A bundle is read once from product content and shared by every body built
//! from it. A body is assembled from its recipe, fitted to the rest of the
//! clip pack it names, written as a skinned GLB and admitted as an animated
//! mesh, the one form every reading of the scene decodes. Composited skin
//! textures are kept by their compositor inputs, so a crowd drawn from a
//! small catalog composites each texture once.
//!
//! A body's wardrobe is part of its GLB, each piece's material carrying its
//! factors alone. The bundle owns one Engine material per worn piece, with
//! the piece's texture, which the body's appearances take in those slots: a
//! crowd shares each piece's texture rather than carrying a copy per body.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

use parahuman::{
    face_compose::encode_png_rgba, fit_rest, skin_texture_key, worn_material_pieces,
    write_body_glb, AssembleOptions, BodySurface, CharacterRecipe, Gender, Lod, NpcArchetype,
    ParahumanBundle, TargetJoint, WardrobePiece,
};

use super::*;

/// How many composited skin textures a bundle keeps.
const KEPT_SKIN_TEXTURES: usize = 64;

/// How far a clip rig's frames above its root joint, or its joints' scale,
/// may be from identity for a body to fit it.
const RIG_FRAME_TOLERANCE: f32 = 1e-3;

/// The bundles the product opened, by handle.
#[derive(Default)]
pub(crate) struct CharacterLibrary {
    bundles: BTreeMap<u64, OpenBundle>,
    next: u64,
}

struct OpenBundle {
    bundle: Arc<ParahumanBundle>,
    /// Composited skin PNGs by `skin_texture_key`, oldest first.
    skin_textures: VecDeque<(u64, Arc<[u8]>)>,
}

impl OpenBundle {
    fn skin_texture(
        &mut self,
        recipe: &CharacterRecipe,
        size: u32,
    ) -> Result<Arc<[u8]>, CsharpEngineServicesError> {
        let key = skin_texture_key(recipe, size);
        if let Some((_, png)) = self.skin_textures.iter().find(|(kept, _)| *kept == key) {
            return Ok(Arc::clone(png));
        }
        let texture = self
            .bundle
            .compose_skin(recipe, size)
            .map_err(|error| character_error("CSHARP_CHARACTERS_SKIN", error.to_string()))?;
        let png: Arc<[u8]> = encode_png_rgba(texture.width, texture.height, &texture.rgba).into();
        if self.skin_textures.len() == KEPT_SKIN_TEXTURES {
            self.skin_textures.pop_front();
        }
        self.skin_textures.push_back((key, Arc::clone(&png)));
        Ok(png)
    }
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
                skin_textures: VecDeque::new(),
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
        let texture = match surface.texture.as_ref().and_then(|image| {
            let png = rgba_png(&image.bytes)?;
            Some((image, png))
        }) {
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

    /// The rest of `pack`'s Mixamo joints, in the frames its clips set them
    /// in, and its `mixamorig:Hips` rest height.
    fn clip_rig_rest(
        &self,
        pack: NativeRenderResourceHandle,
    ) -> Result<(Vec<TargetJoint>, f32), CsharpEngineServicesError> {
        let resource = self.resource(pack.value)?;
        if resource.kind() != CsharpRenderResourceKind::AnimationClipPack {
            return Err(character_error(
                "CSHARP_CHARACTERS_REST",
                "a body is fitted to an admitted animation clip pack",
            ));
        }
        let rig = ::animation_pose::Rig::decode(resource.bytes())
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
        let (target, pack_hips) = self.clip_rig_rest(request.rest_from)?;
        let lod = match request.lod {
            NativeCharacterLod::Low => Lod::Low,
            NativeCharacterLod::Medium => Lod::Medium,
        };
        let open = self.character_bundle(request.bundle)?;
        let bundle = Arc::clone(&open.bundle);
        let skin = match request.skin_texture_size {
            0 => None,
            size => Some(open.skin_texture(&recipe, size)?),
        };
        let mut character = bundle
            .assemble(
                &recipe,
                AssembleOptions {
                    lod,
                    build_expressions: false,
                    compose_skin_size: None,
                },
            )
            .map_err(|error| character_error("CSHARP_CHARACTERS_BODY", error.to_string()))?;
        let rig = fit_rest(&mut character.body, &character.skinning, &target)
            .map_err(|error| character_error("CSHARP_CHARACTERS_REST", error.to_string()))?;
        rig.repose_worn(&mut character.wardrobe);
        let surface = match &skin {
            Some(png) => BodySurface::Texture {
                png,
                nearest: request.nearest,
            },
            None => BodySurface::Color(linear_color(recipe.param_str("style.skinTone", "#d8a584"))),
        };
        let glb = write_body_glb(
            &character.body,
            &character.skinning,
            &rig,
            surface,
            &character.wardrobe,
            &bundle.wardrobe_pieces,
            false,
        );
        let path = format!(
            "parahuman/bodies/{:016x}-{}.glb",
            character.recipe_hash,
            match lod {
                Lod::Low => "low",
                Lod::Medium => "medium",
            }
        );
        let bytes = crate::ContentBytes::from(glb);
        let content = crate::content::RetainedContent {
            path: path.clone(),
            identity: Default::default(),
            bytes: bytes.clone(),
            transient: true,
            files: crate::content::ContentFiles::snapshot(BTreeMap::from([(path, bytes)])),
        };
        let mesh = self.admit_animated_mesh(content)?;
        // The GLB's material `1 + i` is piece `pieces[i]`; the admitted
        // asset says which embedded slot each GLB material became.
        let pieces = worn_material_pieces(&character.wardrobe);
        let mut defaults = Vec::with_capacity(pieces.len());
        for (i, &piece) in pieces.iter().enumerate() {
            let material =
                self.piece_material(request.bundle.value, piece, &bundle.wardrobe_pieces[piece])?;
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
        let landmarks = &character.landmarks;
        Ok(NativeCharacterBody {
            mesh,
            height: landmarks.bounds_max[1] - landmarks.bounds_min[1],
            hips_scale: rig.root_height() / pack_hips,
            recipe_key: character.recipe_hash,
        })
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

pub(crate) fn api(bridge: &mut RuntimeAppearanceBridge) -> NativeCharactersApi {
    NativeCharactersApi {
        context: (bridge as *mut RuntimeAppearanceBridge).cast(),
        open_bundle,
        close_bundle,
        generate_recipe,
        create_body,
    }
}

#[cfg(test)]
mod tests {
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

    fn bridge(skip: &str) -> RuntimeAppearanceBridge {
        let mut content: BTreeMap<String, crate::ContentBytes> =
            parahuman::synthetic::bundle_files()
                .into_iter()
                .filter(|(path, _)| path != skip)
                .map(|(path, bytes)| (format!("people/parahuman/{path}"), bytes.into()))
                .collect();
        content.insert("mage.clips.glb".to_owned(), crate::ContentBytes::from(PACK));
        let mut bridge = RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), content);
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
}
