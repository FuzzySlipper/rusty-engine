use super::*;
use crate::composition::borrowed_utf8;
use engine_spatial::{
    TriggerCollider, TriggerGeometrySource, TriggerOverlapFact, TriggerOverlapFactKind,
    TriggerReconcileCause, TriggerVolumeError,
};

enum SpatialTriggerOperationError {
    Service(CsharpEngineServicesError),
    Trigger(TriggerVolumeError),
}

impl From<SpatialTriggerOperationError> for Refusal {
    fn from(error: SpatialTriggerOperationError) -> Self {
        match error {
            SpatialTriggerOperationError::Service(error) => error.into(),
            SpatialTriggerOperationError::Trigger(error) => error
                .diagnostics
                .into_iter()
                .map(|diagnostic| RefusalDiagnostic {
                    code: diagnostic.code.code().to_owned(),
                    message: diagnostic.message,
                    source: diagnostic
                        .entity
                        .map(|entity| format!("entity:{}", entity.raw()))
                        .unwrap_or_default(),
                })
                .collect(),
        }
    }
}

impl RuntimeSpatialBridge {
    fn register_trigger(
        &mut self,
        request: &NativeSpatialTriggerRegisterRequest,
    ) -> Result<(), SpatialTriggerOperationError> {
        let scope =
            unsafe { borrowed_utf8(request.scope.bytes, request.scope.len, "trigger scope") }
                .map_err(SpatialTriggerOperationError::Service)?;
        let tag = unsafe { borrowed_utf8(request.tag.bytes, request.tag.len, "trigger tag") }
            .map_err(SpatialTriggerOperationError::Service)?;
        let geometry = match request.geometry {
            NativeSpatialTriggerGeometry::ActiveCollision => TriggerGeometrySource::ActiveCollision,
            NativeSpatialTriggerGeometry::EntityBounds => TriggerGeometrySource::EntityBounds,
        };
        let tags = (!tag.is_empty()).then_some(tag).into_iter();
        self.session_mut(request.session)
            .map_err(SpatialTriggerOperationError::Service)?
            .triggers
            .register(
                engine_spatial::KinematicTriggerDefinition::new(
                    EntityId::new(request.trigger),
                    scope,
                    tags,
                )
                .with_geometry_source(geometry),
            );
        Ok(())
    }

    fn reconcile_triggers(
        &mut self,
        request: &NativeSpatialTriggerReconcileRequest,
    ) -> Result<NativeSpatialTriggerReconcileResult, SpatialTriggerOperationError> {
        let entities =
            unsafe { borrowed_slice(request.entities, request.entities_len, "trigger entities") }
                .map_err(SpatialTriggerOperationError::Service)?;
        let cause = native_trigger_cause(request.cause);
        let session = self
            .session_mut(request.session)
            .map_err(SpatialTriggerOperationError::Service)?;
        let receipt = session
            .triggers
            .reconcile(trigger_colliders(entities), request.tick, cause);
        let facts = native_trigger_facts(&receipt.facts);
        let result = NativeSpatialTriggerReconcileResult {
            facts: facts.as_ptr(),
            facts_len: facts.len(),
            tick: receipt.tick,
            cause: request.cause,
            continued_count: checked_u32(receipt.continued.len(), "trigger continued count")
                .map_err(SpatialTriggerOperationError::Service)?,
            active_overlap_count: checked_u32(
                receipt.active_overlaps.len(),
                "trigger active overlap count",
            )
            .map_err(SpatialTriggerOperationError::Service)?,
            diagnostic_count: checked_u32(receipt.diagnostics.len(), "trigger diagnostic count")
                .map_err(SpatialTriggerOperationError::Service)?,
        };
        self.borrowed.hold(facts);
        Ok(result)
    }

    fn set_trigger_active(
        &mut self,
        request: &NativeSpatialTriggerSetActiveRequest,
    ) -> Result<NativeSpatialTriggerLifecycleResult, SpatialTriggerOperationError> {
        let session = self
            .session_mut(request.session)
            .map_err(SpatialTriggerOperationError::Service)?;
        let receipt = session
            .triggers
            .set_active(EntityId::new(request.trigger), request.active, request.tick)
            .map_err(SpatialTriggerOperationError::Trigger)?;
        let facts = native_trigger_facts(&receipt.facts);
        let result = NativeSpatialTriggerLifecycleResult {
            facts: facts.as_ptr(),
            facts_len: facts.len(),
            trigger: receipt.trigger.raw(),
            active: receipt.active,
            removed_overlap_count: checked_u32(
                receipt.removed_overlaps.len(),
                "retired trigger overlap count",
            )
            .map_err(SpatialTriggerOperationError::Service)?,
        };
        self.borrowed.hold(facts);
        Ok(result)
    }

    fn restore_triggers(
        &mut self,
        request: &NativeSpatialTriggerRestoreRequest,
    ) -> Result<NativeSpatialTriggerRestoreReceipt, SpatialTriggerOperationError> {
        let active_triggers = unsafe {
            borrowed_slice(
                request.active_triggers,
                request.active_triggers_len,
                "active trigger ids",
            )
        }
        .map_err(SpatialTriggerOperationError::Service)?;
        let active_triggers = active_triggers
            .iter()
            .copied()
            .map(EntityId::new)
            .collect::<Vec<_>>();
        let entities = unsafe {
            borrowed_slice(
                request.entities,
                request.entities_len,
                "trigger restore entities",
            )
        }
        .map_err(SpatialTriggerOperationError::Service)?;
        let session = self
            .session_mut(request.session)
            .map_err(SpatialTriggerOperationError::Service)?;
        let receipt = session
            .triggers
            .restore(&active_triggers, trigger_colliders(entities))
            .map_err(SpatialTriggerOperationError::Trigger)?;
        // Restore establishes a baseline and produces no enter or exit edges;
        // they come from later product-driven reconciliation.
        Ok(NativeSpatialTriggerRestoreReceipt {
            registered_count: checked_u32(receipt.registered_count, "registered trigger count")
                .map_err(SpatialTriggerOperationError::Service)?,
            active_count: checked_u32(receipt.active_count, "active trigger count")
                .map_err(SpatialTriggerOperationError::Service)?,
            active_overlap_count: checked_u32(
                receipt.active_overlaps.len(),
                "restored trigger overlap count",
            )
            .map_err(SpatialTriggerOperationError::Service)?,
            diagnostic_count: checked_u32(
                receipt.diagnostics.len(),
                "trigger restore diagnostic count",
            )
            .map_err(SpatialTriggerOperationError::Service)?,
        })
    }

    fn read_trigger(
        &mut self,
        request: NativeSpatialTriggerReadRequest,
    ) -> Result<NativeSpatialTriggerReadResult, CsharpEngineServicesError> {
        let session = self.session_mut(request.session)?;
        let trigger = EntityId::new(request.trigger);
        let readout = session
            .triggers
            .current_overlaps(trigger)
            .map_err(|error| spatial_error("CSHARP_SPATIAL_TRIGGER", error.to_string()))?;
        let active = session
            .triggers
            .is_active(trigger)
            .map_err(|error| spatial_error("CSHARP_SPATIAL_TRIGGER", error.to_string()))?;
        let subjects = readout
            .subjects
            .iter()
            .map(|subject| NativeSpatialTriggerOverlapSubject {
                subject: subject.raw(),
            })
            .collect::<Vec<_>>()
            .into_boxed_slice();
        let result = NativeSpatialTriggerReadResult {
            subjects: subjects.as_ptr(),
            subjects_len: subjects.len(),
            trigger: request.trigger,
            active,
        };
        self.borrowed.hold(subjects);
        Ok(result)
    }

    pub(super) fn query_triggers_at_points(
        &mut self,
        request: &NativeSpatialTriggerPointQueryRequest,
    ) -> Result<NativeSpatialTriggerPointQueryResult, CsharpEngineServicesError> {
        let points =
            unsafe { borrowed_slice(request.points, request.points_len, "trigger query points") }?;
        let count = checked_u32(points.len(), "trigger query point count")?;
        let session = self.session_mut(request.session)?;
        let hits = points
            .iter()
            .enumerate()
            .flat_map(|(index, point)| {
                session
                    .triggers
                    .triggers_containing(native_vec3_value(*point))
                    .into_iter()
                    .map(move |trigger| NativeSpatialTriggerPointHit {
                        point: index as u32,
                        trigger: trigger.raw(),
                    })
            })
            .collect::<Vec<_>>()
            .into_boxed_slice();
        let result = NativeSpatialTriggerPointQueryResult {
            hits: hits.as_ptr(),
            hits_len: hits.len(),
            points: count,
        };
        self.borrowed.hold(hits);
        Ok(result)
    }
}

fn native_trigger_facts(facts: &[TriggerOverlapFact]) -> Box<[NativeSpatialTriggerFact]> {
    facts
        .iter()
        .map(|fact| NativeSpatialTriggerFact {
            enter: fact.kind == TriggerOverlapFactKind::Enter,
            trigger: fact.pair.trigger,
            subject: fact.pair.subject,
            tick: fact.tick,
            cause: native_trigger_cause_value(fact.cause),
        })
        .collect()
}

pub(super) unsafe extern "C" fn register_trigger(
    context: *mut c_void,
    request: *const NativeSpatialTriggerRegisterRequest,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        receipt,
        |bridge: &mut RuntimeSpatialBridge| bridge.register_trigger(&*request),
    )
}

pub(super) unsafe extern "C" fn reconcile_triggers(
    context: *mut c_void,
    request: *const NativeSpatialTriggerReconcileRequest,
    output: *mut NativeSpatialTriggerReconcileResult,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        output,
        receipt,
        |bridge: &mut RuntimeSpatialBridge| bridge.reconcile_triggers(&*request),
    )
}

pub(super) unsafe extern "C" fn set_trigger_active(
    context: *mut c_void,
    request: *const NativeSpatialTriggerSetActiveRequest,
    output: *mut NativeSpatialTriggerLifecycleResult,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        output,
        receipt,
        |bridge: &mut RuntimeSpatialBridge| bridge.set_trigger_active(&*request),
    )
}

pub(super) unsafe extern "C" fn restore_triggers(
    context: *mut c_void,
    request: *const NativeSpatialTriggerRestoreRequest,
    output: *mut NativeSpatialTriggerRestoreReceipt,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        output,
        receipt,
        |bridge: &mut RuntimeSpatialBridge| bridge.restore_triggers(&*request),
    )
}

pub(super) unsafe extern "C" fn read_trigger(
    context: *mut c_void,
    request: NativeSpatialTriggerReadRequest,
    result: *mut NativeSpatialTriggerReadResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeSpatialBridge| bridge.read_trigger(request),
    )
}

pub(super) unsafe extern "C" fn query_triggers_at_points(
    context: *mut c_void,
    request: *const NativeSpatialTriggerPointQueryRequest,
    result: *mut NativeSpatialTriggerPointQueryResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeSpatialBridge| bridge.query_triggers_at_points(&*request),
    )
}

pub(super) fn checked_u32(
    value: usize,
    field: &'static str,
) -> Result<u32, CsharpEngineServicesError> {
    u32::try_from(value)
        .map_err(|_| spatial_error("CSHARP_SPATIAL_RESULT", format!("{field} exceeded u32")))
}

fn trigger_colliders(
    values: &[NativeSpatialEntityCollider],
) -> impl Iterator<Item = TriggerCollider> + '_ {
    values.iter().map(|value| TriggerCollider {
        entity: EntityId::new(value.entity),
        min: native_vec3_value(value.min),
        max: native_vec3_value(value.max),
        collision_enabled: value.enabled,
    })
}

fn native_trigger_cause(value: NativeSpatialTriggerCause) -> TriggerReconcileCause {
    match value {
        NativeSpatialTriggerCause::Scheduled => TriggerReconcileCause::Scheduled,
        NativeSpatialTriggerCause::Spawn => TriggerReconcileCause::Spawn,
        NativeSpatialTriggerCause::Movement => TriggerReconcileCause::Movement,
        NativeSpatialTriggerCause::Teleport => TriggerReconcileCause::Teleport,
        NativeSpatialTriggerCause::ActivationChanged => TriggerReconcileCause::ActivationChanged,
        NativeSpatialTriggerCause::LifecycleChanged => TriggerReconcileCause::LifecycleChanged,
        NativeSpatialTriggerCause::Restore => TriggerReconcileCause::Restore,
    }
}

fn native_trigger_cause_value(value: TriggerReconcileCause) -> NativeSpatialTriggerCause {
    match value {
        TriggerReconcileCause::Scheduled => NativeSpatialTriggerCause::Scheduled,
        TriggerReconcileCause::Spawn => NativeSpatialTriggerCause::Spawn,
        TriggerReconcileCause::Movement => NativeSpatialTriggerCause::Movement,
        TriggerReconcileCause::Teleport => NativeSpatialTriggerCause::Teleport,
        TriggerReconcileCause::ActivationChanged => NativeSpatialTriggerCause::ActivationChanged,
        TriggerReconcileCause::LifecycleChanged => NativeSpatialTriggerCause::LifecycleChanged,
        TriggerReconcileCause::Restore => NativeSpatialTriggerCause::Restore,
    }
}
