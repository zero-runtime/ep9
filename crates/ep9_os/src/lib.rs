//! The system calls of the runtime that std does not have. `ep9_rt` forbids `unsafe`, so each of them
//! is a safe function here.
//!
//! | Module | Contents | System |
//! |---|---|---|
//! | [`random`] | [`random::fill`]: bytes of the random source of the system | getrandom, getentropy, BCryptGenRandom |
//! | [`child`] | [`child::ExitWatch`]: waits for the end of a child and leaves its status; `signal` (unix); [`child::own_session`] | waitid, kill, setsid; WaitForSingleObject |
//!
//! The rules of this crate: unsafe blocks only in the files that rt-guards.mjs OSCRATE names, each with
//! the reason why it is sound; an error is the `std::io::Error` of the system; no function knows about JS.
#![deny(unsafe_code)]

#[allow(unsafe_code)]
pub mod child;
#[allow(unsafe_code)]
pub mod random;
