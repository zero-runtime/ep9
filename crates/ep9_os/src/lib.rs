//! The system calls that `ep9_rt` needs and std does not have.
//!
//! ```text
//!  ep9_rt (forbids unsafe code)
//!    └─ ep9_os: safe functions ─► files/unix.rs     libc         (Linux, macOS)
//!                              ─► files/windows.rs  windows-sys
//! ```
//!
//! The rules of this crate: unsafe blocks only in the files of one system family, each with the reason
//! why it is sound; an error is the `std::io::Error` of the system (the caller gives it node's name); no
//! function knows about JS. The behaviour is that of libuv, as node 24.22.1 has it.
#![deny(unsafe_code)]

pub mod files;
