use super::*;

impl RuntimeAppearanceState {
    /// The catalog material id of a live material handle.
    pub(crate) fn material_id(&self, material: u64) -> Option<&str> {
        self.materials.get(&material).map(String::as_str)
    }
}

/// The relief a product states: `None` for an empty picture. Rows shorter
/// than the widest stay whole past their ends.
fn cube_relief(picture: &str, border: u32, wear: f32) -> Option<svc_mesh::CubeRelief> {
    let rows: Vec<&str> = (picture.lines().map(str::trim))
        .filter(|row| !row.is_empty())
        .collect();
    let width = rows.iter().map(|row| row.chars().count()).max()?;
    let cut = rows.iter().flat_map(|row| {
        let stays = std::iter::repeat('#');
        (row.chars().chain(stays).take(width)).map(|half| half == '.')
    });
    svc_mesh::CubeRelief::new(width, cut.collect(), border as usize, wear)
}

impl RuntimeAppearanceBridge {
    /// A material of the catalog as this call has it.
    pub(crate) fn catalog_material(&self, id: &str) -> Option<&RenderMaterialDescriptor> {
        self.call.state.projector.resources().materials.get(id)
    }

    /// The product shader of a catalog material that names it.
    pub(crate) fn catalog_shader(&self, id: &str) -> Option<&render_model::ShaderDescriptor> {
        self.call.state.projector.resources().shaders.get(id)
    }
}

/// A material create that every refusal has passed, ready to install.
pub(super) struct BuiltMaterial {
    descriptor: RenderMaterialDescriptor,
    textures: Vec<TextureDescriptor>,
    shader: Option<render_model::ShaderDescriptor>,
    held: BTreeSet<u64>,
    /// What the request asked for outside its range, drawn as given, and
    /// the code that warns of it.
    perceived: Option<(&'static str, String)>,
}

impl RuntimeAppearanceCall {
    /// A material shaded by a product shader: the renderer compiles the
    /// shader's variants on its workers, with this call's batch, from when
    /// the call ends, whether or not anything draws the material yet.
    fn compile_product_shader(&mut self) {
        self.join_preparation_batch();
        self.reconcile_resources = true;
    }
}

impl RuntimeAppearanceBridge {
    /// Resolves one live C# material into an Engine-owned descriptor for a
    /// separate retained presentation family. The caller copies the returned
    /// value; it never retains this Appearance handle or any product pointer.
    /// A live material for a voxel presentation, with the textures and
    /// product shader its definition names.
    pub(crate) fn voxel_material_projection(
        &mut self,
        material: NativeMaterialHandle,
    ) -> Result<
        (
            RenderMaterialDescriptor,
            Vec<TextureDescriptor>,
            Option<render_model::ShaderDescriptor>,
        ),
        CsharpEngineServicesError,
    > {
        let call = &mut self.call;
        let state = &call.state;
        let id = state.materials.get(&material.value).ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_VOXEL_PRESENTATION_MATERIAL",
                "voxel material handle is not live",
            )
        })?;
        let resources = state.projector.resources();
        let material = resources.materials.get(id).cloned().ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_VOXEL_PRESENTATION_MATERIAL",
                "voxel material descriptor is not retained",
            )
        })?;
        let textures = material
            .textures()
            .map(|identity| {
                resources.textures.get(identity).cloned().ok_or_else(|| {
                    CsharpEngineServicesError::new(
                        "CSHARP_VOXEL_PRESENTATION_TEXTURE",
                        "voxel material texture descriptor is not retained",
                    )
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        let shader = material
            .shader
            .as_ref()
            .map(|used| {
                resources.shaders.get(&used.shader).cloned().ok_or_else(|| {
                    CsharpEngineServicesError::new(
                        "CSHARP_VOXEL_PRESENTATION_SHADER",
                        "voxel material shader is not retained",
                    )
                })
            })
            .transpose()?;
        Ok((material, textures, shader))
    }

    pub(super) fn create_material(
        &mut self,
        request: NativeMaterialRequest,
    ) -> Result<NativeMaterialHandle, CsharpEngineServicesError> {
        let built = self.build_material(request)?;
        Ok(self.install_material(built))
    }

    /// Everything a material create can refuse, resolved under the handle
    /// [`Self::install_material`] will give it.
    pub(super) fn build_material(
        &self,
        request: NativeMaterialRequest,
    ) -> Result<BuiltMaterial, CsharpEngineServicesError> {
        let id = runtime_material_id(self.call.state.next_material);
        self.build_material_as(id, request)
    }

    /// The same under catalog id `id`, which an update keeps.
    fn build_material_as(
        &self,
        id: String,
        request: NativeMaterialRequest,
    ) -> Result<BuiltMaterial, CsharpEngineServicesError> {
        let resources = &self.call.state.render_resources;
        let (descriptor, perceived) = material_descriptor(id, request, resources)?;
        let textures = texture_descriptors_for_material(&descriptor, resources)?;
        let shader = material_shader(resources, request.shader)?.map(|(_, shader)| shader);
        Ok(BuiltMaterial {
            descriptor,
            textures,
            shader,
            held: material_request_resources(&request),
            perceived: perceived.map(|perceived| ("CSHARP_MATERIAL", perceived)),
        })
    }

    /// Gives a built material the next handle, which its catalog id was
    /// made from.
    pub(super) fn install_material(&mut self, built: BuiltMaterial) -> NativeMaterialHandle {
        let state = &mut self.call.state;
        let handle = state.next_material;
        state.next_material = handle + 1;
        state.materials.insert(handle, built.descriptor.id.clone());
        self.retain_material(handle, built);
        NativeMaterialHandle { value: handle }
    }

    /// Puts a built material in the catalog under its id, in place of the
    /// one there, with what it draws with. Every material goes through here.
    fn retain_material(&mut self, handle: u64, built: BuiltMaterial) {
        if let Some((code, perceived)) = built.perceived {
            self.request_warnings.warn(code, || perceived);
        }
        let call = &mut self.call;
        let resources = call.state.projector.resources_mut();
        for texture in built.textures {
            retain_texture_descriptor(&mut resources.textures, texture);
        }
        if let Some(shader) = built.shader {
            retain_shader_descriptor(&mut resources.shaders, shader);
        }
        let shaded = built.descriptor.shader.is_some();
        resources.materials.push(built.descriptor);
        if shaded {
            call.compile_product_shader();
        }
        call.state.set_held(Holder::Material, handle, built.held);
    }

    fn create_authored_material(
        &mut self,
        request: NativeAuthoredMaterialAppearanceRequest,
        material_id: &str,
    ) -> Result<NativeMaterialHandle, CsharpEngineServicesError> {
        let authored = unsafe {
            self.authored_content
                .and_then(|authored_content| authored_content.as_ref())
        }
        .ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_AUTHORED_MATERIAL_COMPOSITION",
                "authored content is not composed with Appearance",
            )
        })?;
        let mut material = authored.project_renderer_material(request.catalog, material_id)?;
        let state = &self.call.state;
        let handle = state.next_material;
        material.id = format!("material/csharp-authored-{handle}");

        let texture = match material.texture.as_deref() {
            None => {
                if request.texture.value != 0 {
                    return Err(CsharpEngineServicesError::new(
                        "CSHARP_AUTHORED_MATERIAL_TEXTURE",
                        "untextured authored material cannot select a texture resource",
                    ));
                }
                None
            }
            Some(_) => {
                if request.texture.value == 0 {
                    return Err(CsharpEngineServicesError::new(
                        "CSHARP_AUTHORED_MATERIAL_TEXTURE",
                        "textured authored material requires a selected texture resource",
                    ));
                }
                let resource = state
                    .render_resources
                    .get(request.texture.value)
                    .ok_or_else(|| {
                        CsharpEngineServicesError::new(
                            "CSHARP_AUTHORED_MATERIAL_TEXTURE",
                            "authored material texture handle is not live",
                        )
                    })?;
                if resource.kind() != CsharpRenderResourceKind::Texture {
                    return Err(CsharpEngineServicesError::new(
                        "CSHARP_AUTHORED_MATERIAL_TEXTURE",
                        "authored material texture must be an admitted texture resource",
                    ));
                }
                let mut texture = resource.texture().cloned().ok_or_else(|| {
                    CsharpEngineServicesError::new(
                        "CSHARP_AUTHORED_MATERIAL_TEXTURE",
                        "selected texture descriptor is not retained",
                    )
                })?;
                texture.id = format!("texture/csharp-authored-{handle}");
                if let Some(surface) = material.voxel_surface.as_mut() {
                    texture.filter = surface.filter;
                    texture.wrap = surface.wrap;
                    texture.version = authored_voxel_texture_version(surface);
                    retarget_voxel_surface(surface, &texture.id);
                }
                material.texture = Some(texture.id.clone());
                Some(texture)
            }
        };
        material.normal_map = normal_map_descriptor(
            &state.render_resources,
            request.normal_map,
            request.normal_scale,
        )?;
        material.triplanar = triplanar_descriptor(request.triplanar_sharpness);
        material.water =
            water_descriptor(&state.render_resources, request.water, request.normal_scale)?;
        material.refraction = request.refraction;
        let shader = material_shader(&state.render_resources, request.shader)?;
        material.shader = shader.as_ref().map(|(used, _)| used.clone());
        // The opened textures it draws with, beside the selected one, which
        // it retains under a name of its own.
        let opened = texture_descriptors_for_material(
            &RenderMaterialDescriptor {
                texture: None,
                ..material.clone()
            },
            &state.render_resources,
        )?;
        let perceived = material.validate().map_err(|error| {
            CsharpEngineServicesError::new(
                "CSHARP_AUTHORED_MATERIAL",
                format!("projected authored material is invalid: {error:?}"),
            )
        })?;
        Ok(self.install_material(BuiltMaterial {
            descriptor: material,
            textures: texture.into_iter().chain(opened).collect(),
            shader: shader.map(|(_, shader)| shader),
            held: resource_set(
                [request.texture.value, request.normal_map.value]
                    .into_iter()
                    .chain(material_shader_resources(request.shader))
                    .chain(material_water_resources(request.water)),
            ),
            perceived: perceived.map(|perceived| {
                (
                    "CSHARP_AUTHORED_MATERIAL",
                    format!("authored material is drawn as given: {perceived:?}"),
                )
            }),
        }))
    }

    fn create_terrain_layer_material(
        &mut self,
        request: NativeTerrainLayerMaterialRequest,
    ) -> Result<NativeMaterialHandle, CsharpEngineServicesError> {
        let invalid = |message: &str| {
            CsharpEngineServicesError::new("CSHARP_TERRAIN_LAYER_MATERIAL", message.to_owned())
        };
        let state = &self.call.state;
        let surface_material = |handle: NativeMaterialHandle| {
            let id = state
                .materials
                .get(&handle.value)
                .ok_or_else(|| invalid("a layer material handle is not live"))?;
            let descriptor = state
                .projector
                .resources()
                .materials
                .get(id)
                .ok_or_else(|| invalid("a layer material descriptor is not retained"))?;
            if descriptor.voxel_surface.is_none() || descriptor.terrain_layers.is_some() {
                return Err(invalid(
                    "every layer must be a voxel surface material without layers of its own",
                ));
            }
            Ok(descriptor.clone())
        };
        let mut material = surface_material(request.base)?;
        let handles = unsafe {
            crate::composition::borrowed_slice(
                request.layers,
                request.layers_len,
                "terrain layer materials",
            )
        }?;
        let layers = handles
            .iter()
            .map(|handle| {
                surface_material(*handle).map(|layer| {
                    render_model::MaterialTerrainLayerDescriptor {
                        voxel_surface: layer.voxel_surface.expect("checked above"),
                        normal_map: layer.normal_map,
                        color: Some(std::array::from_fn(|channel| {
                            layer.color[channel] * layer.texture_tint[channel]
                        })),
                        roughness: Some(layer.roughness),
                    }
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        // The layers' textures, and the base's shader, stay live while this
        // material holds them.
        let held = std::iter::once(request.base)
            .chain(handles.iter().copied())
            .flat_map(|handle| {
                state
                    .material_resources
                    .get(handle.value)
                    .into_iter()
                    .flatten()
                    .copied()
            })
            .collect();
        material.id = runtime_material_id(state.next_material);
        material.terrain_layers = Some(render_model::MaterialTerrainLayersDescriptor {
            layers,
            contrast: request.contrast,
        });
        let perceived = material.validate().map_err(|error| {
            invalid(&format!(
                "the terrain layer material is invalid ({error:?}): the contrast must be finite and above 0"
            ))
        })?;
        Ok(self.install_material(BuiltMaterial {
            descriptor: material,
            // The catalog has what the base and the layers draw with.
            textures: Vec::new(),
            shader: None,
            held,
            perceived: perceived.map(|perceived| {
                (
                    "CSHARP_TERRAIN_LAYER_MATERIAL",
                    format!(
                        "terrain layer material is drawn as given ({perceived:?}): 1 to 31 layers and a contrast of 1 or more are the range"
                    ),
                )
            }),
        }))
    }

    pub(super) fn set_cube_relief(
        &mut self,
        material: NativeMaterialHandle,
        relief: Option<svc_mesh::CubeRelief>,
    ) -> Result<(), CsharpEngineServicesError> {
        let state = &mut self.call.state;
        if !state.materials.contains_key(&material.value) {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_MATERIAL_HANDLE",
                "material handle is not live",
            ));
        }
        match relief {
            Some(relief) => {
                // Materials with equal ones share it.
                let known = (state.cube_reliefs.values()).find(|known| ***known == relief);
                let relief = known.cloned().unwrap_or_else(|| Arc::new(relief));
                state.cube_reliefs.insert(material.value, relief);
            }
            None => {
                state.cube_reliefs.remove(&material.value);
            }
        }
        Ok(())
    }

    /// The relief of the cubes of each slot whose material has one.
    pub(crate) fn cube_reliefs(
        &self,
        slots: impl IntoIterator<Item = (u16, u64)>,
    ) -> svc_mesh::Reliefs {
        let known = &self.call.state.cube_reliefs;
        svc_mesh::Reliefs::of(
            (slots.into_iter())
                .filter_map(|(slot, material)| Some((slot, known.get(&material)?.clone()))),
        )
    }

    pub(super) fn update_material(
        &mut self,
        request: NativeMaterialUpdateRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let handle = request.material.value;
        let id = self
            .call
            .state
            .materials
            .get(&handle)
            .cloned()
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_MATERIAL_HANDLE",
                    "material handle is not live",
                )
            })?;
        let built = self.build_material_as(id, request.replacement)?;
        self.retain_material(handle, built);
        Ok(())
    }

    pub(super) fn replace_material(
        &mut self,
        request: NativeMaterialUpdateRequest,
    ) -> Result<NativeMaterialHandle, CsharpEngineServicesError> {
        // A call keeps what it did, so the replacement is refused before the
        // prior material is released.
        let built = self.build_material(request.replacement)?;
        let relief = (self.call.state.cube_reliefs)
            .get(&request.material.value)
            .cloned();
        self.destroy_material(request.material)?;
        let material = self.install_material(built);
        (self.call.state.cube_reliefs).extend(relief.map(|relief| (material.value, relief)));
        Ok(material)
    }

    pub(super) fn destroy_material(
        &mut self,
        material: NativeMaterialHandle,
    ) -> Result<(), CsharpEngineServicesError> {
        let sink = self.diagnostics_sink.clone();
        let call = &mut self.call;
        let Some(id) = call.state.materials.remove(&material.value) else {
            // A successful replacement turns the prior generated owner into a
            // tombstone. Its later IDisposable release is normal teardown.
            return Ok(());
        };
        call.state.cube_reliefs.remove(&material.value);
        // What still names it draws the lit fallback (af8d922fc): slots and
        // surfaces name the catalog id, and a surface lets go of it without a
        // lookup (`release_for_engine_surface`). Material handles are never
        // reused (`next_material`).
        let state = &call.state;
        let appearances = state.material_appearances.get(&material.value).copied();
        let surfaces = state.engine_surface_materials.get(&material.value).copied();
        let meshes = state.generated_meshes.uses_material(material.value);
        if appearances.is_some() || surfaces.is_some() || meshes {
            warn_released_in_use(
                sink.as_ref(),
                "appearance",
                "CSHARP_MATERIAL_IN_USE",
                format!(
                    "material `{id}` is released while {} appearance(s), {} heightfield or water \
                     surface(s){} still draw with it; they draw the lit fallback",
                    appearances.unwrap_or(0),
                    surfaces.unwrap_or(0),
                    if meshes { " and generated meshes" } else { "" },
                ),
            );
        }
        let resources = call.state.projector.resources_mut();
        resources.materials.remove(&id);
        call.state.release_held(Holder::Material, material.value);
        call.reconcile_resources = true;
        Ok(())
    }
}

/// A projected controller whose target left the published snapshot cannot
fn runtime_material_id(handle: u64) -> String {
    format!("material/csharp-{handle}")
}

pub(crate) unsafe extern "C" fn create_material(
    context: *mut c_void,
    request: NativeMaterialRequest,
    result: *mut NativeMaterialHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.create_material(request),
    )
}

pub(crate) unsafe extern "C" fn create_terrain_layer_material(
    context: *mut c_void,
    request: *const NativeTerrainLayerMaterialRequest,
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
                bridge.create_terrain_layer_material(request)
            }
        },
    )
}

pub(crate) unsafe extern "C" fn set_cube_relief(
    context: *mut c_void,
    request: *const NativeCubeReliefRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| {
            let request = *request;
            let picture = borrowed_utf8(
                request.picture.bytes,
                request.picture.len,
                "cube relief picture",
            )?;
            let relief = cube_relief(picture, request.border, request.wear);
            bridge.set_cube_relief(request.material, relief)
        },
    )
}

pub(crate) unsafe extern "C" fn create_authored_material(
    context: *mut c_void,
    request: *const NativeAuthoredMaterialAppearanceRequest,
    result: *mut NativeMaterialHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| {
            let request = *request;
            let material_id = borrowed_utf8(
                request.material_id.bytes,
                request.material_id.len,
                "authored material id",
            )?;
            bridge.create_authored_material(request, material_id)
        },
    )
}

pub(crate) unsafe extern "C" fn update_material(
    context: *mut c_void,
    request: NativeMaterialUpdateRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.update_material(request),
    )
}

pub(crate) unsafe extern "C" fn replace_material(
    context: *mut c_void,
    request: NativeMaterialUpdateRequest,
    result: *mut NativeMaterialHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.replace_material(request),
    )
}

pub(crate) unsafe extern "C" fn destroy_material(
    context: *mut c_void,
    material: NativeMaterialHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.destroy_material(material),
    )
}

/// A material request's billboard shading, when it has one.
fn billboard_descriptor(
    value: NativeMaterialBillboard,
) -> Option<render_model::MaterialBillboardDescriptor> {
    use render_model::MaterialBillboardLighting as Lighting;
    let lighting = match value.lighting {
        NativeBillboardLighting::None => return None,
        NativeBillboardLighting::Flat => Lighting::Flat,
        NativeBillboardLighting::Dome => Lighting::Dome,
        NativeBillboardLighting::NormalMap => Lighting::NormalMap,
        NativeBillboardLighting::Height => Lighting::Height,
        NativeBillboardLighting::ColorHeight => Lighting::ColorHeight,
    };
    Some(render_model::MaterialBillboardDescriptor {
        lighting,
        normal_strength: value.normal_strength,
        normal_bias: value.normal_bias,
        size: [value.size.x, value.size.y],
        frame: [
            value.frame_min.x,
            value.frame_min.y,
            value.frame_max.x,
            value.frame_max.y,
        ],
        whole_texels: value.whole_texels,
        heading: value.heading,
        authored_facing: value.authored_facing,
    })
}

pub(super) fn render_material(id: String, color: NativeColor) -> RenderMaterialDescriptor {
    RenderMaterialDescriptor {
        color: native_color(color),
        ..RenderMaterialDescriptor::plain(id)
    }
}

/// The resources a material built from `request` names, as
/// [`material_descriptor`] resolves them: create, update and replace hold
/// exactly these.
fn material_request_resources(request: &NativeMaterialRequest) -> BTreeSet<u64> {
    resource_set(
        [
            request.texture.value,
            request.normal_map.value,
            request.emission_map.value,
            request.occlusion_map.value,
            request.orm_map.value,
        ]
        .into_iter()
        .chain(material_shader_resources(request.shader))
        .chain(material_water_resources(request.water)),
    )
}

/// A product shader and its textures; none without a shader.
fn material_shader_resources(
    shader: csharp_engine_abi::NativeMaterialShader,
) -> impl Iterator<Item = u64> {
    let named = if shader.shader.value == 0 {
        [0; 3]
    } else {
        [
            shader.shader.value,
            shader.texture_a.value,
            shader.texture_b.value,
        ]
    };
    named.into_iter()
}

/// A water surface's foam and ripple textures; none at depth scale 0.
fn material_water_resources(water: NativeMaterialWater) -> impl Iterator<Item = u64> {
    let named = if water.depth_scale == 0.0 {
        [0; 2]
    } else {
        [water.foam_texture.value, water.ripple_texture.value]
    };
    named.into_iter()
}

/// Destroys retired character bundle materials once neither any live
/// appearance nor any live character body's default materials still use them;
/// their internal textures are then freed by
/// [`release_unowned_internal_resources`].
pub(super) fn reap_retired_character_materials(state: &mut RuntimeAppearanceState) -> bool {
    if state.retired_character_materials.is_empty() {
        return false;
    }
    let unused: Vec<u64> = state
        .retired_character_materials
        .iter()
        .copied()
        .filter(|material| {
            !state.material_appearances.contains_key(material)
                && !state
                    .animated_default_materials
                    .values()
                    .any(|defaults| defaults.iter().any(|(_, m)| m == material))
        })
        .collect();
    if unused.is_empty() {
        return false;
    }
    for material in unused {
        state.retired_character_materials.remove(&material);
        if let Some(id) = state.materials.remove(&material) {
            state.projector.resources_mut().materials.remove(&id);
            state.release_held(Holder::Material, material);
        }
    }
    true
}

/// A product material, with what it asked for outside its range: drawn as
/// given, for the caller to warn of.
pub(super) fn material_descriptor(
    id: String,
    request: NativeMaterialRequest,
    resources: &RenderResourceRegistry,
) -> Result<(RenderMaterialDescriptor, Option<String>), CsharpEngineServicesError> {
    let texture = if request.texture.value == 0 {
        None
    } else {
        let resource = resources.get(request.texture.value).ok_or_else(|| {
            CsharpEngineServicesError::new("CSHARP_MATERIAL_TEXTURE", "unknown texture handle")
        })?;
        if resource.kind() != CsharpRenderResourceKind::Texture {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_MATERIAL_TEXTURE",
                "material texture must be an admitted texture resource",
            ));
        }
        Some(resource.asset_identity().to_owned())
    };
    let normal_map = normal_map_descriptor(resources, request.normal_map, request.normal_scale)?;
    let emission_map = map_texture(
        resources,
        request.emission_map,
        false,
        "CSHARP_MATERIAL_EMISSION_MAP",
        "a material's emission map must be an admitted texture resource",
    )?
    .map(|texture| render_model::MaterialEmissionMapDescriptor { texture });
    let both_occlusion_maps = request.occlusion_map.value != 0 && request.orm_map.value != 0;
    let occlusion_strength = if request.occlusion_strength == 0.0 {
        1.0
    } else {
        request.occlusion_strength
    };
    let occlusion_map = map_texture(
        resources,
        request.occlusion_map,
        true,
        "CSHARP_MATERIAL_OCCLUSION_MAP",
        "a material's occlusion map must be a texture opened with TextureColorSpace.Linear",
    )?
    .map(|texture| render_model::MaterialOcclusionMapDescriptor {
        texture,
        strength: occlusion_strength,
        roughness_metalness: false,
    })
    .or(map_texture(
        resources,
        request.orm_map,
        true,
        "CSHARP_MATERIAL_ORM_MAP",
        "a material's ORM map must be a texture opened with TextureColorSpace.Linear",
    )?
    .map(|texture| {
        render_model::MaterialOcclusionMapDescriptor::occlusion_roughness_metalness(
            texture,
            occlusion_strength,
        )
    }));
    let descriptor = RenderMaterialDescriptor {
        copy_of: None,
        texture_transform: texture_transform_descriptor(
            request.texture_scale,
            request.texture_offset,
        ),
        stochastic_tiling: (request.stochastic_tiling != 0.0).then_some(
            render_model::MaterialStochasticTilingDescriptor {
                contrast: request.stochastic_tiling,
            },
        ),
        terrain_layers: None,
        id,
        color: native_color(request.color),
        texture,
        roughness: request.roughness,
        metalness: request.metalness,
        texture_tint: native_color(request.texture_tint),
        emission_color: native_vec3_array(request.emission_color),
        emission_intensity: request.emission_intensity,
        uv_strategy: MaterialUvStrategy::Flat,
        alpha_mode: match request.alpha_mode {
            NativeMaterialAlphaMode::Opaque => MaterialAlphaModeDescriptor::Opaque,
            NativeMaterialAlphaMode::Mask => MaterialAlphaModeDescriptor::Mask {
                cutoff: request.alpha_cutoff,
            },
            NativeMaterialAlphaMode::Blend => MaterialAlphaModeDescriptor::Blend,
        },
        double_sided: request.double_sided,
        voxel_surface: None,
        normal_map,
        unlit: request.unlit,
        billboard: billboard_descriptor(request.billboard),
        flat_shading: request.flat_shading,
        keep_dry: request.keep_dry,
        sinks_under_snow: request.sinks_under_snow,
        wind: (request.wind_bend != 0.0 || request.wind_flutter != 0.0).then_some(
            render_model::MaterialWindDescriptor {
                bend: request.wind_bend,
                flutter: request.wind_flutter,
                bow: request.wind_bow,
            },
        ),
        foliage: request
            .foliage
            .leaves
            .then(|| render_model::MaterialFoliageDescriptor {
                transmission: native_vec3_array(request.foliage.transmission),
            }),
        water: water_descriptor(resources, request.water, request.normal_scale)?,
        translucent_shadow: request.translucent_shadow,
        shadow_transmission: native_vec3_array(request.shadow_transmission),
        refraction: request.refraction,
        screen_reflection: request.screen_reflection,
        emission_map,
        occlusion_map,
        triplanar: triplanar_descriptor(request.triplanar_sharpness),
        shader: material_shader(resources, request.shader)?.map(|(shader, _)| shader),
    };
    let perceived = descriptor.validate().map_err(|error| {
        CsharpEngineServicesError::new("CSHARP_MATERIAL", format!("material is invalid: {error:?}"))
    })?;
    let perceived = perceived
        .map(|error| format!("material is drawn as given: {error:?}"))
        .or_else(|| {
            both_occlusion_maps.then(|| {
                "a material takes an occlusion map or an ORM map; it draws with the occlusion map"
                    .to_owned()
            })
        });
    Ok((descriptor, perceived))
}

/// The water surface a request asks for: none at depth scale 0. Its foam
/// texture is any texture; its ripple texture a normal map opened with a
/// linear colour space.
fn water_descriptor(
    resources: &RenderResourceRegistry,
    water: NativeMaterialWater,
    ripple_scale: f32,
) -> Result<Option<render_model::MaterialWaterDescriptor>, CsharpEngineServicesError> {
    if water.depth_scale == 0.0 {
        return Ok(None);
    }
    let foam_texture = if water.foam_texture.value == 0 {
        None
    } else {
        Some(
            resources
                .get(water.foam_texture.value)
                .and_then(CsharpRenderResource::texture)
                .map(|texture| texture.id.clone())
                .ok_or_else(|| {
                    CsharpEngineServicesError::new(
                        "CSHARP_MATERIAL_WATER",
                        "a water material's foam texture must be a texture resource",
                    )
                })?,
        )
    };
    let ripple_texture = normal_map_descriptor(resources, water.ripple_texture, 1.0)
        .map_err(|_| {
            CsharpEngineServicesError::new(
                "CSHARP_MATERIAL_WATER",
                "a water material's ripple texture must be a texture opened with TextureColorSpace.Linear",
            )
        })?
        .map(|map| map.texture);
    Ok(Some(render_model::MaterialWaterDescriptor {
        shallow_color: [
            water.shallow_color.r,
            water.shallow_color.g,
            water.shallow_color.b,
        ],
        deep_color: [water.deep_color.r, water.deep_color.g, water.deep_color.b],
        depth_scale: water.depth_scale,
        shoreline_width: water.shoreline_width,
        foam_threshold: water.foam_threshold,
        foam_scroll: [water.foam_scroll.x, water.foam_scroll.y],
        normal_scroll_a: [water.normal_scroll_a.x, water.normal_scroll_a.y],
        normal_scroll_b: [water.normal_scroll_b.x, water.normal_scroll_b.y],
        wave_scale: water.wave_scale,
        foam_texture,
        ripple_texture,
        ripple_scale,
        absorption_color: [
            water.absorption_color.r,
            water.absorption_color.g,
            water.absorption_color.b,
        ],
        absorption_distance: water.absorption_distance,
        refraction: water.refraction,
    }))
}

fn authored_voxel_texture_version(surface: &VoxelSurfaceDescriptor) -> u32 {
    match &surface.mapping {
        VoxelSurfaceMappingDescriptor::Repeat {
            texture_version, ..
        }
        | VoxelSurfaceMappingDescriptor::Atlas {
            texture_version, ..
        } => *texture_version,
    }
}

fn retarget_voxel_surface(surface: &mut VoxelSurfaceDescriptor, texture_id: &str) {
    match &mut surface.mapping {
        VoxelSurfaceMappingDescriptor::Repeat { texture, .. }
        | VoxelSurfaceMappingDescriptor::Atlas { texture, .. } => {
            *texture = texture_id.to_owned();
        }
    }
}

/// A material map's texture (its retained asset identity), or none for
/// reference 0. `linear` requires a texture opened with a linear colour
/// space, as data maps are.
fn map_texture(
    resources: &RenderResourceRegistry,
    reference: NativeRenderResourceReference,
    linear: bool,
    code: &'static str,
    message: &'static str,
) -> Result<Option<String>, CsharpEngineServicesError> {
    if reference.value == 0 {
        return Ok(None);
    }
    let resource = resources
        .get(reference.value)
        .filter(|resource| {
            resource.texture().is_some_and(|texture| {
                !linear
                    || texture.payload.as_ref().is_some_and(|payload| {
                        payload.color_space == render_model::TextureColorSpace::Linear
                    })
            })
        })
        .ok_or_else(|| CsharpEngineServicesError::new(code, message))?;
    Ok(Some(resource.asset_identity().to_owned()))
}

/// A material's normal map: a texture opened as linear data, or none for
/// reference 0.
fn normal_map_descriptor(
    resources: &RenderResourceRegistry,
    reference: NativeRenderResourceReference,
    scale: f32,
) -> Result<Option<render_model::MaterialNormalMapDescriptor>, CsharpEngineServicesError> {
    if reference.value == 0 {
        return Ok(None);
    }
    let resource = resources
        .get(reference.value)
        .filter(|resource| {
            resource
                .texture()
                .and_then(|texture| texture.payload.as_ref())
                .is_some_and(|payload| {
                    payload.color_space == render_model::TextureColorSpace::Linear
                })
        })
        .ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_MATERIAL_NORMAL_MAP",
                "a material's normal map must be a texture opened with TextureColorSpace.Linear",
            )
        })?;
    Ok(Some(render_model::MaterialNormalMapDescriptor {
        texture: resource.asset_identity().to_owned(),
        scale,
    }))
}

/// A shader resource request's keywords: space separated, as a sorted set,
/// so one set opens one resource whatever its order.
///
/// # Safety
/// The slice must be valid for this call.
pub(super) unsafe fn shader_keywords(
    keywords: csharp_engine_abi::NativeUtf8Slice,
) -> Result<Vec<String>, CsharpEngineServicesError> {
    if keywords.len == 0 {
        return Ok(Vec::new());
    }
    // SAFETY: the caller keeps the slice valid for this call.
    let text = unsafe { borrowed_utf8(keywords.bytes, keywords.len, "shader keywords")? };
    let mut keywords: Vec<String> = text.split_whitespace().map(str::to_owned).collect();
    keywords.sort();
    keywords.dedup();
    Ok(keywords)
}

/// A material's product shader and its definition, or none for handle 0.
fn material_shader(
    resources: &RenderResourceRegistry,
    request: csharp_engine_abi::NativeMaterialShader,
) -> Result<
    Option<(
        render_model::MaterialShaderDescriptor,
        render_model::ShaderDescriptor,
    )>,
    CsharpEngineServicesError,
> {
    if request.shader.value == 0 {
        return Ok(None);
    }
    let shader = resources
        .get(request.shader.value)
        .and_then(|resource| resource.shader())
        .ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_MATERIAL_SHADER",
                "a material's shader must be a resource opened from a .wgsl file",
            )
        })?;
    let row = |value: csharp_engine_abi::NativeVec4| [value.x, value.y, value.z, value.w];
    let texture = |texture: csharp_engine_abi::NativeRenderResourceReference| {
        if texture.value == 0 {
            return Ok(None);
        }
        resources
            .get(texture.value)
            .and_then(CsharpRenderResource::texture)
            .map(|texture| Some(texture.id.clone()))
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_MATERIAL_SHADER",
                    "a material shader's textures must be texture resources",
                )
            })
    };
    let textures = [texture(request.texture_a)?, texture(request.texture_b)?];
    Ok(Some((
        render_model::MaterialShaderDescriptor {
            shader: shader.id.clone(),
            parameters: [
                row(request.parameter_0),
                row(request.parameter_1),
                row(request.parameter_2),
                row(request.parameter_3),
                row(request.parameter_4),
                row(request.parameter_5),
                row(request.parameter_6),
                row(request.parameter_7),
            ],
            textures,
            displacement_bound: request.displacement_bound,
            skinned: request.skinned,
        },
        shader,
    )))
}

/// Keep `shader` among the definitions published with the materials.
fn retain_shader_descriptor(
    shaders: &mut render_projection::ResourceList<render_model::ShaderDescriptor>,
    shader: render_model::ShaderDescriptor,
) {
    if !shaders.contains(&shader.id) {
        shaders.push(shader);
    }
}

/// The texture repeat and offset, or none for one unshifted repeat; a zero
/// scale component repeats once.
fn texture_transform_descriptor(
    scale: NativeVec2,
    offset: NativeVec2,
) -> Option<render_model::MaterialTextureTransformDescriptor> {
    let once = |value: f32| if value == 0.0 { 1.0 } else { value };
    let transform = render_model::MaterialTextureTransformDescriptor {
        scale: [once(scale.x), once(scale.y)],
        offset: [offset.x, offset.y],
    };
    (transform.scale != [1.0, 1.0] || transform.offset != [0.0, 0.0]).then_some(transform)
}

/// Triplanar sampling at this sharpness, or none for 0.
fn triplanar_descriptor(sharpness: f32) -> Option<render_model::MaterialTriplanarDescriptor> {
    (sharpness != 0.0).then_some(render_model::MaterialTriplanarDescriptor { sharpness })
}

/// One slot's per-instance parameters from a product's factors: a base
/// colour, texture tint and emission each override the material's when asked.
pub(super) fn mesh_material_parameters(
    factor: &NativeMeshMaterialFactors,
    code: &'static str,
    perceived: &mut bool,
) -> Result<MaterialInstanceParameters, CsharpEngineServicesError> {
    let base = factor.base_color;
    let tint = factor.texture_tint;
    let emissive = factor.emissive_factor;
    let value = MaterialInstanceParameters {
        base_color: factor
            .override_base_color
            .then_some([base.r, base.g, base.b, base.a]),
        texture_tint: if factor.override_texture_tint {
            [tint.r, tint.g, tint.b, tint.a]
        } else {
            [1.0; 4]
        },
        emission: factor
            .override_emission
            .then_some(MaterialInstanceEmission {
                color: [emissive.x, emissive.y, emissive.z],
                intensity: factor.emissive_strength,
            }),
    };
    *perceived |= value
        .validate()
        .map_err(|_| {
            CsharpEngineServicesError::new(
                code,
                "base colour, texture tint, emissive factor and emissive strength are finite",
            )
        })?
        .is_some();
    Ok(value)
}

/// What a product's mesh material factors outside their range are told.
pub(super) const MESH_FACTORS_PERCEIVED: &str = "mesh material factors are drawn as given: channels and emissive strength are not negative, and alphas are 0 to 1";

pub(super) fn texture_descriptors_for_material(
    material: &RenderMaterialDescriptor,
    resources: &RenderResourceRegistry,
) -> Result<Vec<TextureDescriptor>, CsharpEngineServicesError> {
    material
        .textures()
        .map(|identity| {
            resources
                .by_asset_identity(identity)
                .and_then(CsharpRenderResource::texture)
                .cloned()
                .ok_or_else(|| {
                    CsharpEngineServicesError::new(
                        "CSHARP_MATERIAL_TEXTURE",
                        "material texture descriptor is not retained",
                    )
                })
        })
        .collect()
}

/// A texture id names its content identity and sampling, so a retained
/// descriptor with the same id already carries the same facts.
pub(super) fn retain_texture_descriptor(
    textures: &mut render_projection::ResourceList<TextureDescriptor>,
    texture: TextureDescriptor,
) {
    if !textures.contains(&texture.id) {
        textures.push(texture);
    }
}
