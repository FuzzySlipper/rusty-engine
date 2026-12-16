//! The Http and Session tables where the target has no sockets (Emscripten):
//! every call refuses and says why. Compiled on every target, so a change to
//! either table reaches it where desktop CI builds.
use std::ffi::c_void;

use csharp_engine_abi::*;

use crate::{
    operation_diagnostics::{clear_receipt, OperationDiagnostics},
    CsharpEngineServicesError,
};

/// One service's stand-in: its bridge, which only keeps the latest refusal
/// alive for the caller, and its table.
macro_rules! absent_service {
    (
        $bridge:ident, $table:ident, $code:literal, $reason:literal,
        refuses { $($refuses:ident($($argument:ty),*);)* }
        ignores { $($ignores:ident($handle:ty);)* }
    ) => {
        pub(crate) struct $bridge {
            diagnostics: OperationDiagnostics,
        }

        impl $bridge {
            pub(crate) fn begin_call(&mut self) {}

            fn absent() -> Self {
                Self {
                    diagnostics: OperationDiagnostics::default(),
                }
            }
        }

        $(
            unsafe extern "C" fn $refuses(
                context: *mut c_void,
                $(_: $argument,)*
                receipt: *mut NativeOperationErrorReceipt,
            ) -> i32 {
                clear_receipt(receipt);
                // SAFETY: the table's context is its bridge, which outlives
                // the product's calls.
                if let Some(bridge) = unsafe { context.cast::<$bridge>().as_mut() } {
                    bridge
                        .diagnostics
                        .retain(&CsharpEngineServicesError::new($code, $reason), receipt);
                }
                0
            }
        )*

        $(
            unsafe extern "C" fn $ignores(_context: *mut c_void, _: $handle) -> i32 {
                0
            }
        )*

        pub(crate) fn api(bridge: &mut $bridge) -> $table {
            $table {
                context: (bridge as *mut $bridge).cast(),
                $($refuses,)*
                $($ignores,)*
            }
        }
    };
}

pub(crate) mod http {
    use super::*;

    absent_service! {
        RuntimeHttpBridge, NativeHttpApi, "CSHARP_HTTP", "this target has no HTTP service",
        refuses {
            get(*const NativeHttpGetRequest, *mut NativeHttpTransferHandle);
            download(*const NativeHttpDownloadRequest, *mut NativeHttpTransferHandle);
            send(*const NativeHttpSendRequest, *mut NativeHttpTransferHandle);
            read(NativeHttpTransferHandle, *mut NativeHttpTransferReadout);
            read_headers(NativeHttpTransferHandle, *mut NativeHttpHeaderResult);
            read_body(NativeHttpTransferHandle, *mut NativeByteResult);
            read_diagnostic(NativeHttpTransferHandle, *mut NativeByteResult);
            open_library(*const NativeHttpLibraryOpenRequest, *mut NativeHttpLibraryHandle);
            read_library_files(NativeHttpLibraryHandle, *mut NativeHttpLibraryFileResult);
            remove_library_file(*const NativeHttpLibraryFileRequest, *mut NativeHttpRemoveReceipt);
        }
        ignores {
            cancel(NativeHttpTransferHandle);
            destroy_transfer(NativeHttpTransferHandle);
            destroy_library(NativeHttpLibraryHandle);
        }
    }

    impl RuntimeHttpBridge {
        pub(crate) fn new() -> Self {
            Self::absent()
        }
    }
}

pub(crate) mod session {
    use super::*;

    absent_service! {
        RuntimeSessionBridge, NativeSessionApi, "CSHARP_SESSION",
        "this target has no Session service",
        refuses {
            host(*const NativeSessionHostRequest, *mut NativeSessionHandle);
            join(*const NativeSessionJoinRequest, *mut NativeSessionHandle);
            read(NativeSessionHandle, *mut NativeSessionReadout);
            read_invitation(NativeSessionHandle, *mut NativeByteResult);
            read_diagnostic(NativeSessionHandle, *mut NativeByteResult);
            read_members(NativeSessionHandle, *mut NativeSessionMemberResult);
            take_events(NativeSessionHandle, *mut NativeSessionEventResult);
            send(*const NativeSessionSendRequest, *mut NativeSessionSendReceipt);
            broadcast(*const NativeSessionBroadcastRequest, *mut NativeSessionSendReceipt);
            send_view(*const NativeSessionSendRequest, *mut NativeSessionSendReceipt);
            send_chat(*const NativeSessionChatRequest, *mut NativeSessionChatReceipt);
            read_chat(NativeSessionHandle, *mut NativeSessionChatResult);
        }
        ignores {
            destroy(NativeSessionHandle);
        }
    }

    impl RuntimeSessionBridge {
        pub(crate) fn new(_persistence_root: Option<std::path::PathBuf>) -> Self {
            Self::absent()
        }
    }
}
