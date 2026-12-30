//! The Engine's real C# service set, in process and headless, for product
//! unit tests. `rusty_engine_test_host_create` builds the same
//! `EngineServiceSet` a running product receives, without a renderer, browser,
//! window or audio device. A test runs each group of Engine calls inside a
//! product call, so ownership, admission and handle rules refuse exactly as
//! they do at run time. The renderer work a call produces is dropped; the
//! poses the Engine evaluates as each call settles are kept, so joint reads,
//! ragdolls and severed parts work as they do in a running product.

use std::{
    collections::BTreeMap,
    ffi::c_void,
    path::PathBuf,
    ptr,
    sync::{Arc, LazyLock},
};

use csharp_engine_abi::*;
use csharp_engine_services::{
    parse_runtime_appearance_catalog, CsharpEngineServicesError, EngineServiceSet,
    SharedNavigationGrids,
};
use runtime_diagnostics::{RuntimeDiagnosticsConfig, RuntimeDiagnosticsSink};
use runtime_lifecycle::{RuntimeControlRevision, RuntimeGeneration, RuntimeInstanceId};
use runtime_ui::RuntimeUiRuntimeBinding;

const ABI_OK: i32 = 1;
/// The standard realtime runtime's fixed-step rate, which gameplay time
/// requests convert their durations at.
const STANDARD_REALTIME_HZ: u32 = 60;

/// The one product runtime a test host stands for.
const BINDING: RuntimeUiRuntimeBinding = RuntimeUiRuntimeBinding::new(
    RuntimeInstanceId::new(1),
    RuntimeGeneration::new(1),
    RuntimeControlRevision::new(1),
);

/// The walking grids the process's hosts derived, for one another: tests start
/// session after session in the same few rooms.
static GRIDS: LazyLock<Arc<SharedNavigationGrids>> = LazyLock::new(Arc::default);

struct TestHost {
    services: Box<EngineServiceSet>,
    /// The fixed steps its updates admitted.
    steps: u64,
    refusal: Refusal,
}

/// The latest refusal a host reported; its text stays valid until the next.
#[derive(Default)]
struct Refusal {
    _text: [Box<str>; 2],
    diagnostic: Option<NativeEngineDiagnostic>,
}

impl Refusal {
    fn report(
        &mut self,
        error: &CsharpEngineServicesError,
        receipt: *mut NativeOperationErrorReceipt,
    ) {
        if receipt.is_null() {
            return;
        }
        let text: [Box<str>; 2] = [error.code().into(), error.detail().into()];
        let slice = |value: &str| NativeUtf8Slice {
            bytes: value.as_ptr(),
            len: value.len(),
        };
        self.diagnostic = Some(NativeEngineDiagnostic {
            code: slice(&text[0]),
            message: slice(&text[1]),
            source: NativeUtf8Slice::default(),
        });
        self._text = text;
        let diagnostic = self.diagnostic.as_ref().expect("just stored");
        // SAFETY: the caller supplies this out pointer and copies the
        // diagnostic before its next call on this host.
        unsafe {
            *receipt = NativeOperationErrorReceipt {
                diagnostics: diagnostic,
                diagnostics_len: 1,
            };
        }
    }
}

thread_local! {
    /// A creation refusal has no host to keep its text; the creating thread
    /// holds it until its next creation.
    static CREATE_REFUSAL: std::cell::RefCell<Refusal> = std::cell::RefCell::default();
}

fn clear(receipt: *mut NativeOperationErrorReceipt) {
    if !receipt.is_null() {
        // SAFETY: a non-null receipt is the caller's writable out value.
        unsafe {
            *receipt = NativeOperationErrorReceipt {
                diagnostics: ptr::null(),
                diagnostics_len: 0,
            };
        }
    }
}

/// # Safety
/// `request` must be valid for the call, with its borrowed slices; `result`
/// and `receipt` must be writable. The returned table is valid until its
/// `destroy`, which must be called exactly once.
#[no_mangle]
pub unsafe extern "C" fn rusty_engine_test_host_create(
    request: *const NativeEngineTestHostRequest,
    result: *mut NativeEngineTestHostApi,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear(receipt);
    if request.is_null() || result.is_null() {
        return 0;
    }
    match unsafe { create(&*request) } {
        Ok(api) => {
            unsafe { *result = api };
            ABI_OK
        }
        Err(error) => {
            CREATE_REFUSAL.with(|refusal| refusal.borrow_mut().report(&error, receipt));
            0
        }
    }
}

unsafe fn create(
    request: &NativeEngineTestHostRequest,
) -> Result<NativeEngineTestHostApi, CsharpEngineServicesError> {
    if request.fingerprint != PRODUCT_ABI_FINGERPRINT {
        return Err(CsharpEngineServicesError::new(
            "CSHARP_TEST_HOST_ABI",
            "the test host library and the Rusty.Engine SDK are from different pairs; use the runtime pack of the pinned pair",
        ));
    }
    let persistence_root = unsafe { utf8(request.persistence_root, "persistence root") }?;
    let persistence_root = (!persistence_root.is_empty()).then(|| PathBuf::from(persistence_root));
    let files = if request.content_len == 0 {
        &[][..]
    } else if request.content.is_null() {
        return Err(CsharpEngineServicesError::new(
            "CSHARP_TEST_HOST_CONTENT",
            "content had a length without files",
        ));
    } else {
        // SAFETY: the caller borrows `content_len` files for this call.
        unsafe { std::slice::from_raw_parts(request.content, request.content_len) }
    };
    let mut content = BTreeMap::new();
    for file in files {
        let path = unsafe {
            utf8(
                NativeUtf8Slice {
                    bytes: file.path,
                    len: file.path_len,
                },
                "content path",
            )
        }?;
        let bytes = unsafe { bytes(file.bytes, file.bytes_len) }?;
        content.insert(
            path.to_owned(),
            csharp_engine_services::ContentBytes::from(bytes),
        );
    }
    // Supplied content with the SDK's bundle inventory opens its bundles as a
    // loose staged Product does: their files are read when a bundle opens,
    // not handed out with the eager content.
    let bundles = csharp_engine_services::ProductContentBundles::admit_supplied(&content)
        .map_err(|error| CsharpEngineServicesError::new("CSHARP_CONTENT_BUNDLES", error))?;
    content.retain(|path, _| !bundles.owns_path(path));
    let catalog = parse_runtime_appearance_catalog(
        content
            .get("runtime-appearances.json")
            .map(|bytes| bytes.as_ref()),
    )?;
    let diagnostics =
        RuntimeDiagnosticsSink::new(RuntimeDiagnosticsConfig::default()).map_err(|error| {
            CsharpEngineServicesError::new("CSHARP_TEST_HOST_DIAGNOSTICS", error.to_string())
        })?;
    // The service table holds raw pointers into the set, so it is boxed once
    // and never moves until destroy.
    // A test host is a tool, where hashing belongs: it states each supplied
    // file's SHA-256 at admission, as staging does for a running product.
    let mut services = Box::new(EngineServiceSet::new(
        catalog,
        csharp_engine_services::StagedContent::hashing(content),
        persistence_root,
        diagnostics,
    )?);
    services.bind_content_bundles(bundles);
    // Gameplay time answers as in the standard realtime runtime; a request
    // stages and reads back within its call, with no lifecycle to settle it.
    services.set_gameplay_time(
        STANDARD_REALTIME_HZ,
        runtime_lifecycle::GameplayTime::default(),
    );
    services.share_navigation_grids(Arc::clone(&GRIDS));
    let engine = services.api();
    let host = Box::new(TestHost {
        services,
        steps: 0,
        refusal: Refusal::default(),
    });
    Ok(NativeEngineTestHostApi {
        context: Box::into_raw(host).cast(),
        engine,
        begin_call,
        begin_update,
        finish_call,
        destroy,
    })
}

unsafe fn utf8<'a>(
    value: NativeUtf8Slice,
    field: &str,
) -> Result<&'a str, CsharpEngineServicesError> {
    std::str::from_utf8(unsafe { bytes(value.bytes, value.len) }?).map_err(|_| {
        CsharpEngineServicesError::new("CSHARP_UTF8", format!("test host {field} was not UTF-8"))
    })
}

unsafe fn bytes<'a>(pointer: *const u8, len: usize) -> Result<&'a [u8], CsharpEngineServicesError> {
    match (pointer.is_null(), len) {
        (_, 0) => Ok(&[]),
        (true, _) => Err(CsharpEngineServicesError::new(
            "CSHARP_BYTES_POINTER",
            "test host bytes had a length without storage",
        )),
        // SAFETY: the caller borrows this range for the create call.
        (false, len) => Ok(unsafe { std::slice::from_raw_parts(pointer, len) }),
    }
}

unsafe extern "C" fn begin_call(context: *mut c_void) -> i32 {
    if context.is_null() {
        return 0;
    }
    let host = unsafe { &mut *context.cast::<TestHost>() };
    host.services.begin_call(BINDING);
    ABI_OK
}

unsafe extern "C" fn begin_update(
    context: *mut c_void,
    steps: u32,
    facts: *mut NativeProductUpdateFacts,
) -> i32 {
    if context.is_null() || facts.is_null() {
        return 0;
    }
    let host = unsafe { &mut *context.cast::<TestHost>() };
    let step_seconds = 1.0 / f64::from(STANDARD_REALTIME_HZ);
    // The steps' own time passes on the test's clock as on a player's.
    let elapsed = step_seconds * f64::from(steps);
    let first = host.steps;
    host.steps += u64::from(steps);
    let update = NativeProductUpdateFacts {
        lifecycle_state: NativeProductLifecycleState::Running,
        generation: BINDING.generation().value(),
        control_revision: BINDING.control_revision().value(),
        observed_host_time_nanoseconds: (host.steps as f64 * step_seconds * 1e9) as u64,
        simulation_step: first,
        fixed_step_hz: STANDARD_REALTIME_HZ,
        admitted_step_count: steps,
        dropped_step_count: 0,
        fixed_delta_seconds: step_seconds,
        gameplay_time_selected: false,
        gameplay_rate: 1.0,
        gameplay_advance_remaining_steps: 0,
        host_elapsed_seconds: elapsed,
    };
    host.services.begin_update_call(BINDING, update);
    // SAFETY: the caller owns the place it asks the facts in.
    unsafe { facts.write(update) };
    ABI_OK
}

unsafe extern "C" fn finish_call(
    context: *mut c_void,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear(receipt);
    if context.is_null() {
        return 0;
    }
    let host = unsafe { &mut *context.cast::<TestHost>() };
    let finished = host.services.finish_call();
    match finished {
        Ok(_) => ABI_OK,
        Err(error) => {
            host.refusal.report(&error, receipt);
            0
        }
    }
}

unsafe extern "C" fn destroy(context: *mut c_void) {
    if !context.is_null() {
        // SAFETY: `context` came from `Box::into_raw` in `create`, and the
        // caller destroys it exactly once.
        drop(unsafe { Box::from_raw(context.cast::<TestHost>()) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(
        fingerprint: NativeProductAbiFingerprint,
        root: &str,
    ) -> NativeEngineTestHostRequest {
        NativeEngineTestHostRequest {
            fingerprint,
            persistence_root: NativeUtf8Slice {
                bytes: root.as_ptr(),
                len: root.len(),
            },
            content: ptr::null(),
            content_len: 0,
        }
    }

    fn codes(receipt: &NativeOperationErrorReceipt) -> Vec<String> {
        (0..receipt.diagnostics_len)
            .map(|index| {
                let code = unsafe { (*receipt.diagnostics.add(index)).code };
                let bytes = unsafe { std::slice::from_raw_parts(code.bytes, code.len) };
                String::from_utf8(bytes.to_vec()).unwrap()
            })
            .collect()
    }

    fn slice(text: &str) -> NativeUtf8Slice {
        NativeUtf8Slice {
            bytes: text.as_ptr(),
            len: text.len(),
        }
    }

    /// A host over `files`, with a call begun.
    fn host_with(files: &[(&str, &[u8])]) -> Result<NativeEngineTestHostApi, Vec<String>> {
        let content: Vec<NativeContentFile> = files
            .iter()
            .map(|(path, bytes)| NativeContentFile {
                path: path.as_ptr(),
                path_len: path.len(),
                bytes: bytes.as_ptr(),
                bytes_len: bytes.len(),
            })
            .collect();
        let mut request = request(PRODUCT_ABI_FINGERPRINT, "");
        request.content = content.as_ptr();
        request.content_len = content.len();
        let mut api = std::mem::MaybeUninit::<NativeEngineTestHostApi>::uninit();
        let mut receipt = NativeOperationErrorReceipt {
            diagnostics: ptr::null(),
            diagnostics_len: 0,
        };
        let status =
            unsafe { rusty_engine_test_host_create(&request, api.as_mut_ptr(), &mut receipt) };
        if status != ABI_OK {
            return Err(codes(&receipt));
        }
        let api = unsafe { api.assume_init() };
        assert_eq!(unsafe { (api.begin_call)(api.context) }, ABI_OK);
        Ok(api)
    }

    fn inventory(files: &[(&str, u64)]) -> String {
        let files: Vec<String> = files
            .iter()
            .map(|(path, length)| {
                format!(
                    r#"{{"path":"{path}","byteLength":{length},"sha256":"{}"}}"#,
                    "0".repeat(64)
                )
            })
            .collect();
        format!(
            r#"{{"bundles":[{{"id":"rooms","root":"rooms","files":[{}]}}]}}"#,
            files.join(",")
        )
    }

    fn open_bundle(api: &NativeEngineTestHostApi, id: &str) -> Option<NativeContentBundleHandle> {
        let content = api.engine.content;
        let mut handle = NativeContentBundleHandle::default();
        let request = NativeContentBundleOpenRequest { id: slice(id) };
        (unsafe {
            (content.open_bundle)(content.context, &request, &mut handle, std::ptr::null_mut())
        } == ABI_OK)
            .then_some(handle)
    }

    #[test]
    fn supplied_content_with_an_inventory_opens_its_bundles_as_a_staged_product_does() {
        let index = inventory(&[("first.txt", 5), ("nested/second.txt", 6)]);
        let api = host_with(&[
            (".rusty-bundles.json", index.as_bytes()),
            ("rooms/first.txt", b"hello"),
            ("rooms/nested/second.txt", b"world!"),
            ("loose.txt", b"eager"),
        ])
        .unwrap();
        let content = api.engine.content;
        let mut listed = NativeContentBundleInfoResult {
            bundles: ptr::null(),
            bundles_len: 0,
        };
        assert_eq!(
            unsafe { (content.list_bundles)(content.context, &mut listed, std::ptr::null_mut()) },
            ABI_OK
        );
        let bundles = unsafe { std::slice::from_raw_parts(listed.bundles, listed.bundles_len) };
        assert_eq!(bundles.len(), 1);
        let id = unsafe { std::slice::from_raw_parts(bundles[0].id.bytes, bundles[0].id.len) };
        assert_eq!(
            (id, bundles[0].file_count, bundles[0].byte_length),
            (&b"rooms"[..], 2, 11)
        );

        let bundle = open_bundle(&api, "rooms").expect("the bundle opens");
        let mut receipt = NativeOperationErrorReceipt {
            diagnostics: ptr::null(),
            diagnostics_len: 0,
        };
        let mut reference = NativeContentReferenceHandle::default();
        let request = NativeContentBundleReferenceRequest {
            bundle,
            path: slice("nested/second.txt"),
        };
        assert_eq!(
            unsafe {
                (content.open_bundle_reference)(
                    content.context,
                    &request,
                    &mut reference,
                    &mut receipt,
                )
            },
            ABI_OK,
            "a bundle file opens by its bundle-relative path"
        );
        // Bundle files are not eager content; other files are.
        let open = |path: &str| {
            let mut reference = NativeContentReferenceHandle::default();
            let mut receipt = NativeOperationErrorReceipt {
                diagnostics: ptr::null(),
                diagnostics_len: 0,
            };
            let request = NativeContentOpenRequest { path: slice(path) };
            unsafe {
                (content.open_reference)(content.context, &request, &mut reference, &mut receipt)
            }
        };
        assert_eq!(open("loose.txt"), ABI_OK);
        assert_ne!(open("rooms/first.txt"), ABI_OK);
        assert_ne!(open(".rusty-bundles.json"), ABI_OK);
        assert!(open_bundle(&api, "missing").is_none());
        unsafe { (api.destroy)(api.context) };
    }

    #[test]
    fn a_supplied_bundle_opens_and_refuses_reading_a_missing_file() {
        let index = inventory(&[("first.txt", 5), ("gone.txt", 3)]);
        let api = host_with(&[
            (".rusty-bundles.json", index.as_bytes()),
            ("rooms/first.txt", b"hello"),
        ])
        .unwrap();
        let content = api.engine.content;
        let bundle = open_bundle(&api, "rooms").expect("an open reads no file bodies");
        let read = |path: &str| {
            let mut reference = NativeContentReferenceHandle::default();
            let mut receipt = NativeOperationErrorReceipt {
                diagnostics: ptr::null(),
                diagnostics_len: 0,
            };
            let request = NativeContentBundleReferenceRequest {
                bundle,
                path: slice(path),
            };
            let status = unsafe {
                (content.open_bundle_reference)(
                    content.context,
                    &request,
                    &mut reference,
                    &mut receipt,
                )
            };
            (status == ABI_OK)
                .then_some(())
                .ok_or_else(|| codes(&receipt))
        };
        assert_eq!(read("first.txt"), Ok(()));
        assert_eq!(
            read("gone.txt"),
            Err(vec!["PRODUCT_SOURCE_MISSING".to_owned()])
        );
        unsafe { (api.destroy)(api.context) };

        let refused = host_with(&[(".rusty-bundles.json", b"{not json")]).err();
        assert_eq!(refused, Some(vec!["CSHARP_CONTENT_BUNDLES".to_owned()]));
    }

    #[test]
    fn another_pairs_sdk_is_refused() {
        let mut api = std::mem::MaybeUninit::<NativeEngineTestHostApi>::uninit();
        let mut receipt = NativeOperationErrorReceipt {
            diagnostics: ptr::null(),
            diagnostics_len: 0,
        };
        let other = NativeProductAbiFingerprint {
            word0: PRODUCT_ABI_FINGERPRINT.word0 ^ 1,
            ..PRODUCT_ABI_FINGERPRINT
        };
        let status = unsafe {
            rusty_engine_test_host_create(&request(other, ""), api.as_mut_ptr(), &mut receipt)
        };
        assert_eq!(status, 0);
        assert_eq!(codes(&receipt), ["CSHARP_TEST_HOST_ABI"]);
    }

    #[test]
    fn services_run_inside_calls_with_isolated_persistence_scopes() {
        let root = tempfile::tempdir().unwrap();
        let root_text = root.path().to_str().unwrap();
        let mut api = std::mem::MaybeUninit::<NativeEngineTestHostApi>::uninit();
        let mut receipt = NativeOperationErrorReceipt {
            diagnostics: ptr::null(),
            diagnostics_len: 0,
        };
        let status = unsafe {
            rusty_engine_test_host_create(
                &request(PRODUCT_ABI_FINGERPRINT, root_text),
                api.as_mut_ptr(),
                &mut receipt,
            )
        };
        assert_eq!(status, ABI_OK);
        let api = unsafe { api.assume_init() };
        let persistence = api.engine.persistence;
        assert_eq!(unsafe { (api.begin_call)(api.context) }, ABI_OK);
        let mut stores = [NativePersistenceStoreHandle::default(); 2];
        for (store, scope) in stores.iter_mut().zip(["first", "second"]) {
            let open = NativePersistenceOpenRequest {
                scope: NativeUtf8Slice {
                    bytes: scope.as_ptr(),
                    len: scope.len(),
                },
                cache: false,
            };
            let status = unsafe {
                (persistence.open_store)(persistence.context, &open, store, &mut receipt)
            };
            assert_eq!(status, ABI_OK);
        }
        assert_ne!(stores[0], stores[1]);
        assert_eq!(
            unsafe { (api.finish_call)(api.context, &mut receipt) },
            ABI_OK
        );
        assert!(root.path().join("first").is_dir() && root.path().join("second").is_dir());
        unsafe { (api.destroy)(api.context) };
    }

    const BODY_GLB: &[u8] =
        include_bytes!("../../../../fixtures/csharp-joint-attachments/content/body.glb");

    /// Nothing is rendered, yet a character published in one call has a
    /// pose in the next: a ragdoll spawns from it, falls as its world steps,
    /// and reads back (#10223).
    #[test]
    fn a_ragdoll_spawns_from_a_published_character_and_falls_headless() {
        let api = host_with(&[("body.glb", BODY_GLB)]).expect("a host");
        let mut receipt = NativeOperationErrorReceipt {
            diagnostics: ptr::null(),
            diagnostics_len: 0,
        };
        let (animation, graphics, dynamics) = (
            api.engine.animation,
            api.engine.graphics,
            api.engine.dynamics,
        );
        let ok = |status: i32, receipt: &NativeOperationErrorReceipt| {
            assert_eq!(status, ABI_OK, "{:?}", codes(receipt));
        };

        // The first call publishes the character.
        let mut resource = NativeRenderResourceHandle::default();
        ok(
            unsafe {
                (animation.open_animated_mesh)(
                    animation.context,
                    &NativeAnimatedMeshResourceRequest {
                        path: slice("body.glb"),
                        deferred: false,
                    },
                    &mut resource,
                    &mut receipt,
                )
            },
            &receipt,
        );
        let mut rig = NativeAnimationJointInfoResult {
            joints: ptr::null(),
            joints_len: 0,
        };
        ok(
            unsafe { (animation.read_joints)(animation.context, resource, &mut rig, &mut receipt) },
            &receipt,
        );
        // Copied before the next call on the bridge.
        let joints: BTreeMap<String, u32> =
            unsafe { std::slice::from_raw_parts(rig.joints, rig.joints_len) }
                .iter()
                .enumerate()
                .map(|(index, joint)| {
                    let id = unsafe { std::slice::from_raw_parts(joint.id.bytes, joint.id.len) };
                    (String::from_utf8(id.to_vec()).unwrap(), index as u32)
                })
                .collect();
        let mut appearance = NativeAppearanceHandle::default();
        ok(
            unsafe {
                (animation.create_animated_mesh_appearance)(
                    animation.context,
                    &NativeAnimatedMeshAppearanceRequest { resource },
                    &mut appearance,
                    &mut receipt,
                )
            },
            &receipt,
        );
        let fact = NativeAppearanceFact {
            object_id: 7,
            has_parent_object: false,
            parent_object_id: 0,
            transform: NativeTransform {
                translation: NativeVec3::default(),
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
        };
        ok(
            unsafe { (graphics.publish_snapshot)(graphics.context, &fact, 1, &mut receipt) },
            &receipt,
        );
        let mut instance = NativeAnimationInstanceHandle::default();
        ok(
            unsafe {
                (animation.create_instance)(
                    animation.context,
                    &NativeAnimationInstanceRequest {
                        appearance,
                        object_id: 7,
                    },
                    &mut instance,
                    &mut receipt,
                )
            },
            &receipt,
        );
        ok(
            unsafe { (api.finish_call)(api.context, &mut receipt) },
            &receipt,
        );

        // The next call reads its pose and drops it as a ragdoll.
        assert_eq!(unsafe { (api.begin_call)(api.context) }, ABI_OK);
        let mut pose = NativeAnimationJointPoseResult {
            joints: ptr::null(),
            joints_len: 0,
            ik_chains: ptr::null(),
            ik_chains_len: 0,
            world: fact.transform,
            seconds: 0.0,
            reported: false,
        };
        ok(
            unsafe {
                (animation.read_joint_pose)(animation.context, instance, &mut pose, &mut receipt)
            },
            &receipt,
        );
        assert!(pose.reported, "posed with no renderer");
        assert_eq!(pose.joints_len, joints.len());
        let mut world = NativeDynamicsWorldHandle::default();
        ok(
            unsafe {
                (dynamics.create_world)(
                    dynamics.context,
                    NativeDynamicsWorldConfig {
                        gravity: NativeVec3 {
                            x: 0.0,
                            y: -9.81,
                            z: 0.0,
                        },
                    },
                    &mut world,
                    &mut receipt,
                )
            },
            &receipt,
        );
        let bone = |joint: &str, end: Option<&str>, shape, radius, half_depth, mass| {
            NativeDynamicsRagdollBone {
                joint: joints[joint],
                end_joint: end.map_or(u32::MAX, |end| joints[end]),
                length: if end.is_some() { 0.0 } else { 0.5 },
                shape,
                radius,
                half_depth,
                mass,
                animated: false,
            }
        };
        let bones = [
            bone(
                "Hips",
                Some("Spine"),
                NativeDynamicsRagdollShape::Box,
                0.26,
                0.16,
                12.0,
            ),
            bone(
                "Spine",
                Some("Neck"),
                NativeDynamicsRagdollShape::Box,
                0.3,
                0.18,
                24.0,
            ),
            bone(
                "Head",
                None,
                NativeDynamicsRagdollShape::Capsule,
                0.24,
                0.0,
                6.0,
            ),
        ];
        let cone = |child: u32, swing: f32, twist: f32| NativeDynamicsRagdollLink {
            parent: child - 1,
            child,
            axis: NativeVec3 {
                x: 0.0,
                y: 1.0,
                z: 0.0,
            },
            limits: NativeDynamicsJointLimits {
                kind: NativeDynamicsJointKind::Cone,
                min_angle: -twist,
                max_angle: twist,
                swing_angle: swing,
                damping: 2.0,
            },
        };
        let links = [cone(1, 0.5, 0.3), cone(2, 0.6, 0.6)];
        let mut ragdoll = NativeDynamicsRagdollHandle::default();
        ok(
            unsafe {
                (dynamics.create_ragdoll)(
                    dynamics.context,
                    &NativeDynamicsRagdollRequest {
                        world,
                        instance,
                        bones: bones.as_ptr(),
                        bones_len: bones.len(),
                        links: links.as_ptr(),
                        links_len: links.len(),
                        collision_groups: 1,
                        collision_mask: u32::MAX,
                        friction: 0.8,
                        restitution: 0.0,
                        linear_damping: 0.05,
                        angular_damping: 0.3,
                        blend: 1.0,
                    },
                    &mut ragdoll,
                    &mut receipt,
                )
            },
            &receipt,
        );
        let hips = |receipt: &mut NativeOperationErrorReceipt| {
            let mut read = NativeDynamicsRagdollResult {
                bones: ptr::null(),
                bones_len: 0,
                resting: false,
                blend: 0.0,
            };
            let status =
                unsafe { (dynamics.read_ragdoll)(dynamics.context, ragdoll, &mut read, receipt) };
            assert_eq!(status, ABI_OK);
            assert_eq!(read.bones_len, bones.len());
            unsafe { (*read.bones).translation.y }
        };
        let spawned = hips(&mut receipt);
        let drawn = unsafe {
            (*pose.joints.add(joints["Hips"] as usize))
                .world
                .translation
                .y
        };
        assert!(
            (spawned - drawn).abs() < 0.05,
            "spawned at the drawn hips: {spawned} {drawn}"
        );
        let mut stepped = NativeDynamicsStepReceipt::default();
        ok(
            unsafe {
                (dynamics.step)(
                    dynamics.context,
                    &NativeDynamicsStepRequest {
                        world,
                        step_seconds: 1.0 / 60.0,
                        steps: 60,
                        actions: ptr::null(),
                        actions_len: 0,
                    },
                    &mut stepped,
                    &mut receipt,
                )
            },
            &receipt,
        );
        let fallen = hips(&mut receipt);
        assert!(
            fallen < spawned - 3.0,
            "a second's fall: {spawned} to {fallen}"
        );
        ok(
            unsafe { (api.finish_call)(api.context, &mut receipt) },
            &receipt,
        );
        unsafe { (api.destroy)(api.context) };
    }

    #[test]
    fn refusals_carry_their_engine_codes() {
        let mut api = std::mem::MaybeUninit::<NativeEngineTestHostApi>::uninit();
        let mut receipt = NativeOperationErrorReceipt {
            diagnostics: ptr::null(),
            diagnostics_len: 0,
        };
        let status = unsafe {
            rusty_engine_test_host_create(
                &request(PRODUCT_ABI_FINGERPRINT, ""),
                api.as_mut_ptr(),
                &mut receipt,
            )
        };
        assert_eq!(status, ABI_OK);
        let api = unsafe { api.assume_init() };
        assert_eq!(unsafe { (api.begin_call)(api.context) }, ABI_OK);
        let spatial = api.engine.spatial;
        let mut replaced = NativeNavigationReplaceReceipt::default();
        let unknown_session = NativeNavigationReplaceRequest {
            session: NativeSpatialSessionHandle { value: 99 },
            config: NativePlanarNavConfig {
                grid_id: 1,
                cell_size: 1.0,
                chunk_size: 16,
                max_step_cells: 1,
                steps: NativeNavigationSteps::Straight,
            },
            cells: ptr::null(),
            cells_len: 0,
            edges: std::ptr::null(),
            edges_len: 0,
        };
        assert_eq!(
            unsafe {
                (spatial.replace_navigation)(
                    spatial.context,
                    &unknown_session,
                    &mut replaced,
                    &mut receipt,
                )
            },
            0
        );
        assert_eq!(codes(&receipt), ["CSHARP_SPATIAL_SESSION"]);
        assert_eq!(
            unsafe { (api.finish_call)(api.context, &mut receipt) },
            ABI_OK
        );
        unsafe { (api.destroy)(api.context) };
    }
}
