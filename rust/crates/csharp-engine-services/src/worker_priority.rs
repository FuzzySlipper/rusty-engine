//! The priority of Engine background workers.

/// Lowers the calling thread for good, so what a background worker does leaves
/// the update and the window their processors (#10718, #12573).
///
/// It is for work that goes on as long as the game does (fire, smoke, water) or
/// is only seen (meshes, bodies). What has an end and tells the game something,
/// such as a walking grid, the air that sound goes through or a blast, stays at
/// normal priority: lowered, it may never get done beside other busy programs
/// (#12618).
///
/// Only a thread that a worker started for itself calls it: on Linux it may not
/// be raised again, and a thread it starts is as low, so it starts no pool that
/// others use.
#[cfg(windows)]
pub(crate) fn below_normal() {
    use windows_sys::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
    };
    // SAFETY: the current thread's pseudo-handle is always valid and is not
    // closed. A refusal leaves the thread at normal priority.
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
}

/// See above. Beside a thread at 0, one at 10 gets about a tenth of a
/// processor they share.
#[cfg(target_os = "linux")]
pub(crate) fn below_normal() {
    const NICE: libc::c_int = 10;
    // SAFETY: it takes no pointers. For Linux 0 is the calling thread. A
    // refusal leaves the thread as it is.
    unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, NICE) };
}

#[cfg(not(any(windows, target_os = "linux")))]
pub(crate) fn below_normal() {}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    #[test]
    fn a_worker_is_lowered_and_who_started_it_is_not() {
        let nice = || unsafe { libc::getpriority(libc::PRIO_PROCESS, 0) };
        let before = nice();
        let lowered = std::thread::spawn(move || {
            super::below_normal();
            nice()
        });
        assert_eq!(lowered.join().unwrap(), before.max(10));
        assert_eq!(nice(), before);
    }
}
