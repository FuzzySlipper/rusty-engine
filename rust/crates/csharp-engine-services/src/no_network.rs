//! The Http and Session tables where the target has no sockets (Emscripten):
//! every call refuses and says why. Compiled on every target, so a change to
//! either table reaches it where desktop CI builds.
use std::ffi::c_void;

use csharp_engine_abi::*;

use crate::{operation_diagnostics::serve, CsharpEngineServicesError};

/// One service's stand-in: its bridge, which holds nothing, and its table.
macro_rules! absent_service {
    (
        $bridge:ident, $table:ident, $code:literal, $reason:literal,
        $($refuses:ident($($argument:ty),*);)*
    ) => {
        pub(crate) struct $bridge;

        impl $bridge {
            pub(crate) fn begin_call(&mut self) {}
        }

        $(
            unsafe extern "C" fn $refuses(
                context: *mut c_void,
                $(_: $argument,)*
                receipt: *mut NativeOperationErrorReceipt,
            ) -> i32 {
                serve(context, &mut (), receipt, |_: &mut $bridge| {
                    Err(CsharpEngineServicesError::new($code, $reason))
                })
            }
        )*

        pub(crate) fn api(bridge: &mut $bridge) -> $table {
            $table {
                context: (bridge as *mut $bridge).cast(),
                $($refuses,)*
            }
        }
    };
}

pub(crate) mod http {
    use super::*;

    absent_service! {
        RuntimeHttpBridge, NativeHttpApi, "CSHARP_HTTP", "this target has no HTTP service",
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
        cancel(NativeHttpTransferHandle);
        destroy_transfer(NativeHttpTransferHandle);
        destroy_library(NativeHttpLibraryHandle);
    }

    impl RuntimeHttpBridge {
        pub(crate) fn new() -> Self {
            Self
        }
    }
}

pub(crate) mod session {
    use super::*;

    absent_service! {
        RuntimeSessionBridge, NativeSessionApi, "CSHARP_SESSION",
        "this target has no Session service",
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
        destroy(NativeSessionHandle);
    }

    impl RuntimeSessionBridge {
        pub(crate) fn new(_persistence_root: Option<std::path::PathBuf>) -> Self {
            Self
        }
    }
}
