#!/usr/bin/env bash
# Mutants of T1 S6 heads 2 and 3b (the names h3b-*): is there a test that fails without each guard and each fact of the
# inline paths? It changes 1 source file at a time and puts it back. Run it at the root of a
# clean checkout that is not in use.
#
#   bash scripts/th2-mutants.sh [<regex of mutant names>]
#
# 1 line per mutant: MUTANT <name>: killed by <tests> | SURVIVED | NOT APPLIED | NO BUILD
# With a regex, the messages of the failed tests come before the line.
# Last line: "TH2 MUTANTS run=<n> bad=<not killed>". The exit code is 0 when each one was killed.
# The profile is dev-opt (release code with no LTO), so no debug check of the VM helps a test.
set -uo pipefail
cd "$(dirname "$0")/.." || exit 2
only=${1:-.}
log=$(mktemp) keep=$(mktemp)
run=0 bad=0
build=(cargo test --locked --profile dev-opt --no-fail-fast -p ep9_baseline -p ep9_tier --lib
  --test s6 --test t1_ic)
tests=(head_2 head_3b the_inline_load the_library later_binding the_site_cap far_cell --skip r1_ --skip gc_stress)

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
  [ "$only" = . ] || grep -A 3 'panicked at' "$log" | head -40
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
# ---- head 3b ----
# The named store: the object, the handler, the 3 value classes against the field kinds, the
# value that is no cell, the barrier. No mutant for 3 tests whose other state T0 never makes, so no
# script shows them: the value word of a live key is an int32 or a cell (the handler test of the
# store, and of the lengths; a cell has no field kind in its low 5 bits), and an object with an
# out-of-line field has its field store.
S=$T/store.rs
mutant h3b-store-object $S 's/self\.ops\.is_cell\(R::T0, v\.not_cell_mask, miss\)\?;//'
mutant h3b-store-slots $S 's/self\.ops\.jz_bit\(R::T1, 0, slots\)\?;//'
mutant h3b-store-kind $S 's/self\.ops\.kind_in\(R::T1, R::T2, miss\)\?;//'
mutant h3b-store-int32-class $S 's/self\.ops\.is_int32\(R::Acc, v\.int32_tag, value\)\?;//'
mutant h3b-store-number-class $S 's/self\.ops\s*\.is_no_number\(R::Acc, l\.number\.double_offset, kind\)\?;//'
mutant h3b-store-int32-in-heap $S 's/&\[s\.int32, s\.number\]/&[s.int32, s.number, s.heap]/'
mutant h3b-store-double-in-int32 $S 's/self\.kinds\(&\[s\.number\]\)/self.kinds(&[s.number, s.int32])/'
mutant h3b-store-double-in-heap $S 's/self\.kinds\(&\[s\.number\]\)/self.kinds(&[s.number, s.heap])/'
mutant h3b-store-cell-in-number $S 's/self\.kinds\(&\[s\.heap\]\)/self.kinds(&[s.heap, s.number])/'
mutant h3b-store-cell-in-int32 $S 's/self\.kinds\(&\[s\.heap\]\)/self.kinds(&[s.heap, s.int32])/'
mutant h3b-store-out-of-line $S 's/set \| 0b11 << k/set | 1 << k/'
mutant h3b-store-no-cell $S 's/self\.ops\.is_cell\(R::Acc, l\.values\.not_cell_mask, kind\)\?;//'
mutant h3b-store-barrier $S 's/if !self\.req\.tests\.drop_barrier/if false/'
# 2 to 4 shapes: the key of the first case, the hole, the case cell, the cases.
P=$T/poly.rs
mutant h3b-site-key $P 's/self\.ops\.jcc\(Cc::Ne, label\)\?;/let _ = Cc::Ne;/'
mutant h3b-poly-hole $P 's/self\.ops\.jcc\(Cc::Ne, miss\)\?;//'
mutant h3b-poly-cell $P 's/self\.ops\.is_cell\(R::T1, v\.not_cell_mask, miss\)\?;//'
mutant h3b-poly-count $P 's/(R::T2, )poly, miss/$1crate::ops::PolyFacts { count: 3, ..poly }, miss/'
# The lengths and the string receivers.
mutant h3b-string-receiver $T/ic.rs 's/self\.ops\.is_string\(R::T0, h\.kind_off, n\.kind_last, miss\)\?;(\s*self\.ops\.jmp\(go\))/$1/'
mutant h3b-string-length $T/ic.rs 's/self\.ops\.is_string\(R::T0, h\.kind_off, n\.kind_last, miss\)\?;(\s*self\.ops\s*\.ld_len)/$1/'
mutant h3b-length-array $T/ic.rs 's/(n\.array\)\?;)\s*self\.ops\.jcc\(Cc::Ne, miss\)\?;/$1/'
# The bound of a context slot. No bytecode has an index past it; a wrong length fact shows it.
mutant h3b-context-bound $T/value.rs 's/self\.ops\.cmp32_imm\(R::T1, i as u32 \+ 1\)\?;\s*self\.ops\.jcc\(Cc::Lo, miss\)\?;//'
# The shared tail: its offset and its throw.
mutant h3b-tail-offset $T/tail.rs 's/self\.ops\.set_off\(off\)\?;/self.ops.set_off(0)?;/'
mutant h3b-tail-throw $T/tail.rs 's/self\.ops\.jnz\(R::Acc, state\)\?;/self.ops.jmp(state)?;/'
# The short op forms: the kind in a handler test.
if [ "$(uname -m)" = x86_64 ]; then
  mutant h3b-op-kind crates/ep9_baseline/src/ops/x64.rs 's/low\(f\.kind_mask\)/low(0)/'
else
  mutant h3b-op-kind crates/ep9_baseline/src/ops/a64.rs 's/off, tag \| mask, S0/off, tag, S0/'
fi
# 1 wrong fact in the library layout. (The kinds 14 and 15: no field handler of a site has them.)
for f in INT32 NUMBER HEAP; do
  mutant "h3b-library-store-$f" $L "s/layout::SMI_FIELD_${f}_IN_OBJECT as u32/15/"
done
mutant h3b-library-heap-word $L 's/heap_word: layout::CX_HEAP as u32/heap_word: layout::CX_TABLE as u32/'
mutant h3b-library-gc-state $L 's/(gc_state: layout::GC_STATE_BYTE)/$1 + 1/'
mutant h3b-library-poly $L 's/count: layout::POLY_COUNT/count: 1/'
for f in array string; do
  mutant "h3b-library-length-$f" $L "s/($f: layout::SMI_\\w+_LENGTH as u32)/\$1 + 4/"
done
# The site cap that needs more than the code space on x86-64.
mutant h3b-library-site-cap $L 's/IC_SITES_MAX: u32 = 256/IC_SITES_MAX: u32 = 1024/'
mutant h3b-library-string-kind $L 's/kind_last: layout::KIND_STRING_LAST/kind_last: 0/'

# An arm64 NaN has the bits of the 1 NaN Value already, so only x86-64 shows this one. The NaN
# exit of `f_to_raw` has no mutant: its value comes out of a box, so it is the 1 NaN already.
if [ "$(uname -m)" = x86_64 ]; then
  X=crates/ep9_baseline/src/ops/x64.rs
  mutant box-nan $X 's/self\.jcc_raw\(Cond::P, nan\)\?;//'
fi
echo "TH2 MUTANTS run=$run bad=$bad"
[ "$bad" = 0 ]
