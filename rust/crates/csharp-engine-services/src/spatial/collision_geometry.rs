//! `ReadCollisionGeometry`: a diagnostic copy of the resident collision
//! triangles in a world box, each tagged by the voxel chunk or static-mesh
//! instance it belongs to.

use super::*;
use engine_spatial::InspectedColliderSource;

fn native_triangle(triangle: &engine_spatial::CollisionTriangle) -> NativeSpatialCollisionTriangle {
    let [a, b, c] = triangle.vertices.map(native_f64_vec3);
    let mut native = NativeSpatialCollisionTriangle {
        a,
        b,
        c,
        ..Default::default()
    };
    match triangle.source {
        InspectedColliderSource::VoxelChunk(chunk) => {
            native.kind = NativeSpatialHitKind::Voxel;
            [native.chunk_x, native.chunk_y, native.chunk_z] = chunk.to_array();
        }
        InspectedColliderSource::StaticMesh { instance, asset } => {
            native.kind = NativeSpatialHitKind::StaticMesh;
            native.instance = instance.0;
            native.asset = asset.0;
        }
    }
    native
}

impl RuntimeSpatialBridge {
    pub(super) fn read_collision_geometry(
        &mut self,
        request: &NativeSpatialCollisionGeometryRequest,
    ) -> Result<NativeSpatialCollisionGeometryResult, CsharpEngineServicesError> {
        let scene = self.session_mut(request.session)?.scene.clone();
        let (a, b) = (native_array(request.min), native_array(request.max));
        let min = std::array::from_fn(|axis| a[axis].min(b[axis]));
        let max = std::array::from_fn(|axis| a[axis].max(b[axis]));
        let limit = match request.max_parts {
            0 => usize::MAX,
            bound => bound as usize,
        };
        let parts = scene.collision_parts(min, max, limit);
        let triangles = parts
            .triangles
            .iter()
            .map(native_triangle)
            .collect::<Box<[_]>>();
        let boxes = parts
            .boxes
            .iter()
            .map(|cuboid| {
                let [chunk_x, chunk_y, chunk_z] = cuboid.chunk.to_array();
                NativeSpatialCollisionBox {
                    chunk_x,
                    chunk_y,
                    chunk_z,
                    min: native_f64_vec3(cuboid.min),
                    max: native_f64_vec3(cuboid.max),
                }
            })
            .collect::<Box<[_]>>();
        let result = NativeSpatialCollisionGeometryResult {
            triangles: triangles.as_ptr(),
            triangles_len: triangles.len(),
            boxes: boxes.as_ptr(),
            boxes_len: boxes.len(),
            truncated: parts.truncated,
            projection_version: scene.projection_version(),
            source_revision: scene.source_revision().raw(),
        };
        self.borrowed.hold((triangles, boxes));
        Ok(result)
    }
}

pub(super) unsafe extern "C" fn read_collision_geometry(
    context: *mut c_void,
    request: *const NativeSpatialCollisionGeometryRequest,
    result: *mut NativeSpatialCollisionGeometryResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeSpatialBridge| bridge.read_collision_geometry(&*request),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine_spatial::{
        StaticMeshAssetId, StaticMeshColliderAsset, StaticMeshColliderInstance,
        StaticMeshInstanceId, StaticMeshTransform,
    };

    fn v(x: f32, y: f32, z: f32) -> NativeVec3 {
        NativeVec3 { x, y, z }
    }

    /// A floor of 1 m voxels, y 0 to 1, over x and z 0 to 8 (chunk 0, 0, 0
    /// of 8), dual-contoured when `smooth` and cubes otherwise, and a static
    /// triangle of asset 41 placed as instance 9 at x = 20.
    fn floor(smooth: bool) -> (RuntimeSpatialBridge, NativeSpatialSessionHandle) {
        let mut bridge = RuntimeSpatialBridge::new();
        let session = bridge
            .create(NativeSpatialSessionConfig {
                collision_voxel_size: 1.0,
                collision_chunk_size: 8,
                voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
            })
            .unwrap();
        let voxels = (0..8).flat_map(|x| (0..8).map(move |z| [x, 0, z]));
        let mut scene = if smooth {
            let options = engine_spatial::SurfaceMeshOptions {
                mode: engine_spatial::SurfaceMode::DualContouring,
                ..engine_spatial::SurfaceMeshOptions::default()
            };
            VoxelCollisionScene::from_solid_voxels_with_mesh_options(1.0, 8, voxels, options)
        } else {
            VoxelCollisionScene::from_solid_voxels(1.0, 8, voxels)
        }
        .unwrap();
        let asset = StaticMeshColliderAsset::new(
            StaticMeshAssetId(41),
            vec![[0.0, 0.0, 0.0], [2.0, 0.0, 0.0], [0.0, 0.0, 2.0]],
            vec![[0, 2, 1]],
        )
        .unwrap();
        scene
            .replace_static_mesh_colliders(
                [asset],
                [StaticMeshColliderInstance {
                    id: StaticMeshInstanceId(9),
                    asset: StaticMeshAssetId(41),
                    transform: StaticMeshTransform {
                        translation: [20.0, 1.0, 0.0],
                        ..StaticMeshTransform::IDENTITY
                    },
                }],
            )
            .unwrap();
        bridge.sessions.get_mut(&session.value).unwrap().scene = Arc::new(scene);
        (bridge, session)
    }

    struct Parts {
        triangles: Vec<NativeSpatialCollisionTriangle>,
        boxes: Vec<NativeSpatialCollisionBox>,
        truncated: bool,
    }

    /// Reads through the function table and copies the borrowed parts
    /// before the next call.
    fn read(
        bridge: &mut RuntimeSpatialBridge,
        request: NativeSpatialCollisionGeometryRequest,
    ) -> Parts {
        let api = api(bridge);
        let mut result = NativeSpatialCollisionGeometryResult {
            triangles: std::ptr::null(),
            triangles_len: 0,
            boxes: std::ptr::null(),
            boxes_len: 0,
            truncated: false,
            projection_version: 0,
            source_revision: 0,
        };
        let status = unsafe {
            (api.read_collision_geometry)(api.context, &request, &mut result, std::ptr::null_mut())
        };
        assert_eq!(status, ABI_OK);
        Parts {
            triangles: unsafe {
                std::slice::from_raw_parts(result.triangles, result.triangles_len)
            }
            .to_vec(),
            boxes: unsafe { std::slice::from_raw_parts(result.boxes, result.boxes_len) }.to_vec(),
            truncated: result.truncated,
        }
    }

    fn corners(triangle: &NativeSpatialCollisionTriangle) -> [[f32; 3]; 3] {
        [triangle.a, triangle.b, triangle.c].map(|vertex| [vertex.x, vertex.y, vertex.z])
    }

    /// Spans both floors and the triangle; corners in either order.
    fn everything(session: NativeSpatialSessionHandle) -> NativeSpatialCollisionGeometryRequest {
        NativeSpatialCollisionGeometryRequest {
            session,
            min: v(23.0, 3.0, 9.0),
            max: v(-1.0, -1.0, -1.0),
            max_parts: 0,
        }
    }

    #[test]
    fn a_box_reads_the_voxel_surface_and_the_placed_static_triangles_tagged_by_source() {
        let (mut bridge, session) = floor(true);
        let request = everything(session);
        let read_all = read(&mut bridge, request);
        assert!(!read_all.truncated);
        let triangles = &read_all.triangles;
        let (voxel, placed): (Vec<&NativeSpatialCollisionTriangle>, Vec<_>) = triangles
            .iter()
            .partition(|triangle| triangle.kind == NativeSpatialHitKind::Voxel);
        assert!(!voxel.is_empty(), "the floor's surface is read");
        for triangle in &voxel {
            assert_eq!(
                (triangle.chunk_x, triangle.chunk_y, triangle.chunk_z),
                (0, 0, 0)
            );
            assert_eq!((triangle.instance, triangle.asset), (0, 0));
        }
        // The floor's top lies at y = 1 across the chunk.
        assert!(voxel.iter().any(|triangle| corners(triangle)
            .iter()
            .all(|vertex| (vertex[1] - 1.0).abs() < 1e-3)));
        assert_eq!(placed.len(), 1);
        let placed = placed[0];
        assert_eq!(placed.kind, NativeSpatialHitKind::StaticMesh);
        assert_eq!((placed.instance, placed.asset), (9, 41));
        assert_eq!((placed.chunk_x, placed.chunk_y, placed.chunk_z), (0, 0, 0));
        assert_eq!(
            corners(placed),
            [[20.0, 1.0, 0.0], [20.0, 1.0, 2.0], [22.0, 1.0, 0.0]],
            "world space, stored winding"
        );
        // The colliders nearer the box's centre come first: the floor's
        // triangles, then the instance's.
        assert_eq!(
            triangles.last().map(|triangle| triangle.kind),
            Some(NativeSpatialHitKind::StaticMesh)
        );

        // A box over the triangle alone reads it alone.
        let alone = read(
            &mut bridge,
            NativeSpatialCollisionGeometryRequest {
                min: v(19.5, 0.5, -0.5),
                max: v(22.5, 1.5, 2.5),
                ..request
            },
        );
        assert_eq!(alone.triangles.len(), 1);
        assert!(alone.boxes.is_empty());
        assert_eq!(alone.triangles[0].kind, NativeSpatialHitKind::StaticMesh);
    }

    #[test]
    fn a_cube_drawn_chunk_reads_as_its_collision_cuboids() {
        let (mut bridge, session) = floor(false);
        let parts = read(&mut bridge, everything(session));
        assert!(!parts.truncated);
        assert!(!parts.boxes.is_empty());
        let mut min = [f32::MAX; 3];
        let mut max = [f32::MIN; 3];
        for cuboid in &parts.boxes {
            assert_eq!((cuboid.chunk_x, cuboid.chunk_y, cuboid.chunk_z), (0, 0, 0));
            for (axis, (low, high)) in [
                (cuboid.min.x, cuboid.max.x),
                (cuboid.min.y, cuboid.max.y),
                (cuboid.min.z, cuboid.max.z),
            ]
            .into_iter()
            .enumerate()
            {
                min[axis] = min[axis].min(low);
                max[axis] = max[axis].max(high);
            }
        }
        assert_eq!(
            (min, max),
            ([0.0; 3], [8.0, 1.0, 8.0]),
            "the floor's cuboids"
        );
        // No reconstructed surface: the only triangle is the instance's.
        assert_eq!(parts.triangles.len(), 1);
        assert_eq!(parts.triangles[0].kind, NativeSpatialHitKind::StaticMesh);
    }

    #[test]
    fn the_cap_counts_triangles_and_boxes_in_order_and_says_it_left_some_out() {
        // Smooth: the first triangles in order, then exactly every one.
        let (mut bridge, session) = floor(true);
        let request = everything(session);
        let every = read(&mut bridge, request);
        let total = (every.triangles.len() + every.boxes.len()) as u32;
        let capped = read(
            &mut bridge,
            NativeSpatialCollisionGeometryRequest {
                max_parts: 3,
                ..request
            },
        );
        assert!(capped.truncated);
        assert_eq!(capped.triangles.len() + capped.boxes.len(), 3);
        for (kept, first) in capped.triangles.iter().zip(&every.triangles) {
            assert_eq!(corners(kept), corners(first));
        }
        let exact = read(
            &mut bridge,
            NativeSpatialCollisionGeometryRequest {
                max_parts: total,
                ..request
            },
        );
        assert_eq!(
            (
                (exact.triangles.len() + exact.boxes.len()) as u32,
                exact.truncated
            ),
            (total, false)
        );

        // Cubes: the nearer chunk's cuboids fill the cap before the
        // farther instance's triangle.
        let (mut bridge, session) = floor(false);
        let request = everything(session);
        let boxes = read(&mut bridge, request).boxes.len() as u32;
        let capped = read(
            &mut bridge,
            NativeSpatialCollisionGeometryRequest {
                max_parts: boxes,
                ..request
            },
        );
        assert_eq!(
            (
                capped.boxes.len() as u32,
                capped.triangles.len(),
                capped.truncated
            ),
            (boxes, 0, true)
        );
        let all = read(
            &mut bridge,
            NativeSpatialCollisionGeometryRequest {
                max_parts: boxes + 1,
                ..request
            },
        );
        assert_eq!((all.triangles.len(), all.truncated), (1, false));

        // An empty box reads nothing.
        let none = read(
            &mut bridge,
            NativeSpatialCollisionGeometryRequest {
                min: v(40.0, 40.0, 40.0),
                max: v(41.0, 41.0, 41.0),
                ..request
            },
        );
        assert!(none.triangles.is_empty() && none.boxes.is_empty() && !none.truncated);

        // Dense checkerboard chunk exceeding the Compound->Voxels cutoff still
        // reports solid boxes and honors max_parts truncation.
        let mut dense_voxels = Vec::new();
        for z in 0..16 {
            for y in 0..16 {
                for x in 0..16 {
                    if (x + y + z) % 2 == 0 {
                        dense_voxels.push(engine_spatial::MaterialVoxel {
                            address: [x, y, z],
                            material_slot: 1,
                            state: 0,
                        });
                    }
                }
            }
        }
        let dense_scene =
            engine_spatial::VoxelCollisionScene::from_material_voxels(0.03125, 16, dense_voxels)
                .unwrap();
        let (mut dense_bridge, dense_session) = floor(false);
        dense_bridge
            .sessions
            .get_mut(&dense_session.value)
            .unwrap()
            .scene = Arc::new(dense_scene);
        let dense_all = read(
            &mut dense_bridge,
            NativeSpatialCollisionGeometryRequest {
                session: dense_session,
                min: v(-0.1, -0.1, -0.1),
                max: v(0.6, 0.6, 0.6),
                max_parts: 0,
            },
        );
        assert_eq!(dense_all.boxes.len(), 2048);
        assert!(!dense_all.truncated);
        let dense_capped = read(
            &mut dense_bridge,
            NativeSpatialCollisionGeometryRequest {
                session: dense_session,
                min: v(-0.1, -0.1, -0.1),
                max: v(0.6, 0.6, 0.6),
                max_parts: 32,
            },
        );
        assert_eq!(dense_capped.boxes.len(), 32);
        assert!(dense_capped.truncated);
    }
}
