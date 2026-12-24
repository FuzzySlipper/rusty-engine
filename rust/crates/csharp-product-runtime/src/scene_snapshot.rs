//! The committed scene in one file, drawn again without the product.
//!
//! `engine.renderer.snapshot <path>` writes the committed world as a fresh
//! renderer takes it (`render_presentation::SceneCall`, the same one a
//! rebaseline hands over) and every renderer resource the Engine holds. The
//! file is a Product container (`product_container`): `scene.json` names where
//! it came from, `call.json` is the call, and each resource is
//! `resources/<identity>`. The fog regions' cells, as the live renderer
//! evolved them, are `fog-field.bin` (`render_wgpu::FogField`), and its living
//! particles `particles.json` and `particles.bin`
//! (`render_wgpu::LivingParticles`), so the snapshot draws the same wakes and
//! the same smoke. Inline mesh streams are moved into packed
//! binary mesh resources on the way (`pack_mesh_resources`), so geometry is
//! binary and the descriptors are ones the renderer already accepts.
//! `rusty-scene-render` draws a snapshot on a fresh renderer.

use std::{borrow::Cow, collections::BTreeMap, path::Path, sync::Arc, time::Instant};

use product_container::{Body, Container, NewEntry};
use render_model::{
    pack_mesh_resources, MeshPayloadSource, RenderFrameDiff, MAX_MESH_RESOURCE_BYTES,
};
use render_presentation::{
    GhostPlateProjectionOp, PresentationFrameDiff, PresentationOp, SceneCall, SceneChange,
};
use render_wgpu::ResourceSource;
use serde::Serialize;

mod format;
pub use format::*;

const METADATA: &str = "scene.json";
const CALL: &str = "call.json";
const RESOURCES: &str = "resources";
const FOG_FIELD: &str = "fog-field.bin";
const PARTICLES: &str = "particles.json";
const PARTICLE_WORDS: &str = "particles.bin";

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
    pub call_json_bytes: u64,
    pub write_ms: f64,
}

/// What the live renderer has made of the scene that the scene does not say:
/// a renderer drawing the snapshot goes on from it.
#[derive(Default)]
pub struct Evolved {
    pub fog_field: render_wgpu::FogField,
    pub particles: render_wgpu::LivingParticles,
}

/// Writes the committed world `scene`, `resources` (identity, bytes) and the
/// renderer's own `evolved` state to `path`, replacing any file there.
pub fn write_scene_snapshot<'a>(
    path: &Path,
    metadata: &SceneSnapshotMetadata,
    mut scene: SceneCall,
    resources: impl IntoIterator<Item = (&'a str, &'a [u8])>,
    evolved: &Evolved,
) -> Result<SceneSnapshotReport, String> {
    let started = Instant::now();
    // A snapshot is written settled and still: nothing it holds is pending,
    // and its presentation time stands where the world's is.
    scene.state.lead = None;
    scene.state.preparation_batch = 0;
    let mut packed = BTreeMap::new();
    for change in &mut scene.changes {
        match change {
            SceneChange::Frame(frame) => pack_meshes(frame, &mut packed)?,
            SceneChange::Presentation(frame) => pack_ghost_captures(frame, &mut packed)?,
            SceneChange::ViewComposition(_) => {}
        }
    }
    let metadata_json = serde_json::to_vec_pretty(metadata).map_err(|error| error.to_string())?;
    let call_json = serde_json::to_vec(&scene).map_err(|error| error.to_string())?;
    let mut entries = vec![
        NewEntry {
            path: METADATA.to_owned(),
            bundle: None,
            body: Body::Bytes(&metadata_json),
        },
        NewEntry {
            path: CALL.to_owned(),
            bundle: None,
            body: Body::Bytes(&call_json),
        },
    ];
    let fog_field = (!evolved.fog_field.is_empty()).then(|| evolved.fog_field.to_bytes());
    if let Some(bytes) = &fog_field {
        entries.push(NewEntry {
            path: FOG_FIELD.to_owned(),
            bundle: None,
            body: Body::Bytes(bytes),
        });
    }
    let particles = &evolved.particles;
    let particles_json = serde_json::to_vec(particles).map_err(|error| error.to_string())?;
    let particle_bytes: Vec<u8> = (particles.particles.iter())
        .flat_map(|word| word.to_le_bytes())
        .collect();
    if !particles.is_empty() {
        for (path, body) in [
            (PARTICLES, &particles_json),
            (PARTICLE_WORDS, &particle_bytes),
        ] {
            entries.push(NewEntry {
                path: path.to_owned(),
                bundle: None,
                body: Body::Bytes(body),
            });
        }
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
        call_json_bytes: call_json.len() as u64,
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

/// An open snapshot: its metadata and committed world, with resources borrowed from
/// the mapped file.
pub struct SceneSnapshot {
    container: Container,
    pub metadata: SceneSnapshotMetadata,
    pub scene: SceneCall,
}

impl SceneSnapshot {
    pub fn open(path: &Path) -> Result<Self, String> {
        let container = Container::open(path).map_err(|error| error.to_string())?;
        let json = |name: &str| {
            container
                .get(name)
                .map_err(|error| format!("{}: {error}", path.display()))
        };
        let metadata = SceneSnapshotMetadata::read(&json(METADATA)?)?;
        // The renderer takes its options and the player's choices as the
        // running app drew them: a reading never refuses what it accepted.
        let scene = metadata.read_call(&json(CALL)?)?;
        Ok(Self {
            container,
            metadata,
            scene,
        })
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

    /// The particles living in the live renderer, to give the renderer
    /// drawing the snapshot; none in a snapshot without.
    pub fn living_particles(&self) -> Result<render_wgpu::LivingParticles, String> {
        let (Ok(json), Ok(words)) = (
            self.container.get(PARTICLES),
            self.container.get(PARTICLE_WORDS),
        ) else {
            return Ok(render_wgpu::LivingParticles::default());
        };
        let mut living: render_wgpu::LivingParticles =
            serde_json::from_slice(&json).map_err(|error| format!("{PARTICLES}: {error}"))?;
        living.particles = (words.as_chunks::<4>().0.iter())
            .map(|word| u32::from_le_bytes(*word))
            .collect();
        Ok(living)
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

    fn scene_of(changes: Vec<SceneChange>) -> SceneCall {
        SceneCall {
            changes,
            entities: [(4, [1.0, 2.0, 3.0])].into(),
            state: render_presentation::SceneState {
                elapsed_seconds: 2.5,
                world_revision: 7,
                step: 150,
                held: false,
                lead: Some(render_host_contracts::PresentationLead {
                    owed_seconds: 0.01,
                    rate: 1.0,
                    step_seconds: 1.0 / 60.0,
                    observed_ns: 9,
                }),
                preparation_batch: 3,
            },
        }
    }

    #[test]
    fn inline_meshes_become_binary_resources_and_read_back() {
        let directory = tempfile::tempdir().unwrap();
        let frame = RenderFrameDiff {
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
            scene_of(vec![SceneChange::Frame(frame)]),
            [("texture-resource/abc", b"png".as_slice())],
            &Evolved {
                fog_field: field.clone(),
                particles: Default::default(),
            },
        )
        .unwrap();
        assert_eq!((report.resources, report.packed_meshes), (2, 1));

        let snapshot = SceneSnapshot::open(&path).unwrap();
        assert_eq!(snapshot.scene.state.step, 150);
        assert_eq!(snapshot.scene.entities[&4], [1.0, 2.0, 3.0]);
        // Still, and with nothing pending, whatever the world was.
        assert_eq!(snapshot.scene.state.lead, None);
        assert_eq!(snapshot.scene.state.preparation_batch, 0);
        assert_eq!(snapshot.fog_field().unwrap(), field);
        assert_eq!(snapshot.resource_count(), 2);
        assert_eq!(
            snapshot.bytes("texture-resource/abc").unwrap().as_ref(),
            b"png"
        );
        let [SceneChange::Frame(frame)] = snapshot.scene.changes.as_slice() else {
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

        // Settings the running app accepted and drew out of their ranges
        // read back as written: a reading never refuses what it drew.
        let mut scaled = metadata.clone();
        scaled.player_settings.render_scale = Some(0.25);
        scaled.options.settings.ambient_occlusion_radius = 0.0;
        write_scene_snapshot(
            &path,
            &scaled,
            scene_of(Vec::new()),
            [],
            &Default::default(),
        )
        .unwrap();
        let read = SceneSnapshot::open(&path).expect("read as written");
        assert_eq!(read.metadata.player_settings.render_scale, Some(0.25));
        assert_eq!(read.metadata.options.settings.ambient_occlusion_radius, 0.0);
    }

    #[test]
    fn a_snapshot_without_a_field_this_engine_writes_names_its_writer() {
        let metadata = SceneSnapshotMetadata {
            product: None,
            host: SceneSnapshotHost {
                version: "0.1.0".into(),
                abi_fingerprint: "older-abi".into(),
            },
            adapter: None,
            written_at_unix_ms: 1,
            options: render_wgpu::RendererOptions::default().into(),
            player_settings: Default::default(),
        };
        let written = serde_json::to_value(&metadata).unwrap();
        let read = |json: &serde_json::Value| {
            SceneSnapshotMetadata::read(&serde_json::to_vec(json).unwrap())
        };
        // The nulls this Engine writes read back.
        assert!(written["options"]["settings"]["shadowBudget"].is_null());
        read(&written).unwrap();

        let refuses = |without: serde_json::Value, key: &str| {
            let refusal = read(&without).unwrap_err();
            assert!(
                refusal.contains(&format!("missing field `{key}`")),
                "{refusal}"
            );
            assert!(refusal.contains("ABI older-abi"), "{refusal}");
        };
        for key in written.as_object().unwrap().keys() {
            // Without its host a snapshot has no writer to name.
            if key != "host" {
                let mut json = written.clone();
                json.as_object_mut().unwrap().remove(key);
                refuses(json, key);
            }
        }
        for section in ["/options", "/options/settings"] {
            let fields = written.pointer(section).unwrap().as_object().unwrap();
            for key in fields.keys() {
                let mut json = written.clone();
                let without = json.pointer_mut(section).unwrap();
                without.as_object_mut().unwrap().remove(key);
                refuses(json, key);
            }
        }
        let mut call = serde_json::to_value(scene_of(Vec::new())).unwrap();
        call["state"].as_object_mut().unwrap().remove("step");
        let refusal = metadata
            .read_call(&serde_json::to_vec(&call).unwrap())
            .unwrap_err();
        assert!(refusal.contains("missing field `step`"), "{refusal}");
        assert!(refusal.contains("ABI older-abi"), "{refusal}");
    }
}
