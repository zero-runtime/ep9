//! OS layer: VA reserve incl. the code range (H7), MAP_JIT and W^X under `jit`, stack bounds,
//! signals and SEH, spill trampolines, and unwind registration for JIT code and loaded units.
//!
//! Built so far (M0 weeks 2-3: SP-VA, SP-GC, SP-JIT-mem):
//!
//! | Module | Contents | Backends | Feature |
//! |---|---|---|---|
//! | [`va`] | [`Reservation`] (reserve, commit, decommit, release), [`Cage`] = one heap cage below 2^47, [`CodeRange::process`] = the one code range of the process (128 MiB below 2^47; `MAP_JIT` on macOS arm64 with `jit`, plain on a host without per-thread `MAP_JIT` W^X) handing out [`CodeChunk`]s; [`advise_huge_room`], [`has_huge_pages`], [`own_resident_bytes`] | mmap / VirtualAlloc | always |
//! | [`stack`] | [`current_thread_stack_bounds`], [`stack_pointer`] | pthread / GetCurrentThreadStackLimits | always |
//! | [`time`] | [`time::now_epoch_ns`] (the wall clock), [`time::local_offset_ms`] (LocalTZA for Date, §21.4.1.25), [`time::set_time_zone`] (a change of `TZ`) | SystemTime; localtime_r / `_localtime64_s` | always |
//! | [`simd_codec`] | safe AVX2, SSSE3, SSE2 and NEON codecs (`is_ascii`, `is_utf8`, UTF-8 <-> UTF-16, Base64, Hex) for `ep9_rt` | AVX2, SSSE3, SSE2, NEON; portable Rust | always |
//! | [`spill`] | spill trampolines for AAPCS64, SysV x86-64 and Win64; [`with_spilled_registers`]; [`load_word`] | naked functions | always |
//! | [`stack_clear`] | [`clear_dead_stack`]: zeroes the dead stack below the caller, for the conservative scan (H10) | naked functions | always |
//! | `jit` | `CodeMemory` in a code-range chunk (`CodeChunk::commit`) with W^X: MAP_JIT, mprotect, dual mapping; icache flush | MAP_JIT / mprotect / memfd / VirtualProtect | `jit` |
//! | `unwind` | `.eh_frame` and Win64 UNWIND_INFO encoders; registration; native stack walk | libgcc / libunwind / RtlAddGrowableFunctionTable | `unwind` (`jit` implies it) |
//! | [`shared_mem`] | shared-memory access outside the Rust model: per width 1, 2, 4, 8 a racy load and store, SeqCst load, store, exchange, compare-exchange and fetch ops, and a racy copy (TypedArray TA-4, V13-D8) | `asm!` on aarch64 and x86-64; Rust atomics under `cfg(miri)` | always |
//! | [`waiters`] | the process waiter list of `Atomics.wait`, `waitAsync` and `notify`, keyed by (block serial, byte index), and the per-isolate [`waiters::Agent`] (inbox, `[[CanBlock]]`) | `Mutex`, `Condvar` | always |
//! | [`unit_text`] | [`unit_text::UnitText`]: unit text in a code-range chunk, written once, then RX (A2, M7-P4); with `jit` or a `MAP_JIT` range through a `jit` write window, else commit RW, copy, icache flush, protect RX; or a linked text in place ([`unit_text::UnitText::linked`]) | mprotect / VirtualProtect | always |
//! | [`linked`] | static registration of a linked `.o` unit (H35 S1, H35-Q3; M8-P3): [`linked::LinkedUnit`], the record the `ep9_unit` writer emits; [`linked::register`]; [`linked::linked_text`] | the static linker | always |
//! | [`perf`] | profiler records of generated code for Linux `perf` (H24-Q2, H38 I2b): the perf map (`perf-<pid>.map`) and the jitdump file (`jit-<pid>.dump`, with its marker map on Linux) writers, and a jitdump reader; the caller picks the switch and the names | `std::fs`; `clock_gettime`, `mmap` | always |
//! | [`copy`] | [`copy::copy_bytes`]: a copy that does not meet the slow `rep movsb` of AMD processors | a loop of 16-byte stores on Linux x86-64; else `memcpy` | always |
//! | [`cpu`] | [`cpu::few_far_branches`]: how the processor predicts a branch into another 4 GiB window | `sysctl` on macOS arm64 | always |
//! | [`child`] | the start of a child process, its end and its status, for `node:child_process` of `ep9_rt` | `clone`, `execve`, `waitid`; `std::process` on macOS; `CreateProcessW` | always |
//! | [`digest`] | the block functions of SHA-1 and SHA-512 for `node:crypto`: [`digest::sha1_blocks`], [`digest::sha512_blocks`] | SHA-NI, FEAT_SHA1, FEAT_SHA512; portable Rust | always |
//! | [`argon2`] | Argon2d / Argon2i / Argon2id (RFC 9106) and BLAKE2b for `node:crypto`: [`argon2::Argon2`], [`argon2::Params`] | AVX-512, AVX2, SSE2/SSSE3, NEON, WASM128; portable Rust | always |
//! | [`prefetch`] | [`prefetch::prefetch_line`]: a hint to load a cache line soon | PREFETCHT0 / PRFM | always |
//! | `open_files` | [`raise_open_file_limit`]: the soft limit of open files up to the hard one, as node at its start | `getrlimit`, `setrlimit`; nothing on Windows | always |
//! | [`signal`] | [`signal::kill`], [`signal::abort`] and the names of the signals, for `process.kill`, `process.abort` and `os.constants` of `ep9_rt`; [`signal::watch()`], for the listeners of `process`: a handler only while somebody watches, or while a terminal in raw mode has to get its mode back before the end | `kill`, `tgkill`, `pthread_kill`, `sigaction`; `TerminateProcess`, `SetConsoleCtrlHandler` | always |
//! | `hand_over` | [`hand_over()`]: another program in place of this process, for `ep9 check` | `execv`; a child in a job object on Windows | always |
//!
//! Unit tests build `jit` and `unwind` without the features, so `cargo test --workspace` runs
//! their tests.
//!
//! Not built yet: SEH.

pub mod argon2;
pub mod child;
pub mod copy;
pub mod cpu;
pub mod digest;
mod hand_over;
#[cfg(any(feature = "jit", test))]
pub mod jit;
pub mod linked;
mod open_files;
pub mod perf;
pub mod prefetch;
pub mod shared_mem;
pub mod signal;
pub mod simd;
pub mod simd_codec;
pub mod spill;
pub mod stack;
pub mod stack_clear;
mod sys;
pub mod time;
pub mod unit_text;
#[cfg(any(feature = "unwind", test))]
pub mod unwind;
pub mod va;
pub mod waiters;

pub use hand_over::hand_over;
pub use open_files::raise_open_file_limit;
pub use spill::{
    SpillAbi, SpilledRegisters, load_word, with_spilled_registers, with_spilled_registers_abi,
};
pub use stack::{StackBounds, current_thread_stack_bounds, stack_pointer};
pub use stack_clear::{STACK_CLEAR_BYTES, clear_dead_stack};
pub use va::{
    Cage, CageConfig, CageError, CodeChunk, CodeRange, CodeRangeConfig, Reservation,
    advise_huge_room, allocation_granularity, has_huge_pages, own_resident_bytes, page_size,
};
