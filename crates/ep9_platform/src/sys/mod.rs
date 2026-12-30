//! OS primitives. Each backend gives the same small set of functions:
//!
//! | Function | unix | Windows |
//! |---|---|---|
//! | `page_size` | `sysconf(_SC_PAGESIZE)` | `GetSystemInfo().dwPageSize` |
//! | `granularity` | page size | `dwAllocationGranularity` (64 KiB) |
//! | `reserve` | `mmap(PROT_NONE)` | `VirtualAlloc(MEM_RESERVE, PAGE_NOACCESS)` |
//! | `reserve_counted` | the same with no `MAP_NORESERVE` | the same |
//! | `release` | `munmap` | `VirtualFree(MEM_RELEASE)` |
//! | `commit` | `mprotect(RW)` | `VirtualAlloc(MEM_COMMIT, PAGE_READWRITE)` |
//! | `decommit` | `mmap(MAP_FIXED, PROT_NONE)` | `VirtualFree(MEM_DECOMMIT)` |
//! | `decommit_counted` | the same with no `MAP_NORESERVE` | the same |
//! | `discard` | Linux: `madvise(MADV_DONTNEED)`; else an error | an error |
//! | `discard_lazy`, `reuse` | macOS: `madvise(MADV_FREE_REUSABLE)`, `madvise(MADV_FREE_REUSE)`; else an error, nothing | an error, nothing |
//! | `protect_rx` (unit text, M7-P4) | `mprotect(RX)` | `VirtualProtect(PAGE_EXECUTE_READ)` |
//! | `protect_rx_bti` (unit text with landing pads, M8-P2) | Linux/Android arm64: `mprotect(RX \| PROT_BTI)`, plain RX on `EINVAL`; else `protect_rx` | `protect_rx` |
//! | `flush_icache` (unit text, M7-P4) | `sys_icache_invalidate`; arm64 `DC CVAU` + `IC IVAU`; x86-64 none | `FlushInstructionCache` |
//! | `stack_bounds` | `pthread_get_stackaddr_np` / `pthread_getattr_np` | `GetCurrentThreadStackLimits` |
//! | `raise_open_files` | `getrlimit`, `setrlimit(RLIMIT_NOFILE)` | none |

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub(crate) use unix::*;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub(crate) use windows::*;

#[cfg(not(any(unix, windows)))]
compile_error!("ep9_platform supports unix and Windows only");
