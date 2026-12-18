#!/usr/bin/env bash
# Prints the machine code of 1 function of the release `ep9`, to count its instructions.
#
#   bash scripts/fn-asm.sh <regex of demangled names>
#
# It needs the llvm-tools of the toolchain, or an `objdump` on the PATH.
set -euo pipefail
cd "$(dirname "$0")/.."
name=${1:?a regex of demangled names}
cargo build --release --locked -p ep9_cli --target-dir target
bin="$(rustc --print sysroot)/lib/rustlib/$(rustc -vV | sed -n 's/^host: //p')/bin/llvm-objdump"
[ -x "$bin" ] || bin=objdump
"$bin" -d --demangle --no-show-raw-insn target/release/ep9 \
  | awk -v name="$name" '/^[0-9a-f]+ </ { on = $0 ~ name } on'
