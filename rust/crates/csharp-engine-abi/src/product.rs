pub type NativeConfigureDynamicsRopes = unsafe extern "C" fn(
    *mut c_void,
    NativeDynamicsRopeSolverRequest,
    *mut NativeOperationErrorReceipt,
) -> i32;
use crate::*;
use std::ffi::c_void;
pub type NativeSetDynamicsFixedTether = unsafe extern "C" fn(
    *mut c_void,
    NativeDynamicsFixedTetherRequest,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetDynamicsBodyTether = unsafe extern "C" fn(
    *mut c_void,
    NativeDynamicsBodyTetherRequest,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeRemoveDynamicsTether = unsafe extern "C" fn(
    *mut c_void,
    NativeDynamicsTetherRequest,
    *mut NativeDynamicsTetherReleaseReceipt,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeReadDynamicsTether = unsafe extern "C" fn(
    *mut c_void,
    NativeDynamicsTetherRequest,
    *mut NativeDynamicsTetherReadout,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetDynamicsJoint = unsafe extern "C" fn(
    *mut c_void,
    NativeDynamicsJointRequest,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeRemoveDynamicsJoint = unsafe extern "C" fn(
    *mut c_void,
    NativeDynamicsJointRemoveRequest,
    *mut NativeDynamicsJointReleaseReceipt,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeCreateDynamicsRagdoll = unsafe extern "C" fn(
    *mut c_void,
    *const NativeDynamicsRagdollRequest,
    *mut NativeDynamicsRagdollHandle,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeDestroyDynamicsRagdoll = unsafe extern "C" fn(
    *mut c_void,
    NativeDynamicsRagdollHandle,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetDynamicsRagdollBlend = unsafe extern "C" fn(
    *mut c_void,
    NativeDynamicsRagdollBlendRequest,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetDynamicsRagdollWind = unsafe extern "C" fn(
    *mut c_void,
    NativeDynamicsRagdollWindRequest,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetDynamicsRagdollDrive = unsafe extern "C" fn(
    *mut c_void,
    *const NativeDynamicsRagdollDriveRequest,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeApplyDynamicsRagdollImpulse = unsafe extern "C" fn(
    *mut c_void,
    NativeDynamicsRagdollImpulseRequest,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeApplyDynamicsPointImpulse = unsafe extern "C" fn(
    *mut c_void,
    NativeDynamicsPointImpulseRequest,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeReadDynamicsRagdoll = unsafe extern "C" fn(
    *mut c_void,
    NativeDynamicsRagdollHandle,
    *mut NativeDynamicsRagdollResult,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeCreateDynamicsSeveredPart = unsafe extern "C" fn(
    *mut c_void,
    NativeDynamicsSeveredPartRequest,
    *mut NativeDynamicsSeveredPartHandle,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeDestroyDynamicsSeveredPart = unsafe extern "C" fn(
    *mut c_void,
    NativeDynamicsSeveredPartHandle,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeReadDynamicsSeveredPart = unsafe extern "C" fn(
    *mut c_void,
    NativeDynamicsSeveredPartHandle,
    *mut NativeDynamicsSeveredPartReadout,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeCreateDynamicsSoftBody = unsafe extern "C" fn(
    *mut c_void,
    *const NativeDynamicsSoftBodyRequest,
    *mut NativeDynamicsSoftBodyHandle,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeDestroyDynamicsSoftBody = unsafe extern "C" fn(
    *mut c_void,
    NativeDynamicsSoftBodyHandle,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeConfigureDynamicsSoftBodies = unsafe extern "C" fn(
    *mut c_void,
    NativeDynamicsSoftBodySettingsRequest,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeUpdateDynamicsSoftBodyMaterial = unsafe extern "C" fn(
    *mut c_void,
    NativeDynamicsSoftBodyMaterialRequest,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetDynamicsSoftBodyPins = unsafe extern "C" fn(
    *mut c_void,
    *const NativeDynamicsSoftBodyPinsRequest,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetDynamicsSoftBodyTargets = unsafe extern "C" fn(
    *mut c_void,
    *const NativeDynamicsSoftBodyTargetsRequest,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetDynamicsSoftBodyBodyAttachments = unsafe extern "C" fn(
    *mut c_void,
    *const NativeDynamicsSoftBodyBodyAttachmentsRequest,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetDynamicsSoftBodyJointAttachments = unsafe extern "C" fn(
    *mut c_void,
    *const NativeDynamicsSoftBodyJointAttachmentsRequest,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetDynamicsSoftBodyForces = unsafe extern "C" fn(
    *mut c_void,
    NativeDynamicsSoftBodyForcesRequest,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeApplyDynamicsSoftBodyVelocityChange = unsafe extern "C" fn(
    *mut c_void,
    NativeDynamicsSoftBodyVelocityChangeRequest,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeApplyDynamicsSoftBodyRadialVelocityChange = unsafe extern "C" fn(
    *mut c_void,
    NativeDynamicsSoftBodyRadialRequest,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeReadDynamicsSoftBody = unsafe extern "C" fn(
    *mut c_void,
    NativeDynamicsSoftBodyHandle,
    *mut NativeDynamicsSoftBodyReadout,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeReadDynamicsSoftBodyParticles = unsafe extern "C" fn(
    *mut c_void,
    NativeDynamicsSoftBodyHandle,
    *mut NativeDynamicsSoftBodyParticlesResult,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeCreateDynamicsSoftBodyAppearance = unsafe extern "C" fn(
    *mut c_void,
    NativeDynamicsSoftBodyAppearanceRequest,
    *mut NativeAppearanceHandle,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeCreateDynamicsWorld = unsafe extern "C" fn(
    *mut c_void,
    NativeDynamicsWorldConfig,
    *mut NativeDynamicsWorldHandle,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeDestroyDynamicsWorld = unsafe extern "C" fn(
    *mut c_void,
    NativeDynamicsWorldHandle,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeCreateDynamicsBody = unsafe extern "C" fn(
    *mut c_void,
    *const NativeDynamicsCreateBodyRequest,
    *mut NativeDynamicsBodyHandle,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeCreateDynamicsCuboidBody = unsafe extern "C" fn(
    *mut c_void,
    *const NativeDynamicsCreateCuboidBodyRequest,
    *mut NativeDynamicsBodyHandle,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeCreateDynamicsSphereBodyWithProperties = unsafe extern "C" fn(
    *mut c_void,
    *const NativeDynamicsCreateSphereBodyPropertiesRequest,
    *mut NativeDynamicsBodyHandle,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeCreateDynamicsCapsuleBody = unsafe extern "C" fn(
    *mut c_void,
    *const NativeDynamicsCreateCapsuleBodyRequest,
    *mut NativeDynamicsBodyHandle,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeCreateDynamicsCompoundBody = unsafe extern "C" fn(
    *mut c_void,
    *const NativeDynamicsCreateCompoundBodyRequest,
    *mut NativeDynamicsBodyHandle,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeBindDynamicsWorldCollision = unsafe extern "C" fn(
    *mut c_void,
    NativeDynamicsWorldCollisionBindingRequest,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeRebaseDynamicsWorldOrigin = unsafe extern "C" fn(
    *mut c_void,
    NativeDynamicsRebaseWorldOriginRequest,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeDestroyDynamicsBody = unsafe extern "C" fn(
    *mut c_void,
    NativeDynamicsBodyHandle,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeStepDynamics = unsafe extern "C" fn(
    *mut c_void,
    *const NativeDynamicsStepRequest,
    *mut NativeDynamicsStepReceipt,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetDynamicsWater = unsafe extern "C" fn(
    *mut c_void,
    *const NativeDynamicsWaterRequest,
    *mut NativeDynamicsWaterReceipt,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetDynamicsHull = unsafe extern "C" fn(
    *mut c_void,
    *const NativeDynamicsHullRequest,
    *mut NativeDynamicsHullReceipt,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeStepAndReadDynamics = unsafe extern "C" fn(
    *mut c_void,
    *const NativeDynamicsStepAndReadRequest,
    *mut NativeDynamicsStepAndReadResult,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeReadDynamics = unsafe extern "C" fn(
    *mut c_void,
    NativeDynamicsReadRequest,
    *mut NativeDynamicsReadout,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeResetDynamics = unsafe extern "C" fn(
    *mut c_void,
    NativeDynamicsResetRequest,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeMoveDynamicsBodyKinematic = unsafe extern "C" fn(
    *mut c_void,
    NativeDynamicsBodyKinematicRequest,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeReleaseDynamicsBodyKinematic = unsafe extern "C" fn(
    *mut c_void,
    NativeDynamicsBodyHandle,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeUpdateDynamicsBody = unsafe extern "C" fn(
    *mut c_void,
    NativeDynamicsUpdateBodyRequest,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeReadDynamicsWorld = unsafe extern "C" fn(
    *mut c_void,
    NativeDynamicsWorldReadRequest,
    *mut NativeDynamicsWorldResult,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeCastDynamicsRay = unsafe extern "C" fn(
    *mut c_void,
    *const NativeDynamicsRayCastRequest,
    *mut NativeDynamicsRayHit,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeReplaceDynamicsBody = unsafe extern "C" fn(
    *mut c_void,
    NativeDynamicsReplaceBodyRequest,
    *mut NativeDynamicsBodyHandle,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeReplaceDynamicsCuboidBody = unsafe extern "C" fn(
    *mut c_void,
    NativeDynamicsReplaceCuboidBodyRequest,
    *mut NativeDynamicsBodyHandle,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeReplaceDynamicsSphereBody = unsafe extern "C" fn(
    *mut c_void,
    NativeDynamicsReplaceSphereBodyRequest,
    *mut NativeDynamicsBodyHandle,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeReplaceDynamicsCapsuleBody = unsafe extern "C" fn(
    *mut c_void,
    NativeDynamicsReplaceCapsuleBodyRequest,
    *mut NativeDynamicsBodyHandle,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeCreateSpatialSession = unsafe extern "C" fn(
    *mut c_void,
    NativeSpatialSessionConfig,
    *mut NativeSpatialSessionHandle,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeDestroySpatialSession = unsafe extern "C" fn(
    *mut c_void,
    NativeSpatialSessionHandle,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeMotionResolve = unsafe extern "C" fn(
    *mut c_void,
    *const NativeMotionResolveRequest,
    *mut NativeMotionResolveReceipt,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeReplaceCollision = unsafe extern "C" fn(
    *mut c_void,
    *const NativeCollisionReplaceRequest,
    *mut NativeCollisionReplaceReceipt,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeApplyCollisionResidency = unsafe extern "C" fn(
    *mut c_void,
    *const NativeCollisionResidencyRequest,
    *mut NativeCollisionReplaceReceipt,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeReadCollisionResidency = unsafe extern "C" fn(
    *mut c_void,
    NativeCollisionResidencyReadRequest,
    *mut NativeCollisionResidencyReadout,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeReplaceSpatialContentArtifact = unsafe extern "C" fn(
    *mut c_void,
    *const NativeSpatialContentArtifactReplaceRequest,
    *mut NativeSpatialContentArtifactReplaceReceipt,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeApplySpatialContentArtifactResidency = unsafe extern "C" fn(
    *mut c_void,
    *const NativeSpatialContentArtifactResidencyRequest,
    *mut NativeSpatialContentArtifactResidencyReceipt,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeReadSpatialContentArtifact = unsafe extern "C" fn(
    *mut c_void,
    NativeSpatialContentArtifactReadRequest,
    *mut NativeSpatialContentArtifactReadout,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeReplaceNavigation = unsafe extern "C" fn(
    *mut c_void,
    *const NativeNavigationReplaceRequest,
    *mut NativeNavigationReplaceReceipt,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeReplaceVoxelNavigation = unsafe extern "C" fn(
    *mut c_void,
    *const NativeNavigationVoxelReplaceRequest,
    *mut NativeNavigationReplaceReceipt,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeReplaceCollisionNavigation = unsafe extern "C" fn(
    *mut c_void,
    *const NativeCollisionNavigationReplaceRequest,
    *mut NativeCollisionNavigationReplaceReceipt,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeReadCollisionNavigation = unsafe extern "C" fn(
    *mut c_void,
    NativeCollisionNavigationReadRequest,
    *mut NativeCollisionNavigationReadout,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeReadCollisionNavigationChanges = unsafe extern "C" fn(
    *mut c_void,
    NativeCollisionNavigationChangesRequest,
    *mut NativeCollisionNavigationChangesResult,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeDefaultCollisionNavigationConfig =
    unsafe extern "C" fn(*mut c_void, *mut NativeCollisionNavigationConfig) -> i32;
pub type NativeExplainCollisionNavigationColumn = unsafe extern "C" fn(
    *mut c_void,
    *const NativeCollisionNavigationColumnRequest,
    *mut NativeCollisionNavigationColumnResult,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeExplainCollisionNavigationEdge = unsafe extern "C" fn(
    *mut c_void,
    *const NativeCollisionNavigationEdgeRequest,
    *mut NativeCollisionNavigationEdgeReadout,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeReplaceNavigationTraversal = unsafe extern "C" fn(
    *mut c_void,
    *const NativeNavigationTraversalReplaceRequest,
    *mut NativeNavigationTraversalReplaceReceipt,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeClearNavigationTraversal = unsafe extern "C" fn(
    *mut c_void,
    NativeNavigationTraversalClearRequest,
    *mut NativeNavigationTraversalReplaceReceipt,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetNavigationAreas = unsafe extern "C" fn(
    *mut c_void,
    *const NativeNavigationAreasRequest,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeReplaceVolumetricNavigationTraversal = unsafe extern "C" fn(
    *mut c_void,
    *const NativeNavigationVolumetricTraversalReplaceRequest,
    *mut NativeNavigationVolumetricTraversalReplaceReceipt,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeClearVolumetricNavigationTraversal = unsafe extern "C" fn(
    *mut c_void,
    NativeNavigationVolumetricTraversalClearRequest,
    *mut NativeNavigationVolumetricTraversalReplaceReceipt,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeReadSpatialMap = unsafe extern "C" fn(
    *mut c_void,
    *const NativeSpatialMapRequest,
    *mut NativeSpatialMapResult,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeReadNavigationGrids = unsafe extern "C" fn(
    *mut c_void,
    NativeNavigationGridsRequest,
    *mut NativeNavigationGridsResult,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeReadNavigationProjection = unsafe extern "C" fn(
    *mut c_void,
    NativeNavigationProjectionReadRequest,
    *mut NativeNavigationProjectionReadout,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeRequestNavigationPath = unsafe extern "C" fn(
    *mut c_void,
    *const NativeNavigationPathRequest,
    *mut NativeNavigationPathResult,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeRequestWeightedNavigationPath = unsafe extern "C" fn(
    *mut c_void,
    *const NativeNavigationWeightedPathRequest,
    *mut NativeNavigationWeightedPathResult,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeRequestWeightedVolumetricNavigationPath = unsafe extern "C" fn(
    *mut c_void,
    NativeNavigationVolumetricWeightedPathRequest,
    *mut NativeNavigationVolumetricWeightedPathResult,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeRequestVolumetricNavigationPath = unsafe extern "C" fn(
    *mut c_void,
    NativeNavigationVolumetricPathRequest,
    *mut NativeNavigationPathResult,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeClearNavigation = unsafe extern "C" fn(
    *mut c_void,
    NativeNavigationClearRequest,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeDefaultCharacterControllerConfig =
    unsafe extern "C" fn(*mut c_void, *mut NativeCharacterControllerConfig) -> i32;
pub type NativeValidateCharacterControllerConfig = unsafe extern "C" fn(
    *mut c_void,
    *const NativeCharacterControllerConfig,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeValidateCharacterControllerCommand = unsafe extern "C" fn(
    *mut c_void,
    *const NativeCharacterControllerValidationRequest,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeProposeCharacterStep = unsafe extern "C" fn(
    *mut c_void,
    *const NativeCharacterStepRequest,
    *mut NativeCharacterStepReceipt,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeDefaultCrawlerConfig =
    unsafe extern "C" fn(*mut c_void, *mut NativeCrawlerConfig) -> i32;
pub type NativeProposeCrawlerStep = unsafe extern "C" fn(
    *mut c_void,
    *const NativeCrawlerStepRequest,
    *mut NativeCrawlerStepReceipt,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeDefaultSurfaceNavigationConfig =
    unsafe extern "C" fn(*mut c_void, *mut NativeSurfaceNavigationConfig) -> i32;
pub type NativeReplaceSurfaceNavigation = unsafe extern "C" fn(
    *mut c_void,
    *const NativeSurfaceNavigationReplaceRequest,
    *mut NativeSurfaceNavigationReplaceReceipt,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeReadSurfaceNavigation = unsafe extern "C" fn(
    *mut c_void,
    NativeSurfaceNavigationReadRequest,
    *mut NativeSurfaceNavigationReadout,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeRequestSurfaceNavigationPath = unsafe extern "C" fn(
    *mut c_void,
    NativeSurfaceNavigationPathRequest,
    *mut NativeSurfaceNavigationPathResult,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeExplainSurfaceNavigationCell = unsafe extern "C" fn(
    *mut c_void,
    *const NativeSurfaceNavigationCellRequest,
    *mut NativeSurfaceNavigationCellReadout,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeExplainSurfaceNavigationEdge = unsafe extern "C" fn(
    *mut c_void,
    *const NativeSurfaceNavigationEdgeRequest,
    *mut NativeSurfaceNavigationEdgeReadout,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeCaptureCharacterContinuation = unsafe extern "C" fn(
    *mut c_void,
    NativeCharacterContinuationCaptureRequest,
    *mut NativeCharacterContinuationCheckpoint,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeReadCharacterController = unsafe extern "C" fn(
    *mut c_void,
    NativeCharacterControllerReadRequest,
    *mut NativeCharacterControllerResult,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeEvaluateNavigationStep = unsafe extern "C" fn(
    *mut c_void,
    *const NativeNavigationStepRequest,
    *mut NativeNavigationStepResult,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeEvaluateNavigationWaypoint = unsafe extern "C" fn(
    *mut c_void,
    *const NativeNavigationStepRequest,
    *mut NativeNavigationWaypointReadout,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeReadSpatialProjection = unsafe extern "C" fn(
    *mut c_void,
    NativeSpatialProjectionReadRequest,
    *mut NativeSpatialProjectionReadout,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeSpatialContainsPoint = unsafe extern "C" fn(
    *mut c_void,
    NativeSpatialContainsPointRequest,
    *mut NativeSpatialQueryReceipt,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeSpatialRaycast = unsafe extern "C" fn(
    *mut c_void,
    *const NativeSpatialRaycastRequest,
    *mut NativeSpatialHit,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeQueryPerception = unsafe extern "C" fn(
    *mut c_void,
    *const NativePerceptionQueryRequest,
    *mut NativePerceptionReadoutResult,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeSpatialSegmentCast = unsafe extern "C" fn(
    *mut c_void,
    *const NativeSpatialSegmentCastRequest,
    *mut NativeSpatialHit,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeSpatialOverlapAabb = unsafe extern "C" fn(
    *mut c_void,
    *const NativeSpatialAabbQueryRequest,
    *mut NativeSpatialQueryReceipt,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeSpatialSweepAabb = unsafe extern "C" fn(
    *mut c_void,
    *const NativeSpatialAabbQueryRequest,
    *mut NativeSpatialQueryReceipt,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeSpatialCastCapsule = unsafe extern "C" fn(
    *mut c_void,
    *const NativeSpatialCapsuleQueryRequest,
    *mut NativeSpatialHit,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeSpatialOverlapCapsule = unsafe extern "C" fn(
    *mut c_void,
    *const NativeSpatialCapsuleQueryRequest,
    *mut NativeSpatialHit,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeSpatialOverlapContacts = unsafe extern "C" fn(
    *mut c_void,
    *const NativeSpatialContactQueryRequest,
    *mut NativeSpatialContactResult,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeSpatialSampleLight = unsafe extern "C" fn(
    *mut c_void,
    *const NativeSpatialLightRequest,
    *mut NativeSpatialLightResult,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetSoundSolids = unsafe extern "C" fn(
    *mut c_void,
    *const NativeSoundSolidsRequest,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeSpatialSweepContacts = unsafe extern "C" fn(
    *mut c_void,
    *const NativeSpatialContactQueryRequest,
    *mut NativeSpatialContactResult,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeSpatialReadCollisionGeometry = unsafe extern "C" fn(
    *mut c_void,
    *const NativeSpatialCollisionGeometryRequest,
    *mut NativeSpatialCollisionGeometryResult,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeSpatialPickVoxel = unsafe extern "C" fn(
    *mut c_void,
    NativeSpatialPickRequest,
    *mut NativeSpatialHit,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeSpatialRegisterTrigger = unsafe extern "C" fn(
    *mut c_void,
    *const NativeSpatialTriggerRegisterRequest,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeSpatialReconcileTriggers = unsafe extern "C" fn(
    *mut c_void,
    *const NativeSpatialTriggerReconcileRequest,
    *mut NativeSpatialTriggerReconcileResult,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeSpatialSetTriggerActive = unsafe extern "C" fn(
    *mut c_void,
    *const NativeSpatialTriggerSetActiveRequest,
    *mut NativeSpatialTriggerLifecycleResult,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeSpatialRestoreTriggers = unsafe extern "C" fn(
    *mut c_void,
    *const NativeSpatialTriggerRestoreRequest,
    *mut NativeSpatialTriggerRestoreReceipt,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeSpatialReadTrigger = unsafe extern "C" fn(
    *mut c_void,
    NativeSpatialTriggerReadRequest,
    *mut NativeSpatialTriggerReadResult,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeSpatialQueryTriggersAtPoints = unsafe extern "C" fn(
    *mut c_void,
    *const NativeSpatialTriggerPointQueryRequest,
    *mut NativeSpatialTriggerPointQueryResult,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeWorldOriginPrepare = unsafe extern "C" fn(
    *mut c_void,
    *const NativeWorldOriginPrepareRequest,
    *mut NativeWorldOriginPreparedHandle,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeWorldOriginRead = unsafe extern "C" fn(
    *mut c_void,
    NativeWorldOriginReadRequest,
    *mut NativeWorldOriginReadout,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeWorldOriginReadPrepared = unsafe extern "C" fn(
    *mut c_void,
    NativeWorldOriginPreparedReadRequest,
    *mut NativeWorldOriginPreparedResult,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeWorldOriginCommit = unsafe extern "C" fn(
    *mut c_void,
    NativeWorldOriginCommitRequest,
    *mut NativeWorldOriginCommitReceipt,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeDestroyWorldOriginPrepared = unsafe extern "C" fn(
    *mut c_void,
    NativeWorldOriginPreparedHandle,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeOpenRenderResource = unsafe extern "C" fn(
    *mut c_void,
    *const NativeRenderResourceRequest,
    *mut NativeRenderResourceInfo,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeOpenAudioClip = unsafe extern "C" fn(
    *mut c_void,
    *const NativeAudioClipRequest,
    *mut NativeAudioClipHandle,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativePlayVideoFromContent = unsafe extern "C" fn(
    *mut c_void,
    *const NativePlayVideoFromContentRequest,
    *mut NativeVideoPlaybackHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeStopVideo = unsafe extern "C" fn(
    *mut c_void,
    NativeVideoPlaybackHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeSkipVideo = unsafe extern "C" fn(
    *mut c_void,
    NativeVideoPlaybackHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeReadVideo = unsafe extern "C" fn(
    *mut c_void,
    *mut NativeVideoReadout,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeReadVideoRealization = unsafe extern "C" fn(
    *mut c_void,
    *mut NativeVideoRealizationResult,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeOpenAudioClipFromContent = unsafe extern "C" fn(
    *mut c_void,
    *const NativeAudioClipFromContentRequest,
    *mut NativeAudioClipHandle,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeDestroyAudioClip = unsafe extern "C" fn(
    *mut c_void,
    NativeAudioClipHandle,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativePreloadOptionalAudioClip = unsafe extern "C" fn(
    *mut c_void,
    *const NativeAudioClipRequest,
    *mut NativeAudioOptionalPreloadReceipt,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeEmitAudio = unsafe extern "C" fn(
    *mut c_void,
    *const NativeAudioEmitRequest,
    *mut NativeAudioSignalHandle,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeRetireAudioOneShot = unsafe extern "C" fn(
    *mut c_void,
    NativeAudioSignalHandle,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeCreateAudioVoice = unsafe extern "C" fn(
    *mut c_void,
    *const NativeAudioSourceDescriptor,
    *mut NativeAudioVoiceHandle,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeUpdateAudioVoice = unsafe extern "C" fn(
    *mut c_void,
    *const NativeAudioVoiceUpdateRequest,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeReplaceAudioVoice = unsafe extern "C" fn(
    *mut c_void,
    *const NativeAudioVoiceReplaceRequest,
    *mut NativeAudioVoiceHandle,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeDestroyAudioVoice = unsafe extern "C" fn(
    *mut c_void,
    NativeAudioVoiceHandle,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeControlAudioVoice = unsafe extern "C" fn(
    *mut c_void,
    *const NativeAudioVoiceControlRequest,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetAudioBusVolume = unsafe extern "C" fn(
    *mut c_void,
    *const NativeAudioBusVolumeRequest,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetAudioBusMuted = unsafe extern "C" fn(
    *mut c_void,
    *const NativeAudioBusMutedRequest,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetAudioBusClock = unsafe extern "C" fn(
    *mut c_void,
    *const NativeAudioBusClockRequest,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetAudioBusLowPass = unsafe extern "C" fn(
    *mut c_void,
    *const NativeAudioBusLowPassRequest,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeReadAudio = unsafe extern "C" fn(
    *mut c_void,
    *mut NativeAudioResult,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeReadAudioVoice = unsafe extern "C" fn(
    *mut c_void,
    *const NativeAudioVoiceReadRequest,
    *mut NativeAudioVoiceReadout,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetAudioAcousticSpace = unsafe extern "C" fn(
    *mut c_void,
    *const NativeAudioAcousticSpaceRequest,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeClearAudioAcousticSpace = unsafe extern "C" fn(
    *mut c_void,
    *const NativeAudioClearAcousticSpaceRequest,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeQueryAudioArrival = unsafe extern "C" fn(
    *mut c_void,
    *const NativeAudioArrivalRequest,
    *mut NativeAudioArrivalResult,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeReadAudioBus = unsafe extern "C" fn(
    *mut c_void,
    *const NativeAudioBusReadRequest,
    *mut NativeAudioBusReadout,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeReadAudioRealization = unsafe extern "C" fn(
    *mut c_void,
    *mut NativeAudioRealizationResult,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeCreateMaterial = unsafe extern "C" fn(
    *mut c_void,
    NativeMaterialRequest,
    *mut NativeMaterialHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeCreateAuthoredMaterial = unsafe extern "C" fn(
    *mut c_void,
    *const NativeAuthoredMaterialAppearanceRequest,
    *mut NativeMaterialHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeCreateTerrainLayerMaterial = unsafe extern "C" fn(
    *mut c_void,
    *const crate::NativeTerrainLayerMaterialRequest,
    *mut NativeMaterialHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetCubeRelief = unsafe extern "C" fn(
    *mut c_void,
    *const crate::NativeCubeReliefRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeUpdateMaterial = unsafe extern "C" fn(
    *mut c_void,
    NativeMaterialUpdateRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeReplaceMaterial = unsafe extern "C" fn(
    *mut c_void,
    NativeMaterialUpdateRequest,
    *mut NativeMaterialHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeDestroyMaterial = unsafe extern "C" fn(
    *mut c_void,
    NativeMaterialHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeCreatePrimitiveAppearance = unsafe extern "C" fn(
    *mut c_void,
    NativePrimitiveAppearanceRequest,
    *mut NativeAppearanceHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeCreateMeshResource = unsafe extern "C" fn(
    *mut c_void,
    *const NativeMeshResourceCreateRequest,
    *mut NativeMeshResourceHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeDestroyMeshResource = unsafe extern "C" fn(
    *mut c_void,
    NativeMeshResourceHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeCreateMeshAppearance = unsafe extern "C" fn(
    *mut c_void,
    NativeMeshResourceHandle,
    *mut NativeAppearanceHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeCreateFoliageMesh = unsafe extern "C" fn(
    *mut c_void,
    *const NativeFoliageMeshRequest,
    *mut NativeMeshResourceHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeCreateCubeMesh = unsafe extern "C" fn(
    *mut c_void,
    *const NativeCubeMeshRequest,
    *mut NativeMeshResourceHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativePartitionMesh = unsafe extern "C" fn(
    *mut c_void,
    NativeMeshPartitionRequest,
    *mut NativeMeshPartitionHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeReadMeshPartition = unsafe extern "C" fn(
    *mut c_void,
    NativeMeshPartitionHandle,
    *mut NativeMeshPartitionReadout,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeTakeMeshPartitionPart = unsafe extern "C" fn(
    *mut c_void,
    NativeMeshPartitionPartRequest,
    *mut NativeMeshResourceHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeDestroyMeshPartition = unsafe extern "C" fn(
    *mut c_void,
    NativeMeshPartitionHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;

pub type NativeCreateStaticMeshAppearance = unsafe extern "C" fn(
    *mut c_void,
    *const NativeStaticMeshAppearanceRequest,
    *mut NativeAppearanceHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeCreateStaticMeshContentAppearance = unsafe extern "C" fn(
    *mut c_void,
    *const NativeStaticMeshContentAppearanceRequest,
    *mut NativeAppearanceHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeUpdateStaticMeshMaterials = unsafe extern "C" fn(
    *mut c_void,
    *const NativeStaticMeshMaterialUpdateRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeUpdateStaticMeshMaterialFactors = unsafe extern "C" fn(
    *mut c_void,
    *const NativeStaticMeshMaterialFactorsRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeCreateSpriteAppearance = unsafe extern "C" fn(
    *mut c_void,
    NativeSpriteAppearanceRequest,
    *mut NativeAppearanceHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeCreateSpriteAtlas = unsafe extern "C" fn(
    *mut c_void,
    *const NativeSpriteAtlasCreateRequest,
    *mut NativeSpriteAtlasHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeDestroySpriteAtlas = unsafe extern "C" fn(
    *mut c_void,
    NativeSpriteAtlasHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeCreateSpriteFromAtlas = unsafe extern "C" fn(
    *mut c_void,
    NativeSpriteFromAtlasRequest,
    *mut NativeAppearanceHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeCreateSpriteBatch = unsafe extern "C" fn(
    *mut c_void,
    *const NativeSpriteBatchRequest,
    *mut NativeAppearanceHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetSpriteFrame = unsafe extern "C" fn(
    *mut c_void,
    NativeSpriteFrameUpdateRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetSpriteViewport = unsafe extern "C" fn(
    *mut c_void,
    NativeSpriteViewportUpdateRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetSpriteEmission = unsafe extern "C" fn(
    *mut c_void,
    NativeSpriteEmissionUpdateRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeReadSprite = unsafe extern "C" fn(
    *mut c_void,
    NativeAppearanceHandle,
    *mut NativeSpriteReadout,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeCreateSpritePlayback = unsafe extern "C" fn(
    *mut c_void,
    *const NativeSpritePlaybackCreateRequest,
    *mut NativeSpritePlaybackHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeDestroySpritePlayback = unsafe extern "C" fn(
    *mut c_void,
    NativeSpritePlaybackHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeControlSpritePlayback = unsafe extern "C" fn(
    *mut c_void,
    NativeSpritePlaybackControlRequest,
    *mut NativeSpritePlaybackReadout,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeSelectSpritePlaybackFrame = unsafe extern "C" fn(
    *mut c_void,
    NativeSpritePlaybackFrameSelectionRequest,
    *mut NativeSpritePlaybackReadout,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeAdvanceSpritePlayback = unsafe extern "C" fn(
    *mut c_void,
    *const NativeSpritePlaybackAdvanceRequest,
    *mut NativeSpritePlaybackAdvanceResult,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeSampleSpritePlayback = unsafe extern "C" fn(
    *mut c_void,
    NativeSpritePlaybackSampleRequest,
    *mut NativeSpritePlaybackSample,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeReadSpritePlayback = unsafe extern "C" fn(
    *mut c_void,
    NativeSpritePlaybackHandle,
    *mut NativeSpritePlaybackReadout,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeDestroyAppearance = unsafe extern "C" fn(
    *mut c_void,
    NativeAppearanceHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativePublishAppearanceSnapshot = unsafe extern "C" fn(
    *mut c_void,
    *const NativeAppearanceFact,
    usize,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeCreateLight = unsafe extern "C" fn(
    *mut c_void,
    NativeLightRequest,
    *mut NativeLightHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeUpdateLight = unsafe extern "C" fn(
    *mut c_void,
    NativeLightUpdateRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeReplaceLight = unsafe extern "C" fn(
    *mut c_void,
    NativeLightUpdateRequest,
    *mut NativeLightHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeDestroyLight = unsafe extern "C" fn(
    *mut c_void,
    NativeLightHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeReadLight = unsafe extern "C" fn(
    *mut c_void,
    NativeLightHandle,
    *mut NativeLightReadout,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeReadResourcePreparation = unsafe extern "C" fn(
    *mut c_void,
    *mut NativeResourcePreparationReadout,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeReadPresentation = unsafe extern "C" fn(
    *mut c_void,
    *mut NativePresentationReadout,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeCreatePresentationBillboard = unsafe extern "C" fn(
    *mut c_void,
    *const NativePresentationBillboardDescriptor,
    *mut NativePresentationBillboardHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeUpdatePresentationBillboard = unsafe extern "C" fn(
    *mut c_void,
    NativePresentationBillboardHandle,
    *const NativePresentationBillboardDescriptor,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeCreatePresentationStructuredBillboard = unsafe extern "C" fn(
    *mut c_void,
    *const NativePresentationStructuredBillboardDescriptor,
    *mut NativePresentationBillboardHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeUpdatePresentationStructuredBillboard = unsafe extern "C" fn(
    *mut c_void,
    NativePresentationBillboardHandle,
    *const NativePresentationStructuredBillboardDescriptor,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeDestroyPresentationBillboard = unsafe extern "C" fn(
    *mut c_void,
    NativePresentationBillboardHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeEmitPresentationParticles = unsafe extern "C" fn(
    *mut c_void,
    *const NativePresentationParticleDescriptor,
    *mut NativePresentationParticleEmissionReceipt,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeCreatePresentationEmitter = unsafe extern "C" fn(
    *mut c_void,
    *const NativePresentationParticleDescriptor,
    *mut NativePresentationEmitterHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeUpdatePresentationEmitter = unsafe extern "C" fn(
    *mut c_void,
    NativePresentationEmitterHandle,
    *const NativePresentationParticleDescriptor,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeDestroyPresentationEmitter = unsafe extern "C" fn(
    *mut c_void,
    NativePresentationEmitterHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeShiftPresentationParticles = unsafe extern "C" fn(
    *mut c_void,
    crate::NativeVec3,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetPresentationParticlePlaces = unsafe extern "C" fn(
    *mut c_void,
    *const crate::NativePresentationParticlePlacesRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeReadPresentationFacts = unsafe extern "C" fn(
    *mut c_void,
    *mut NativePresentationFactsResult,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeOpenAnimatedMesh = unsafe extern "C" fn(
    *mut c_void,
    *const NativeAnimatedMeshResourceRequest,
    *mut NativeRenderResourceHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeOpenAnimationClipPack = unsafe extern "C" fn(
    *mut c_void,
    *const NativeAnimationClipPackResourceRequest,
    *mut NativeRenderResourceHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeAssociateAnimationClipPack = unsafe extern "C" fn(
    *mut c_void,
    *const NativeAnimationClipPackAssociationRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeFitAnimationClipTranslation = unsafe extern "C" fn(
    *mut c_void,
    *const NativeAnimationClipTranslationFitRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetSplatAppearance = unsafe extern "C" fn(
    *mut c_void,
    *const NativeSplatAppearanceRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetSplatGroupTint = unsafe extern "C" fn(
    *mut c_void,
    *const NativeSplatGroupTintRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetSplatColorSet = unsafe extern "C" fn(
    *mut c_void,
    *const NativeSplatColorSetRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetInstanceParameter = unsafe extern "C" fn(
    *mut c_void,
    *const NativeInstanceParameterRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeCreateAnimatedMeshAppearance = unsafe extern "C" fn(
    *mut c_void,
    *const NativeAnimatedMeshAppearanceRequest,
    *mut NativeAppearanceHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetAnimatedMeshInspection = unsafe extern "C" fn(
    *mut c_void,
    *const NativeAnimatedMeshInspectionRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeUpdateAnimatedMeshMaterials = unsafe extern "C" fn(
    *mut c_void,
    *const NativeAnimatedMeshMaterialUpdateRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeUpdateAnimatedMeshMaterialFactors = unsafe extern "C" fn(
    *mut c_void,
    *const NativeAnimatedMeshMaterialFactorsRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeCreateAnimationInstance = unsafe extern "C" fn(
    *mut c_void,
    *const NativeAnimationInstanceRequest,
    *mut NativeAnimationInstanceHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeDestroyAnimationInstance = unsafe extern "C" fn(
    *mut c_void,
    NativeAnimationInstanceHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeReplaceAnimationInstance = unsafe extern "C" fn(
    *mut c_void,
    NativeAnimationInstanceHandle,
    *const NativeAnimationInstanceRequest,
    *mut NativeAnimationInstanceHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetAnimationPlayback = unsafe extern "C" fn(
    *mut c_void,
    *const NativeAnimationPlaybackRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeCreateAnimationGraph = unsafe extern "C" fn(
    *mut c_void,
    *const NativeAnimationGraphCreateRequest,
    *mut NativeAnimationGraphHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeDestroyAnimationGraph = unsafe extern "C" fn(
    *mut c_void,
    NativeAnimationGraphHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeDefineAnimationParameter = unsafe extern "C" fn(
    *mut c_void,
    *const NativeAnimationParameterDefinitionRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeDefineAnimationState = unsafe extern "C" fn(
    *mut c_void,
    *const NativeAnimationStateDefinitionRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeDefineAnimationTransition = unsafe extern "C" fn(
    *mut c_void,
    *const NativeAnimationTransitionDefinitionRequest,
    *mut NativeAnimationTransitionHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeDefineAnimationCondition = unsafe extern "C" fn(
    *mut c_void,
    *const NativeAnimationConditionDefinitionRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeCreateAnimationController = unsafe extern "C" fn(
    *mut c_void,
    *const NativeAnimationControllerCreateRequest,
    *mut NativeAnimationControllerHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeDestroyAnimationController = unsafe extern "C" fn(
    *mut c_void,
    NativeAnimationControllerHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetAnimationFloat = unsafe extern "C" fn(
    *mut c_void,
    *const NativeAnimationSetFloatRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetAnimationBool = unsafe extern "C" fn(
    *mut c_void,
    *const NativeAnimationSetBoolRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeFireAnimationTrigger = unsafe extern "C" fn(
    *mut c_void,
    *const NativeAnimationFireTriggerRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeTickAnimation = unsafe extern "C" fn(
    *mut c_void,
    *const NativeAnimationTickRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeReadAnimationController = unsafe extern "C" fn(
    *mut c_void,
    NativeAnimationControllerHandle,
    *mut NativeAnimationControllerReadout,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeReadAnimation = unsafe extern "C" fn(
    *mut c_void,
    *mut NativeAnimationReadout,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeReadAnimationRealization = unsafe extern "C" fn(
    *mut c_void,
    *mut NativeAnimationRealizationResult,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeCreateCamera = unsafe extern "C" fn(
    *mut c_void,
    *const NativeCameraDescriptor,
    *mut NativeCameraHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeUpdateCamera = unsafe extern "C" fn(
    *mut c_void,
    *const NativeCameraUpdateRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeUpdateCameraSample = unsafe extern "C" fn(
    *mut c_void,
    *const NativeCameraSampleRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeReplaceCamera = unsafe extern "C" fn(
    *mut c_void,
    *const NativeCameraReplaceRequest,
    *mut NativeCameraHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeDestroyCamera = unsafe extern "C" fn(
    *mut c_void,
    NativeCameraHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeCreateCameraTarget = unsafe extern "C" fn(
    *mut c_void,
    *const NativeCameraTargetDescriptor,
    *mut NativeCameraTargetHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeUpdateCameraTarget = unsafe extern "C" fn(
    *mut c_void,
    *const NativeCameraTargetUpdateRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeDestroyCameraTarget = unsafe extern "C" fn(
    *mut c_void,
    NativeCameraTargetHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetCameraComposition = unsafe extern "C" fn(
    *mut c_void,
    *const NativeCameraCompositionRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetActiveCamera = unsafe extern "C" fn(
    *mut c_void,
    NativeCameraHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeClearActiveCamera = unsafe extern "C" fn(
    *mut c_void,
    *const NativeClearActiveCameraRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetSkyBackground = unsafe extern "C" fn(
    *mut c_void,
    NativeRenderResourceHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetSkyBackgroundBlend = unsafe extern "C" fn(
    *mut c_void,
    *const NativeSkyBackgroundBlendRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetFog = unsafe extern "C" fn(
    *mut c_void,
    *const NativeFogRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeReadCameraSurface = unsafe extern "C" fn(
    *mut c_void,
    *mut NativeCameraSurfaceReadout,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeReadCameraViewportAnchor = unsafe extern "C" fn(
    *mut c_void,
    *const NativeCameraViewportAnchorReadRequest,
    *mut NativeCameraViewportAnchorReadout,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetCameraViewportAnchor = unsafe extern "C" fn(
    *mut c_void,
    *const NativeCameraViewportAnchorRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetToneMapping = unsafe extern "C" fn(
    *mut c_void,
    *const NativeToneMappingRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetBloom = unsafe extern "C" fn(
    *mut c_void,
    *const NativeBloomRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetAutoExposure = unsafe extern "C" fn(
    *mut c_void,
    *const NativeAutoExposureRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetColorGrading = unsafe extern "C" fn(
    *mut c_void,
    *const NativeColorGradingRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetAtmosphere = unsafe extern "C" fn(
    *mut c_void,
    *const NativeAtmosphereRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetSunShafts = unsafe extern "C" fn(
    *mut c_void,
    *const NativeSunShaftsRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetStars = unsafe extern "C" fn(
    *mut c_void,
    *const NativeStarsRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetMoon = unsafe extern "C" fn(
    *mut c_void,
    *const NativeMoonRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetWind = unsafe extern "C" fn(
    *mut c_void,
    *const NativeWindRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetClouds = unsafe extern "C" fn(
    *mut c_void,
    *const NativeCloudsRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetWetness = unsafe extern "C" fn(
    *mut c_void,
    *const NativeWetnessRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeReadWetness = unsafe extern "C" fn(
    *mut c_void,
    *mut NativeWetnessReadout,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetSnow = unsafe extern "C" fn(
    *mut c_void,
    *const NativeSnowRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeReadSnow = unsafe extern "C" fn(
    *mut c_void,
    *mut NativeSnowReadout,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetBackdrop = unsafe extern "C" fn(
    *mut c_void,
    *const NativeBackdropRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeClearBackdrop = unsafe extern "C" fn(
    *mut c_void,
    *const NativeClearBackdropRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetCloudRegion = unsafe extern "C" fn(
    *mut c_void,
    *const NativeCloudRegionRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeRemoveCloudRegion = unsafe extern "C" fn(
    *mut c_void,
    *const NativeCloudRegionRemoval,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetCloudLight = unsafe extern "C" fn(
    *mut c_void,
    *const NativeCloudLightRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeRemoveCloudLight = unsafe extern "C" fn(
    *mut c_void,
    *const NativeCloudLightRemoval,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetVolumetricFog = unsafe extern "C" fn(
    *mut c_void,
    *const NativeVolumetricFogRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetFogVolume = unsafe extern "C" fn(
    *mut c_void,
    *const NativeFogVolumeRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetDecal = unsafe extern "C" fn(
    *mut c_void,
    *const NativeDecalRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeRemoveDecal = unsafe extern "C" fn(
    *mut c_void,
    *const NativeDecalRemoval,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetDecalAtlas = unsafe extern "C" fn(
    *mut c_void,
    *const NativeDecalAtlasRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeReadDecals = unsafe extern "C" fn(
    *mut c_void,
    *mut NativeDecalReadout,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeRemoveFogVolume = unsafe extern "C" fn(
    *mut c_void,
    *const NativeFogVolumeRemoval,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetFogRegion = unsafe extern "C" fn(
    *mut c_void,
    *const NativeFogRegionRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeRemoveFogRegion = unsafe extern "C" fn(
    *mut c_void,
    *const NativeFogRegionRemoval,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetFogField = unsafe extern "C" fn(
    *mut c_void,
    *const NativeFogFieldRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeRemoveFogField = unsafe extern "C" fn(
    *mut c_void,
    *const NativeFogFieldRemoval,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetFogStirrer = unsafe extern "C" fn(
    *mut c_void,
    *const NativeFogStirrerRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeRemoveFogStirrer = unsafe extern "C" fn(
    *mut c_void,
    *const NativeFogStirrerRemoval,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetImageEffect = unsafe extern "C" fn(
    *mut c_void,
    *const NativeImageEffectRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetPrecipitation = unsafe extern "C" fn(
    *mut c_void,
    *const NativePrecipitationRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetIndirectLight = unsafe extern "C" fn(
    *mut c_void,
    *const NativeIndirectLightRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetSkyLight = unsafe extern "C" fn(
    *mut c_void,
    *const NativeSkyLightRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeClearSkyBackground = unsafe extern "C" fn(
    *mut c_void,
    *const NativeClearSkyBackgroundRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetBackgroundColor = unsafe extern "C" fn(
    *mut c_void,
    *const NativeSetBackgroundColorRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeOpenUiStream = unsafe extern "C" fn(
    *mut c_void,
    *const NativeUiStreamRequest,
    *mut NativeUiStreamHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeDestroyUiStream = unsafe extern "C" fn(
    *mut c_void,
    NativeUiStreamHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeOpenUiImage = unsafe extern "C" fn(
    *mut c_void,
    *const NativeUiImageRequest,
    *mut NativeUiImageHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeDestroyUiImage = unsafe extern "C" fn(
    *mut c_void,
    NativeUiImageHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeOpenUiFont = unsafe extern "C" fn(
    *mut c_void,
    *const NativeUiFontRequest,
    *mut NativeUiFontHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeDestroyUiFont = unsafe extern "C" fn(
    *mut c_void,
    NativeUiFontHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativePublishUiProjection = unsafe extern "C" fn(
    *mut c_void,
    *const NativeUiProjection,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeDrawKeyedRng = unsafe extern "C" fn(
    *mut c_void,
    *const NativeKeyedRngRequest,
    *mut NativeKeyedRngReceipt,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeDrawLcg15 = unsafe extern "C" fn(
    *mut c_void,
    NativeLcg15Request,
    *mut NativeLcg15Receipt,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeCreateScopedRng = unsafe extern "C" fn(
    *mut c_void,
    *const NativeScopedRngCreateRequest,
    *mut NativeRngHandle,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeForkScopedRng = unsafe extern "C" fn(
    *mut c_void,
    *const NativeScopedRngForkRequest,
    *mut NativeRngHandle,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeDestroyScopedRng =
    unsafe extern "C" fn(*mut c_void, NativeRngHandle, *mut NativeOperationErrorReceipt) -> i32;
pub type NativeNewRngSeed = unsafe extern "C" fn(
    context: *mut c_void,
    result: *mut NativeRngValue,
    error: *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeNextScopedRng = unsafe extern "C" fn(
    *mut c_void,
    NativeRngHandle,
    *mut NativeRngValue,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeNextBoundedScopedRng = unsafe extern "C" fn(
    *mut c_void,
    NativeScopedRngBoundedRequest,
    *mut NativeRngValue,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeOpenPersistenceStore = unsafe extern "C" fn(
    *mut c_void,
    *const NativePersistenceOpenRequest,
    *mut NativePersistenceStoreHandle,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeDestroyPersistenceStore = unsafe extern "C" fn(
    *mut c_void,
    NativePersistenceStoreHandle,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeSavePersistence = unsafe extern "C" fn(
    *mut c_void,
    *const NativePersistenceSaveRequest,
    *mut NativePersistenceSaveReceipt,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeLoadPersistence = unsafe extern "C" fn(
    *mut c_void,
    *const NativePersistenceLoadRequest,
    *mut NativePersistenceBlobHandle,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeDestroyPersistenceBlob = unsafe extern "C" fn(
    *mut c_void,
    NativePersistenceBlobHandle,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeDescribePersistenceBlob = unsafe extern "C" fn(
    *mut c_void,
    NativePersistenceBlobHandle,
    *mut NativePersistenceBlobInfo,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeCopyPersistenceBlob = unsafe extern "C" fn(
    *mut c_void,
    *const NativePersistenceCopyBlobRequest,
    *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeSetDynamicsChainLength = unsafe extern "C" fn(
    *mut c_void,
    NativeDynamicsChainLengthRequest,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeCreateDynamicsFixedChain = unsafe extern "C" fn(
    *mut c_void,
    NativeDynamicsFixedChainRequest,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeCreateDynamicsBodyChain = unsafe extern "C" fn(
    *mut c_void,
    NativeDynamicsBodyChainRequest,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeReadDynamicsChain = unsafe extern "C" fn(
    *mut c_void,
    NativeDynamicsChainRequest,
    *mut NativeDynamicsChainReadout,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeReadDynamicsChainPoint = unsafe extern "C" fn(
    *mut c_void,
    NativeDynamicsChainPointRequest,
    *mut NativeDynamicsChainPointReadout,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeRemoveDynamicsChain = unsafe extern "C" fn(
    *mut c_void,
    NativeDynamicsChainRequest,
    *mut NativeDynamicsChainReleaseReceipt,
    *mut NativeOperationErrorReceipt,
) -> i32;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeDynamicsApi {
    pub context: *mut c_void,
    pub observe_anchor: NativeObserveDynamicsAnchor,
    pub step_with_reactions: NativeStepDynamicsWithReactions,
    pub configure_ropes: NativeConfigureDynamicsRopes,
    pub set_chain_length: NativeSetDynamicsChainLength,
    pub create_fixed_chain: NativeCreateDynamicsFixedChain,
    pub create_body_chain: NativeCreateDynamicsBodyChain,
    pub read_chain: NativeReadDynamicsChain,
    pub read_chain_point: NativeReadDynamicsChainPoint,
    pub remove_chain: NativeRemoveDynamicsChain,
    pub set_fixed_tether: NativeSetDynamicsFixedTether,
    pub set_body_tether: NativeSetDynamicsBodyTether,
    pub remove_tether: NativeRemoveDynamicsTether,
    pub read_tether: NativeReadDynamicsTether,
    pub set_joint: NativeSetDynamicsJoint,
    pub remove_joint: NativeRemoveDynamicsJoint,
    pub create_ragdoll: NativeCreateDynamicsRagdoll,
    pub destroy_ragdoll: NativeDestroyDynamicsRagdoll,
    pub set_ragdoll_blend: NativeSetDynamicsRagdollBlend,
    pub set_ragdoll_drive: NativeSetDynamicsRagdollDrive,
    pub set_ragdoll_wind: NativeSetDynamicsRagdollWind,
    pub apply_ragdoll_impulse: NativeApplyDynamicsRagdollImpulse,
    pub apply_point_impulse: NativeApplyDynamicsPointImpulse,
    pub read_ragdoll: NativeReadDynamicsRagdoll,
    pub create_severed_part: NativeCreateDynamicsSeveredPart,
    pub destroy_severed_part: NativeDestroyDynamicsSeveredPart,
    pub read_severed_part: NativeReadDynamicsSeveredPart,
    pub create_world: NativeCreateDynamicsWorld,
    pub destroy_world: NativeDestroyDynamicsWorld,
    pub create_body: NativeCreateDynamicsBody,
    pub create_cuboid_body: NativeCreateDynamicsCuboidBody,
    pub create_sphere_body_with_properties: NativeCreateDynamicsSphereBodyWithProperties,
    pub create_capsule_body: NativeCreateDynamicsCapsuleBody,
    pub create_compound_body: NativeCreateDynamicsCompoundBody,
    pub bind_world_collision: NativeBindDynamicsWorldCollision,
    pub rebase_world_origin: NativeRebaseDynamicsWorldOrigin,
    pub destroy_body: NativeDestroyDynamicsBody,
    pub step: NativeStepDynamics,
    pub step_and_read: NativeStepAndReadDynamics,
    pub read: NativeReadDynamics,
    pub reset: NativeResetDynamics,
    pub move_body_kinematic: NativeMoveDynamicsBodyKinematic,
    pub release_body_kinematic: NativeReleaseDynamicsBodyKinematic,
    pub update_body: NativeUpdateDynamicsBody,
    pub read_world: NativeReadDynamicsWorld,
    pub cast_ray: NativeCastDynamicsRay,
    pub replace_body: NativeReplaceDynamicsBody,
    pub replace_cuboid_body: NativeReplaceDynamicsCuboidBody,
    pub replace_sphere_body: NativeReplaceDynamicsSphereBody,
    pub replace_capsule_body: NativeReplaceDynamicsCapsuleBody,
    pub set_water: NativeSetDynamicsWater,
    pub set_hull: NativeSetDynamicsHull,
    pub create_soft_body: NativeCreateDynamicsSoftBody,
    pub destroy_soft_body: NativeDestroyDynamicsSoftBody,
    pub configure_soft_bodies: NativeConfigureDynamicsSoftBodies,
    pub update_soft_body_material: NativeUpdateDynamicsSoftBodyMaterial,
    pub set_soft_body_pins: NativeSetDynamicsSoftBodyPins,
    pub set_soft_body_targets: NativeSetDynamicsSoftBodyTargets,
    pub set_soft_body_body_attachments: NativeSetDynamicsSoftBodyBodyAttachments,
    pub set_soft_body_joint_attachments: NativeSetDynamicsSoftBodyJointAttachments,
    pub set_soft_body_forces: NativeSetDynamicsSoftBodyForces,
    pub apply_soft_body_velocity_change: NativeApplyDynamicsSoftBodyVelocityChange,
    pub apply_soft_body_radial_velocity_change: NativeApplyDynamicsSoftBodyRadialVelocityChange,
    pub read_soft_body: NativeReadDynamicsSoftBody,
    pub read_soft_body_particles: NativeReadDynamicsSoftBodyParticles,
    pub create_soft_body_appearance: NativeCreateDynamicsSoftBodyAppearance,
    /// Disposes an appearance `create_soft_body_appearance` made, through
    /// Graphics, which owns it.
    pub destroy_soft_body_appearance: NativeDestroyAppearance,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeMotionApi {
    pub context: *mut c_void,
    pub resolve: NativeMotionResolve,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSpatialApi {
    pub context: *mut c_void,
    pub create_session: NativeCreateSpatialSession,
    pub destroy_session: NativeDestroySpatialSession,
    pub replace_collision: NativeReplaceCollision,
    pub apply_collision_residency: NativeApplyCollisionResidency,
    pub read_collision_residency: NativeReadCollisionResidency,
    pub create_heightfield_collider: NativeCreateHeightfieldCollider,
    pub destroy_heightfield_collider: NativeDestroyHeightfieldCollider,
    pub set_heightfield_collider_focuses: NativeSetHeightfieldColliderFocuses,
    pub read_heightfield_collider_requests: NativeReadHeightfieldColliderRequests,
    pub commit_heightfield_collider_tile: NativeCommitHeightfieldColliderTile,
    pub invalidate_heightfield_collider: NativeInvalidateHeightfieldCollider,
    pub read_heightfield_collider: NativeReadHeightfieldCollider,
    pub replace_content_artifact: NativeReplaceSpatialContentArtifact,
    pub read_content_artifact: NativeReadSpatialContentArtifact,
    pub apply_content_artifact_residency: NativeApplySpatialContentArtifactResidency,
    pub replace_navigation: NativeReplaceNavigation,
    pub replace_voxel_navigation: NativeReplaceVoxelNavigation,
    pub replace_collision_navigation: NativeReplaceCollisionNavigation,
    pub read_collision_navigation: NativeReadCollisionNavigation,
    pub read_collision_navigation_changes: NativeReadCollisionNavigationChanges,
    pub default_collision_navigation_config: NativeDefaultCollisionNavigationConfig,
    pub explain_collision_navigation_column: NativeExplainCollisionNavigationColumn,
    pub explain_collision_navigation_edge: NativeExplainCollisionNavigationEdge,
    pub replace_navigation_traversal: NativeReplaceNavigationTraversal,
    pub clear_navigation_traversal: NativeClearNavigationTraversal,
    pub set_navigation_areas: NativeSetNavigationAreas,
    pub replace_volumetric_navigation_traversal: NativeReplaceVolumetricNavigationTraversal,
    pub clear_volumetric_navigation_traversal: NativeClearVolumetricNavigationTraversal,
    pub read_navigation_projection: NativeReadNavigationProjection,
    pub read_navigation_grids: NativeReadNavigationGrids,
    pub read_map: NativeReadSpatialMap,
    pub request_navigation_path: NativeRequestNavigationPath,
    pub request_weighted_navigation_path: NativeRequestWeightedNavigationPath,
    pub request_weighted_volumetric_navigation_path: NativeRequestWeightedVolumetricNavigationPath,
    pub request_volumetric_navigation_path: NativeRequestVolumetricNavigationPath,
    pub clear_navigation: NativeClearNavigation,
    pub default_character_controller_config: NativeDefaultCharacterControllerConfig,
    pub validate_character_controller_config: NativeValidateCharacterControllerConfig,
    pub validate_character_controller_command: NativeValidateCharacterControllerCommand,
    pub propose_character_step: NativeProposeCharacterStep,
    pub capture_character_continuation: NativeCaptureCharacterContinuation,
    pub read_character_controller: NativeReadCharacterController,
    pub default_crawler_config: NativeDefaultCrawlerConfig,
    pub propose_crawler_step: NativeProposeCrawlerStep,
    pub default_surface_navigation_config: NativeDefaultSurfaceNavigationConfig,
    pub replace_surface_navigation: NativeReplaceSurfaceNavigation,
    pub read_surface_navigation: NativeReadSurfaceNavigation,
    pub request_surface_navigation_path: NativeRequestSurfaceNavigationPath,
    pub explain_surface_navigation_cell: NativeExplainSurfaceNavigationCell,
    pub explain_surface_navigation_edge: NativeExplainSurfaceNavigationEdge,
    pub evaluate_navigation_step: NativeEvaluateNavigationStep,
    pub evaluate_navigation_waypoint: NativeEvaluateNavigationWaypoint,
    pub read_projection: NativeReadSpatialProjection,
    pub contains_point: NativeSpatialContainsPoint,
    pub cast_ray: NativeSpatialRaycast,
    pub cast_segment: NativeSpatialSegmentCast,
    pub overlap_aabb: NativeSpatialOverlapAabb,
    pub sweep_aabb: NativeSpatialSweepAabb,
    pub cast_capsule: NativeSpatialCastCapsule,
    pub overlap_capsule: NativeSpatialOverlapCapsule,
    pub overlap_contacts: NativeSpatialOverlapContacts,
    pub sweep_contacts: NativeSpatialSweepContacts,
    pub sample_light: NativeSpatialSampleLight,
    pub set_sound_solids: NativeSetSoundSolids,
    pub read_collision_geometry: NativeSpatialReadCollisionGeometry,
    pub pick_voxel: NativeSpatialPickVoxel,
    pub register_trigger: NativeSpatialRegisterTrigger,
    pub reconcile_triggers: NativeSpatialReconcileTriggers,
    pub set_trigger_active: NativeSpatialSetTriggerActive,
    pub restore_triggers: NativeSpatialRestoreTriggers,
    pub read_trigger: NativeSpatialReadTrigger,
    pub query_triggers_at_points: NativeSpatialQueryTriggersAtPoints,
}

/// Origin rebasing is a distinct named service family, but shares the Spatial
/// session context because origin and collision scene commit as one unit.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeWorldOriginApi {
    pub context: *mut c_void,
    pub prepare: NativeWorldOriginPrepare,
    pub read: NativeWorldOriginRead,
    pub read_prepared: NativeWorldOriginReadPrepared,
    pub commit: NativeWorldOriginCommit,
    pub destroy_prepared: NativeDestroyWorldOriginPrepared,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeUiApi {
    pub context: *mut c_void,
    pub open_stream: NativeOpenUiStream,
    pub destroy_stream: NativeDestroyUiStream,
    pub publish_projection: NativePublishUiProjection,
    pub open_image: NativeOpenUiImage,
    pub destroy_image: NativeDestroyUiImage,
    pub open_font: NativeOpenUiFont,
    pub destroy_font: NativeDestroyUiFont,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeGraphicsApi {
    pub context: *mut c_void,
    pub open_resource: NativeOpenRenderResource,
    pub read_texture_info: NativeReadTextureResourceInfo,
    pub destroy_resource: NativeDestroyRenderResource,
    pub open_resource_from_content: NativeOpenRenderResourceFromContent,
    pub create_static_mesh_from_content_reference: NativeCreateStaticMeshFromContentReference,
    pub create_material: NativeCreateMaterial,
    pub update_material: NativeUpdateMaterial,
    pub replace_material: NativeReplaceMaterial,
    pub destroy_material: NativeDestroyMaterial,
    pub create_primitive: NativeCreatePrimitiveAppearance,
    pub create_mesh_resource: NativeCreateMeshResource,
    pub destroy_mesh_resource: NativeDestroyMeshResource,
    /// An appearance draws nothing by itself: an object shows it once a
    /// published `AppearanceFact` names it, as with every `Appearance`.
    pub create_mesh_appearance: NativeCreateMeshAppearance,
    pub create_foliage_mesh: NativeCreateFoliageMesh,
    pub create_cube_mesh: NativeCreateCubeMesh,
    pub partition_mesh: NativePartitionMesh,
    pub read_mesh_partition: NativeReadMeshPartition,
    pub take_mesh_partition_part: NativeTakeMeshPartitionPart,
    pub destroy_mesh_partition: NativeDestroyMeshPartition,
    pub create_static_mesh: NativeCreateStaticMeshAppearance,
    pub create_static_mesh_from_content: NativeCreateStaticMeshContentAppearance,
    pub update_static_mesh_materials: NativeUpdateStaticMeshMaterials,
    pub update_static_mesh_material_factors: NativeUpdateStaticMeshMaterialFactors,
    pub create_sprite: NativeCreateSpriteAppearance,
    pub create_sprite_atlas: NativeCreateSpriteAtlas,
    pub destroy_sprite_atlas: NativeDestroySpriteAtlas,
    pub create_sprite_from_atlas: NativeCreateSpriteFromAtlas,
    pub create_sprite_batch: NativeCreateSpriteBatch,
    pub set_sprite_frame: NativeSetSpriteFrame,
    pub set_sprite_viewport: NativeSetSpriteViewport,
    pub set_sprite_emission: NativeSetSpriteEmission,
    pub read_sprite: NativeReadSprite,
    pub create_sprite_playback: NativeCreateSpritePlayback,
    pub destroy_sprite_playback: NativeDestroySpritePlayback,
    pub control_sprite_playback: NativeControlSpritePlayback,
    pub select_sprite_playback_frame: NativeSelectSpritePlaybackFrame,
    pub advance_sprite_playback: NativeAdvanceSpritePlayback,
    pub sample_sprite_playback: NativeSampleSpritePlayback,
    pub read_sprite_playback: NativeReadSpritePlayback,
    pub destroy_appearance: NativeDestroyAppearance,
    pub publish_snapshot: NativePublishAppearanceSnapshot,
    pub publish_changes: NativePublishAppearanceChanges,
    pub publish_overlay_set: NativePublishOverlaySet,
    pub show_overlay_set: NativeShowOverlaySet,
    pub read_landmarks: NativeReadLandmarks,
    pub create_light: NativeCreateLight,
    pub update_light: NativeUpdateLight,
    pub replace_light: NativeReplaceLight,
    pub destroy_light: NativeDestroyLight,
    pub read_light: NativeReadLight,
    pub read_presentation: NativeReadPresentation,
    pub create_authored_material: NativeCreateAuthoredMaterial,
    pub create_terrain_layer_material: NativeCreateTerrainLayerMaterial,
    pub read_resource_preparation: NativeReadResourcePreparation,
    pub set_cube_relief: NativeSetCubeRelief,
}

/// Named renderer-neutral facts. Handles identify product-owned billboard and
/// particle facts only; renderer resource/frame ownership remains in Engine.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePresentationApi {
    pub context: *mut c_void,
    pub create_billboard: NativeCreatePresentationBillboard,
    pub update_billboard: NativeUpdatePresentationBillboard,
    pub create_structured_billboard: NativeCreatePresentationStructuredBillboard,
    pub update_structured_billboard: NativeUpdatePresentationStructuredBillboard,
    pub destroy_billboard: NativeDestroyPresentationBillboard,
    pub emit_particles: NativeEmitPresentationParticles,
    pub create_emitter: NativeCreatePresentationEmitter,
    pub update_emitter: NativeUpdatePresentationEmitter,
    pub destroy_emitter: NativeDestroyPresentationEmitter,
    /// Moves every living particle, as the product does with what it owns
    /// when it moves the world's origin. Emitters anchored in the world stay
    /// where they were put: the product anchors them anew.
    pub shift_particles: NativeShiftPresentationParticles,
    /// The places emitters with that list are born at from now on, for a
    /// fire, a wet roof, a crowd's breath: one emitter in place of one for
    /// each. An empty list takes it away. What lives goes on as it was born.
    pub set_particle_places: NativeSetPresentationParticlePlaces,
    pub read: NativeReadPresentationFacts,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeContentApi {
    pub context: *mut c_void,
    pub load_portable_asset: NativeLoadPortableAsset,
    pub destroy_portable_asset: NativeDestroyPortableAsset,
    pub read_portable_asset: NativeReadPortableAsset,
    pub open_portable_asset_member: NativeOpenPortableAssetMember,
    pub admit_reference: NativeAdmitContentReference,
    pub list_bundles: NativeListContentBundles,
    pub open_bundle: NativeOpenContentBundle,
    pub open_container: NativeOpenContentContainer,
    pub pack_container: NativePackContentContainer,
    pub read_bundle_identity: NativeReadContentBundleIdentity,
    pub destroy_bundle: NativeDestroyContentBundle,
    pub read_bundle_files: NativeReadContentBundleFiles,
    pub open_bundle_reference: NativeOpenContentBundleReference,
    pub open_reference: NativeOpenContentReference,
    pub resolve_reference: NativeResolveContentReference,
    pub destroy_reference: NativeDestroyContentReference,
    pub read_reference_info: NativeReadContentReferenceInfo,
    pub read_bytes: NativeReadContentBytes,
}

/// A `rusty dev` session's source content: reads, and format-preserving JSON
/// pointer edits written to the source file and its staged copy. Every call
/// outside `rusty dev` refuses with `CONTENT_SOURCE_UNAVAILABLE`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeContentSourceApi {
    pub context: *mut c_void,
    pub read: NativeReadContentSource,
    pub edit: NativeEditContentSource,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAuthoredContentApi {
    pub context: *mut c_void,
    pub admit_catalog_from_content: NativeAdmitAuthoredCatalogFromContent,
    pub admit_catalog_payload: NativeAdmitAuthoredCatalogPayload,
    pub destroy_catalog: NativeDestroyAuthoredCatalog,
    pub read_catalog: NativeReadAuthoredCatalog,
    pub resolve_reference: NativeResolveAuthoredCatalogReference,
    pub resolve_material: NativeResolveAuthoredMaterial,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAnimationApi {
    pub context: *mut c_void,
    pub read_mesh_info: NativeReadAnimatedMeshInfo,
    pub read_clips: NativeReadAnimationClips,
    pub read_joints: NativeReadAnimationJoints,
    /// A mesh's or clip pack's `asset.extras` (UTF-8 JSON), empty without any.
    pub read_asset_extras: NativeReadAssetExtras,
    pub open_animated_mesh: NativeOpenAnimatedMesh,
    pub open_animated_mesh_from_content: NativeOpenAnimationResourceFromContent,
    pub open_animation_clip_pack_from_content: NativeOpenAnimationResourceFromContent,
    pub open_animation_clip_pack: NativeOpenAnimationClipPack,
    pub associate_animation_clip_pack: NativeAssociateAnimationClipPack,
    /// Associate a clip pack whose skeleton names the primary's joints, with
    /// the primary's rest rotations but bone lengths of its own: rotation
    /// channels apply as authored, and a translation applies only where the
    /// clip moves it. A primary joint the pack does not name stays at rest,
    /// with one warning naming those joints.
    pub associate_animation_clip_pack_by_joint_names: NativeAssociateAnimationClipPack,
    pub fit_animation_clip_translation: NativeFitAnimationClipTranslation,
    pub create_animated_mesh_appearance: NativeCreateAnimatedMeshAppearance,
    pub set_mesh_inspection: NativeSetAnimatedMeshInspection,
    pub set_splat_appearance: NativeSetSplatAppearance,
    pub set_splat_group_tint: NativeSetSplatGroupTint,
    pub set_splat_color_set: NativeSetSplatColorSet,
    pub set_instance_parameter: NativeSetInstanceParameter,
    pub update_animated_mesh_materials: NativeUpdateAnimatedMeshMaterials,
    pub update_animated_mesh_material_factors: NativeUpdateAnimatedMeshMaterialFactors,
    pub destroy_appearance: NativeDestroyAppearance,
    pub create_instance: NativeCreateAnimationInstance,
    pub destroy_instance: NativeDestroyAnimationInstance,
    pub replace_instance: NativeReplaceAnimationInstance,
    pub set_playback: NativeSetAnimationPlayback,
    pub set_pose: NativeSetAnimationPose,
    pub set_layers: NativeSetAnimationLayers,
    pub create_graph: NativeCreateAnimationGraph,
    pub destroy_graph: NativeDestroyAnimationGraph,
    pub define_parameter: NativeDefineAnimationParameter,
    pub define_state: NativeDefineAnimationState,
    pub define_transition: NativeDefineAnimationTransition,
    pub define_condition: NativeDefineAnimationCondition,
    pub create_controller: NativeCreateAnimationController,
    pub destroy_controller: NativeDestroyAnimationController,
    pub set_float: NativeSetAnimationFloat,
    pub set_bool: NativeSetAnimationBool,
    pub fire_trigger: NativeFireAnimationTrigger,
    pub tick: NativeTickAnimation,
    pub read_controller: NativeReadAnimationController,
    pub read: NativeReadAnimation,
    pub read_realization: NativeReadAnimationRealization,
    pub read_joint_pose: NativeReadAnimationJointPose,
    pub sample_joint_pose: NativeSampleAnimationJointPose,
    pub sample_model_joint_pose: NativeSampleAnimationModelJointPose,
    pub query_model_surface: NativeQueryModelSurface,
    pub cast_model_rays: NativeCastModelRays,
    pub read_morph_targets: NativeReadAnimationMorphTargets,
    pub set_morph_weights: NativeSetAnimationMorphWeights,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAudioApi {
    pub context: *mut c_void,
    pub open_clip: NativeOpenAudioClip,
    pub open_clip_from_content: NativeOpenAudioClipFromContent,
    pub destroy_clip: NativeDestroyAudioClip,
    pub preload_optional: NativePreloadOptionalAudioClip,
    pub emit: NativeEmitAudio,
    pub retire_one_shot: NativeRetireAudioOneShot,
    pub create_voice: NativeCreateAudioVoice,
    pub update_voice: NativeUpdateAudioVoice,
    pub replace_voice: NativeReplaceAudioVoice,
    pub destroy_voice: NativeDestroyAudioVoice,
    pub control_voice: NativeControlAudioVoice,
    pub set_bus_volume: NativeSetAudioBusVolume,
    pub set_bus_muted: NativeSetAudioBusMuted,
    pub set_bus_clock: NativeSetAudioBusClock,
    pub set_bus_low_pass: NativeSetAudioBusLowPass,
    pub read: NativeReadAudio,
    pub read_voice: NativeReadAudioVoice,
    pub read_bus: NativeReadAudioBus,
    pub read_realization: NativeReadAudioRealization,
    pub set_acoustic_space: NativeSetAudioAcousticSpace,
    pub clear_acoustic_space: NativeClearAudioAcousticSpace,
    pub query_arrival: NativeQueryAudioArrival,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVideoApi {
    pub context: *mut c_void,
    pub play_from_content: NativePlayVideoFromContent,
    pub stop: NativeStopVideo,
    pub skip: NativeSkipVideo,
    pub read: NativeReadVideo,
    pub read_realization: NativeReadVideoRealization,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCameraViewApi {
    pub context: *mut c_void,
    pub create_camera: NativeCreateCamera,
    pub update_camera: NativeUpdateCamera,
    pub update_camera_sample: NativeUpdateCameraSample,
    pub replace_camera: NativeReplaceCamera,
    pub destroy_camera: NativeDestroyCamera,
    pub create_camera_target: NativeCreateCameraTarget,
    pub update_camera_target: NativeUpdateCameraTarget,
    pub destroy_camera_target: NativeDestroyCameraTarget,
    pub set_camera_composition: NativeSetCameraComposition,
    pub set_active_camera: NativeSetActiveCamera,
    pub clear_active_camera: NativeClearActiveCamera,
    pub set_sky_background: NativeSetSkyBackground,
    pub set_sky_background_blend: NativeSetSkyBackgroundBlend,
    pub clear_sky_background: NativeClearSkyBackground,
    pub set_background_color: NativeSetBackgroundColor,
    pub set_fog: NativeSetFog,
    pub set_tone_mapping: NativeSetToneMapping,
    pub set_bloom: NativeSetBloom,
    pub set_auto_exposure: NativeSetAutoExposure,
    pub set_color_grading: NativeSetColorGrading,
    pub set_atmosphere: NativeSetAtmosphere,
    pub set_sun_shafts: NativeSetSunShafts,
    pub set_moon: NativeSetMoon,
    pub set_stars: NativeSetStars,
    pub set_wind: NativeSetWind,
    pub set_clouds: NativeSetClouds,
    pub set_wetness: NativeSetWetness,
    pub read_wetness: NativeReadWetness,
    pub set_snow: NativeSetSnow,
    pub read_snow: NativeReadSnow,
    pub set_backdrop: NativeSetBackdrop,
    pub clear_backdrop: NativeClearBackdrop,
    pub set_cloud_region: NativeSetCloudRegion,
    pub remove_cloud_region: NativeRemoveCloudRegion,
    pub set_cloud_light: NativeSetCloudLight,
    pub remove_cloud_light: NativeRemoveCloudLight,
    pub set_volumetric_fog: NativeSetVolumetricFog,
    pub set_fog_volume: NativeSetFogVolume,
    pub remove_fog_volume: NativeRemoveFogVolume,
    pub set_fog_region: NativeSetFogRegion,
    pub remove_fog_region: NativeRemoveFogRegion,
    pub set_fog_field: NativeSetFogField,
    pub remove_fog_field: NativeRemoveFogField,
    pub set_fog_stirrer: NativeSetFogStirrer,
    pub remove_fog_stirrer: NativeRemoveFogStirrer,
    pub set_decal: NativeSetDecal,
    pub remove_decal: NativeRemoveDecal,
    pub set_decal_atlas: NativeSetDecalAtlas,
    pub read_decals: NativeReadDecals,
    pub set_precipitation: NativeSetPrecipitation,
    pub set_image_effect: NativeSetImageEffect,
    pub set_indirect_light: NativeSetIndirectLight,
    pub set_sky_light: NativeSetSkyLight,
    pub set_viewport_anchor: NativeSetCameraViewportAnchor,
    pub read_surface: NativeReadCameraSurface,
    pub read_viewport_anchor: NativeReadCameraViewportAnchor,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeRngApi {
    pub context: *mut c_void,
    pub draw_keyed: NativeDrawKeyedRng,
    pub draw_lcg15: NativeDrawLcg15,
    pub create_scoped: NativeCreateScopedRng,
    pub fork_scoped: NativeForkScopedRng,
    pub destroy_scoped: NativeDestroyScopedRng,
    pub next_u64: NativeNextScopedRng,
    pub next_bounded_u32: NativeNextBoundedScopedRng,
    pub next_bool: NativeNextScopedRng,
    /// A seed nobody can foretell, for a new game: the operating system's
    /// randomness, or the recorded seed in a replayed session.
    pub new_seed: NativeNewRngSeed,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePersistenceApi {
    pub context: *mut c_void,
    pub open_store: NativeOpenPersistenceStore,
    pub destroy_store: NativeDestroyPersistenceStore,
    pub save: NativeSavePersistence,
    pub delete: NativeDeletePersistence,
    pub load: NativeLoadPersistence,
    pub destroy_blob: NativeDestroyPersistenceBlob,
    pub describe_blob: NativeDescribePersistenceBlob,
    pub copy_blob: NativeCopyPersistenceBlob,
    pub read_blob_bytes: NativeReadPersistenceBlobBytes,
    pub read_saves: NativeReadPersistenceSaves,
    pub read_save_failure: NativeReadPersistenceSaveFailure,
}

pub type NativeSelectGameplayRate = unsafe extern "C" fn(
    *mut c_void,
    *const NativeGameplayTimeRateRequest,
    *mut NativeGameplayTimeReadout,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeAdvanceGameplayTime = unsafe extern "C" fn(
    *mut c_void,
    *const NativeGameplayTimeAdvanceRequest,
    *mut NativeGameplayTimeReadout,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeReadGameplayTime = unsafe extern "C" fn(
    *mut c_void,
    *mut NativeGameplayTimeReadout,
    *mut NativeOperationErrorReceipt,
) -> i32;

/// Gameplay simulation speed for a realtime product: hold, slow motion,
/// realtime and bounded advances. Engine admits the steps; a request settles
/// when its callback returns and applies from the next host observation.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeGameplayTimeApi {
    pub context: *mut c_void,
    pub select_rate: NativeSelectGameplayRate,
    pub advance: NativeAdvanceGameplayTime,
    pub read: NativeReadGameplayTime,
}

pub type NativeReplaceInputMappings = unsafe extern "C" fn(
    *mut c_void,
    *const NativeInputMapping,
    usize,
    *mut NativeInputMappingReplacementOutcome,
    *mut NativeOperationErrorReceipt,
) -> i32;

/// Runtime replacement of physical mappings. The product supplies a complete
/// candidate set; the Engine retains declared semantic intents and settles a
/// valid candidate only after the current callback succeeds.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeInputApi {
    pub context: *mut c_void,
    pub replace_physical_mappings: NativeReplaceInputMappings,
}

/// Direct named Engine service families available to trusted NativeAOT code.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeEngineApi {
    pub input: NativeInputApi,
    pub gameplay_time: NativeGameplayTimeApi,
    pub implicit_surfaces: NativeImplicitSurfacesApi,
    pub diagnostics: NativeDiagnosticsApi,
    pub dynamics: NativeDynamicsApi,
    pub motion: NativeMotionApi,
    pub kinematic: NativeKinematicApi,
    pub spatial: NativeSpatialApi,
    pub perception: NativePerceptionApi,
    pub world_origin: NativeWorldOriginApi,
    pub voxel: NativeVoxelApi,
    pub voxel_content: NativeVoxelContentApi,
    pub voxel_scene_presentation: NativeVoxelScenePresentationApi,
    pub heightfield: NativeHeightfieldApi,
    pub ground_marks: NativeGroundMarksApi,
    pub vegetation: NativeVegetationApi,
    pub voxel_place: NativeVoxelPlaceApi,
    pub smoke: NativeSmokeApi,
    pub fire: NativeFireApi,
    pub crowd: NativeCrowdApi,
    pub blast: NativeBlastApi,
    pub powder_smoke: NativePowderSmokeApi,
    pub weather: NativeWeatherApi,
    pub place_water: NativePlaceWaterApi,
    pub water_field: NativeWaterFieldApi,
    pub ocean: NativeOceanApi,
    pub voxel_bodies: NativeVoxelBodiesApi,
    pub content: NativeContentApi,
    pub content_source: NativeContentSourceApi,
    pub authored_content: NativeAuthoredContentApi,
    pub graphics: NativeGraphicsApi,
    pub presentation: NativePresentationApi,
    pub tween: NativeTweenApi,
    pub parts_rigs: NativePartsRigsApi,
    pub animation: NativeAnimationApi,
    pub characters: NativeCharactersApi,
    pub audio: NativeAudioApi,
    pub impacts: NativeImpactsApi,
    pub video: NativeVideoApi,
    pub render_output: NativeRenderOutputApi,
    pub camera_view: NativeCameraViewApi,
    pub renderer_settings: NativeRendererSettingsApi,
    pub rng: NativeRngApi,
    pub persistence: NativePersistenceApi,
    pub player_options: NativePlayerOptionsApi,
    pub http: NativeHttpApi,
    pub session: NativeSessionApi,
    pub ui: NativeUiApi,
    pub host: NativeHostApi,
}

/// Borrowed creation inputs plus the direct Engine API. The content files stay
/// valid until the product is destroyed, so the product reads them in place;
/// the other inputs are borrowed for the call.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeProductCreateArgs {
    pub content: *const NativeContentFile,
    pub content_len: usize,
    pub input: NativeInputConfiguration,
    pub engine: NativeEngineApi,
    /// Present while the session is recorded or replayed: what the SDK's
    /// workers give back passes through it on its way to the update. It is
    /// told the oldest finished piece of work of a kind (numbered from 1 as
    /// it was asked for; 0 for none) and answers which to take in now, or 0.
    /// A replayed session may name one that has not finished, and waits for
    /// it. The SDK names the kinds (`RecordedWork.cs`).
    pub take_in_work: Option<unsafe extern "C" fn(kind: u32, finished: u64) -> u64>,
}

/// Creates the product. On failure the product fills `NativeProductCallError`,
/// which Rust copies and releases with `NativeProductReleaseCallError`.
pub type NativeProductCreate = unsafe extern "C" fn(
    *const NativeProductCreateArgs,
    *mut *mut c_void,
    *mut NativeProductCallError,
) -> i32;
pub type NativeProductAction = unsafe extern "C" fn(*mut c_void) -> i32;
pub type NativeProductUpdate = unsafe extern "C" fn(
    *mut c_void,
    *const NativeProductUpdateArgs,
    *mut NativeProductUpdateResult,
) -> i32;
/// Delivers the direct product UI claims admitted while the runtime is paused,
/// once and in sequence order. The events borrow Rust storage for this call
/// only; the product copies anything it keeps.
pub type NativeProductPausedIntents =
    unsafe extern "C" fn(*mut c_void, *const NativeInputEvent, usize) -> i32;
/// Copies the Rust-owned lifecycle state after a host transition has committed.
/// It is notification-only and cannot influence the committed transition.
pub type NativeProductObserveRuntime =
    unsafe extern "C" fn(*mut c_void, *const NativeProductRuntimeFacts);
pub type NativeProductDestroy = unsafe extern "C" fn(*mut c_void);

/// Product-owned outcome for one generated live-debug command execution.
///
/// `message` is allocated by the managed product and stays valid until the
/// matching `NativeProductReleaseDebugResult` callback consumes it.  Rust
/// copies it before release; it does not retain product-owned debug output.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeProductDebugResult {
    /// `1` is a completed command; `0` is a semantic command failure.
    /// ABI failure is reported by the callback's return status instead.
    pub succeeded: u8,
    pub message: NativeUtf8Slice,
}

/// One copied diagnostic describing a failed generated product callback.
/// Every UTF-8 slice is product-owned until `NativeProductReleaseCallError`
/// consumes this result. Rust copies the fields before release; it never keeps
/// the product allocation or an exception object across the ABI.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeProductCallError {
    pub service: NativeUtf8Slice,
    pub operation: NativeUtf8Slice,
    pub status: i32,
    pub message: NativeUtf8Slice,
}

/// Executes one borrowed UTF-8 command through the generated product catalog.
pub type NativeProductExecuteDebug =
    unsafe extern "C" fn(*mut c_void, *const NativeUtf8Slice, *mut NativeProductDebugResult) -> i32;

/// Reads the generated product-owned live-debug catalog as bounded UTF-8
/// descriptor data. This is deliberately separate from command execution:
/// callers may use the returned data for help and completion, but it never
/// participates in dispatch.
pub type NativeProductDescribeDebug =
    unsafe extern "C" fn(*mut c_void, *mut NativeProductDebugResult) -> i32;

/// Releases the exact product-owned UTF-8 buffer returned by
/// [`NativeProductExecuteDebug`].  Rust calls this after every callback that
/// may have initialized the result, including an ABI failure. The result is
/// passed by pointer, borrowed for the call: Mono's interpreter on Wasm
/// misreads a struct passed by value to a managed export.
pub type NativeProductReleaseDebugResult =
    unsafe extern "C" fn(*mut c_void, *const NativeProductDebugResult);

/// Reads the last failure recorded by a generated product callback. The
/// callback returns a product-owned UTF-8 result that Rust copies immediately
/// and releases with the matching callback. It has no Engine service access.
pub type NativeProductReadCallError =
    unsafe extern "C" fn(*mut c_void, *mut NativeProductCallError) -> i32;

/// Releases one product-owned callback diagnostic result, including failures
/// where its callback returned a non-success status after initializing it.
/// Passed by pointer, borrowed for the call, as `NativeProductReleaseDebugResult`.
pub type NativeProductReleaseCallError =
    unsafe extern "C" fn(*mut c_void, *const NativeProductCallError);

/// Product functions supplied to Rust by the generated V1 bootstrap handshake.
/// The generated `ProductBridge` fills every field and the host requires each
/// one; the exact ABI fingerprint rules out an older, partial table. Fields stay
/// nullable only so the host reports a null as an error rather than calling it.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeProductApi {
    pub create: Option<
        unsafe extern "C" fn(
            *const NativeProductCreateArgs,
            *mut *mut c_void,
            *mut NativeProductCallError,
        ) -> i32,
    >,
    pub start: Option<unsafe extern "C" fn(*mut c_void) -> i32>,
    pub update: Option<
        unsafe extern "C" fn(
            *mut c_void,
            *const NativeProductUpdateArgs,
            *mut NativeProductUpdateResult,
        ) -> i32,
    >,
    pub pause: Option<unsafe extern "C" fn(*mut c_void) -> i32>,
    pub resume: Option<unsafe extern "C" fn(*mut c_void) -> i32>,
    pub restart: Option<unsafe extern "C" fn(*mut c_void) -> i32>,
    pub shutdown: Option<unsafe extern "C" fn(*mut c_void) -> i32>,
    pub destroy: Option<unsafe extern "C" fn(*mut c_void)>,
    pub paused_intents:
        Option<unsafe extern "C" fn(*mut c_void, *const NativeInputEvent, usize) -> i32>,
    pub execute_debug: Option<
        unsafe extern "C" fn(
            *mut c_void,
            *const NativeUtf8Slice,
            *mut NativeProductDebugResult,
        ) -> i32,
    >,
    pub describe_debug:
        Option<unsafe extern "C" fn(*mut c_void, *mut NativeProductDebugResult) -> i32>,
    pub release_debug_result:
        Option<unsafe extern "C" fn(*mut c_void, *const NativeProductDebugResult)>,
    pub observe_runtime:
        Option<unsafe extern "C" fn(*mut c_void, *const NativeProductRuntimeFacts)>,
    pub read_call_error:
        Option<unsafe extern "C" fn(*mut c_void, *mut NativeProductCallError) -> i32>,
    pub release_call_error:
        Option<unsafe extern "C" fn(*mut c_void, *const NativeProductCallError)>,
}

/// Fixed SHA-256 ABI fingerprint emitted from BindingGenerator's parsed C ABI
/// model. Four explicit words keep the representation straightforward in both
/// Rust and generated C# without a managed array pinning contract.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeProductAbiFingerprint {
    pub word0: u64,
    pub word1: u64,
    pub word2: u64,
    pub word3: u64,
}

/// The V1 product ABI handshake. The host supplies its expected declaration;
/// the product reports its independently generated declaration and a pointer
/// to its immutable API table. The host copies that table only after exact
/// agreement, so a product never receives host-owned table storage to write.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeProductAbiHandshakeV1 {
    pub protocol_version: u32,
    pub engine_api_size: usize,
    pub product_api_size: usize,
    pub fingerprint: NativeProductAbiFingerprint,
    /// Bounded, copied immediately by the peer, diagnostic provenance only.
    pub build_identity: NativeUtf8Slice,
    /// Set only by the product response. It is ignored until exact agreement.
    pub product_api: *const NativeProductApi,
}

impl Default for NativeProductAbiHandshakeV1 {
    fn default() -> Self {
        Self {
            protocol_version: 0,
            engine_api_size: 0,
            product_api_size: 0,
            fingerprint: NativeProductAbiFingerprint::default(),
            build_identity: NativeUtf8Slice {
                bytes: std::ptr::null(),
                len: 0,
            },
            product_api: std::ptr::null(),
        }
    }
}

/// V1-only generated product bootstrap. There is deliberately no legacy bind
/// alias or compatibility fallback.
pub type NativeProductBindV1 = unsafe extern "C" fn(
    *const NativeProductAbiHandshakeV1,
    *mut NativeProductAbiHandshakeV1,
) -> i32;

pub type NativeOpenRenderResourceFromContent = unsafe extern "C" fn(
    *mut c_void,
    *const NativeRenderResourceContentRequest,
    *mut NativeRenderResourceInfo,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeOpenAnimationResourceFromContent = unsafe extern "C" fn(
    *mut c_void,
    *const NativeAnimationContentRequest,
    *mut NativeRenderResourceHandle,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeCreateStaticMeshFromContentReference = unsafe extern "C" fn(
    *mut c_void,
    *const NativeStaticMeshContentReferenceRequest,
    *mut NativeAppearanceHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;

pub type NativeDestroyRenderResource = unsafe extern "C" fn(
    *mut c_void,
    NativeRenderResourceHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;

pub type NativeObserveDynamicsAnchor = unsafe extern "C" fn(
    *mut c_void,
    NativeDynamicsObserveAnchorRequest,
    *mut NativeDynamicsAnchorObservation,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeStepDynamicsWithReactions = unsafe extern "C" fn(
    *mut c_void,
    *const NativeDynamicsStepWithReactionsRequest,
    *mut NativeDynamicsStepReceipt,
    *mut NativeOperationErrorReceipt,
) -> i32;
