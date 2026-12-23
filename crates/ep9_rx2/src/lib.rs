//! RX2: machine code for RegExp (docs/plan/04-execution.md section 3; H27).
//!
//! ```text
//! ep9_rx1: pattern -> graph -> bytecode -> decoded steps (Ops) -> the interpreter
//!                                              |
//! ep9_rx2:                                     +-> lower -> Masm (a64 | x64) -> Text
//!                                                    -> Arena (blocks of W^X memory) -> Code
//! Regex::exec_registers_with(.., &Exec { isolate, native }, ..)
//!                                                    -> Code::run, or the interpreter
//! ```
//!
//! | File | What |
//! |---|---|
//! | `lower.rs` | each step as operations of a CPU; the proof or the check of each read |
//! | `masm.rs` | the operations, the register table |
//! | `a64.rs`, `x64.rs` | the two CPUs (x86-64 for System V and Windows) |
//! | `frame.rs` | the record that the code and Rust share |
//! | `arena.rs` | code memory: blocks that are freed and used again |
//! | `enter.rs` | the call of the code, what it asks Rust for, the unwind data: all unsafe code |
//! | `seat.rs` | when a program gets code |
//!
//! Why from the steps and not from the calls of the code generator (`MacroAssembler`), as V8 does:
//! the peephole pass and the decoder of the interpreter turn scan loops into vector loops. From
//! the steps, machine code has them too, needs no second walk over the graph (which recurses), and
//! can give an exec back to the interpreter: both are at the same program.
//!
//! Only `ep9_vm` uses this crate, behind its feature `rx2`.

#![deny(unsafe_code)]
#![warn(missing_docs)]

#[cfg(target_arch = "aarch64")]
mod a64;
mod arena;
#[allow(unsafe_code)]
mod enter;
mod frame;
mod lower;
mod masm;
mod seat;
#[cfg(any(target_arch = "x86_64", test))]
mod x64;

#[cfg(test)]
#[allow(unsafe_code)]
mod pages;
#[cfg(test)]
mod tests;

pub use seat::{Exec, Isolate, Native, Stats};
