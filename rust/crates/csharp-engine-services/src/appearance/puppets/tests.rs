use super::*;
use render_presentation::PresentationWorld;

const HERO: &[u8] =
    include_bytes!("../../../../../../fixtures/csharp-puppets/content/puppets/hero_sword.clm");
const STEP: f64 = 1.0 / 60.0;
const WHITE: NativeColor = NativeColor {
    r: 1.0,
    g: 1.0,
    b: 1.0,
    a: 1.0,
};

fn bridge() -> RuntimeAppearanceBridge {
    RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), BTreeMap::new())
}

fn utf8(value: &str) -> NativeUtf8Slice {
    NativeUtf8Slice {
        bytes: value.as_ptr(),
        len: value.len(),
    }
}

fn create(bridge: &mut RuntimeAppearanceBridge) -> NativePuppetResourceInfo {
    bridge
        .create_puppet_resource(NativePuppetResourceCreateRequest {
            clm: NativeByteSlice {
                bytes: HERO.as_ptr(),
                len: HERO.len(),
            },
        })
        .expect("the puppet loads")
}

fn names(
    bridge: &mut RuntimeAppearanceBridge,
    resource: NativePuppetResourceHandle,
    clips: bool,
) -> Vec<String> {
    let result = bridge.read_puppet_names(resource, clips).unwrap();
    unsafe { std::slice::from_raw_parts(result.names, result.names_len) }
        .iter()
        .map(|name| {
            let bytes = unsafe { std::slice::from_raw_parts(name.name.bytes, name.name.len) };
            String::from_utf8(bytes.to_vec()).unwrap()
        })
        .collect()
}

fn appearance(
    bridge: &mut RuntimeAppearanceBridge,
    puppet: NativePuppetResourceHandle,
    scale_x: f32,
) -> Result<NativeAppearanceHandle, CsharpEngineServicesError> {
    bridge.create_puppet_appearance(NativePuppetAppearanceRequest {
        puppet,
        pivot: NativeVec2 { x: 0.0, y: 0.0 },
        scale: NativeVec2 {
            x: scale_x,
            y: 0.002,
        },
        billboard: NativeBillboardMode::Cylindrical,
        size_mode: NativeSpriteSizeMode::World,
        depth: NativeSpriteDepthPolicy::Default,
        tint: WHITE,
        texture_width: 512,
        texture_height: 640,
    })
}

fn fact(object_id: u64, appearance: NativeAppearanceHandle) -> NativeAppearanceFact {
    NativeAppearanceFact {
        object_id,
        has_parent_object: false,
        parent_object_id: 0,
        transform: NativeTransform {
            translation: NativeVec3 {
                x: object_id as f32,
                y: 0.0,
                z: 0.0,
            },
            rotation: NativeQuat {
                x: 0.0,
                y: 0.0,
                z: 0.0,
                w: 1.0,
            },
            scale: NativeVec3 {
                x: 1.0,
                y: 1.0,
                z: 1.0,
            },
        },
        appearance,
        visible: true,
        layer: NativeRenderLayer::Scene,
        shadow_casting: Default::default(),
    }
}

/// Ends the call, settles it `advance` seconds on, and gives the puppet
/// textures the settle redefined.
fn end(
    bridge: &mut RuntimeAppearanceBridge,
    world: &mut PresentationWorld,
    advance: f64,
) -> Vec<TextureDescriptor> {
    let mut call = bridge.take_staged_call();
    for output in std::mem::take(&mut call.outputs) {
        if let RuntimeAppearanceCallOutput::Frame(frame) = output {
            world.apply(frame).expect("the world admits the call");
        }
    }
    world.advance_elapsed(advance);
    let settled = evaluate_poses(&mut call, world);
    let textures = settled
        .poses
        .ops
        .iter()
        .filter_map(|op| match op {
            RenderDiff::DefineTexture { texture } if texture.puppet.is_some() => {
                Some(texture.clone())
            }
            _ => None,
        })
        .collect();
    world
        .apply(settled.poses)
        .expect("the world retains the poses");
    bridge.commit(call);
    textures
}

/// One update of `step`: `playback` advanced (twice, which is once), then
/// settled. Gives the puppet textures it redefined.
fn update(
    bridge: &mut RuntimeAppearanceBridge,
    world: &mut PresentationWorld,
    step: u64,
    playback: NativePuppetPlaybackHandle,
) -> Vec<TextureDescriptor> {
    bridge.begin_call_with_update(Some(realtime_sprite_update(step, STEP)), None);
    let request = NativePuppetPlaybackAdvanceRequest { playback };
    let first = bridge.advance_puppet_playback(request).unwrap();
    let again = bridge.advance_puppet_playback(request).unwrap();
    assert_eq!(
        first.time, again.time,
        "a replayed advance in one update is a no-op"
    );
    end(bridge, world, STEP)
}

fn publish(bridge: &mut RuntimeAppearanceBridge, facts: &[NativeAppearanceFact]) {
    unsafe { bridge.stage_snapshot(facts.as_ptr(), facts.len()) }.unwrap();
}

fn play(
    appearance: NativeAppearanceHandle,
    clip: &str,
    mode: NativePuppetPlaybackLoopMode,
) -> NativePuppetPlaybackCreateRequest {
    NativePuppetPlaybackCreateRequest {
        appearance,
        clip: utf8(clip),
        loop_mode: mode,
        speed: 1.0,
    }
}

#[test]
fn a_puppet_plays_on_its_appearance_and_poses_its_texture_once_per_change() {
    let (mut bridge, mut world) = (bridge(), PresentationWorld::default());
    bridge.begin_call();
    let info = create(&mut bridge);
    assert!(info.bounds.z > 100.0 && info.bounds.w > 100.0);
    let clips = names(&mut bridge, info.resource, true);
    assert_eq!(clips.len(), 4, "{clips:?}");
    assert!(clips.iter().any(|c| c == "idle") && clips.iter().any(|c| c == "attack"));
    let params = names(&mut bridge, info.resource, false);
    assert!(params.iter().any(|p| p == "windup"), "{params:?}");

    let facing = appearance(&mut bridge, info.resource, 0.002).unwrap();
    let mirrored = appearance(&mut bridge, info.resource, -0.002).unwrap();
    let facts = [fact(1, facing), fact(2, mirrored)];
    publish(&mut bridge, &facts);
    end(&mut bridge, &mut world, 0.0);
    let textures: Vec<_> = world
        .snapshot()
        .frame
        .ops
        .iter()
        .filter_map(|op| match op {
            RenderDiff::DefineTexture { texture } => {
                texture.puppet.clone().map(|p| (texture.id.clone(), p))
            }
            _ => None,
        })
        .collect();
    assert_eq!(textures.len(), 2, "one texture per appearance");
    assert_eq!(
        textures
            .iter()
            .map(|(_, p)| p.mirror)
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([false, true])
    );
    // A frame of the texture's aspect around the bounds.
    let frame = textures[0].1.frame;
    assert!(
        (frame[2] / frame[3] - 512.0 / 640.0).abs() < 1e-4,
        "{frame:?}"
    );

    // Nothing plays: a held pose sends nothing.
    bridge.begin_call();
    assert!(end(&mut bridge, &mut world, STEP).is_empty());

    // Idle loops on one appearance; only its texture changes.
    bridge.begin_call();
    let idle = bridge
        .create_puppet_playback(play(facing, "idle", NativePuppetPlaybackLoopMode::Loop))
        .unwrap();
    assert!(bridge
        .create_puppet_playback(play(facing, "idle", NativePuppetPlaybackLoopMode::Loop))
        .is_err());
    assert!(bridge
        .create_puppet_playback(play(
            mirrored,
            "no such clip",
            NativePuppetPlaybackLoopMode::Loop
        ))
        .is_err());
    end(&mut bridge, &mut world, 0.0);
    // Outside an update a playback cannot advance.
    bridge.begin_call();
    assert!(bridge
        .advance_puppet_playback(NativePuppetPlaybackAdvanceRequest { playback: idle })
        .is_err());
    assert!(
        end(&mut bridge, &mut world, STEP).is_empty(),
        "no advance, no pose"
    );
    let mut changed = 0;
    for step in 1..=30 {
        let posed = update(&mut bridge, &mut world, step, idle);
        assert!(posed.len() <= 1);
        changed += posed.len();
    }
    assert!(changed > 20, "idle posed {changed} of 30 steps");
    bridge.begin_call();
    let time = bridge.read_puppet_playback(idle).unwrap().time;
    assert!((time - 30.0 * STEP).abs() < 1e-9, "{time}");
    end(&mut bridge, &mut world, 0.0);

    // A param the product sets reaches the mirrored appearance's texture.
    bridge.begin_call();
    bridge
        .set_puppet_parameter(NativePuppetParameterRequest {
            appearance: mirrored,
            name: utf8("windup"),
            value: 1.0,
        })
        .unwrap();
    assert!(bridge
        .set_puppet_parameter(NativePuppetParameterRequest {
            appearance: mirrored,
            name: utf8("no such param"),
            value: 1.0,
        })
        .is_err());
    let posed = end(&mut bridge, &mut world, STEP);
    assert!(
        posed.iter().any(|t| t.puppet.as_ref().unwrap().mirror),
        "the windup redraws"
    );

    // Attack once: it completes and holds, and pauses hold.
    bridge.begin_call();
    bridge
        .control_puppet_playback(NativePuppetPlaybackControlRequest {
            playback: idle,
            control: NativePuppetPlaybackControl::Play,
            clip: utf8("attack"),
            loop_mode: NativePuppetPlaybackLoopMode::Once,
            speed: 2.0,
        })
        .unwrap();
    end(&mut bridge, &mut world, 0.0);
    for step in 31..=120 {
        update(&mut bridge, &mut world, step, idle);
    }
    bridge.begin_call();
    let readout = bridge.read_puppet_playback(idle).unwrap();
    assert_eq!(readout.state, NativePuppetPlaybackState::Completed);
    end(&mut bridge, &mut world, 0.0);
    assert!(
        update(&mut bridge, &mut world, 121, idle).is_empty(),
        "a completed clip holds"
    );

    // In use: the appearance keeps its playback, the puppet its appearances.
    bridge.begin_call();
    publish(&mut bridge, &[]);
    assert!(bridge.destroy_appearance(facing).is_err());
    assert!(bridge.destroy_puppet_resource(info.resource).is_err());
    bridge.destroy_puppet_playback(idle).unwrap();
    bridge.destroy_appearance(facing).unwrap();
    bridge.destroy_appearance(mirrored).unwrap();
    bridge.destroy_puppet_resource(info.resource).unwrap();
    end(&mut bridge, &mut world, STEP);
    let state = &bridge.state;
    assert!(state.puppets.shown.is_empty() && state.puppets.resources.is_empty());
    assert!(state.sprite_atlases.is_empty());
    assert_eq!(
        state.render_resources.len(),
        0,
        "the .clm bytes are released"
    );
    assert!(
        !world.snapshot().frame.ops.iter().any(
            |op| matches!(op, RenderDiff::DefineTexture { texture } if texture.puppet.is_some())
        ),
        "no puppet texture outlives its appearance"
    );
}

#[test]
fn creating_and_disposing_puppets_leaks_nothing() {
    let (mut bridge, mut world) = (bridge(), PresentationWorld::default());
    for _ in 0..20 {
        bridge.begin_call();
        let info = create(&mut bridge);
        let shown = appearance(&mut bridge, info.resource, 0.002).unwrap();
        publish(&mut bridge, &[fact(1, shown)]);
        let playback = bridge
            .create_puppet_playback(play(shown, "idle", NativePuppetPlaybackLoopMode::Loop))
            .unwrap();
        end(&mut bridge, &mut world, STEP);
        bridge.begin_call();
        publish(&mut bridge, &[]);
        bridge.destroy_puppet_playback(playback).unwrap();
        bridge.destroy_appearance(shown).unwrap();
        bridge.destroy_puppet_resource(info.resource).unwrap();
        end(&mut bridge, &mut world, STEP);
    }
    let state = &bridge.state;
    assert!(state.puppets.shown.is_empty() && state.puppets.resources.is_empty());
    assert!(state.puppets.playbacks.is_empty());
    assert!(state.sprite_atlases.is_empty() && state.sprite_atlas_appearances.is_empty());
    assert_eq!(state.render_resources.len(), 0);
    let ops = world.snapshot().frame.ops;
    assert!(
        !ops.iter().any(|op| matches!(
            op,
            RenderDiff::DefineTexture { .. } | RenderDiff::DefineSpriteAtlas { .. }
        )),
        "{ops:?}"
    );
}
