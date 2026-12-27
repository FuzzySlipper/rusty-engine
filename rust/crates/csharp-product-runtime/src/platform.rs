//! What the supervisor and the runtime it starts do differently on Unix and
//! Windows: how the runtime inherits the supervisor's listener, how a runtime
//! is kept from terminal Ctrl+C and killed, how the supervisor waits for a
//! connection while no runtime serves, and, on Windows, the private copy a
//! runtime loads its assemblies from and that a game opens before others.

use std::path::{Path, PathBuf};

#[cfg(unix)]
pub(crate) use unix::*;
#[cfg(windows)]
pub(crate) use windows::*;

#[cfg(unix)]
mod unix {
    use std::{
        net::TcpListener,
        os::{
            fd::{AsRawFd, FromRawFd},
            unix::process::CommandExt,
        },
        process::{Child, Command},
    };

    /// The listener a runtime inherits: a file descriptor.
    pub(crate) type RawListener = std::os::fd::RawFd;

    pub(crate) fn shared_listener(listener: &TcpListener) -> Result<RawListener, String> {
        Ok(listener.as_raw_fd())
    }

    /// Terminal Ctrl+C and foreground-group signals reach only the
    /// supervisor; CoreCLR stops through its stdin instead. The runtime
    /// inherits the listener across exec.
    pub(crate) fn runtime_command(command: &mut Command, listener: RawListener) {
        command.process_group(0);
        // SAFETY: only the async-signal-safe fcntl runs between fork and
        // exec. It clears close-on-exec so the runtime inherits the listener.
        unsafe {
            command.pre_exec(move || {
                if libc::fcntl(listener, libc::F_SETFD, 0) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }

    /// Kills the runtime and the process group it leads.
    pub(crate) fn kill_runtime(child: &mut Child) {
        // SAFETY: killpg only sends a signal to that group.
        unsafe {
            libc::killpg(child.id() as libc::pid_t, libc::SIGKILL);
        }
    }

    /// A process may not put itself before others here.
    pub(crate) struct BeforeOthers;

    impl BeforeOthers {
        pub(crate) fn go() -> Self {
            Self
        }

        pub(crate) fn done(self) {}
    }

    pub(crate) fn runtime_ended(_pid: u32) {}

    /// Ends this process at once, without exit handlers: one of them may
    /// unload a graphics driver whose threads still run.
    pub(crate) fn end_process(code: u8) -> ! {
        // SAFETY: only ends the process.
        unsafe { libc::_exit(code.into()) }
    }

    pub(crate) fn wait_readable(listener: &TcpListener, timeout_ms: i32) -> bool {
        let mut poll = libc::pollfd {
            fd: listener.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one valid pollfd for the duration of the call.
        let ready = unsafe { libc::poll(&mut poll, 1, timeout_ms) };
        ready > 0 && poll.revents & libc::POLLIN != 0
    }

    /// Takes sole use of the inherited listener, keeping it from anything
    /// this runtime starts.
    pub(crate) fn take_listener(listener: RawListener) -> Result<TcpListener, String> {
        // SAFETY: fcntl on a descriptor this process owns.
        if unsafe { libc::fcntl(listener, libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
            return Err(format!(
                "PRODUCT_HOST_BIND: could not keep the listener private: {}",
                std::io::Error::last_os_error()
            ));
        }
        // SAFETY: the supervisor bound this listener and hands this process
        // sole use of the descriptor number.
        Ok(unsafe { TcpListener::from_raw_fd(listener) })
    }
}

#[cfg(windows)]
mod windows {
    use std::{
        net::TcpListener,
        os::windows::{
            io::{AsRawSocket, FromRawSocket},
            process::CommandExt,
        },
        process::{Child, Command},
    };

    use windows_sys::Win32::{
        Foundation::{SetHandleInformation, HANDLE, HANDLE_FLAG_INHERIT},
        Networking::WinSock::{WSAPoll, WSAStartup, POLLRDNORM, SOCKET, WSADATA, WSAPOLLFD},
        System::Threading::{
            GetCurrentProcess, GetPriorityClass, SetPriorityClass, TerminateProcess,
            ABOVE_NORMAL_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS, PROCESS_CREATION_FLAGS,
        },
    };

    /// While a game opens, its process goes before others at normal priority.
    /// Raising its threads alone is not enough: NVIDIA's Vulkan driver lowers
    /// the one that makes a device below normal and then works on, and beside
    /// programs that keep every processor busy that took a quarter of a minute.
    /// Processes that it starts are at normal priority.
    pub(crate) struct BeforeOthers {
        class: PROCESS_CREATION_FLAGS,
    }

    impl BeforeOthers {
        /// A process that was started at another priority than normal keeps it.
        pub(crate) fn go() -> Self {
            // SAFETY: the current process's pseudo-handle is always valid and
            // is not closed.
            let class = unsafe { GetPriorityClass(GetCurrentProcess()) };
            if class == NORMAL_PRIORITY_CLASS {
                Self::set(ABOVE_NORMAL_PRIORITY_CLASS);
            }
            Self { class }
        }

        pub(crate) fn done(self) {
            Self::set(self.class);
        }

        fn set(class: PROCESS_CREATION_FLAGS) {
            // SAFETY: as above. A refusal leaves the process as it is.
            unsafe { SetPriorityClass(GetCurrentProcess(), class) };
        }
    }

    /// The listener a runtime inherits: a socket handle.
    pub(crate) type RawListener = std::os::windows::io::RawSocket;

    /// Keeps Ctrl+C in the console from reaching the runtime; it stops
    /// through its stdin instead.
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;

    fn set_inherit(listener: RawListener, inherit: bool) -> Result<(), String> {
        let flags = if inherit { HANDLE_FLAG_INHERIT } else { 0 };
        // SAFETY: changes only the inherit flag of a socket this process owns.
        if unsafe { SetHandleInformation(listener as HANDLE, HANDLE_FLAG_INHERIT, flags) } == 0 {
            return Err(format!(
                "PRODUCT_HOST_BIND: could not set the listener's inheritance: {}",
                std::io::Error::last_os_error()
            ));
        }
        Ok(())
    }

    /// Lets every runtime the supervisor starts inherit the listener.
    pub(crate) fn shared_listener(listener: &TcpListener) -> Result<RawListener, String> {
        let socket = listener.as_raw_socket();
        set_inherit(socket, true)?;
        Ok(socket)
    }

    pub(crate) fn runtime_command(command: &mut Command, _listener: RawListener) {
        command.creation_flags(CREATE_NEW_PROCESS_GROUP);
    }

    /// Kills the runtime. Chromium's helpers for a window end with it.
    pub(crate) fn kill_runtime(child: &mut Child) {
        let _ = child.kill();
    }

    /// Ends this process at once, without unloading its libraries: a graphics
    /// driver among them still has threads.
    pub(crate) fn end_process(code: u8) -> ! {
        // SAFETY: the current process's pseudo-handle is always valid.
        unsafe { TerminateProcess(GetCurrentProcess(), code.into()) };
        std::process::exit(code.into())
    }

    /// Polls rather than switching the socket to non-blocking, which the
    /// runtime's inherited copy would share.
    pub(crate) fn wait_readable(listener: &TcpListener, timeout_ms: i32) -> bool {
        let mut poll = WSAPOLLFD {
            fd: listener.as_raw_socket() as SOCKET,
            events: POLLRDNORM,
            revents: 0,
        };
        // SAFETY: one valid WSAPOLLFD for the duration of the call.
        let ready = unsafe { WSAPoll(&mut poll, 1, timeout_ms) };
        ready > 0 && poll.revents & POLLRDNORM != 0
    }

    /// Takes sole use of the inherited listener, keeping it from anything
    /// this runtime starts.
    pub(crate) fn take_listener(listener: RawListener) -> Result<TcpListener, String> {
        // The standard library starts Winsock when it creates a socket, and
        // this process creates none before it uses the inherited one.
        // SAFETY: WSAStartup only writes the WSADATA it is given.
        let started = unsafe {
            let mut data: WSADATA = std::mem::zeroed();
            WSAStartup(0x0202, &mut data)
        };
        if started != 0 {
            return Err(format!(
                "PRODUCT_HOST_BIND: could not start Winsock: error {started}"
            ));
        }
        set_inherit(listener, false)?;
        // SAFETY: the supervisor bound this listener and hands this process
        // sole use of the socket handle.
        Ok(unsafe { TcpListener::from_raw_socket(listener) })
    }

    /// Removes the private copy an exited runtime loaded from.
    pub(crate) fn runtime_ended(pid: u32) {
        let _ = std::fs::remove_dir_all(super::private_copy_root().join(pid.to_string()));
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
fn private_copy_root() -> PathBuf {
    std::env::temp_dir().join("rusty-product-runtime")
}

/// Windows keeps a loaded assembly's file from being replaced, so a
/// supervised runtime there loads its CoreCLR artifacts from a private copy
/// and `rusty dev` can restage the Product while it runs. Returns the copied
/// directory, which replaces `directory` in the artifact paths. Only this
/// runtime's supervisor removes it, once the runtime has ended.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn private_loader_copy(directory: &Path) -> Result<PathBuf, String> {
    copy_for_runtime(directory, &private_copy_root(), std::process::id())
}

#[cfg_attr(not(windows), allow(dead_code))]
fn copy_for_runtime(directory: &Path, root: &Path, runtime: u32) -> Result<PathBuf, String> {
    let copy = root.join(runtime.to_string());
    copy_directory(directory, &copy).map_err(|error| {
        format!(
            "PRODUCT_HOST_RUNTIME_COPY: could not copy `{}` to `{}`: {error}",
            directory.display(),
            copy.display()
        )
    })?;
    Ok(copy)
}

#[cfg_attr(not(windows), allow(dead_code))]
fn copy_directory(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_directory(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_runtime_copy_leaves_other_runtimes_copies_alone() {
        // #9900 review: each start removed every other runtime's copy,
        // including one copied but not yet loaded, so it failed to start.
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("coreclr");
        std::fs::create_dir_all(source.join("runtimes")).unwrap();
        std::fs::write(source.join("Product.dll"), b"product").unwrap();
        std::fs::write(source.join("runtimes/native.dll"), b"native").unwrap();
        let root = temp.path().join("copies");
        let first = copy_for_runtime(&source, &root, 1).unwrap();
        let second = copy_for_runtime(&source, &root, 2).unwrap();
        for copy in [&first, &second] {
            assert_eq!(std::fs::read(copy.join("Product.dll")).unwrap(), b"product");
            assert_eq!(
                std::fs::read(copy.join("runtimes/native.dll")).unwrap(),
                b"native"
            );
        }
    }
}
