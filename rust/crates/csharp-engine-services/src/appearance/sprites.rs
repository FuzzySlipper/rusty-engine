use super::*;

/// A sprite appearance create that every refusal has passed, ready to
/// install under the next appearance handle.
struct BuiltSprite {
    appearance: Appearance,
    /// Texture definitions it draws, in catalog order.
    textures: Vec<TextureDescriptor>,
    /// A legacy sprite's own one-frame atlas.
    own_atlas: Option<SpriteAtlasDescriptor>,
    /// The retained atlas an atlas-backed sprite draws from.
    retained_atlas: Option<u64>,
    held: BTreeSet<u64>,
    /// What the request asked for outside its range, drawn as given.
    perceived: Perceived,
}

#[derive(Clone)]
pub(super) struct RuntimeSpriteAtlas {
    asset: String,
    texture_asset: String,
    pub(super) frames: BTreeMap<u32, SpriteFrameRect>,
}

impl RuntimeAppearanceBridge {
    pub(super) unsafe fn create_sprite_atlas(
        &mut self,
        request: &NativeSpriteAtlasCreateRequest,
    ) -> Result<NativeSpriteAtlasHandle, CsharpEngineServicesError> {
        let frames = borrowed_slice(request.frames, request.frames_len, "sprite atlas frames")?;
        if frames.is_empty() {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_SPRITE_ATLAS_FRAMES",
                "sprite atlas must contain at least one frame",
            ));
        }
        let resource = self.resource(request.texture.value)?.clone();
        if resource.kind() != CsharpRenderResourceKind::Texture {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_SPRITE_ATLAS_RESOURCE",
                "sprite atlas requires a texture resource",
            ));
        }
        let handle = self.call.state.next_sprite_atlas;
        let texture_asset = format!("texture/atlas-{handle}");
        let asset = format!("sprite/atlas-{handle}");
        let texture = sprite_texture_descriptor(&resource, texture_asset.clone())?;
        let atlas = SpriteAtlasDescriptor {
            id: asset.clone(),
            texture: texture_asset.clone(),
            frames: frames
                .iter()
                .map(|frame| SpriteFrameRect {
                    frame: frame.frame_id,
                    uv_min: native_vec2(frame.uv_min),
                    uv_max: native_vec2(frame.uv_max),
                    size: frame.has_size.then(|| native_vec2(frame.size)),
                })
                .collect(),
        };
        let perceived = atlas.validate().map_err(|error| {
            CsharpEngineServicesError::new("CSHARP_SPRITE_ATLAS_FRAME", format!("{error:?}"))
        })?;
        let copied_frames = atlas
            .frames
            .iter()
            .cloned()
            .map(|frame| (frame.frame, frame))
            .collect();
        let call = &mut self.call;
        call.state.next_sprite_atlas = handle + 1;
        call.state.projector.resources_mut().textures.push(texture);
        call.state
            .projector
            .resources_mut()
            .sprite_atlases
            .push(atlas);
        call.state.sprite_atlases.insert(
            handle,
            RuntimeSpriteAtlas {
                asset,
                texture_asset,
                frames: copied_frames,
            },
        );
        call.state
            .sprite_atlas_appearances
            .insert(handle, BTreeSet::new());
        call.state.set_held(
            Holder::SpriteAtlas,
            handle,
            BTreeSet::from([request.texture.value]),
        );
        if let Some(perceived) = perceived {
            self.request_warnings
                .warn("CSHARP_SPRITE_ATLAS_FRAME", || atlas_perceived(perceived));
        }
        Ok(NativeSpriteAtlasHandle { value: handle })
    }

    pub(super) fn destroy_sprite_atlas(
        &mut self,
        atlas: NativeSpriteAtlasHandle,
    ) -> Result<(), CsharpEngineServicesError> {
        let sink = self.diagnostics_sink.clone();
        let call = &mut self.call;
        let entry = call
            .state
            .sprite_atlases
            .get(&atlas.value)
            .cloned()
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_SPRITE_ATLAS_HANDLE",
                    "sprite atlas is not live",
                )
            })?;
        // Its sprites draw a white quad; their frame, read and playback
        // calls refuse with `CSHARP_SPRITE_ATLAS_HANDLE`, as atlas handles
        // are never reused.
        let count = |users: Option<&BTreeSet<u64>>| users.map_or(0, BTreeSet::len);
        let appearances = count(call.state.sprite_atlas_appearances.get(&atlas.value));
        let playbacks = count(call.state.sprite_playbacks_by_atlas.get(&atlas.value));
        if appearances + playbacks > 0 {
            warn_released_in_use(
                sink.as_ref(),
                "appearance",
                if appearances > 0 {
                    "CSHARP_SPRITE_ATLAS_IN_USE"
                } else {
                    "CSHARP_SPRITE_PLAYBACK_ATLAS_IN_USE"
                },
                format!(
                    "sprite atlas `{}` is released while {appearances} appearance(s) and \
                     {playbacks} sprite playback(s) still use it",
                    entry.asset
                ),
            );
        }
        call.state.sprite_atlases.remove(&atlas.value);
        call.state.release_held(Holder::SpriteAtlas, atlas.value);
        call.state.sprite_atlas_appearances.remove(&atlas.value);
        call.state.sprite_playbacks_by_atlas.remove(&atlas.value);
        let resources = call.state.projector.resources_mut();
        resources.sprite_atlases.remove(&entry.asset);
        resources.textures.remove(&entry.texture_asset);
        call.reconcile_resources = true;
        Ok(())
    }

    fn sprite_atlas(
        &self,
        atlas: NativeSpriteAtlasHandle,
    ) -> Result<&RuntimeSpriteAtlas, CsharpEngineServicesError> {
        let state = &self.call.state;
        state.sprite_atlases.get(&atlas.value).ok_or_else(|| {
            CsharpEngineServicesError::new("CSHARP_SPRITE_ATLAS_HANDLE", "sprite atlas is not live")
        })
    }

    pub(super) fn sprite_material_descriptor(
        &self,
        value: NativeSpriteMaterialDescriptor,
    ) -> Result<SpriteMaterialDescriptor, CsharpEngineServicesError> {
        let resolve_texture = |handle: NativeRenderResourceReference,
                               label: &str|
         -> Result<Option<String>, CsharpEngineServicesError> {
            if handle.value == 0 {
                return Ok(None);
            }
            let resource = self.resource(handle.value)?;
            if resource.kind() != CsharpRenderResourceKind::Texture {
                return Err(CsharpEngineServicesError::new(
                    "CSHARP_SPRITE_MATERIAL_TEXTURE",
                    format!("sprite {label} texture must be an admitted texture resource"),
                ));
            }
            Ok(Some(resource.asset_identity().to_owned()))
        };
        let descriptor = SpriteMaterialDescriptor {
            lighting: match value.lighting {
                NativeSpriteLightingMode::Unlit => SpriteLightingMode::Unlit,
                NativeSpriteLightingMode::AuthoredNormal => SpriteLightingMode::AuthoredNormal,
                NativeSpriteLightingMode::AuthoredDepth => SpriteLightingMode::AuthoredDepth,
                NativeSpriteLightingMode::DerivedGradient => SpriteLightingMode::DerivedGradient,
                NativeSpriteLightingMode::Synthetic => SpriteLightingMode::Synthetic,
            },
            normal_texture: resolve_texture(value.normal_texture, "normal")?,
            depth_texture: resolve_texture(value.depth_texture, "depth")?,
            normal_strength: value.normal_strength,
            normal_bias: value.normal_bias,
            alpha: match value.alpha_mode {
                NativeSpriteAlphaMode::Opaque => SpriteAlphaMode::Opaque,
                NativeSpriteAlphaMode::Mask => SpriteAlphaMode::Mask {
                    cutoff: value.alpha_cutoff,
                },
                NativeSpriteAlphaMode::Blend => SpriteAlphaMode::Blend,
            },
            shadow: match value.shadow {
                NativeSpriteShadowPolicy::None => SpriteShadowPolicy::None,
                NativeSpriteShadowPolicy::Cast => SpriteShadowPolicy::Cast,
                NativeSpriteShadowPolicy::Receive => SpriteShadowPolicy::Receive,
                NativeSpriteShadowPolicy::CastAndReceive => SpriteShadowPolicy::CastAndReceive,
            },
            blend: match value.blend {
                NativeSpriteBlendMode::Alpha => SpriteBlendMode::Alpha,
                NativeSpriteBlendMode::Additive => SpriteBlendMode::Additive,
            },
            softness_metres: value.softness_metres,
            tint_mask: resolve_texture(value.tint_mask, "tint mask")?,
            emission_color: native_vec3_array(value.emission_color),
            emission_intensity: value.emission_intensity,
            emission_map: resolve_texture(value.emission_map, "emission map")?,
            wind_bend: value.wind_bend,
            wind_whole_texels: value.wind_whole_texels,
            authored_facing: value.authored_facing,
        };
        // What else it perceives, the sprite's own check returns.
        descriptor.validate().map_err(|error| {
            CsharpEngineServicesError::new(
                "CSHARP_SPRITE_MATERIAL",
                format!("sprite material is invalid: {error:?}"),
            )
        })?;
        Ok(descriptor)
    }

    /// The texture definitions a sprite material draws. Resource admission
    /// alone does not publish a texture definition.
    fn sprite_material_textures(
        &self,
        material: NativeSpriteMaterialDescriptor,
    ) -> Result<Vec<TextureDescriptor>, CsharpEngineServicesError> {
        [
            material.normal_texture,
            material.depth_texture,
            material.tint_mask,
            material.emission_map,
        ]
        .into_iter()
        .filter(|handle| handle.value != 0)
        .map(|handle| {
            // Descriptor validation has already established the resource kind.
            self.resource(handle.value)?
                .texture()
                .cloned()
                .ok_or_else(|| {
                    CsharpEngineServicesError::new(
                        "CSHARP_SPRITE_MATERIAL_TEXTURE",
                        "sprite material texture is unavailable",
                    )
                })
        })
        .collect()
    }

    /// Installs a built sprite under the next appearance handle, then warns
    /// of what its request perceived.
    fn install_sprite(&mut self, built: BuiltSprite) -> NativeAppearanceHandle {
        let BuiltSprite {
            appearance,
            textures,
            own_atlas,
            retained_atlas,
            held,
            perceived,
        } = built;
        let call = &mut self.call;
        let state = &mut call.state;
        let resources = state.projector.resources_mut();
        for texture in textures {
            retain_texture_descriptor(&mut resources.textures, texture);
        }
        if let Some(atlas) = own_atlas {
            resources.sprite_atlases.push(atlas);
        }
        let handle = state.next_appearance;
        state.next_appearance = handle + 1;
        let identity = appearance_identity(handle);
        state
            .projector
            .insert_appearance(identity.clone(), appearance);
        state.appearances.insert(handle, identity);
        state.set_held(Holder::Appearance, handle, held);
        if let Some(atlas) = retained_atlas {
            state
                .sprite_atlas_appearances
                .entry(atlas)
                .or_default()
                .insert(handle);
            state.sprite_appearance_atlases.insert(handle, atlas);
        }
        self.warn_perceived(perceived);
        NativeAppearanceHandle { value: handle }
    }

    /// An appearance drawing from a retained atlas, which it holds with its
    /// material's textures.
    fn build_atlas_appearance(
        &self,
        atlas: NativeSpriteAtlasHandle,
        material: NativeSpriteMaterialDescriptor,
        appearance: Appearance,
        perceived: Perceived,
    ) -> Result<BuiltSprite, CsharpEngineServicesError> {
        // Installing needs the call.
        Ok(BuiltSprite {
            appearance,
            textures: self.sprite_material_textures(material)?,
            own_atlas: None,
            retained_atlas: Some(atlas.value),
            held: resource_set([
                material.normal_texture.value,
                material.depth_texture.value,
                material.tint_mask.value,
                material.emission_map.value,
            ]),
            perceived,
        })
    }

    /// A sprite drawing `request`'s atlas frame, with what its checks
    /// perceived: a frame the atlas lacks draws the whole texture.
    fn sprite_from_atlas(
        &self,
        request: NativeSpriteFromAtlasRequest,
    ) -> Result<(SpriteInstanceDescriptor, Perceived), CsharpEngineServicesError> {
        let atlas = self.sprite_atlas(request.atlas)?;
        let mut perceived = Perceived::new();
        if !atlas.frames.contains_key(&request.frame_id) {
            perceived.push(missing_atlas_frame(request.frame_id));
        }
        let sprite = sprite_instance_descriptor(
            atlas.asset.clone(),
            request.frame_id,
            request.pivot,
            request.size,
            request.billboard,
            request.size_mode,
            request.render_order,
            request.depth,
            request.tint,
            self.sprite_material_descriptor(request.material)?,
        );
        let checked = sprite.validate().map_err(|error| {
            CsharpEngineServicesError::new("CSHARP_SPRITE_ATLAS_FRAME", format!("{error:?}"))
        })?;
        perceived.extend(checked.map(|error| sprite_perceived("CSHARP_SPRITE_ATLAS_FRAME", error)));
        Ok((sprite, perceived))
    }

    fn build_sprite_from_atlas(
        &self,
        request: NativeSpriteFromAtlasRequest,
    ) -> Result<BuiltSprite, CsharpEngineServicesError> {
        let (sprite, perceived) = self.sprite_from_atlas(request)?;
        self.build_atlas_appearance(
            request.atlas,
            request.material,
            Appearance::Sprite { sprite },
            perceived,
        )
    }

    pub(super) fn create_sprite_from_atlas(
        &mut self,
        request: NativeSpriteFromAtlasRequest,
    ) -> Result<NativeAppearanceHandle, CsharpEngineServicesError> {
        let built = self.build_sprite_from_atlas(request)?;
        Ok(self.install_sprite(built))
    }

    pub(super) unsafe fn create_sprite_batch(
        &mut self,
        request: &NativeSpriteBatchRequest,
    ) -> Result<NativeAppearanceHandle, CsharpEngineServicesError> {
        let instances = unsafe {
            borrowed_slice(
                request.instances,
                request.instances_len,
                "sprite batch instances",
            )
        }?;
        let atlas = self.sprite_atlas(request.atlas)?;
        // An instance naming a frame the atlas lacks draws the whole texture.
        let missing = instances
            .iter()
            .find(|instance| !atlas.frames.contains_key(&instance.frame_id))
            .map(|instance| missing_atlas_frame(instance.frame_id));
        let instances = instances
            .iter()
            .map(|instance| SpriteBatchInstance {
                position: native_vec3_array(instance.position),
                scale: instance.scale,
                frame: instance.frame_id,
            })
            .collect();
        // The shared descriptor names a frame the atlas has; instances keep
        // their own.
        let shared_frame = *atlas
            .frames
            .keys()
            .next()
            .expect("an atlas has at least one frame");
        let (sprite, mut perceived) = self.sprite_from_atlas(NativeSpriteFromAtlasRequest {
            atlas: request.atlas,
            frame_id: shared_frame,
            pivot: request.pivot,
            size: request.size,
            billboard: request.billboard,
            size_mode: NativeSpriteSizeMode::World,
            render_order: request.render_order,
            depth: request.depth,
            tint: request.tint,
            material: request.material,
        })?;
        let batch = SpriteBatchDescriptor { sprite, instances };
        let checked = batch.validate().map_err(|error| {
            CsharpEngineServicesError::new("CSHARP_SPRITE_BATCH", format!("{error:?}"))
        })?;
        perceived.extend(missing);
        perceived.extend(checked.map(|error| {
            (
                "CSHARP_SPRITE_BATCH",
                format!("sprite batch is drawn as given: {error:?}"),
            )
        }));
        let built = self.build_atlas_appearance(
            request.atlas,
            request.material,
            Appearance::SpriteBatch { batch },
            perceived,
        )?;
        Ok(self.install_sprite(built))
    }

    pub(super) fn set_sprite_frame(
        &mut self,
        request: NativeSpriteFrameUpdateRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let call = &mut self.call;
        let atlas_handle = *call
            .state
            .sprite_appearance_atlases
            .get(&request.appearance.value)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_SPRITE_ATLAS_APPEARANCE",
                    "appearance is not an atlas-backed sprite",
                )
            })?;
        let atlas = call
            .state
            .sprite_atlases
            .get(&atlas_handle)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_SPRITE_ATLAS_HANDLE",
                    "sprite atlas is not live",
                )
            })?;
        let missing = (!atlas.frames.contains_key(&request.frame_id))
            .then(|| missing_atlas_frame(request.frame_id));
        let identity = call
            .state
            .appearances
            .get(&request.appearance.value)
            .cloned()
            .ok_or_else(|| {
                CsharpEngineServicesError::new("CSHARP_APPEARANCE_HANDLE", "appearance is not live")
            })?;
        match call.state.projector.appearance_mut(&identity) {
            Some(Appearance::Sprite { sprite }) => sprite.frame = request.frame_id,
            _ => {
                return Err(CsharpEngineServicesError::new(
                    "CSHARP_SPRITE_ATLAS_APPEARANCE",
                    "appearance is not a sprite",
                ));
            }
        }
        self.warn_perceived(missing.into_iter().collect());
        Ok(())
    }

    pub(super) fn set_sprite_viewport(
        &mut self,
        request: NativeSpriteViewportUpdateRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let placement = if request.enabled {
            Some(render_model::SpriteViewportPlacement {
                minimum: native_vec2(request.minimum),
                size: native_vec2(request.size),
                alignment: native_vec2(request.alignment),
                fit: match request.fit {
                    NativeSpriteViewportFit::Stretch => render_model::SpriteViewportFit::Stretch,
                    NativeSpriteViewportFit::Contain => render_model::SpriteViewportFit::Contain,
                },
            })
        } else {
            None
        };
        let perceived = placement
            .map(|placement| placement.validate())
            .transpose()
            .map_err(|error| {
                CsharpEngineServicesError::new("CSHARP_SPRITE_VIEWPORT", format!("{error:?}"))
            })?
            .flatten();
        let call = &mut self.call;
        let identity = call
            .state
            .appearances
            .get(&request.appearance.value)
            .cloned()
            .ok_or_else(|| {
                CsharpEngineServicesError::new("CSHARP_APPEARANCE_HANDLE", "appearance is not live")
            })?;
        match call.state.projector.appearance_mut(&identity) {
            Some(Appearance::Sprite { sprite }) => sprite.viewport_placement = placement,
            _ => {
                return Err(CsharpEngineServicesError::new(
                    "CSHARP_SPRITE_VIEWPORT_APPEARANCE",
                    "appearance is not a sprite",
                ));
            }
        }
        if let Some(error) = perceived {
            self.request_warnings.warn("CSHARP_SPRITE_VIEWPORT", || {
                format!("sprite viewport placement is drawn as given: {error:?}")
            });
        }
        Ok(())
    }

    pub(super) fn set_sprite_emission(
        &mut self,
        request: NativeSpriteEmissionUpdateRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        // A non-finite intensity reaches the shaded colour.
        if !request.intensity.is_finite() {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_SPRITE_EMISSION",
                "sprite emission intensity must be finite",
            ));
        }
        let call = &mut self.call;
        let identity = call
            .state
            .appearances
            .get(&request.appearance.value)
            .cloned()
            .ok_or_else(|| {
                CsharpEngineServicesError::new("CSHARP_APPEARANCE_HANDLE", "appearance is not live")
            })?;
        let sprite = match call.state.projector.appearance_mut(&identity) {
            Some(Appearance::Sprite { sprite }) => sprite,
            Some(Appearance::SpriteBatch { batch }) => &mut batch.sprite,
            _ => {
                return Err(CsharpEngineServicesError::new(
                    "CSHARP_SPRITE_EMISSION_APPEARANCE",
                    "appearance is not a sprite",
                ));
            }
        };
        sprite.material.emission_intensity = request.intensity;
        if request.intensity < 0.0 {
            self.request_warnings.warn("CSHARP_SPRITE_EMISSION", || {
                format!(
                    "sprite emission intensity {} is drawn as given: it is not negative",
                    request.intensity
                )
            });
        }
        Ok(())
    }

    pub(super) fn read_sprite(
        &mut self,
        appearance: NativeAppearanceHandle,
    ) -> Result<NativeSpriteReadout, CsharpEngineServicesError> {
        let call = &mut self.call;
        let state = &call.state;
        let atlas_handle = *state
            .sprite_appearance_atlases
            .get(&appearance.value)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_SPRITE_ATLAS_APPEARANCE",
                    "appearance is not an atlas-backed sprite",
                )
            })?;
        let atlas = state.sprite_atlases.get(&atlas_handle).ok_or_else(|| {
            CsharpEngineServicesError::new("CSHARP_SPRITE_ATLAS_HANDLE", "sprite atlas is not live")
        })?;
        let identity = state.appearances.get(&appearance.value).ok_or_else(|| {
            CsharpEngineServicesError::new("CSHARP_APPEARANCE_HANDLE", "appearance is not live")
        })?;
        let frame_id = match state.projector.appearance(identity) {
            Some(Appearance::Sprite { sprite }) => sprite.frame,
            _ => {
                return Err(CsharpEngineServicesError::new(
                    "CSHARP_SPRITE_ATLAS_APPEARANCE",
                    "appearance is not a sprite",
                ));
            }
        };
        // A frame the atlas lacks draws the whole texture.
        let whole = SpriteFrameRect {
            frame: frame_id,
            uv_min: [0.0; 2],
            uv_max: [1.0; 2],
            size: None,
        };
        let frame = atlas.frames.get(&frame_id).unwrap_or(&whole);
        Ok(NativeSpriteReadout {
            atlas: NativeSpriteAtlasReference {
                value: atlas_handle,
            },
            frame_id,
            uv_min: NativeVec2 {
                x: frame.uv_min[0],
                y: frame.uv_min[1],
            },
            uv_max: NativeVec2 {
                x: frame.uv_max[0],
                y: frame.uv_max[1],
            },
            has_size: frame.size.is_some(),
            size: frame
                .size
                .map(|size| NativeVec2 {
                    x: size[0],
                    y: size[1],
                })
                .unwrap_or_default(),
        })
    }

    pub(super) fn create_sprite(
        &mut self,
        request: NativeSpriteAppearanceRequest,
    ) -> Result<NativeAppearanceHandle, CsharpEngineServicesError> {
        let built = self.build_sprite(request)?;
        Ok(self.install_sprite(built))
    }

    /// A legacy sprite: its texture as a one-frame atlas of its own, named
    /// after the appearance handle it will be installed under.
    fn build_sprite(
        &self,
        request: NativeSpriteAppearanceRequest,
    ) -> Result<BuiltSprite, CsharpEngineServicesError> {
        let resource = self.resource(request.texture.value)?;
        if resource.kind() != CsharpRenderResourceKind::Texture {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_SPRITE_RESOURCE",
                "sprite appearance requires a texture resource",
            ));
        }
        let handle = self.call.state.next_appearance;
        let texture_id = format!("texture/native-{handle}");
        let atlas_id = format!("sprite/native-{handle}");
        let texture = sprite_texture_descriptor(resource, texture_id.clone())?;
        let atlas = SpriteAtlasDescriptor {
            id: atlas_id.clone(),
            texture: texture_id,
            frames: vec![SpriteFrameRect {
                frame: 0,
                uv_min: native_vec2(request.uv_min),
                uv_max: native_vec2(request.uv_max),
                size: None,
            }],
        };
        let sprite = sprite_instance_descriptor(
            atlas_id,
            0,
            request.pivot,
            request.size,
            request.billboard,
            request.size_mode,
            request.render_order,
            request.depth,
            request.tint,
            self.sprite_material_descriptor(request.material)?,
        );
        let checked = sprite.validate().map_err(|error| {
            CsharpEngineServicesError::new("CSHARP_SPRITE_FRAME", format!("{error:?}"))
        })?;
        let atlas_checked = atlas.validate().map_err(|error| {
            CsharpEngineServicesError::new("CSHARP_SPRITE_FRAME", format!("{error:?}"))
        })?;
        let perceived = checked
            .map(|error| sprite_perceived("CSHARP_SPRITE_FRAME", error))
            .into_iter()
            .chain(atlas_checked.map(|error| ("CSHARP_SPRITE_FRAME", atlas_perceived(error))))
            .collect();
        let mut textures = self.sprite_material_textures(request.material)?;
        textures.push(texture);
        Ok(BuiltSprite {
            appearance: Appearance::Sprite { sprite },
            textures,
            own_atlas: Some(atlas),
            retained_atlas: None,
            held: resource_set([
                request.texture.value,
                request.material.normal_texture.value,
                request.material.depth_texture.value,
                request.material.tint_mask.value,
                request.material.emission_map.value,
            ]),
            perceived,
        })
    }
}

pub(crate) unsafe extern "C" fn create_sprite_appearance(
    context: *mut c_void,
    request: NativeSpriteAppearanceRequest,
    result: *mut NativeAppearanceHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.create_sprite(request),
    )
}

pub(crate) unsafe extern "C" fn create_sprite_atlas(
    context: *mut c_void,
    request: *const NativeSpriteAtlasCreateRequest,
    result: *mut NativeSpriteAtlasHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.create_sprite_atlas(&*request),
    )
}

pub(crate) unsafe extern "C" fn destroy_sprite_atlas(
    context: *mut c_void,
    atlas: NativeSpriteAtlasHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.destroy_sprite_atlas(atlas),
    )
}

pub(crate) unsafe extern "C" fn create_sprite_batch(
    context: *mut c_void,
    request: *const NativeSpriteBatchRequest,
    result: *mut NativeAppearanceHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.create_sprite_batch(&*request),
    )
}

pub(crate) unsafe extern "C" fn create_sprite_from_atlas(
    context: *mut c_void,
    request: NativeSpriteFromAtlasRequest,
    result: *mut NativeAppearanceHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.create_sprite_from_atlas(request),
    )
}

pub(crate) unsafe extern "C" fn set_sprite_frame(
    context: *mut c_void,
    request: NativeSpriteFrameUpdateRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.set_sprite_frame(request),
    )
}

pub(crate) unsafe extern "C" fn set_sprite_viewport(
    context: *mut c_void,
    request: NativeSpriteViewportUpdateRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.set_sprite_viewport(request),
    )
}

pub(crate) unsafe extern "C" fn set_sprite_emission(
    context: *mut c_void,
    request: NativeSpriteEmissionUpdateRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.set_sprite_emission(request),
    )
}

pub(crate) unsafe extern "C" fn read_sprite(
    context: *mut c_void,
    appearance: NativeAppearanceHandle,
    result: *mut NativeSpriteReadout,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.read_sprite(appearance),
    )
}

pub(super) fn native_vec2(value: NativeVec2) -> [f32; 2] {
    [value.x, value.y]
}

/// The warning for a sprite frame its atlas does not define.
fn missing_atlas_frame(frame: u32) -> (&'static str, String) {
    (
        "CSHARP_SPRITE_ATLAS_FRAME",
        format!("sprite frame {frame} is not defined by the atlas: the whole texture is drawn"),
    )
}

/// The warning for what a sprite's check perceived: its material's under the
/// material's code, the rest under `code`.
fn sprite_perceived(code: &'static str, error: SpriteError) -> (&'static str, String) {
    match error {
        SpriteError::Material(error) => (
            "CSHARP_SPRITE_MATERIAL",
            format!("sprite material is drawn as given: {error:?}"),
        ),
        error => (code, format!("sprite is drawn as given: {error:?}")),
    }
}

fn atlas_perceived(error: SpriteAtlasError) -> String {
    format!("sprite atlas frame is drawn as given: {error:?}")
}

#[allow(
    clippy::too_many_arguments,
    reason = "the descriptor maps the fixed copied C ABI sprite fields directly into Engine facts"
)]
pub(super) fn sprite_instance_descriptor(
    asset: String,
    frame: u32,
    pivot: NativeVec2,
    size: NativeVec2,
    billboard: NativeBillboardMode,
    size_mode: NativeSpriteSizeMode,
    render_order: i32,
    depth: NativeSpriteDepthPolicy,
    tint: NativeColor,
    material: SpriteMaterialDescriptor,
) -> SpriteInstanceDescriptor {
    SpriteInstanceDescriptor {
        asset,
        frame,
        pivot: native_vec2(pivot),
        size: native_vec2(size),
        size_mode: match size_mode {
            NativeSpriteSizeMode::World => SpriteSizeMode::World,
            NativeSpriteSizeMode::Pixel => SpriteSizeMode::Pixel,
        },
        billboard: match billboard {
            NativeBillboardMode::None => BillboardMode::None,
            NativeBillboardMode::Spherical => BillboardMode::Spherical,
            NativeBillboardMode::Cylindrical => BillboardMode::Cylindrical,
            NativeBillboardMode::CylindricalView => BillboardMode::CylindricalView,
        },
        tint: native_color(tint),
        render_order,
        depth: match depth {
            NativeSpriteDepthPolicy::Default => SpriteDepthPolicy::Default,
            NativeSpriteDepthPolicy::DepthTestOff => SpriteDepthPolicy::DepthTestOff,
            NativeSpriteDepthPolicy::DepthWriteOff => SpriteDepthPolicy::DepthWriteOff,
        },
        layer: render_model::RenderLayer::Scene,
        viewport_placement: None,
        shading: match material.lighting {
            SpriteLightingMode::Unlit => SpriteShading::Unlit,
            _ => SpriteShading::Lit,
        },
        material,
        visible: true,
        transform: Transform::IDENTITY,
        attachment: SpriteAttachment::default(),
        metadata: RenderMetadata::default(),
    }
}

pub(super) fn sprite_texture_descriptor(
    resource: &CsharpRenderResource,
    texture_id: String,
) -> Result<TextureDescriptor, CsharpEngineServicesError> {
    let mut texture = resource.texture().cloned().ok_or_else(|| {
        CsharpEngineServicesError::new(
            "CSHARP_SPRITE_TEXTURE",
            "sprite texture resource did not retain an admitted texture descriptor",
        )
    })?;
    // Admitted with the resource; only the catalog identity changes.
    texture.id = texture_id;
    Ok(texture)
}
