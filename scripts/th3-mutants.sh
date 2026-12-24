#!/usr/bin/env bash
# Mutants of T1 S6 head 3 (the direct call and return of form T code): is there a test that fails
# without each guard, each write and each fact? It changes 1 source file at a time and puts it
# back. Run it at the root of a clean checkout that is not in use.
#
#   bash scripts/th3-mutants.sh [<regex of mutant names>...]
#
# The names start with vm- (entry 23 of ep9_vm), site-, return-, enter- (the text of ep9_baseline)
# and fact- (the layout of ep9_tier).
# 1 line per mutant: MUTANT <name>: killed by <tests> | SURVIVED | NOT APPLIED | NO BUILD
# Last line: "TH3 MUTANTS run=<n> bad=<not killed>". The exit code is 0 when each one was killed.
# The profile is dev-opt (release code with no LTO), so no debug check of the VM helps a test.
set -uo pipefail
cd "$(dirname "$0")/.." || exit 2
only=$(IFS='|'; echo "${*:-.}")
log=$(mktemp) keep=$(mktemp)
run=0 bad=0 base=
profile=(cargo test --locked --profile dev-opt --no-fail-fast)

tests() { # <vm|text> [--no-run]: the tests that must kill a mutant of entry 23 or of the text
  if [ "$1" = vm ]; then
    "${profile[@]}" -p ep9_vm --features jit --lib ${2:-} -- t1_frame call_poll
  else
    "${profile[@]}" -p ep9_baseline -p ep9_tier --lib --test direct --test t1_direct --test t1_ic \
      ${2:-} -- direct the_return_exit the_stub_bytes leave_or_enter calls_between a_throw \
      deep_recursion termination from_a_host construct_returning head_3 the_library forced_tier \
      --skip r1_ --skip gc_stress
  fi
}

mutant() { # <name> <file> <perl substitution over the whole file>
  local name=$1 file=$2 set=text r
  [[ $name =~ $only ]] || return 0
  [[ $name == vm-* ]] && set=vm
  if [[ $base != *$set* ]]; then
    if ! tests $set > "$log" 2>&1; then
      echo "the tests fail with no mutant:"
      tail -60 "$log"
      exit 2
    fi
    base+=" $set"
  fi
  run=$((run + 1))
  cp "$file" "$keep"
  perl -0777 -pi -e "$3" "$file"
  if cmp -s "$file" "$keep"; then
    r='NOT APPLIED'
  elif ! tests $set --no-run > "$log" 2>&1; then
    r='NO BUILD'
    grep -A 6 '^error' "$log" | head -20
  elif tests $set > "$log" 2>&1; then
    r=SURVIVED
  else
    local by
    by=$(grep -oE '^test .* \.\.\. FAILED|signal: [0-9]+, [A-Z]+' "$log" \
      | sed -e 's/^test //' -e 's/ \.\.\. FAILED//' | sort -u | tr '\n' ' ' \
      | sed 's/[[:space:]]*$//')
    if [ -n "$by" ]; then
      r="killed by $by"
    else
      r='RUNNER ERROR'
      tail -20 "$log"
    fi
  fi
  cp "$keep" "$file"
  case $r in killed*) ;; *) bad=$((bad + 1)) ;; esac
  echo "MUTANT $name: $r"
}

# Entry 23: a test of the T0 call path that is left out, then a write that is left out.
V=crates/ep9_vm/src/native.rs
mutant vm-function $V 's/if !object::is_function\(callee\) \{\s*return Err\(CallFrame::NotFunction\);\s*\}//'
mutant vm-kind $V 's/fi\.slot\.kind_byte\(\) == DispatchKind::Interp as u8 && (!fi\.is_class_constructor\(\))/$1/'
mutant vm-class $V 's/(fi\.slot\.kind_byte\(\) == DispatchKind::Interp as u8) && !fi\.is_class_constructor\(\)/$1/'
mutant vm-realm $V 's/if object::function_realm\(callee\) != cx\.realm \{\s*return Err\(CallFrame::Realm\);\s*\}//'
mutant vm-bind $V 's/call::try_bind_this\(fi, (unsafe \{ \*fp\.offset\(slot\) \}), cx\.global_this\)/Some($1)/'
mutant vm-bind-undefined $V 's/call::try_bind_this\(fi, UNDEFINED, cx\.global_this\)/Some(UNDEFINED)/'
mutant vm-poll $V 's/budget <= 0 \|\| (crate::profile::call_window_after_unit\(budget\))/$1/'
mutant vm-window $V 's/(budget <= 0) \|\| crate::profile::call_window_after_unit\(budget\)/$1/'
mutant vm-threshold $V 's/if calls >= cx\.feedback_threshold \{\s*return Err\(CallFrame::Count\);\s*\}//'
mutant vm-limit $V 's/if top\.wrapping_add\(FILL\)\.addr\(\) > cx\.stack_limit\.addr\(\) \{\s*return Err\(CallFrame::Stack\);\s*\}//'
mutant vm-limit-fill $V 's/top\.wrapping_add\(FILL\)\.addr\(\)/top.addr()/'
mutant vm-unit $V 's/cx\.budget = budget;(\s*if let Some\(calls\))/$1/'
mutant vm-count $V 's/fi\.invocations\.set\(calls\);//'
mutant vm-offset $V 's/\*fp\.offset\(slot::BYTECODE_OFFSET\) = \S+\(off as i32\);(\s*let context)/$1/'
mutant vm-registers $V 's/fill_frame_registers\(nfp, top\);//'
mutant vm-receiver $V 's/\*nfp\.offset\(slot::RECEIVER\) = this;//'
mutant vm-missing $V 's/call::fill_missing_args\(base, nfp, argc\);//'
mutant vm-out-fp $V 's/cx\.out_fp = nfp;(\s*if THREADED)/$1/'
mutant vm-out-pc $V 's/cx\.out_pc = fi\.code;(\s*Ok\(layout::CALL_FRAME_T0\))/$1/'
# The sample of the callee at a call poll.
C=crates/ep9_vm/src/interp/slow/call.rs
mutant vm-sample $C 's/crate::tier::sample\(cx\.rt\(\), object::function_info\(callee\), reason\);//'
mutant vm-sample-function $C 's/if object::is_function\(callee\) (\{\s*crate::tier::sample)/if true $1/'

# The call site: the 2 results that are no code, the stores, and what the site word holds.
S=crates/ep9_baseline/src/templates/seam.rs
mutant site-slow $S 's/self\.ops\.jz\(R::Acc, slow\)\?;//'
mutant site-t0 $S 's/self\.ops\.jcc\(Cc::Eq, to_t0\)\?;//'
mutant site-return-pc $S 's/self\.ops\.addr\(R::T0, marker\)/self.ops.addr(R::T0, pad)/'
mutant site-native-word $S 's/self\.ops\.untag_native\(R::T0, l\.native_word_offset\)\?;//'
mutant site-argument $S 's/self\.slot\(-2 - i\)/self.slot(-3 - i)/'
mutant site-fp $S 's/self\.ops\.set_fp\(R::T1\)\?;//'
mutant site-empty-list $S 's/(Opcode::CallProperty \| Opcode::CallAnyReceiver) if insn\.operand\(2\) > 0/$1/'
mutant site-argc $S 's/u8::try_from\(\(insn\.operand\(2\) - from\)\.max\(0\)\)\.ok\(\)\?;//'
mutant site-registers $S 's/u16::try_from\(self\.req\.register_count\)\.ok\(\)\?/self.req.register_count as u16/'
mutant site-slot $S 's/i16::try_from\(slot\)\.ok\(\)\.map\(\|s\| s as u16\)/Some(slot as u16)/'

# The return exit, the way back (DP), and the entry of a callee that entry 22 pushed.
M=crates/ep9_baseline/src/templates/mod.rs
mutant return-last $M 's/if insn\.next_offset\(\) as usize == self\.req\.bytecode\.len\(\) \{/if true {/'
mutant return-marker $M 's/self\.ops\.is_kind\(R::T0, 0, STUB_RESUME, other\)\?;//'
mutant return-fp $M 's/(STUB_RESUME, other\)\?;\s*)self\.ops\.set_fp\(R::T1\)\?;/$1/'
mutant return-construct $M 's/self\.ops\.is_kind\(R::T0, 0, STUB_CONSTRUCT, self\.epilogue\)\?;//'
mutant return-cell $M 's/self\.ops\.is_cell\(R::Acc, l\.values\.not_cell_mask, take\)\?;//'
mutant return-kind $M 's/self\.ops\.kind_outside\(\s*R::Acc,\s*l\.heap\.kind_off,\s*l\.heap\.kind_object,\s*l\.heap\.kind_object_last,\s*take,\s*\)\?;//'
mutant return-kind-upper $M 's/(l\.heap\.kind_object,\s*)l\.heap\.kind_object_last/${1}255/'
mutant return-hole $M 's/self\.ops\.cmp_imm\(R::T2, l\.values\.hole\)\?;\s*self\.ops\.jcc\(Cc::Eq, self\.epilogue\)\?;//'
mutant return-data $M 's/Ok\(self\.data_reg\(\)\?\)/Ok(())/'
mutant enter-stub $M 's/self\.ops\.is_kind\(R::T0, 0, STUB_ENTER, self\.epilogue\)\?;//'
mutant enter-form $M 's/self\.ops\s*\.is_kind\(R::T2, l\.fi_slot_form, l\.slot_form_threaded, self\.epilogue\)\?;//'
mutant enter-fp $M 's/self\.ops\.set_fp\(R::T1\)\?;(\s*self\.ops\s*\.ld\(R::T0, Base::R\(R::T2\), i64::from\(l\.fi_slot_entry\)\))/$1/'
mutant enter-t0 $M 's/(i64::from\(l\.cx_out_fp\)\)\?;\s*)self\.ops\.mov_imm\(R::Acc, l\.values\.undefined\)/$1Ok(())/'

# 1 wrong fact in the library layout.
L=crates/ep9_tier/src/t1.rs
for f in callee receiver argc registers; do
  mutant "fact-$f" $L "s/($f: layout::CALL_FRAME_\\w+)/\$1 + 8/"
done
mutant fact-receiver-bias $L 's/(receiver_bias: layout::CALL_FRAME_RECEIVER_BIAS)/$1 + 1/'
mutant fact-t0 $L 's/(t0: layout::CALL_FRAME_T0)/$1 + 1/'
mutant fact-slot-form $L 's/(fi_slot_form: layout::FI_SLOT_FORM as u32)/$1 + 1/'
mutant fact-form-threaded $L 's/(slot_form_threaded: layout::SLOT_FORM_THREADED)/$1 + 1/'
mutant fact-object-last $L 's/kind_object_last: layout::KIND_OBJECT_LAST/kind_object_last: 255/'
echo "TH3 MUTANTS run=$run bad=$bad"
[ "$bad" = 0 ]
