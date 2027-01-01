//! The threads for work that would stop the program: the questions of `node:dns`, and the packers of `node:zlib`. At
//! most [`MOST`] for the whole program, as many as those of libuv, and [`SLOW`] more for jobs that only wait. A thread
//! that finds no work for a second ends.
//!
//! ```text
//!  run(job)            ─► given ──────► the free thread of 0..3 where the fewest sit
//!                      ─► jobs ───────► with no free one: the first that is done
//!  run_at(seat, job)   ─► seat 0..3 ──► that thread: the job finds what an earlier one left in its thread-local
//!  sit() ─► a seat     its thread stays until rise(seat)
//!  run_slow(job)       ─► given, slow ► the same with the threads 4..5
//! ```
//!
//! libuv gives at most half of its threads to questions (`UV__WORK_SLOW_IO`), so that a name server with no answer does
//! not stop the packers. A packer with a seat cannot go to another thread, so the questions have threads of their own.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use std::collections::VecDeque;
use std::ops::Range;
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

/// As many as the threads of libuv.
const MOST: usize = 4;

/// The threads for [`run_slow`]: as many as libuv lets wait at a time.
const SLOW: usize = 2;

/// The time that a thread waits for one more job.
const IDLE: Duration = Duration::from_secs(1);

pub(super) type Job = Box<dyn FnOnce() + Send>;

/// The place of one thread.
struct Seat {
    /// The jobs for this thread alone.
    jobs: VecDeque<Job>,
    /// The job for any thread that this one was woken or made for. (In `Pool::jobs` a thread that is just done with
    /// a packer could take it first, and then the packer waits for a long job.)
    given: Option<Job>,
    /// The thread is there.
    is_there: bool,
    /// It waits for a job.
    is_idle: bool,
    /// How many callers of [`sit`] have something in it.
    sitters: usize,
}

impl Seat {
    fn is_at_work(&self) -> bool {
        self.is_there && !self.is_idle
    }
}

struct Pool {
    /// The jobs for any thread of the first [`MOST`].
    jobs: VecDeque<Job>,
    /// The jobs for the threads behind them.
    slow: VecDeque<Job>,
    seats: [Seat; MOST + SLOW],
}

impl Pool {
    /// The jobs that the thread `i` can take beside its own ones.
    fn jobs_for(&mut self, i: usize) -> &mut VecDeque<Job> {
        match i < MOST {
            true => &mut self.jobs,
            false => &mut self.slow,
        }
    }
}

static POOL: Mutex<Pool> = Mutex::new(Pool {
    jobs: VecDeque::new(),
    slow: VecDeque::new(),
    seats: [const {
        Seat {
            jobs: VecDeque::new(),
            given: None,
            is_there: false,
            is_idle: false,
            sitters: 0,
        }
    }; MOST + SLOW],
});
static MORE: [Condvar; MOST + SLOW] = [const { Condvar::new() }; MOST + SLOW];

/// (A job runs with no lock, so a panic of one leaves the pool whole.)
fn lock() -> MutexGuard<'static, Pool> {
    POOL.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Runs `job` on a thread. With no thread to be had it runs here: the answer comes late, but it comes.
pub(super) fn run(job: Job) {
    run_in(0..MOST, job);
}

/// [`run`] for a job that waits for something outside of the program, for seconds if need be.
pub(super) fn run_slow(job: Job) {
    run_in(MOST..MOST + SLOW, job);
}

fn run_in(threads: Range<usize>, job: Job) {
    let mut pool = lock();
    // (first a thread where nobody sits: a long job there makes no packer wait; then one that is there)
    let seats = pool.seats.iter().enumerate();
    let free = seats.filter(|(i, seat)| threads.contains(i) && !seat.is_at_work());
    let best = free.min_by_key(|(_, seat)| (seat.sitters, !seat.is_idle));
    let best = best.map(|(i, seat)| (i, seat.is_idle));
    let Some((i, is_idle)) = best else {
        pool.jobs_for(threads.start).push_back(job);
        return;
    };
    if let Some(seat) = pool.seats.get_mut(i) {
        seat.given = Some(job);
    }
    match is_idle {
        true => wake(pool, i),
        false => start(pool, i),
    }
}

/// Runs `job` on the thread of `seat`, a number of [`sit`], after the jobs that came before it.
pub(super) fn run_at(seat: usize, job: Job) {
    let mut pool = lock();
    let Some(s) = pool.seats.get_mut(seat) else {
        return;
    };
    s.jobs.push_back(job);
    match (s.is_idle, s.is_there) {
        (true, _) => wake(pool, seat),
        (_, false) => start(pool, seat),
        _ => {}
    }
}

/// A thread that stays: the one where the fewest sit. Work counts as 2 of them: it can be a long job.
pub(super) fn sit() -> usize {
    let mut pool = lock();
    let seats = pool.seats.iter_mut().enumerate().take(MOST);
    match seats.min_by_key(|(_, seat)| seat.sitters + 2 * usize::from(seat.is_at_work())) {
        Some((i, seat)) => {
            seat.sitters += 1;
            i
        }
        None => 0,
    }
}

/// Ends one [`sit`], after `last`, which takes away what the caller left in the thread.
pub(super) fn rise(seat: usize, last: Job) {
    if let Some(s) = lock().seats.get_mut(seat) {
        s.sitters = s.sitters.saturating_sub(1);
    }
    run_at(seat, last);
}

/// One idle thread gets the news. (It is not idle any more: the next job goes to another one.)
fn wake(mut pool: MutexGuard<'static, Pool>, i: usize) {
    if let Some(seat) = pool.seats.get_mut(i) {
        seat.is_idle = false;
    }
    drop(pool);
    if let Some(more) = MORE.get(i) {
        more.notify_one();
    }
}

fn start(mut pool: MutexGuard<'static, Pool>, i: usize) {
    if let Some(seat) = pool.seats.get_mut(i) {
        seat.is_there = true;
    }
    drop(pool);
    let made = std::thread::Builder::new()
        .name("ep9-work".to_owned())
        // (the packer of brotli has large tables on its stack)
        .stack_size(2 * 1024 * 1024)
        .spawn(move || work(i));
    if made.is_ok() {
        return;
    }
    // (Threads that are there take the jobs for any thread when they are done.)
    loop {
        let mut pool = lock();
        let Some(seat) = pool.seats.get_mut(i) else {
            return;
        };
        let given = seat.given.take();
        let mut job = seat.jobs.pop_front();
        if let Some(given) = given {
            pool.jobs_for(i).push_back(given);
        }
        if job.is_none()
            && let Some(seat) = pool.seats.get_mut(i)
        {
            seat.is_there = false;
            let mut others = pool.seats.iter().enumerate();
            if others.all(|(k, seat)| !seat.is_there || (k < MOST) != (i < MOST)) {
                job = pool.jobs_for(i).pop_front();
            }
        }
        drop(pool);
        match job {
            Some(job) => job(),
            None => return,
        }
    }
}

fn work(i: usize) {
    let Some(more) = MORE.get(i) else {
        return;
    };
    let mut pool = lock();
    loop {
        let Some(seat) = pool.seats.get_mut(i) else {
            return;
        };
        let own = seat.given.take().or_else(|| seat.jobs.pop_front());
        if let Some(job) = own.or_else(|| pool.jobs_for(i).pop_front()) {
            drop(pool);
            job();
            pool = lock();
            continue;
        }
        let Some(seat) = pool.seats.get_mut(i) else {
            return;
        };
        seat.is_idle = true;
        let (back, waited) = more
            .wait_timeout(pool, IDLE)
            .unwrap_or_else(PoisonError::into_inner);
        pool = back;
        let nothing = pool.jobs_for(i).is_empty();
        let Some(seat) = pool.seats.get_mut(i) else {
            return;
        };
        seat.is_idle = false;
        let nothing = nothing && seat.jobs.is_empty() && seat.given.is_none();
        if waited.timed_out() && nothing && seat.sitters == 0 {
            seat.is_there = false;
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::sync::mpsc::channel;

    use super::*;

    /// The tests that count seats run one after the other.
    static SEATS: Mutex<()> = Mutex::new(());

    #[test]
    fn each_job_runs_and_no_more_than_the_most_threads() {
        let _seats = SEATS.lock().unwrap_or_else(PoisonError::into_inner);
        let (tx, rx) = channel();
        for i in 0..50 {
            let tx = tx.clone();
            run(Box::new(move || tx.send(i).unwrap_or_default()));
        }
        let mut all: Vec<i32> = rx.iter().take(50).collect();
        all.sort_unstable();
        assert_eq!(all, (0..50).collect::<Vec<i32>>());
    }

    /// Jobs that wait do not stop the others: neither those for any thread nor those of a seat.
    #[test]
    fn slow_jobs_leave_the_threads_for_the_others() {
        let _seats = SEATS.lock().unwrap_or_else(PoisonError::into_inner);
        let (tx, rx) = channel();
        let gate = std::sync::Arc::new((Mutex::new(false), Condvar::new()));
        for _ in 0..9 {
            let (gate, tx) = (std::sync::Arc::clone(&gate), tx.clone());
            run_slow(Box::new(move || {
                let open = gate.0.lock().unwrap_or_else(PoisonError::into_inner);
                drop(gate.1.wait_while(open, |open| !*open));
                tx.send(-1).unwrap_or_default();
            }));
        }
        let seats = [sit(), sit(), sit(), sit()];
        for (i, seat) in (0..).zip(seats) {
            let (a, b) = (tx.clone(), tx.clone());
            run(Box::new(move || a.send(i).unwrap_or_default()));
            run_at(seat, Box::new(move || b.send(10 + i).unwrap_or_default()));
        }
        let mut all: Vec<i32> = rx.iter().take(8).collect();
        all.sort_unstable();
        assert_eq!(all, [0, 1, 2, 3, 10, 11, 12, 13]);
        *gate.0.lock().unwrap_or_else(PoisonError::into_inner) = true;
        gate.1.notify_all();
        assert_eq!(rx.iter().take(9).collect::<Vec<i32>>(), [-1; 9]);
        for seat in seats {
            rise(seat, Box::new(|| {}));
        }
    }

    /// A thread that is just done with a packer leaves the next long job to the thread that was woken for it.
    #[test]
    fn a_job_goes_to_the_thread_that_was_free() {
        let _seats = SEATS.lock().unwrap_or_else(PoisonError::into_inner);
        let seat = sit();
        let (tx, rx) = channel();
        let mut same = 0;
        for _ in 0..2000 {
            while lock().seats.iter().any(Seat::is_at_work) {
                std::thread::yield_now();
            }
            let (packer, long) = (tx.clone(), tx.clone());
            let (open, gate) = channel::<()>();
            let mine = move || {
                gate.recv().unwrap_or_default();
                packer.send(std::thread::current().id()).unwrap_or_default();
            };
            run_at(seat, Box::new(mine));
            open.send(()).unwrap_or_default();
            run(Box::new(move || {
                long.send(std::thread::current().id()).unwrap_or_default();
            }));
            same += usize::from(rx.recv() == rx.recv());
        }
        rise(seat, Box::new(|| {}));
        assert_eq!(same, 0);
    }

    /// The jobs of a seat run on one thread, in their order, also after a pause that ends other threads.
    #[test]
    fn a_seat_finds_what_it_left() {
        thread_local! {
            static LEFT: Cell<u32> = const { Cell::new(0) };
        }
        let _seats = SEATS.lock().unwrap_or_else(PoisonError::into_inner);
        // (A thread can be at work here for another test, and that counts as 2 sitters: so 3 for each thread.)
        let seats = [(); 3 * MOST].map(|()| sit());
        assert!((0..MOST).all(|i| seats.contains(&i)));
        let (tx, rx) = channel();
        let add = |seat, n| {
            let tx = tx.clone();
            run_at(
                seat,
                Box::new(move || {
                    LEFT.set(LEFT.get() * 10 + n);
                    tx.send(LEFT.get()).unwrap_or_default();
                }),
            );
        };
        for n in 1..5 {
            add(seats[1], n);
        }
        assert_eq!(rx.iter().take(4).collect::<Vec<u32>>(), [1, 12, 123, 1234]);
        std::thread::sleep(IDLE * 3 / 2);
        add(seats[1], 5);
        assert_eq!(rx.recv(), Ok(12345));
        for seat in seats {
            rise(seat, Box::new(|| LEFT.set(0)));
        }
    }
}
