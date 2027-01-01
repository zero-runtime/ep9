//! The places of the job queue (`JobQueue`): a ring of jobs, as `VecDeque`.
//!
//! PUSH-IN-LINE. Each step that makes a job pushes it, from many places of the code, and the compiler makes
//! `VecDeque::push_back` a call at some of them. Which ones changes with any change of the code around. Here a push is
//! always in line and writes the job in its place. It saves 0.7% of the instructions of a loop of `then` and 0.5% of
//! doxbee-promise (linux-arm64).
//!
//! ```text
//!   places   [ d ][ e ][   ][   ][ a ][ b ][ c ]        len = 5
//!                                  `- head
//! ```

use super::Job;

pub(super) struct Ring {
    /// A list with no element: its room is the places.
    places: Vec<Job>,
    /// The place of the first job, below the number of places (0 with none).
    head: usize,
    /// So many places from `head` on, round the end, hold a job. At most the number of places.
    len: usize,
}

impl Ring {
    pub const fn new() -> Ring {
        Ring {
            places: Vec::new(),
            head: 0,
            len: 0,
        }
    }

    #[inline(always)]
    pub fn len(&self) -> usize {
        self.len
    }

    #[inline(always)]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The number of places.
    #[inline(always)]
    pub fn capacity(&self) -> usize {
        self.places.capacity()
    }

    /// The number of the place of job `i`, below the number of places if `i` is.
    #[inline(always)]
    fn place(&self, i: usize) -> usize {
        let at = self.head + i;
        if at < self.capacity() {
            at
        } else {
            at - self.capacity()
        }
    }

    /// Job `i` from the first one.
    #[inline(always)]
    pub fn get(&self, i: usize) -> Option<&Job> {
        if i >= self.len {
            return None;
        }
        // SAFETY: `i` is below `len`, so the place lies in the room and holds a job.
        Some(unsafe { &*self.places.as_ptr().add(self.place(i)) })
    }

    /// Adds `j` at the end. Panics if there is no free place.
    #[inline(always)]
    pub fn push(&mut self, j: Job) {
        assert!(self.len < self.capacity(), "a free place");
        let at = self.place(self.len);
        // SAFETY: `len` is below the number of places, so `at` is too.
        unsafe { self.places.as_mut_ptr().add(at).write(j) };
        self.len += 1;
    }

    /// Takes the first job.
    #[inline(always)]
    pub fn pop(&mut self) -> Option<Job> {
        if self.len == 0 {
            return None;
        }
        // (`head` as it is: the load waits for no test of the end of the room)
        // SAFETY: `head` is below the number of places, and its place holds a job.
        let j = unsafe { *self.places.as_ptr().add(self.head) };
        self.head = self.place(1);
        self.len -= 1;
        Some(j)
    }

    /// The jobs from job `first` on, in order, in the two parts that the end of the room makes.
    pub fn rest_mut(&mut self, first: usize) -> [&mut [Job]; 2] {
        let n = self.len.saturating_sub(first);
        if n == 0 {
            return [&mut [], &mut []];
        }
        let at = self.place(first);
        let before = n.min(self.capacity() - at);
        let start = self.places.as_mut_ptr();
        // SAFETY: the jobs `first..len` are in the places `at..at + before` and `0..n - before`. These lie in the room, hold
        // jobs, and have no place in common: together they are at most `len` places from `head` on, round the end.
        unsafe {
            [
                core::slice::from_raw_parts_mut(start.add(at), before),
                core::slice::from_raw_parts_mut(start, n - before),
            ]
        }
    }

    /// The number of the first job that no GC visited ([`Job::seen`]): all jobs before it were visited.
    pub fn first_new(&self) -> usize {
        let (mut from, mut to) = (0, self.len);
        while from < to {
            let i = from + (to - from) / 2;
            if self.get(i).is_some_and(|j| j.seen) {
                from = i + 1;
            } else {
                to = i;
            }
        }
        from
    }

    /// Changes the places of the jobs `i` and `k`, both below `len`.
    pub fn swap(&mut self, i: usize, k: usize) {
        assert!(i < self.len && k < self.len, "two jobs");
        let (i, k) = (self.place(i), self.place(k));
        let start = self.places.as_mut_ptr();
        // SAFETY: both places lie in the room and hold jobs.
        unsafe { core::ptr::swap(start.add(i), start.add(k)) };
    }

    pub fn clear(&mut self) {
        (self.head, self.len) = (0, 0);
    }

    /// Adds `more` places to a ring that is full.
    pub fn grow(&mut self, more: usize) {
        assert!(self.len == self.capacity(), "a full ring");
        let old = self.len;
        // SAFETY: each place holds a job, so the list may have them all as elements while its room moves.
        unsafe { self.places.set_len(old) };
        self.places.reserve_exact(more);
        // (no element again: a job needs no drop)
        self.places.clear();
        let (new, start) = (self.capacity(), self.places.as_mut_ptr());
        // The part before `head` goes behind the other one, or that one to the end of the room.
        let last = old - self.head;
        // SAFETY: the jobs are in the places `0..old`, and `new` is at least `old`. The first copy writes the places
        // `old..old + head`, which lie in the room; the second one the last `last` places of it.
        unsafe {
            if self.head <= new - old {
                core::ptr::copy_nonoverlapping(start, start.add(old), self.head);
            } else {
                core::ptr::copy(start.add(self.head), start.add(new - last), last);
                self.head = new - last;
            }
        }
    }

    /// Gives the room of an empty ring back but for `keep` places.
    pub fn shrink(&mut self, keep: usize) {
        assert!(self.is_empty(), "an empty ring");
        self.head = 0;
        self.places.shrink_to(keep);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use super::super::{JobKind, UNDEFINED};
    use super::*;

    fn job(n: u64) -> Job {
        Job {
            kind: JobKind::Settle,
            reject: n % 3 == 0,
            own: n % 5 == 0,
            seen: false,
            a: n,
            b: UNDEFINED,
            c: n * 7,
        }
    }

    /// The same steps on a ring and on a `VecDeque`: the same jobs in the same order after each one, with every place of
    /// the first job at each growth, by less than the ring has and by more.
    #[test]
    fn a_ring_is_a_queue() {
        let same = |r: &mut Ring, q: &VecDeque<Job>| {
            assert_eq!((r.len(), r.is_empty()), (q.len(), q.is_empty()));
            let text = |j: &Job| format!("{j:?}");
            let expected: Vec<String> = q.iter().map(text).collect();
            let got: Vec<String> = (0..r.len()).map(|i| text(r.get(i).unwrap())).collect();
            assert_eq!(got, expected);
            assert!(r.get(r.len()).is_none());
            for first in [0, 1, r.len() / 2, r.len(), r.len() + 1] {
                let parts = r.rest_mut(first);
                let got: Vec<String> = parts.iter().flat_map(|p| p.iter()).map(text).collect();
                assert_eq!(got, expected.get(first..).unwrap_or(&[]));
            }
        };
        for (first, turn) in (0..9).flat_map(|f| (0..9).map(move |t| (f, t))) {
            let (mut r, mut q, mut n) = (Ring::new(), VecDeque::new(), 1);
            for more in [8 + first, 1, 3, 40] {
                r.grow(more);
                let places = r.capacity();
                while r.len() < places {
                    r.push(job(n));
                    q.push_back(job(n));
                    n += 1;
                }
                // The first job moves on by `turn` places.
                for _ in 0..turn.min(places) {
                    let (a, b) = (r.pop().unwrap(), q.pop_front().unwrap());
                    assert_eq!((a.a, a.c, a.reject, a.own), (b.a, b.c, b.reject, b.own));
                    r.push(job(n));
                    q.push_back(job(n));
                    n += 1;
                }
                same(&mut r, &q);
                r.swap(1, places - 1);
                q.swap(1, places - 1);
                same(&mut r, &q);
                for seen in [0, 1, places / 2, places] {
                    let all = r.rest_mut(0).into_iter().flatten();
                    all.enumerate().for_each(|(i, j)| j.seen = i < seen);
                    assert_eq!(r.first_new(), seen);
                }
                r.rest_mut(0)
                    .into_iter()
                    .flatten()
                    .for_each(|j| j.seen = false);
            }
            while let Some(j) = r.pop() {
                assert_eq!(j.a, q.pop_front().unwrap().a);
            }
            assert!(q.is_empty());
            r.shrink(4);
            assert_eq!((r.len(), r.capacity()), (0, 4));
            r.push(job(n));
            q.push_back(job(n));
            same(&mut r, &q);
            r.clear();
            assert!(r.is_empty() && r.pop().is_none());
        }
    }

    #[test]
    #[should_panic(expected = "a free place")]
    fn a_full_ring_takes_no_job() {
        let mut r = Ring::new();
        r.grow(1);
        r.push(job(1));
        r.push(job(2));
    }
}
