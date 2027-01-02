//! Threads that do the renderer's jobs beside the game: those of
//! [`Workers::add`] in the order they come, and in the time these leave,
//! those of [`Workers::add_spare`], on half of the threads at most. A job
//! may take a second, and what comes to be waited for meanwhile finds the
//! others free.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

pub(crate) type Job = Box<dyn FnOnce() + Send>;

#[derive(Default)]
struct Jobs {
    first: VecDeque<Job>,
    spare: VecDeque<Job>,
    /// How many of the spare ones are being done.
    sparing: usize,
    /// The renderer is gone.
    over: bool,
}

#[derive(Default)]
struct Queue {
    jobs: Mutex<Jobs>,
    more: Condvar,
    /// How many spare jobs are done at once at most.
    most_sparing: usize,
}

impl Queue {
    fn jobs(&self) -> MutexGuard<'_, Jobs> {
        self.jobs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// The next job, once there is one, and whether it is a spare one, or
    /// none when no more come.
    fn next(&self) -> Option<(Job, bool)> {
        let mut jobs = self.jobs();
        while !jobs.over {
            if let Some(job) = jobs.first.pop_front() {
                return Some((job, false));
            }
            if jobs.sparing < self.most_sparing {
                if let Some(job) = jobs.spare.pop_front() {
                    jobs.sparing += 1;
                    return Some((job, true));
                }
            }
            jobs = self
                .more
                .wait(jobs)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
        }
        None
    }
}

pub(crate) struct Workers {
    queue: Arc<Queue>,
    threads: Vec<std::thread::JoinHandle<()>>,
}

impl Workers {
    /// `count` threads, or as many as there are to be had: `None` without any.
    pub fn start(name: &str, count: usize) -> Option<Self> {
        let queue = Arc::new(Queue {
            most_sparing: count.div_ceil(2),
            ..Queue::default()
        });
        let threads: Vec<_> = (0..count)
            .filter_map(|_| {
                let queue = Arc::clone(&queue);
                let work = move || {
                    core_threads::run_without_boosts();
                    while let Some((job, spare)) = queue.next() {
                        // Who waits for its result finds none.
                        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job));
                        if spare {
                            queue.jobs().sparing -= 1;
                        }
                    }
                };
                std::thread::Builder::new()
                    .name(name.to_owned())
                    .spawn(work)
                    .ok()
            })
            .collect();
        (!threads.is_empty()).then_some(Self { queue, threads })
    }

    /// Does `job` once those added before it have begun.
    pub fn add(&self, job: Job) {
        self.queue.jobs().first.push_back(job);
        self.queue.more.notify_one();
    }

    /// Does `jobs` while none of [`Self::add`] is left to begin.
    pub fn add_spare(&self, jobs: impl IntoIterator<Item = Job>) {
        self.queue.jobs().spare.extend(jobs);
        self.queue.more.notify_all();
    }
}

/// A job holds the device, and the last to let go of it unloads the graphics
/// drivers: the threads end with the renderer, not some time after it, when
/// the process may be exiting. What they have not begun is dropped.
impl Drop for Workers {
    fn drop(&mut self) {
        let not_begun = {
            let mut jobs = self.queue.jobs();
            jobs.over = true;
            (
                std::mem::take(&mut jobs.first),
                std::mem::take(&mut jobs.spare),
            )
        };
        self.queue.more.notify_all();
        drop(not_begun);
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    /// A job that panics ends no thread, and one not begun is dropped with the
    /// workers.
    #[test]
    fn spare_jobs_are_begun_after_every_other() {
        let workers = Workers::start("test", 1).expect("a thread");
        let (say, done) = mpsc::channel();
        let (begin, begun) = mpsc::channel::<()>();
        // Holds the one thread until every job is there.
        workers.add(Box::new(move || {
            let _ = begun.recv();
        }));
        let job = |name: &'static str| -> Job {
            let say = say.clone();
            Box::new(move || {
                let _ = say.send(name);
            })
        };
        workers.add_spare([job("spare 1"), job("spare 2")]);
        workers.add(job("first 1"));
        workers.add(Box::new(|| panic!("a job that fails")));
        workers.add(job("first 2"));
        begin.send(()).expect("the thread waits");
        let order: Vec<_> = (0..4).map(|_| done.recv().expect("a job says")).collect();
        assert_eq!(order, ["first 1", "first 2", "spare 1", "spare 2"]);

        let (begin, begun) = mpsc::channel::<()>();
        let (started, starts) = mpsc::channel();
        workers.add(Box::new(move || {
            let _ = started.send(());
            // Until the job that holds the other end is dropped.
            let _ = begun.recv_timeout(std::time::Duration::from_secs(20));
        }));
        starts.recv().expect("it has begun");
        workers.add(Box::new(move || {
            let _ = (begin.send(()), say.send("too late"));
        }));
        drop(workers);
        assert_eq!(done.iter().collect::<Vec<_>>(), Vec::<&str>::new());
    }

    /// The renderer may end while a spare job is done: its thread ends as any.
    #[test]
    fn a_spare_job_may_outlast_the_workers() {
        let mut workers = Workers::start("test", 1).expect("a thread");
        let (begin, begun) = mpsc::channel::<()>();
        let (started, starts) = mpsc::channel();
        workers.add_spare([Box::new(move || {
            let _ = started.send(());
            // Until the job that holds the other end is dropped.
            let _ = begun.recv_timeout(std::time::Duration::from_secs(20));
        }) as Job]);
        starts.recv().expect("it has begun");
        workers.add(Box::new(move || drop(begin)));
        let threads = std::mem::take(&mut workers.threads);
        drop(workers);
        for thread in threads {
            thread.join().expect("the thread ends without a panic");
        }
    }

    /// However many spare jobs there are, one that something waits for finds a
    /// thread.
    #[test]
    fn spare_jobs_leave_threads_to_the_others() {
        let workers = Workers::start("test", 2).expect("two threads");
        let (say, begun) = mpsc::channel();
        let (end, ended) = mpsc::channel::<()>();
        let ended = Arc::new(Mutex::new(ended));
        workers.add_spare([(); 2].map(|()| -> Job {
            let (say, ended) = (say.clone(), Arc::clone(&ended));
            Box::new(move || {
                let _ = say.send("spare");
                let _ = ended.lock().map(|ended| ended.recv());
            })
        }));
        assert_eq!(begun.recv(), Ok("spare"));
        workers.add(Box::new(move || {
            let _ = say.send("first");
        }));
        assert_eq!(begun.recv(), Ok("first"));
        drop(end);
        drop(workers);
    }
}
