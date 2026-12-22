use super::*;

impl RuntimeAppearanceCall {
    /// Defines a texture the camera view names through the projector, which
    /// releases it with its resource as it does a material's: the
    /// definition goes out unless the renderer already holds it.
    pub(crate) fn define_view_texture(
        &mut self,
        texture: TextureDescriptor,
        operations: &mut Vec<RenderDiff>,
    ) {
        if self.state.projector.hold_defined_texture(&texture) {
            operations.push(RenderDiff::DefineTexture { texture });
        }
    }

    /// Defines an image effect's shader through the projector, as
    /// [`Self::define_view_texture`] defines a texture.
    pub(crate) fn define_view_shader(
        &mut self,
        shader: render_model::ShaderDescriptor,
        operations: &mut Vec<RenderDiff>,
    ) {
        if self.state.projector.hold_defined_shader(&shader) {
            operations.push(RenderDiff::DefineShader { shader });
        }
    }

    /// The decal atlas's textures, to define, and the atlas naming them. A
    /// texture released under the atlas resolves to none, and the atlas goes
    /// without it.
    pub(crate) fn decal_atlas(
        &self,
        request: csharp_engine_abi::NativeDecalAtlasRequest,
    ) -> Result<
        (Vec<TextureDescriptor>, render_model::DecalAtlasDescriptor),
        CsharpEngineServicesError,
    > {
        let texture = |reference: csharp_engine_abi::NativeRenderResourceReference| match self
            .state
            .render_resources
            .caller_owned(reference.value)
        {
            None => Ok(None),
            Some(resource) => resource.texture().cloned().map(Some).ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_DECAL_ATLAS",
                    "a decal atlas, its normals and its emission must be texture resources",
                )
            }),
        };
        let color = texture(request.color)?;
        let normals = texture(request.normals)?;
        let emission = texture(request.emission)?;
        let atlas = render_model::DecalAtlasDescriptor {
            color: color.as_ref().map(|texture| texture.id.clone()),
            normals: normals.as_ref().map(|texture| texture.id.clone()),
            emission: emission.as_ref().map(|texture| texture.id.clone()),
        };
        Ok((
            color.into_iter().chain(normals).chain(emission).collect(),
            atlas,
        ))
    }

    /// An image effect's shader, its textures and its descriptor, from the
    /// resources the product opened: none when the product holds no
    /// resource under the shader's handle, and the effect is off.
    #[allow(clippy::type_complexity)]
    pub(crate) fn image_effect(
        &self,
        request: csharp_engine_abi::NativeImageEffectRequest,
    ) -> Result<
        Option<(
            render_model::ShaderDescriptor,
            Vec<TextureDescriptor>,
            render_model::ImageEffectDescriptor,
        )>,
        CsharpEngineServicesError,
    > {
        let refused =
            |message: &'static str| CsharpEngineServicesError::new("CSHARP_IMAGE_EFFECT", message);
        // The effect names the caller's handle, as the sky does: a shader the
        // caller released, even one a material still holds, or never opened
        // resolves to none, so the effect never names a shader the Engine
        // lets go.
        let Some(resource) = self
            .state
            .render_resources
            .caller_owned(request.shader.value)
        else {
            return Ok(None);
        };
        let shader = resource.shader().ok_or_else(|| {
            refused("an image effect's shader must be a resource opened from a .wgsl file")
        })?;
        // A texture released under the effect resolves to none: the effect
        // samples nothing there.
        let mut textures = Vec::new();
        let mut texture = |reference: csharp_engine_abi::NativeRenderResourceReference| {
            let Some(resource) = self.state.render_resources.caller_owned(reference.value) else {
                return Ok(None);
            };
            let texture = resource
                .texture()
                .cloned()
                .ok_or_else(|| refused("an image effect's textures must be texture resources"))?;
            let id = texture.id.clone();
            textures.push(texture);
            Ok::<_, CsharpEngineServicesError>(Some(id))
        };
        let row = |value: csharp_engine_abi::NativeVec4| [value.x, value.y, value.z, value.w];
        let effect = render_model::ImageEffectDescriptor {
            shader: shader.id.clone(),
            parameters: [
                row(request.parameter_0),
                row(request.parameter_1),
                row(request.parameter_2),
                row(request.parameter_3),
            ],
            textures: [texture(request.texture_a)?, texture(request.texture_b)?],
        };
        Ok(Some((shader, textures, effect)))
    }

    /// The texture a moon draws, if it has one.
    pub(crate) fn moon_texture(
        &self,
        texture: NativeRenderResourceReference,
    ) -> Result<Option<TextureDescriptor>, CsharpEngineServicesError> {
        // None, or released under the moon: it draws white.
        let Some(resource) = self.state.render_resources.caller_owned(texture.value) else {
            return Ok(None);
        };
        if resource.kind() != CsharpRenderResourceKind::Texture {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_MOON",
                "a moon's texture must be a texture resource",
            ));
        }
        Ok(resource.texture().cloned())
    }

    /// The star field `request` asks for: its band's texture, when it has
    /// one, and the field naming its catalogue's resource.
    pub(crate) fn star_field(
        &self,
        request: csharp_engine_abi::NativeStarsRequest,
    ) -> Result<
        Option<(Option<TextureDescriptor>, render_model::StarsDescriptor)>,
        CsharpEngineServicesError,
    > {
        // A catalogue released under the field takes the field away; a
        // released band leaves the stars without it.
        let Some(catalogue) = self
            .state
            .render_resources
            .caller_owned(request.catalogue.value)
        else {
            return Ok(None);
        };
        if catalogue.kind() != CsharpRenderResourceKind::StarCatalogue {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_STARS",
                "a star field's catalogue must be a resource opened from a .stars.json file",
            ));
        }
        let band = match self.state.render_resources.caller_owned(request.band.value) {
            None => None,
            Some(resource) => {
                if resource.kind() != CsharpRenderResourceKind::Texture {
                    return Err(CsharpEngineServicesError::new(
                        "CSHARP_STARS",
                        "a star field's band must be a texture resource",
                    ));
                }
                resource.texture().cloned()
            }
        };
        let orientation = request.orientation;
        let stars = render_model::StarsDescriptor {
            catalogue: catalogue.resource().to_owned(),
            band: band.as_ref().map(|texture| texture.id.clone()),
            orientation: [orientation.x, orientation.y, orientation.z, orientation.w],
            limiting_magnitude: request.limiting_magnitude,
            brightness: request.brightness,
            band_strength: request.band_strength,
            twinkle: request.twinkle,
        };
        Ok(Some((band, stars)))
    }

    /// A sky background's texture, or none once it is released.
    pub(crate) fn texture_descriptor(
        &self,
        handle: u64,
    ) -> Result<Option<TextureDescriptor>, CsharpEngineServicesError> {
        let Some(resource) = self.state.render_resources.caller_owned(handle) else {
            return Ok(None);
        };
        if resource.kind() != CsharpRenderResourceKind::Texture {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_SKY_TEXTURE",
                "sky background requires a selected texture resource",
            ));
        }
        resource.texture().cloned().map(Some).ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_SKY_TEXTURE",
                "sky background texture descriptor is not retained",
            )
        })
    }
}
