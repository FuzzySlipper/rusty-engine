use super::*;
use render_presentation::BillboardTextureRef;

impl RuntimeAppearanceState {
    /// The entities retained labels and emitters are attached to.
    pub(crate) fn followed_entities(&self) -> impl Iterator<Item = u64> + '_ {
        self.billboard_projector
            .followed_entities()
            .chain(self.particle_projector.followed_entities())
    }
}

const MAX_PRESENTATION_DIAGNOSTICS: usize = 128;

/// Which presentation family a diagnostic is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DiagnosticDomain {
    Billboard,
    Particle,
}

#[derive(Clone, Copy)]
pub(super) struct StoredPresentationDiagnostic {
    domain: DiagnosticDomain,
    receipt: NativePresentationDiagnostic,
}

impl RuntimeAppearanceBridge {
    pub(crate) fn presentation_readout(&mut self) -> NativePresentationFactsResult {
        let state = &self.call.state;
        let billboards = state.billboard_projector.readout();
        let particles = state.particle_projector.readout();
        let diagnostics = |domain| {
            self.presentation_diagnostics
                .iter()
                .filter(|diagnostic| diagnostic.domain == domain)
                .map(|diagnostic| diagnostic.receipt)
                .collect::<Box<[_]>>()
        };
        let billboard_diagnostics = diagnostics(DiagnosticDomain::Billboard);
        let particle_diagnostics = diagnostics(DiagnosticDomain::Particle);
        let result = NativePresentationFactsResult {
            billboard_diagnostics: billboard_diagnostics.as_ptr(),
            billboard_diagnostics_len: billboard_diagnostics.len(),
            particle_diagnostics: particle_diagnostics.as_ptr(),
            particle_diagnostics_len: particle_diagnostics.len(),
            active_billboards: billboards.active_billboards,
            active_emitters: particles.active_emitters,
            reserved_particles: particles.reserved_particles,
            emitted_bursts: particles.emitted_bursts,
        };
        self.borrowed
            .hold((billboard_diagnostics, particle_diagnostics));
        result
    }

    pub(super) fn record_presentation_diagnostic(
        &mut self,
        domain: DiagnosticDomain,
        code: NativePresentationDiagnosticCode,
        sequence: u32,
        logical_id: u64,
    ) {
        if self.presentation_diagnostics.len() == MAX_PRESENTATION_DIAGNOSTICS {
            self.presentation_diagnostics.remove(0);
        }
        self.presentation_diagnostics
            .push(StoredPresentationDiagnostic {
                domain,
                receipt: NativePresentationDiagnostic {
                    code,
                    sequence,
                    logical_id,
                },
            });
    }

    pub(super) fn presentation_texture_ref(
        &self,
        resource: NativeRenderResourceReference,
    ) -> Result<BillboardTextureRef, CsharpEngineServicesError> {
        let resource = self.resource(resource.value)?;
        if resource.kind() != CsharpRenderResourceKind::Texture {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_PRESENTATION_TEXTURE",
                "billboard and particle sprites require an admitted texture resource",
            ));
        }
        Ok(BillboardTextureRef {
            asset: resource.asset_identity().to_owned(),
            identity: resource.identity().to_owned(),
        })
    }
}

pub(crate) unsafe extern "C" fn read_presentation(
    context: *mut c_void,
    result: *mut NativePresentationReadout,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| {
            let state = &bridge.call.state;
            let count = |value: usize| u32::try_from(value).unwrap_or(u32::MAX);
            Ok::<_, CsharpEngineServicesError>(NativePresentationReadout {
                retained_object_count: count(state.projector.retained_objects()),
                appearance_count: count(state.appearances.len()),
                material_count: count(state.materials.len()),
                resource_count: count(state.render_resources.len() + state.generated_meshes.len()),
            })
        },
    )
}
