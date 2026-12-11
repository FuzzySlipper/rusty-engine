use std::collections::{BTreeMap, BTreeSet};

use core_assets::{AssetId, AssetKind};
use core_space::MAX_VOXEL_COORDINATE_ABS;
use sha2::{Digest, Sha256};

use crate::{
    VoxelAsset, VoxelAssetBounds, VoxelAssetMaterialBinding, VoxelAssetMaterialMapping,
    VoxelRepresentationKind, VOXEL_ASSET_SCHEMA_VERSION,
};

/// Most voxels one asset or frame may represent. Resolving expands every run
/// into a cell, so this keeps a short file from asking for an allocation no
/// later limit sees in time.
pub const MAX_REPRESENTED_VOXELS: usize = 1_000_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoxelAssetDiagnostic {
    pub code: &'static str,
    pub path: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoxelAssetError {
    diagnostics: Vec<VoxelAssetDiagnostic>,
}

impl VoxelAssetError {
    pub fn diagnostics(&self) -> &[VoxelAssetDiagnostic] {
        &self.diagnostics
    }

    fn one(code: &'static str, path: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            diagnostics: vec![diagnostic(code, path, message)],
        }
    }
}

impl std::fmt::Display for VoxelAssetError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let first = self
            .diagnostics
            .first()
            .expect("voxel asset error always has a diagnostic");
        write!(
            formatter,
            "{} at {}: {}",
            first.code, first.path, first.message
        )
    }
}

impl std::error::Error for VoxelAssetError {}

/// Decodes a voxel asset as written, with the identities it states. Runtime
/// content is trusted: nothing is checked, canonicalized or hashed again;
/// the tools that wrote it used [`decode_voxel_asset`] or
/// [`with_computed_content_hash`].
pub fn decode_trusted_voxel_asset(input: &str) -> Result<VoxelAsset, VoxelAssetError> {
    let mut deserializer = serde_json::Deserializer::from_str(input);
    let asset: VoxelAsset =
        serde_path_to_error::deserialize(&mut deserializer).map_err(|error| {
            VoxelAssetError::one(
                "voxelAsset.decode",
                json_path(&error.path().to_string()),
                error.inner().to_string(),
            )
        })?;
    deserializer.end().map_err(|error| {
        VoxelAssetError::one(
            "voxelAsset.decode",
            "$",
            format!(
                "{} at line {}, column {}",
                error,
                error.line(),
                error.column()
            ),
        )
    })?;
    Ok(asset)
}

/// Decodes a voxel asset for the tools that write them: checks it,
/// canonicalizes it and refuses stated identities that do not match.
pub fn decode_voxel_asset(input: &str) -> Result<VoxelAsset, VoxelAssetError> {
    let asset = decode_trusted_voxel_asset(input)?;
    validate_voxel_asset(&asset)?;
    let mut canonical = asset;
    canonicalize(&mut canonical);
    verify_stated_identities(canonical)
}

/// Serialize an asset as it is. Every asset the Engine holds came from
/// [`decode_voxel_asset`] or [`with_computed_content_hash`], which already
/// checked and canonicalized it and computed its identities.
pub fn encode_voxel_asset(asset: &VoxelAsset) -> Result<String, VoxelAssetError> {
    let mut encoded = serde_json::to_string_pretty(asset)
        .map_err(|error| VoxelAssetError::one("voxelAsset.encode", "$", error.to_string()))?;
    encoded.push('\n');
    Ok(encoded)
}

/// Canonicalize the asset and compute its voxel-data and content identities.
///
/// This is where a voxel asset's identities change. Decode verifies a file's
/// stated identities once; encode, resolve and queries reuse the stored
/// identities rather than recomputing them.
pub fn with_computed_content_hash(mut asset: VoxelAsset) -> Result<VoxelAsset, VoxelAssetError> {
    asset.voxel_data_hash.clear();
    asset.content_hash.clear();
    let diagnostics = semantic_diagnostics(&asset);
    if !diagnostics.is_empty() {
        return Err(VoxelAssetError { diagnostics });
    }
    canonicalize(&mut asset);
    asset.content_hash = canonical_content_hash(&asset);
    asset.voxel_data_hash = crate::frame::canonical_runs_hash(&asset.representation.sparse_runs);
    Ok(asset)
}

/// Compute a decoded asset's identities once and refuse a file whose stated
/// identities do not match its content.
///
/// Content files can be edited by hand or written back by tooling and
/// reloaded, and every later consumer keys caches and expected-hash guards on
/// the stored identities, so they are checked here where the file enters.
fn verify_stated_identities(mut asset: VoxelAsset) -> Result<VoxelAsset, VoxelAssetError> {
    let stated_voxel_data_hash = std::mem::take(&mut asset.voxel_data_hash);
    let stated_content_hash = std::mem::take(&mut asset.content_hash);
    let content_hash = canonical_content_hash(&asset);
    let voxel_data_hash = crate::frame::canonical_runs_hash(&asset.representation.sparse_runs);
    let mut diagnostics = Vec::new();
    if stated_voxel_data_hash != voxel_data_hash {
        diagnostics.push(diagnostic(
            "voxelAsset.voxelDataHashMismatch",
            "voxelDataHash",
            "voxelDataHash does not match canonical sparse occupancy",
        ));
    }
    if stated_content_hash != content_hash {
        diagnostics.push(diagnostic(
            "voxelAsset.contentHashMismatch",
            "contentHash",
            "contentHash does not match the canonical semantic asset",
        ));
    }
    if !diagnostics.is_empty() {
        return Err(VoxelAssetError { diagnostics });
    }
    asset.voxel_data_hash = voxel_data_hash;
    asset.content_hash = content_hash;
    Ok(asset)
}

/// Recompute only the content identity of an asset whose voxel occupancy is
/// unchanged, keeping its stored voxel-data identity.
pub(crate) fn with_recomputed_content_hash(
    mut asset: VoxelAsset,
) -> Result<VoxelAsset, VoxelAssetError> {
    let voxel_data_hash = std::mem::take(&mut asset.voxel_data_hash);
    asset.content_hash.clear();
    let diagnostics = semantic_diagnostics(&asset);
    if !diagnostics.is_empty() {
        return Err(VoxelAssetError { diagnostics });
    }
    canonicalize(&mut asset);
    asset.content_hash = canonical_content_hash(&asset);
    asset.voxel_data_hash = voxel_data_hash;
    Ok(asset)
}

/// Check an asset's structure and the shape of its stored identities.
///
/// The identities themselves are not recomputed: decode verifies them once
/// where a file enters, and [`with_computed_content_hash`] computes them when
/// content changes.
pub fn validate_voxel_asset(asset: &VoxelAsset) -> Result<(), VoxelAssetError> {
    let mut diagnostics = semantic_diagnostics(asset);
    if !valid_sha256(&asset.voxel_data_hash) {
        diagnostics.push(diagnostic(
            "voxelAsset.voxelDataHashMismatch",
            "voxelDataHash",
            "voxelDataHash must be `sha256:` followed by 64 lowercase hexadecimal digits",
        ));
    }
    if !valid_sha256(&asset.content_hash) {
        diagnostics.push(diagnostic(
            "voxelAsset.contentHashMismatch",
            "contentHash",
            "contentHash must be `sha256:` followed by 64 lowercase hexadecimal digits",
        ));
    }
    if diagnostics.is_empty() {
        Ok(())
    } else {
        Err(VoxelAssetError { diagnostics })
    }
}

fn semantic_diagnostics(asset: &VoxelAsset) -> Vec<VoxelAssetDiagnostic> {
    let mut diagnostics = Vec::new();
    if asset.schema_version != VOXEL_ASSET_SCHEMA_VERSION {
        diagnostics.push(diagnostic(
            "voxelAsset.unsupportedSchema",
            "schemaVersion",
            format!(
                "expected schema {VOXEL_ASSET_SCHEMA_VERSION}, found {}",
                asset.schema_version
            ),
        ));
    }
    match AssetId::parse(&asset.asset_id) {
        Ok(id) if id.kind() == AssetKind::VoxelVolume => {}
        Ok(id) => diagnostics.push(diagnostic(
            "voxelAsset.invalidAssetId",
            "assetId",
            format!("expected voxel-volume identity, found {}", id.kind()),
        )),
        Err(error) => diagnostics.push(diagnostic(
            "voxelAsset.invalidAssetId",
            "assetId",
            error.to_string(),
        )),
    }
    validate_grid(asset, &mut diagnostics);
    let output_materials = validate_material_map(&asset.material_map, &mut diagnostics);
    let palette_materials = validate_material_palette(&asset.material_palette, &mut diagnostics);
    for slot in output_materials.difference(&palette_materials) {
        diagnostics.push(diagnostic(
            "voxelAsset.unknownMaterial",
            "materialMap",
            format!("voxel material {slot} has no materialPalette binding"),
        ));
    }
    validate_provenance(asset, &mut diagnostics);
    validate_sparse_runs(asset, &palette_materials, &mut diagnostics);
    diagnostics
}

fn validate_material_palette(
    bindings: &[VoxelAssetMaterialBinding],
    diagnostics: &mut Vec<VoxelAssetDiagnostic>,
) -> BTreeSet<u16> {
    if bindings.is_empty() {
        diagnostics.push(diagnostic(
            "voxelAsset.invalidMaterialBinding",
            "materialPalette",
            "materialPalette must not be empty",
        ));
    }
    let mut slots = BTreeSet::new();
    for (index, binding) in bindings.iter().enumerate() {
        if binding.material_slot == 0 || !slots.insert(binding.material_slot) {
            diagnostics.push(diagnostic(
                "voxelAsset.duplicateMaterialBinding",
                format!("materialPalette[{index}].materialSlot"),
                "material slots must be unique and nonzero",
            ));
        }
        match AssetId::parse(&binding.material_asset_id) {
            Ok(id) if id.kind() == AssetKind::Material => {}
            Ok(id) => diagnostics.push(diagnostic(
                "voxelAsset.invalidMaterialReference",
                format!("materialPalette[{index}].materialAssetId"),
                format!("expected material identity, found {}", id.kind()),
            )),
            Err(error) => diagnostics.push(diagnostic(
                "voxelAsset.invalidMaterialReference",
                format!("materialPalette[{index}].materialAssetId"),
                error.to_string(),
            )),
        }
        if let Some(name) = &binding.display_name {
            validate_string(
                name,
                format!("materialPalette[{index}].displayName"),
                diagnostics,
            );
        }
    }
    slots
}

fn validate_grid(asset: &VoxelAsset, diagnostics: &mut Vec<VoxelAssetDiagnostic>) {
    if !asset.grid.cell_size.is_finite() || asset.grid.cell_size <= 0.0 {
        diagnostics.push(diagnostic(
            "voxelAsset.invalidGrid",
            "grid.cellSize",
            "cellSize must be finite and greater than zero",
        ));
    }
    if asset
        .grid
        .origin
        .iter()
        .any(|coordinate| coordinate.unsigned_abs() > MAX_VOXEL_COORDINATE_ABS as u64)
    {
        diagnostics.push(diagnostic(
            "voxelAsset.resourceLimit",
            "grid.origin",
            format!("origin coordinates must stay within +/-{MAX_VOXEL_COORDINATE_ABS} cells"),
        ));
    }
    if asset
        .bounds
        .min
        .iter()
        .zip(asset.bounds.max)
        .any(|(min, max)| *min > max)
    {
        diagnostics.push(diagnostic(
            "voxelAsset.invalidBounds",
            "bounds",
            "inclusive bounds require min <= max on every axis",
        ));
    }
}

fn validate_material_map(
    mappings: &[VoxelAssetMaterialMapping],
    diagnostics: &mut Vec<VoxelAssetDiagnostic>,
) -> BTreeSet<u16> {
    if mappings.is_empty() {
        diagnostics.push(diagnostic(
            "voxelAsset.invalidMaterialMapping",
            "materialMap",
            "materialMap must not be empty",
        ));
    }
    let mut source_slots = BTreeSet::new();
    let mut output_slots = BTreeSet::new();
    for (index, mapping) in mappings.iter().enumerate() {
        if !source_slots.insert(mapping.source_material_slot) {
            diagnostics.push(diagnostic(
                "voxelAsset.duplicateMaterialMapping",
                format!("materialMap[{index}].sourceMaterialSlot"),
                "source material slots must be unique",
            ));
        }
        if mapping.voxel_material_slot == 0 {
            diagnostics.push(diagnostic(
                "voxelAsset.invalidMaterialMapping",
                format!("materialMap[{index}].voxelMaterialSlot"),
                "voxel material slots must be nonzero",
            ));
        } else {
            output_slots.insert(mapping.voxel_material_slot);
        }
        if let Some(name) = &mapping.source_material_name {
            validate_string(
                name,
                format!("materialMap[{index}].sourceMaterialName"),
                diagnostics,
            );
        }
    }
    output_slots
}

fn validate_provenance(asset: &VoxelAsset, diagnostics: &mut Vec<VoxelAssetDiagnostic>) {
    validate_string(
        &asset.provenance.source_path,
        "provenance.sourcePath",
        diagnostics,
    );
    validate_string(
        &asset.provenance.converter,
        "provenance.converter",
        diagnostics,
    );
    if let Some(path) = &asset.provenance.license_path {
        validate_string(path, "provenance.licensePath", diagnostics);
    }
    if !valid_sha256(&asset.provenance.source_sha256) {
        diagnostics.push(diagnostic(
            "voxelAsset.invalidProvenance",
            "provenance.sourceSha256",
            "sourceSha256 must be `sha256:` followed by 64 lowercase hexadecimal digits",
        ));
    }
    if !valid_sha256(&asset.provenance.settings_sha256) {
        diagnostics.push(diagnostic(
            "voxelAsset.invalidProvenance",
            "provenance.settingsSha256",
            "settingsSha256 must be `sha256:` followed by 64 lowercase hexadecimal digits",
        ));
    }
    if asset.provenance.source_byte_count == 0 {
        diagnostics.push(diagnostic(
            "voxelAsset.resourceLimit",
            "provenance.sourceByteCount",
            "sourceByteCount must be nonzero",
        ));
    }
}

fn validate_sparse_runs(
    asset: &VoxelAsset,
    output_materials: &BTreeSet<u16>,
    diagnostics: &mut Vec<VoxelAssetDiagnostic>,
) {
    if asset.representation.kind != VoxelRepresentationKind::SparseRuns {
        diagnostics.push(diagnostic(
            "voxelAsset.unsupportedRepresentation",
            "representation.kind",
            "schema 1 supports only sparseRuns",
        ));
    }
    if asset.representation.sparse_runs.is_empty() {
        diagnostics.push(diagnostic(
            "voxelAsset.invalidSparseRun",
            "representation.sparseRuns",
            "at least one solid sparse run is required",
        ));
        return;
    }

    let mut represented = 0usize;
    let mut actual_min = [i64::MAX; 3];
    let mut actual_max = [i64::MIN; 3];
    let mut rows = BTreeMap::<(i64, i64), Vec<(i64, i64, usize)>>::new();
    for (index, run) in asset.representation.sparse_runs.iter().enumerate() {
        if run.length == 0 {
            diagnostics.push(diagnostic(
                "voxelAsset.invalidSparseRun",
                format!("representation.sparseRuns[{index}].length"),
                "run length must be greater than zero",
            ));
            continue;
        }
        represented = represented.saturating_add(run.length as usize);
        let Some(end_x) = run.start[0].checked_add(i64::from(run.length) - 1) else {
            diagnostics.push(diagnostic(
                "voxelAsset.invalidSparseRun",
                format!("representation.sparseRuns[{index}]"),
                "run end coordinate overflowed",
            ));
            continue;
        };
        if !output_materials.contains(&run.material_slot) {
            diagnostics.push(diagnostic(
                "voxelAsset.unknownMaterial",
                format!("representation.sparseRuns[{index}].materialSlot"),
                format!(
                    "voxel material {} is not produced by materialMap",
                    run.material_slot
                ),
            ));
        }
        actual_min[0] = actual_min[0].min(run.start[0]);
        actual_min[1] = actual_min[1].min(run.start[1]);
        actual_min[2] = actual_min[2].min(run.start[2]);
        actual_max[0] = actual_max[0].max(end_x);
        actual_max[1] = actual_max[1].max(run.start[1]);
        actual_max[2] = actual_max[2].max(run.start[2]);
        rows.entry((run.start[1], run.start[2]))
            .or_default()
            .push((run.start[0], end_x, index));

        for axis in 0..3 {
            let endpoints = if axis == 0 {
                [run.start[axis], end_x]
            } else {
                [run.start[axis], run.start[axis]]
            };
            for local in endpoints {
                match asset.grid.origin[axis].checked_add(local) {
                    Some(address) if address.unsigned_abs() <= MAX_VOXEL_COORDINATE_ABS as u64 => {}
                    _ => diagnostics.push(diagnostic(
                        "voxelAsset.resourceLimit",
                        format!("representation.sparseRuns[{index}].start[{axis}]"),
                        format!(
                            "mapped engine address exceeds +/-{MAX_VOXEL_COORDINATE_ABS} cells"
                        ),
                    )),
                }
            }
        }
    }
    if represented > MAX_REPRESENTED_VOXELS {
        diagnostics.push(diagnostic(
            "voxelAsset.resourceLimit",
            "representation.sparseRuns",
            format!("runs represent {represented} voxels; limit is {MAX_REPRESENTED_VOXELS}"),
        ));
    }
    for ((y, z), runs) in &mut rows {
        runs.sort_unstable();
        let mut prior_end = None;
        for (start, end, index) in runs {
            if prior_end.is_some_and(|prior| *start <= prior) {
                diagnostics.push(diagnostic(
                    "voxelAsset.duplicateVoxel",
                    format!("representation.sparseRuns[{index}]"),
                    format!("run overlaps an earlier run on row y={y}, z={z}"),
                ));
            }
            prior_end = Some(prior_end.map_or(*end, |prior: i64| prior.max(*end)));
        }
    }
    let actual_bounds = VoxelAssetBounds {
        min: actual_min,
        max: actual_max,
    };
    if asset.bounds != actual_bounds {
        diagnostics.push(diagnostic(
            "voxelAsset.invalidBounds",
            "bounds",
            format!(
                "declared bounds {:?} do not equal represented bounds {:?}",
                asset.bounds, actual_bounds
            ),
        ));
    }
}

/// SHA-256 of the canonical asset serialized with both identities empty.
fn canonical_content_hash(asset: &VoxelAsset) -> String {
    let bytes = serde_json::to_vec(asset).expect("voxel asset serializes");
    format!("sha256:{:x}", Sha256::digest(bytes))
}

fn canonicalize(asset: &mut VoxelAsset) {
    asset.material_palette.sort_by(|left, right| {
        (
            left.material_slot,
            &left.material_asset_id,
            &left.display_name,
        )
            .cmp(&(
                right.material_slot,
                &right.material_asset_id,
                &right.display_name,
            ))
    });
    asset.material_map.sort_by(|left, right| {
        (
            left.source_material_slot,
            left.voxel_material_slot,
            &left.source_material_name,
        )
            .cmp(&(
                right.source_material_slot,
                right.voxel_material_slot,
                &right.source_material_name,
            ))
    });
    crate::frame::canonicalize_sparse_runs(&mut asset.representation.sparse_runs);
}

fn validate_string(
    value: &str,
    path: impl Into<String>,
    diagnostics: &mut Vec<VoxelAssetDiagnostic>,
) {
    let path = path.into();
    if value.trim().is_empty() {
        diagnostics.push(diagnostic(
            "voxelAsset.invalidString",
            path,
            "value must not be empty",
        ));
    }
}

pub(crate) fn valid_sha256(value: &str) -> bool {
    value.strip_prefix("sha256:").is_some_and(|digest| {
        digest.len() == 64
            && digest
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    })
}

fn diagnostic(
    code: &'static str,
    path: impl Into<String>,
    message: impl Into<String>,
) -> VoxelAssetDiagnostic {
    VoxelAssetDiagnostic {
        code,
        path: path.into(),
        message: message.into(),
    }
}

fn json_path(path: &str) -> String {
    if path.is_empty() {
        "$".to_string()
    } else {
        path.to_string()
    }
}
