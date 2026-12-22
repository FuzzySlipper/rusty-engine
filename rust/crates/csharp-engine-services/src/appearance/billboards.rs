use super::*;
use render_presentation::{
    BillboardAlignment, BillboardAnchor, BillboardContent, BillboardDescriptor,
    BillboardEdgeBehavior, BillboardFontRef, BillboardIndicator, BillboardLayer,
    BillboardLayoutPolicy, BillboardLayoutSizing, BillboardMeter, BillboardMeterFillDirection,
    BillboardOverlapBehavior, BillboardPatch, BillboardProjectionDiagnosticCode, BillboardSafeArea,
    BillboardStatusCue, BillboardStyle,
};

impl RuntimeAppearanceBridge {
    pub(crate) fn presentation_create_billboard(
        &mut self,
        request: &NativePresentationBillboardDescriptor,
    ) -> Result<NativePresentationBillboardHandle, CsharpEngineServicesError> {
        self.presentation_create_billboard_descriptor(
            request.logical_id,
            self.presentation_billboard_descriptor(request)?,
            resource_set([request.texture.value, request.font_asset.value]),
        )
    }

    pub(crate) fn presentation_create_structured_billboard(
        &mut self,
        request: &NativePresentationStructuredBillboardDescriptor,
    ) -> Result<NativePresentationBillboardHandle, CsharpEngineServicesError> {
        let status_cues = unsafe {
            borrowed_slice(
                request.status_cues,
                request.status_cues_len,
                "structured billboard status cues",
            )?
        };
        let mut resources = resource_set([request.icon.value, request.font_asset.value]);
        resources.extend(
            status_cues
                .iter()
                .filter(|cue| cue.has_icon)
                .map(|cue| cue.icon.value),
        );
        self.presentation_create_billboard_descriptor(
            request.logical_id,
            self.presentation_structured_billboard_descriptor(request)?,
            resources,
        )
    }

    fn presentation_create_billboard_descriptor(
        &mut self,
        logical_id: u64,
        descriptor: BillboardDescriptor,
        resources: BTreeSet<u64>,
    ) -> Result<NativePresentationBillboardHandle, CsharpEngineServicesError> {
        if logical_id == 0 {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_PRESENTATION_BILLBOARD",
                "billboard logical id must be nonzero",
            ));
        }
        let handle = BillboardHandle::new(logical_id);
        self.stage_billboard(BillboardProjectionOp::Create { handle, descriptor })?;
        self.call.state.billboards.insert(handle.raw(), handle);
        self.call
            .state
            .set_held(Holder::Billboard, logical_id, resources);
        Ok(NativePresentationBillboardHandle { value: logical_id })
    }

    pub(crate) fn presentation_update_billboard(
        &mut self,
        owner: NativePresentationBillboardHandle,
        request: &NativePresentationBillboardDescriptor,
    ) -> Result<(), CsharpEngineServicesError> {
        self.presentation_update_billboard_descriptor(
            owner,
            request.logical_id,
            self.presentation_billboard_descriptor(request)?,
            resource_set([request.texture.value, request.font_asset.value]),
        )
    }

    pub(crate) fn presentation_update_structured_billboard(
        &mut self,
        owner: NativePresentationBillboardHandle,
        request: &NativePresentationStructuredBillboardDescriptor,
    ) -> Result<(), CsharpEngineServicesError> {
        let status_cues = unsafe {
            borrowed_slice(
                request.status_cues,
                request.status_cues_len,
                "structured billboard status cues",
            )?
        };
        let mut resources = resource_set([request.icon.value, request.font_asset.value]);
        resources.extend(
            status_cues
                .iter()
                .filter(|cue| cue.has_icon)
                .map(|cue| cue.icon.value),
        );
        self.presentation_update_billboard_descriptor(
            owner,
            request.logical_id,
            self.presentation_structured_billboard_descriptor(request)?,
            resources,
        )
    }

    fn presentation_update_billboard_descriptor(
        &mut self,
        owner: NativePresentationBillboardHandle,
        logical_id: u64,
        descriptor: BillboardDescriptor,
        resources: BTreeSet<u64>,
    ) -> Result<(), CsharpEngineServicesError> {
        let handle = self
            .call
            .state
            .billboards
            .get(&owner.value)
            .copied()
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_PRESENTATION_BILLBOARD",
                    "billboard owner is not live",
                )
            })?;
        if logical_id != owner.value {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_PRESENTATION_BILLBOARD",
                "full billboard update must retain its logical id",
            ));
        }
        let patch = BillboardPatch {
            anchor: Some(descriptor.anchor),
            content: Some(descriptor.content),
            font: Some(descriptor.font),
            height_pixels: Some(descriptor.height_pixels),
            color: Some(descriptor.color),
            background: Some(descriptor.background),
            max_distance: Some(descriptor.max_distance),
            layer: Some(descriptor.layer),
            visible: Some(descriptor.visible),
            layout: descriptor.layout,
        };
        self.stage_billboard(BillboardProjectionOp::Update { handle, patch })?;
        self.call
            .state
            .set_held(Holder::Billboard, owner.value, resources);
        Ok(())
    }

    pub(crate) fn presentation_destroy_billboard(
        &mut self,
        owner: NativePresentationBillboardHandle,
    ) -> Result<(), CsharpEngineServicesError> {
        let handle = self
            .call
            .state
            .billboards
            .get(&owner.value)
            .copied()
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_PRESENTATION_BILLBOARD",
                    "billboard owner is not live",
                )
            })?;
        self.stage_billboard(BillboardProjectionOp::Destroy { handle })?;
        self.call.state.billboards.remove(&owner.value);
        self.call.state.release_held(Holder::Billboard, owner.value);
        Ok(())
    }

    fn presentation_billboard_descriptor(
        &self,
        request: &NativePresentationBillboardDescriptor,
    ) -> Result<BillboardDescriptor, CsharpEngineServicesError> {
        let key = native_presentation_text(request.localization_key, "billboard localization key")?;
        let fallback = native_presentation_text(request.fallback_text, "billboard fallback text")?;
        let value = native_presentation_text(request.value, "billboard value")?;
        let unit_key = native_presentation_optional_text(request.unit_key, "billboard unit key")?;
        let fallback_unit =
            native_presentation_optional_text(request.fallback_unit, "billboard fallback unit")?;
        let (content, layout) = match request.content_kind {
            NativeBillboardContentKind::Text => (
                BillboardContent::Text {
                    localization_key: key,
                    fallback_text: fallback,
                    arguments: Vec::new(),
                },
                None,
            ),
            NativeBillboardContentKind::Value => (
                BillboardContent::Value {
                    label_key: key,
                    fallback_label: fallback,
                    value,
                    unit_key,
                    fallback_unit,
                },
                None,
            ),
            NativeBillboardContentKind::Icon => (
                BillboardContent::Icon {
                    texture: self.presentation_texture_ref(request.texture)?,
                    alt_key: key,
                    fallback_alt: fallback,
                },
                None,
            ),
        };
        Ok(BillboardDescriptor {
            anchor: native_presentation_billboard_anchor(request.anchor),
            content,
            font: self.presentation_font_ref(
                request.font_kind,
                request.font_asset,
                request.font_family,
            )?,
            height_pixels: request.height_pixels,
            color: native_color(request.color),
            background: native_color(request.background),
            max_distance: request.max_distance,
            layer: match request.layer {
                NativePresentationBillboardLayer::AlwaysOnTop => BillboardLayer::AlwaysOnTop,
                NativePresentationBillboardLayer::DepthTested => BillboardLayer::DepthTested,
                NativePresentationBillboardLayer::Occluded => BillboardLayer::Occluded,
            },
            visible: request.visible,
            layout,
        })
    }

    fn presentation_structured_billboard_descriptor(
        &self,
        request: &NativePresentationStructuredBillboardDescriptor,
    ) -> Result<BillboardDescriptor, CsharpEngineServicesError> {
        Ok(BillboardDescriptor {
            anchor: native_presentation_billboard_anchor(request.anchor),
            content: BillboardContent::Structured {
                indicator: self.presentation_structured_indicator(request)?,
            },
            font: self.presentation_font_ref(
                request.font_kind,
                request.font_asset,
                request.font_family,
            )?,
            height_pixels: request.height_pixels,
            color: native_color(request.color),
            background: native_color(request.background),
            max_distance: request.max_distance,
            layer: match request.layer {
                NativePresentationBillboardLayer::AlwaysOnTop => BillboardLayer::AlwaysOnTop,
                NativePresentationBillboardLayer::DepthTested => BillboardLayer::DepthTested,
                NativePresentationBillboardLayer::Occluded => BillboardLayer::Occluded,
            },
            visible: request.visible,
            layout: Some(native_presentation_billboard_layout(request.layout)),
        })
    }

    fn presentation_structured_indicator(
        &self,
        request: &NativePresentationStructuredBillboardDescriptor,
    ) -> Result<BillboardIndicator, CsharpEngineServicesError> {
        let label = request
            .has_label
            .then(|| {
                native_presentation_localized_text(
                    request.label_key,
                    request.label_fallback_text,
                    "structured billboard label",
                )
            })
            .transpose()?;
        let icon = request
            .has_icon
            .then(|| self.presentation_texture_ref(request.icon))
            .transpose()?;
        let meters = unsafe {
            borrowed_slice(
                request.meters,
                request.meters_len,
                "structured billboard meters",
            )?
        }
        .iter()
        .map(|meter| self.presentation_billboard_meter(*meter))
        .collect::<Result<Vec<_>, _>>()?;
        let status_cues = unsafe {
            borrowed_slice(
                request.status_cues,
                request.status_cues_len,
                "structured billboard status cues",
            )?
        }
        .iter()
        .map(|cue| self.presentation_billboard_status_cue(*cue))
        .collect::<Result<Vec<_>, _>>()?;
        Ok(BillboardIndicator {
            label,
            icon,
            accessible_label: native_presentation_localized_text(
                request.accessible_label_key,
                request.accessible_fallback_text,
                "structured billboard accessible label",
            )?,
            meters,
            status_cues,
            width_pixels: request.width_pixels,
            spacing_pixels: request.spacing_pixels,
            alignment: match request.alignment {
                NativePresentationBillboardAlignment::Start => BillboardAlignment::Start,
                NativePresentationBillboardAlignment::Center => BillboardAlignment::Center,
                NativePresentationBillboardAlignment::End => BillboardAlignment::End,
            },
            style: BillboardStyle {
                opacity: request.style.opacity,
                backing: native_color(request.style.backing),
                border: native_color(request.style.border),
                radius_pixels: request.style.radius_pixels,
            },
        })
    }

    fn presentation_billboard_meter(
        &self,
        meter: NativePresentationBillboardMeter,
    ) -> Result<BillboardMeter, CsharpEngineServicesError> {
        Ok(BillboardMeter {
            id: native_presentation_text(meter.id, "structured billboard meter id")?,
            accessible_label: native_presentation_localized_text(
                meter.accessible_label_key,
                meter.accessible_fallback_text,
                "structured billboard meter label",
            )?,
            current: meter.current,
            min: meter.minimum,
            max: meter.maximum,
            preview: meter.has_preview.then_some(meter.preview),
            fill_direction: match meter.fill_direction {
                NativePresentationBillboardMeterFillDirection::LeftToRight => {
                    BillboardMeterFillDirection::LeftToRight
                }
                NativePresentationBillboardMeterFillDirection::RightToLeft => {
                    BillboardMeterFillDirection::RightToLeft
                }
                NativePresentationBillboardMeterFillDirection::BottomToTop => {
                    BillboardMeterFillDirection::BottomToTop
                }
                NativePresentationBillboardMeterFillDirection::TopToBottom => {
                    BillboardMeterFillDirection::TopToBottom
                }
            },
            segments: meter.segments,
            fill: native_color(meter.fill),
            preview_fill: native_color(meter.preview_fill),
            back: native_color(meter.back),
            border: native_color(meter.border),
        })
    }

    fn presentation_billboard_status_cue(
        &self,
        cue: NativePresentationBillboardStatusCue,
    ) -> Result<BillboardStatusCue, CsharpEngineServicesError> {
        Ok(BillboardStatusCue {
            id: native_presentation_text(cue.id, "structured billboard status cue id")?,
            label: native_presentation_localized_text(
                cue.label_key,
                cue.label_fallback_text,
                "structured billboard status cue label",
            )?,
            icon: cue
                .has_icon
                .then(|| self.presentation_texture_ref(cue.icon))
                .transpose()?,
        })
    }

    fn presentation_font_ref(
        &self,
        kind: NativePresentationFontKind,
        asset: NativeRenderResourceReference,
        family: NativeUtf8Slice,
    ) -> Result<BillboardFontRef, CsharpEngineServicesError> {
        let family = native_presentation_text(family, "billboard font family")?;
        match kind {
            NativePresentationFontKind::System => Ok(BillboardFontRef::System { family }),
            NativePresentationFontKind::Asset => {
                let resource = self.resource(asset.value)?;
                if resource.kind() != CsharpRenderResourceKind::Font {
                    return Err(CsharpEngineServicesError::new(
                        "CSHARP_PRESENTATION_FONT",
                        "asset billboard font requires an admitted WOFF2 font resource",
                    ));
                }
                Ok(BillboardFontRef::Asset {
                    asset: resource.resource().to_owned(),
                    identity: resource.identity().to_owned(),
                    family,
                })
            }
        }
    }

    fn stage_billboard(
        &mut self,
        op: BillboardProjectionOp,
    ) -> Result<(), CsharpEngineServicesError> {
        let logical_id = billboard_operation_handle(&op).map_or(0, BillboardHandle::raw);
        let result = {
            let state = &mut self.call.state;
            state.billboard_projector.project(
                &state.render_resources,
                PresentationOpMeta::new(0),
                op,
            )
        };
        match result {
            Ok((projected, perceived)) => {
                let mut frame = PresentationFrameDiff::new();
                frame.ops.push(projected);
                push_presentation_frame(&mut self.call, frame);
                if let Some(perceived) = perceived {
                    self.request_warnings
                        .warn("CSHARP_PRESENTATION_BILLBOARD", || {
                            format!("billboard is drawn as given: {perceived}")
                        });
                }
                Ok(())
            }
            Err(diagnostic) => {
                self.record_presentation_diagnostic(
                    DiagnosticDomain::Billboard,
                    native_billboard_diagnostic_code(diagnostic.code),
                    diagnostic.sequence,
                    diagnostic.handle.map_or(logical_id, BillboardHandle::raw),
                );
                Err(CsharpEngineServicesError::new(
                    "CSHARP_PRESENTATION_BILLBOARD",
                    diagnostic.message,
                ))
            }
        }
    }
}

fn native_presentation_billboard_anchor(value: NativePresentationAnchor) -> BillboardAnchor {
    match value.kind {
        NativePresentationAnchorKind::World => BillboardAnchor::World {
            position: native_vec3_array(value.position),
        },
        NativePresentationAnchorKind::EntityAttached => BillboardAnchor::EntityAttached {
            entity: value.entity,
            offset: native_vec3_array(value.offset),
        },
    }
}

fn billboard_operation_handle(operation: &BillboardProjectionOp) -> Option<BillboardHandle> {
    match operation {
        BillboardProjectionOp::Create { handle, .. }
        | BillboardProjectionOp::Update { handle, .. }
        | BillboardProjectionOp::Destroy { handle } => Some(*handle),
    }
}

fn native_presentation_text(
    value: NativeUtf8Slice,
    field: &'static str,
) -> Result<String, CsharpEngineServicesError> {
    Ok(unsafe { borrowed_utf8(value.bytes, value.len, field)? }.to_owned())
}

fn native_presentation_optional_text(
    value: NativeUtf8Slice,
    field: &'static str,
) -> Result<Option<String>, CsharpEngineServicesError> {
    if value.len == 0 {
        return Ok(None);
    }
    native_presentation_text(value, field).map(Some)
}

fn native_presentation_localized_text(
    localization_key: NativeUtf8Slice,
    fallback_text: NativeUtf8Slice,
    field: &'static str,
) -> Result<render_presentation::BillboardLocalizedText, CsharpEngineServicesError> {
    Ok(render_presentation::BillboardLocalizedText {
        localization_key: native_presentation_text(localization_key, field)?,
        fallback_text: native_presentation_text(fallback_text, field)?,
    })
}

fn native_presentation_billboard_layout(
    value: NativePresentationBillboardLayout,
) -> BillboardLayoutPolicy {
    BillboardLayoutPolicy {
        priority: value.priority,
        sizing: match value.sizing {
            NativePresentationBillboardLayoutSizing::ConstantPixels => {
                BillboardLayoutSizing::ConstantPixels
            }
            NativePresentationBillboardLayoutSizing::DistanceScaled => {
                BillboardLayoutSizing::DistanceScaled {
                    reference_distance: value.reference_distance,
                    min_scale: value.minimum_scale,
                    max_scale: value.maximum_scale,
                }
            }
        },
        safe_area: BillboardSafeArea {
            top_pixels: value.safe_area.top_pixels,
            right_pixels: value.safe_area.right_pixels,
            bottom_pixels: value.safe_area.bottom_pixels,
            left_pixels: value.safe_area.left_pixels,
        },
        edge_behavior: match value.edge_behavior {
            NativePresentationBillboardEdgeBehavior::Clamp => BillboardEdgeBehavior::Clamp,
            NativePresentationBillboardEdgeBehavior::Cull => BillboardEdgeBehavior::Cull,
        },
        overlap_behavior: match value.overlap_behavior {
            NativePresentationBillboardOverlapBehavior::Stack => BillboardOverlapBehavior::Stack,
            NativePresentationBillboardOverlapBehavior::Suppress => {
                BillboardOverlapBehavior::Suppress
            }
        },
    }
}

fn native_billboard_diagnostic_code(
    value: BillboardProjectionDiagnosticCode,
) -> NativePresentationDiagnosticCode {
    match value {
        BillboardProjectionDiagnosticCode::InvalidDescriptor => {
            NativePresentationDiagnosticCode::InvalidDescriptor
        }
        BillboardProjectionDiagnosticCode::AssetMissing => {
            NativePresentationDiagnosticCode::AssetMissing
        }
        BillboardProjectionDiagnosticCode::AssetKindMismatch => {
            NativePresentationDiagnosticCode::AssetKindMismatch
        }
        BillboardProjectionDiagnosticCode::UnknownHandle => {
            NativePresentationDiagnosticCode::UnknownHandle
        }
        BillboardProjectionDiagnosticCode::AnchorMissing => {
            NativePresentationDiagnosticCode::AnchorMissing
        }
        BillboardProjectionDiagnosticCode::UnavailableHost => {
            NativePresentationDiagnosticCode::UnavailableHost
        }
        BillboardProjectionDiagnosticCode::FontLoadFailed => {
            NativePresentationDiagnosticCode::FontLoadFailed
        }
        BillboardProjectionDiagnosticCode::IconLoadFailed => {
            NativePresentationDiagnosticCode::IconOrSpriteLoadFailed
        }
        BillboardProjectionDiagnosticCode::HostFailure => {
            NativePresentationDiagnosticCode::HostFailure
        }
    }
}
