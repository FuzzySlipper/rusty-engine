use super::*;
use engine_spatial::{
    SpatialOcclusionCollider, SpatialOcclusionQuery, SpatialOcclusionService, VoxelPickRay,
    VoxelPickService,
};

impl RuntimeSpatialBridge {
    fn contains_point(
        &mut self,
        request: NativeSpatialContainsPointRequest,
    ) -> Result<NativeSpatialQueryReceipt, CsharpEngineServicesError> {
        let point = native_vec3_value(request.point);
        if !finite_vec3(point) {
            return Err(spatial_error(
                "CSHARP_SPATIAL_POINT",
                "point was not finite",
            ));
        }
        let scene = self.session_mut(request.session)?.scene.as_ref();
        Ok(query_receipt(
            scene,
            scene.contains_point([f64::from(point.x), f64::from(point.y), f64::from(point.z)]),
            false,
            0,
        ))
    }

    pub(super) fn cast_ray(
        &mut self,
        request: &NativeSpatialRaycastRequest,
    ) -> Result<NativeSpatialHit, CsharpEngineServicesError> {
        let entities = unsafe {
            borrowed_slice(
                request.entities,
                request.entities_len,
                "spatial query entities",
            )
        }?;
        let ignored = unsafe {
            borrowed_slice(
                request.ignored_entities,
                request.ignored_entities_len,
                "spatial ignored entities",
            )
        }?;
        let overrides = unsafe {
            borrowed_slice(
                request.hitbox_overrides,
                request.hitbox_overrides_len,
                "spatial hitbox overrides",
            )
        }?;
        let scene = self.session_mut(request.session)?.scene.clone();
        let hit = cast_ray_parts(
            scene.as_ref(),
            request.origin,
            request.direction,
            request.max_distance,
            request.filter,
            entities,
            ignored,
            overrides,
        )?;
        self.warn_ray(
            &hit,
            request.origin,
            request.direction,
            request.max_distance,
        );
        Ok(hit)
    }

    /// A ray outside its documented rules meets nothing; it warns once.
    fn warn_ray(
        &mut self,
        hit: &NativeSpatialHit,
        origin: NativeVec3,
        direction: NativeVec3,
        max_distance: f64,
    ) {
        if hit.present {
            return;
        }
        let query = SpatialOcclusionQuery {
            origin: native_array(origin),
            direction: native_array(direction),
            max_distance,
            ignored_entities: &[],
        };
        if let Some(perceived) = query.perceived() {
            self.request_warnings.warn("CSHARP_SPATIAL_RAY", || {
                format!("a ray broke a documented rule and met nothing: {perceived}")
            });
        }
    }

    pub(super) fn cast_segment(
        &mut self,
        request: &NativeSpatialSegmentCastRequest,
    ) -> Result<NativeSpatialHit, CsharpEngineServicesError> {
        let start = native_vec3_value(request.start);
        let end = native_vec3_value(request.end);
        let delta = end - start;
        let max_distance = f64::from(delta.length());
        let entities = unsafe {
            borrowed_slice(
                request.entities,
                request.entities_len,
                "spatial query entities",
            )
        }?;
        let ignored = unsafe {
            borrowed_slice(
                request.ignored_entities,
                request.ignored_entities_len,
                "spatial ignored entities",
            )
        }?;
        let overrides = unsafe {
            borrowed_slice(
                request.hitbox_overrides,
                request.hitbox_overrides_len,
                "spatial hitbox overrides",
            )
        }?;
        let scene = self.session_mut(request.session)?.scene.clone();
        let direction = NativeVec3 {
            x: request.end.x - request.start.x,
            y: request.end.y - request.start.y,
            z: request.end.z - request.start.z,
        };
        let hit = cast_ray_parts(
            scene.as_ref(),
            request.start,
            direction,
            max_distance,
            request.filter,
            entities,
            ignored,
            overrides,
        )?;
        self.warn_ray(&hit, request.start, direction, max_distance);
        Ok(hit)
    }

    pub(super) fn overlap_aabb(
        &mut self,
        request: &NativeSpatialAabbQueryRequest,
    ) -> Result<NativeSpatialQueryReceipt, CsharpEngineServicesError> {
        self.aabb_query(request, false)
    }

    pub(super) fn sweep_aabb(
        &mut self,
        request: &NativeSpatialAabbQueryRequest,
    ) -> Result<NativeSpatialQueryReceipt, CsharpEngineServicesError> {
        self.aabb_query(request, true)
    }

    fn aabb_query(
        &mut self,
        request: &NativeSpatialAabbQueryRequest,
        sweep: bool,
    ) -> Result<NativeSpatialQueryReceipt, CsharpEngineServicesError> {
        // A non-finite corner would be answered wrongly rather than refused
        // by the narrow phase.
        let (min, max) = (native_array(request.min), native_array(request.max));
        if !min.into_iter().chain(max).all(f64::is_finite) {
            return Err(spatial_error(
                "CSHARP_SPATIAL_AABB",
                "AABB corners were not finite",
            ));
        }
        // The box lies between the two corners in either order; every
        // consumer below reads the same ordered pair.
        let (min, max) = (
            [0, 1, 2].map(|axis| min[axis].min(max[axis])),
            [0, 1, 2].map(|axis| min[axis].max(max[axis])),
        );
        let translation = native_vec3_value(request.translation);
        if !finite_vec3(translation) {
            return Err(spatial_error(
                "CSHARP_SPATIAL_SWEEP",
                "translation was not finite",
            ));
        }
        let entities = unsafe {
            borrowed_slice(
                request.entities,
                request.entities_len,
                "spatial query entities",
            )
        }?;
        let ignored = unsafe {
            borrowed_slice(
                request.ignored_entities,
                request.ignored_entities_len,
                "spatial ignored entities",
            )
        }?;
        let scene = self.session_mut(request.session)?.scene.clone();
        let ignored = ignored_set(ignored)?;
        let records = filtered_entities(entities, request.filter, &ignored);
        let voxel_or_mesh = if sweep {
            scene.axis_sweep_overlaps(
                min,
                max,
                [
                    f64::from(translation.x),
                    f64::from(translation.y),
                    f64::from(translation.z),
                ],
            )
        } else {
            scene.aabb_overlaps_solid(min, max)
        };
        let entity_hit = records.iter().any(|record| {
            let (record_min, record_max) = collider_bounds(*record);
            if sweep {
                swept_aabb_overlaps(
                    min,
                    max,
                    [
                        f64::from(translation.x),
                        f64::from(translation.y),
                        f64::from(translation.z),
                    ],
                    record_min,
                    record_max,
                )
            } else {
                aabb_overlaps(min, max, record_min, record_max)
            }
        });
        let hit = voxel_or_mesh || entity_hit;
        Ok(query_receipt(
            scene.as_ref(),
            hit,
            sweep && hit,
            u32::from(hit),
        ))
    }

    pub(super) fn cast_capsule(
        &mut self,
        request: &NativeSpatialCapsuleQueryRequest,
    ) -> Result<NativeSpatialHit, CsharpEngineServicesError> {
        self.capsule_query(request, false)
    }

    pub(super) fn overlap_capsule(
        &mut self,
        request: &NativeSpatialCapsuleQueryRequest,
    ) -> Result<NativeSpatialHit, CsharpEngineServicesError> {
        self.capsule_query(request, true)
    }

    /// A capsule query, with a negative half height, radius or contact skin
    /// taken as zero (svc-collision's capsule admission) and warned of once
    /// it is answered.
    fn capsule_query(
        &mut self,
        request: &NativeSpatialCapsuleQueryRequest,
        overlap: bool,
    ) -> Result<NativeSpatialHit, CsharpEngineServicesError> {
        let hit = self.answer_capsule_query(request, overlap)?;
        if request.half_height < 0.0
            || request.radius < 0.0
            || (!overlap && request.contact_skin < 0.0)
        {
            self.request_warnings.warn("CSHARP_SPATIAL_CAPSULE", || {
                "a capsule query's half height, radius or contact skin was negative; the query took it as zero".to_owned()
            });
        }
        Ok(hit)
    }

    fn answer_capsule_query(
        &mut self,
        request: &NativeSpatialCapsuleQueryRequest,
        overlap: bool,
    ) -> Result<NativeSpatialHit, CsharpEngineServicesError> {
        let center = native_vec3_value(request.center);
        let translation = native_vec3_value(request.translation);
        let entities = unsafe {
            borrowed_slice(
                request.entities,
                request.entities_len,
                "spatial query entities",
            )
        }?;
        let ignored = unsafe {
            borrowed_slice(
                request.ignored_entities,
                request.ignored_entities_len,
                "spatial ignored entities",
            )
        }?;
        let scene = self.session_mut(request.session)?.scene.clone();
        let ignored = ignored_set(ignored)?;
        let records = filtered_entities(entities, request.filter, &ignored);
        let obstacles = records
            .iter()
            .copied()
            .filter(|value| value.enabled && !value.trigger)
            .map(character_obstacle)
            .collect::<Result<Vec<_>, _>>()?;
        let capsule = CharacterCapsule {
            center: core_space::WorldPos::new(
                f64::from(center.x),
                f64::from(center.y),
                f64::from(center.z),
            ),
            half_height: request.half_height,
            radius: request.radius,
        };
        if overlap {
            let scene_hit = scene
                .character_capsule_overlap(capsule)
                .map_err(|error| spatial_error("CSHARP_SPATIAL_CAPSULE", format!("{error:?}")))?;
            let entity_hit = engine_spatial::character_capsule_overlap_obstacles(
                capsule, &obstacles,
            )
            .map_err(|error| spatial_error("CSHARP_SPATIAL_CAPSULE", format!("{error:?}")))?;
            Ok(nearest_capsule_overlap(scene_hit, entity_hit))
        } else {
            let scene_hit = scene
                .cast_character_capsule(
                    capsule,
                    core_space::WorldVec::new(
                        f64::from(translation.x),
                        f64::from(translation.y),
                        f64::from(translation.z),
                    ),
                    request.contact_skin,
                )
                .map_err(|error| spatial_error("CSHARP_SPATIAL_CAPSULE", format!("{error:?}")))?;
            let entity_hit = engine_spatial::cast_character_capsule_against_obstacles(
                capsule,
                core_space::WorldVec::new(
                    f64::from(translation.x),
                    f64::from(translation.y),
                    f64::from(translation.z),
                ),
                request.contact_skin,
                &obstacles,
            )
            .map_err(|error| spatial_error("CSHARP_SPATIAL_CAPSULE", format!("{error:?}")))?;
            Ok(nearest_capsule_cast(scene_hit, entity_hit))
        }
    }

    fn pick_voxel(
        &mut self,
        request: NativeSpatialPickRequest,
    ) -> Result<NativeSpatialHit, CsharpEngineServicesError> {
        let scene = self.session_mut(request.session)?.scene.clone();
        let hit = VoxelPickService::pick(
            scene.as_ref(),
            VoxelPickRay {
                origin: native_array(request.origin),
                direction: native_array(request.direction),
                max_distance: request.max_distance,
            },
        )
        .map_err(|error| spatial_error("CSHARP_SPATIAL_PICK", format!("{error:?}")))?;
        if hit.is_none() {
            let ray = VoxelPickRay {
                origin: native_array(request.origin),
                direction: native_array(request.direction),
                max_distance: request.max_distance,
            };
            if let Some(perceived) = ray.perceived() {
                self.request_warnings.warn("CSHARP_SPATIAL_PICK", || {
                    format!(
                        "a voxel pick ray broke a documented rule and met nothing: {perceived:?}"
                    )
                });
            }
        }
        Ok(
            hit.map_or_else(NativeSpatialHit::default, |hit| NativeSpatialHit {
                present: true,
                kind: NativeSpatialHitKind::Voxel,
                voxel_x: hit.voxel[0],
                voxel_y: hit.voxel[1],
                voxel_z: hit.voxel[2],
                face: native_face_value(hit.face),
                point: native_f64_vec3(hit.point),
                distance: hit.distance,
                ..Default::default()
            }),
        )
    }
}

pub(super) unsafe extern "C" fn contains_point(
    context: *mut c_void,
    request: NativeSpatialContainsPointRequest,
    receipt: *mut NativeSpatialQueryReceipt,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        receipt,
        error,
        |bridge: &mut RuntimeSpatialBridge| bridge.contains_point(request),
    )
}

macro_rules! spatial_request_with_output {
    ($name:ident, $method:ident, $request:ty, $output:ty) => {
        pub(crate) unsafe extern "C" fn $name(
            context: *mut c_void,
            request: *const $request,
            output: *mut $output,
            error: *mut NativeOperationErrorReceipt,
        ) -> i32 {
            serve(
                context,
                output,
                error,
                |bridge: &mut RuntimeSpatialBridge| bridge.$method(&*request),
            )
        }
    };
}

spatial_request_with_output!(
    cast_ray,
    cast_ray,
    NativeSpatialRaycastRequest,
    NativeSpatialHit
);
spatial_request_with_output!(
    cast_segment,
    cast_segment,
    NativeSpatialSegmentCastRequest,
    NativeSpatialHit
);
spatial_request_with_output!(
    overlap_aabb,
    overlap_aabb,
    NativeSpatialAabbQueryRequest,
    NativeSpatialQueryReceipt
);
spatial_request_with_output!(
    sweep_aabb,
    sweep_aabb,
    NativeSpatialAabbQueryRequest,
    NativeSpatialQueryReceipt
);
spatial_request_with_output!(
    cast_capsule,
    cast_capsule,
    NativeSpatialCapsuleQueryRequest,
    NativeSpatialHit
);
spatial_request_with_output!(
    overlap_capsule,
    overlap_capsule,
    NativeSpatialCapsuleQueryRequest,
    NativeSpatialHit
);
pub(super) unsafe extern "C" fn pick_voxel(
    context: *mut c_void,
    request: NativeSpatialPickRequest,
    hit: *mut NativeSpatialHit,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(context, hit, error, |bridge: &mut RuntimeSpatialBridge| {
        bridge.pick_voxel(request)
    })
}

pub(crate) fn native_array(value: NativeVec3) -> [f64; 3] {
    [f64::from(value.x), f64::from(value.y), f64::from(value.z)]
}

pub(super) fn native_f64_vec3(value: [f64; 3]) -> NativeVec3 {
    NativeVec3 {
        x: value[0] as f32,
        y: value[1] as f32,
        z: value[2] as f32,
    }
}

fn query_receipt(
    scene: &VoxelCollisionScene,
    present: bool,
    blocked: bool,
    overlaps: u32,
) -> NativeSpatialQueryReceipt {
    NativeSpatialQueryReceipt {
        present,
        blocked,
        overlaps,
        projection_version: scene.projection_version(),
        source_revision: scene.source_revision().raw(),
    }
}

pub(super) fn ignored_set(values: &[u64]) -> Result<Vec<EntityId>, CsharpEngineServicesError> {
    Ok(values.iter().copied().map(EntityId::new).collect())
}

pub(super) fn filter_matches(
    value: NativeSpatialEntityCollider,
    filter: NativeSpatialQueryFilter,
) -> bool {
    if filter.collision_group == 0 && filter.collision_mask == 0 {
        return true;
    }
    let groups_match = filter.collision_mask == 0
        || value.collision_group == 0
        || value.collision_group & filter.collision_mask != 0;
    let masks_match = filter.collision_group == 0
        || value.collision_mask == 0
        || filter.collision_group & value.collision_mask != 0;
    groups_match && masks_match
}

pub(super) fn filtered_entities(
    values: &[NativeSpatialEntityCollider],
    filter: NativeSpatialQueryFilter,
    ignored: &[EntityId],
) -> Vec<NativeSpatialEntityCollider> {
    values
        .iter()
        .copied()
        .filter(|value| {
            filter_matches(*value, filter) && !ignored.contains(&EntityId::new(value.entity))
        })
        .collect()
}

pub(super) fn collider_bounds(value: NativeSpatialEntityCollider) -> ([f64; 3], [f64; 3]) {
    (native_array(value.min), native_array(value.max))
}

pub(super) fn aabb_overlaps(
    first_min: [f64; 3],
    first_max: [f64; 3],
    second_min: [f64; 3],
    second_max: [f64; 3],
) -> bool {
    first_min[0] <= second_max[0]
        && first_max[0] >= second_min[0]
        && first_min[1] <= second_max[1]
        && first_max[1] >= second_min[1]
        && first_min[2] <= second_max[2]
        && first_max[2] >= second_min[2]
}

fn swept_aabb_overlaps(
    min: [f64; 3],
    max: [f64; 3],
    translation: [f64; 3],
    obstacle_min: [f64; 3],
    obstacle_max: [f64; 3],
) -> bool {
    let destination_min = [
        min[0] + translation[0],
        min[1] + translation[1],
        min[2] + translation[2],
    ];
    let destination_max = [
        max[0] + translation[0],
        max[1] + translation[1],
        max[2] + translation[2],
    ];
    let swept_min = [
        min[0].min(destination_min[0]),
        min[1].min(destination_min[1]),
        min[2].min(destination_min[2]),
    ];
    let swept_max = [
        max[0].max(destination_max[0]),
        max[1].max(destination_max[1]),
        max[2].max(destination_max[2]),
    ];
    aabb_overlaps(swept_min, swept_max, obstacle_min, obstacle_max)
}

#[allow(
    clippy::too_many_arguments,
    reason = "the query keeps copied ray fields and separately borrowed collider input families explicit"
)]
pub(super) fn cast_ray_parts(
    scene: &VoxelCollisionScene,
    origin: NativeVec3,
    direction: NativeVec3,
    max_distance: f64,
    filter: NativeSpatialQueryFilter,
    entity_values: &[NativeSpatialEntityCollider],
    ignored_values: &[u64],
    override_values: &[NativeSpatialEntityCollider],
) -> Result<NativeSpatialHit, CsharpEngineServicesError> {
    let origin = native_array(origin);
    let direction = native_array(direction);
    let ignored = ignored_set(ignored_values)?;
    let entities = filtered_entities(entity_values, filter, &ignored);
    let colliders = entities.iter().filter(|value| value.enabled).map(|value| {
        let bounds = override_values
            .iter()
            .find(|candidate| candidate.entity == value.entity)
            .unwrap_or(value);
        SpatialOcclusionCollider {
            entity: EntityId::new(value.entity),
            min: native_array(bounds.min),
            max: native_array(bounds.max),
        }
    });
    let hit = SpatialOcclusionService::cast_ray(
        scene,
        SpatialOcclusionQuery {
            origin,
            direction,
            max_distance,
            ignored_entities: &ignored,
        },
        colliders,
    )
    .map_err(|error| spatial_error("CSHARP_SPATIAL_RAY", error.to_string()))?;
    Ok(hit.map(native_occlusion_hit).unwrap_or_default())
}

fn native_occlusion_hit(value: engine_spatial::SpatialOcclusionHit) -> NativeSpatialHit {
    match value {
        engine_spatial::SpatialOcclusionHit::Entity {
            entity,
            point,
            normal,
            distance,
        } => NativeSpatialHit {
            present: true,
            kind: NativeSpatialHitKind::Entity,
            entity: entity.raw(),
            point: native_f64_vec3(point),
            normal: native_f64_vec3(normal),
            distance,
            ..Default::default()
        },
        engine_spatial::SpatialOcclusionHit::Voxel(hit) => NativeSpatialHit {
            present: true,
            kind: NativeSpatialHitKind::Voxel,
            voxel_x: hit.voxel[0],
            voxel_y: hit.voxel[1],
            voxel_z: hit.voxel[2],
            face: native_face_value(hit.face),
            point: native_f64_vec3(hit.point),
            normal: native_f64_vec3(hit.normal),
            distance: hit.distance,
            ..Default::default()
        },
        engine_spatial::SpatialOcclusionHit::StaticMesh(hit) => NativeSpatialHit {
            present: true,
            kind: NativeSpatialHitKind::StaticMesh,
            instance: hit.instance.0,
            asset: hit.asset.0,
            point: native_f64_vec3([hit.point.x, hit.point.y, hit.point.z]),
            normal: native_f64_vec3([hit.normal.x, hit.normal.y, hit.normal.z]),
            distance: hit.distance,
            ..Default::default()
        },
    }
}

fn nearest_capsule_cast(
    scene: Option<engine_spatial::CharacterCapsuleCastHit>,
    entity: Option<engine_spatial::CharacterCapsuleCastHit>,
) -> NativeSpatialHit {
    let winner = match (scene, entity) {
        (Some(scene), Some(entity)) => {
            if entity.time_of_impact < scene.time_of_impact
                || (entity.time_of_impact == scene.time_of_impact && entity.source < scene.source)
            {
                Some(entity)
            } else {
                Some(scene)
            }
        }
        (Some(scene), None) => Some(scene),
        (None, Some(entity)) => Some(entity),
        (None, None) => None,
    };
    winner.map(native_capsule_cast_hit).unwrap_or_default()
}

fn native_capsule_cast_hit(value: engine_spatial::CharacterCapsuleCastHit) -> NativeSpatialHit {
    let mut result = native_character_collision_source(value.source);
    result.present = true;
    result.point = native_f64_vec3([value.point.x, value.point.y, value.point.z]);
    result.normal = native_f64_vec3([value.normal.x, value.normal.y, value.normal.z]);
    result.time_of_impact = value.time_of_impact;
    result.distance = value.time_of_impact;
    result.start_solid = value.start_solid;
    result.converged = value.converged;
    result
}

fn nearest_capsule_overlap(
    scene: Option<engine_spatial::CharacterCapsuleOverlap>,
    entity: Option<engine_spatial::CharacterCapsuleOverlap>,
) -> NativeSpatialHit {
    let winner = match (scene, entity) {
        (Some(scene), Some(entity)) => {
            if entity.penetration_depth > scene.penetration_depth
                || (entity.penetration_depth == scene.penetration_depth
                    && entity.source < scene.source)
            {
                Some(entity)
            } else {
                Some(scene)
            }
        }
        (Some(scene), None) => Some(scene),
        (None, Some(entity)) => Some(entity),
        (None, None) => None,
    };
    winner.map(native_capsule_overlap).unwrap_or_default()
}

fn native_capsule_overlap(value: engine_spatial::CharacterCapsuleOverlap) -> NativeSpatialHit {
    let mut result = native_character_collision_source(value.source);
    result.present = true;
    result.point = native_f64_vec3([value.point.x, value.point.y, value.point.z]);
    result.normal = native_f64_vec3([value.normal.x, value.normal.y, value.normal.z]);
    result.penetration_depth = value.penetration_depth;
    result
}

fn native_face_value(value: core_space::Face) -> NativeSpatialFace {
    match value {
        core_space::Face::PosX => NativeSpatialFace::PosX,
        core_space::Face::NegX => NativeSpatialFace::NegX,
        core_space::Face::PosY => NativeSpatialFace::PosY,
        core_space::Face::NegY => NativeSpatialFace::NegY,
        core_space::Face::PosZ => NativeSpatialFace::PosZ,
        core_space::Face::NegZ => NativeSpatialFace::NegZ,
    }
}
