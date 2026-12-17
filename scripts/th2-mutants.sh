#!/usr/bin/env bash
# Mutants of T1 S6 head 2: is there a test that fails without each guard and each fact of the
# inline paths? It changes 1 source file at a time and puts it back. Run it at the root of a
# clean checkout that is not in use.
#
#   bash scripts/th2-mutants.sh [<regex of mutant names>]
#
# 1 line per mutant: MUTANT <name>: killed by <tests> | SURVIVED | NOT APPLIED | NO BUILD
# Last line: "TH2 MUTANTS run=<n> bad=<not killed>". The exit code is 0 when each one was killed.
# The profile is dev-opt (release code with no LTO), so no debug check of the VM helps a test.
set -uo pipefail
cd "$(dirname "$0")/.." || exit 2
only=${1:-.}
log=$(mktemp) keep=$(mktemp)
run=0 bad=0
build=(cargo test --locked --profile dev-opt --no-fail-fast -p ep9_baseline -p ep9_tier --lib
  --test s6 --test t1_ic)
tests=(head_2 the_library later_binding the_site_cap far_cell --skip r1_ --skip gc_stress)

mutant() { # <name> <file> <perl substitution over the whole file>
  local name=$1 file=$2 r
  [[ $name =~ $only ]] || return 0
  run=$((run + 1))
  cp "$file" "$keep"
  perl -0777 -pi -e "$3" "$file"
  if cmp -s "$file" "$keep"; then
    r='NOT APPLIED'
  elif ! "${build[@]}" --no-run > "$log" 2>&1; then
    r='NO BUILD'
    grep -A 6 '^error' "$log" | head -20
  elif timeout 900 "${build[@]}" -- "${tests[@]}" > "$log" 2>&1; then
    r=SURVIVED
  else
    r="killed by $(grep -oE '^test .* \.\.\. FAILED|signal: [0-9]+, [A-Z]+' "$log" \
      | sed -e 's/^test //' -e 's/ \.\.\. FAILED//' | sort -u | tr '\n' ' ')"
  fi
  cp "$keep" "$file"
  case $r in killed*) ;; *) bad=$((bad + 1)) ;; esac
  echo "MUTANT $name: $r"
}

if ! "${build[@]}" -- "${tests[@]}" > "$log" 2>&1; then
  echo "the tests fail with no mutant:"
  tail -60 "$log"
  exit 2
fi

T=crates/ep9_baseline/src/templates
# A guard of a keyed path: the window, the key, the receiver, the 2 bounds, the holes, the store.
E=$T/elements.rs
mutant load-window $E 's/self\.ops\.cmp_imm\(R::T1, h\.window_floor\)\?;\s*self\.ops\.jcc\(Cc::Gt, miss\)\?;//'
mutant load-key $E 's/self\.ops\.is_int32\(R::Acc, v\.int32_tag, miss\)\?;(\s*self\.ops\.ld_slot)/$1/'
mutant array-kind $E 's/self\.ops\.is_kind\(R::T0, h\.kind_off, h\.kind_array, miss\)\?;//'
mutant no-elements $E 's/self\.ops\.cmp_imm\(R::T0, v\.undefined\)\?;\s*self\.ops\.jcc\(Cc::Eq, miss\)\?;//'
mutant capacity $E 's/(h\.elements_capacity\)\)\?;)\s*self\.ops\.cmp\(key, R::T2\)\?;\s*self\.ops\.jcc\(Cc::Hs, miss\)\?;/$1/'
mutant load-hole $E 's/self\.ops\.cmp_imm\(R::T1, v\.hole\)\?;\s*self\.ops\.jcc\(Cc::Eq, miss\)\?;//'
mutant store-shape $E 's/self\.ops\.cmp32\(R::T1, R::T2\)\?;\s*self\.ops\.jcc\(Cc::Ne, miss\)\?;//'
mutant store-key $E 's/self\.ops\.is_int32\(R::T1, v\.int32_tag, miss\)\?;//'
mutant store-value $E 's/self\.ops\.is_int32\(R::Acc, v\.int32_tag, miss\)\?;(\s*self\.ops\.ld_elem)/$1/'
mutant store-hole $E 's/self\.ops\.cmp_imm\(R::T2, v\.hole\)\?;\s*self\.ops\.jcc\(Cc::Eq, miss\)\?;//'
mutant raw-hole $E 's/self\.ops\.cmp_imm\(R::T2, h\.double_hole\)\?;\s*self\.ops\.jcc\(Cc::Eq, miss\)\?;//'
# The hint bits and the receiver of a number pair and of a null test.
N=$T/number.rs
mutant number-bit $N 's/self\.ops\.jz_bit\(R::T1, hint\.trailing_zeros\(\), miss\)\?;//'
mutant nullish-bit $N 's/self\.ops\s*\.jz_bit\(R::T1, n\.nullish_hint\.trailing_zeros\(\), miss\)\?;//'
mutant receiver-bit $N 's/self\.ops\s*\.jz_bit\(R::T1, n\.receiver_hint\.trailing_zeros\(\), miss\)\?;//'
mutant null-cell $N 's/self\.ops\.is_cell\(R::T0, v\.not_cell_mask, miss\)\?;//'
mutant null-kind $N 's/self\.ops\.is_kind\(R::T0, h\.kind_off, h\.kind_object, miss\)\?;//'
# The global load and the hole check.
mutant global-lexical $T/ic.rs 's/self\.ops\.cmp32\(R::T2, R::T0\)\?;\s*self\.ops\.jcc\(Cc::Ne, miss\)\?;//'
mutant global-hole $T/ic.rs 's/self\.ops\.cmp_imm\(R::T0, v\.hole\)\?;\s*self\.ops\.jcc\(Cc::Eq, miss\)\?;//'
mutant hole-check $T/value.rs 's/self\.ops\.cmp_imm\(R::Acc, v\.hole\)\?;\s*return Ok\(self\.ops\.jcc\(Cc::Eq, miss\)\?\);/return Ok(());/'
# The site cap and the reach of the data register for 1 kind of site.
M=$T/mod.rs
mutant sites-number $N 's/Some\(cell\) if self\.take_site\(Some\(cell\)\)/Some(cell) if self.take_site(Some(cell)) || true/'
mutant sites-keyed $M 's/if self\.take_site\(word\) \{/if self.take_site(word) || word.is_some() {/'
mutant sites-global $M 's/(if self\.take_site\(Self::ic_words\(insn\)\?\.map\(\|\(_, value\)\| value\)\)) \{/$1 || insn.opcode == Opcode::LdaGlobal {/'
# 1 wrong fact in the library layout: a path that always misses, or (window-high) a record that
# T1 leaves out.
L=crates/ep9_tier/src/t1.rs
for f in context array elements elements_double object; do
  mutant "library-kind-$f" $L "s/(kind_$f: layout::KIND_\\w+)/\$1 + 1/"
done
mutant library-global $L 's/(global_handler: layout::IC_HANDLER_GLOBAL as u32)/$1 + 1/'
mutant library-window-high $L 's/(window_floor: layout::PROFILE_WINDOW_FLOOR as u64)/$1 + 1/'
mutant library-window-zero $L 's/window_floor: layout::PROFILE_WINDOW_FLOOR as u64/window_floor: 0/'
for f in binary compare nullish receiver; do
  mutant "library-hint-$f" $L "s/${f}_hint: layout::\\w+/${f}_hint: 1 << 30/"
done
# An arm64 NaN has the bits of the 1 NaN Value already, so only x86-64 shows this one. The NaN
# exit of `f_to_raw` has no mutant: its value comes out of a box, so it is the 1 NaN already.
if [ "$(uname -m)" = x86_64 ]; then
  X=crates/ep9_baseline/src/ops/x64.rs
  mutant box-nan $X 's/self\.jcc_raw\(Cond::P, nan\)\?;//'
fi
echo "TH2 MUTANTS run=$run bad=$bad"
[ "$bad" = 0 ]
