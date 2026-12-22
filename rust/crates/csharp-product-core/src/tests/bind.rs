use super::*;

const HANDSHAKE_FIXTURE_IDENTITY: &[u8] = b"fixture-sdk/v1";

unsafe extern "C" fn matching_native_bind(
    host: *const NativeProductAbiHandshakeV1,
    product: *mut NativeProductAbiHandshakeV1,
) -> i32 {
    let mut response = unsafe { *host };
    response.build_identity = NativeUtf8Slice {
        bytes: HANDSHAKE_FIXTURE_IDENTITY.as_ptr(),
        len: HANDSHAKE_FIXTURE_IDENTITY.len(),
    };
    response.product_api = Box::into_raw(Box::new(NativeProductApi::default()));
    unsafe { *product = response };
    ABI_OK
}

unsafe extern "system" fn matching_coreclr_bind(
    host: *const NativeProductAbiHandshakeV1,
    product: *mut NativeProductAbiHandshakeV1,
) -> i32 {
    unsafe { matching_native_bind(host, product) }
}

unsafe extern "C" fn version_mismatch_bind(
    host: *const NativeProductAbiHandshakeV1,
    product: *mut NativeProductAbiHandshakeV1,
) -> i32 {
    unsafe { matching_native_bind(host, product) };
    unsafe { (*product).protocol_version += 1 };
    ABI_OK
}

unsafe extern "C" fn table_size_mismatch_bind(
    host: *const NativeProductAbiHandshakeV1,
    product: *mut NativeProductAbiHandshakeV1,
) -> i32 {
    unsafe { matching_native_bind(host, product) };
    unsafe { (*product).product_api_size += 8 };
    ABI_OK
}

unsafe extern "C" fn fingerprint_mismatch_bind(
    host: *const NativeProductAbiHandshakeV1,
    product: *mut NativeProductAbiHandshakeV1,
) -> i32 {
    unsafe { matching_native_bind(host, product) };
    unsafe { (*product).fingerprint.word0 ^= 1 };
    ABI_OK
}

fn assert_handshake_rejection(bind: NativeProductBindV1) {
    // SAFETY: the fixture binds answer with a table of this build's.
    let error = unsafe { product_from_bind(bind) }
        .expect_err("mismatched ABI must reject before table copy");
    assert_eq!(error.code(), "CSHARP_PRODUCT_ABI_MISMATCH");
    assert!(error.detail().contains("expected protocol="));
    assert!(error.detail().contains("observed protocol="));
    assert!(error
        .detail()
        .contains("restore the matching runtime pack or rebuild the product"));
}

#[test]
fn v1_handshake_accepts_matching_nativeaot_and_coreclr_binds() {
    // SAFETY: the fixture binds answer with a table of this build's.
    unsafe { product_from_bind(matching_native_bind) }.expect("matching NativeAOT V1 bind");
    // SAFETY: as above.
    unsafe { product_from_bind_with(|host, product| matching_coreclr_bind(host, product)) }
        .expect("matching CoreCLR V1 bind");
}

#[test]
fn v1_handshake_rejects_version_table_size_and_fingerprint_without_writing_a_sentinel() {
    let sentinel = NativeProductApi {
        create: Some(drop_fixture_create),
        ..NativeProductApi::default()
    };
    let before = sentinel.create.expect("sentinel callback") as usize;
    assert_handshake_rejection(version_mismatch_bind);
    assert_handshake_rejection(table_size_mismatch_bind);
    assert_handshake_rejection(fingerprint_mismatch_bind);
    assert_eq!(
        sentinel.create.expect("sentinel callback") as usize,
        before,
        "a mismatched product never receives host-owned product-table storage"
    );
}
