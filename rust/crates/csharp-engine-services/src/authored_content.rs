use std::{collections::BTreeMap, ffi::c_void};

use crate::operation_diagnostics::{serve, Refusal, RefusalDiagnostic};
use crate::CsharpEngineServicesError;
use asset_catalog::{
    decode_catalog, AdmittedAssetCatalog, AssetCatalog, AssetContext, AtlasInset, AtlasPadding,
    AtlasRegionDefinition, CatalogEntry, CatalogResolveError, FallbackOutcome, FallbackVisual,
    MaterialAuthority, MaterialDefinition, MaterialStyle, RenderMaterial, ResolvedVoxelSurface,
    ResolvedVoxelSurfaceMapping, StructuralClass, TextureDefinition, TextureFilter, TextureWrap,
    UvStrategy, VoxelAlphaMode, VoxelAtlasDefinition, VoxelSurfaceBinding, VoxelSurfaceMapping,
    VoxelSurfaceResolutionError,
};
use core_assets::{AssetHash, AssetId, AssetKind, AssetReference, AssetVersionReq};
use csharp_engine_abi::*;
use render_model::RenderMaterialDescriptor;
use render_projection::project_catalog_material;

use crate::{
    composition::{borrowed_slice, borrowed_utf8},
    content::RuntimeContentBridge,
};

pub(crate) struct RuntimeAuthoredContentBridge {
    catalogs: BTreeMap<u64, AdmittedAssetCatalog>,
    next_catalog: u64,
    /// Backing of the latest borrowed authored-content result.
    borrowed: crate::operation_diagnostics::BorrowedResult,
    content: Option<*const RuntimeContentBridge>,
}
struct Text {
    values: Vec<String>,
}
impl Text {
    fn copy(&mut self, value: &str) -> NativeUtf8Slice {
        self.values.push(value.to_owned());
        let value = self.values.last().unwrap();
        NativeUtf8Slice {
            bytes: value.as_ptr(),
            len: value.len(),
        }
    }
}

struct CatalogBacking {
    _text: Text,
    entries: Vec<NativeAuthoredCatalogEntryReadout>,
    dependencies: Vec<NativeAuthoredCatalogDependencyReadout>,
    materials: Vec<NativeAuthoredMaterialReadout>,
    textures: Vec<NativeAuthoredTextureReadout>,
    voxel_atlases: Vec<NativeAuthoredVoxelAtlasReadout>,
    atlas_regions: Vec<NativeAuthoredAtlasRegionReadout>,
    voxel_surfaces: Vec<NativeAuthoredVoxelSurfaceReadout>,
}
struct ResolvedBacking {
    _text: Text,
    entry: Vec<NativeAuthoredCatalogEntryReadout>,
    dependencies: Vec<NativeAuthoredCatalogDependencyReadout>,
    materials: Vec<NativeAuthoredMaterialReadout>,
    textures: Vec<NativeAuthoredTextureReadout>,
    voxel_atlases: Vec<NativeAuthoredVoxelAtlasReadout>,
    atlas_regions: Vec<NativeAuthoredAtlasRegionReadout>,
    voxel_surfaces: Vec<NativeAuthoredVoxelSurfaceReadout>,
}
struct MaterialResolutionBacking {
    _text: Text,
    materials: Vec<NativeAuthoredMaterialReadout>,
    voxel_surfaces: Vec<NativeAuthoredVoxelSurfaceReadout>,
}
struct PayloadReadouts {
    materials: Vec<NativeAuthoredMaterialReadout>,
    textures: Vec<NativeAuthoredTextureReadout>,
    voxel_atlases: Vec<NativeAuthoredVoxelAtlasReadout>,
    atlas_regions: Vec<NativeAuthoredAtlasRegionReadout>,
    voxel_surfaces: Vec<NativeAuthoredVoxelSurfaceReadout>,
}
#[derive(Debug)]
enum AuthoredError {
    Simple {
        code: &'static str,
        message: String,
        source: String,
    },
}
impl From<CsharpEngineServicesError> for AuthoredError {
    fn from(error: CsharpEngineServicesError) -> Self {
        Self::Simple {
            code: error.code(),
            message: error.detail().to_owned(),
            source: String::new(),
        }
    }
}
impl From<AuthoredError> for Refusal {
    fn from(error: AuthoredError) -> Self {
        let AuthoredError::Simple {
            code,
            message,
            source,
        } = error;
        std::iter::once(RefusalDiagnostic {
            code: code.to_owned(),
            message,
            source,
        })
        .collect()
    }
}
impl AuthoredError {
    fn simple(message: impl Into<String>) -> Self {
        Self::Simple {
            code: "AUTHORED_CONTENT_INPUT",
            message: message.into(),
            source: "catalog".into(),
        }
    }
}

impl RuntimeAuthoredContentBridge {
    pub(crate) fn new() -> Self {
        Self {
            catalogs: BTreeMap::new(),
            next_catalog: 1,
            borrowed: Default::default(),
            content: None,
        }
    }
    pub(crate) fn bind_content(&mut self, content: &RuntimeContentBridge) {
        self.content = Some(content);
    }

    pub(crate) fn project_renderer_material(
        &self,
        catalog: NativeAuthoredCatalogHandle,
        material_id: &str,
    ) -> Result<RenderMaterialDescriptor, crate::CsharpEngineServicesError> {
        let material_id = AssetId::parse(material_id).map_err(|error| {
            crate::CsharpEngineServicesError::new(
                "CSHARP_AUTHORED_MATERIAL_ID",
                format!("authored material identity is invalid: {error:?}"),
            )
        })?;
        if material_id.kind() != AssetKind::Material {
            return Err(crate::CsharpEngineServicesError::new(
                "CSHARP_AUTHORED_MATERIAL_ID",
                "authored material projection requires a material asset id",
            ));
        }
        let catalog = self.catalogs.get(&catalog.value).ok_or_else(|| {
            crate::CsharpEngineServicesError::new(
                "CSHARP_AUTHORED_CATALOG_HANDLE",
                "authored material projection catalog handle is not live",
            )
        })?;
        project_catalog_material(catalog, &material_id).map_err(|error| {
            crate::CsharpEngineServicesError::new(
                "CSHARP_AUTHORED_MATERIAL_PROJECTION",
                format!("authored material could not be projected: {error:?}"),
            )
        })
    }
    fn retain(
        &mut self,
        catalog: AdmittedAssetCatalog,
    ) -> Result<NativeAuthoredCatalogHandle, AuthoredError> {
        let value = self.next_catalog;
        self.next_catalog = value + 1;
        self.catalogs.insert(value, catalog);
        Ok(NativeAuthoredCatalogHandle { value })
    }
    fn base_entries(
        entries: &[NativeAuthoredCatalogEntryInput],
        dependencies: &[NativeAuthoredCatalogDependencyInput],
    ) -> Result<(Vec<CatalogEntry>, BTreeMap<AssetId, usize>), AuthoredError> {
        let mut values = Vec::with_capacity(entries.len());
        for row in entries {
            let id = parse_id(row.id, "entry id").map_err(AuthoredError::simple)?;
            let mut entry = CatalogEntry::new(id, row.version);
            if row.has_hash {
                entry.hash =
                    Some(parse_hash(row.hash, "entry hash").map_err(AuthoredError::simple)?);
            }
            if row.has_source_path {
                entry.source_path = Some(
                    parse_text(row.source_path, "source path").map_err(AuthoredError::simple)?,
                );
            }
            if row.has_label {
                entry.label = Some(parse_text(row.label, "label").map_err(AuthoredError::simple)?);
            }
            values.push(entry);
        }
        let index = first_positions(values.iter().map(|entry| entry.id.clone()));
        for row in dependencies {
            let entry_id =
                parse_id(row.entry_id, "dependency entry id").map_err(AuthoredError::simple)?;
            let dependency = parse_reference_parts(
                row.reference_id,
                row.reference_version_kind,
                row.reference_version,
                row.reference_has_hash,
                row.reference_hash,
            )
            .map_err(AuthoredError::simple)?;
            let Some(&position) = index.get(&entry_id) else {
                return Err(AuthoredError::simple(
                    "dependency entry is absent from request",
                ));
            };
            values[position].dependencies.push(dependency);
        }
        Ok((values, index))
    }
    fn admit_payload_rows(
        &mut self,
        request: NativeAuthoredCatalogPayloadAdmitRequest,
    ) -> Result<NativeAuthoredCatalogHandle, AuthoredError> {
        let entries =
            unsafe { borrowed_slice(request.entries, request.entries_len, "catalog entries") }
                .map_err(|error| AuthoredError::simple(error.to_string()))?;
        let dependencies = unsafe {
            borrowed_slice(
                request.dependencies,
                request.dependencies_len,
                "catalog dependencies",
            )
        }
        .map_err(|error| AuthoredError::simple(error.to_string()))?;
        let materials = unsafe {
            borrowed_slice(
                request.materials,
                request.materials_len,
                "material payloads",
            )
        }
        .map_err(|error| AuthoredError::simple(error.to_string()))?;
        let textures =
            unsafe { borrowed_slice(request.textures, request.textures_len, "texture payloads") }
                .map_err(|error| AuthoredError::simple(error.to_string()))?;
        let atlases = unsafe {
            borrowed_slice(
                request.voxel_atlases,
                request.voxel_atlases_len,
                "voxel atlas payloads",
            )
        }
        .map_err(|error| AuthoredError::simple(error.to_string()))?;
        let regions = unsafe {
            borrowed_slice(
                request.atlas_regions,
                request.atlas_regions_len,
                "atlas region payloads",
            )
        }
        .map_err(|error| AuthoredError::simple(error.to_string()))?;
        let surfaces = unsafe {
            borrowed_slice(
                request.voxel_surfaces,
                request.voxel_surfaces_len,
                "voxel surface payloads",
            )
        }
        .map_err(|error| AuthoredError::simple(error.to_string()))?;
        // A payload row for an entry that already has one replaces it.
        let (mut values, index) = Self::base_entries(entries, dependencies)?;
        for row in materials {
            let id = parse_id(row.entry_id, "material entry id").map_err(AuthoredError::simple)?;
            let texture = parse_optional_reference(
                row.has_texture,
                row.texture_id,
                row.texture_version_kind,
                row.texture_version,
                row.texture_has_hash,
                row.texture_hash,
            )?;
            let entry = find_entry_mut(&mut values, &index, &id)?;
            entry.material = Some(MaterialDefinition {
                authority: MaterialAuthority {
                    solid: row.solid,
                    collidable: row.collidable,
                    occludes: row.occludes,
                    structural_class: structural_class(row.structural_class)?,
                },
                style: MaterialStyle {
                    color: rgba(row.color),
                    texture,
                    roughness: row.roughness,
                    texture_tint: rgba(row.texture_tint),
                    emission_color: rgba(row.emission_color),
                    emissive: row.emissive,
                    uv_strategy: uv_strategy(row.uv_strategy)?,
                    voxel_surface: None,
                },
            });
        }
        for row in textures {
            let id = parse_id(row.entry_id, "texture entry id").map_err(AuthoredError::simple)?;
            let entry = find_entry_mut(&mut values, &index, &id)?;
            entry.texture = Some(TextureDefinition {
                width: row.width,
                height: row.height,
                filter: texture_filter(row.filter)?,
                wrap: texture_wrap(row.wrap)?,
            });
        }
        for row in atlases {
            let id = parse_id(row.entry_id, "atlas entry id").map_err(AuthoredError::simple)?;
            let texture = parse_reference_parts(
                row.texture_id,
                row.texture_version_kind,
                row.texture_version,
                row.texture_has_hash,
                row.texture_hash,
            )
            .map_err(AuthoredError::simple)?;
            let entry = find_entry_mut(&mut values, &index, &id)?;
            entry.voxel_atlas = Some(VoxelAtlasDefinition {
                schema_version: row.schema_version,
                texture,
                regions: Vec::new(),
            });
        }
        // A region row for a region its atlas already has replaces it.
        let mut region_positions = BTreeMap::new();
        for row in regions {
            let atlas_id = parse_id(row.atlas_entry_id, "atlas region owner id")
                .map_err(AuthoredError::simple)?;
            let region_id = parse_text(row.id, "atlas region id").map_err(AuthoredError::simple)?;
            let entry = find_entry_mut(&mut values, &index, &atlas_id)?;
            let atlas = entry
                .voxel_atlas
                .as_mut()
                .ok_or_else(|| AuthoredError::simple("atlas region owner has no atlas payload"))?;
            let region = AtlasRegionDefinition {
                id: region_id.clone(),
                content_min: [row.content_min_x, row.content_min_y],
                content_extent: [row.content_extent_x, row.content_extent_y],
                padding: AtlasPadding {
                    left: row.padding_left,
                    right: row.padding_right,
                    bottom: row.padding_bottom,
                    top: row.padding_top,
                },
                inset: atlas_inset(row.inset)?,
            };
            match region_positions.entry((atlas_id, region_id)) {
                std::collections::btree_map::Entry::Occupied(position) => {
                    atlas.regions[*position.get()] = region;
                }
                std::collections::btree_map::Entry::Vacant(position) => {
                    position.insert(atlas.regions.len());
                    atlas.regions.push(region);
                }
            }
        }
        for row in surfaces {
            let id = parse_id(row.material_entry_id, "voxel surface material id")
                .map_err(AuthoredError::simple)?;
            let mapping = match row.mapping_kind {
                NativeAuthoredVoxelSurfaceMappingKind::Repeat => VoxelSurfaceMapping::Repeat {
                    texture: parse_reference_parts(
                        row.texture_id,
                        row.texture_version_kind,
                        row.texture_version,
                        row.texture_has_hash,
                        row.texture_hash,
                    )
                    .map_err(AuthoredError::simple)?,
                    tile_scale_cells: [row.tile_scale_x, row.tile_scale_y],
                    tile_origin_cells: [row.tile_origin_x, row.tile_origin_y],
                },
                NativeAuthoredVoxelSurfaceMappingKind::Atlas => VoxelSurfaceMapping::Atlas {
                    atlas: parse_reference_parts(
                        row.atlas_id,
                        row.atlas_version_kind,
                        row.atlas_version,
                        row.atlas_has_hash,
                        row.atlas_hash,
                    )
                    .map_err(AuthoredError::simple)?,
                    region: parse_text(row.region, "voxel surface region")
                        .map_err(AuthoredError::simple)?,
                    tile_scale_cells: [row.tile_scale_x, row.tile_scale_y],
                    tile_origin_cells: [row.tile_origin_x, row.tile_origin_y],
                },
            };
            let entry = find_entry_mut(&mut values, &index, &id)?;
            let material = entry.material.as_mut().ok_or_else(|| {
                AuthoredError::simple("voxel surface owner has no material payload")
            })?;
            material.style.voxel_surface = Some(VoxelSurfaceBinding {
                schema_version: row.schema_version,
                mapping,
                alpha_mode: voxel_alpha(row.alpha_mode, row.alpha_cutoff)?,
            });
        }
        self.retain(AdmittedAssetCatalog::trusted(AssetCatalog::from_entries(
            values,
        )))
    }
    fn admit_content(
        &mut self,
        reference: NativeContentReferenceHandle,
    ) -> Result<NativeAuthoredCatalogHandle, AuthoredError> {
        let content = unsafe {
            self.content
                .ok_or_else(|| AuthoredError::simple("authored content is not composed"))?
                .as_ref()
        }
        .ok_or_else(|| AuthoredError::simple("authored content is not composed"))?;
        let bytes = content
            .retained_bytes(reference)
            .ok_or_else(|| AuthoredError::simple("unknown content reference"))?;
        let text = std::str::from_utf8(&bytes)
            .map_err(|_| AuthoredError::simple("catalog content was not UTF-8"))?;
        let catalog = decode_catalog(text).map_err(|error| AuthoredError::Simple {
            code: "AUTHORED_CONTENT_CODEC",
            message: error.message,
            source: error.path,
        })?;
        self.retain(AdmittedAssetCatalog::trusted(catalog))
    }
    fn read_catalog(
        &mut self,
        handle: NativeAuthoredCatalogHandle,
    ) -> Option<NativeAuthoredCatalogReadoutResult> {
        let catalog = self.catalogs.get(&handle.value)?;
        let (backing, result) = catalog_result(catalog.catalog())?;
        self.borrowed.hold(backing);
        Some(result)
    }
    fn resolve(
        &mut self,
        request: NativeAuthoredCatalogResolveRequest,
    ) -> Result<NativeAuthoredResolvedEntryResult, AuthoredError> {
        let catalog = self
            .catalogs
            .get(&request.catalog.value)
            .ok_or_else(|| AuthoredError::simple("unknown catalog handle"))?;
        let reference = parse_reference_parts(
            request.reference_id,
            request.reference_version_kind,
            request.reference_version,
            request.reference_has_hash,
            request.reference_hash,
        )
        .map_err(AuthoredError::simple)?;
        let fallback_context = fallback_context(request.fallback_context)?;
        let (entry, outcome, use_fallback) = match catalog.catalog().resolve_reference(&reference) {
            Ok(entry) => (
                Some(entry.clone()),
                NativeAuthoredResolutionKind::Present,
                false,
            ),
            Err(CatalogResolveError::Missing { .. })
                if !request.required && !request.reference_has_hash =>
            {
                (None, NativeAuthoredResolutionKind::Missing, true)
            }
            Err(CatalogResolveError::Stale { .. })
                if !request.required && !request.reference_has_hash =>
            {
                (None, NativeAuthoredResolutionKind::Stale, true)
            }
            Err(CatalogResolveError::Missing { .. }) => {
                return Err(AuthoredError::Simple {
                    code: "AUTHORED_CONTENT_REQUIRED_REFERENCE_MISSING",
                    message: "required catalog reference is missing".into(),
                    source: reference.id().as_str().into(),
                });
            }
            Err(CatalogResolveError::Stale { .. }) => {
                return Err(AuthoredError::Simple {
                    code: "AUTHORED_CONTENT_REQUIRED_OR_HASHED_REFERENCE_STALE",
                    message: "required or hash-pinned catalog reference is stale".into(),
                    source: reference.id().as_str().into(),
                });
            }
        };
        let mut text = Text { values: vec![] };
        let mut dependencies = Vec::new();
        let mut rows = Vec::new();
        if let Some(entry) = entry.as_ref() {
            dependencies.extend(
                entry
                    .dependencies
                    .iter()
                    .map(|dependency| dependency_row(&mut text, entry, dependency)),
            );
            rows.push(entry_row(&mut text, entry));
        }
        let payloads = payload_rows(&mut text, entry.iter());
        let fallback = use_fallback.then(|| {
            fallback_row(
                &mut text,
                asset_catalog::fallback_for(reference.id().kind(), fallback_context),
            )
        });
        let no_fallback = NativeAuthoredFallbackReadout {
            outcome: NativeAuthoredFallbackOutcomeKind::Skip,
            visual: NativeAuthoredFallbackVisual::None,
            reason: text.copy(""),
        };
        let backing = ResolvedBacking {
            _text: text,
            entry: rows,
            dependencies,
            materials: payloads.materials,
            textures: payloads.textures,
            voxel_atlases: payloads.voxel_atlases,
            atlas_regions: payloads.atlas_regions,
            voxel_surfaces: payloads.voxel_surfaces,
        };
        let out = NativeAuthoredResolvedEntryResult {
            entry: backing.entry.as_ptr(),
            entry_len: backing.entry.len(),
            dependencies: backing.dependencies.as_ptr(),
            dependencies_len: backing.dependencies.len(),
            materials: backing.materials.as_ptr(),
            materials_len: backing.materials.len(),
            textures: backing.textures.as_ptr(),
            textures_len: backing.textures.len(),
            voxel_atlases: backing.voxel_atlases.as_ptr(),
            voxel_atlases_len: backing.voxel_atlases.len(),
            atlas_regions: backing.atlas_regions.as_ptr(),
            atlas_regions_len: backing.atlas_regions.len(),
            voxel_surfaces: backing.voxel_surfaces.as_ptr(),
            voxel_surfaces_len: backing.voxel_surfaces.len(),
            outcome,
            has_fallback: fallback.is_some(),
            fallback: fallback.unwrap_or(no_fallback),
        };
        self.borrowed.hold(backing);
        Ok(out)
    }
    fn resolve_material(
        &mut self,
        request: NativeAuthoredMaterialResolveRequest,
    ) -> Result<NativeAuthoredMaterialResolutionResult, AuthoredError> {
        let material_id =
            parse_id(request.material_id, "material id").map_err(AuthoredError::simple)?;
        if material_id.kind() != AssetKind::Material {
            return Err(AuthoredError::simple(
                "material resolution requires a material asset id",
            ));
        }
        let catalog = self
            .catalogs
            .get(&request.catalog.value)
            .ok_or_else(|| AuthoredError::simple("unknown catalog handle"))?;
        let entry = catalog
            .catalog()
            .get(&material_id)
            .ok_or_else(|| AuthoredError::simple("material asset is missing"))?;
        let material = entry
            .material
            .as_ref()
            .ok_or_else(|| AuthoredError::simple("asset has no material payload"))?;
        let render = catalog
            .catalog()
            .render_material(&material_id)
            .map_err(|error| voxel_resolution_error(error, material_id.as_str()))?;
        let mut text = Text { values: vec![] };
        let materials = vec![resolved_material_row(&mut text, entry, material, &render)];
        let voxel_surfaces = render
            .voxel_surface
            .as_ref()
            .map(|surface| resolved_surface_row(&mut text, entry, surface))
            .into_iter()
            .collect();
        let backing = MaterialResolutionBacking {
            _text: text,
            materials,
            voxel_surfaces,
        };
        let out = NativeAuthoredMaterialResolutionResult {
            materials: backing.materials.as_ptr(),
            materials_len: backing.materials.len(),
            voxel_surfaces: backing.voxel_surfaces.as_ptr(),
            voxel_surfaces_len: backing.voxel_surfaces.len(),
        };
        self.borrowed.hold(backing);
        Ok(out)
    }
}
fn catalog_result(
    catalog: &AssetCatalog,
) -> Option<(CatalogBacking, NativeAuthoredCatalogReadoutResult)> {
    let mut text = Text { values: vec![] };
    let mut dependencies = vec![];
    let entries = catalog
        .iter()
        .map(|entry| {
            for dependency in &entry.dependencies {
                dependencies.push(dependency_row(&mut text, entry, dependency));
            }
            entry_row(&mut text, entry)
        })
        .collect::<Vec<_>>();
    let payloads = payload_rows(&mut text, catalog.iter());
    let backing = CatalogBacking {
        _text: text,
        entries,
        dependencies,
        materials: payloads.materials,
        textures: payloads.textures,
        voxel_atlases: payloads.voxel_atlases,
        atlas_regions: payloads.atlas_regions,
        voxel_surfaces: payloads.voxel_surfaces,
    };
    let out = NativeAuthoredCatalogReadoutResult {
        entry_count: backing.entries.len() as u32,
        entries: backing.entries.as_ptr(),
        entries_len: backing.entries.len(),
        dependencies: backing.dependencies.as_ptr(),
        dependencies_len: backing.dependencies.len(),
        materials: backing.materials.as_ptr(),
        materials_len: backing.materials.len(),
        textures: backing.textures.as_ptr(),
        textures_len: backing.textures.len(),
        voxel_atlases: backing.voxel_atlases.as_ptr(),
        voxel_atlases_len: backing.voxel_atlases.len(),
        atlas_regions: backing.atlas_regions.as_ptr(),
        atlas_regions_len: backing.atlas_regions.len(),
        voxel_surfaces: backing.voxel_surfaces.as_ptr(),
        voxel_surfaces_len: backing.voxel_surfaces.len(),
    };
    Some((backing, out))
}
fn payload_rows<'a>(
    text: &mut Text,
    entries: impl IntoIterator<Item = &'a CatalogEntry>,
) -> PayloadReadouts {
    let mut result = PayloadReadouts {
        materials: vec![],
        textures: vec![],
        voxel_atlases: vec![],
        atlas_regions: vec![],
        voxel_surfaces: vec![],
    };
    for entry in entries {
        if let Some(material) = &entry.material {
            result.materials.push(material_row(text, entry, material));
            if let Some(surface) = &material.style.voxel_surface {
                result
                    .voxel_surfaces
                    .push(surface_row(text, entry, surface));
            }
        }
        if let Some(texture) = &entry.texture {
            result.textures.push(NativeAuthoredTextureReadout {
                entry_id: text.copy(entry.id.as_str()),
                width: texture.width,
                height: texture.height,
                filter: native_texture_filter(texture.filter),
                wrap: native_texture_wrap(texture.wrap),
            });
        }
        if let Some(atlas) = &entry.voxel_atlas {
            result.voxel_atlases.push(NativeAuthoredVoxelAtlasReadout {
                entry_id: text.copy(entry.id.as_str()),
                schema_version: atlas.schema_version,
                texture: native_reference(text, &atlas.texture),
            });
            result
                .atlas_regions
                .extend(
                    atlas
                        .regions
                        .iter()
                        .map(|region| NativeAuthoredAtlasRegionReadout {
                            atlas_entry_id: text.copy(entry.id.as_str()),
                            id: text.copy(&region.id),
                            content_min_x: region.content_min[0],
                            content_min_y: region.content_min[1],
                            content_extent_x: region.content_extent[0],
                            content_extent_y: region.content_extent[1],
                            padding_left: region.padding.left,
                            padding_right: region.padding.right,
                            padding_bottom: region.padding.bottom,
                            padding_top: region.padding.top,
                            inset: native_atlas_inset(region.inset),
                        }),
                );
        }
    }
    result
}
fn material_row(
    text: &mut Text,
    entry: &CatalogEntry,
    material: &MaterialDefinition,
) -> NativeAuthoredMaterialReadout {
    NativeAuthoredMaterialReadout {
        entry_id: text.copy(entry.id.as_str()),
        solid: material.authority.solid,
        collidable: material.authority.collidable,
        occludes: material.authority.occludes,
        structural_class: native_structural_class(material.authority.structural_class),
        color: native_color(material.style.color),
        has_texture: material.style.texture.is_some(),
        texture: material
            .style
            .texture
            .as_ref()
            .map(|value| native_reference(text, value))
            .unwrap_or_else(|| empty_reference(text)),
        roughness: material.style.roughness,
        texture_tint: native_color(material.style.texture_tint),
        emission_color: native_color(material.style.emission_color),
        emissive: material.style.emissive,
        uv_strategy: native_uv_strategy(material.style.uv_strategy),
        has_voxel_surface: material.style.voxel_surface.is_some(),
    }
}
fn resolved_material_row(
    text: &mut Text,
    entry: &CatalogEntry,
    material: &MaterialDefinition,
    render: &RenderMaterial,
) -> NativeAuthoredMaterialReadout {
    let collision = material.collision_projection();
    NativeAuthoredMaterialReadout {
        entry_id: text.copy(entry.id.as_str()),
        solid: collision.solid,
        collidable: collision.collidable,
        occludes: collision.occludes,
        structural_class: native_structural_class(collision.structural_class),
        color: native_color(render.color),
        has_texture: render.texture.is_some(),
        texture: render
            .texture
            .as_ref()
            .map(|value| native_reference(text, value))
            .unwrap_or_else(|| empty_reference(text)),
        roughness: render.roughness,
        texture_tint: native_color(render.texture_tint),
        emission_color: native_color(render.emission_color),
        emissive: render.emissive,
        uv_strategy: native_uv_strategy(render.uv_strategy),
        has_voxel_surface: render.voxel_surface.is_some(),
    }
}
fn surface_row(
    text: &mut Text,
    entry: &CatalogEntry,
    surface: &VoxelSurfaceBinding,
) -> NativeAuthoredVoxelSurfaceReadout {
    let (mapping_kind, texture, atlas, region, scale, origin) = match &surface.mapping {
        VoxelSurfaceMapping::Repeat {
            texture,
            tile_scale_cells,
            tile_origin_cells,
        } => (
            NativeAuthoredVoxelSurfaceMappingKind::Repeat,
            native_reference(text, texture),
            empty_reference(text),
            text.copy(""),
            *tile_scale_cells,
            *tile_origin_cells,
        ),
        VoxelSurfaceMapping::Atlas {
            atlas,
            region,
            tile_scale_cells,
            tile_origin_cells,
            ..
        } => (
            NativeAuthoredVoxelSurfaceMappingKind::Atlas,
            empty_reference(text),
            native_reference(text, atlas),
            text.copy(region),
            *tile_scale_cells,
            *tile_origin_cells,
        ),
    };
    NativeAuthoredVoxelSurfaceReadout {
        material_entry_id: text.copy(entry.id.as_str()),
        schema_version: surface.schema_version,
        mapping_kind,
        texture,
        atlas,
        region,
        tile_scale_x: scale[0],
        tile_scale_y: scale[1],
        tile_origin_x: origin[0],
        tile_origin_y: origin[1],
        alpha_mode: native_voxel_alpha_kind(surface.alpha_mode),
        alpha_cutoff: voxel_alpha_cutoff(surface.alpha_mode),
        has_resolved_mapping: false,
        resolved_texture_version: 0,
        resolved_atlas_version: 0,
        resolved_filter: NativeAuthoredTextureFilter::Nearest,
        resolved_wrap: NativeAuthoredTextureWrap::Clamp,
        resolved_texture: empty_reference(text),
        has_resolved_region: false,
        resolved_region_id: text.copy(""),
        resolved_region_min_x: 0,
        resolved_region_min_y: 0,
        resolved_region_extent_x: 0,
        resolved_region_extent_y: 0,
        resolved_region_padding_left: 0,
        resolved_region_padding_right: 0,
        resolved_region_padding_bottom: 0,
        resolved_region_padding_top: 0,
        resolved_region_inset: NativeAuthoredAtlasInset::HalfTexel,
    }
}
fn resolved_surface_row(
    text: &mut Text,
    entry: &CatalogEntry,
    resolved: &ResolvedVoxelSurface,
) -> NativeAuthoredVoxelSurfaceReadout {
    let (
        mapping_kind,
        texture,
        atlas,
        region,
        scale,
        origin,
        texture_version,
        atlas_version,
        resolved_region,
    ) = match &resolved.mapping {
        ResolvedVoxelSurfaceMapping::Repeat {
            texture,
            texture_version,
            tile_scale_cells,
            tile_origin_cells,
            ..
        } => (
            NativeAuthoredVoxelSurfaceMappingKind::Repeat,
            native_reference(text, texture),
            empty_reference(text),
            text.copy(""),
            *tile_scale_cells,
            *tile_origin_cells,
            *texture_version,
            0,
            None,
        ),
        ResolvedVoxelSurfaceMapping::Atlas {
            atlas,
            atlas_version,
            texture,
            texture_version,
            region,
            tile_scale_cells,
            tile_origin_cells,
            ..
        } => (
            NativeAuthoredVoxelSurfaceMappingKind::Atlas,
            native_reference(text, texture),
            native_reference(text, atlas),
            text.copy(&region.id),
            *tile_scale_cells,
            *tile_origin_cells,
            *texture_version,
            *atlas_version,
            Some(region),
        ),
    };
    let (has_region, region_id, min, extent, padding, inset) = match resolved_region {
        Some(region) => (
            true,
            text.copy(&region.id),
            region.content_min,
            region.content_extent,
            region.padding,
            native_atlas_inset(region.inset),
        ),
        None => (
            false,
            text.copy(""),
            [0, 0],
            [0, 0],
            AtlasPadding::ZERO,
            NativeAuthoredAtlasInset::HalfTexel,
        ),
    };
    NativeAuthoredVoxelSurfaceReadout {
        material_entry_id: text.copy(entry.id.as_str()),
        schema_version: resolved.schema_version,
        mapping_kind,
        texture,
        atlas,
        region,
        tile_scale_x: scale[0],
        tile_scale_y: scale[1],
        tile_origin_x: origin[0],
        tile_origin_y: origin[1],
        alpha_mode: native_voxel_alpha_kind(resolved.alpha_mode),
        alpha_cutoff: voxel_alpha_cutoff(resolved.alpha_mode),
        has_resolved_mapping: true,
        resolved_texture_version: texture_version,
        resolved_atlas_version: atlas_version,
        resolved_filter: native_texture_filter(resolved.filter),
        resolved_wrap: native_texture_wrap(resolved.wrap),
        resolved_texture: native_reference(
            text,
            match &resolved.mapping {
                ResolvedVoxelSurfaceMapping::Repeat { texture, .. } => texture,
                ResolvedVoxelSurfaceMapping::Atlas { texture, .. } => texture,
            },
        ),
        has_resolved_region: has_region,
        resolved_region_id: region_id,
        resolved_region_min_x: min[0],
        resolved_region_min_y: min[1],
        resolved_region_extent_x: extent[0],
        resolved_region_extent_y: extent[1],
        resolved_region_padding_left: padding.left,
        resolved_region_padding_right: padding.right,
        resolved_region_padding_bottom: padding.bottom,
        resolved_region_padding_top: padding.top,
        resolved_region_inset: inset,
    }
}
fn empty_reference(text: &mut Text) -> NativeAuthoredAssetReference {
    NativeAuthoredAssetReference {
        id: text.copy(""),
        version_kind: NativeAssetVersionRequirementKind::Any,
        version: 0,
        has_hash: false,
        hash: text.copy(""),
    }
}
fn native_color(value: asset_catalog::Rgba) -> NativeColor {
    NativeColor {
        r: value.r,
        g: value.g,
        b: value.b,
        a: value.a,
    }
}
fn native_structural_class(value: StructuralClass) -> NativeAuthoredStructuralClass {
    match value {
        StructuralClass::Decorative => NativeAuthoredStructuralClass::Decorative,
        StructuralClass::Solid => NativeAuthoredStructuralClass::Solid,
        StructuralClass::Structural => NativeAuthoredStructuralClass::Structural,
    }
}
fn native_uv_strategy(value: UvStrategy) -> NativeAuthoredUvStrategy {
    match value {
        UvStrategy::Flat => NativeAuthoredUvStrategy::Flat,
        UvStrategy::Planar => NativeAuthoredUvStrategy::Planar,
        UvStrategy::Atlas => NativeAuthoredUvStrategy::Atlas,
    }
}
fn native_texture_filter(value: TextureFilter) -> NativeAuthoredTextureFilter {
    match value {
        TextureFilter::Nearest => NativeAuthoredTextureFilter::Nearest,
        TextureFilter::Linear => NativeAuthoredTextureFilter::Linear,
        TextureFilter::NearestMipmapped => NativeAuthoredTextureFilter::NearestMipmapped,
    }
}
fn native_texture_wrap(value: TextureWrap) -> NativeAuthoredTextureWrap {
    match value {
        TextureWrap::Clamp => NativeAuthoredTextureWrap::Clamp,
        TextureWrap::Repeat => NativeAuthoredTextureWrap::Repeat,
    }
}
fn native_atlas_inset(value: AtlasInset) -> NativeAuthoredAtlasInset {
    match value {
        AtlasInset::HalfTexel => NativeAuthoredAtlasInset::HalfTexel,
    }
}
fn native_voxel_alpha_kind(value: VoxelAlphaMode) -> NativeAuthoredVoxelAlphaModeKind {
    match value {
        VoxelAlphaMode::Opaque => NativeAuthoredVoxelAlphaModeKind::Opaque,
        VoxelAlphaMode::Mask { .. } => NativeAuthoredVoxelAlphaModeKind::Mask,
        VoxelAlphaMode::Blend => NativeAuthoredVoxelAlphaModeKind::Blend,
    }
}
fn voxel_alpha_cutoff(value: VoxelAlphaMode) -> f32 {
    match value {
        VoxelAlphaMode::Mask { cutoff } => cutoff,
        _ => 0.0,
    }
}
fn fallback_row(text: &mut Text, value: FallbackOutcome) -> NativeAuthoredFallbackReadout {
    match value {
        FallbackOutcome::UseFallback { reason, visual } => NativeAuthoredFallbackReadout {
            outcome: NativeAuthoredFallbackOutcomeKind::UseFallback,
            visual: match visual {
                FallbackVisual::MagentaSquare => NativeAuthoredFallbackVisual::MagentaSquare,
                FallbackVisual::GreyMaterial => NativeAuthoredFallbackVisual::GreyMaterial,
            },
            reason: text.copy(reason),
        },
        FallbackOutcome::FailClosed { reason } => NativeAuthoredFallbackReadout {
            outcome: NativeAuthoredFallbackOutcomeKind::FailClosed,
            visual: NativeAuthoredFallbackVisual::None,
            reason: text.copy(reason),
        },
        FallbackOutcome::Skip { reason } => NativeAuthoredFallbackReadout {
            outcome: NativeAuthoredFallbackOutcomeKind::Skip,
            visual: NativeAuthoredFallbackVisual::None,
            reason: text.copy(reason),
        },
    }
}
fn voxel_resolution_error(error: VoxelSurfaceResolutionError, source: &str) -> AuthoredError {
    let (code, message) = match error {
        VoxelSurfaceResolutionError::MissingAsset => (
            "AUTHORED_CONTENT_VOXEL_SURFACE_MISSING_ASSET",
            "voxel surface references an asset absent from the catalog",
        ),
        VoxelSurfaceResolutionError::StaleReference => (
            "AUTHORED_CONTENT_VOXEL_SURFACE_STALE_REFERENCE",
            "voxel surface reference no longer satisfies its catalog pin",
        ),
        VoxelSurfaceResolutionError::MissingTextureDefinition => (
            "AUTHORED_CONTENT_VOXEL_SURFACE_MISSING_TEXTURE_DEFINITION",
            "voxel surface target has no texture definition",
        ),
        VoxelSurfaceResolutionError::MissingAtlasDefinition => (
            "AUTHORED_CONTENT_VOXEL_SURFACE_MISSING_ATLAS_DEFINITION",
            "voxel surface target has no atlas definition",
        ),
        VoxelSurfaceResolutionError::MissingAtlasRegion => (
            "AUTHORED_CONTENT_VOXEL_SURFACE_MISSING_ATLAS_REGION",
            "voxel surface atlas has no requested region",
        ),
    };
    AuthoredError::Simple {
        code,
        message: message.into(),
        source: source.into(),
    }
}
fn entry_row(text: &mut Text, entry: &CatalogEntry) -> NativeAuthoredCatalogEntryReadout {
    NativeAuthoredCatalogEntryReadout {
        id: text.copy(entry.id.as_str()),
        kind: native_kind(entry.kind()),
        version: entry.version,
        has_hash: entry.hash.is_some(),
        hash: text.copy(entry.hash.as_ref().map_or("", AssetHash::as_str)),
        has_source_path: entry.source_path.is_some(),
        source_path: text.copy(entry.source_path.as_deref().unwrap_or("")),
        has_label: entry.label.is_some(),
        label: text.copy(entry.label.as_deref().unwrap_or("")),
        dependency_count: u32::try_from(entry.dependencies.len()).unwrap_or(u32::MAX),
    }
}
fn dependency_row(
    text: &mut Text,
    entry: &CatalogEntry,
    reference: &AssetReference,
) -> NativeAuthoredCatalogDependencyReadout {
    NativeAuthoredCatalogDependencyReadout {
        entry_id: text.copy(entry.id.as_str()),
        reference: native_reference(text, reference),
    }
}
fn native_reference(text: &mut Text, value: &AssetReference) -> NativeAuthoredAssetReference {
    NativeAuthoredAssetReference {
        id: text.copy(value.id().as_str()),
        version_kind: match value.version() {
            AssetVersionReq::Any => NativeAssetVersionRequirementKind::Any,
            AssetVersionReq::Exact(_) => NativeAssetVersionRequirementKind::Exact,
            AssetVersionReq::AtLeast(_) => NativeAssetVersionRequirementKind::AtLeast,
        },
        version: match value.version() {
            AssetVersionReq::Any => 0,
            AssetVersionReq::Exact(v) | AssetVersionReq::AtLeast(v) => v,
        },
        has_hash: value.hash().is_some(),
        hash: text.copy(value.hash().map_or("", AssetHash::as_str)),
    }
}
fn native_kind(kind: AssetKind) -> NativeAssetKind {
    match kind {
        AssetKind::Material => NativeAssetKind::Material,
        AssetKind::StaticMesh => NativeAssetKind::StaticMesh,
        AssetKind::AnimatedMesh => NativeAssetKind::AnimatedMesh,
        AssetKind::Sprite => NativeAssetKind::Sprite,
        AssetKind::SpriteSheet => NativeAssetKind::SpriteSheet,
        AssetKind::Texture => NativeAssetKind::Texture,
        AssetKind::AudioClip => NativeAssetKind::AudioClip,
        AssetKind::Font => NativeAssetKind::Font,
        AssetKind::VoxelVolume => NativeAssetKind::VoxelVolume,
        AssetKind::VoxelObject => NativeAssetKind::VoxelObject,
        AssetKind::Script => NativeAssetKind::Script,
        AssetKind::Scene => NativeAssetKind::Scene,
    }
}
fn parse_text(value: NativeUtf8Slice, field: &'static str) -> Result<String, String> {
    let value = unsafe { borrowed_utf8(value.bytes, value.len, field) }
        .map_err(|error| error.to_string())?;
    Ok(value.to_owned())
}
fn parse_id(value: NativeUtf8Slice, field: &'static str) -> Result<AssetId, String> {
    AssetId::parse(&parse_text(value, field)?).map_err(|error| error.to_string())
}
fn parse_hash(value: NativeUtf8Slice, field: &'static str) -> Result<AssetHash, String> {
    AssetHash::parse(&parse_text(value, field)?).map_err(|error| error.to_string())
}
/// Each key's first position.
fn first_positions<K: Ord>(keys: impl IntoIterator<Item = K>) -> BTreeMap<K, usize> {
    let mut index = BTreeMap::new();
    for (position, key) in keys.into_iter().enumerate() {
        index.entry(key).or_insert(position);
    }
    index
}
fn find_entry_mut<'a>(
    values: &'a mut [CatalogEntry],
    index: &BTreeMap<AssetId, usize>,
    id: &AssetId,
) -> Result<&'a mut CatalogEntry, AuthoredError> {
    index
        .get(id)
        .map(|&position| &mut values[position])
        .ok_or_else(|| AuthoredError::simple("payload owner is absent from catalog entries"))
}
fn parse_optional_reference(
    present: bool,
    id: NativeUtf8Slice,
    version_kind: NativeAssetVersionRequirementKind,
    version: u32,
    has_hash: bool,
    hash: NativeUtf8Slice,
) -> Result<Option<AssetReference>, AuthoredError> {
    present
        .then(|| parse_reference_parts(id, version_kind, version, has_hash, hash))
        .transpose()
        .map_err(AuthoredError::simple)
}
fn rgba(value: NativeColor) -> asset_catalog::Rgba {
    asset_catalog::Rgba {
        r: value.r,
        g: value.g,
        b: value.b,
        a: value.a,
    }
}
fn structural_class(
    value: NativeAuthoredStructuralClass,
) -> Result<StructuralClass, AuthoredError> {
    match value {
        NativeAuthoredStructuralClass::Decorative => Ok(StructuralClass::Decorative),
        NativeAuthoredStructuralClass::Solid => Ok(StructuralClass::Solid),
        NativeAuthoredStructuralClass::Structural => Ok(StructuralClass::Structural),
    }
}
fn uv_strategy(value: NativeAuthoredUvStrategy) -> Result<UvStrategy, AuthoredError> {
    match value {
        NativeAuthoredUvStrategy::Flat => Ok(UvStrategy::Flat),
        NativeAuthoredUvStrategy::Planar => Ok(UvStrategy::Planar),
        NativeAuthoredUvStrategy::Atlas => Ok(UvStrategy::Atlas),
    }
}
fn texture_filter(value: NativeAuthoredTextureFilter) -> Result<TextureFilter, AuthoredError> {
    match value {
        NativeAuthoredTextureFilter::Nearest => Ok(TextureFilter::Nearest),
        NativeAuthoredTextureFilter::Linear => Ok(TextureFilter::Linear),
        NativeAuthoredTextureFilter::NearestMipmapped => Ok(TextureFilter::NearestMipmapped),
    }
}
fn texture_wrap(value: NativeAuthoredTextureWrap) -> Result<TextureWrap, AuthoredError> {
    match value {
        NativeAuthoredTextureWrap::Clamp => Ok(TextureWrap::Clamp),
        NativeAuthoredTextureWrap::Repeat => Ok(TextureWrap::Repeat),
    }
}
fn atlas_inset(value: NativeAuthoredAtlasInset) -> Result<AtlasInset, AuthoredError> {
    match value {
        NativeAuthoredAtlasInset::HalfTexel => Ok(AtlasInset::HalfTexel),
    }
}
fn voxel_alpha(
    value: NativeAuthoredVoxelAlphaModeKind,
    cutoff: f32,
) -> Result<VoxelAlphaMode, AuthoredError> {
    match value {
        NativeAuthoredVoxelAlphaModeKind::Opaque => Ok(VoxelAlphaMode::Opaque),
        NativeAuthoredVoxelAlphaModeKind::Mask => Ok(VoxelAlphaMode::Mask { cutoff }),
        NativeAuthoredVoxelAlphaModeKind::Blend => Ok(VoxelAlphaMode::Blend),
    }
}
fn fallback_context(value: NativeAuthoredFallbackContext) -> Result<AssetContext, AuthoredError> {
    match value {
        NativeAuthoredFallbackContext::DebugOverlay => Ok(AssetContext::DebugOverlay),
        NativeAuthoredFallbackContext::CosmeticSurface => Ok(AssetContext::CosmeticSurface),
        NativeAuthoredFallbackContext::CollisionCritical => Ok(AssetContext::CollisionCritical),
        NativeAuthoredFallbackContext::BackgroundDecoration => {
            Ok(AssetContext::BackgroundDecoration)
        }
    }
}
fn parse_reference_parts(
    id: NativeUtf8Slice,
    version_kind: NativeAssetVersionRequirementKind,
    version: u32,
    has_hash: bool,
    hash: NativeUtf8Slice,
) -> Result<AssetReference, String> {
    let version = match version_kind {
        NativeAssetVersionRequirementKind::Any => AssetVersionReq::Any,
        NativeAssetVersionRequirementKind::Exact => AssetVersionReq::Exact(version),
        NativeAssetVersionRequirementKind::AtLeast => AssetVersionReq::AtLeast(version),
    };
    Ok(AssetReference::new(
        parse_id(id, "asset reference id")?,
        version,
        if has_hash {
            Some(parse_hash(hash, "asset reference hash")?)
        } else {
            None
        },
    ))
}
pub(crate) fn api(bridge: &mut RuntimeAuthoredContentBridge) -> NativeAuthoredContentApi {
    NativeAuthoredContentApi {
        context: (bridge as *mut RuntimeAuthoredContentBridge).cast(),
        admit_catalog_from_content,
        admit_catalog_payload,
        destroy_catalog,
        read_catalog,
        resolve_reference,
        resolve_material,
    }
}
unsafe extern "C" fn admit_catalog_from_content(
    context: *mut c_void,
    request: *const NativeAuthoredCatalogFromContentRequest,
    result: *mut NativeAuthoredCatalogHandle,
    receipt_out: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        receipt_out,
        |bridge: &mut RuntimeAuthoredContentBridge| {
            let request = *request;
            bridge.admit_content(request.content)
        },
    )
}
unsafe extern "C" fn admit_catalog_payload(
    context: *mut c_void,
    request: *const NativeAuthoredCatalogPayloadAdmitRequest,
    result: *mut NativeAuthoredCatalogHandle,
    receipt_out: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        receipt_out,
        |bridge: &mut RuntimeAuthoredContentBridge| bridge.admit_payload_rows(*request),
    )
}
unsafe extern "C" fn destroy_catalog(
    context: *mut c_void,
    handle: NativeAuthoredCatalogHandle,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        receipt,
        |bridge: &mut RuntimeAuthoredContentBridge| {
            bridge
                .catalogs
                .remove(&handle.value)
                .map(drop)
                .ok_or_else(|| AuthoredError::simple("unknown catalog handle"))
        },
    )
}
unsafe extern "C" fn read_catalog(
    context: *mut c_void,
    handle: NativeAuthoredCatalogHandle,
    result: *mut NativeAuthoredCatalogReadoutResult,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        receipt,
        |bridge: &mut RuntimeAuthoredContentBridge| {
            bridge
                .read_catalog(handle)
                .ok_or_else(|| AuthoredError::simple("unknown catalog handle"))
        },
    )
}
unsafe extern "C" fn resolve_reference(
    context: *mut c_void,
    request: *const NativeAuthoredCatalogResolveRequest,
    result: *mut NativeAuthoredResolvedEntryResult,
    receipt_out: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        receipt_out,
        |bridge: &mut RuntimeAuthoredContentBridge| bridge.resolve(*request),
    )
}
unsafe extern "C" fn resolve_material(
    context: *mut c_void,
    request: *const NativeAuthoredMaterialResolveRequest,
    result: *mut NativeAuthoredMaterialResolutionResult,
    receipt_out: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        receipt_out,
        |bridge: &mut RuntimeAuthoredContentBridge| bridge.resolve_material(*request),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::composition::ABI_OK;
    use sha2::{Digest, Sha256};

    fn slice(value: &'static [u8]) -> NativeUtf8Slice {
        NativeUtf8Slice {
            bytes: value.as_ptr(),
            len: value.len(),
        }
    }

    fn pinned(id: &str, version: u32, hash: &str) -> core_assets::AssetReference {
        core_assets::AssetReference::new(
            AssetId::parse(id).unwrap(),
            core_assets::AssetVersionReq::Exact(version),
            Some(AssetHash::parse(hash).unwrap()),
        )
    }

    #[test]
    fn authored_repeat_and_atlas_materials_project_through_appearance() {
        let texture_hash = format!("{:x}", Sha256::digest(crate::appearance::tests::RGBA_PNG));
        let atlas_hash = "ab".repeat(32);
        let repeat_texture = pinned("texture/repeat", 2, &texture_hash);
        let atlas_texture = pinned("texture/atlas", 3, &texture_hash);
        let atlas = pinned("sprite-sheet/atlas", 4, &atlas_hash);
        let repeat_texture_entry = CatalogEntry::new(repeat_texture.id().clone(), 2)
            .with_hash(AssetHash::parse(&texture_hash).unwrap())
            .with_texture(TextureDefinition {
                width: 4,
                height: 4,
                filter: TextureFilter::Nearest,
                wrap: TextureWrap::Repeat,
            });
        let atlas_texture_entry = CatalogEntry::new(atlas_texture.id().clone(), 3)
            .with_hash(AssetHash::parse(&texture_hash).unwrap())
            .with_texture(TextureDefinition {
                width: 4,
                height: 4,
                filter: TextureFilter::Linear,
                wrap: TextureWrap::Clamp,
            });
        let atlas_entry = CatalogEntry::new(atlas.id().clone(), 4)
            .with_hash(AssetHash::parse(&atlas_hash).unwrap())
            .with_dependencies(vec![atlas_texture.clone()])
            .with_voxel_atlas(VoxelAtlasDefinition {
                schema_version: 1,
                texture: atlas_texture.clone(),
                regions: vec![AtlasRegionDefinition {
                    id: "tile".to_owned(),
                    content_min: [1, 1],
                    content_extent: [1, 1],
                    padding: AtlasPadding::ONE,
                    inset: AtlasInset::HalfTexel,
                }],
            });
        let mut repeat_style = MaterialStyle::flat(asset_catalog::Rgba::WHITE);
        repeat_style.texture = Some(repeat_texture.clone());
        repeat_style.voxel_surface = Some(VoxelSurfaceBinding {
            schema_version: 1,
            mapping: VoxelSurfaceMapping::Repeat {
                texture: repeat_texture.clone(),
                tile_scale_cells: [2.0, 3.0],
                tile_origin_cells: [-1.0, 4.0],
            },
            alpha_mode: VoxelAlphaMode::Mask { cutoff: 0.4 },
        });
        let repeat_material = CatalogEntry::new(AssetId::parse("material/repeat").unwrap(), 1)
            .with_hash(AssetHash::parse(&"cd".repeat(32)).unwrap())
            .with_dependencies(vec![repeat_texture])
            .with_material(MaterialDefinition {
                authority: MaterialAuthority {
                    solid: true,
                    collidable: true,
                    occludes: true,
                    structural_class: StructuralClass::Structural,
                },
                style: repeat_style,
            });
        let mut atlas_style = MaterialStyle::flat(asset_catalog::Rgba::WHITE);
        atlas_style.texture = Some(atlas_texture);
        atlas_style.uv_strategy = UvStrategy::Atlas;
        atlas_style.voxel_surface = Some(VoxelSurfaceBinding {
            schema_version: 1,
            mapping: VoxelSurfaceMapping::Atlas {
                atlas: atlas.clone(),
                region: "tile".to_owned(),
                tile_scale_cells: [5.0, 6.0],
                tile_origin_cells: [7.0, 8.0],
            },
            alpha_mode: VoxelAlphaMode::Blend,
        });
        let atlas_material = CatalogEntry::new(AssetId::parse("material/atlas").unwrap(), 1)
            .with_hash(AssetHash::parse(&"ef".repeat(32)).unwrap())
            .with_dependencies(vec![atlas])
            .with_material(MaterialDefinition {
                authority: MaterialAuthority {
                    solid: true,
                    collidable: true,
                    occludes: true,
                    structural_class: StructuralClass::Structural,
                },
                style: atlas_style,
            });
        let admitted = AdmittedAssetCatalog::admit(AssetCatalog::from_entries(vec![
            repeat_material,
            atlas_material,
            atlas_entry,
            repeat_texture_entry,
            atlas_texture_entry,
        ]))
        .expect("authored material catalog");
        let mut authored = RuntimeAuthoredContentBridge::new();
        authored.catalogs.insert(1, admitted);
        authored.next_catalog = 2;

        let mut content = BTreeMap::new();
        content.insert(
            "pattern.png".to_owned(),
            crate::ContentBytes::from(crate::appearance::tests::RGBA_PNG),
        );
        content.insert(
            "ground.wgsl".to_owned(),
            crate::ContentBytes::from(
                &b"#import rusty::types::Surface
#import rusty::shade::standard_shade

fn shade(surface: Surface) -> vec4<f32> {
    return standard_shade(surface);
}
"[..],
            ),
        );
        let mut appearance = crate::appearance::RuntimeAppearanceBridge::new(
            render_projection::RuntimeAppearanceCatalog::default(),
            content,
        );
        appearance.bind_authored_content(&authored);
        appearance.begin_call();
        let context = (&mut appearance as *mut crate::appearance::RuntimeAppearanceBridge).cast();
        let mut texture = NativeRenderResourceInfo::default();
        assert_eq!(
            unsafe {
                crate::appearance::open_render_resource(
                    context,
                    &crate::appearance::tests::resource_request("pattern.png"),
                    &mut texture,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        // The atlas material's normal map: the same PNG opened as data.
        let mut normal_request = crate::appearance::tests::resource_request("pattern.png");
        normal_request.color_space = NativeTextureColorSpace::Linear;
        let mut normal = NativeRenderResourceInfo::default();
        assert_eq!(
            unsafe {
                crate::appearance::open_render_resource(
                    context,
                    &normal_request,
                    &mut normal,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        // The repeat material is shaded by a product's own shader.
        let mut shader = NativeRenderResourceInfo::default();
        assert_eq!(
            unsafe {
                crate::appearance::open_render_resource(
                    context,
                    &crate::appearance::tests::resource_request("ground.wgsl"),
                    &mut shader,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(appearance.preparation_batch(), 0);
        let mut handles = Vec::new();
        for material_id in [b"material/repeat".as_slice(), b"material/atlas".as_slice()] {
            let atlas = material_id == b"material/atlas";
            let request = NativeAuthoredMaterialAppearanceRequest {
                shader: csharp_engine_abi::NativeMaterialShader {
                    shader: NativeRenderResourceReference {
                        value: if atlas { 0 } else { shader.handle.value },
                    },
                    ..Default::default()
                },
                water: Default::default(),
                triplanar_sharpness: 0.0,
                catalog: NativeAuthoredCatalogHandle { value: 1 },
                material_id: NativeUtf8Slice {
                    bytes: material_id.as_ptr(),
                    len: material_id.len(),
                },
                texture: NativeRenderResourceReference {
                    value: texture.handle.value,
                },
                normal_map: NativeRenderResourceReference {
                    value: if atlas { normal.handle.value } else { 0 },
                },
                normal_scale: 0.75,
            };
            let mut material = NativeMaterialHandle::default();
            assert_eq!(
                unsafe {
                    crate::appearance::create_authored_material(
                        context,
                        &request,
                        &mut material,
                        std::ptr::null_mut(),
                    )
                },
                ABI_OK
            );
            handles.push(material);
        }
        // Its shader compiles with this call's batch, as any material's
        // does, and so does the layered material's below, which is shaded
        // as its base is.
        assert_eq!(appearance.preparation_batch(), 1);
        let compiles = |appearance: &mut crate::appearance::RuntimeAppearanceBridge| {
            std::mem::take(&mut appearance.staged_mut().unwrap().reconcile_resources)
        };
        assert!(compiles(&mut appearance));
        // The atlas material as terrain layer 1 over the repeat material.
        let layered = |layers: &[NativeMaterialHandle], contrast: f32| {
            let mut material = NativeMaterialHandle::default();
            let mut error = unsafe { std::mem::zeroed::<NativeOperationErrorReceipt>() };
            let status = unsafe {
                crate::appearance::create_terrain_layer_material(
                    context,
                    &NativeTerrainLayerMaterialRequest {
                        base: handles[0],
                        layers: layers.as_ptr(),
                        layers_len: layers.len(),
                        contrast,
                    },
                    &mut material,
                    &mut error,
                )
            };
            (status, material)
        };
        // A dead layer handle and a contrast at or below 0 or NaN are
        // refused; a layer count outside 1 to 31 or a contrast under 1 is
        // drawn as given (render-model's material tests).
        for (layers, contrast) in [
            (vec![handles[1]], -1.0),
            (vec![handles[1]], 0.0),
            (vec![handles[1]], f32::NAN),
            (vec![NativeMaterialHandle { value: 999 }], 1.0),
        ] {
            assert_eq!(layered(&layers, contrast).0, 0, "{layers:?} {contrast}");
        }
        assert!(!compiles(&mut appearance), "a refused one compiles nothing");
        let (status, _) = layered(&[handles[1]], 4.0);
        assert_eq!(status, ABI_OK);
        assert!(compiles(&mut appearance));
        let (status, _) = layered(&[handles[1]], 0.5);
        assert_eq!(status, ABI_OK, "a soft contrast is drawn");
        assert_eq!(
            unsafe {
                crate::appearance::publish_appearance_snapshot(
                    context,
                    std::ptr::null(),
                    0,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let call = appearance.take_staged_call();
        let frame = call
            .outputs
            .iter()
            .find_map(|output| match output {
                crate::appearance::RuntimeAppearanceCallOutput::Frame(frame) => Some(frame),
                _ => None,
            })
            .expect("appearance frame");
        let textures = frame
            .ops
            .iter()
            .filter_map(|operation| match operation {
                render_model::RenderDiff::DefineTexture { texture } => Some(texture),
                _ => None,
            })
            .collect::<Vec<_>>();
        let materials = frame
            .ops
            .iter()
            .filter_map(|operation| match operation {
                render_model::RenderDiff::DefineMaterial { material } => Some(material),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!((textures.len(), materials.len()), (3, 4));
        let layers = materials
            .iter()
            .find_map(|material| material.terrain_layers.as_ref())
            .expect("the terrain layer material");
        assert_eq!(layers.contrast, 4.0);
        assert!(matches!(
            &layers.layers[..],
            [layer] if matches!(layer.voxel_surface.mapping,
                render_model::VoxelSurfaceMappingDescriptor::Atlas { .. })
                && layer.normal_map.as_ref().is_some_and(|map| map.scale == 0.75)
        ));
        let materials = materials
            .into_iter()
            .filter(|material| material.terrain_layers.is_none())
            .collect::<Vec<_>>();
        let mapped = materials
            .iter()
            .find_map(|material| material.normal_map.as_ref())
            .expect("the atlas material's normal map");
        assert_eq!(mapped.scale, 0.75);
        assert!(textures.iter().any(|texture| texture.id == mapped.texture
            && texture.payload.as_ref().map(|payload| payload.color_space)
                == Some(render_model::TextureColorSpace::Linear)));
        assert!(textures.iter().any(|texture| texture.filter
            == render_model::TextureFilter::Nearest
            && texture.wrap == render_model::TextureWrap::Repeat
            && texture.identity.as_deref() == Some(format!("sha256:{texture_hash}").as_str())));
        assert!(textures.iter().any(|texture| texture.filter
            == render_model::TextureFilter::Linear
            && texture.wrap == render_model::TextureWrap::Clamp));
        assert!(materials.iter().any(|material| matches!(
            material
                .voxel_surface
                .as_ref()
                .map(|surface| &surface.mapping),
            Some(render_model::VoxelSurfaceMappingDescriptor::Repeat {
                tile_scale_cells: [2.0, 3.0],
                tile_origin_cells: [-1.0, 4.0],
                ..
            })
        )));
        assert!(materials.iter().any(|material| matches!(
            material.voxel_surface.as_ref().map(|surface| &surface.mapping),
            Some(render_model::VoxelSurfaceMappingDescriptor::Atlas {
                region,
                tile_scale_cells: [5.0, 6.0],
                tile_origin_cells: [7.0, 8.0],
                ..
            }) if region.id == "tile"
        )));
        assert!(textures.iter().any(|texture| texture.filter
            == render_model::TextureFilter::Nearest
            && texture.wrap == render_model::TextureWrap::Clamp
            && texture.payload.as_ref().map(|payload| payload.color_space)
                == Some(render_model::TextureColorSpace::Linear)));
        for material in materials {
            let texture_id = material.texture.as_ref().expect("material texture");
            let surface = material.voxel_surface.as_ref().expect("voxel surface");
            assert_eq!(surface.texture(), texture_id);
            assert!(textures.iter().any(|texture| &texture.id == texture_id));
        }
    }

    #[test]
    fn admits_and_resolves_a_retained_content_catalog() {
        use std::collections::BTreeMap;

        let source = AssetCatalog::from_entries(vec![CatalogEntry::new(
            AssetId::parse("scene/test").unwrap(),
            2,
        )
        .with_hash(AssetHash::parse("aabb").unwrap())
        .with_label("Test")]);
        let canonical = asset_catalog::encode_catalog(&source).unwrap().into_bytes();
        let mut resources = BTreeMap::new();
        resources.insert(
            "catalog.json".to_owned(),
            crate::ContentBytes::from(canonical),
        );
        let mut content = RuntimeContentBridge::new(resources);
        let content_api = crate::content::api(&mut content);
        let mut reference = NativeContentReferenceHandle::default();
        assert_eq!(
            unsafe {
                (content_api.open_reference)(
                    content_api.context,
                    &NativeContentOpenRequest {
                        path: slice(b"catalog.json"),
                    },
                    &mut reference,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );

        let mut bridge = RuntimeAuthoredContentBridge::new();
        bridge.bind_content(&content);
        let api = super::api(&mut bridge);

        let mut from_content = NativeAuthoredCatalogHandle::default();
        let mut receipt = crate::operation_diagnostics::empty_receipt();
        assert_eq!(
            unsafe {
                (api.admit_catalog_from_content)(
                    api.context,
                    &NativeAuthoredCatalogFromContentRequest { content: reference },
                    &mut from_content,
                    &mut receipt,
                )
            },
            ABI_OK
        );
        assert_eq!(receipt.diagnostics_len, 0);
        let mut readout = NativeAuthoredCatalogReadoutResult {
            entry_count: 0,
            entries: std::ptr::null(),
            entries_len: 0,
            dependencies: std::ptr::null(),
            dependencies_len: 0,
            materials: std::ptr::null(),
            materials_len: 0,
            textures: std::ptr::null(),
            textures_len: 0,
            voxel_atlases: std::ptr::null(),
            voxel_atlases_len: 0,
            atlas_regions: std::ptr::null(),
            atlas_regions_len: 0,
            voxel_surfaces: std::ptr::null(),
            voxel_surfaces_len: 0,
        };
        assert_eq!(
            unsafe {
                (api.read_catalog)(
                    api.context,
                    from_content,
                    &mut readout,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(readout.entry_count, 1);
        assert_eq!(
            unsafe {
                std::str::from_utf8_unchecked(std::slice::from_raw_parts(
                    (*readout.entries).id.bytes,
                    (*readout.entries).id.len,
                ))
            },
            "scene/test"
        );
        let mut resolved = NativeAuthoredResolvedEntryResult {
            entry: std::ptr::null(),
            entry_len: 0,
            dependencies: std::ptr::null(),
            dependencies_len: 0,
            materials: std::ptr::null(),
            materials_len: 0,
            textures: std::ptr::null(),
            textures_len: 0,
            voxel_atlases: std::ptr::null(),
            voxel_atlases_len: 0,
            atlas_regions: std::ptr::null(),
            atlas_regions_len: 0,
            voxel_surfaces: std::ptr::null(),
            voxel_surfaces_len: 0,
            outcome: NativeAuthoredResolutionKind::Present,
            has_fallback: false,
            fallback: NativeAuthoredFallbackReadout {
                outcome: NativeAuthoredFallbackOutcomeKind::Skip,
                visual: NativeAuthoredFallbackVisual::None,
                reason: NativeUtf8Slice {
                    bytes: std::ptr::null(),
                    len: 0,
                },
            },
        };
        assert_eq!(
            unsafe {
                (api.resolve_reference)(
                    api.context,
                    &NativeAuthoredCatalogResolveRequest {
                        catalog: from_content,
                        reference_id: slice(b"scene/test"),
                        reference_version_kind: NativeAssetVersionRequirementKind::Exact,
                        reference_version: 2,
                        reference_has_hash: true,
                        reference_hash: slice(b"aabb"),
                        required: true,
                        fallback_context: NativeAuthoredFallbackContext::CosmeticSurface,
                    },
                    &mut resolved,
                    &mut receipt,
                )
            },
            ABI_OK
        );
        assert_eq!(resolved.entry_len, 1);
        assert_eq!(resolved.outcome, NativeAuthoredResolutionKind::Present);
        assert!(!resolved.has_fallback);
        let mut missing = resolved;
        assert_eq!(
            unsafe {
                (api.resolve_reference)(
                    api.context,
                    &NativeAuthoredCatalogResolveRequest {
                        catalog: from_content,
                        reference_id: slice(b"scene/missing"),
                        reference_version_kind: NativeAssetVersionRequirementKind::Any,
                        reference_version: 0,
                        reference_has_hash: false,
                        reference_hash: slice(b""),
                        required: false,
                        fallback_context: NativeAuthoredFallbackContext::CosmeticSurface,
                    },
                    &mut missing,
                    &mut receipt,
                )
            },
            ABI_OK
        );
        assert_eq!(missing.outcome, NativeAuthoredResolutionKind::Missing);
        assert!(missing.has_fallback);
        assert_eq!(missing.entry_len, 0);
        assert_eq!(
            unsafe {
                (api.resolve_reference)(
                    api.context,
                    &NativeAuthoredCatalogResolveRequest {
                        catalog: from_content,
                        reference_id: slice(b"scene/missing"),
                        reference_version_kind: NativeAssetVersionRequirementKind::Any,
                        reference_version: 0,
                        reference_has_hash: true,
                        reference_hash: slice(b"deadbeef"),
                        required: false,
                        fallback_context: NativeAuthoredFallbackContext::CosmeticSurface,
                    },
                    &mut missing,
                    &mut receipt,
                )
            },
            0
        );
        assert_eq!(
            unsafe {
                (api.resolve_reference)(
                    api.context,
                    &NativeAuthoredCatalogResolveRequest {
                        catalog: from_content,
                        reference_id: slice(b"scene/missing"),
                        reference_version_kind: NativeAssetVersionRequirementKind::Any,
                        reference_version: 0,
                        reference_has_hash: false,
                        reference_hash: slice(b""),
                        required: true,
                        fallback_context: NativeAuthoredFallbackContext::CosmeticSurface,
                    },
                    &mut missing,
                    &mut receipt,
                )
            },
            0
        );
        assert_eq!(
            unsafe { (api.destroy_catalog)(api.context, from_content, std::ptr::null_mut()) },
            ABI_OK
        );
        assert_eq!(
            unsafe {
                (content_api.destroy_reference)(
                    content_api.context,
                    reference,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
    }

    #[test]
    fn admits_and_projects_complete_payload_catalog_through_one_owner() {
        fn color(r: f32, g: f32, b: f32, a: f32) -> NativeColor {
            NativeColor { r, g, b, a }
        }
        fn reference(
            id: &'static [u8],
            hash: &'static [u8],
        ) -> (
            NativeUtf8Slice,
            NativeAssetVersionRequirementKind,
            u32,
            bool,
            NativeUtf8Slice,
        ) {
            (
                slice(id),
                NativeAssetVersionRequirementKind::Exact,
                1,
                true,
                slice(hash),
            )
        }

        let entries = [
            NativeAuthoredCatalogEntryInput {
                id: slice(b"material/stone"),
                version: 1,
                has_hash: true,
                hash: slice(b"aabb"),
                has_source_path: false,
                source_path: slice(b""),
                has_label: true,
                label: slice(b"Stone"),
            },
            NativeAuthoredCatalogEntryInput {
                id: slice(b"texture/stone"),
                version: 1,
                has_hash: true,
                hash: slice(b"ccdd"),
                has_source_path: false,
                source_path: slice(b""),
                has_label: false,
                label: slice(b""),
            },
            NativeAuthoredCatalogEntryInput {
                id: slice(b"sprite-sheet/stone"),
                version: 1,
                has_hash: true,
                hash: slice(b"eeff"),
                has_source_path: false,
                source_path: slice(b""),
                has_label: false,
                label: slice(b""),
            },
        ];
        let dependencies = [
            NativeAuthoredCatalogDependencyInput {
                entry_id: slice(b"material/stone"),
                reference_id: slice(b"texture/stone"),
                reference_version_kind: NativeAssetVersionRequirementKind::Exact,
                reference_version: 1,
                reference_has_hash: true,
                reference_hash: slice(b"ccdd"),
            },
            NativeAuthoredCatalogDependencyInput {
                entry_id: slice(b"material/stone"),
                reference_id: slice(b"sprite-sheet/stone"),
                reference_version_kind: NativeAssetVersionRequirementKind::Exact,
                reference_version: 1,
                reference_has_hash: true,
                reference_hash: slice(b"eeff"),
            },
            NativeAuthoredCatalogDependencyInput {
                entry_id: slice(b"sprite-sheet/stone"),
                reference_id: slice(b"texture/stone"),
                reference_version_kind: NativeAssetVersionRequirementKind::Exact,
                reference_version: 1,
                reference_has_hash: true,
                reference_hash: slice(b"ccdd"),
            },
        ];
        let (texture_id, texture_version_kind, texture_version, texture_has_hash, texture_hash) =
            reference(b"texture/stone", b"ccdd");
        let stone = NativeAuthoredMaterialInput {
            entry_id: slice(b"material/stone"),
            solid: true,
            collidable: true,
            occludes: true,
            structural_class: NativeAuthoredStructuralClass::Solid,
            color: color(0.5, 0.5, 0.5, 1.0),
            has_texture: true,
            texture_id,
            texture_version_kind,
            texture_version,
            texture_has_hash,
            texture_hash,
            roughness: 1.0,
            texture_tint: color(1.0, 1.0, 1.0, 1.0),
            emission_color: color(0.0, 0.0, 0.0, 1.0),
            emissive: 0.0,
            uv_strategy: NativeAuthoredUvStrategy::Atlas,
        };
        // A repeated payload row replaces the earlier one for its entry.
        let materials = [
            NativeAuthoredMaterialInput {
                color: color(0.1, 0.1, 0.1, 1.0),
                ..stone
            },
            stone,
        ];
        let textures = [NativeAuthoredTextureInput {
            entry_id: slice(b"texture/stone"),
            width: 16,
            height: 16,
            filter: NativeAuthoredTextureFilter::Linear,
            wrap: NativeAuthoredTextureWrap::Clamp,
        }];
        let atlases = [NativeAuthoredVoxelAtlasInput {
            entry_id: slice(b"sprite-sheet/stone"),
            schema_version: 1,
            texture_id,
            texture_version_kind,
            texture_version,
            texture_has_hash,
            texture_hash,
        }];
        let region = NativeAuthoredAtlasRegionInput {
            atlas_entry_id: slice(b"sprite-sheet/stone"),
            id: slice(b"stone"),
            content_min_x: 2,
            content_min_y: 2,
            content_extent_x: 8,
            content_extent_y: 8,
            padding_left: 1,
            padding_right: 1,
            padding_bottom: 1,
            padding_top: 1,
            inset: NativeAuthoredAtlasInset::HalfTexel,
        };
        // A repeated region row replaces the earlier rectangle, which would
        // otherwise overlap it.
        let regions = [
            NativeAuthoredAtlasRegionInput {
                content_min_x: 4,
                content_min_y: 4,
                content_extent_x: 6,
                content_extent_y: 6,
                ..region
            },
            region,
        ];
        let (atlas_id, atlas_version_kind, atlas_version, atlas_has_hash, atlas_hash) =
            reference(b"sprite-sheet/stone", b"eeff");
        let surfaces = [NativeAuthoredVoxelSurfaceInput {
            material_entry_id: slice(b"material/stone"),
            schema_version: 1,
            mapping_kind: NativeAuthoredVoxelSurfaceMappingKind::Atlas,
            texture_id: slice(b""),
            texture_version_kind: NativeAssetVersionRequirementKind::Any,
            texture_version: 0,
            texture_has_hash: false,
            texture_hash: slice(b""),
            atlas_id,
            atlas_version_kind,
            atlas_version,
            atlas_has_hash,
            atlas_hash,
            region: slice(b"stone"),
            tile_scale_x: 1.0,
            tile_scale_y: 1.0,
            tile_origin_x: 0.0,
            tile_origin_y: 0.0,
            alpha_mode: NativeAuthoredVoxelAlphaModeKind::Opaque,
            alpha_cutoff: 0.0,
        }];
        let mut bridge = RuntimeAuthoredContentBridge::new();
        let api = super::api(&mut bridge);
        let request = NativeAuthoredCatalogPayloadAdmitRequest {
            entries: entries.as_ptr(),
            entries_len: entries.len(),
            dependencies: dependencies.as_ptr(),
            dependencies_len: dependencies.len(),
            materials: materials.as_ptr(),
            materials_len: materials.len(),
            textures: textures.as_ptr(),
            textures_len: textures.len(),
            voxel_atlases: atlases.as_ptr(),
            voxel_atlases_len: atlases.len(),
            atlas_regions: regions.as_ptr(),
            atlas_regions_len: regions.len(),
            voxel_surfaces: surfaces.as_ptr(),
            voxel_surfaces_len: surfaces.len(),
        };
        let mut catalog = NativeAuthoredCatalogHandle::default();
        let mut receipt = crate::operation_diagnostics::empty_receipt();
        assert_eq!(
            unsafe {
                (api.admit_catalog_payload)(api.context, &request, &mut catalog, &mut receipt)
            },
            ABI_OK
        );
        let mut readout = NativeAuthoredCatalogReadoutResult {
            entry_count: 0,
            entries: std::ptr::null(),
            entries_len: 0,
            dependencies: std::ptr::null(),
            dependencies_len: 0,
            materials: std::ptr::null(),
            materials_len: 0,
            textures: std::ptr::null(),
            textures_len: 0,
            voxel_atlases: std::ptr::null(),
            voxel_atlases_len: 0,
            atlas_regions: std::ptr::null(),
            atlas_regions_len: 0,
            voxel_surfaces: std::ptr::null(),
            voxel_surfaces_len: 0,
        };
        assert_eq!(
            unsafe { (api.read_catalog)(api.context, catalog, &mut readout, std::ptr::null_mut()) },
            ABI_OK
        );
        assert_eq!(
            (
                readout.entry_count,
                readout.materials_len,
                readout.textures_len,
                readout.voxel_atlases_len,
                readout.atlas_regions_len,
                readout.voxel_surfaces_len
            ),
            (3, 1, 1, 1, 1, 1)
        );
        assert_eq!(unsafe { (*readout.materials).color.r }, 0.5);
        let region = unsafe { *readout.atlas_regions };
        assert_eq!(
            (
                region.content_min_x,
                region.content_min_y,
                region.content_extent_x,
                region.content_extent_y
            ),
            (2, 2, 8, 8)
        );
        let material_request = NativeAuthoredMaterialResolveRequest {
            catalog,
            material_id: slice(b"material/stone"),
        };
        let mut material = NativeAuthoredMaterialResolutionResult {
            materials: std::ptr::null(),
            materials_len: 0,
            voxel_surfaces: std::ptr::null(),
            voxel_surfaces_len: 0,
        };
        assert_eq!(
            unsafe {
                (api.resolve_material)(api.context, &material_request, &mut material, &mut receipt)
            },
            ABI_OK
        );
        assert_eq!(
            (material.materials_len, material.voxel_surfaces_len),
            (1, 1)
        );
        assert!(unsafe { (*material.voxel_surfaces).has_resolved_mapping });
        assert!(unsafe { (*material.voxel_surfaces).has_resolved_region });
        assert_eq!(
            unsafe { (*material.voxel_surfaces).resolved_texture_version },
            1
        );
        assert_eq!(
            unsafe { (*material.voxel_surfaces).resolved_atlas_version },
            1
        );
        assert_eq!(
            unsafe {
                std::str::from_utf8_unchecked(std::slice::from_raw_parts(
                    (*material.voxel_surfaces).resolved_texture.id.bytes,
                    (*material.voxel_surfaces).resolved_texture.id.len,
                ))
            },
            "texture/stone"
        );
        assert_eq!(
            unsafe {
                std::str::from_utf8_unchecked(std::slice::from_raw_parts(
                    (*material.voxel_surfaces).resolved_region_id.bytes,
                    (*material.voxel_surfaces).resolved_region_id.len,
                ))
            },
            "stone"
        );
        assert_eq!(
            unsafe { (api.destroy_catalog)(api.context, catalog, std::ptr::null_mut()) },
            ABI_OK
        );
    }
}
