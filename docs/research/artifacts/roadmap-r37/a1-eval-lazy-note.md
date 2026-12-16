# A1 EVAL-LAZY prototype: the H04 design note

Lane L1 of R37 section 5.6. The prototype sits behind a runtime switch, `--lazy-eval off|on|force`
(the `ep9` CLI and the test262 runner), **off by default**. It does not merge on its own: the A1 PR
(a class E read) carries the H04 rows below. This note changes no ADR file.

## What the prototype does

```
eval(text) / Function(...)                    switch: off (default) | on | force
   |
   |  off  : today's path; no lazy hooks are set
   |  on   : eval texts in mode Auto; Function() stays eager
   |  force: eval texts and Function() bodies in mode Force (tests only)
   v
front end (one worker job, every early error first, as today)
   codegen of function 0 only
   Auto and function 0 holds a call op (H-CALL) -> the eager unit E, lazy = false
   else -> unit U: function 0 (= E's), E's scope table, one stub per other function
           (stub = the function's meta, body "LdaUndefined; Throw")
   |
   v
VM: load U; every stub's slot kind = LAZY (0xFE, VM-private)
   first call of a closure of U (every call path tests the slot kind, LAZY goes cold)
   resolve (a GC point): E through the eval cache with today's eager key (or the eager
   hook), loaded once per U; scope tables equal; the closure's meta equal in U and E;
   re-point the closure at E's function; run it. A failure is kept and thrown at every call.
```

Always eager, in every mode: realm scripts, modules, `$262.evalScript`, `Cx::evaluate_script`, a
text that holds U+FDD0, a unit with one function, `embed_source = false`.

## The H04 rows

| H04 item | in the prototype | at the A1 merge (G8 cap row first) |
|---|---|---|
| Q1 the lazy dispatch state | slot kind byte 0xFE (`LAZY`), VM-private, not a `DispatchKind` value, never in an AOT unit (H35 values untouched); the cold call path compiles. Difference from the Q1 text "one slot write": the stub info keeps LAZY; each closure is re-pointed once (one INFO word write per closure) | fill (0 / +1) |
| Q2 same bytes lazy vs eager | holds by construction: every function that runs comes from E, which is the eager compile of the same inputs; U's f0 and scope table equal E's (tests A1/A2) | fill or none |
| Q4 context flags for re-parse | not used: the whole text is compiled again with the stored `EvalContext` | none |
| Rules row "every function of a unit has bytecode" | unchanged: stubs carry a verifiable body; the verifier is not touched | none |
| Rules row "every call path checks the slot kind first" | holds: LAZY != Interp sends every path cold (the call sites below) | none |
| Front-end memory kept (the extra cell of eval-lazy-order.md) | 0 bytes: no arena cache; the extra memory is U (smaller than E) and, after a call, U + E | the per-function compile with an arena cache (plan 01 section 8, L1) is the full A1 |

## The call sites (slot kind and `is_bytecode` reads)

| site | what it does with LAZY |
|---|---|
| `interp/slow/call.rs` call and construct | resolve inside the `!runs_bytecode` branch (a GC point like `count_call`; before the receiver of a construct) |
| `call.rs` `call_bytecode` | LAZY -> `call_lazy_from_rust`: f, this, new.target and the arguments copied to the scanned scratch area, resolve, call with the copies |
| `call.rs` `construct_function_object` | not changed: its LAZY callee reaches `call_bytecode` (above), whose copy holds the receiver too |
| `call.rs` `run_resumed` | `debug_assert` not LAZY (a generator object exists only after its function ran) |
| `ops.rs` call fast forms, `callee_runs_here`, `construct_ic.rs`, `forward_target`, `hot_stub` | LAZY is not Interp: the cold path |
| `native.rs`, `tier.rs` | read only the kinds of functions that ran |
| `error.rs`, `instance_ic.rs`, `natives.rs` | read `is_bytecode` (a flag a stub has too) of running frames or of closures |

## Differences from the plan

- `LoadedUnit` also gets `lazy_twin` (E's unit points at U's), and the private-name walks
  (`resolve_private`, `private_environment`) compare units with `same_code`: E's functions run in
  contexts that U's function 0 made, so "the same unit" must include the twin.
- `construct_function_object` is not changed (see the table): one site less.
- `EvalReferrer::twin` (module.rs) copies U's referrer for E (the `Other` realm slot is a new
  root slot).

## Documented behavior (risk R2)

An error that only code generation finds (`Unsupported`, `Limit`, `Internal`) inside a nested
function moves from the eval to the first call of any lazy function of that eval text (or
`Function()` body), not only of the function that holds it: E is compiled as a whole, and its
failure is kept for the unit. Every later call of any of these functions throws the same error.
Example: a class auto-accessor (`accessor x = 1`, an unsupported construct) in `g` of the text
`function a() { return 1 } function g() { class C { accessor x = 1 } }` makes the first call of
`a` throw (test `an_unsupported_nested_construct_fails_every_function_of_its_text`). Every
SyntaxError and every parse-time or pass-time RangeError stays at the eval. The front-end corpus
check counts these texts (`r2-eager-err-lazy-ok`).

## The checks

- Front end: the eager bytes do not move (corpus digest); U against E on hand texts and on the
  whole corpus (header, source, scopes, function 0, each direct child's meta, stubs); early errors
  equal in both entries; H-CALL.
- VM (hand-built units, fake hooks, every dispatch, GC stress): calls from bytecode and from Rust,
  construct, one eager compile per U, a kept failure, a meta mismatch.
- JS (`ep9_builtins/tests/eval_lazy.rs`): off = on = force on 22 cases (node v24 lines), plain and
  under GC stress; where lazy is taken and when E compiles; the R2 cases; `resolve_under_gc_stress`
  (one eval text per call path, so each first call loads E under GC stress).
- VM: a call from Rust whose arguments only a Rust `Vec` holds, at the first resolve of its unit
  under GC stress (the scratch copy of `call_lazy_from_rust`).
- test262: the full suite with off, on and force against the committed expectations; the eval and
  Function dirs also in debug, in the jitless preset and under GC stress, with force.
