# K set design: MEGA-LEAN, NL-1 stage 1, the THP probe (car 3)

Date 2026-11-30. Lane dir: `S/m2/m16/lanes/kset/`.
Status: a design. No build ran. No script ran. No number in this file is a new measure.
Fix round 2026-11-30: the check `../check-rt-kset.md` (K part) gave K-1, K-2, K-3, K-5 and the nits K-4, K-6, K-7, K-9. §11 lists each fix. The copy before the fix is `design.md.pre-fix`.

Marks: **M** = read in a file. **D** = derived from M values. **G** = a guess.

Short names:

| name | path |
|---|---|
| T | `S/m2/wt/m16-base` (HEAD `f6acf74d06727699a3b9a90eda1cb0361914aca2`, from `git rev-parse HEAD`; = `99fe4ec7` + the A1H-JOIN and TEST-SPLIT merges, from `git log`) |
| E | the local engine clone root, not in the repo (v8 `932ddd7ca4`, firefox `ec287ddb04`, webkit `f30433b25d`) |
| S | the orchestrator scratch root, not in the repo (scratch; data of old heads) |
| RD | `S/m2/m16/redesign` |
| L | `S/m2/m16/lanes` |
| CK | `L/check-rt-kset.md` (the check of this design) |
| T1A | `L/t1/adr-draft.md` (the T1 ADR draft; its number is H38) |
| OL | `S/m1m6/decisions.md` (the orchestrator log) |

The base moved from `99fe4ec7` to `f6acf74d`. `git diff --stat 99fe4ec7 HEAD` in T lists 14 files (2 `ep9_builtins` tests, 4 `ep9_frontend` files, `docs/adr/H37-hint-side-table.md`, 1 measurement file, 4 `Cargo.lock` files, 2 `tools/xtask` files). This design cites none of them, so each `path:line` below reads the same in both trees. M (the list), D

A path with no prefix is in T. `H14`, `H15`, `H16` = `docs/adr/H14-frames-and-dispatch.md`, `docs/adr/H15-interpreter-dispatch.md`, `docs/adr/H16-ics-and-feedback.md`. `DL` = `docs/decisions-log.md`.

---

## 0. One screen

```
 car 3 = K set (MEGA-LEAN + NL-1 + LIST-FIT) + JIT-LEAN-V2 + THP probe     (RD/redesign.md:13, :101; DL:6951-6962)  M

 named load, megamorphic site (today)                 named load, megamorphic site (MEGA-LEAN)
 ------------------------------------                 ----------------------------------------
 h = shape ^ rot(name) ^ op<<29                       h = shape, name: xor / shift / add only
 i = (h * 0x9E3779B1) >> 19     <- multiply           i = h & MASK                 <- no multiply
 e = one table 8192 x 24 B = 192 KiB                  e = load region | store region, 32-B entries
     load + store + define mixed                          1 cache line per probe
 miss -> cold body -> probe again -> generic          miss -> cold body -> runtime call: full probe
                                                              (primary, then VICTIM; swap on a hit) -> generic

 named load, every site (today): 4 loads              named load, ring sites (NL-1 stage 1): 3 loads
 -------------------------------------               ----------------------------------------------
 fp-4 -> FunctionInfo                                 fp-4 -> FunctionInfo
      -> .feedback (slot pointer)                          -> .vector (the FEEDBACK cell bits)   <- new word
      -> *slot (FEEDBACK cell)                             -> key
      -> key

 seam:  NO run-time arm test in a function that is inlined into an `ep9h__` handler, hot or `_cold`
        (rule S, §2.1).  A side copy of each changed handler (const `V`) is put in the dispatch table
        at start (the `cx_table` pattern).  The run-time test is only in out-of-line code that is not
        a handler, after its trigger.

 arms (EP9_SET_ARM):   0 = base   K = all code members   L = K without NL-1   H = THP probe only

 flow:  census step A (no build) -> build R_K -> R-C job -> TD-5c job (untimed, x64: information + 2 count lines)
        -> ONE ticket (the probe session + the car read; arms by outcome) -> THP probe (1 session)
        -> car 3 read (2 sessions x 31 rounds) -> merge K or L
```

---

## 1. Members, bits, arms

### 1.1 The switch today

- The switch module is not in the working tree of T. It is in the car-1 read head `82d5acb82d52b7a6f9c9cfb9db43e66a32f53bed` (sha copied from `S/m2/m16/car1/ticket-inputs.md:11`). M
- At that head: `crates/ep9_platform/src/set_arm.rs:31` `NAME = "EP9_SET_ARM"`; bits are `u8` (`:34-44`); `bits_of` (`:57-62`) maps one byte to an arm; `ARM_P = 0x0B` (`:53`, `:112`). `crates/ep9_vm/src/set_arm_init.rs:23` `set_arm_init()`, `:51` `runtime_bits()`, `:65` `on(rt, bit)` (`#[inline(always)]`, `:64`). M (`git show` of that head in T)
- At that head a value that is not `P` reads as arm 0, with no error (`set_arm.rs:55-62`; `S/m2/m16/car1/ticket-inputs.md:34`). M
- A merge head has no switch module: "The set branch only: the merge head has no such module" (`crates/ep9_platform/src/set_arm.rs:2` at that head). M
- The side-table pattern: `git show 294e55eb:crates/ep9_vm/src/interp/ops.rs` `:3474` `cx_table(d, rt)` and `:3506` `mod to_bool_side`; text at `:3471`: "no handler tests the bit (0 seam instructions per run)". M

### 1.2 Bits of the car-3 read head (R_K)

R_K = the car-2 merge head + the switch module again + the members below.

| bit | name | member | who designs it |
|---|---|---|---|
| `1<<0` | `MEGA_LEAN` | MEGA-LEAN (§3) | this file |
| `1<<1` | `NL1` | NL-1 stage 1 (§4) | this file |
| `1<<2` | `LIST_FIT` | LIST-FIT | its own role (not here) |
| `1<<3` | `JIT_LEAN2` | JIT-LEAN-V2 | its own role (not here) |
| `1<<4` | `THP` | THP probe (§7) | this file |
| `1<<5` | spare | T' if it comes late | - |

### 1.3 Arm values

| label (ticket, kit) | bits | hex | use |
|---|---|---|---|
| `0` (or unset) | none | 0x00 | base; the A side |
| `K` | MEGA_LEAN, NL1, LIST_FIT, JIT_LEAN2 | 0x0F | the decision arm |
| `L` | MEGA_LEAN, LIST_FIT, JIT_LEAN2 | 0x0D | fallback arm: K without NL-1 |
| `H` | THP | 0x10 | THP probe arm only |
| `M` | MEGA_LEAN | 0x01 | diag, untimed jobs only (TD-5c) |
| `N` | NL1 | 0x02 | diag, untimed; the NL-1 half of arm K in outcome C (§1.4) |
| `F`, `J` | one bit each | 0x04, 0x08 | diag, untimed only |

- **The value form (K-2 fix).** R_K reads `EP9_SET_ARM` in this way: not set or `0` = 0x00; else exactly 2 hex digits = the bits (`0F`, `0D`, `10`). The letters are labels of the ticket and the kit, not values: the bits of `K` and `L` depend on the outcome (§1.4), and one binary must run each of them. A value with another form, or with a bit outside 0x1F, ends the process at start with an error text and an exit code that is not 0 (in the first call of `ep9_platform::set_arm::bits`). So a wrong value can never run as base code with no error; at `82d5acb8` it did (§1.1). The read head only: a merge head has no switch. D
- **Every value 0x00 to 0x1F has code.** Bits 0 and 1 pick one of 4 handler sets (§2.1). Bits 2, 3 and 4 do not depend on them. `cx_table` picks the set with a `match bits & 0x03` that has 4 arms and no wildcard arm, so a set that is not built is a compile error. D
- Timed arms of the car-3 read: `a0`, `aK`, `aL`, `a0p` (4 arms; the same count as the car-1 kit plan `a0 aS aP a0p`, `S/m2/m16/car1/ticket-inputs.md:35`). D
- Fallback order: K -> L -> the members go with the next car. D (the form "arms with a fallback order", DL:6952 row RD-2 change (2))
- The side set V = N is built (K-2 fix): 8 fast side symbols and no `_cold` symbol (§2.3). The first draft did not build it; then arm K of outcome C had no NL-1 code. In outcomes A and B no timed arm runs V = N. Its code is in the binary of every arm, so it does not move one arm against another (D). The pair K / L gives the NL-1 effect as K vs L.
- A 5th timed arm (K without MEGA-LEAN) is rejected: about +25% session time (G) and each thin arm is far from the M1 line 0.990 (G).

### 1.4 Arms by outcome (the ticket names the hex values)

The outcome is known before the ticket. No model line picks it (K-5 fix, §6.1): MEGA-LEAN leaves only by a count line of the built code (B1, B2); NL-1 leaves only when it is not READY (a test of §8 or the disasm check N4 fails and is not fixed).

| outcome | THP probe word | K | L | timed arms |
|---|---|---|---|---|
| A: both members are READY; B1 and B2 hold | DROP | 0x0F | 0x0D | 0, K, L, 0' |
| A | KEEP | 0x1F | 0x1D | 0, K, L, 0' |
| B: NL-1 is not READY | DROP / KEEP | 0x0D / 0x1D | - | 0, K, 0' |
| C: MEGA-LEAN fails B1 or B2 and is not fixed | DROP / KEEP | 0x0E / 0x1E | 0x0C / 0x1C | 0, K, L, 0' |

- Outcome C runs in the same binary R_K: arm K = 0x0E runs the V = N side set. It needs no new read head. Its 2 merge heads (MH_K with V = N as the plain handlers; MH_L with the base named handlers) and their R-C lines are made before the ticket. D
- One ticket holds this table and both hex pairs of its row. The probe word picks the pair (§7.3). D

---

## 2. Seam form (rules R-A, R-B, R-C of D-2)

Rules, M (`RD/redesign.md:155`; DL:6961 row RD-11): **R-A** a seam sits after the trigger test of its member. **R-B** a member adds no bytes to a hot handler on a path that it does not take. **R-C** before any box, a disasm diff of the 596 `ep9h__` handlers (base, read code in arm 0, each merge head); each changed handler is on the member list of the ticket.

### 2.1 Decision (K-1 fix)

```
                 start: set_arm_init()  ->  cx_table(d, rt)       match bits & 0x03  (4 arms, no wildcard)
                                              |
                     00 (base)       01 (M)             10 (N)             11 (MN)
 table[0x21]  fast   base handler    side fast V = M    side fast V = N    side fast V = MN
 table[0x9e]  fast   base handler    side fast V = M    side fast V = N    side fast V = MN
 table[0x24]  fast   base handler    side fast V = M    side fast V = N    side fast V = MN
 table[0x25]  fast   base handler    side fast V = M    side fast V = N    side fast V = MN

 `_cold` of 0x21, 0x9e    the base `_cold` handler in each column (its live code is one call of slow::get_named)
 `_cold` of 0x24, 0x25    the base `_cold` handler in columns 00 and 10; the lean side `_cold` in columns 01 and 11
 both tables `sib` and `ics`; an `ics` `_cold` symbol is one tail jump to the `sib` one (dsl.rs:848-850, :854-869)
```

What was wrong (CK K-1, M): the first draft put the run-time seam in `stub_cache::probe`, `handler_mega_load` and `handler_mega_store`, and called them "cold code (not a handler)". They are `#[inline(always)]` (`crates/ep9_vm/src/stub_cache.rs:158`; `crates/ep9_vm/src/ic.rs:1837`, `:2181`). `slow::set_named` is `#[inline(always)]` too and is "inlined into the cold bodies of the 0x24 and 0x25 handlers" (`crates/ep9_vm/src/interp/slow/property.rs:409-415`). So the probe is machine code of the base handlers `SetNamedProperty_cold` and `DefineNamedOwnProperty_cold`, and a run-time test there changes base handler bytes in arm 0.

**Rule S** (this design; each line D):

- **S-1. No run-time arm test in an inlined function.** A function that is `#[inline(always)]` in a release build gets the const `V: u8` and no run-time test. Bit 0 of `V` = the lean table (MEGA-LEAN). Bit 1 = the FI word (NL-1). The functions:

| function (line in T) | attribute (M) |
|---|---|
| `stub_cache::index` `:148-151`, `probe` `:158-164`, `index_of` `:181-184`, `probe_at` `:192-206` | `#[inline(always)]` (`stub_cache.rs:147`, `:158`, `:181`, `:192`) |
| `ic::mega_fast` `:2598-2610`, `ic::mega_store_fast` `:2915-2932` | `#[inline(always)]` (`ic.rs:2597`, `:2914`) |
| `ic::load_or_mega_len` `:2509-2559`, `ic::store_or_mega` `:2832-2895` | `inline(always)` in a release build (`ic.rs:2506`, `:2829`) |
| `ic::get_named_cold_len` `:2626-2640`, `ic::get_named_cold` `:1810-1822`, `ic::handler_mega_load` `:1838-1857` | `#[inline(always)]` (`ic.rs:2625`, `:1809`, `:1837`) |
| `ic::handler_mega_store` `:2182-2213` | `#[inline(always)]` (`ic.rs:2181`) |
| `slow::set_named` `interp/slow/property.rs:415-429` | `#[inline(always)]` (`property.rs:413`) |

- **S-2. Today's names are the V = 0 forms.** Each function above keeps its name, its attributes and its body of today as the V = 0 form. A new form with `V` not 0 is a new instance. The text of the 4 base `op!` items does not change (`crates/ep9_vm/src/interp/ops.rs:1125-1142`, `:1183-1196`, `:1198-1211`, `:2833-2861`: 0 diff lines). The precedent for a const param on a fast body is `get_keyed::<true>` (`ops.rs:1166-1177`).
- **S-3. The run-time test `set_arm_init::on(rt, MEGA_LEAN)` runs on 5 paths only.** Its text is in 4 functions: `probe_full`, `insert_rt`, the match-loop pick and `cx_table`. No one is an `ep9h__` symbol. No one is inlined into one: the 2 that run after start are `#[inline(never)]`.

| # | place | why it is not handler code | trigger before the test (R-A) |
|---|---|---|---|
| 1 | `stub_cache::probe_full`: a new function with `#[inline(never)]`. Lean: the primary entry, then the victim entry, then the swap. Else: today's `probe` | `ic::mega_load` (`ic.rs:655`) and `ic::mega_store` (`ic.rs:678`) call it in place of `probe`. Their only callers are `slow::get_named`, `slow::get_super` and `set_named_miss` (`property.rs:334`, `:381`, `:453`), each `#[cold] #[inline(never)]` (`property.rs:320-322`, `:360-362`, `:436-439`) | the megamorphic test `is_mega` (`ic.rs:651`, `:674`) |
| 2 | `stub_cache::insert_rt`: a new function with `#[inline(never)]`. Lean: the old primary entry goes to its victim slot. Else: today's `insert` | `ic::stub_insert` (`ic.rs:1632`) calls it; `stub_insert` runs only in `ic::record` (`ic.rs:1601`, `:1615`), a GC point with no `inline` attribute (`ic.rs:1496`) | the entry is megamorphic (`ic.rs:1620-1623`) |
| 3 | `scaled::step_cold::<S>` (`interp/dsl.rs:1324-1368`): its arms for 0x21, 0x9e, 0x24 and 0x25 go through a new `dsl::scaled_cold_body!` (the form of `dsl::fast_body!`, `dsl.rs:1569-1570`) to copies of the 4 cold bodies. The copies call 2 new functions, `ic::prefixed_mega_load` and `ic::prefixed_mega_store`: the tests of today (`ic.rs:1839-1845`, `:2191-2199`), then a call of `probe_full` (the arm test is inside `probe_full`; `step_cold` gets no test text of its own) | `step_cold` is `#[cold] #[inline(never)]` (`dsl.rs:1324-1325`). A prefix handler calls it and then dispatches (`interp/mod.rs:524-531`). The 2 new functions have no other caller | `is_mega` |
| 4 | the match loop `ep9loop__match__run` (`dsl.rs:1130-1131`): a pick per loop entry for the 4 opcodes, as the TO-BOOL read head did (`294e55eb` `ops.rs:3454`, `:3472`) | it is not an `ep9h__` symbol. Release builds run the sibling tables; the match loop is the debug default (`interp/mod.rs:91-98`). No timed build runs it | none needed (tests only) |
| 5 | `cx_table`, at the start of an isolate | it runs 1 time per isolate | none needed |

- **S-4. NL-1 has no run-time test at all.** Its code is in the V = N and V = MN instances. `feedback::make` writes the word in every arm (§2.4).
- **S-5. A probe of the wrong form misses; it never answers wrong.** R_K has both tables: the 24-B table of today (the field `StubCache::entries`, read by V = 0 code) and the lean regions. In an arm with bit M, `insert_rt` writes only the lean regions, so the table of today stays all zero. In arm 0 the lean regions stay all zero. An empty entry has key 0 and no `Op` is 0 (`stub_cache.rs:62-63`, `:84`), so a probe of the unused table misses and the generic path gives the value. If this design missed a path, that path costs time and gives the right value. Both tables are zeroed memory: the unused one gets no store (`stub_cache.rs:107-109`, M for the table of today; G for the pages of the new allocation).
- The flush closure has no arm test: it empties each table whose `used` flag is set (`stub_cache.rs:131-138` is the form). D
- A merge head has no switch, one table and one variant. MH_K: V = MN as the plain handlers. MH_L: V = M. `mega_load` and `mega_store` call the lean full probe; `stub_insert` calls the lean insert. D
- Why NL-1 cannot have a run-time seam: its trigger is every vector load. There is no test before it. A branch or a conditional move at that place costs about as much as the lever saves (1 load). G
- Why MEGA-LEAN has no run-time seam in a fast body: the test is then code of the 8 hottest handlers, and arm 0 runs it on each megamorphic probe. That is against R-B. D
- Cost of S-3 in arm 0 (code that is not a handler): 1 call and 1 test for each megamorphic runtime-call miss and for each megamorphic cold run of a prefixed instruction. It is the same in every arm, so it does not move K / 0. G for the size (small)

### 2.2 Why arm 0 keeps the base handler bytes (the R-C proof)

Scope of the R-C compare (M): the shape line of each `ep9h__` symbol, `insns, frame, br, b_out, ret, blr, bl_handler, bl_rt, via` (`S/m2/m16/car1/ticket-inputs.md:88-91`). A function that a handler reaches by a call is not part of the handler. A symbol that is not a handler and is reached by a direct jump is part of it (`tools/xtask/src/disasm.rs:10`).

Symbol names (M): fast `ep9h__<t>__tail__<Op>` (`dsl.rs:902`), cold `..._cold` (`dsl.rs:825`, `:862`), `<t>` = `sib` (the `full` table, the jit build) or `ics` (the `ics_only` table, the jitless build) (`interp/mod.rs:542-554`; `RD/r3-engine.md:193`, `:210`).

Each base handler that could change, and why it does not:

| # | base handlers | count | K-set code that is inlined in them today | why the arm-0 code is the base code |
|---|---|---|---|---|
| 1 | `GetNamedProperty`, `GetNamedPropertyStar` (fast; `sib`, `ics`) | 4 | `ic::load_or_mega` / `load_or_mega_len::<LEN>` (`ops.rs:1127`, `:2835`) -> `ic::entry` (`ic.rs:2522`), `mega_fast` (`ic.rs:2536`) -> `index_of`, `probe_at` (`ic.rs:2606`, `:2609`) | each function of the chain is in S-1: const `V`, no run-time test. Base = V = 0 = the bodies of today (S-2). `Entry` (24 B) and the field `entries` stay for V = 0. `ic::entry` is not edited: the FI word has its own reader `entry_fi` |
| 2 | `SetNamedProperty`, `DefineNamedOwnProperty` (fast; `sib`, `ics`) | 4 | `ic::store_or_mega` (`ops.rs:1185`, `:1200`) -> `ic::entry` (`ic.rs:2849`), `mega_store_fast` (`ic.rs:2869`) -> `index_of`, `probe_at` (`ic.rs:2928`, `:2931`) | as row 1 |
| 3 | `SetNamedProperty_cold`, `DefineNamedOwnProperty_cold` (`sib`) | 2 | `slow::set_named` (`ops.rs:1194`, `:1209`) -> `ic::handler_mega_store` (`property.rs:425`) -> `stub_cache::probe` (`ic.rs:2200`). This is the K-1 chain: the probe is code of these 2 handlers | the 3 functions are in S-1: const `V`, no run-time test. The run-time test is one call deeper: `set_named_miss` (`#[cold] #[inline(never)]`, `property.rs:436-439`) -> `ic::mega_store` -> `probe_full` (S-3 place 1). The handler keeps the call of `set_named_miss` that it has today |
| 4 | `GetNamedProperty_cold`, `GetNamedPropertyStar_cold` (`sib`) | 2 | `ic::get_named_cold_at` / `get_named_cold_len::<LEN>` (`ops.rs:1140`, `:2852`). In a one-byte handler the test `next == pc + LEN` folds to true ("each handler has one scale", `ic.rs:2623-2624`, `:2635`). The live code is one call of `slow::get_named`. The branch `get_named_cold` -> `handler_mega_load` -> `probe` is dead there | no K-set code is live in them, and the dead branch is V = 0 code. `slow::get_named` changes inside (`mega_load` -> `probe_full`). It is `#[cold] #[inline(never)]` (`property.rs:320-322`) and the handler calls it, so it is not part of the handler |
| 5 | the `_cold` symbols of the 4 opcodes (`ics`) | 4 | none: one tail jump to the `sib` cold handler (`dsl.rs:848-850`, `:854-869`) | the jump target is the same base symbol in every arm. `cx_table` changes table entries. It changes no handler |
| 6 | `Wide`, `ExtraWide` (fast; `sib`, `ics`). On aarch64 they run the prefixed `GetNamedProperty::fast` (`ops.rs:765-766`, `:777-791`, `:860`, `:866-885`) | 4 | `load_or_mega_len::<GET_NAMED_LEN>` at scale `S`: the same test folds to false there. So: `ic::entry` and the monomorphic and polymorphic compares. No `mega_fast`, no table read | V = 0 code. A prefixed load keeps `ic::entry` in every arm and in each merge head (§4.2: the FI word is read only where `next == pc + LEN`). So these 4 handlers are equal in MH_K too |
| 7 | `Wide_cold`, `ExtraWide_cold` (`sib`). On x86-64 they run `tails::wide` -> `prefixed_fast` (`ops.rs:917-927`; `interp/tails.rs:61-73`). On each target they call `scaled::step` and `scaled::step_cold` | 2 | on x86-64 the code of row 6; else 2 calls | `step::<S>` is `#[inline(never)]` (`dsl.rs:1252-1254`) and does not change. `step_cold::<S>` is `#[cold] #[inline(never)]` (`dsl.rs:1324-1327`); it holds the test of S-3 place 3. The handler calls them, so they are not part of it |
| 8 | `GetNamedPropertyFromSuper` and its `_cold` (0x22; `sib`, `ics`) | 4 | fast: `ic::load` -> `ic::entry` (`ops.rs:1150`). Cold: one call of `slow::get_super` (`ops.rs:1163`; `#[cold] #[inline(never)]`, `property.rs:360-362`) | no edited function is inlined |
| 9 | each other handler that reads the vector (globals, keyed, calls, literals, profile) | - | none | `ic::entry` (`ic.rs:385-392`) and `feedback::vector` (`crates/ep9_vm/src/feedback.rs:97-103`) are not edited |
| 10 | each handler that reads a `FunctionInfo` field | - | none | `FunctionInfo` is `repr(C)` and the word is its last field (`crates/ep9_vm/src/function_info.rs:54-57`): no offset of today moves. Its size grows by 8 B, from 168 B to 176 B (D on the field list `function_info.rs:58-91`; the impl role prints `size_of`). The size is the stride of `LoadedUnit::infos: Box<[FunctionInfo]>` (`crates/ep9_vm/src/unit.rs:100`). The stride is used in `slow::create_closure` (`#[cold] #[inline(never)]`, `interp/slow/literal.rs:20-22`, `:29`), in the loaders and the builtin table (`unit_loader.rs:843`, `builtins.rs:1970`, `native.rs:1381`) and in the facts exporter (`facts_export.rs:510`). No `op!` body and no `#[inline(always)]` function indexes an info array (M: grep `\.infos` in `crates/ep9_vm/src`) |
| 11 | each handler whose cold path makes a vector (`feedback::count_call`, `feedback.rs:110-126`; `feedback::ensure`, `feedback.rs:132-136`) | - | `feedback::make` (`feedback.rs:144-184`) gets 1 store (§4.2) | `make` is a private function with 2 callers, an allocation, a loop and a panic path. LLVM keeps such a function out of line (G). If the R-C job shows `make` inside a handler, that handler goes on the ticket list with this reason (R-C allows a listed change) |

Rows 1 to 8 name 26 symbols. Rows 9 to 11 name classes. Expected result of R-C line 1 for MEGA-LEAN and NL-1: 0 changed of 580.

What this text does not prove (G until the R-C job runs; CK:172 says the same):

1. The fold. `if V & 1 != 0` on a const generic is a constant in each instance, and the compiler removes the dead arm before it makes code. D on the compiler; no build ran.
2. `ic::is_mega` is `#[inline]`, not `always` (`ic.rs:688-689`). It is the one hint-only function on the row-3 chain (`ic.rs:2197`). The side instances add call sites of it. Its body is 2 loads and 2 compares, so LLVM inlines it at each site (G). If R-C shows a change in the row-3 handlers, the instances with `V` not 0 call an `#[inline(always)]` twin, and the base text stays.
3. Immediates. `Runtime` is not `repr(C)` (`crates/ep9_vm/src/runtime.rs:247`). R_K adds the arm word `Runtime::set` (`82d5acb8` `runtime.rs:304`) and a larger `StubCache`. A field offset inside a handler can change with no change of the shape line. Car 1 added the same arm word and read 0 changed of 580 by the shape line (`ticket-inputs.md:89-91`). "Base bytes" in this file means the R-C shape line. D
4. Car 1 ran the compare on aarch64 only (`ticket-inputs.md:91`). The gate host is x86-64, and rows 6 and 7 differ by target. So R-C line 6 asks for both targets.

### 2.3 Member list for the ticket (R-C)

| member | base handlers that a merge head may change (the ticket list) | side symbols in R_K |
|---|---|---|
| MEGA-LEAN | the 4 fast handlers of 0x21, 0x9e, 0x24, 0x25 in `sib` and `ics` (8); `SetNamedProperty_cold` and `DefineNamedOwnProperty_cold` in `sib` (2). Total 10 | V = M: 8 fast + 2 lean `_cold` (`sib`) + 2 forward `_cold` (`ics`) = 12 |
| NL-1 | the same 8 fast handlers, one-byte form only; no `_cold` handler | V = N: 8 fast (they jump to the base `_cold`). V = MN: 8 fast (they jump to the lean `_cold` of V = M for 0x24 and 0x25) |
| both | 10 of 580 | 28. R_K has 580 + 28 = 608 `ep9h__` symbols before LIST-FIT and JIT-LEAN-V2 add theirs (D) |
| LIST-FIT, JIT-LEAN-V2 | by their own designs | - |
| THP | none (no handler) | 0 |

- Sources: `crates/ep9_vm/src/interp/ops.rs:1125-1142`, `:2833-2861`, `:1183-1196`, `:1198-1211`. M
- The `_cold` handlers of 0x21 and 0x9e are not on the list: their live code is one call (§2.2 row 4), in the base and in each merge head. D
- Side symbol names: `ep9h__<x>__tail__<Op>` with `<x>` = `sibM`, `sibN`, `sibMN`, `icsM`, `icsN`, `icsMN`. Reason: `parse_handler` reads only the class words `tail` and `exit` (`tools/xtask/src/disasm.rs:478-482`). A symbol with another class word is not a handler for the tool, and then line 2 below cannot be read. M (the tool), D (the names). The `--expect 290` count (`H15:50`; `crates/ep9_vm/src/lib.rs:193`) is for `sib` and `ics`; how the tool takes 6 small expansions is a TOOLS item (G).
- The count 596 of the rule text is the SET-16 read head with its 16 side symbols (2 x 298, `RD/r3-engine.md:196`). The base of this car has 2 x 290 = 580 (`lib.rs:193`; `H15:50`; `ticket-inputs.md:89`). M

R-C lines to ask for (one CI job, before any box):

1. Base vs R_K (the `sib` and `ics` symbols = the code of arm 0): each changed base handler is on the ticket list with its member and its reason (RD-11, DL:6961). For MEGA-LEAN and NL-1 the list of this line is empty: 0 changed of 580 (§2.2). LIST-FIT and JIT-LEAN-V2 name their own handlers in their designs: a seam in a cold body (the T' form, `RD/redesign.md:13`) changes a `_cold` handler by design, and that is legal when it is on the list. (K-6 fix: the first draft asked for 0 changed for all of R_K.)
2. Each `<t>MN` handler in R_K has the shape line of the plain `<t>` handler in MH_K. Each `<t>M` handler: the same against MH_L. In outcome C: each `<t>N` handler against its MH_K. Shape line: M, `ticket-inputs.md:88-91` (car 1 read 0 changed of 580 on aarch64; the compare is per handler, not per byte).
3. MH_K vs base and MH_L vs base: the changed handlers are a subset of the 10 above.
4. Handler count: merge heads 290 per table (`H15:50`, `--expect 290`). R_K: 608 + the symbols of the 2 other members; the ticket states the number. D
5. Source line: each call site of `set_arm_init::on(` in `crates/ep9_vm/src` is in a place of S-3 or in the seam of LIST-FIT, JIT-LEAN-V2 or THP; 0 call sites are in a function with `inline(always)`. A grep line in the same job.
6. Lines 1 to 4 on aarch64 and on x86-64 (§2.2 limit 4).

### 2.4 What changes in every arm (no seam), and what stays open

Changes that run in arm 0 too (none is in an `ep9h__` handler; D):

| change | where | effect |
|---|---|---|
| the arm word, the 2 tables, the 2 `used` flags | `Runtime`, `StubCache` | S-5; the flush tests 1 more flag per GC |
| `probe_full`, `insert_rt`, the `step_cold` copies | S-3 places 1 to 3 | 1 call and 1 test on rare paths |
| `FunctionInfo` + 8 B; `make` + 1 store | NL-1 (§4.2) | §2.2 rows 10, 11. The A/B does not see it (every arm has it). The gate read after the merge sees it (G: about 0) |

What stays open (G): **code placement, with a precedent (K-9).**

- The SET-16 read head put side copies of the 4 TO-BOOL handlers and of `Wide` and `ExtraWide` (+ 2 cold) in the dispatch table (`RD/r3-engine.md:193-196`). The guard cell t0-branchy jitless then read a cost: "likely a real small cost from TO-BOOL, about +0.7%" (`RD/redesign.md:75`; D by code, G for the size). The same binaries read GUARD-FAIL on 2 cells (`RD/redesign.md:73`). The redesign then took T' away from side copies: "the hot handler bytes stay the base bytes" (`RD/redesign.md:13`, `:341`; `RD/d2-engine.md:187-188`). M
- This design puts side copies of the 4 hottest handlers in the table: named load is 34.32% and `SetNamedProperty` 7.67% of the TS jitless cycles (`RD/r3-engine.md:99`, `:101`). A side copy is the same code at another address. So a placement cost or gain of the TO-BOOL kind can show in a guard cell or in the decision cell (G). The ticket names this precedent.
- Why side copies all the same: the 2 "why" lines of §2.1. The other choice is no A/B of these 2 members in one binary. D
- Holds: 64-byte function alignment on x86-64 for each function, so for the side copies too (applied by `-C llvm-args=-align-all-functions=6`, `H15:39`; golden `crates/ep9_vm/tests/golden/handler-frames.linux-x64.txt:15-16`; M); the A/A arm `a0p`; the confirm stage and the guard values per session (AB-STD-1 changes (1) and (3), DL:6952); NL-1 in the K / L pair; the revert line of the gate read GR-3 (DL:6953), which reads the merge-head placement (the code at the base addresses).

---

## 3. MEGA-LEAN

### 3.1 Code today (M)

| what | where |
|---|---|
| `Op` Load = 1, Store = 2, Define = 3 | `crates/ep9_vm/src/stub_cache.rs:66-73` |
| `BITS = 13`, 8,192 entries, 192 KiB per isolate | `stub_cache.rs:80-82` |
| `Entry { key, name, handler }`, 3 x `Cell<u64>` = 24 B | `stub_cache.rs:85-92` |
| `StubCache { entries: Rc<[Entry; ENTRIES]>, used }` | `stub_cache.rs:96-101` |
| flush at every GC by a weak source | `stub_cache.rs:106-138`; rule text `:41-47` |
| `entry_key` = `(op << 32) \| id` | `stub_cache.rs:141-143` |
| `index`: xor of shape, rotated name, op; then `wrapping_mul(0x9E37_79B1) >> (32 - BITS)` | `stub_cache.rs:148-151` |
| `probe`, `insert`, `index_of`, `probe_at` | `stub_cache.rs:158-164`, `:170-178`, `:181-184`, `:192-206`; `probe`, `index_of` and `probe_at` are `#[inline(always)]`, `insert` has no attribute |
| fast probe of a load | `crates/ep9_vm/src/ic.rs:2598-2610` (`mega_fast`) |
| fast probe of a store / define | `ic.rs:2915-2932` (`mega_store_fast`) |
| handler bodies | `ic.rs:2509-2559` (`load_or_mega_len`), `:2832-2895` (`store_or_mega`) |
| cold bodies | `ic.rs:1838-1857` (`handler_mega_load`), `:2182-2213` (`handler_mega_store`); both `#[inline(always)]` (`:1837`, `:2181`) |
| miss paths | `ic.rs:650-659` (`mega_load`), `:665-685` (`mega_store`), `:1624-1633` (`stub_insert`) |
| one table per isolate | `crates/ep9_vm/src/runtime.rs:296-298`, `:380` |

A 24-B entry at a multiple of 24 crosses a 64-B line in 2 of each 8 entries. D (24 x 2 = 48, 48 + 24 > 64; 24 x 5 = 120, 120 + 24 > 128)

### 3.2 Counts that drive the form (M, old head m13-p1, x86-64, TS workload)

Source: DL:6637 (row M14-P0-NAMED-COUNT-READ) and `docs/research/28-m2-month15-plan-research.md:235-241`; raw files `S/m2/m14/counts/named/n1/read.out`, `census-x64.txt`.

| count (jitless) | value |
|---|---|
| stub-cache load probes: hit / miss | 29,137,166 / 24,074 |
| stub-cache store probes: hit / miss | 11,197,394 / 155,683 |
| D1 misses at the load probe sites | 8,456,048 (0.29 per probe, D) |
| D1 misses at the store probe site | 9,355,182 (0.82 per probe; `docs/research/28-m2-month15-plan-research.md:235-241`) |
| probe block share of the TS run | 2.61% = 0.548 G cycles, about 18.8 cycles per megamorphic probe (`RD/r3-engine.md:102`) |

Census of table forms on the key trace (load misses / store + define misses; M, `S/m2/m14/counts/named/n1/census-x64.txt`):

| form | load | store + define |
|---|---|---|
| today: multiply, 8192 x 1 | 24,074 | 155,683 |
| multiply, 2048 x 1 | 256,272 | 277,237 |
| no multiply, 2048 x 1 | 113,241 | 1,244,014 |
| multiply, 1024 x 1 | 477,855 | 540,819 |
| no multiply, 1024 x 1 | 215,864 | 3,109,243 |
| multiply, 1024 x 2 fifo | 94,018 | 109,411 |
| multiply, 1024 x 4 lru | 14,112 | 25,026 |
| multiply, 2048 x 8 lru (32 KiB of packed keys) | 4,422 | 4,116 |
| 2 levels, no multiply, 1024 + 256 | 8,239 | 7,937 (5,304,531 hits in level 2) |
| 2 levels, no multiply, 2048 + 512 | 4,604 | 4,274 (3,612,997 hits in level 2) |

What the census says (D):

1. A small direct-mapped table alone is not good: 5x to 100x more misses than today.
2. A second place for the conflict loser removes almost all misses (rows "x 2", "x 4", "2 levels").
3. A plain no-multiply hash is bad for stores in one mixed table (1,244,014 vs 277,237). Stores need their own region and a better fold.
4. A second level that the fast body probes takes 3.6 M to 5.3 M hits. It must be cheap, or it must be rare. This design makes it rare: a hit in the victim table moves the entry back to the primary table.

### 3.3 Other engines (M)

| engine | form | cite |
|---|---|---|
| V8 | primary 4096 + secondary 1024 entries | `E/v8/src/ic/stub-cache.h:90-93` |
| V8 | index = name hash + (map ^ map >> 12), then a mask: no multiply | `E/v8/src/ic/stub-cache.cc:28-40` |
| V8 | insert moves the old primary entry to the secondary table | `E/v8/src/ic/stub-cache.cc:90-102` |
| V8 | separate load, store, define-own caches per isolate | `E/v8/src/execution/isolate.h:1380-1382`, `:2677-2679` |
| SpiderMonkey | 1024 entries; hash = (shape >> s1) + key hash, xor (shape >> s2) | `E/firefox/js/src/vm/Caches.h:186`, `:203-211` |
| SpiderMonkey | a separate set-property cache, 1024 entries, "around the sweet spot" | `E/firefox/js/src/vm/Caches.h:340-343` |

### 3.4 The form: one bit, 4 parts

```
 StubCache (one object per isolate, `Runtime::stub_cache`)
 +--------------------------------+--------------------------------+
 | primary, load region           | primary, store + define region |   fast body probes here (1 entry, 1 line)
 | N_L entries x 32 B             | N_S entries x 32 B             |
 +--------------------------------+--------------------------------+
 | victim, load   1024 x 32 B     | victim, store   1024 x 32 B    |   only `stub_cache::probe_full` probes here (out of line, in the runtime call)
 +--------------------------------+--------------------------------+
 entry (32 B, align 32):  key u64 | name u64 | handler u64 | pad u64
```

**M-H: index with no multiply.** Inputs: `a = id >> 3`, `b = (name as u32) >> 3` (both are 8-byte aligned, `stub_cache.rs:145-146`, M). The op is not in the hash any more: the op picks the region, and the region is a constant in each handler. Two candidates; census step A (§6) picks one:

```
 xs:  h = a ^ b.rotate_left(11);   i = (h ^ (h >> BITS) ^ (h >> (2 * BITS))) & MASK
 as:  h = (a ^ (a >> BITS)).wrapping_add(b ^ (b >> BITS));                   i = h & MASK
```

`xs` uses the index fold of the census form "mh" (`S/m2/m14/counts/named/census.py:28`, `:64`: one xor of `h`, `h >> bits` and `h >> 2*bits`). It is not the census form: the census input `h` has the term `op << 29` (`census.py:55`), and the census rows "no multiply" put all ops in one mixed table. `xs` has no op term and one region per op class. So no census row is `xs`; it is only close to "mh". Step A (§6) measures `xs` itself. (K-4 fix: the first draft said "`xs` is the mh fold" and wrote 2 serial xor steps.) `as` has the V8 / SpiderMonkey shape (§3.3). The victim index uses the other bits: `(h >> BITS) & VMASK` with `xs`, a second fold with `as`. D

**M-S: store table.** Load entries and store + define entries get separate regions in the same `StubCache` object. The key keeps the op (`entry_key`, `stub_cache.rs:141-143`), so a Store entry never answers a Define. H16-Q3 says "one table per isolate (`Runtime::stub_cache`)" (`H16:134`, M); one object with regions keeps that sentence true. D

**M-L: lean entry.** `#[repr(C, align(32))]`, 32 B. One cache line per probe (today 2 of 8 entries use 2 lines, §3.1). The entry address is `base + (i << 5)`. The fast body keeps its shape: 1 entry, 2 compares, `probe_at` with the empty `asm!` barrier (`stub_cache.rs:192-206`). No key packing. A 16-B packed key was rejected: it needs a proof that the cage and the atom addresses fit the packed bits; that is a soundness risk for about 0 time gain. G

**M-V: victim table (K-1 fix).** Only `stub_cache::probe_full` reads it. `probe_full` is a new function with `#[inline(never)]`. `ic::mega_load` and `ic::mega_store` call it, so it runs only inside the runtime calls `slow::get_named`, `slow::get_super` and `set_named_miss`, and in `step_cold` (§2.1 S-3). The first draft said "the out-of-line `stub_cache::probe`". That was wrong: `probe` is `#[inline(always)]` (`stub_cache.rs:158`), and the cold handlers of 0x24 and 0x25 hold a copy of it (`property.rs:409-415`, `:425`; `ic.rs:2200`). M

- A probe inside a handler reads the primary region only: 1 entry, the shape of today. This holds for the fast bodies and for the cold bodies of 0x24 and 0x25 (the lean side `_cold` copies). So a lean `_cold` copy differs from the base `_cold` handler only in the index code and the entry stride. D
- A victim hit swaps the entry with the primary entry, so the next fast probe hits. A victim hit pays the runtime call (the frame record and the call). The swap makes it rare; step A counts the victim hits `v` at 60 units each (§6.3). D on G
- `insert_rt` (lean arm) moves the old primary entry (if it is in use and has another key) to its victim slot. D
- The flush closure empties the primary and the victim regions at every GC (H16 safety rules, `H16:233`). D

Size ladder (primary entries, load + store; victim always 1024 + 1024 = 64 KiB, touched only on conflicts):

| class | primary | primary bytes | note |
|---|---|---|---|
| P1 | 512 + 512 | 32 KiB | the "fits L1d" class by size (32 KiB model; host L1d not in a file, §10) |
| P2 | 1024 + 1024 | 64 KiB | default until step A picks (G) |
| P3 | 2048 + 2048 | 128 KiB | |
| P4 | 4096 + 4096 | 256 KiB | larger than today (192 KiB); only if the census says so |

Rejected forms (D on the census, §3.2): a direct-mapped table of 2048 entries or less with no victim; 2 or more ways in the fast body (the handler address then waits for a compare, or the branch mispredicts); the V8 2-level inline probe (3.6 M to 5.3 M level-2 hits); a SIMD group probe (1 more dependent load).

### 3.5 Code changes

The column "R_K" is the read head (rule S of §2.1). A merge head keeps the lean form only, with no arm test.

| file | function (line in T) | change in R_K |
|---|---|---|
| `crates/ep9_vm/src/stub_cache.rs` | `Entry` `:85-92` | stays (V = 0 code reads it). New `LeanEntry`: 32 B, align 32 |
| | `StubCache` `:96-101`, `new` `:106-121` | the field `entries` stays. One new field: the lean allocation (2 primary regions + 2 victim regions; sizes are consts) with its own `used` flag |
| | `flush` `:131-138` | empties each table whose `used` flag is set; no arm test |
| | `index` `:148-151` | stays. New `index_lean(region, id, name)`: M-H, no multiply |
| | `probe` `:158-164`, `index_of` `:181-184`, `probe_at` `:192-206` | stay as the V = 0 forms. The lean forms (`#[inline(always)]`, primary region only, entry address = region base + `i << 5`) are picked by the const `V`; no run-time test (S-1) |
| | `insert` `:170-178` | stays. New `insert_lean` (the old primary entry goes to its victim slot). New `insert_rt` with `#[inline(never)]`: the run-time test (S-3 place 2) |
| | new `probe_full` | `#[inline(never)]`: the run-time test (S-3 place 1). Lean arm: primary, then victim, then swap |
| `crates/ep9_vm/src/ic.rs` | `mega_fast` `:2598-2610`, `mega_store_fast` `:2915-2932`, `load_or_mega_len` `:2509-2559`, `store_or_mega` `:2832-2895` | const param `V` (bit 0 = lean table, bit 1 = FI word, §4); the names of today = V = 0 |
| | `get_named_cold_len` `:2626-2640`, `get_named_cold` `:1810-1822`, `handler_mega_load` `:1838-1857`, `handler_mega_store` `:2182-2213` | const param `V`; no run-time test (K-1 fix) |
| | `mega_load` `:650-659`, `mega_store` `:665-685` | call `probe_full` in place of `probe` |
| | `stub_insert` `:1624-1633` | calls `insert_rt` |
| | new `prefixed_mega_load`, `prefixed_mega_store` | for `step_cold` only: the tests of today, then `probe_full` (S-3 place 3) |
| `crates/ep9_vm/src/interp/slow/property.rs` | `set_named` `:415-429` | const param `V`, passed to `handler_mega_store`; no run-time test |
| `crates/ep9_vm/src/interp/ops.rs` | the 4 `op!` items `:1125-1142`, `:1183-1196`, `:1198-1211`, `:2833-2861` | no text change. A new side module at the end of the file: the side bodies for V = M, N, MN, the cold-body copies for `step_cold`, and `cx_table` (the form of `294e55eb` `ops.rs:3474`, `:3506`) |
| `crates/ep9_vm/src/interp/dsl.rs` | `step_cold` in `expand_scaled!` `:1324-1368` | the arms of the 4 opcodes go through a new `scaled_cold_body!`. `step` `:1252-1314` does not change |
| | `expand_match!` (`:1117`) | the pick per loop entry for the 4 opcodes (S-3 place 4) |
| | new side handler macro | the side `tail` handlers and the lean `_cold` handlers per table (the form of `dsl::to_bool_handlers`, named at `294e55eb` `ops.rs:3500`) |

- A prefixed 0x21 runs its fast body inside the `Wide` and `ExtraWide` handlers (aarch64: the fast handler; x86-64: the cold handler, `crates/ep9_vm/src/interp/tails.rs:61-73`). That body has no stub cache probe: the scale test folds (`ic.rs:2533`). Its megamorphic probe is in `step_cold` (`interp/dsl.rs:1324-1327`), which is not a handler: S-3 place 3. The prefix handlers do not change (§2.2 rows 6, 7). D
- New code goes at the end of each file where that is possible. Reason: ADR rows cite `path:line` and the ADRLINE lint proves them (`docs/adr/README.md:57`, M). Less line drift = fewer doc edits. D

### 3.6 Gain

| source | low / center / high | mark |
|---|---|---|
| redesign number | x1.004 / x1.008 / x1.012, 15 agent-hours | M of a G (`RD/d2-engine.md:231`; `docs/research/27-m2-month14-plan-research.md:107-130`) |
| my bounds, TS run 20.985 G cycles (M: `RD/r3-engine.md:98`, `:112`; the probe block 0.548 G = 2.61% of it, `:102`) | | |
| - no multiply: at most 40,514,317 probes x 2 cycles = 81.0 M | at most x1.0039 | D on G (2 cycles) |
| - no D1 miss at a probe: at most 17,811,230 x 9.5 cycles = 169.2 M | at most x1.0081 | D on G (9.5 cycles) |
| - no conflict miss: 179,757 x 300 cycles = 53.9 M | at most x1.0026 | D on G (300 cycles) |
| my center for this form | about x1.005 to x1.006 | G |

A caution (G): a smaller table does not remove the misses of a cold tail. A key that is used one time between two flushes misses in a table of any size. So the L1d part can be worth less than its bound. TD-5c step B measures that.

### 3.7 Frozen lines

| line | text | effect | G8 |
|---|---|---|---|
| H16 "recording policy (gated)" | stub cache size, hash, probe place; it freezes at the A4 gate = M8 exit; before that G8 does not count (`H16:235`) | a change of a gated part; a change-log row in the form of `H16:310`, `:313`, `:319`, `:320` | 0 (M of the rule; D for this change) |
| H16 safety rules | the table is emptied at every collection (`H16:233`) | unchanged; primary and victim are both emptied | 0 |
| H16 IC lists (append-only) | the stub cache operations load, store, define (`H16:236`) | unchanged | 0 |
| H16-Q3 | "one table per isolate" (`H16:134`) | still one object; add a dated note (regions, victim) | 0; +1 only if a reviewer reads the regions as a rewrite of the feedback core (G; rule `docs/adr/README.md:70-80`) |
| H15 dispatch core | 290 handlers, at most 4 handler args (`H15:50`, `H15:125`) | unchanged in merge heads; no 5th arg (`H15:135`) | 0 |
| rule 81 golden | x64 entry saves: `ics SetNamedProperty 3`, `ics DefineNamedOwnProperty 3`, GetNamed* not listed = 0 (`crates/ep9_vm/tests/golden/handler-frames.linux-x64.txt:31`, `:33`) | must stay equal; the side copies must have the same rows | CI gate (`docs/plan/10-quality.md:279`) |

Who approves a G8 call: `docs/adr/README.md:62-66`. The lane does not settle a disputed kind; it hands it back.

---

## 4. NL-1 stage 1 (the FI word: 4 -> 3 dependent loads)

### 4.1 Code today (M)

```
 ic::entry (crates/ep9_vm/src/ic.rs:386-392)
   feedback::vector(fi)        feedback.rs:98-103   load fi.feedback (pointer), null test, load *slot
   is_cell_bits(v)                                  cell test
   feedback::key / value       feedback.rs:199-209  load from the cell

 chain (feedback.rs:3-14):   fp-4 -> FunctionInfo -> .feedback -> unit root slot -> FEEDBACK cell -> key
                             load 1                  load 2       load 3            load 4
```

- `FunctionInfo` is `#[repr(C)]`; "New fields go at the end" (`crates/ep9_vm/src/function_info.rs:54-56`). `feedback: Cell<*const feedback::Slot>` at `:77`. M
- The only writer of `fi.feedback` is `feedback::make` (`crates/ep9_vm/src/feedback.rs:183`); the slot gets its cell one line before (`:182`). M (grep of `feedback.set(` in `crates/`: 1 hit)
- The 3 constructors set it to null (`function_info.rs:161`, `:190`, `:214`). M
- The slot is a strong root; the unit owns it (`feedback.rs:68-88`; `H16:34`). Cells never move today (`crates/ep9_vm/src/interp/mod.rs:141`). M
- Prior design of the same lever (month 12): DL:6372 (row M12-P3-PICK: stage 1 FI-WORD, 4 -> 3 loads; 433.4 M IC runs per TS run; center x1.005, high x1.012; break-even 0.86 cycles per IC run). M

### 4.2 The change

```
 FunctionInfo (repr(C))                         feedback::make (feedback.rs:144-184)
 +------------------------+                       slot.init(cell)          :182
 | ... all fields today   |  offsets unchanged    fi.feedback.set(slot)    :183
 | feedback  (+104)       |  stays                fi.vector.set(cell bits) new, after :183
 | ...                    |
 | vector: Cell<u64>      |  NEW, at the END; starts as UNDEFINED bits (not a cell)
 +------------------------+

 ic::entry_fi(fi, i):   v = fi.vector.get();  if !is_cell_bits(v) { return None }
                        Some((feedback::key(v, i), feedback::value(v, i)))
```

| item | decision | why |
|---|---|---|
| the word | `vector: Cell<u64>` = the FEEDBACK cell bits; UNDEFINED when there is no vector | one cell test does the job of the null test + the cell test (about 3 fewer instructions of the 41 on an x64 mono hit, `ops.rs:2889-2900`; G) |
| place | at the end of `FunctionInfo` | the rule at `function_info.rs:54-55`; no offset of today moves. The size grows from 168 B to 176 B (D). The size is the stride of the info arrays; no handler holds that stride (§2.2 row 10) |
| place rejected | next to `feedback` (+104) | it moves later fields; other handlers change bytes |
| writers | `feedback::make` only; the 3 constructors set UNDEFINED. No arm test: the word is written in every arm (§2.4) | 1 writer today (§4.1). `make` is not handler code (§2.2 row 11, G) |
| value with no vector | UNDEFINED, never 0 | each feedback slot holds Value bits, never 0 (`feedback.rs:82`); a later copy of the word into a frame slot stays a valid Value (§5 rule 9) |
| readers | new `ic::entry_fi`, used only by the one-byte forms of the 4 ring handlers (0x21, 0x9e, 0x24, 0x25) through bit 1 of the const param `V` on `load_or_mega_len` / `store_or_mega`. In the one source of a merge head the pick is "bit 1 and `next == pc + LEN`" for a load (the scale test of `ic.rs:2533`, which folds in each handler) and the code after the scale test of `ic.rs:2843` for a store. So a prefixed form reads through `ic::entry` in every head | ring R1 only: about 426 M of 433.4 M IC runs (D: 136.13 M + 221.87 M + 68.0 M; M at `S/m2/m12/p3/nl1-estimate.md`, DL:6372) |
| not changed | Wide / ExtraWide forms (§2.2 rows 6, 7), `ic::load` (GetNamedPropertyFromSuper, `ops.rs:1145-1160`), `ic::store`, globals, keyed, calls (`ops.rs:523`, `:554`), literals, profile | they keep `ic::entry`; their handlers stay byte-equal |
| layout export | none: no `FI_VECTOR` in `crates/ep9_vm/src/layout.rs:209-222` | no native reader. `VM_LAYOUT_VERSION` stays 1 (`crates/ep9_vm/src/versions.rs:109-118`); the pins in `crates/ep9_vm/src/tests/layout5.rs:377-385` and the goldens (`crates/ep9_vm/tests/golden/h20-core.txt:453`, `public-api.txt:1409`) stay equal |
| cache lines | per function the same count as today: today the FI+104 line and the unit slot line; then the FI+104 line (frame entry code still reads it) and the FI.vector line | D; G for the time effect |
| GC | the unit root slot stays the owner and the root. The word is a copy. It is correct while cells do not move (`interp/mod.rs:141`) | when cells move (later), the mover must pin FEEDBACK cells or write the word again; the same class as a JIT absolute address |
| debug check | `debug_assert!` in `entry_fi`: the word equals `*fi.feedback` when `fi.feedback` is not null | finds a second writer early |

### 4.3 Gain and the count line

- Gain: x1.000 / x1.005 / x1.012, 10 agent-hours; "a design with its count line" (`RD/d2-engine.md:232`). M of a G
- Count line (0 boxes of timed work; cachegrind in TD-5c, arm K vs arm L, TS, jitless). The expected values are my choice (G):

| line | what is printed | kind (K-5 fix) |
|---|---|---|
| N1 | `Dr(L) - Dr(K)`; expected about 0.35 G or more (1 load fewer on about 426 M ring runs) | information |
| N2 | `Ir(L) - Ir(K)`; expected about 0.70 G or more | information |
| N3 | total `D1mr(K) / D1mr(L)`; expected 1.002 or less (cache model) | information |
| N4 | disasm: 3 loads from fp-4 to the key in the 8 fast side handlers of V = MN (and of V = N); entry saves not up (rule 81 golden) | build check, as a test of §8 |

- N1 to N3 give no word and drop nothing. Their expected values rest on run counts of month 12 (§10 item 4), so they can move with correct code. The first draft took NL-1 out of arm K on a fail of N1, N2 or N3; that was a model line used as a gate (`RD/redesign.md:175`).
- N4 is a check of the code form, not a model. If N4 or a test T-N1 to T-N5 fails and is not fixed before the ticket, NL-1 is not READY and arm K has no NL-1 (outcome B, §1.4). The time effect of NL-1 is decided by K vs L in the A/B. D

### 4.4 Frozen lines

| line | text | effect | G8 |
|---|---|---|---|
| `H14:42` (frames core, `H14:137`) | "T0 reaches a function's vector through the function info slot (fp-4): `FunctionInfo.feedback` points at the function's slot ..." | still true: the path starts at fp-4; `FunctionInfo.feedback` is unchanged. Add a clarify note: T0 named handlers read a copy of the slot value in the function info | 0 as a clarify. If the reviewer does not confirm the kind, the kind is rewrite ("If they disagree, the kind is **rewrite**", `docs/adr/README.md:79`). Then NL-1 spends no G8 count: §5 rule 8 |
| `H16:132` (H16-Q1), `H16:34` (K6) | per-function vector; the unit root range owns it | unchanged; a dated note | 0 |
| H15 dispatch core (`H15:125`) | handler type, at most 4 args | unchanged: no arg, no register, no frame slot | 0 |
| frame layout (`crates/ep9_vm/src/frame.rs:9-21`), `FRAME 2` (`versions.rs:104`), `IC_LAYOUT 4` (`versions.rs:101`) | | unchanged | - |
| M-R9 (`docs/plan/13-execution-modes.md:81`), "mode branches exist in 3 places only" (`13-execution-modes.md:44`) | | unchanged: no mode branch; the facts that tiers read do not change (test T-N7) | - |

Note: the T1 lane research says "T0-c (FI cache word) ... VM_LAYOUT version move" (`L/t1/research-ep9.md:172`, option table F5), and T1A asks it as its open question H38-Q8 (`L/t1/adr-draft.md.pre-fix:152`). The check settled it (CK:94, CK:165 item X-2): **no move for NL-1.** VM_LAYOUT owns "the FunctionInfo offsets (`layout::FI_*`, `FI_FEEDBACK` included)" that native code bakes in (`versions.rs:109-112`); a new last field moves no `FI_*` and adds no export. `VM_LAYOUT_VERSION` goes 1 -> 2 only when an `FI_VECTOR` export lands for native readers. M (the lines), D

---

## 5. How NL-1 and NL-2 fit (NL-1 must not block NL-2)

NL-2 = the IC address form of the T1 ADR draft (H38; T1A, section "NL-2: the address chain, the options and the G8 status"). It is form F in 2 steps: step 1 = the `FunctionInfo` word, that is NL-1 of this design; step 2 = each header writer copies the word to a new frame slot fp-9 (FRAME 3) and each IC site reads fp-9. M (T1A rows "N: a cache word in FunctionInfo", "Step 1 = NL-1", "Step 2 = the NL-2 car". T1A is under edit in the same fix round, so this file cites it by row name; the lines of its first form are in `L/t1/adr-draft.md.pre-fix:60`, `:63`, `:66`, `:139`.)

**Orchestrator decision (M: OL:2376, row M6-ORCH-1972, decision (1)):** the NL-2 product call takes the default. NL-2 is a car after car 3, not before 2026-12-08. Its G8 +1 on the Frozen H14 "frames core" is spent only at a MERGE word. The car has a KILL line. Dates: `RD/redesign.md:195-202`. The numbers: T1 = H38, the x86 TS root cause = H39 (OL:2376, decision (3)).

```
 date     12-02..04        12-05/06            12-03                    not before 12-08
          K set build      car 3 read+merge    H38 (T1 ADR) accept      NL-2 car = step 2 of form F (KILL line;
                                                                        G8 +1 only at its MERGE word)
 NL-1     in arm K   --->  in MH_K or out      step 1 of form F is      adds fp-9 (FRAME 3); moves the readers
                                                the FI word of NL-1      from the FI word to the frame slot
```

| # | rule of fit | mark |
|---|---|---|
| 1 | NL-1 touches no frozen line (§4.4). So each NL-2 option stays open: T0-a frame slot, T0-b 5th arg or pinned register, T0-d `Cx` field, T1-a absolute address in the IC cell, T1-b register, T1-c fp-4 (option names from `L/t1/research-ep9.md`, F5). | D |
| 2 | One accessor: `ic::entry_fi` is the only reader of the word. NL-2 changes that one function (or its callers' const param) to read a frame slot, a register or a `Cx` field. | D |
| 3 | The word is private (no export, no golden). NL-2 can delete it, or export it by its own ADR (T1-b can load it at function entry: then 2 loads). | D |
| 4 | NL-1 is NL-2 option T0-c (the FI cache word, 3 loads), and H38 takes it as step 1 of form F. It is the only T0 option inside the frozen lines; the T1 research says "the T1 half of NL-2 fits inside the frozen lines; the T0 half does not". So NL-1 gives the part of the gain that needs no G8 call. | M (research text; T1A row "N"), D |
| 5 | The gain of NL-2 is then measured on top of the NL-1 base. The total is the same; the split moves. The ticket of NL-2 must say that its base has NL-1. | D |
| 6 | If the H38 fix round or its accept changes form F so that it has no FI word: NL-1 leaves arm K, arm L merges. No other member changes (NL-1 is bit 1 of `V` only). With the decision above this case is not expected. | D |
| 7 | NL-1 does not take the G8 call of NL-2. That call is 1 rewrite of the H14 "frames core" (FRAME 3, the fp-9 slot), counted only at the MERGE word of the NL-2 car (OL:2376). `RD/r3-engine.md:265` names "H15 core / handler ABI" for it; H38 corrects that to the H14 frames core (T1A, "G8 status"; OL:2376). | M, D |
| 8 | (K-9 fix) The `H14:42` note of NL-1 is proposed as a clarify (§4.4). If the reviewer does not confirm that kind, the kind is rewrite (`docs/adr/README.md:79`). Then NL-1 does not merge in car 3: arm L merges, and the FI word goes into the NL-2 car as step 1 of form F, where the one G8 +1 covers the whole form ("One design, one G8 call", `RD/d2-engine.md:245`). So NL-1 never spends a G8 count of its own, and the 2 cars never spend 2. The lane hands the kind back; it does not settle it (`docs/adr/README.md:62-66`). | D |
| 9 | The word holds UNDEFINED when there is no vector, never 0. So step 2 can copy it to fp-9 as it is: every word of the VM stack is a valid Value (`H14:40`), and a feedback slot never holds 0 (`feedback.rs:82`). The first form of T1A said "the cell bits, or 0" (`L/t1/adr-draft.md.pre-fix:66`); the check sent that to the T1 lane (CK:164, item X-1). | M, D |
| 10 | A KILL of the NL-2 car changes nothing here: NL-1 stays if car 3 merged it (T1A, section on the KILL case). | M |

The like-for-like load gap is 2 (ep9 4 loads, V8 2 loads: `E/v8/src/interpreter/interpreter-assembler.cc:822-824` `LoadFeedbackVector` from the frame, `E/v8/src/execution/frame-constants.h:793`). After NL-1 the gap is 1 at the ring sites. NL-2 closes the last one. M (V8 lines), D

---

## 6. TD-5c: the information job (cachegrind cache model, ep9-x64, untimed)

### 6.1 What the job is (K-5 fix)

The accepted text (M):

| text | where |
|---|---|
| "cachegrind (TD-5c as information)" | `RD/redesign.md:219` |
| "TD-5c is an untimed information job; it does not gate the build" | `RD/redesign.md:359` |
| STOP: "a model line or a cause read as a gate for a build" | `RD/redesign.md:175` |
| KEEP: "rule 13 (Ir cap)" | `RD/redesign.md:178` |

The inputs that the redesign replaced (M): MEGA-LEAN "Gate before the build: TD-5c" (`RD/d2-engine.md:231`); "E3 TD-5c: the probe line reads under x1.008 -> drop MEGA-LEAN" (`RD/r3-engine.md:336`); the process lens names that line as the thing to stop (`RD/d3-process.md:127`). The first draft of this file kept 3 model lines as drop lines (A2, B3, N3). That was against the accepted text (CK K-5).

So in this design (D):

| kind | lines | effect |
|---|---|---|
| pick | A1, A2 | they choose the hash and the size class of the form. They drop nothing |
| count line of the built code (an exact count; no cache model) | B1 (instructions: rule 13 is KEPT), B2 (generic misses by `ic-stats`: more misses than today = a cache that does not work) | a fail that is not fixed before the ticket takes MEGA-LEAN out of the car (outcome C, §1.4) |
| build check (disasm, tests) | N4, T-N1 to T-N5 | a fail that is not fixed before the ticket: NL-1 is not READY (outcome B) |
| information (cache model, price, expected counts) | B3, B4, N1, N2, N3, F, J | printed. No word. No drop |

TD-5c does not hold the build start. The time question has one judge: the A/B, with the K -> L fallback. A model line as a drop line needs an orchestrator row that changes RD-2 (DL:6952); this design asks for none.

### 6.2 Queue line and stage

Form M: `S/m2/m16/tools/vm/README.md` (line form `<id> | <kind> | <job script> | <head sha> | <needs> | <DL row id>`; stage dir with `job.sh`, `check.env` (`SHA=`), `SHA256SUMS`, `GET`; only the orchestrator runs `runner.sh --run`).

```
 td5c-k3 | untimed | td5c-k3/job.sh | <R_K head sha, from git> | - | <DL row id, from the orchestrator>
```

Stage `td5c-k3/`: `job.sh`, `census2.py`, `read2.py`, `cg-model.patch`, `check.env`, `SHA256SUMS`, `GET` (= `out/td5c.txt out/td5c.txt.sha256 out/cg/*.out out/census.txt out/host.txt`).

### 6.3 `job.sh` spec (not a file yet; the impl role writes it; no step here ran)

```
 set -euo pipefail
 # 0. head and host
 test "$(git -C ~/ep9 rev-parse HEAD)" = "$SHA"                       # check.env
 getconf LEVEL1_DCACHE_SIZE LEVEL1_DCACHE_ASSOC LEVEL1_DCACHE_LINESIZE \
         LEVEL2_CACHE_SIZE  LEVEL2_CACHE_ASSOC  LEVEL2_CACHE_LINESIZE   > out/host.txt
 lscpu | grep -E 'Model name|L1d|L2' >> out/host.txt
 cat /sys/kernel/mm/transparent_hugepage/{enabled,defrag}            >> out/host.txt

 # A. census (no ep9 build): python3 -I census2.py <trace> > out/census.txt
 #    trace = the month-14 reference key trace (23.1 M records of 16 B), put with the stage
 #    forms  = today  +  {P1,P2,P3,P4} x {xs, as}, split regions, victim 1024+1024 with swap
 #    per form and region: primary hits, victim hits v, true misses m
 #    cost = v x 60 + m x 300        (cycle units; the 2 constants are fixed here, G)

 # B. cachegrind: builds a-jit and a-jitless of R_K (one binary each, all arms inside)
 #    patch bench-set.mjs cgRun (.github/scripts/bench-set.mjs:359-366): --cache-sim=yes
 #    model A (information; the host model): --I1/--D1 = host L1 values, --LL = host L2 values (from step 0)
 #    model B (information): --I1=32768,8,64 --D1=32768,8,64 --LL=1048576,8,64  (the month-14 model)
 #    --branch-sim=yes ; env EP9_HASH_SEED=1 EP9_GC_HELPERS=0 EP9_SET_ARM=<v>   (bench-set.mjs:369)
 #    arms v = 00, 01 (M), 0D (L), 0F (K) ; rows = TS + guard rows (t0-prop, raytrace, deltablue, splay)
 #    1 more build with --features ep9_vm/ic-stats (crates/ep9_vm/Cargo.toml:38) for arms 00, 01:
 #      lines "ep9 ic-stats: stub-cache <op> hit=.. miss=.." (crates/ep9_vm/src/ic.rs:2043)
 #    python3 -I read2.py out/cg > out/td5c.txt      (per arm: Ir, Dr, D1mr, LLdmr, Bcm, Bim;
 #                                                    D1mr at the probe sites by function)

 # C. THP pre-check: one TS run with EP9_SET_ARM=10 (H) ; read AnonHugePages of /proc/<pid>/smaps_rollup
 sha256sum out/td5c.txt > out/td5c.txt.sha256
```

- The cachegrind call today uses `--cache-sim=no` (`.github/scripts/bench-set.mjs:361`); the month-14 job used a tool patch for `--cache-sim=yes` (`S/m2/m14/counts/named/named-cachesim-tools.patch`). M
- A fresh key trace at R_K is optional (a port of `S/m2/m14/counts/named/named-count-head.patch` as a `stub-trace` feature). Without it, step A uses m13-p1 shapes (before the car-1 members). D
- Untimed: no time value is read. The job can share the VM with other untimed jobs. D

### 6.4 Lines

| line | test | kind | effect |
|---|---|---|---|
| A1 | pick the hash with the lower cost at class P3; a tie within 2% -> `xs` | pick | - |
| A2 | pick the smallest class with cost <= 53.9 M units (= today: 179,757 misses x 300, §3.6). If no class passes: pick the class with the lowest cost and print the gap | pick | no drop |
| B1 | `Ir(M) <= Ir(0)` on TS, and each guard row inside the Ir cap of rule 13 as the ticket states it (the cap value is not read in this lane; the "+0.5%" of the first draft was G) | count line | DROP MEGA-LEAN if not fixed |
| B2 | stub-cache generic misses (`ic-stats`): `miss(M) <= miss(0)`, load and store | count line | DROP MEGA-LEAN if not fixed |
| B3 | total `D1mr(M) / D1mr(0)` in model A; expected 1.002 or less | information | - |
| B4 | price = dD1mr x 9.5 + dBcm x 13 + dmisses x 300 + probes x 2 (cycle units, G) | information | printed beside the x1.008 line of `RD/r3-engine.md:336` |
| N1-N3 | §4.3 (arm K vs arm L) | information | - |
| N4 | §4.3 (disasm of the side handlers) | build check | NL-1 not READY if not fixed |
| F, J | `Ir` of arms F and J vs arm 0 | information | for their roles |
| C1 | `AnonHugePages > 0` in the arm-H run | pre-check | fix the patch or the VM mode before the ticket |

Output `td5c.txt`: per member the 2 count lines with `HOLD` / `FAIL`, the picks (class + hash), each information line with its expected value, the host cache values, both models. The file gives no merge word. The orchestrator writes the DL row.

---

## 7. THP probe patch

### 7.1 Facts (M)

- ep9 has no `MADV_HUGEPAGE` call; the THP mode on ep9-x64 is `madvise` (`RD/judge.md:96`; `S/m2/m16/pathb-port/tie/compare.txt:386`).
- THP is new: no research file (`RD/d2-engine.md:239`). Gain x1.00 to x1.03, 4 h + 1 session, with the kill line (`RD/d2-engine.md:236`; `RD/redesign.md:345`). M of a G
- Cage: 64 GiB reserve, 4 GiB alignment, a multiple of 2 MiB (`crates/ep9_platform/src/va.rs:49`, `:52-55`).
- Heap chunks are 256 KiB (`crates/ep9_heap/src/layout.rs:30`; `crates/ep9_heap/src/memory.rs:1-28`). Commit = `mprotect` RW (`crates/ep9_platform/src/sys/unix.rs:131-145`). Decommit = `mmap(MAP_FIXED, PROT_NONE)` (`sys/unix.rs:153-171`).
- V8 calls `madvise(MADV_HUGEPAGE)` only under `#if ENABLE_HUGEPAGE` (`E/v8/src/base/platform/platform-posix.cc:197-208`). So node does not ask for huge pages by default, and the gate ratio moves like the A/B. M (the V8 lines), D on G (the default build flag of node)

### 7.2 The patch (Linux only; `#[cfg(all(target_os = "linux", not(miri)))]`; bit `THP`)

```
 set_arm_init()  ->  HeapConfig.huge_pages = bit THP  ->  Heap::new (crates/ep9_vm/src/isolate.rs:294)
                                                             |
 Memory::reserve (memory.rs:147-171)   advise_huge(whole cage)            madvise(MADV_HUGEPAGE); errors ignored
 Memory::commit  (memory.rs:318-333)   first use of a chunk in a 2 MiB group:
                                         mprotect RW the whole group (8 chunks); flag `os_rw` per chunk
                                         the heap counter `committed` counts the asked chunk only
 Memory::decommit (memory.rs:337-352)  as today (mmap PROT_NONE), clear `os_rw`, advise_huge(range) again
```

| file | function | change |
|---|---|---|
| `crates/ep9_platform/src/sys/unix.rs` | new `advise_huge(addr, size)` beside `commit` `:131-145` | `madvise(MADV_HUGEPAGE)`; a failure is not an error |
| `crates/ep9_platform/src/va.rs` | new `Reservation::advise_huge` beside `commit` `:185`, `decommit` `:199` | checks the range, calls `sys` |
| `crates/ep9_heap/src/heap.rs` | `HeapConfig` `:99` | new `huge_pages: bool`, default false |
| `crates/ep9_heap/src/memory.rs` | `reserve` `:147-171`, `commit` `:318-333`, `decommit` `:337-352` | above; the group is clamped to the reservation (small test cages) |
| `crates/ep9_vm` | before `Heap::new` (`isolate.rs:294`) | sets the config from the bit (read head) |

Why commit ahead (G): a 256 KiB commit makes a writable range smaller than 2 MiB. The first touches then fault 4 KiB pages. Only the background collapse can make a huge page later, and a 4 s run is too short for it. With the whole aligned group writable, the first touch can fault one 2 MiB page.

Costs to watch (D): a touched group can take 2 MiB of RSS where today it takes the touched 4 KiB pages. A wrong write into a chunk that the heap did not commit, in a group that is writable, does not fault any more. The probe accepts this; a merge form needs a review of it (`docs/adr/H23-limits-and-failure-policy.md`, `docs/adr/H09-pages-and-side-metadata.md`).

### 7.3 The probe and the kill line

| item | value |
|---|---|
| binary | R_K (the same binary as the car read), arm `H` = 0x10 |
| ticket (K-7 fix) | ONE ticket for the head R_K names both reads: the probe session (arms `0`, `H`, `0'`) and the car read (the arm table of §1.4), with each line of both. It is pushed before the probe session. Rule 96 is KEPT: "All lines are fixed before the data. A head is read once" (`RD/redesign.md:175`). The plan has the probe as 1 session of car 3 (`RD/redesign.md:345`; `RD/d2-engine.md:236`). So the 2 reads of R_K are legal only as one registered read. The first draft wrote the ticket after the probe |
| session | 1 timed session, arms `0`, `H`, `0'`, builds jit and jitless, TS + the guard rows, 31 rounds |
| pre-check | C1 of TD-5c (`AnonHugePages > 0`), before the ticket |
| kill line 1 | TS A/B (arm H / arm 0, jitless, median) above 0.990 -> DROP (`RD/redesign.md:345`) |
| kill line 2 | a G7 memory cap fails -> DROP. G7: RSS <= 1.2 x node --jitless, <= 1.8 x d8 --jitless (`docs/PLAN.md:164`) |
| proxy for line 2 in the probe | peak RSS (arm H) / peak RSS (arm 0) above 1.40 on any row -> DROP |
| why 1.40 | today ep9 / node-jitless = 0.751 and ep9 / d8-jitless = 1.219 at the worst row (`S/m2/m16/pathb-port/tie/compare.txt:148`, `:150`). Room = 1.2 / 0.751 = 1.598 and 1.8 / 1.219 = 1.477. 1.40 is under both. D |
| the true G7 read | MEMREAD at GR-3 (not the probe) |
| KEEP | the bit joins arms K and L (0x1F, 0x1D) by the table of §1.4, which is in the same ticket: the probe word picks the hex pair, and no line is written after the probe data. The car read gives the 2 sessions that AB-STD-1 needs |
| DROP | the car read runs the pair without the bit (0x0F, 0x0D), by the same table |
| merge form | default on for Linux with a config switch; an ADR fill on H28 (a new platform call) and a note on the H09 commit unit; G8 0 (G) |
| not possible | TLB miss counts: the VM has no PMU for guests and cachegrind has no TLB model (G for the VM; D for cachegrind: its options are I1, D1, LL) |

Risk 12 of the redesign names the same thing: THP has a switch, the G7 caps read 0.75 vs 1.2 (`RD/d2-engine.md:432`). M

---

## 8. Tests

All builds and tests run as VM check jobs. The Mac runs `cargo check` and `fmt` only. New VM tests must pass in the release profile too.

| id | test | base in T |
|---|---|---|
| T-M1 | unit: index in range for each class; insert then probe returns the handler; a Load entry never answers a Store or a Define | `crates/ep9_vm/src/tests/stub_cache.rs:248` |
| T-M2 | H16 safety checks in arms 0, M, K: each table (the table of today; primary + victim) is empty after every GC; an entry keeps nothing alive | `tests/stub_cache.rs:153`, `:198` (named in `H16:233`) |
| T-M3 | victim: 2 names in one primary entry, 2 shapes in one primary entry: the fast probe misses, the runtime call (`probe_full`) answers from the victim and swaps, the next fast probe hits | helpers `tests/stub_cache.rs:1201`, `:1322`; tests `:1250`, `:1367` change |
| T-M4 | property test "no false hit": random inserts, probes and flushes against a reference map; a hit must equal the map | new |
| T-M5 | all 35 stub cache tests in each arm (`Runtime::set_arm_for_test` of the read head) and in each expansion of `Dispatch::ALL` (the match loop has the pick of S-3 place 4) | `tests/stub_cache.rs`; `interp/mod.rs:101-106` |
| T-M6 | T-M1..M5 in the release profile | - |
| T-M7 | test262 subset with `--gc-stress` in arms 0 and K (a VM job) | - |
| T-M8 | `cargo xtask disasm-check --frames`: the rows of the base handlers are equal to the golden; each hot side copy has the save count of its base row |
| T-M9 | S-5: after a megamorphic run in an arm with bit M the table of today has 0 entries in use; after the same run in arm 0 the lean regions have 0. A V = 0 probe in arm M misses, and the load or store still gives the right value | new; `StubCache::len` (`stub_cache.rs:123-127`) |
| T-M10 | prefixed forms: a megamorphic `Wide` 0x21, 0x9e, 0x24 and 0x25 hit the stub cache in arms 0, M and K (`step_cold`, S-3 place 3), with the same hit counts as the head with no switch | `crates/ep9_vm/src/tests/stub_cache.rs:955` (the `Wide` 0x21 case of today); new cases for 0x9e, 0x24, 0x25 |
| T-A1 | the value form of §1.3: `0`, no value and each 2-digit value up to `1F` give their bits; any other text ends the process with an error (a test of the parse function, and 1 run of the binary) | `82d5acb8` `set_arm.rs:84-100` is the form | `crates/ep9_vm/tests/golden/handler-frames.linux-x64.txt:15-16`, `:31`, `:33` |
| T-N1 | the word equals the unit slot bits; UNDEFINED exactly when `fi.feedback` is null; at each of the moments a vector is made | extend `crates/ep9_vm/src/tests/feedback.rs:132` |
| T-N2 | host and stub function infos hold UNDEFINED | `function_info.rs:168-192`, `:195-216` |
| T-N3 | the IC tests (31), the star-dst and accessor IC tests in arms 0 and K | `crates/ep9_vm/src/tests/ic.rs` |
| T-N4 | a vector made while the frame runs is seen by the next named load of that frame | `H14:42`; `feedback.rs:132-136` |
| T-N5 | the layout pins and the goldens are byte-equal | `crates/ep9_vm/src/tests/layout5.rs:377-385`; `crates/ep9_vm/tests/golden/h20-core.txt:453`, `public-api.txt:1409` |
| T-N6 | the disasm check N4; N1 to N3 are printed as information | §4.3 |
| T-N7 | the facts export is equal in arms L and K | `docs/plan/13-execution-modes.md:81` (M-R9) |
| T-H1 | `Memory` unit tests: commit ahead, decommit then commit again, the heap limit, a cage smaller than one group | `crates/ep9_heap/src/memory.rs` tests |
| T-H2 | the heap tests and the test262 gc subset in arm H on both VMs (arm64: the call must be harmless) | - |
| T-H3 | smaps check (C1) | §6.3 step C |
| R-C | the 6 lines of §2.3; line 5 is the source check of rule S | - |

---

## 9. Build order and cost

```
 0  census step A on the old trace (no build)                      -> hash + class, first pick
 1  R_K base: car-2 merge head + switch module (2-hex-digit value form) + cx_table + side module skeleton
    with the 3 side sets as V = 0 copies ; R-C line 1 must read 0 changed at this step (the seam frame alone)
 2  impl A: MEGA-LEAN          impl B: NL-1, then the THP patch     (at most 2 compiling agents)
    LIST-FIT, JIT-LEAN-V2: their own roles
 3  heads MH_K, MH_L ; R-C job (6 lines, both targets) ; VM check jobs (tests of §8)
 4  TD-5c job (untimed, information + B1, B2, N4, C1)
 5  ONE ticket for R_K: the probe session + the car read, arms by outcome (§1.4), pushed before any session
 6  THP probe session (timed, 1 session) ; car 3 read (2 sessions) ; merge K or L
```

| member | agent-hours (G) | source |
|---|---|---|
| MEGA-LEAN | 15 | `RD/d2-engine.md:231` |
| NL-1 | 10 | `RD/d2-engine.md:232` |
| LIST-FIT | 4 | `RD/d2-engine.md:233` |
| JIT-LEAN-V2 | 8 | `RD/d2-engine.md:235` |
| THP | 4 + 1 session | `RD/d2-engine.md:236` |

Gain of car 3 (K-3 fix):

| what | jit / jitless | mark |
|---|---|---|
| car 3 alone (K set + JIT-LEAN-V2) | x1.016 / x1.015 | D on G: 1.0734 / 1.0561 = 1.0164 and 1.0697 / 1.0543 = 1.0146 (`RD/redesign.md:459-462`; the CALC term `k = 1.0146*(1.0018 if b=="jit" else 1.0)`, `RD/redesign.md:436`) |
| the stack after car 3 (cars 1 + 2 + T' + 3) | x1.073 / x1.070 | G: `RD/redesign.md:101`; the rows of that table add up (column "Merged", `RD/redesign.md:95`) |
| the first 3 K members | x1.0146 | G: `RD/d2-engine.md:238` |

The first draft gave x1.073 / x1.070 as the gain of car 3. That was the stack, not the car. All gains are G (`RD/redesign.md:413`).

---

## 10. Risks, conflicts in the inputs, not verified

Risks:

| # | risk | hold |
|---|---|---|
| 1 | side copies move code placement of the 4 hottest handlers; the TO-BOOL side copies of SET-16 are the precedent | §2.4; the ticket names the precedent |
| 2 | the victim swap has a bug -> a wrong handler for a key | T-M3, T-M4, T-M7; the key and the name are both compared on each path |
| 3 | a second writer of the vector slot appears later -> a stale word | the debug check in `entry_fi`; T-N1 |
| 4 | the NL-1 counts read as expected but the time does not move | the K / L pair shows it; L is the fallback |
| 5 | THP raises RSS above a G7 cap | kill line 2 and its proxy; the bit is off by default in the probe |
| 6 | the census trace is old (m13-p1, before the car-1 and car-2 members) | optional fresh trace; step B runs on R_K |
| 7 | a reviewer calls an ADR note a rewrite | hand it back (`docs/adr/README.md:62-66`); do not settle it in the lane. For the `H14:42` note of NL-1: §5 rule 8 |
| 8 | a base handler changes in arm 0 all the same (the fold, `is_mega`, `make`: §2.2 limits) | R-C line 1 before any box; step 1 of §9 reads the seam frame alone; the fixes are named in §2.2 |
| 9 | a path that reaches the stub cache is not in rule S | S-5: it misses and takes the generic path (right value, more time); T-M9, T-M10; R-C line 5 |

Conflicts found in the inputs (M):

| # | one text | other text |
|---|---|---|
| 1 | TD-5c is a gate (`RD/d2-engine.md:231`, `RD/r3-engine.md:336`) | TD-5c is information (`RD/redesign.md:219`, `:359`; `RD/d3-process.md:127`). Settled: the redesign text is the accepted one (§6.1) |
| 2 | K-SET designer model in the d2 lens | "1 design fable" (`RD/redesign.md:232`) |
| 3 | "4 loads vs 1" (`RD/r3-engine.md:115`) | like for like 4 vs 2 (`L/t1/research-ep9.md` §2.3). Settled the same way in OL:2376 |
| 4 | T0-c needs a VM_LAYOUT move (T1 research, F5) | no export -> no move (§4.4). Settled by the check: no move (CK:94, CK:165) |
| 5 | "the 596 `ep9h__` handlers" (`RD/redesign.md:155`; DL:6961) | the base has 580; 596 was the SET-16 read head (`RD/r3-engine.md:196`; `S/m2/m16/car1/ticket-inputs.md:89`). §2.3 |

Not verified:

1. The L1d size of the host (AMD EPYC 9V45, `S/m2/m16/pathb-port/tie/compare.txt:9`) is in no file that I read. "48 KiB" is G. Step 0 of the job prints it.
2. The cycle constants 2, 9.5, 13, 60, 300 are G.
3. The census has no row for the exact form of §3.4 (regions + victim + swap). The nearest rows are "1024 x 2" and "2 levels". Step A measures the form.
4. The run counts (433.4 M, 426 M) are from month 12; the probe counts from month 14 (m13-p1). The car-1 and car-2 members can move them.
5. The instruction counts of the new paths (41 -> 38) are G; no disasm exists.
6. Whether a 2 MiB first-touch fault really happens with `madvise` mode on the VM kernel: C1 checks it.
7. LIST-FIT and JIT-LEAN-V2 are not designed here.
8. I ran no script, no build, no test.
9. The byte claims of §2.2 rest on the attributes and the code text (M) and on how the compiler folds and inlines (D, G). The R-C job is the proof.
10. `size_of::<FunctionInfo>()` = 168 B is D on the field list (`function_info.rs:58-91`; `SharedSlots` = 2 boxed slices, `crates/ep9_vm/src/literal_site.rs:465`). No build printed it.
11. How `cargo xtask disasm-check` takes the 6 side expansions (counts, `--frames` rows) is not read; it is a TOOLS item.
12. The row M6-ORCH-1972 is read in OL:2376. The Ir cap value of rule 13 is not read.
13. T1A is under edit in the same fix round. It cites lines of the first form of this file (`design.md.pre-fix`); the fix moved the lines of this file.

---

## 11. Fix round (2026-11-30): the findings of CK and what changed

| ID | kind | what changed here | where |
|---|---|---|---|
| K-1 | (b) | Rule S: no run-time arm test in a function that is inlined into a handler; the const `V` goes through the whole inlined chain (`slow::set_named`, `handler_mega_store`, `get_named_cold_len`, `get_named_cold`, `handler_mega_load`, the probes). The run-time test is in 5 named places that are not handlers (`probe_full`, `insert_rt`, `step_cold`, the match loop, `cx_table`). The proof names each base handler that could change (26 symbols + 3 classes) and why it does not. The texts of §2.1, §3.4 M-V and §3.5 are new | §0, §2.1, §2.2, §3.4, §3.5, §8 (T-M9, T-M10) |
| K-2 | (b) | The V = N side set is built, so outcome C has an arm in R_K. The value of `EP9_SET_ARM` is 2 hex digits; any other value ends the process with an error; `cx_table` has a `match` with no wildcard | §1.3, §1.4, §2.1, §2.3, §8 (T-A1) |
| K-3 | (b) | Car 3 alone is x1.016 / x1.015; x1.073 / x1.070 is the stack after car 3 | §9 |
| K-4 | nit | 6 cites: R3:102 and R3:98, :112 (not :109); R3:336 (not :312); `interp/mod.rs:141`; `compare.txt:148`, `:150`; the quote is in `ep9_platform/src/set_arm.rs:2`; `xs` is not the census "mh" form (and its fold is now 1 xor step). Also found in this round: the pins are in `crates/ep9_vm/src/tests/layout5.rs` (the first draft had `crates/ep9_vm/tests/`) | §1.1, §3.2, §3.4, §3.6, §4.1, §4.2, §6.4, §7.3, §8, §10 |
| K-5 | (b) | DROP lines are B1 and B2 only (counts of the built code). A2 picks a class. B3, B4, N1, N2, N3 are information. N4 and the tests are build checks. The A/B and the K -> L fallback decide the time question | §1.4, §4.3, §6.1, §6.4 |
| K-6 | nit | R-C line 1: each changed base handler is on the ticket list; 0 for MEGA-LEAN and NL-1 | §2.3 |
| K-7 | nit | One ticket for R_K holds the probe session and the car read; it is pushed before the probe session | §0, §7.3, §9 |
| K-9 | nit | The TO-BOOL precedent is named; the ticket names it. If the `H14:42` note is read as a rewrite, arm L merges and the word goes into the NL-2 car | §2.4, §4.4, §5 rule 8 |
| X-1, X-2 | (c), for the T1 lane | this file keeps UNDEFINED and "no VM_LAYOUT move"; both are stated for the T1 lane | §4.2, §4.4, §5 rule 9 |
| decisions | OL:2376 | NL-2 = a car after car 3 (not before 2026-12-08), G8 +1 only at its MERGE word, KILL line; T1 = H38, the root cause = H39; the base is `f6acf74d` | header, §5 |

New facts of this round that CK did not have (each M, with its cite in the section):

1. The probe is in 2 base handler symbols, not 4: the `ics` `_cold` symbols are forward jumps to the `sib` ones (`dsl.rs:848-850`, `:854-869`). §2.2 rows 3, 5.
2. The `Wide` and `ExtraWide` handlers run the fast body of a prefixed 0x21 (`ops.rs:866-885`; `tails.rs:61-73`), so they are on the list of §2.2 (rows 6, 7). They do not change, because the scale test folds.
3. `parse_handler` knows only the class words `tail` and `exit` (`tools/xtask/src/disasm.rs:478-482`). So the side symbols need the class `tail`. §2.3.
4. `FunctionInfo` infos are in arrays (`unit.rs:100`), so the new word changes a stride. No handler holds the stride. §2.2 row 10.
5. `ic::is_mega` is `#[inline]`, not `always` (`ic.rs:688-689`). §2.2 limit 2.
