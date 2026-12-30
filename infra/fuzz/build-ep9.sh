#!/usr/bin/env bash
# Builds the ep9 that Fuzzilli runs: `ep9 --reprl` with SanitizerCoverage edge guards
# (trace-pc-guard; the callbacks are in crates/ep9_cli/src/reprl.rs), on the stable toolchain of
# rust-toolchain.toml (probe P-SANCOV: `-Cpasses=sancov-module` and `-Cllvm-args` are stable).
#
#   infra/fuzz/build-ep9.sh [--jitless | --tier-stress] [<target triple>]     default: the host triple
#
# Two builds (plan v10 §3.6, MC-w15-13): the default one has ep9_cli's default features but `napi`
# (`jit`; `ep9 --version` line 2 "features jit; preset jit") and goes to target/sancov; --jitless builds
# `-p ep9_cli --no-default-features` (no `jit` feature, H27; "features none; preset jitless")
# and goes to target/sancov-jitless, so the two never share a target dir or a binary path.
# Line 2 may also name `rx1` (RX1 as the RegExp backend, H27): "features jit,rx1; preset jit",
# "features rx1; preset jitless". A third one, --tier-stress (target/sancov-tier-stress), is the default
# one with the ep9_vm feature `tier-stress`: a budget poll each 300 units, and each function that asks for
# T1 code at a sample gets it. Random programs are short, so with the polls of a normal build
# EP9_REPRL_TIER=baseline compiles next to nothing.
#
# The profile is release with debug assertions and overflow checks on (the fuzz build should
# catch what a release build lets pass, Fuzzilli Targets/README.md), thin local LTO off and 16
# codegen units (faster to build; coverage needs no LTO). Every ep9 crate and every crates.io
# dependency is instrumented; std is not (it is not rebuilt). An explicit --target keeps
# RUSTFLAGS off the host artifacts, so build scripts and proc macros (oxc) are not instrumented
# (an instrumented proc macro would need the callbacks inside rustc).
#
# Output dir: target/sancov, target/sancov-jitless or target/sancov-tier-stress (their own, so the
# instrumented build never mixes with the normal one).
# Environment: CARGO_BUILD_CMD (default "build"; "zigbuild" for a cross build with
# cargo-zigbuild, as the x86-sandbox README does). Prints the binary path on the last line.
# Linker: a native aarch64 Linux build links with the rust-lld of the toolchain (the block after
# the RUSTFLAGS line); exit 2 if the toolchain has no rust-lld. No other build changes.
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$root"
# Each build here is without the default features, so without `napi`: the program that the fuzzer runs has no
# code that loads a library (dep-guards.sh check 41 reads each `features=` line).
features=(--no-default-features --features jit) out="$root/target/sancov"
if [ "${1:-}" = --jitless ]; then
  features=(--no-default-features)
  out="$root/target/sancov-jitless"
  shift
elif [ "${1:-}" = --tier-stress ]; then
  features=(--no-default-features --features jit --features ep9_vm/tier-stress)
  out="$root/target/sancov-tier-stress"
  shift
fi
case "${1:-}" in -*) echo "usage: infra/fuzz/build-ep9.sh [--jitless | --tier-stress] [<target triple>]" >&2; exit 2 ;; esac
triple="${1:-$(rustc -vV | sed -n 's/^host: //p')}"
[ -n "$triple" ] || { echo "build-ep9: cannot read the host triple from rustc -vV" >&2; exit 2; }
export RUSTFLAGS="${RUSTFLAGS:-} -Cpasses=sancov-module -Cllvm-args=-sanitizer-coverage-level=3 -Cllvm-args=-sanitizer-coverage-trace-pc-guard"
# aarch64 Linux links with rust-lld (route FUZZ-AARCH64-LINK, DL M15-FUZZ-H-READ; the fzdiag
# forms F0 and F6). With the sancov pass and thin local LTO (16 codegen units), some objects keep
# hidden references to dead local copies (for example std's `<Stderr as Write>::write_all` in
# textwrap), but only in sections that --gc-sections drops. GNU ld (the cc default on aarch64
# Linux) checks every hidden symbol, also in a dropped section, and stops ("hidden symbol ...
# isn't defined"). lld checks only the live sections, so the same objects link. x86_64 Linux
# already links with rust-lld (the rustc default since 1.90), so aarch64 Linux uses the same
# rust-lld of the toolchain (gcc-ld/ld.lld through -fuse-ld=lld -B). Only a native aarch64 Linux
# build gets the 2 link args; every other host and target (x86_64 too) keeps RUSTFLAGS as above.
if [ "$triple" = aarch64-unknown-linux-gnu ] && [ "$(rustc -vV | sed -n 's/^host: //p')" = "$triple" ]; then
  sysroot="$(rustc --print sysroot)" || { echo "build-ep9: rustc --print sysroot failed" >&2; exit 2; }
  gccld="$sysroot/lib/rustlib/$triple/bin/gcc-ld"
  if [ ! -x "$gccld/ld.lld" ] || [ ! -x "$sysroot/lib/rustlib/$triple/bin/rust-lld" ]; then
    echo "build-ep9: no rust-lld in the toolchain ($gccld/ld.lld or ../rust-lld is missing):" \
      "the aarch64 Linux sancov build links only with lld (GNU ld fails; FUZZ-AARCH64-LINK)" >&2
    exit 2
  fi
  case "$gccld" in *[[:space:]]*) echo "build-ep9: the gcc-ld dir has a space ($gccld): RUSTFLAGS cannot hold it" >&2; exit 2 ;; esac
  export RUSTFLAGS="$RUSTFLAGS -Clink-arg=-fuse-ld=lld -Clink-arg=-B$gccld/"
fi
export CARGO_PROFILE_RELEASE_DEBUG_ASSERTIONS=true
export CARGO_PROFILE_RELEASE_OVERFLOW_CHECKS=true
export CARGO_PROFILE_RELEASE_LTO=false
export CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16
cargo "${CARGO_BUILD_CMD:-build}" --release --locked -p ep9_cli --bin ep9 ${features[@]+"${features[@]}"} \
  --target "$triple" --target-dir "$out" >&2
echo "$out/$triple/release/ep9"
