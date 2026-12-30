# ep9_os

The system calls that `ep9_rt` needs and std does not have, as safe functions. The crate doc (`src/lib.rs`)
has the rules for unsafe code.

```sh
cargo test --locked -p ep9_os
bash scripts/miri.sh --only os             # the tests that ask the system for nothing
```

## A new system call: no new name of the C library on Linux

**Each new name that the program takes from the C library costs about 650 instructions at every start**, also
of a program that never makes the call: the loader of the system looks up all names before `main` (linux-arm64,
measured 2026-12-25). 20 names cost 13,000 instructions, 0.46% of `ep9 -e 0`.

So on Linux a call goes through `libc::syscall` with its number, which is one name for all of them
(`sys` in `src/files/linux.rs`). A name that std already takes (`open`, `read`, `fstat`, ..) costs nothing more.
To see what a change adds, compare the two lists of names:

```sh
nm -D --undefined-only target/release/ep9 | awk '{print $NF}' | sort
```

macOS has no stable numbers for its calls, and Windows binds the names of a system file in another way: both
use the names.
