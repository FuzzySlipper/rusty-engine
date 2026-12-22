//! Deterministic, offline source-asset import for Rusty Engine content.
//!
//! Import produces ordinary catalog and renderer assets. No runtime importer,
//! project session, browser bridge, or replay mechanism is involved.

#![forbid(unsafe_code)]

mod animated_glb;
mod artifact;
mod diagnostic;
mod fingerprint;
mod glb_clips;
mod glb_document;
mod glb_mesh;
mod gltf_package;
mod import_mode;
mod importer;
mod manifest;
mod plan;
mod publish;
mod sidecar;
mod source;
mod splat_glb;

pub use animated_glb::{
    glb_model_triangles, import_animated_glb_asset, import_parsed_animated_glb_asset,
    import_trusted_animated_glb, AnimatedGlbImportOutcome, AnimatedGlbImportReceipt,
    GlbAnimationKind, GlbModelTriangles, ImportedAnimatedGlb, SUPPORTED_ANIMATED_GLB_VERSION,
};
pub use artifact::{
    render_animated_glb_artifacts, render_artifacts, ArtifactRenderError, GeneratedArtifact,
};
pub use diagnostic::{ImportCode, ImportDiagnostic, ImportSeverity};
pub use gltf_package::{
    admit_glb_source, admit_gltf_source, gltf_relative_resource_uris, GlbSourceClosure,
    GltfResource, GltfSourceClosure, PackedGltfSource, ParsedGlb, ResourceUris,
};
pub use importer::{import, import_with_context, ImportContext, ImportOutcome, ImportedAssets};
pub use manifest::{
    build_manifest, build_manifest_with_source_hash, decode_import_manifest, detect_source_drift,
    encode_import_manifest, plan_reimport, ArtifactFingerprint, ImportManifest,
    ImportManifestCodecError, ReimportPlan,
};
pub use plan::{
    plan_animated_glb_import, plan_animated_gltf_import, plan_import, ImportMode, ImportPlan,
};
pub use publish::{
    publish_directory_atomically, publish_directory_with_sidecar_atomically, PublicationError,
    PublicationReceipt,
};
pub use sidecar::{
    decode_sidecar, detect_duplicate_guids, encode_sidecar, init_metadata,
    init_metadata_with_source_hash, reconcile, reconcile_source_hash, sidecar_path, AssetGuid,
    ImportSettings, ProjectOverride, SidecarCodecError, SidecarMetadata, SidecarOverrideError,
    SidecarStatus, SourceUri, SIDECAR_SCHEMA_VERSION,
};
pub use source::{
    parse_source, SourceCollision, SourceGroup, SourceMaterial, SourceMesh, SourceParse,
    MAX_SOURCE_INDICES, MAX_SOURCE_VERTICES, SUPPORTED_SOURCE_SCHEMA,
};

pub const IMPORTER_VERSION: u32 = 2;

pub fn import_text(text: &str, locus: &str, context: &ImportContext) -> ImportOutcome {
    let parsed = parse_source(text, locus);
    let Some(mesh) = parsed.mesh else {
        return ImportOutcome {
            assets: None,
            diagnostics: parsed.diagnostics,
        };
    };
    let mut outcome = import_with_context(&mesh, context);
    let mut diagnostics = parsed.diagnostics;
    diagnostics.append(&mut outcome.diagnostics);
    outcome.diagnostics = diagnostics;
    outcome
}
