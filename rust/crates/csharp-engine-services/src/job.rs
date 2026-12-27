//! Work with an end that a call starts and a later one takes in: on a worker
//! of its own, or in a browser module, which has one thread, in the call that
//! starts it (#12929).

use std::thread::JoinHandle;

/// Whether this module can start a worker.
pub(crate) const WORKERS: bool = cfg!(not(target_os = "emscripten"));

pub(crate) enum Job<T> {
    Worker(JoinHandle<T>),
    Done(T),
}

impl<T: Send + 'static> Job<T> {
    pub(crate) fn start(
        name: &str,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> std::io::Result<Self> {
        Self::start_on(WORKERS, name, work)
    }

    fn start_on(
        workers: bool,
        name: &str,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> std::io::Result<Self> {
        if !workers {
            return Ok(Self::Done(work()));
        }
        let worker = std::thread::Builder::new().name(name.to_owned());
        worker.spawn(work).map(Self::Worker)
    }

    pub(crate) fn is_finished(&self) -> bool {
        match self {
            Self::Worker(worker) => worker.is_finished(),
            Self::Done(_) => true,
        }
    }

    /// What it made, waited for; an error if its worker panicked.
    pub(crate) fn join(self) -> std::thread::Result<T> {
        match self {
            Self::Worker(worker) => worker.join(),
            Self::Done(made) => Ok(made),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Job;

    #[test]
    fn without_workers_the_call_that_starts_a_job_does_it() {
        let here = std::thread::current().id();
        let at = move || std::thread::current().id();
        let done = Job::start_on(false, "job", at).unwrap();
        assert!(done.is_finished());
        assert_eq!(done.join().unwrap(), here);
        let worked = Job::start_on(true, "job", at).unwrap();
        assert_ne!(worked.join().unwrap(), here);
    }
}
