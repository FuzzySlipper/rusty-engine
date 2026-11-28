//! Catchlight `.clm` puppets (`render-puppet`), a trial feature (#11213):
//! the `Puppets` service.
//!
//! A puppet resource is the `.clm` bytes, staged as a renderer resource and
//! held by the puppet. An appearance of it is an ordinary sprite appearance
//! over an atlas this module makes: one frame covering a texture whose
//! descriptor carries a `PuppetTextureSource`, which every realizer draws
//! (`render_wgpu::puppets`). The product advances a playback each update
//! through the update's admitted facts (`AdvancePuppetPlayback`, as
//! `AdvanceSpritePlayback`). As each call settles, an appearance whose param
//! values changed (an advance, a clip played or stopped, a param set)
//! redefines its texture: an unchanged one sends nothing.

use std::collections::BTreeMap;
use std::sync::Arc;

use render_model::{PuppetTextureSource, RenderDiff, SpriteFrameRect};
use render_puppet::{PuppetLoopMode, PuppetModel, PuppetPlaybackState, PuppetPlayer};

use super::*;

/// Puppets, their appearances and playbacks.
#[derive(Clone, Default)]
pub(crate) struct PuppetScene {
    next: u64,
    resources: BTreeMap<u64, LoadedPuppet>,
    /// By appearance handle.
    shown: BTreeMap<u64, ShownPuppet>,
    /// Playback handle to its appearance.
    playbacks: BTreeMap<u64, u64>,
}

#[derive(Clone)]
struct LoadedPuppet {
    model: Arc<PuppetModel>,
    resource: String,
    appearances: usize,
}

#[derive(Clone)]
struct ShownPuppet {
    puppet: u64,
    atlas: u64,
    texture: TextureDescriptor,
    player: PuppetPlayer,
    playback: Option<u64>,
    /// The admitted update its playback last advanced in.
    advanced_in: Option<SpritePlaybackUpdateIdentity>,
}

fn puppet_error(code: &'static str, detail: impl Into<String>) -> CsharpEngineServicesError {
    CsharpEngineServicesError::new(code, detail)
}

const fn loop_mode(mode: NativePuppetPlaybackLoopMode) -> PuppetLoopMode {
    match mode {
        NativePuppetPlaybackLoopMode::Loop => PuppetLoopMode::Loop,
        NativePuppetPlaybackLoopMode::Once => PuppetLoopMode::Once,
    }
}

impl PuppetScene {
    /// Poses every appearance under the call's changes and redefines the
    /// textures whose param values changed, in `projector` and as ops for
    /// realizers.
    pub(crate) fn settle(&mut self, projector: &mut RuntimeAppearanceProjector) -> Vec<RenderDiff> {
        let mut ops = Vec::new();
        for shown in self.shown.values_mut() {
            let Some(loaded) = self.resources.get(&shown.puppet) else {
                continue;
            };
            shown.player.advance(&loaded.model, 0.0);
            let Some(source) = &mut shown.texture.puppet else {
                continue;
            };
            let values = shown.player.values();
            let same = source.values.len() == values.len()
                && source
                    .values
                    .iter()
                    .zip(values)
                    .all(|(a, b)| a.to_bits() == b.to_bits());
            if same {
                continue;
            }
            source.values = values.to_vec();
            let resources = projector.resources_mut();
            retain_texture_descriptor(&mut resources.textures, shown.texture.clone());
            ops.push(RenderDiff::DefineTexture {
                texture: shown.texture.clone(),
            });
        }
        ops
    }

    fn shown_mut(
        &mut self,
        appearance: u64,
    ) -> Result<&mut ShownPuppet, CsharpEngineServicesError> {
        self.shown.get_mut(&appearance).ok_or_else(|| {
            puppet_error(
                "CSHARP_PUPPET_APPEARANCE",
                "the appearance does not show a puppet",
            )
        })
    }

    fn playback(&self, playback: u64) -> Result<u64, CsharpEngineServicesError> {
        self.playbacks.get(&playback).copied().ok_or_else(|| {
            puppet_error(
                "CSHARP_PUPPET_PLAYBACK_HANDLE",
                "puppet playback is not live",
            )
        })
    }
}

/// The model-unit rectangle a `width` by `height` texture frames: the
/// bounds, widened about their centre to the texture's aspect.
fn texture_frame(bounds: [f32; 4], width: u32, height: u32) -> [f32; 4] {
    let [x0, y0, w, h] = bounds;
    let aspect = width as f32 / height as f32;
    let (fw, fh) = if w / h > aspect {
        (w, w / aspect)
    } else {
        (h * aspect, h)
    };
    [x0 + (w - fw) * 0.5, y0 + (h - fh) * 0.5, fw, fh]
}

impl RuntimeAppearanceBridge {
    fn create_puppet_resource(
        &mut self,
        request: NativePuppetResourceCreateRequest,
    ) -> Result<NativePuppetResourceInfo, CsharpEngineServicesError> {
        // SAFETY: the borrowed bytes are copied before the direct call returns.
        let bytes =
            unsafe { borrowed_slice(request.clm.bytes, request.clm.len, "puppet .clm bytes")? };
        let model = PuppetModel::load(bytes).map_err(|error| {
            puppet_error(
                "CSHARP_PUPPET_CLM",
                format!("not a puppet the Engine draws: {error}"),
            )
        })?;
        let resource =
            CsharpRenderResource::admit_puppet(crate::ContentBytes::from(bytes.to_vec()))?;
        let identity = resource.identity().to_owned();
        let staged = self.staged_mut()?;
        let state = &mut staged.state;
        let held = state.render_resources.stage(resource)?;
        state.puppets.next += 1;
        let handle = state.puppets.next;
        let bounds = model.bounds();
        state.puppets.resources.insert(
            handle,
            LoadedPuppet {
                model: Arc::new(model),
                resource: identity,
                appearances: 0,
            },
        );
        state.set_held(Holder::Puppet, handle, BTreeSet::from([held]));
        Ok(NativePuppetResourceInfo {
            resource: NativePuppetResourceHandle { value: handle },
            bounds: NativeVec4 {
                x: bounds[0],
                y: bounds[1],
                z: bounds[2],
                w: bounds[3],
            },
        })
    }

    fn read_puppet_names(
        &mut self,
        resource: NativePuppetResourceHandle,
        clips: bool,
    ) -> Result<NativePuppetNameResult, CsharpEngineServicesError> {
        let loaded = self
            .staged_ref()?
            .state
            .puppets
            .resources
            .get(&resource.value)
            .ok_or_else(|| puppet_error("CSHARP_PUPPET_HANDLE", "puppet resource is not live"))?;
        let names: Vec<String> = if clips {
            loaded.model.clip_names().map(str::to_owned).collect()
        } else {
            loaded.model.param_names().to_vec()
        };
        let slices: Box<[NativePuppetName]> = names
            .iter()
            .map(|name| NativePuppetName {
                name: NativeUtf8Slice {
                    bytes: name.as_ptr(),
                    len: name.len(),
                },
            })
            .collect();
        let result = NativePuppetNameResult {
            names: slices.as_ptr(),
            names_len: slices.len(),
        };
        // The strings' buffers do not move with the vector that owns them.
        self.borrowed.hold((names, slices));
        Ok(result)
    }

    fn destroy_puppet_resource(
        &mut self,
        resource: NativePuppetResourceHandle,
    ) -> Result<(), CsharpEngineServicesError> {
        let staged = self.staged_mut()?;
        let state = &mut staged.state;
        let Some(loaded) = state.puppets.resources.get(&resource.value) else {
            return Err(puppet_error(
                "CSHARP_PUPPET_HANDLE",
                "puppet resource is not live",
            ));
        };
        if loaded.appearances > 0 {
            return Err(puppet_error(
                "CSHARP_PUPPET_IN_USE",
                "dispose the appearances showing this puppet before disposing it",
            ));
        }
        state.puppets.resources.remove(&resource.value);
        state.release_held(Holder::Puppet, resource.value);
        release_unowned_internal_resources(state);
        staged.reconcile_resources = true;
        Ok(())
    }

    fn create_puppet_appearance(
        &mut self,
        request: NativePuppetAppearanceRequest,
    ) -> Result<NativeAppearanceHandle, CsharpEngineServicesError> {
        if request.texture_width == 0 || request.texture_height == 0 {
            return Err(puppet_error(
                "CSHARP_PUPPET_TEXTURE_SIZE",
                "a puppet texture needs a size",
            ));
        }
        if !(request.scale.x.is_finite() && request.scale.y.is_finite())
            || request.scale.x == 0.0
            || request.scale.y <= 0.0
        {
            return Err(puppet_error(
                "CSHARP_PUPPET_SCALE",
                "a puppet's scale is finite, its x nonzero and its y positive",
            ));
        }
        let staged = self.staged_ref()?;
        let loaded = staged
            .state
            .puppets
            .resources
            .get(&request.puppet.value)
            .ok_or_else(|| puppet_error("CSHARP_PUPPET_HANDLE", "puppet resource is not live"))?;
        let model = Arc::clone(&loaded.model);
        let held = staged
            .state
            .puppet_resources
            .0
            .get(&request.puppet.value)
            .cloned()
            .unwrap_or_default();
        let mirror = request.scale.x < 0.0;
        let frame = texture_frame(
            model.bounds(),
            request.texture_width,
            request.texture_height,
        );
        let player = PuppetPlayer::new(&model);
        let atlas = staged.state.next_sprite_atlas;
        let texture_asset = format!("texture/puppet-{atlas}");
        let asset = format!("sprite/puppet-{atlas}");
        let texture = TextureDescriptor {
            id: texture_asset.clone(),
            width: request.texture_width,
            height: request.texture_height,
            filter: TextureFilter::Linear,
            wrap: TextureWrap::Clamp,
            content_hash: None,
            version: 1,
            payload: None,
            deferred: false,
            puppet: Some(PuppetTextureSource {
                resource: loaded.resource.clone(),
                frame,
                mirror,
                values: player.values().to_vec(),
            }),
        };
        let sprite_frame = SpriteFrameRect {
            frame: 0,
            uv_min: [0.0, 0.0],
            uv_max: [1.0, 1.0],
            size: None,
        };
        let atlas_descriptor = SpriteAtlasDescriptor {
            id: asset.clone(),
            texture: texture_asset.clone(),
            frames: vec![sprite_frame],
        };
        let staged = self.staged_mut()?;
        let state = &mut staged.state;
        state.next_sprite_atlas = atlas + 1;
        let resources = state.projector.resources_mut();
        resources.textures.push(texture.clone());
        resources.sprite_atlases.push(atlas_descriptor);
        state.sprite_atlases.insert(
            atlas,
            RuntimeSpriteAtlas {
                asset,
                texture_asset,
                frames: BTreeMap::from([(0, sprite_frame)]),
            },
        );
        state
            .sprite_atlas_appearances
            .insert(atlas, BTreeSet::new());
        state.set_held(Holder::SpriteAtlas, atlas, held);
        // The pivot is a point of the frame; mirrored, the picture is.
        let [x0, y0, w, h] = frame;
        let along = (request.pivot.x - x0) / w;
        let pivot = NativeVec2 {
            x: if mirror { 1.0 - along } else { along },
            y: (request.pivot.y - y0) / h,
        };
        let size = NativeVec2 {
            x: w * request.scale.x.abs(),
            y: h * request.scale.y,
        };
        let built = self.build_sprite_from_atlas(NativeSpriteFromAtlasRequest {
            atlas: NativeSpriteAtlasHandle { value: atlas },
            frame_id: 0,
            pivot,
            size,
            billboard: request.billboard,
            size_mode: request.size_mode,
            render_order: 0,
            depth: request.depth,
            tint: request.tint,
            material: NativeSpriteMaterialDescriptor::default(),
        });
        let built = match built {
            Ok(built) => built,
            Err(error) => {
                self.release_puppet_atlas(atlas)?;
                return Err(error);
            }
        };
        let appearance = self.install_sprite(built);
        let puppets = &mut self.staged_mut()?.state.puppets;
        if let Some(loaded) = puppets.resources.get_mut(&request.puppet.value) {
            loaded.appearances += 1;
        }
        puppets.shown.insert(
            appearance.value,
            ShownPuppet {
                puppet: request.puppet.value,
                atlas,
                texture,
                player,
                playback: None,
                advanced_in: None,
            },
        );
        Ok(appearance)
    }

    /// Drops the atlas and texture a puppet appearance drew from.
    fn release_puppet_atlas(&mut self, atlas: u64) -> Result<(), CsharpEngineServicesError> {
        let staged = self.staged_mut()?;
        let state = &mut staged.state;
        let Some(entry) = state.sprite_atlases.remove(&atlas) else {
            return Ok(());
        };
        state.sprite_atlas_appearances.remove(&atlas);
        state.release_held(Holder::SpriteAtlas, atlas);
        let resources = state.projector.resources_mut();
        resources.sprite_atlases.remove(&entry.asset);
        resources.textures.remove(&entry.texture_asset);
        release_unowned_internal_resources(state);
        staged.reconcile_resources = true;
        Ok(())
    }

    fn create_puppet_playback(
        &mut self,
        request: NativePuppetPlaybackCreateRequest,
    ) -> Result<NativePuppetPlaybackHandle, CsharpEngineServicesError> {
        // SAFETY: the borrowed name is copied before the direct call returns.
        let clip = unsafe { borrowed_utf8(request.clip.bytes, request.clip.len, "puppet clip")? }
            .to_owned();
        let state = &mut self.staged_mut()?.state;
        let puppets = &mut state.puppets;
        let shown = puppets.shown_mut(request.appearance.value)?;
        if shown.playback.is_some() {
            return Err(puppet_error(
                "CSHARP_PUPPET_PLAYBACK_EXISTS",
                "the appearance already has a playback; control or dispose it",
            ));
        }
        let puppet = shown.puppet;
        let model = Arc::clone(&puppets.resources[&puppet].model);
        let shown = puppets.shown_mut(request.appearance.value)?;
        if !shown.player.play(
            &model,
            &clip,
            loop_mode(request.loop_mode),
            f64::from(request.speed),
        ) {
            return Err(puppet_error(
                "CSHARP_PUPPET_CLIP",
                format!("the puppet has no clip `{clip}`"),
            ));
        }
        puppets.next += 1;
        let handle = puppets.next;
        puppets.shown_mut(request.appearance.value)?.playback = Some(handle);
        puppets.playbacks.insert(handle, request.appearance.value);
        Ok(NativePuppetPlaybackHandle { value: handle })
    }

    fn destroy_puppet_playback(
        &mut self,
        playback: NativePuppetPlaybackHandle,
    ) -> Result<(), CsharpEngineServicesError> {
        let puppets = &mut self.staged_mut()?.state.puppets;
        let Some(appearance) = puppets.playbacks.remove(&playback.value) else {
            return Ok(());
        };
        let resources = &puppets.resources;
        if let Some(shown) = puppets.shown.get_mut(&appearance) {
            shown.playback = None;
            if let Some(loaded) = resources.get(&shown.puppet) {
                shown.player.stop(&loaded.model);
            }
        }
        Ok(())
    }

    fn control_puppet_playback(
        &mut self,
        request: NativePuppetPlaybackControlRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let clip = if request.control == NativePuppetPlaybackControl::Play {
            // SAFETY: the borrowed name is copied before the direct call returns.
            Some(
                unsafe { borrowed_utf8(request.clip.bytes, request.clip.len, "puppet clip")? }
                    .to_owned(),
            )
        } else {
            None
        };
        let puppets = &mut self.staged_mut()?.state.puppets;
        let appearance = puppets.playback(request.playback.value)?;
        let shown = puppets
            .shown
            .get_mut(&appearance)
            .expect("a playback's appearance shows a puppet");
        let model = Arc::clone(&puppets.resources[&shown.puppet].model);
        match request.control {
            NativePuppetPlaybackControl::Play => {
                let clip = clip.unwrap_or_default();
                if !shown.player.play(
                    &model,
                    &clip,
                    loop_mode(request.loop_mode),
                    f64::from(request.speed),
                ) {
                    return Err(puppet_error(
                        "CSHARP_PUPPET_CLIP",
                        format!("the puppet has no clip `{clip}`"),
                    ));
                }
            }
            NativePuppetPlaybackControl::Pause => shown.player.pause(),
            NativePuppetPlaybackControl::Resume => shown.player.resume(),
            NativePuppetPlaybackControl::Stop => shown.player.stop(&model),
        }
        Ok(())
    }

    fn advance_puppet_playback(
        &mut self,
        request: NativePuppetPlaybackAdvanceRequest,
    ) -> Result<NativePuppetPlaybackReadout, CsharpEngineServicesError> {
        let facts = self.staged_ref()?.admitted_update.ok_or_else(|| {
            puppet_error(
                "CSHARP_PUPPET_PLAYBACK_UPDATE",
                "puppet playback can advance only during the active Product.Update callback",
            )
        })?;
        // The facts are the Engine's own: their identity only grows, and
        // their realtime step is positive.
        let identity = SpritePlaybackUpdateIdentity {
            generation: facts.generation,
            control_revision: facts.control_revision,
            simulation_step: facts.simulation_step,
            admitted_step_count: facts.admitted_step_count,
        };
        let puppets = &mut self.staged_mut()?.state.puppets;
        let appearance = puppets.playback(request.playback.value)?;
        let shown = puppets
            .shown
            .get_mut(&appearance)
            .expect("a playback's appearance shows a puppet");
        if shown.advanced_in != Some(identity) {
            shown.advanced_in = Some(identity);
            let model = &puppets.resources[&shown.puppet].model;
            shown.player.advance(
                model,
                facts.fixed_delta_seconds * f64::from(facts.admitted_step_count),
            );
        }
        self.read_puppet_playback(request.playback)
    }

    fn read_puppet_playback(
        &mut self,
        playback: NativePuppetPlaybackHandle,
    ) -> Result<NativePuppetPlaybackReadout, CsharpEngineServicesError> {
        let puppets = &self.staged_ref()?.state.puppets;
        let appearance = puppets.playback(playback.value)?;
        let player = &puppets.shown[&appearance].player;
        Ok(NativePuppetPlaybackReadout {
            state: match player.state() {
                PuppetPlaybackState::Stopped => NativePuppetPlaybackState::Stopped,
                PuppetPlaybackState::Playing => NativePuppetPlaybackState::Playing,
                PuppetPlaybackState::Paused => NativePuppetPlaybackState::Paused,
                PuppetPlaybackState::Completed => NativePuppetPlaybackState::Completed,
            },
            time: player.time(),
        })
    }

    fn set_puppet_parameter(
        &mut self,
        request: NativePuppetParameterRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        // SAFETY: the borrowed name is copied before the direct call returns.
        let name = unsafe { borrowed_utf8(request.name.bytes, request.name.len, "puppet param")? };
        if !request.value.is_finite() {
            return Err(puppet_error(
                "CSHARP_PUPPET_PARAMETER",
                "a param's value is finite",
            ));
        }
        let puppets = &mut self.staged_mut()?.state.puppets;
        let shown = puppets
            .shown
            .get_mut(&request.appearance.value)
            .ok_or_else(|| {
                puppet_error(
                    "CSHARP_PUPPET_APPEARANCE",
                    "the appearance does not show a puppet",
                )
            })?;
        let index = puppets.resources[&shown.puppet]
            .model
            .param_index(name)
            .ok_or_else(|| {
                puppet_error(
                    "CSHARP_PUPPET_PARAMETER",
                    format!("the puppet has no param `{name}`"),
                )
            })?;
        shown.player.set_param(index, request.value);
        Ok(())
    }

    /// Refuses disposing a puppet appearance a playback still plays.
    pub(super) fn puppet_appearance_in_use(
        &self,
        appearance: u64,
    ) -> Result<(), CsharpEngineServicesError> {
        if self
            .staged_ref()?
            .state
            .puppets
            .shown
            .get(&appearance)
            .is_some_and(|shown| shown.playback.is_some())
        {
            return Err(puppet_error(
                "CSHARP_PUPPET_PLAYBACK_APPEARANCE_IN_USE",
                "dispose the puppet playback of this appearance before disposing it",
            ));
        }
        Ok(())
    }

    /// A disposed appearance's puppet texture and atlas go with it.
    pub(super) fn forget_puppet_appearance(
        &mut self,
        appearance: u64,
    ) -> Result<(), CsharpEngineServicesError> {
        let puppets = &mut self.staged_mut()?.state.puppets;
        let Some(shown) = puppets.shown.remove(&appearance) else {
            return Ok(());
        };
        if let Some(loaded) = puppets.resources.get_mut(&shown.puppet) {
            loaded.appearances -= 1;
        }
        self.release_puppet_atlas(shown.atlas)
    }
}

unsafe extern "C" fn create_puppet_resource(
    context: *mut c_void,
    request: *const NativePuppetResourceCreateRequest,
    result: *mut NativePuppetResourceInfo,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if request.is_null() {
            return 0;
        }
        // SAFETY: the request is read before the direct call returns.
        let request = unsafe { *request };
        respond(context, result, |bridge| {
            bridge.create_puppet_resource(request)
        })
    })
}

unsafe extern "C" fn destroy_puppet_resource(
    context: *mut c_void,
    resource: NativePuppetResourceHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        appearance_void(context, |bridge| bridge.destroy_puppet_resource(resource))
    })
}

unsafe extern "C" fn read_puppet_clips(
    context: *mut c_void,
    resource: NativePuppetResourceHandle,
    result: *mut NativePuppetNameResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        respond(context, result, |bridge| {
            bridge.read_puppet_names(resource, true)
        })
    })
}

unsafe extern "C" fn read_puppet_parameters(
    context: *mut c_void,
    resource: NativePuppetResourceHandle,
    result: *mut NativePuppetNameResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        respond(context, result, |bridge| {
            bridge.read_puppet_names(resource, false)
        })
    })
}

unsafe extern "C" fn create_puppet_appearance(
    context: *mut c_void,
    request: NativePuppetAppearanceRequest,
    result: *mut NativeAppearanceHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        respond(context, result, |bridge| {
            bridge.create_puppet_appearance(request)
        })
    })
}

unsafe extern "C" fn create_puppet_playback(
    context: *mut c_void,
    request: *const NativePuppetPlaybackCreateRequest,
    result: *mut NativePuppetPlaybackHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if request.is_null() {
            return 0;
        }
        // SAFETY: the request is read before the direct call returns.
        let request = unsafe { *request };
        respond(context, result, |bridge| {
            bridge.create_puppet_playback(request)
        })
    })
}

unsafe extern "C" fn destroy_puppet_playback(
    context: *mut c_void,
    playback: NativePuppetPlaybackHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        appearance_void(context, |bridge| bridge.destroy_puppet_playback(playback))
    })
}

unsafe extern "C" fn control_puppet_playback(
    context: *mut c_void,
    request: *const NativePuppetPlaybackControlRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if request.is_null() {
            return 0;
        }
        // SAFETY: the request is read before the direct call returns.
        let request = unsafe { *request };
        appearance_void(context, |bridge| bridge.control_puppet_playback(request))
    })
}

unsafe extern "C" fn advance_puppet_playback(
    context: *mut c_void,
    request: *const NativePuppetPlaybackAdvanceRequest,
    readout: *mut NativePuppetPlaybackReadout,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if request.is_null() {
            return 0;
        }
        // SAFETY: the request is read before the direct call returns.
        let request = unsafe { *request };
        respond(context, readout, |bridge| {
            bridge.advance_puppet_playback(request)
        })
    })
}

unsafe extern "C" fn read_puppet_playback(
    context: *mut c_void,
    playback: NativePuppetPlaybackHandle,
    readout: *mut NativePuppetPlaybackReadout,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        respond(context, readout, |bridge| {
            bridge.read_puppet_playback(playback)
        })
    })
}

unsafe extern "C" fn set_puppet_parameter(
    context: *mut c_void,
    request: *const NativePuppetParameterRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if request.is_null() {
            return 0;
        }
        // SAFETY: the request is read before the direct call returns.
        let request = unsafe { *request };
        appearance_void(context, |bridge| bridge.set_puppet_parameter(request))
    })
}

fn respond<T>(
    context: *mut c_void,
    result: *mut T,
    call: impl FnOnce(&mut RuntimeAppearanceBridge) -> Result<T, CsharpEngineServicesError>,
) -> i32 {
    if context.is_null() || result.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeAppearanceBridge>() };
    match call(bridge) {
        Ok(value) => {
            unsafe { *result = value };
            ABI_OK
        }
        Err(error) => {
            bridge.record_operation_error(error);
            0
        }
    }
}

pub(crate) fn api(bridge: &mut RuntimeAppearanceBridge) -> NativePuppetsApi {
    NativePuppetsApi {
        context: (bridge as *mut RuntimeAppearanceBridge).cast(),
        create_puppet_resource,
        destroy_puppet_resource,
        read_puppet_clips,
        read_puppet_parameters,
        create_puppet_appearance,
        destroy_appearance,
        create_puppet_playback,
        destroy_puppet_playback,
        control_puppet_playback,
        advance_puppet_playback,
        read_puppet_playback,
        set_puppet_parameter,
    }
}

#[cfg(test)]
mod tests;
