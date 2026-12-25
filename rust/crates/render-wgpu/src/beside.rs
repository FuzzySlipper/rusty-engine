//! Making several of the renderer's own pipelines at once, each on a thread
//! of its own. A driver that has compiled none of them before (a game's first
//! start, and the first after a new driver) takes up to half a second over
//! one, and a game waits for them before it runs (#12660).

use std::thread::{Scope, ScopedJoinHandle};

/// What `beside` makes.
pub(crate) enum Beside<'scope, T> {
    Coming(ScopedJoinHandle<'scope, T>),
    Made(T),
}

/// `make` on a thread of its own, while this one goes on; here and now in a
/// browser, which has the one.
pub(crate) fn beside<'scope, T: Send + 'scope>(
    scope: &'scope Scope<'scope, '_>,
    make: impl FnOnce() -> T + Send + 'scope,
) -> Beside<'scope, T> {
    if cfg!(target_arch = "wasm32") {
        Beside::Made(make())
    } else {
        Beside::Coming(scope.spawn(make))
    }
}

impl<T> Beside<'_, T> {
    /// What it made, once it has.
    pub fn take(self) -> T {
        match self {
            Self::Coming(thread) => thread
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic)),
            Self::Made(made) => made,
        }
    }
}
