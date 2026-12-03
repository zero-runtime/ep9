#!/usr/bin/env bash
# The HINT-SET run of H37 A1h items 4 and 5 (tools/hint-set/README.md). For each group of the
# table, ep9-typecheck writes the .ep9h table and the stats JSON; then the ep9_frontend example
# hint_set joins the roots and writes the join gate and the SP-HintPrecision tables
# (<work>/hint-set.md and hint-set.json; both also on stdout, for the job log).
# usage: bash scripts/hint-set-run.sh [--drops-only] [--min-product-share <percent>] [--group <id>]...
#        bash scripts/hint-set-run.sh fixture
# Run first: bash scripts/sync-tsrs.sh (it builds ep9-typecheck) and, for the HINT-SET groups,
# bash scripts/sync-hint-set.sh. Work dir: target/hint-set (target/hint-set-fixture).
# - A HINT-SET run checks that each roots.txt (and the vscode tsconfig.json) equals what
#   tools/hint-set/roots.mjs makes from the checkout (needs node), before any count. Before that
#   it checks that each checkout is its pin (fork_attest, scripts/sync-lib.sh) and that the type
#   packages are the ones the last sync extracted (types_stamp, scripts/hint-set-lib.sh), and
#   for hint-typescript that the generated input has its pinned sha256 (hint_ts_gen_check).
#   Then that no node_modules outside the pinned trees is on a module path (hint_nm_check:
#   none untracked in the checkout, none in third_party, the group dir or above; Codex r2
#   finding 1).
# - `fixture` runs tools/hint-set/fixture (an end-to-end test of the tool and of the key map,
#   DL A1H-D4-DEFS fix F1): it fails unless the drops are exactly the planned ones (src/b.ts has a
#   type error; src/c.ts is not in the table) and every core value node of src/a.ts and
#   src/b.ts joins (src/c.ts holds 3). The 3 `this.#v` accesses of src/a.ts have a slot
#   (slot-found 3: a private field has a slot). The R12 form of class-receiver is 5 of 14: the
#   17 member accesses of src/a.ts less `Box.count`, `NS.k` and `Color.Green`.
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$root"
. scripts/sync-lib.sh
. scripts/hint-set-lib.sh
tc=tools/ep9-typecheck/target/release/ep9-typecheck
[ -x "$tc" ] || { echo "hint-set-run: no $tc (run bash scripts/sync-tsrs.sh first)" >&2; exit 1; }
mode=run table=tools/hint-set/groups.txt work=target/hint-set
if [ "${1:-}" = fixture ]; then
  mode=fixture table=tools/hint-set/fixture/groups.txt work=target/hint-set-fixture
  shift
fi
rm -rf "$work"
mkdir -p "$work"
groups=() prev=""
for a in "$@"; do
  [ "$prev" = --group ] && groups+=("$a")
  prev="$a"
done
[ "${#groups[@]}" -gt 0 ] || mapfile -t groups < <(awk '!/^#/ && NF {print $1}' "$table")
for g in "${groups[@]}"; do
  dir="$(dirname "$table")/groups/$g"
  pin="$(awk -v g="$g" '!/^#/ && $1 == g {print $2}' "$table")"
  [ -n "$pin" ] || { echo "hint-set-run: no group $g in $table" >&2; exit 2; }
  if [ "$pin" != - ]; then
    attest="$(fork_attest "$pin")" || {
      echo "hint-set-run: third_party/$pin is not its pin ($attest; run bash scripts/sync-hint-set.sh)" >&2
      exit 1
    }
    types="no type packages"
    if [ -f "$dir/types.txt" ]; then
      have="$(types_stamp "$dir/types.txt" "third_party/hint-types/$g" || true)"
      if [ -z "$have" ] || [ "$have" != "$(cat "third_party/hint-types/$g/.ep9-stamp" 2>/dev/null || true)" ]; then
        echo "hint-set-run: third_party/hint-types/$g is not what types.txt pins (run bash scripts/sync-hint-set.sh)" >&2
        exit 1
      fi
      types="type packages match their stamp"
    fi
    echo "== $g: $attest; $types"
    nm="$(hint_nm_check "$root" "$pin" "$g")" || {
      echo "hint-set-run: a module path of $g leaves the pinned trees (hint_nm_check, scripts/hint-set-lib.sh)" >&2
      exit 1
    }
    echo "== $g: $nm"
    if [ "$pin" = hint-typescript ]; then
      gen_sha="$(hint_ts_gen_check "third_party/$pin")" || exit 1
      echo "== $g: third_party/$pin/$HINT_TS_GEN sha256 $gen_sha (a program input, not a root)"
    fi
    files="$(git -C "third_party/$pin" ls-files)"
    if [ "$(node tools/hint-set/roots.mjs roots "$g" <<< "$files")" != "$(cat "$dir/roots.txt")" ]; then
      echo "hint-set-run: $dir/roots.txt is not the roots of third_party/$pin (tools/hint-set/README.md)" >&2
      exit 1
    fi
    if [ "$g" = vscode-base-editor ] &&
      [ "$(node tools/hint-set/roots.mjs tsconfig "$g" <<< "$files")" != "$(cat "$dir/tsconfig.json")" ]; then
      echo "hint-set-run: $dir/tsconfig.json is not the config of third_party/$pin (tools/hint-set/README.md)" >&2
      exit 1
    fi
    echo "== $g: roots.txt matches third_party/$pin ($(wc -l < "$dir/roots.txt") roots)"
  fi
  echo "== ep9-typecheck $g"
  "$tc" "$dir/tsconfig.json" --out "$work/$g.ep9h" --stats "$work/$g.stats.json"
done
head="$(git rev-parse HEAD 2>/dev/null || echo unknown)"
cargo run --release --locked -p ep9_frontend --example hint_set -- \
  --work "$work" --table "$table" --head "$head" "$@"
[ "$mode" = fixture ] || exit 0

json="$work/hint-set.json"
bad=0
for want in '"product_drops":{"reasons":{"not-in-table":1,"type-errors":1},' \
  '"measure_drops":{"reasons":{"not-in-table":1},' \
  '"roots_not_in_table":["src/c.ts"]' '"no_node_count":[]' '"slot_found":3,' \
  '"r12_dynamic_access":14,"r12_own_class_receiver":5,'; do
  grep -qF "$want" "$json" || { echo "hint-set-run fixture: FAIL: $json has no $want" >&2; bad=1; }
done
vj=0 vn=0
read -r vj vn < <(sed -n 's/.*"value_joined":\([0-9]*\),"value_nodes":\([0-9]*\),.*/\1 \2/p' "$json" | head -n 1) || true
if [ "$((vn - vj))" != 3 ]; then
  echo "hint-set-run fixture: FAIL: value joined $vj of $vn; only the 3 nodes of src/c.ts may miss" >&2
  bad=1
fi
[ "$bad" = 0 ] && echo "hint-set-run fixture: PASS (value joined $vj of $vn)"
exit "$bad"
