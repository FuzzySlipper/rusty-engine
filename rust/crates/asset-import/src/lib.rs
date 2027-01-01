//! GLBs as the Engine opens them: the closure packed into one GLB, and the
//! descriptor of the mesh, rig, clips and splats it holds.
//!
//! A running product's GLB is trusted: it is only decoded, and what the import
//! perceives is a warning. `rusty asset check` makes every check, and refuses.

#![forbid(unsafe_code)]

mod animated_glb;
mod diagnostic;
mod glb_clips;
mod glb_document;
mod glb_mesh;
mod gltf_package;
mod import_mode;
mod splat_glb;

pub use animated_glb::{
    check_glb, glb_model_triangles, import_trusted_glb, GlbImport, GlbModelTriangles,
};
pub use diagnostic::{ImportCode, ImportDiagnostic, ImportSeverity};
pub use gltf_package::{
    admit_glb_source, glb_asset_extras, GlbSourceClosure, GltfResource, ParsedGlb, ResourceUris,
};
