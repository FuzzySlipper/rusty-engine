use std::{
    collections::BTreeMap,
    ffi::c_void,
    hash::{BuildHasher, RandomState},
};

use crate::operation_diagnostics::serve;
use csharp_engine_abi::*;
use svc_rng::{KeyedRngV1, RngSeed, ScopedRng};

use crate::{composition::borrowed_utf8, CsharpEngineServicesError};

pub(crate) struct RuntimeRngBridge {
    streams: BTreeMap<u64, ScopedRng>,
    next_stream: u64,
}

impl RuntimeRngBridge {
    pub(crate) fn new() -> Self {
        Self {
            streams: BTreeMap::new(),
            next_stream: 1,
        }
    }

    fn insert(&mut self, stream: ScopedRng) -> NativeRngHandle {
        let handle = self.next_stream;
        self.next_stream += 1;
        self.streams.insert(handle, stream);
        NativeRngHandle { value: handle }
    }

    fn stream(
        &mut self,
        handle: NativeRngHandle,
    ) -> Result<&mut ScopedRng, CsharpEngineServicesError> {
        self.streams
            .get_mut(&handle.value)
            .ok_or_else(unknown_stream)
    }
}

fn rng_error(code: &'static str, message: impl Into<String>) -> CsharpEngineServicesError {
    CsharpEngineServicesError::new(code, message)
}

fn unknown_stream() -> CsharpEngineServicesError {
    rng_error("CSHARP_RNG_STREAM", "the random stream is not live")
}

fn empty_range() -> CsharpEngineServicesError {
    rng_error("CSHARP_RNG_RANGE", "the draw's upper bound must be above 0")
}

pub(crate) fn api(bridge: &mut RuntimeRngBridge) -> NativeRngApi {
    NativeRngApi {
        context: (bridge as *mut RuntimeRngBridge).cast(),
        draw_keyed: draw_keyed_rng,
        draw_lcg15,
        create_scoped: create_scoped_rng,
        fork_scoped: fork_scoped_rng,
        destroy_scoped: destroy_scoped_rng,
        next_u64: next_scoped_rng_u64,
        next_bounded_u32: next_scoped_rng_bounded,
        next_bool: next_scoped_rng_bool,
        new_seed,
    }
}

unsafe extern "C" fn new_seed(
    context: *mut c_void,
    result: *mut NativeRngValue,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(context, result, error, |_: &mut RuntimeRngBridge| {
        // A hasher's keys come from the operating system.
        let live = RandomState::new().hash_one(0_u8);
        let value = runtime_replay::value("seed", live);
        Ok::<_, CsharpEngineServicesError>(NativeRngValue { value })
    })
}

unsafe extern "C" fn draw_keyed_rng(
    context: *mut c_void,
    request: *const NativeKeyedRngRequest,
    receipt: *mut NativeKeyedRngReceipt,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(context, receipt, error, |_: &mut RuntimeRngBridge| {
        let request = &*request;
        let scope = borrowed_utf8(request.scope.bytes, request.scope.len, "RNG scope")?;
        let key = borrowed_utf8(request.key.bytes, request.key.len, "RNG key")?;
        KeyedRngV1::draw_i64_inclusive(
            RngSeed::new(request.seed),
            scope,
            key.as_bytes(),
            request.minimum,
            request.maximum,
        )
        .map(|value| NativeKeyedRngReceipt { value })
        .map_err(|error| rng_error("CSHARP_RNG_RANGE", format!("{error:?}")))
    })
}

unsafe extern "C" fn draw_lcg15(
    context: *mut c_void,
    request: NativeLcg15Request,
    receipt: *mut NativeLcg15Receipt,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(context, receipt, error, |_: &mut RuntimeRngBridge| {
        let state = request
            .state
            .wrapping_mul(1_103_515_245)
            .wrapping_add(12_345);
        let sample = (state >> 16) & 0x7fff;
        sample
            .checked_rem(request.upper_exclusive)
            .map(|value| NativeLcg15Receipt { state, value })
            .ok_or_else(empty_range)
    })
}

unsafe extern "C" fn create_scoped_rng(
    context: *mut c_void,
    request: *const NativeScopedRngCreateRequest,
    result: *mut NativeRngHandle,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(context, result, error, |bridge: &mut RuntimeRngBridge| {
        let request = &*request;
        borrowed_utf8(request.scope.bytes, request.scope.len, "RNG scope")
            .map(|scope| bridge.insert(ScopedRng::new(RngSeed::new(request.seed), scope)))
    })
}

unsafe extern "C" fn fork_scoped_rng(
    context: *mut c_void,
    request: *const NativeScopedRngForkRequest,
    result: *mut NativeRngHandle,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(context, result, error, |bridge: &mut RuntimeRngBridge| {
        let request = &*request;
        let scope = borrowed_utf8(request.scope.bytes, request.scope.len, "RNG scope")?;
        let child = bridge.stream(request.parent)?.fork(scope);
        Ok::<_, CsharpEngineServicesError>(bridge.insert(child))
    })
}

unsafe extern "C" fn destroy_scoped_rng(
    context: *mut c_void,
    handle: NativeRngHandle,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(context, &mut (), error, |bridge: &mut RuntimeRngBridge| {
        bridge
            .streams
            .remove(&handle.value)
            .map(drop)
            .ok_or_else(unknown_stream)
    })
}

unsafe extern "C" fn next_scoped_rng_u64(
    context: *mut c_void,
    handle: NativeRngHandle,
    result: *mut NativeRngValue,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(context, result, error, |bridge: &mut RuntimeRngBridge| {
        bridge.stream(handle).map(|stream| NativeRngValue {
            value: stream.next_u64(),
        })
    })
}

unsafe extern "C" fn next_scoped_rng_bounded(
    context: *mut c_void,
    request: NativeScopedRngBoundedRequest,
    result: *mut NativeRngValue,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(context, result, error, |bridge: &mut RuntimeRngBridge| {
        bridge
            .stream(request.stream)?
            .next_bounded_u32(request.upper)
            .map(|value| NativeRngValue {
                value: value.into(),
            })
            .ok_or_else(empty_range)
    })
}

unsafe extern "C" fn next_scoped_rng_bool(
    context: *mut c_void,
    handle: NativeRngHandle,
    result: *mut NativeRngValue,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(context, result, error, |bridge: &mut RuntimeRngBridge| {
        bridge.stream(handle).map(|stream| NativeRngValue {
            value: stream.next_bool().into(),
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::composition::ABI_OK;

    fn draw(api: &NativeRngApi, state: u32, upper_exclusive: u32) -> NativeLcg15Receipt {
        let mut receipt = NativeLcg15Receipt::default();
        assert_eq!(
            unsafe {
                (api.draw_lcg15)(
                    api.context,
                    NativeLcg15Request {
                        state,
                        upper_exclusive,
                    },
                    &mut receipt,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        receipt
    }

    #[test]
    fn keyed_draws_accept_empty_and_long_scope_and_key() {
        let mut bridge = RuntimeRngBridge::new();
        let api = api(&mut bridge);
        let long_scope = "s".repeat(1_000);
        let long_key = "k".repeat(10_000);
        let draw_keyed = |scope: &str, key: &str| {
            let mut receipt = NativeKeyedRngReceipt::default();
            let mut error = crate::operation_diagnostics::empty_receipt();
            let status = unsafe {
                (api.draw_keyed)(
                    api.context,
                    &NativeKeyedRngRequest {
                        seed: 7,
                        // An empty C# string may arrive without bytes.
                        scope: NativeUtf8Slice {
                            bytes: if scope.is_empty() {
                                std::ptr::null()
                            } else {
                                scope.as_ptr()
                            },
                            len: scope.len(),
                        },
                        key: NativeUtf8Slice {
                            bytes: if key.is_empty() {
                                std::ptr::null()
                            } else {
                                key.as_ptr()
                            },
                            len: key.len(),
                        },
                        minimum: -9,
                        maximum: 9,
                    },
                    &mut receipt,
                    &mut error,
                )
            };
            assert_eq!(status, ABI_OK);
            receipt.value
        };
        assert_eq!(draw_keyed("world/event", "alpha"), 1); // svc-rng golden
        for (scope, key) in [("", "alpha"), ("world/event", ""), ("", "")] {
            assert_eq!(draw_keyed(scope, key), draw_keyed(scope, key));
        }
        assert_eq!(
            draw_keyed(&long_scope, &long_key),
            draw_keyed(&long_scope, &long_key)
        );
    }

    #[test]
    fn lcg15_preserves_the_known_32_bit_compatibility_sequence() {
        let mut bridge = RuntimeRngBridge::new();
        let api = api(&mut bridge);
        let expected = [
            NativeLcg15Receipt {
                state: 1_103_527_590,
                value: 57,
            },
            NativeLcg15Receipt {
                state: 2_524_885_223,
                value: 35,
            },
            NativeLcg15Receipt {
                state: 662_824_084,
                value: 25,
            },
        ];

        let mut state = 1;
        for expected in expected {
            let actual = draw(&api, state, 97);
            assert_eq!(actual.state, expected.state);
            assert_eq!(actual.value, expected.value);
            state = actual.state;
        }
    }

    #[test]
    fn lcg15_wraps_32_bit_state_and_honors_bounds() {
        let mut bridge = RuntimeRngBridge::new();
        let api = api(&mut bridge);
        assert_eq!(
            draw(&api, u32::MAX, 1),
            NativeLcg15Receipt {
                state: 3_191_464_396,
                value: 0,
            }
        );

        let mut receipt = NativeLcg15Receipt::default();
        assert_ne!(
            unsafe {
                (api.draw_lcg15)(
                    api.context,
                    NativeLcg15Request {
                        state: 1,
                        upper_exclusive: 0,
                    },
                    &mut receipt,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
    }

    #[test]
    fn lcg15_interleavings_are_caller_state_only() {
        let mut bridge = RuntimeRngBridge::new();
        let api = api(&mut bridge);
        let first_a = draw(&api, 0, 97);
        let first_b = draw(&api, u32::MAX, 97);
        let second_a = draw(&api, first_a.state, 97);
        let second_b = draw(&api, first_b.state, 97);

        assert_eq!(
            first_a,
            NativeLcg15Receipt {
                state: 12_345,
                value: 0
            }
        );
        assert_eq!(
            second_a,
            NativeLcg15Receipt {
                state: 3_554_416_254,
                value: 31
            }
        );
        assert_eq!(
            first_b,
            NativeLcg15Receipt {
                state: 3_191_464_396,
                value: 21
            }
        );
        assert_eq!(
            second_b,
            NativeLcg15Receipt {
                state: 288_979_989,
                value: 44
            }
        );
    }
}
