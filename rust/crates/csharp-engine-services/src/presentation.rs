//! Direct NativeAOT callbacks for renderer-neutral presentation facts.

use std::ffi::c_void;

use crate::operation_diagnostics::serve;
use csharp_engine_abi::*;

use crate::{appearance::RuntimeAppearanceBridge, CsharpEngineServicesError};

pub(crate) unsafe extern "C" fn create_billboard(
    context: *mut c_void,
    request: *const NativePresentationBillboardDescriptor,
    result: *mut NativePresentationBillboardHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.presentation_create_billboard(&*request),
    )
}

pub(crate) unsafe extern "C" fn update_billboard(
    context: *mut c_void,
    owner: NativePresentationBillboardHandle,
    request: *const NativePresentationBillboardDescriptor,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| {
            bridge.presentation_update_billboard(owner, &*request)
        },
    )
}

pub(crate) unsafe extern "C" fn create_structured_billboard(
    context: *mut c_void,
    request: *const NativePresentationStructuredBillboardDescriptor,
    result: *mut NativePresentationBillboardHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| {
            bridge.presentation_create_structured_billboard(&*request)
        },
    )
}

pub(crate) unsafe extern "C" fn update_structured_billboard(
    context: *mut c_void,
    owner: NativePresentationBillboardHandle,
    request: *const NativePresentationStructuredBillboardDescriptor,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| {
            bridge.presentation_update_structured_billboard(owner, &*request)
        },
    )
}

pub(crate) unsafe extern "C" fn destroy_billboard(
    context: *mut c_void,
    owner: NativePresentationBillboardHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.presentation_destroy_billboard(owner),
    )
}

pub(crate) unsafe extern "C" fn emit_particles(
    context: *mut c_void,
    request: *const NativePresentationParticleDescriptor,
    result: *mut NativePresentationParticleEmissionReceipt,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| {
            let request = &*request;
            bridge.presentation_emit_particles(request.signal_id, request)
        },
    )
}

pub(crate) unsafe extern "C" fn create_emitter(
    context: *mut c_void,
    request: *const NativePresentationParticleDescriptor,
    result: *mut NativePresentationEmitterHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.presentation_create_emitter(&*request),
    )
}

pub(crate) unsafe extern "C" fn update_emitter(
    context: *mut c_void,
    owner: NativePresentationEmitterHandle,
    request: *const NativePresentationParticleDescriptor,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.presentation_update_emitter(owner, &*request),
    )
}

pub(crate) unsafe extern "C" fn destroy_emitter(
    context: *mut c_void,
    owner: NativePresentationEmitterHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.presentation_destroy_emitter(owner),
    )
}

pub(crate) unsafe extern "C" fn shift_particles(
    context: *mut c_void,
    offset: NativeVec3,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.presentation_shift_particles(offset),
    )
}

pub(crate) unsafe extern "C" fn set_particle_places(
    context: *mut c_void,
    request: *const NativePresentationParticlePlacesRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.presentation_set_particle_places(&*request),
    )
}

pub(crate) unsafe extern "C" fn read(
    context: *mut c_void,
    result: *mut NativePresentationFactsResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| {
            Ok::<_, CsharpEngineServicesError>(bridge.presentation_readout())
        },
    )
}

pub(crate) unsafe extern "C" fn create_ghost_plate(
    context: *mut c_void,
    request: *const NativeCreateGhostPlatePresentationRequest,
    result: *mut NativeGhostPlatePresentationHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.presentation_create_ghost_plate(*request),
    )
}

pub(crate) unsafe extern "C" fn update_ghost_plate(
    context: *mut c_void,
    request: *const NativeUpdateGhostPlatePresentationRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.presentation_update_ghost_plate(*request),
    )
}

pub(crate) unsafe extern "C" fn recapture_ghost_plate(
    context: *mut c_void,
    request: *const NativeRecaptureGhostPlatePresentationRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.presentation_recapture_ghost_plate(*request),
    )
}

pub(crate) unsafe extern "C" fn read_ghost_plate(
    context: *mut c_void,
    presentation: NativeGhostPlatePresentationHandle,
    result: *mut NativeGhostPlatePresentationReadout,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.presentation_read_ghost_plate(presentation),
    )
}

pub(crate) unsafe extern "C" fn destroy_ghost_plate(
    context: *mut c_void,
    presentation: NativeGhostPlatePresentationHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| {
            bridge.presentation_destroy_ghost_plate(presentation)
        },
    )
}
