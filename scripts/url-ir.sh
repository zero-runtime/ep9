#!/usr/bin/env bash
# ep9 code (route URL-PARSE-SPEED, the dev loop): instructions (Ir) and heap blocks per entry of
# ep9_url::parse against ada C++ 4.1.1 on one Linux host, with the method of the speed read
# (tools/url-ref/speed.mjs counts; tools/url-ref/README.md "The speed read"). Counts only: no
# time is taken and no bar is read here; the bar is read by the timed job of a prereg row. A VM
# job script: the orchestrator VM queue runs it as "bash scripts/url-ir.sh ..." after
# "bash scripts/sync-ada-url.sh" and "bash scripts/sync-bench.sh bench-url-dataset", and, as every
# cargo command of the root workspace, "bash scripts/sync-{regress,icu4x,oxc}.sh" (3 scripts).
#
#   bash scripts/url-ir.sh [--sets ds1,ds2,ds3,ds4] [--dhat-sets ds2,ds4] [--top N] [--no-dhat]
#                          [--report-only]
#
#   needs   Linux, valgrind, node, cc, c++, cargo, git, awk, sort; third_party/ada-url,
#           third_party/bench-url-dataset and the root [patch.crates-io] checkouts regress, icu4x
#           and oxc at their pins (fork_attest of scripts/sync-lib.sh)
#   build   ada_ref: tools/url-ref/ada_ref.c on ada's C API, against third_party/ada-url
#           (ada 4.1.1), with the flags of the speed read plus -g, in target/url-ir/ada; kept
#           while the ada commit, the sha256 of ada_ref.c and the flags are the same.
#           urlbench: cargo build --release --example urlbench --target-dir target/url-ir/url
#           (the root [profile.release]: fat LTO, 1 codegen unit)
#   sets    urlbench sets -> target/url-ir/sets (ds1-ds4); the chosen sets -> target/url-ir/sel
#   counts  node tools/url-ref/speed.mjs counts, sides ep9_url and ada-4.1.1: cachegrind
#           --cache-sim=no at 100,000 parses on --sets; DHAT at 20,000 parses on the sets of
#           --dhat-sets that are in --sets (default ds2,ds4); --jobs = CARGO_BUILD_JOBS, else
#           the cpu count. Per entry = (count at 2a passes - count at a passes) / (a x entries)
#   print   per set: Ir per entry of ep9_url and ada-4.1.1, the ratio, the Ir aim of the route
#           and "ok" (ratio at most the aim) or "above"; heap blocks per entry of both sides and,
#           for ds4, "met" when ep9_url's are at most ada-4.1.1's; the outputs check (both sides
#           parse the same entries to hrefs of the same bytes); with --top N, per set the N
#           ep9_url functions with the most Ir per entry (the same delta, per function, from the
#           2 cachegrind files)
#   last    URL-IR DONE rc=<n>   (0 all printed; 1 a part missing; 2 refused)
#
# The Ir aims (route URL-PARSE-SPEED): 0.97 / (time ratio / Ir ratio of the same cell in the
# 12-14 read of row URL-SPEED-READ), at most 0.97: x86_64 ds3 0.91 and ds4 0.96, aarch64 ds1
# 0.96, every other cell 0.97. An aim is a guide for the loop, not a bar and not a gate.
#
# --report-only prints from the files of an earlier run (no build, no count). The work dir is
# target/url-ir, or URL_IR_DIR when set. Output: stdout only (the queue log is what an agent
# reads); the files stay in the work dir until the next run.
set -uo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SETS_ARG=ds1,ds2,ds3,ds4
DHAT_ARG=ds2,ds4
TOP=0
DHAT=1
REPORT_ONLY=0
IR_PARSES=100000
DHAT_PARSES=20000
ADA411_COMMIT=75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 # ada-url tag v4.1.1 = third_party/ada-url.commit
ADA_FLAGS="-O3 -DNDEBUG -g"

done_rc() {
  echo "URL-IR DONE rc=$1"
  exit "$1"
}
refuse() {
  echo "REFUSED: $*"
  done_rc 2
}
RC=0
fail() {
  echo "FAILED: $*"
  RC=1
}

while [ $# -gt 0 ]; do
  case "$1" in
    --sets) [ $# -ge 2 ] || refuse "--sets needs a value"; SETS_ARG=$2; shift 2 ;;
    --sets=*) SETS_ARG=${1#--sets=}; shift ;;
    --dhat-sets) [ $# -ge 2 ] || refuse "--dhat-sets needs a value"; DHAT_ARG=$2; shift 2 ;;
    --dhat-sets=*) DHAT_ARG=${1#--dhat-sets=}; shift ;;
    --top) [ $# -ge 2 ] || refuse "--top needs a value"; TOP=$2; shift 2 ;;
    --top=*) TOP=${1#--top=}; shift ;;
    --no-dhat) DHAT=0; shift ;;
    --report-only) REPORT_ONLY=1; shift ;;
    *) refuse "unknown argument $1 (usage: bash scripts/url-ir.sh [--sets LIST] [--dhat-sets LIST] [--top N] [--no-dhat] [--report-only])" ;;
  esac
done
case "$TOP" in '' | *[!0-9]*) refuse "--top wants a whole number, got $TOP" ;; esac
split_sets() { # LIST -> one known set id per line (order kept, no repeats)
  local s seen=" "
  for s in ${1//,/ }; do
    case "$s" in ds1 | ds2 | ds3 | ds4) ;; *) return 1 ;; esac
    case "$seen" in *" $s "*) continue ;; esac
    seen="$seen$s "
    echo "$s"
  done
}
SETS=$(split_sets "$SETS_ARG") || refuse "--sets: each set is one of ds1 ds2 ds3 ds4 (got $SETS_ARG)"
[ -n "$SETS" ] || refuse "--sets is empty"
DSETS=$(split_sets "$DHAT_ARG") || refuse "--dhat-sets: each set is one of ds1 ds2 ds3 ds4 (got $DHAT_ARG)"
[ "$DHAT" = 1 ] || DSETS=""
DSETS=$(for s in $DSETS; do echo "$SETS" | grep -qx "$s" && echo "$s"; done)

# A clean build environment, as the speed job: no outside flags and no EP9_* (EP9_SIMD would force
# a SIMD body; the loop wants the body that a plain run picks). CARGO_BUILD_JOBS stays: the queue
# sets it per lane, and it does not change the code (1 codegen unit).
JOBS=${CARGO_BUILD_JOBS:-$(getconf _NPROCESSORS_ONLN 2> /dev/null || echo 1)}
case "$JOBS" in '' | *[!0-9]*) JOBS=1 ;; esac
for v in $(compgen -e); do
  case "$v" in
    RUSTFLAGS | RUSTDOCFLAGS | CARGO_ENCODED_RUSTFLAGS | CARGO_TARGET_* | CARGO_PROFILE_* | CARGO_INCREMENTAL | \
      RUSTC | RUSTC_WRAPPER | RUSTC_WORKSPACE_WRAPPER | RUSTUP_TOOLCHAIN | RUSTC_BOOTSTRAP | CFLAGS | CXXFLAGS | \
      CPPFLAGS | LDFLAGS | EP9_* | NODE_OPTIONS)
      unset "$v"
      ;;
  esac
done
export CARGO_TERM_COLOR=never LC_ALL=C

D=${URL_IR_DIR:-$root/target/url-ir}
ADA_DIR=$D/ada
ADA_REF=$ADA_DIR/ada_ref
URLBENCH=$D/url/release/examples/urlbench
ALL=$D/sets
SEL=$D/sel
W=$D/work
ARCH=$(uname -m)
HEAD_SHA=$(git -C "$root" rev-parse HEAD 2> /dev/null || echo unknown)
DIRTY=$(git -C "$root" status --porcelain --untracked-files=no 2> /dev/null | wc -l | tr -d ' ')
echo "URL-IR: head $HEAD_SHA ($([ "$DIRTY" = 0 ] && echo "clean" || echo "$DIRTY tracked files changed")), $ARCH, $(date -u +%Y-%m-%dT%H:%M:%SZ)"
list() { if [ -n "$1" ]; then printf '%s\n' "$1" | paste -s -d , -; else echo none; fi; }
echo "  sets $(list "$SETS"); DHAT sets $(list "$DSETS"); top $TOP; jobs $JOBS; work dir $D"

# ---- preflight, build, sets, counts (skipped by --report-only) ----
if [ "$REPORT_ONLY" = 0 ]; then
  [ "$(uname -s)" = Linux ] || refuse "valgrind runs on the Linux VMs (this host: $(uname -s)); use --report-only to print an earlier run"
  for t in valgrind node cc c++ cargo git awk sort sha256sum; do
    command -v "$t" > /dev/null || refuse "missing tool: $t"
  done
  [ "$(tr -d '[:space:]' < "$root/third_party/ada-url.commit")" = "$ADA411_COMMIT" ] || refuse "third_party/ada-url.commit is not $ADA411_COMMIT (ada 4.1.1)"
  # ep9_url is a root member, so cargo loads the root workspace with the 3 patched forks.
  fa=$(bash -c '. "$1/scripts/sync-lib.sh"; root=$1; fork_attest ada-url bench-url-dataset regress icu4x oxc' bash "$root" 2> /dev/null || true)
  [ "$fa" = "ada-url=pinned bench-url-dataset=pinned regress=pinned icu4x=pinned oxc=pinned" ] ||
    refuse "fork_attest: $fa (first run bash scripts/sync-ada-url.sh, bash scripts/sync-bench.sh bench-url-dataset, bash scripts/sync-regress.sh, bash scripts/sync-icu4x.sh and bash scripts/sync-oxc.sh)"
  got=$(sed -n 's/^#define ADA_VERSION "\(.*\)"/\1/p' "$root/third_party/ada-url/include/ada/ada_version.h")
  [ "$got" = 4.1.1 ] || refuse "ada_version.h of third_party/ada-url says $got, not 4.1.1"
  echo "  $(valgrind --version 2> /dev/null); $(cd "$root" && rustc -V 2> /dev/null); $(c++ --version 2> /dev/null | head -1); node $(node --version 2> /dev/null)"
  mkdir -p "$D" "$ADA_DIR"

  # ada_ref against ada 4.1.1 (the flags of the speed read plus -g; ada's code is the same with -g).
  STAMP="$ADA411_COMMIT $(sha256sum "$root/tools/url-ref/ada_ref.c" | awk '{ print $1 }') $ADA_FLAGS $(c++ --version 2> /dev/null | head -1)"
  if [ -x "$ADA_REF" ] && [ "$(cat "$ADA_DIR/stamp" 2> /dev/null)" = "$STAMP" ]; then
    echo "  ada_ref: kept (same ada commit, ada_ref.c and flags)"
  else
    rm -f "$ADA_DIR/stamp" "$ADA_REF"
    # shellcheck disable=SC2086 # ADA_FLAGS is a list of words
    if (cd "$ADA_DIR" && c++ -std=c++20 $ADA_FLAGS -DADA_INCLUDE_URL_PATTERN=0 -I "$root/third_party/ada-url/include" \
      -c "$root/third_party/ada-url/src/ada.cpp" -o ada.o &&
      cc -std=c11 $ADA_FLAGS -Wall -Wextra -I "$root/third_party/ada-url/include" -c "$root/tools/url-ref/ada_ref.c" -o ada_ref.o &&
      c++ ada.o ada_ref.o -o ada_ref) > "$ADA_DIR/build.log" 2>&1; then
      echo "$STAMP" > "$ADA_DIR/stamp"
      echo "  ada_ref: built"
    else
      tail -20 "$ADA_DIR/build.log"
      refuse "the ada_ref build failed ($ADA_DIR/build.log)"
    fi
  fi

  if ! cargo build --manifest-path "$root/crates/ep9_url/Cargo.toml" --locked --release --example urlbench \
    --target-dir "$D/url" > "$D/build-urlbench.log" 2>&1; then
    tail -20 "$D/build-urlbench.log"
    refuse "the urlbench build failed ($D/build-urlbench.log)"
  fi
  echo "  urlbench: built; $("$URLBENCH" --simd-report 2>&1 | head -1)"

  rm -rf "$ALL" "$SEL" "$W"
  "$URLBENCH" sets --ada "$root/third_party/ada-url" --dataset "$root/third_party/bench-url-dataset" --out "$ALL" \
    > "$D/sets.log" 2>&1 || {
    tail -20 "$D/sets.log"
    refuse "urlbench sets failed ($D/sets.log)"
  }
  # The chosen sets: a sets.tsv with their lines only (speed.mjs counts runs every line of it).
  mkdir -p "$SEL" "$W"
  {
    head -1 "$ALL/sets.tsv"
    for s in $SETS; do awk -F '\t' -v s="$s" 'BEGIN { OFS = "\t" } $1 == s { $2 = "../sets/" $2; print }' "$ALL/sets.tsv"; done
  } > "$SEL/sets.tsv"
  DSEL=$D/sel-dhat
  rm -rf "$DSEL"
  if [ -n "$DSETS" ]; then
    mkdir -p "$DSEL"
    {
      head -1 "$ALL/sets.tsv"
      for s in $DSETS; do awk -F '\t' -v s="$s" 'BEGIN { OFS = "\t" } $1 == s { $2 = "../sets/" $2; print }' "$ALL/sets.tsv"; done
    } > "$DSEL/sets.tsv"
  fi

  if ! node "$root/tools/url-ref/speed.mjs" counts --tool cachegrind --valgrind valgrind --sets "$SEL" --ep9 "$URLBENCH" \
    --ada "ada-4.1.1=$ADA_REF" --parses "$IR_PARSES" --jobs "$JOBS" --work "$W/cg" --out "$W/ir.json" 2> "$W/cachegrind.log"; then
    tail -5 "$W/cachegrind.log"
    fail "speed.mjs counts --tool cachegrind ($W/cachegrind.log)"
  fi
  if [ -n "$DSETS" ]; then
    if ! node "$root/tools/url-ref/speed.mjs" counts --tool dhat --valgrind valgrind --sets "$DSEL" --ep9 "$URLBENCH" \
      --ada "ada-4.1.1=$ADA_REF" --parses "$DHAT_PARSES" --jobs "$JOBS" --work "$W/dhat" --out "$W/dhat.json" 2> "$W/dhat.log"; then
      tail -5 "$W/dhat.log"
      fail "speed.mjs counts --tool dhat ($W/dhat.log)"
    fi
  fi
fi

# ---- print ----
[ -f "$W/ir.json" ] || { fail "no Ir counts ($W/ir.json)"; done_rc "$RC"; }
[ -z "$DSETS" ] || [ -f "$W/dhat.json" ] || fail "no DHAT counts ($W/dhat.json)"
node - "$W/ir.json" "$W/dhat.json" "$ARCH" << 'JS' || RC=1
const fs = require("fs");
const [irFile, dhatFile, arch] = process.argv.slice(2);
// The Ir aims of route URL-PARSE-SPEED (header).
const AIMS = { x86_64: { ds3: 0.91, ds4: 0.96 }, aarch64: { ds1: 0.96 } };
const aim = (set) => (AIMS[arch] ?? {})[set] ?? 0.97;
const ir = JSON.parse(fs.readFileSync(irFile, "utf8")).rows;
const dhat = fs.existsSync(dhatFile) ? JSON.parse(fs.readFileSync(dhatFile, "utf8")).rows : [];
const row = (rows, set, side) => rows.find((r) => r.set === set && r.side === side);
const f = (x, d) => (x == null ? "-" : x.toFixed(d));
const pad = (s, n) => String(s).padStart(n);
let bad = 0;
console.log("");
console.log(`Ir per entry (cachegrind --cache-sim=no; (Ir at 2a passes - Ir at a passes) / (a x entries)), ${arch}`);
console.log("  set   ep9_url  ada-4.1.1   ratio    aim  word   outputs (ok/hrefbytes)");
for (const set of [...new Set(ir.map((r) => r.set))]) {
  const e = row(ir, set, "ep9_url");
  const a = row(ir, set, "ada-4.1.1");
  if (!e || !a) { console.log(`FAILED: ${set}: a side has no Ir count`); bad = 1; continue; }
  const ratio = e.ir_per_entry / a.ir_per_entry;
  const same = e.ok === a.ok && e.hrefbytes === a.hrefbytes;
  const outs = same ? `equal ${e.ok}/${e.hrefbytes}` : `DIFFER ep9_url ${e.ok}/${e.hrefbytes}, ada-4.1.1 ${a.ok}/${a.hrefbytes}`;
  console.log(`  ${set}  ${pad(f(e.ir_per_entry, 1), 8)}  ${pad(f(a.ir_per_entry, 1), 9)}  ${f(ratio, 4)}  ${f(aim(set), 2)}  ${ratio <= aim(set) ? "ok   " : "above"}  ${outs}`);
}
if (dhat.length) {
  console.log("");
  console.log("heap blocks per entry (DHAT; the same delta; each side's count holds 1 result object per entry)");
  console.log("  set  ep9_url  ada-4.1.1   ep9_url B  ada-4.1.1 B  word");
  for (const set of [...new Set(dhat.map((r) => r.set))]) {
    const e = row(dhat, set, "ep9_url");
    const a = row(dhat, set, "ada-4.1.1");
    if (!e || !a) { console.log(`FAILED: ${set}: a side has no DHAT count`); bad = 1; continue; }
    const word = set === "ds4" ? (e.blocks_per_entry <= a.blocks_per_entry ? "met (ep9_url at most ada-4.1.1)" : "not met (ep9_url above ada-4.1.1)") : "";
    console.log(`  ${set}  ${pad(f(e.blocks_per_entry, 4), 7)}  ${pad(f(a.blocks_per_entry, 4), 9)}  ${pad(f(e.bytes_per_entry, 1), 10)}  ${pad(f(a.bytes_per_entry, 1), 11)}  ${word}`);
  }
}
const differ = ir.filter((r) => r.side === "ep9_url").filter((e) => {
  const a = row(ir, e.set, "ada-4.1.1");
  return a && (e.ok !== a.ok || e.hrefbytes !== a.hrefbytes);
});
if (differ.length) {
  console.log(`FAILED: the outputs differ on ${differ.map((r) => r.set).join(", ")}: the 2 sides do not do the same work there`);
  bad = 1;
}
process.exit(bad);
JS

# The top N ep9_url functions per set: Ir per entry of each function (cachegrind fn= records,
# summed over their files and lines), (2a file - a file) / (a x entries), and its share of the
# ep9_url total.
if [ "$TOP" -gt 0 ]; then
  for s in $SETS; do
    urls=$(awk -F '\t' -v s="$s" '$1 == s { print $3 }' "$D/sets/sets.tsv" 2> /dev/null)
    case "$urls" in '' | *[!0-9]*) fail "no entry count for $s in $D/sets/sets.tsv"; continue ;; esac
    a=$(((IR_PARSES + urls - 1) / urls))
    [ "$a" -ge 1 ] || a=1
    fa="$W/cg/cachegrind-$s-ep9_url-$a.out"
    fb="$W/cg/cachegrind-$s-ep9_url-$((2 * a)).out"
    if [ ! -f "$fa" ] || [ ! -f "$fb" ]; then
      fail "no cachegrind files for $s ep9_url ($fa, $fb)"
      continue
    fi
    echo ""
    echo "top $TOP ep9_url functions, $s: Ir per entry ((2a - a) / ($a x $urls)), share of the ep9_url total"
    awk -v n="$((a * urls))" '
      FNR == 1 { file++ }
      /^fn=/ { fn = substr($0, 4); next }
      /^summary:/ { if (file == 1) ta = $2; else tb = $2; next }
      /^[0-9]/ { if (file == 1) A[fn] += $2; else B[fn] += $2; seen[fn] = 1; next }
      END {
        t = (tb - ta) / n
        for (k in seen) {
          d = (B[k] - A[k]) / n
          printf "%.6f\t%9.1f  %5.1f%%  %s\n", d, d, (t != 0 ? 100 * d / t : 0), k
        }
        printf "%.6f\t%9.1f  100.0%%  (total)\n", 1e18, t
      }' "$fa" "$fb" | sort -t "$(printf '\t')" -k1,1gr | head -n "$((TOP + 1))" | cut -f 2- | sed 's/^/  /'
  done
fi
done_rc "$RC"
