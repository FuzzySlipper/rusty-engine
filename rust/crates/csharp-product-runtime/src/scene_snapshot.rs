//! The committed scene in one file, drawn again without the product.
//!
//! `engine.renderer.snapshot <path>` writes the baseline a fresh renderer is
//! built from (the same one a rebaseline applies: the retained world frame,
//! the presentation frames and the view composition, in order), the Engine
//! state it reaches, and every renderer resource the Engine holds. The file
//! is a Product container (`product_container`): `scene.json` names where it
//! came from, `changes.json` is the baseline as serde of the existing types,
//! and each resource is `resources/<identity>`. The fog regions' cells, as the
//! live renderer evolved them, are `fog-field.bin` (`render_wgpu::FogField`),
//! so the snapshot draws the same wakes. Inline mesh streams are moved
//! into packed binary mesh resources on the way (`pack_mesh_resources`), so
//! geometry is binary and the descriptors are ones the renderer already
//! accepts. `rusty-scene-render` draws a snapshot on a fresh renderer.

use std::{borrow::Cow, collections::BTreeMap, path::Path, sync::Arc, time::Instant};

use product_container::{Body, Container, NewEntry};
use product_host::RuntimePublication;
use render_host_contracts::RendererViewComposition;
use render_model::{
    pack_mesh_resources, MeshPayloadSource, RenderFrameDiff, MAX_MESH_RESOURCE_BYTES,
};
use render_presentation::{GhostPlateProjectionOp, PresentationFrameDiff, PresentationOp};
use render_wgpu::{ResourceSource, SceneChange, SceneState};
use serde::{Deserialize, Serialize};

const METADATA: &str = "scene.json";
const CHANGES: &str = "changes.json";
const RESOURCES: &str = "resources";
const FOG_FIELD: &str = "fog-field.bin";

/// Where a snapshot came from and the state its baseline reaches.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SceneSnapshotMetadata {
    pub product: Option<SceneSnapshotProduct>,
    pub host: SceneSnapshotHost,
    /// The adapter the live renderer drew with, when there was one.
    pub adapter: Option<String>,
    pub written_at_unix_ms: u64,
    pub state: SceneSnapshotState,
    pub options: SceneSnapshotOptions,
    /// The player's video-option choices, over the options and any product
    /// request; snapshots written before video options had none.
    #[serde(
        default,
        skip_serializing_if = "render_model::RendererSettingsOverrides::is_empty"
    )]
    pub player_settings: render_model::RendererSettingsOverrides,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SceneSnapshotProduct {
    pub id: String,
    pub title: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SceneSnapshotHost {
    pub version: String,
    pub abi_fingerprint: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SceneSnapshotState {
    pub elapsed_seconds: f64,
    pub world_revision: u64,
    pub step: u64,
    pub held: bool,
}

impl From<SceneSnapshotState> for SceneState {
    fn from(state: SceneSnapshotState) -> Self {
        Self {
            elapsed_seconds: state.elapsed_seconds,
            world_revision: state.world_revision,
            step: state.step,
            held: state.held,
            lead: None,
            // A snapshot is written settled: nothing it holds is pending.
            preparation_batch: 0,
        }
    }
}

impl From<SceneState> for SceneSnapshotState {
    fn from(state: SceneState) -> Self {
        Self {
            elapsed_seconds: state.elapsed_seconds,
            world_revision: state.world_revision,
            step: state.step,
            held: state.held,
        }
    }
}

/// The renderer options the product's manifest selected.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SceneSnapshotOptions {
    pub default_world_lights: bool,
    pub default_viewmodel_lights: bool,
    pub shadows: bool,
    /// Snapshots written before backdrop shadows draw the backdrop without
    /// them.
    #[serde(default)]
    pub backdrop_shadows: bool,
    #[serde(default)]
    pub shadow_budget: Option<u32>,
    /// Snapshots written before ambient occlusion existed draw without it.
    #[serde(default)]
    pub ambient_occlusion: SceneSnapshotAmbientOcclusion,
    /// Snapshots written before clustered lighting existed loop over lights.
    #[serde(default)]
    pub clustered_lighting: bool,
    /// Snapshots written before GPU culling existed cull on the CPU.
    #[serde(default)]
    pub gpu_culling: bool,
    /// Snapshots written before occlusion culling existed draw every
    /// selected copy.
    #[serde(default)]
    pub occlusion_culling: bool,
    /// Snapshots written before the sample count was a setting drew with 4.
    #[serde(default = "default_samples")]
    pub samples: u32,
    /// The temporal upscale stage; snapshots written before it draw
    /// without it.
    #[serde(default)]
    pub temporal: bool,
    /// With `temporal`, DLSS draws the stage; snapshots written before it
    /// draw TAAU.
    #[serde(default)]
    pub dlss: bool,
    /// Snapshots written before vsync was a setting waited for the display.
    #[serde(default = "default_vsync")]
    pub vsync: bool,
    /// Snapshots written before the render scale was a setting drew at 1.
    #[serde(default = "default_render_scale")]
    pub render_scale: f32,
    /// Snapshots written before volumetric fog draw without it.
    #[serde(default)]
    pub volumetric_fog: render_model::VolumetricFogQuality,
    /// Snapshots written before volumetric clouds draw the flat layer.
    #[serde(default)]
    pub volumetric_clouds: render_model::VolumetricCloudsQuality,
    /// Snapshots written before screen reflections draw without them.
    #[serde(default = "reflections_off")]
    pub screen_reflections: render_model::ScreenReflectionsQuality,
    /// Snapshots written before ray-traced shadows draw the cascades.
    #[serde(default)]
    pub ray_traced_shadows: bool,
    /// Snapshots written before global illumination draw the probes.
    #[serde(default)]
    pub global_illumination: render_model::GlobalIllumination,
    /// Snapshots written before specular antialiasing draw without it.
    #[serde(default)]
    pub specular_antialiasing: bool,
}

fn reflections_off() -> render_model::ScreenReflectionsQuality {
    render_model::ScreenReflectionsQuality::Off
}

fn default_render_scale() -> f32 {
    render_model::RendererSettingsDescriptor::DEFAULT.render_scale
}

fn default_samples() -> u32 {
    render_model::RendererSettingsDescriptor::DEFAULT
        .antialiasing
        .samples()
}

fn default_vsync() -> bool {
    render_model::RendererSettingsDescriptor::DEFAULT.vsync
}

fn default_radius() -> f32 {
    render_model::AmbientOcclusionSettings::DEFAULT.radius
}

/// `RendererOptions::ambient_occlusion` as a snapshot keeps it.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SceneSnapshotAmbientOcclusion {
    pub path: SceneSnapshotAmbientOcclusionPath,
    pub strength: f32,
    /// Snapshots written before the radius was a setting drew with 0.75 m.
    #[serde(default = "default_radius")]
    pub radius: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SceneSnapshotAmbientOcclusionPath {
    Off,
    Compute,
    Raster,
    DistanceField,
    RayTraced,
}

impl Default for SceneSnapshotAmbientOcclusion {
    fn default() -> Self {
        render_wgpu::AmbientOcclusion::default().into()
    }
}

impl From<SceneSnapshotAmbientOcclusion> for render_wgpu::AmbientOcclusion {
    fn from(options: SceneSnapshotAmbientOcclusion) -> Self {
        Self {
            path: match options.path {
                SceneSnapshotAmbientOcclusionPath::Off => render_wgpu::AmbientOcclusionPath::Off,
                SceneSnapshotAmbientOcclusionPath::Compute => {
                    render_wgpu::AmbientOcclusionPath::Compute
                }
                SceneSnapshotAmbientOcclusionPath::Raster => {
                    render_wgpu::AmbientOcclusionPath::Raster
                }
                SceneSnapshotAmbientOcclusionPath::DistanceField => {
                    render_wgpu::AmbientOcclusionPath::DistanceField
                }
                SceneSnapshotAmbientOcclusionPath::RayTraced => {
                    render_wgpu::AmbientOcclusionPath::RayTraced
                }
            },
            strength: options.strength,
            radius: options.radius,
        }
    }
}

impl From<render_wgpu::AmbientOcclusion> for SceneSnapshotAmbientOcclusion {
    fn from(options: render_wgpu::AmbientOcclusion) -> Self {
        Self {
            path: match options.path {
                render_wgpu::AmbientOcclusionPath::Off => SceneSnapshotAmbientOcclusionPath::Off,
                render_wgpu::AmbientOcclusionPath::Compute => {
                    SceneSnapshotAmbientOcclusionPath::Compute
                }
                render_wgpu::AmbientOcclusionPath::Raster => {
                    SceneSnapshotAmbientOcclusionPath::Raster
                }
                render_wgpu::AmbientOcclusionPath::DistanceField => {
                    SceneSnapshotAmbientOcclusionPath::DistanceField
                }
                render_wgpu::AmbientOcclusionPath::RayTraced => {
                    SceneSnapshotAmbientOcclusionPath::RayTraced
                }
            },
            strength: options.strength,
            radius: options.radius,
        }
    }
}

impl From<SceneSnapshotOptions> for render_wgpu::RendererOptions {
    fn from(options: SceneSnapshotOptions) -> Self {
        Self {
            default_world_lights: options.default_world_lights,
            default_viewmodel_lights: options.default_viewmodel_lights,
            shadows: options.shadows,
            backdrop_shadows: options.backdrop_shadows,
            shadow_budget: options.shadow_budget,
            ambient_occlusion: options.ambient_occlusion.into(),
            clustered_lighting: options.clustered_lighting,
            gpu_culling: options.gpu_culling,
            occlusion_culling: options.occlusion_culling,
            samples: options.samples,
            temporal: options.temporal,
            dlss: options.dlss,
            vsync: options.vsync,
            // An offline render has no window.
            window_mode: render_model::WindowMode::default(),
            render_scale: options.render_scale,
            volumetric_fog: options.volumetric_fog,
            volumetric_clouds: options.volumetric_clouds,
            screen_reflections: options.screen_reflections,
            ray_traced_shadows: options.ray_traced_shadows,
            global_illumination: options.global_illumination,
            specular_antialiasing: options.specular_antialiasing,
            // Skinned as the live frame is (`skin.rs`).
            cpu_skinning: false,
        }
    }
}

impl From<render_wgpu::RendererOptions> for SceneSnapshotOptions {
    fn from(options: render_wgpu::RendererOptions) -> Self {
        Self {
            default_world_lights: options.default_world_lights,
            default_viewmodel_lights: options.default_viewmodel_lights,
            shadows: options.shadows,
            backdrop_shadows: options.backdrop_shadows,
            shadow_budget: options.shadow_budget,
            ambient_occlusion: options.ambient_occlusion.into(),
            clustered_lighting: options.clustered_lighting,
            gpu_culling: options.gpu_culling,
            occlusion_culling: options.occlusion_culling,
            samples: options.samples,
            temporal: options.temporal,
            dlss: options.dlss,
            vsync: options.vsync,
            render_scale: options.render_scale,
            volumetric_fog: options.volumetric_fog,
            volumetric_clouds: options.volumetric_clouds,
            screen_reflections: options.screen_reflections,
            ray_traced_shadows: options.ray_traced_shadows,
            global_illumination: options.global_illumination,
            specular_antialiasing: options.specular_antialiasing,
        }
    }
}

/// One baseline change, in the order a rebaseline applies it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SceneSnapshotChange {
    Frame(RenderFrameDiff),
    Presentation(PresentationFrameDiff),
    ViewComposition(RendererViewComposition),
}

impl SceneSnapshotChange {
    pub fn scene_change(&self) -> SceneChange {
        match self.clone() {
            Self::Frame(frame) => SceneChange::Frame(frame),
            Self::Presentation(frame) => SceneChange::Presentation(frame),
            Self::ViewComposition(composition) => SceneChange::ViewComposition(composition),
        }
    }
}

/// What a write produced, as the debug command answers it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SceneSnapshotReport {
    pub path: String,
    pub bytes: u64,
    pub entries: usize,
    pub resources: usize,
    pub resource_bytes: u64,
    pub packed_meshes: usize,
    pub packed_mesh_bytes: u64,
    pub changes_json_bytes: u64,
    pub write_ms: f64,
}

/// Writes the baseline `publications` (the renderer's changes among them),
/// `resources` (identity, bytes) and the fog regions' cells `fog_field` to
/// `path`, replacing any file there.
pub fn write_scene_snapshot<'a>(
    path: &Path,
    metadata: &SceneSnapshotMetadata,
    publications: &[RuntimePublication],
    resources: impl IntoIterator<Item = (&'a str, &'a [u8])>,
    fog_field: &render_wgpu::FogField,
) -> Result<SceneSnapshotReport, String> {
    let started = Instant::now();
    let mut changes: Vec<SceneSnapshotChange> = publications
        .iter()
        .filter_map(|publication| match publication {
            RuntimePublication::Frame(frame) => Some(SceneSnapshotChange::Frame(frame.clone())),
            RuntimePublication::Presentation(frame) => {
                Some(SceneSnapshotChange::Presentation(frame.clone()))
            }
            RuntimePublication::ViewComposition(composition) => {
                Some(SceneSnapshotChange::ViewComposition(composition.clone()))
            }
            _ => None,
        })
        .collect();
    let mut packed = BTreeMap::new();
    for change in &mut changes {
        match change {
            SceneSnapshotChange::Frame(frame) => pack_meshes(frame, &mut packed)?,
            SceneSnapshotChange::Presentation(frame) => pack_ghost_captures(frame, &mut packed)?,
            SceneSnapshotChange::ViewComposition(_) => {}
        }
    }
    let metadata_json = serde_json::to_vec_pretty(metadata).map_err(|error| error.to_string())?;
    let changes_json = serde_json::to_vec(&changes).map_err(|error| error.to_string())?;
    let mut entries = vec![
        NewEntry {
            path: METADATA.to_owned(),
            bundle: None,
            body: Body::Bytes(&metadata_json),
        },
        NewEntry {
            path: CHANGES.to_owned(),
            bundle: None,
            body: Body::Bytes(&changes_json),
        },
    ];
    let fog_field = (!fog_field.is_empty()).then(|| fog_field.to_bytes());
    if let Some(bytes) = &fog_field {
        entries.push(NewEntry {
            path: FOG_FIELD.to_owned(),
            bundle: None,
            body: Body::Bytes(bytes),
        });
    }
    let mut all: BTreeMap<&str, &[u8]> = resources.into_iter().collect();
    all.extend(
        packed
            .iter()
            .map(|(id, bytes)| (id.as_str(), bytes.as_slice())),
    );
    let resource_bytes = all.values().map(|bytes| bytes.len() as u64).sum();
    for (identity, bytes) in &all {
        entries.push(NewEntry {
            path: format!("{RESOURCES}/{identity}"),
            bundle: None,
            body: Body::Bytes(bytes),
        });
    }
    // Raw, so a reader borrows every resource from the map.
    let written = product_container::write(path, entries, Vec::new(), false)
        .map_err(|error| error.to_string())?;
    Ok(SceneSnapshotReport {
        path: path.display().to_string(),
        bytes: written.bytes,
        entries: written.entries,
        resources: all.len(),
        resource_bytes,
        packed_meshes: packed.len(),
        packed_mesh_bytes: packed.values().map(|bytes| bytes.len() as u64).sum(),
        changes_json_bytes: changes_json.len() as u64,
        write_ms: started.elapsed().as_secs_f64() * 1000.0,
    })
}

/// Moves every inline mesh payload in `frame` into a packed mesh resource.
fn pack_meshes(
    frame: &mut RenderFrameDiff,
    packed: &mut BTreeMap<String, Vec<u8>>,
) -> Result<(), String> {
    for payload in frame.mesh_payloads_mut() {
        if !matches!(payload.source, MeshPayloadSource::Inline { .. }) {
            continue;
        }
        let mut set = pack_mesh_resources(std::slice::from_ref(payload), MAX_MESH_RESOURCE_BYTES)
            .map_err(|error| format!("mesh payload could not be packed: {error:?}"))?;
        *payload = set.payloads.remove(0);
        for resource in set.resources {
            packed.insert(resource.resource, resource.bytes);
        }
    }
    Ok(())
}

/// Ghost plates carry the world capture their bank was drawn from.
fn pack_ghost_captures(
    frame: &mut PresentationFrameDiff,
    packed: &mut BTreeMap<String, Vec<u8>>,
) -> Result<(), String> {
    for op in &mut frame.ops {
        let PresentationOp::GhostPlate { op, .. } = op else {
            continue;
        };
        let scene = match op {
            GhostPlateProjectionOp::Create { descriptor, .. } => &mut descriptor.captured_scene,
            GhostPlateProjectionOp::Recapture { captured_scene, .. } => captured_scene,
            GhostPlateProjectionOp::Update { .. } | GhostPlateProjectionOp::Destroy { .. } => {
                continue
            }
        };
        if let Some(scene) = scene {
            pack_meshes(Arc::make_mut(scene), packed)?;
        }
    }
    Ok(())
}

/// An open snapshot: its metadata and baseline, with resources borrowed from
/// the mapped file.
pub struct SceneSnapshot {
    container: Container,
    pub metadata: SceneSnapshotMetadata,
    pub changes: Vec<SceneSnapshotChange>,
}

impl SceneSnapshot {
    pub fn open(path: &Path) -> Result<Self, String> {
        let container = Container::open(path).map_err(|error| error.to_string())?;
        let json = |name: &str| {
            container
                .get(name)
                .map_err(|error| format!("{}: {error}", path.display()))
        };
        let metadata: SceneSnapshotMetadata = serde_json::from_slice(&json(METADATA)?)
            .map_err(|error| format!("{METADATA}: {error}"))?;
        // The renderer takes its options and the player's choices unchecked.
        let options = render_wgpu::RendererOptions::from(metadata.options).settings();
        if !metadata.player_settings.apply(options).valid() {
            return Err(format!(
                "{METADATA}: the renderer options or the player's choices are not valid renderer settings"
            ));
        }
        let changes = serde_json::from_slice(&json(CHANGES)?)
            .map_err(|error| format!("{CHANGES}: {error}"))?;
        Ok(Self {
            container,
            metadata,
            changes,
        })
    }

    /// The baseline's changes, as a rebaseline applies them.
    pub fn scene_changes(&self) -> Vec<SceneChange> {
        self.changes
            .iter()
            .map(SceneSnapshotChange::scene_change)
            .collect()
    }

    /// The fog regions' cells the live renderer had evolved, to seed the
    /// renderer drawing the snapshot with; empty in a snapshot without.
    pub fn fog_field(&self) -> Result<render_wgpu::FogField, String> {
        match self.container.get(FOG_FIELD) {
            Ok(bytes) => render_wgpu::FogField::from_bytes(&bytes)
                .ok_or_else(|| format!("{FOG_FIELD}: not a whole fog field")),
            Err(_) => Ok(render_wgpu::FogField::default()),
        }
    }

    pub fn resource_count(&self) -> usize {
        self.container
            .entries()
            .iter()
            .filter(|entry| entry.path.starts_with("resources/"))
            .count()
    }
}

impl ResourceSource for SceneSnapshot {
    fn bytes(&self, identity: &str) -> Option<Cow<'_, [u8]>> {
        self.container.get(&format!("{RESOURCES}/{identity}")).ok()
    }
}

/// An open snapshot shared with a renderer that reads its resources while it
/// takes up the baseline.
pub struct SharedSnapshot(pub std::sync::Arc<SceneSnapshot>);

impl ResourceSource for SharedSnapshot {
    fn bytes(&self, identity: &str) -> Option<Cow<'_, [u8]>> {
        self.0.bytes(identity)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use render_model::{
        MeshAttribute, MeshAttributeKind, MeshAttributeName, MeshBoundsDescriptor,
        MeshBufferLayout, MeshGroupDescriptor, MeshIndexWidth, MeshPayloadDescriptor,
        MeshProvenance, RenderDiff, StaticMeshAsset,
    };

    fn inline_mesh() -> MeshPayloadDescriptor {
        let attribute = |name| MeshAttribute {
            name,
            components: 3,
            kind: MeshAttributeKind::F32,
        };
        // A voxel chunk's: where its textures project from, and its field.
        MeshPayloadDescriptor {
            texture_space: Some(render_model::MeshTextureSpace {
                cell_size: 1.0,
                origin: [32.0, 0.0, -16.0],
                plane_uvs: true,
            }),
            distance_field: Some(render_model::MeshDistanceField {
                cells: 1,
                origin: [0.0; 3],
                extent: [1.0; 3],
                data: vec![128],
            }),
            layout: MeshBufferLayout {
                vertex_count: 3,
                index_count: 3,
                index_width: MeshIndexWidth::U32,
                attributes: vec![
                    attribute(MeshAttributeName::Position),
                    attribute(MeshAttributeName::Normal),
                ],
            },
            groups: vec![MeshGroupDescriptor {
                material_slot: 0,
                start: 0,
                count: 3,
            }],
            bounds: MeshBoundsDescriptor {
                min: [0.0; 3],
                max: [1.0, 1.0, 0.0],
            },
            source: MeshPayloadSource::Inline {
                positions: vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0].into(),
                normals: vec![0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0].into(),
                uvs: None,
                colors: None,
                indices: vec![0, 1, 2].into(),
            },
            provenance: MeshProvenance::StaticAsset,
            layer_weights: None,
            layer_palette: Vec::new(),
            billboard: false,
            vertex_occlusion: false,
            morph: None,
            product_data: None,
            water_bed: None,
        }
    }

    #[test]
    fn inline_meshes_become_binary_resources_and_read_back() {
        let directory = tempfile::tempdir().unwrap();
        let frame = RenderFrameDiff {
            publication: None,
            ops: vec![RenderDiff::DefineStaticMesh {
                asset: StaticMeshAsset {
                    asset: "mesh/triangle".into(),
                    payload: inline_mesh(),
                    material_slots: Vec::new(),
                    collision: Default::default(),
                    deferred: false,
                },
            }],
        };
        let metadata = SceneSnapshotMetadata {
            product: Some(SceneSnapshotProduct {
                id: "fixture.product".into(),
                title: "Fixture".into(),
            }),
            host: SceneSnapshotHost {
                version: "0.1.0".into(),
                abi_fingerprint: "ab".into(),
            },
            adapter: None,
            written_at_unix_ms: 1,
            state: SceneSnapshotState {
                elapsed_seconds: 2.5,
                world_revision: 7,
                step: 150,
                held: true,
            },
            options: render_wgpu::RendererOptions::default().into(),
            player_settings: Default::default(),
        };
        // A region's cells as a live renderer evolved them.
        let field = render_wgpu::FogField {
            regions: vec![render_wgpu::FogFieldRegion {
                id: 4,
                center: [1.0, 2.0, -3.0],
                half_extents: [1.5, 1.0, 0.5],
                yaw_degrees: 30.0,
                cells: [3, 2, 2],
                data: (0..12)
                    .map(|cell| [cell as f32, 0.5, -0.25, 0.1 * cell as f32])
                    .collect(),
            }],
        };
        let path = directory.path().join("scene.rscene");
        let report = write_scene_snapshot(
            &path,
            &metadata,
            &[RuntimePublication::Frame(frame)],
            [("texture-resource/abc", b"png".as_slice())],
            &field,
        )
        .unwrap();
        assert_eq!((report.resources, report.packed_meshes), (2, 1));

        let snapshot = SceneSnapshot::open(&path).unwrap();
        assert_eq!(snapshot.metadata.state.step, 150);
        assert_eq!(snapshot.fog_field().unwrap(), field);
        assert_eq!(snapshot.resource_count(), 2);
        assert_eq!(
            snapshot.bytes("texture-resource/abc").unwrap().as_ref(),
            b"png"
        );
        let [SceneSnapshotChange::Frame(frame)] = snapshot.changes.as_slice() else {
            panic!("one frame change");
        };
        let RenderDiff::DefineStaticMesh { asset } = &frame.ops[0] else {
            panic!("static mesh");
        };
        let MeshPayloadSource::Resource { resource, .. } = &asset.payload.source else {
            panic!("the mesh is a resource");
        };
        assert_eq!(asset.payload.texture_space, inline_mesh().texture_space);
        let bytes = snapshot.bytes(resource).expect("the packed mesh is stored");
        let decoded = render_model::decode_mesh_resource_payload(&asset.payload, &bytes).unwrap();
        assert_eq!(decoded, inline_mesh());

        // Invalid settings are refused where the snapshot is read, not drawn
        // with.
        let mut scaled = metadata.clone();
        scaled.player_settings.render_scale = Some(0.25);
        let mut faint = metadata.clone();
        faint.options.ambient_occlusion.strength = -1.0;
        for metadata in [scaled, faint] {
            write_scene_snapshot(&path, &metadata, &[], [], &Default::default()).unwrap();
            let error = SceneSnapshot::open(&path).err().expect("refused");
            assert!(error.contains("not valid renderer settings"), "{error}");
        }
    }
}
