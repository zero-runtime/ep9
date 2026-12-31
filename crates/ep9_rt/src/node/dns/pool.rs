//! The threads that ask the name service: at most [`MOST`] for the whole program, because each question can take
//! many seconds. A thread that finds no question for a second ends.

use std::collections::VecDeque;
use std::sync::{Condvar, Mutex, PoisonError};
use std::time::Duration;

/// As many as the threads of libuv.
const MOST: usize = 4;

/// The time that a thread waits for one more question.
const IDLE: Duration = Duration::from_secs(1);

type Job = Box<dyn FnOnce() + Send>;

struct Pool {
    jobs: VecDeque<Job>,
    threads: usize,
    /// The threads that wait for a job.
    idle: usize,
}

static POOL: Mutex<Pool> = Mutex::new(Pool {
    jobs: VecDeque::new(),
    threads: 0,
    idle: 0,
});
static MORE: Condvar = Condvar::new();

/// Runs `job` on a thread. With no thread to be had it runs here: the answer comes late, but it comes.
pub(super) fn run(job: Job) {
    let mut pool = POOL.lock().unwrap_or_else(PoisonError::into_inner);
    pool.jobs.push_back(job);
    if pool.idle >= pool.jobs.len() || pool.threads == MOST {
        drop(pool);
        MORE.notify_one();
        return;
    }
    pool.threads += 1;
    drop(pool);
    let made = std::thread::Builder::new()
        .name("ep9-dns".to_owned())
        .stack_size(1024 * 1024)
        .spawn(work);
    if made.is_err() {
        let mut pool = POOL.lock().unwrap_or_else(PoisonError::into_inner);
        pool.threads -= 1;
        // (another thread takes it when it is done)
        if pool.threads == 0 {
            let job = pool.jobs.pop_front();
            drop(pool);
            if let Some(job) = job {
                job();
            }
        }
    }
}

fn work() {
    let mut pool = POOL.lock().unwrap_or_else(PoisonError::into_inner);
    loop {
        if let Some(job) = pool.jobs.pop_front() {
            drop(pool);
            job();
            pool = POOL.lock().unwrap_or_else(PoisonError::into_inner);
            continue;
        }
        pool.idle += 1;
        let (back, waited) = MORE
            .wait_timeout(pool, IDLE)
            .unwrap_or_else(PoisonError::into_inner);
        pool = back;
        pool.idle -= 1;
        if waited.timed_out() && pool.jobs.is_empty() {
            pool.threads -= 1;
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::channel;

    use super::*;

    #[test]
    fn each_job_runs_and_no_more_than_the_most_threads() {
        let (tx, rx) = channel();
        for i in 0..50 {
            let tx = tx.clone();
            run(Box::new(move || tx.send(i).unwrap_or_default()));
        }
        let mut all: Vec<i32> = rx.iter().take(50).collect();
        all.sort_unstable();
        assert_eq!(all, (0..50).collect::<Vec<i32>>());
        assert!(POOL.lock().unwrap_or_else(PoisonError::into_inner).threads <= MOST);
    }
}
