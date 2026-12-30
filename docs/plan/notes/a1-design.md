# A1-D: design of A1 (code cache, bytecode units, `ep9c`, snapshot binding)

Status: a plan note (a design, not an ADR), copied from the design round of 2026-12-08 (round 3). DL row A1-D. In the copy only the cites of round files changed: the files that are not in the repo keep their scratch short form `S/...`.

Lane L6 (AOT). Plan row: S/m2/m16/fwd/plan.md:194. Written 2026-12-08. Status: a design. Nothing here ran. [2026-12-14: PR-A is built (code cache, unit writer, unit open, invalidation list): PR #70, merge 23e9f594 (row LANE-MERGES-11).] [2026-12-15: PR-B is built (`ep9c` stage 1 in `crates/ep9c`, its own workspace: `build --bytecode` and `inspect`; the H27-Q1 and H27-Q4 fills): PR #73, merge `74d90c8c` (row LANE-MERGES-13).] [2026-12-30: PR-C: the unit half is built (`--unit`, `--unit-dir`, 2026-12-18, row AOT-RUN); the switch of the code cache is built, off by default (row CODE-CACHE). PR-D: the readers are built (PR #260, row M4-READERS). The startup snapshot is built (`ep9 snapshot build|check`, `cargo xtask snapshot`, #327, row SNAPSHOT). The reads of the gates: [07-runtime](../07-runtime.md) section 3.]
Round 2 (2026-12-08): the fixes F1-F8 of `S/m2/m16/fwd/w8/a1d/check.md` are in; `S/m2/m16/fwd/w8/a1d/fix-log.md` lists each one.
Round 3 (2026-12-08): the fixes N1-N6 of `S/m2/m16/fwd/w8/a1d/check2.md` are in; the same fix log, part "round 3".
Marks: M = read now (file:line), D = derived from M, G = guess. Repo = the line head b4224644.
Short names: FP = S/m2/m16/fwd/plan.md. M4M = S/m2/m16/fwd/map-m4.md. AR = S/m2/m16/fwd/arch-review.md.
RT = S/m2/routes.tsv (line no.). 07 = docs/plan/07-runtime.md. 09 = docs/plan/09-milestones.md. 10 = docs/plan/10-quality.md.
13 = docs/plan/13-execution-modes.md. H35, H02, H13, H27 = the files in docs/adr. Evidence detail: `S/m2/m16/fwd/w8/a1d/notes.md`.

## 0. Summary (10 lines)

1. A1 makes 2 files of its own: a **cache entry** (`.ep9cc`, written by `ep9` at run time) and a **bytecode unit** (`.ep9u`, written by `ep9c`). The snapshot blob is C1's.
2. Both hold one serialized CompiledUnit with no source copy inside it. No machine code. No format change to the CompiledUnit (H02) or the container (H35 version 4).
3. **Key** = SHA-256 of a 7-line key text: build id, bytecode ABI, compile kind, requested unit flags, text length, SHA-256 of the exact text the front end gets. Never `source_hash`, never a path, never a time stamp.
4. A hit must give a unit that is equal to the unit the compiler gives. One test proves it on the bytecode corpus. Every other rule follows from it.
5. **`ep9c`** = a new binary crate, `aot` only, first in its own workspace (off the switch list). Stage 1: `build --bytecode <file>` and `inspect`. Many modules in one file come later, as a container extension section.
6. **Invalidation list** = 37 rows in `expectations/a1-invalidation.txt`. Each row names one test. `xtask m4-exit` part 8b reads the list against a CI log.
7. **G13 form** = one generated script (the pinned `typescript.js` + a 1-call tail), same `ep9` binary, A = source path, B = `--unit --unit-strict`. Class W: 20 or more paired rounds, best of N, line 2.0. Gate host = the Mac in a quiet window; an x64 VM reading is provisional. A wrong path in B is an error, not a slow pass.
8. **C1 binding**: bytecode holds no heap reference, so a cache entry and a bytecode unit do not depend on the snapshot. Every A1 load function takes a `&HostInfo`, so C1-b changes only the caller.
9. The cache is **OFF by default** in `ep9` until its own read row (class E), because the gate kits run `ep9 <file>`. This follows AR A2 for T1. The flags PR keeps today's start order; "isolate first" is its own class E merge.
10. Top risk: G13 can miss 2.0 because verify, load and the first run are in both paths (G). Step S0 measures the phases on day 1, before any format work.

## 1. What exists now

| Part | State at the line head | Mark |
|---|---|---|
| CompiledUnit bytes | `to_bytes` / `from_bytes`; header has ABI, flags, content hash, source hash, build id, source length. The content hash leaves the build id out | M: crates/ep9_bytecode/src/serialize.rs:9-17, :37-38, :450-458, :465, :530 |
| Front end | Writes 16 zero bytes as build id; embeds the source by default | M: crates/ep9_frontend/src/bytecodegen/mod.rs:86-99 |
| Unit container | Version 4. `check` runs S4 steps 1-4. `bytecode` and `source` sections are required. No blob writer in `src` (only the `.o` writer and a test encoder) | M: crates/ep9_unit/src/check.rs:1-20, :212; codes.rs:237-262, :328-330; lib.rs:47-52 |
| Snapshot blob | Format version 1, validator and header writer (C1-a, PR #47). No heap walk, no loader (C1-b) | M: crates/ep9_unit/src/snapshot.rs:1-16; docs/decisions-log.md row LANE-MERGES-3 |
| Build id | Commit + target + embedder string + `rustc -vV`. No feature, no profile, no tree state | M: H35:118 (Build id row); crates/ep9_unit/src/host.rs:6-11 |
| `ep9` CLI | One script per run. No `--unit`, no cache, no `run` word. It compiles before it makes the isolate [2026-12-18: `run`, `--unit`, `--unit-strict`, `--load-stats` and `run --unit-dir` exist; the code cache too (`--code-cache`, row CODE-CACHE)] | M: crates/ep9_cli/src/args.rs:124-170; run.rs:128, :157 |
| `ep9c` | Does not exist [2026-12-15: it exists since PR-B (PR #73, merge `74d90c8c`): `crates/ep9c`, `aot` only, its own workspace (root `exclude`), stage 1 `build --bytecode` and `inspect`] | M: M4M:27; crates/ep9_cli/Cargo.toml:9-11 |
| Runtime unit cache | In memory only, key = (kind, file, line, column, text) | M: crates/ep9_rt/src/module/units.rs:1-38, :276-287 |
| SHA-256 | Scalar until the first isolate; then the hardware body | M: crates/ep9_vm/src/set_arm_init.rs:1-11 |
| Exit reader | `xtask m4-exit`: parts 8a and 2b read the STARTUP-SET row only; part 8b has no reader [2026-12-25, lane m4-readers: parts 8a and 2b read a JSON of `tools/bench/startup/g13.mjs`, and part 8b reads `m4-exit.log`] | M: tools/xtask/src/m4_exit.rs:33-34 |
| STARTUP-SET | 3 rows, all TBD [2026-12-25: all 3 are pinned] | M: expectations/startup-set.txt:15-23 |

## 2. The three files and the flow

```
 BUILD TIME                                        RUN TIME (one `ep9` binary)
 ep9c build --bytecode f.js -o f.ep9u              ep9 --unit f.ep9u [f.js]
   ep9_frontend::compile (no source inside)          open: H35 check (steps 1-4) -> cross-section checks
   ep9_unit::blob::write_unit (feature aot)                -> decode -> attach source section -> verify -> T0
   = header v4 | bytecode section | source section   never the parser, unless the outcome is SOURCE

                                                   ep9 --code-cache f.js          (first run)
                                                     read f.js -> key -> miss -> compile -> T0
                                                                              \-> store f.ep9cc (tmp + rename)
                                                   ep9 --code-cache f.js          (later runs)
                                                     read f.js -> key -> hit: envelope + unit checks
                                                        -> attach f.js text -> verify -> T0     (no parser)

 ep9 snapshot build (C1-b) -> ep9.snap             isolate start: validate(blob, key) -> Verified -> C1-b loader
                                                     -> HostInfo { root_shapes } -> the A1 open functions
```

| File | Writer | Holds | Source text comes from | Checks | On a problem |
|---|---|---|---|---|---|
| `.ep9cc` cache entry | `ep9` (any build) | 64-byte envelope + CompiledUnit | the source file on disk | envelope, then H35 S4 steps 1-3 (H35:63) | drop the entry, compile the file, write a new entry (H35:78) |
| `.ep9u` bytecode unit | `ep9c` (`aot`) | H35 container: `bytecode` + `source` | its own `source` section | H35 S4 steps 1-4 + section cross-checks | the S3 outcome: SOURCE or a clean load error (H35:78-80) |
| `ep9.snap` blob | `ep9 snapshot build` (C1-b) | H13 roots, intrinsics, fuses, root shapes, heap | n/a | `snapshot::validate` | start without it (C1-b) |

Why 2 A1 files and not 1 (D). A unit must run where no source file is, so it carries the source (H35:38, "always"). A cache entry sits beside a source file that `ep9` reads in any case, so a source copy would cost disk and hash time for nothing. Plan text agrees: a cache entry falls back to "the source file", a unit to "the unit's source section" (07:86).

## 3. The code cache key

### 3.1 Key text (version 1)

```
ep9-code-cache-key 1
build <32 hex: ENGINE_BUILD_ID>
abi <decimal: ep9_bytecode::ABI_VERSION>
kind <script | completion | module | commonjs>
flags <8 hex: the requested unit flags, bits 0-15 (code kind, strict, the 4 TS bits)>
len <decimal: byte length of the text>
text <64 hex: SHA-256 of the text>
```

`key` = SHA-256 of these 7 lines (each ends with one `\n`). A golden file pins the text for one sample (`crates/ep9_unit/tests/golden/cache-key.txt`).

### 3.2 Key rules

| Rule | Text | Why | Mark |
|---|---|---|---|
| KR-1 | The key covers all of the compile input and nothing else: build id, ABI, kind, requested flags, text | 07:72-79 lists 4 fields. `kind` is new: one text gives another unit as a script, a module, a CommonJS wrapper or a script with a completion value | M: 07:72-79; crates/ep9_rt/src/module/units.rs:70-84. D |
| KR-2 | Files only. A text from `eval`, `Function()`, `node:vm` or `-e` never reaches the disk cache | The string compile check must run on each call, also on a cache hit. The one compile point for strings runs the check first; a disk cache above it would skip it | M: 13:246 (MC-w26-7); crates/ep9_vm/src/abi/script.rs:90-99 |
| KR-3 | `text` = SHA-256 of the exact `&str` that the front end gets. `source_hash` of a unit is never a key | For eval text `source_hash` is the hash of the parse text, where each lone surrogate is U+FFFD. Two different programs share it. A host file is strict UTF-8, so for a file the two hashes are equal. The rule keeps a later string cache safe | M: RT:232 (MC-w32-5); crates/ep9_frontend/src/surrogate.rs:31-33 (S2, S4); crates/ep9_cli/src/run.rs:448-454 |
| KR-4 | No path, no mtime, no size of the file, no cwd, no environment | The unit is a function of the text. The file name goes in at load (`LoadedUnit::load`). Two equal files share one entry | M: crates/ep9_vm/src/unit.rs:127. D |
| KR-5 | `flags` = what the caller asked for, in the bit layout of the unit flags word. An option that changes bytecode must be a unit flag | The unit header keeps the result flags, so a hit can check them. Doc 13 has the "source flags only" rule | M: crates/ep9_bytecode/src/serialize.rs:97-122; 13:307. D |
| KR-6 | No snapshot id, no CPU, no native contract version, no run-time flag (`--gc-stress`, `--dispatch`, the feedback threshold, the stack size) | Bytecode holds no heap reference and no native fact. H35 S4 gives a cache entry steps 1-3 only | M: H35:63; 02-architecture.md:170 ("No raw pointers in bytecode") |
| KR-7 | The cache is on only when all 3 hold: the binary passes a clean tree state with its commit; the build id text is the hashed form and names the same commit; the id is not an `EP9_BUILD_ID` override. Else: no read, no store (section 3.6) | The build id names no tree state: a dirty tree would read entries of the clean commit. An override is 32 hex digits that the builder gives: two trees built with one override share one id | M: crates/ep9_cli/build.rs:6-12, :22-24, :85; crates/ep9_unit/build.rs:6; crates/ep9_unit/src/snapshot.rs:316-336 |

`content_hash` (MC-w32-5 names it as the other safe key) is the identity of the **result**. It is the key for things made from a unit: the FactSnapshot unit key today, native code at A3 (D). It cannot find an entry before the compile, so the lookup key is the text key above.

### 3.3 Entry file and hit checks

```
   0 magic "\x89EP9CC\r\n"    8 version u32 (1)    12 header_size u32 (64)
  16 key [32]                 48 unit_len u64      56 reserved [8] = 0
  64 CompiledUnit bytes (H02 form; no source section; header build id = this build's id)
```

```
 lookup(key, text)
   1 file length >= 64, magic, version, header size, reserved = 0, unit_len = length - 64
   2 envelope key == the asked key                       (a renamed or copied file)
   3 unit: magic, ABI (peek_header) ; unit build id == ENGINE_BUILD_ID
   4 decode_unit: layout, content hash, structure
   5 unit flags fit the key (kind, TS bits; asked strict => unit strict) ; no source inside
   6 unit source_len == len ; unit source_hash == the text digest of the key (no second hash)
   7 attach the text as the source ; verify() -> VerifiedUnit
   any step fails -> DROP: delete the file, count the reason, compile the file, store again
```

The checks 2, 5 and 6 repeat key fields on purpose (D): a key bug or a moved file then gives a drop, not a wrong unit.

### 3.4 Store rules

- Path: `<root>/cc1/<build id hex>/<first 2 hex of key>/<key hex>.ep9cc`. A new engine build never opens an old entry.
- Write: a temp file in the same directory, then a rename. A reader sees a whole file or none. Two writers of one key write equal bytes.
- Not stored: a text under the floor of 4,096 B (G: the read costs more than the compile); a unit above the u32 limits of `to_bytes` (it panics above 4 GiB, serialize.rs:463-464, M); any compile error. [2026-12-27, CODE-CACHE: built with a floor of 1,024 B, where a hit saves more than a store costs after 1 to 4 runs. Not stored too: a unit with a function that is not compiled.]
- The floor is a field of the cache config (`min_len`). In `ep9` the test variable `EP9_CODE_CACHE_MIN=<bytes>` sets it (0 = store every file text). It changes what is stored, never a key. Reason: 0 of the 342 e2e program files reaches 4,096 B (the largest is 3,782 B, M), so a test with the default floor stores nothing.
- A store failure (read-only directory, full disk, no home directory) turns the cache off for the process. It never changes the exit status. [2026-12-27, CODE-CACHE: it ends the stores only; the hits of a folder that was filled before go on.]
- Sweep: at most once per process, and only after a store: remove build directories not written for 30 days; above the cap (512 MiB, G) remove the oldest files. A hit writes nothing. [2026-12-27, CODE-CACHE: built with a small log in the place of a walk by each process that stores; a sweep comes once a day, or when the sum of the log is over 512 MiB, and the end of a program stops it after 50 ms.]
- Root: `--code-cache=<dir>`, else `EP9_CODE_CACHE=<dir>`, else the user cache directory of the OS (std only, no new dependency). `--no-code-cache` and `EP9_CODE_CACHE=off` win.
- Default: **OFF** in `ep9` (section 9). `ep9 -e` never touches the cache, so M4 exit 1 does not move.

### 3.5 The equality invariant

For each file text `t`, kind `k` and flags `f`: `lookup(key(t, k, f), t)` after a store gives a unit `u` with `u == compile(t, k, f)` (after the build id field is set equal) and the same `content_hash`. Test `hit_equals_compile_on_the_corpus` runs it on the BytecodeGen corpus. So `--facts-out`, profiles and later native code see one unit identity on both paths (M: crates/ep9_cli/src/run.rs:144; D).

### 3.6 Who owns the tree-state gate (KR-7)

The freshness line (`commit <sha> clean | dirty`, or `commit unknown`) is set only for `ep9_cli` today (M: crates/ep9_cli/build.rs:85; src/main.rs:37). `ep9_unit` cannot read it. So the gate has 2 owners (D):

```
 build step (one shared file, included by `#[path]`,       binary                         ep9_unit::cache::open(config)
 as build_watch.rs is today)
   crates/ep9_cli/build.rs      -> EP9_FRESHNESS  ->  ep9    Tree::from_line(..) --+
   crates/ep9c/build.rs  (S2)   -> EP9_FRESHNESS  ->  ep9c   warns by the 4.1 rule +->  config.tree == Clean { commit }
   crates/ep9_rt/build.rs (S6)  -> EP9_FRESHNESS  ->  ep9rt  Tree::from_line(..) --+    and id text = hashed form, same commit
                                                                                        and id text is not an override
                                                                                          -> Some(cache), else None + a reason
```

- The caller owns the tree state: `config.tree` is `Clean { commit }`, `Dirty` or `Unknown`. `ep9_unit` never guesses it. A caller with no freshness line passes `Unknown`, and the cache is off.
- `ep9_unit` owns the id text: `cache::open` reads the text that `build.rs` hashed (the `names_one_source` input, snapshot.rs:314-330) and refuses an override, "commit unknown" and a commit that is not the caller's. Tests give the text as an argument, as `check_pinned` does (snapshot.rs:341-346, M).
- `None` is counted by reason (`dirty`, `unknown`, `override`, `commit differs`) in `--load-stats`. It never changes the exit status.
- A bytecode unit is not behind this gate: `ep9c` writes it, with one warning line in a dirty or unpinned build (section 4.1, row E4). An override is the builder's own word that the id names one source; C1-a takes the same word for snapshots (decision SB10, M). So an override alone gives no `ep9c` warning (row E10). The cache is stricter because its entries outlive the build in a shared user directory (D).

## 4. `ep9c`

### 4.1 Commands (stage 1)

```
 ep9c build --bytecode <file> [--module | --script] [--strict] -o <out.ep9u>
 ep9c build --bytecode <file>... --out-dir <dir>         one unit per file
 ep9c inspect <unit>                                      header, versions, sections, function count, the verdict on this host
 exit: 0 done; 1 a compile error (the text `ep9` prints); 2 usage or I/O
```

- `ep9c` never compiles an eval or `Function()` string (07:141). A test checks that its only compile calls are the file entries (the test that 13:246 asks for).
- Goal: `--module`, `--script`, else `.mjs` = module and any other name = script (D; the runtime's detection is in `ep9_rt`, which stage 1 does not link).
- In a dirty or unpinned build `ep9c build` prints one warning line: the unit binds to the commit only (section 6, row E4). `ep9c` reads the tree state from its own freshness line (the build step of section 3.6).
- The warning rule is one function: warn = the tree is `Dirty`, or the id is not pinned. "Pinned" is `build_id_is_pinned()`: a 40-hex commit or an `EP9_BUILD_ID` override (M: crates/ep9_unit/src/snapshot.rs:316-336, SB10). So an override gives no warning by itself (on a clean tree, or on a tree with no git); a dirty tree warns with or without an override; "commit unknown" with no override warns. A test gives the function the 6 cases (3 tree states x pinned or not).

### 4.2 Crate form

| Choice | Value | Why | Mark |
|---|---|---|---|
| Crate | `crates/ep9c`, binary `ep9c`, feature `aot` on (it turns on `ep9_unit/aot`), no `jit` | H27-Q1 default: "`ep9c` = `aot` only, no `jit`" | M: H27:96; 08-repo.md:92 |
| Workspace | Its own `[workspace]` and lock; root `exclude` gets one name. It joins the root workspace later (with RT stage 6, or at A3 when it needs `ep9_baseline`) [2026-12-17, DL RT-JOIN, in the cell so no line moves: at A3. RT stage 6 is built: `ep9_rt`, `ep9_url` and `ep9_http` are root members, `ep9c` is not] | A new root member changes `Cargo.lock`, which is on the switch list. `ep9_rt` and `ep9_inspector` started the same way | M: Cargo.toml:15; FP sec 3 merge rule; docs/decisions-log.md row LANE-MERGES-4 |
| Target dir | Every `ep9c` build and test uses `--target-dir target` (the root target dir), and `.gitignore` gets `/crates/ep9c/target/` | The freshness step counts every file under `crates`, untracked too. A `crates/ep9c/target/` that git does not ignore makes the line `dirty` for `ep9c` and for each later `ep9` build of the tree: its cache is off (KR-7) and the bench tools refuse or flag the binary (D). `ep9_rt` and `ep9_inspector` have both: the ignore line and `--target-dir target` in CI | M: crates/ep9_cli/build.rs:17-18, :43-54, :88-100; .gitignore:18-20, :22-24; .github/workflows/ci.yml:1765-1770, :1790-1793 |
| Lock guard | The lock, the profile tables and the patch table must equal the root ones (the `rt-guards.mjs` checks, for one more directory) | The build id names no lock. `ep9c` with another oxc would write other bytecode under the same id | M: crates/ep9_rt/Cargo.toml:9-16. D |
| Dependencies | Direct: `ep9_frontend`, `ep9_bytecode`, `ep9_unit` (path crates only). `ep9_unit` brings `ep9_vm`, `ep9_heap`, `ep9_value` and `ep9_facts`, with no `jit` | Stage 1 makes no isolate | M: crates/ep9_unit/Cargo.toml:11-16; crates/ep9_vm/Cargo.toml:26-28. D |
| Feature matrix | `ep9c` joins as a fourth set (`--manifest-path crates/ep9c/Cargo.toml --target-dir target`): 12 cells. The set `-p ep9_unit --features aot` stays. dep-guards check 10 stays | `ep9c` is its own workspace, so its `cargo test` does not run the `ep9_unit` tests (D). `tests/obj.rs` is `aot` only, and the matrix job is its only CI run; the new `blob` tests are `aot` only too. So the H27-Q4 default ("move") is filled as "join" | M: H27:99; tools/xtask/src/features.rs:28-32; crates/ep9_unit/tests/obj.rs:21; .github/workflows/ci.yml:381-403; .github/scripts/dep-guards.sh:169-176 |

### 4.3 Unit writer and unit open (in `ep9_unit`)

- `blob::write_unit` (feature `aot`): header version 4 from a `HostInfo` and the source flags; sections in kind order; padding; content hash. It is new code in `src`, with the refusals of `check`; it may start as a copy of the test encoder. `tests/common/mod.rs` does not move and does not call the writer: it is the tests' own oracle ("a layout or hash bug in `check` cannot hide behind the same bug here", M: crates/ep9_unit/tests/common/mod.rs:3-5), and 6 of the 7 test files that use it build without `aot`. Test `writer_equals_the_test_encoder` (`aot`): both give equal bytes for the same unit. A3-thin (AR B3) adds `text`, `rodata`, `rw` and `unwind` through the same writer. This is the A1 half of route EP9C-WRITER-CALL (RT:410).
- A1 header values (D): this build's id and versions; this target; `cpu_required` 0; `runtime_table_len` 0; `root_shapes` 0; `codegen_flags` 0; `unit_data_slot` 0 (a unit with no RW template claims no slot: the load step tests the slot only when a template exists, M: crates/ep9_vm/src/unit_loader.rs:965-979).
- `bunit::open(bytes, &HostInfo) -> Opened` (every build):

```
 verdict(bytes, host)                                    (ep9_unit::check, not changed)
   LoadError ------------------------------------------> refuse: "load error: <reason>", exit 1
   BuildId | bytecode ABI ----------------------------> SOURCE: give the source section + the header flags to the compiler
   Load, or a step-4 difference:
      no text section -> NATIVE-N/A: nothing to drop; counted by reason; no warning; not a strict error
      a text section  -> the A2 loader's case (not A1)
   then: inner unit build id == header build id ; inner flags == header source_flags ;
         inner source absent (or byte-equal to the source section) ; decode ; attach ; verify
         any difference -> load error ("sections do not agree")
```

- NATIVE-N/A is the one new rule (D). Today a bytecode unit on a host with another root-shape hash or CPU gives BYTECODE (check.rs:399-416, M). For a unit with no text that loses nothing, but H35 S5 prints a warning and `--unit-strict` makes it an error (H35:90). The rule is in the caller; `check` and its goldens keep every result. ADR text: a1-adr-fill.md item 2. The ADR line lands with PR-C, the first PR in which a binary prints the warning line or reads `--unit-strict`; in PR-A `bunit::open` only names the outcome (row E3).

### 4.4 `ep9 --unit`

| Form | Rule |
|---|---|
| `ep9 --unit u.ep9u` | Runs the unit's entry as its header says (script or module). The name in stack traces is the unit path. No source file is read |
| `ep9 --unit u.ep9u f.js` | Reads `f.js`. The unit is used only if the SHA-256 of the text equals the unit's source hash and the flags fit. Else: one warning line, compile `f.js` |
| `--unit-strict` | SOURCE, a stale unit, and (with a text section) BYTECODE become exit 1 with one line. NATIVE-N/A does not |
| `--load-stats` | One line on stderr: units by outcome, cache hit / miss / drop / store, `compiles <n>`, `string-compiles <n>`, and the hash, decode and verify times. `compiles` = front-end compiles of a file text (the entry file and each module file); a cache hit or a unit open is not a compile. `string-compiles` = every other compile: eval, `Function()`, a run-time script, the `-e` text. KR-2 keeps those off disk, so no cache lowers that count. `ep9_cli` owns both compile points and knows `-e` from a file (M: crates/ep9_cli/src/run.rs:128, :380-384; src/args.rs:129, :171) |

### 4.5 Many modules in one unit (stage 3, after the gate cells)

One container holds one CompiledUnit (kind 4 once, M: codes.rs:243). The plan sketch says `ep9c build --bytecode app/` gives `app.ep9u` (07:66). Design (D): the entry module is in `bytecode` + `source`; the other modules are in one extension section, kind 0x100 `modules`: a sorted table of (path below the app root, flags, source digest, unit range, source range). Extension kinds are in the content hash and need no container bump (H35:29, :119). An engine that does not know the kind skips it and loads those modules from files. The G13 cell and the invalidation cell need stage 1 only. H35 must fix this form before the A3 freeze (a1-adr-fill.md item 3).

## 5. C1 binding (how A1 uses the snapshot format)

```
 isolate start                       A1 open functions                      result
 ---------------------------------   ------------------------------------   ----------------------------------------
 no blob, or validate() refuses  ->  host = HostInfo::current()             root_shapes = 0
 validate() gives a Verified     ->  host.root_shapes = blob header value   (C1-b sets it; snapshot.rs:83-84)
 cache entry lookup                  reads no host field but the build id   same hit with or without a blob
 bunit::open(bytes, &host)           step 4 compares root_shapes            no text -> NATIVE-N/A; text -> BYTECODE (A3)
```

| # | Rule | Mark |
|---|---|---|
| B-1 | No A1 function calls `HostInfo::current()` itself. The caller passes the isolate's `HostInfo`. So C1-b changes one call site in `ep9_cli` and none in `ep9_unit` | D |
| B-2 | A cache entry and a bytecode unit bake no ShapeId, no root slot and no pointer. They are valid across snapshots of one build. The key has no snapshot line (KR-6) | M: 07:89; 03-gc.md:186. D |
| B-3 | A unit bakes a ShapeId only if the shape is in the `root_shapes` section of the snapshot (route MC-w31-9). A1 units have no text, so they bake none. The check for native text is A3's: the writer compares each ShapeId immediate with the section, and the header carries the 8-byte hash (SB6) | M: RT:211; snapshot.rs:99, :120-121 |
| B-4 | The blob and the A1 files share one build id and one `Versions` struct. A1 adds no field to the blob and asks C1-b for none | M: snapshot.rs:72-86 |
| B-5 | Packaging (the AOT lane's part, 07:26): stage 1 = a side file. `ep9` looks at `EP9_SNAPSHOT`, then `<dir of the binary>/ep9.snap`. A refused blob gives a normal start and one `--load-stats` count. Embedding the blob in the binary is a release-build step and an owner call (section 12) | D |
| B-6 | Start order: blob first, then units, then the entry (03-gc.md:177). This order needs the isolate first. It arrives with PR-C2 (section 9), a class E merge: then the lookup and the compile hash with the hardware SHA-256 body. PR-C keeps today's order (compile or lookup, then the isolate; the scalar body) on every path | M: set_arm_init.rs:10-11; crates/ep9_cli/src/run.rs:128, :157. D |
| B-7 | A1 needs nothing from root slot 327 (route A1-SNAP-SLOT327). No A1 file names a root slot. Advice to C1-b (G): write it as undefined; it fills again on first use | M: RT:437; crates/ep9_vm/src/arguments.rs:374-402 |
| B-8 | The reserved section kind 11 `snapshot_binding` stays unused in A1. It is for app snapshots, after v1 | M: codes.rs:258-260; 03-gc.md:187 |

## 6. Invalidation list

Outcome words: MISS = new key, compile, store. DROP = delete the entry, compile, store. SOURCE / LOAD ERROR = H35 S3. N/A = full use, counted. KEEP = the entry or unit is still right and is used. Test names start with `inv_`; the id is the first part of the name.

| Id | Change | Cache entry | Bytecode unit | Test (crate) |
|---|---|---|---|---|
| I1 | One byte of the source, same length | MISS | with a file: stale, compile the file; strict: exit 1 | `inv_i1_source_byte` (ep9_unit, ep9_cli) |
| I2 | Same text, other path or name | KEEP (1 entry, 2 hits); each run reports its own file name | KEEP | `inv_i2_moved_file` (ep9_cli) |
| I3 | Same text, newer mtime | KEEP | KEEP | `inv_i3_touch` (ep9_cli) |
| I4 | A BOM added or removed | MISS | stale | `inv_i4_bom` (ep9_unit) |
| I5 | The file is not UTF-8 | no entry is written | `ep9c` exit 2 | `inv_i5_not_utf8` (ep9_cli, ep9c) |
| I6 | Kind: script, module, CommonJS, completion | MISS (one entry per kind) | SOURCE flags differ: load error | `inv_i6_kind` (ep9_unit) |
| I7 | `--strict` on or off | MISS | stale | `inv_i7_strict` (ep9_unit) |
| I8 | Each TS flag bit | MISS | stale | `inv_i8_ts_flags` (ep9_unit; key level until H3 builds TS) |
| I9 | A string compile: eval, `Function()`, `node:vm`, `-e` | never stored, never read | never in a unit | `inv_i9_strings_stay_out` (ep9_cli, ep9c) |
| I10 | Two eval texts that differ only in a lone surrogate | n/a on disk; a string cache must miss | n/a | `inv_i10_shim_text_key` (ep9_unit: key of the 2 shim texts differs, their `source_hash` is equal) |
| E1 | Engine build id (commit, target, embedder, rustc) | other directory: MISS; a changed id in a file: DROP | SOURCE; strict: exit 1 | `inv_e1_build_id` (ep9_unit, ep9_cli) |
| E2 | Bytecode ABI version | DROP | SOURCE | `inv_e2_abi` (ep9_unit) |
| E3 | Each native field: 9 versions, target, CPU, page size, table length, root shapes, codegen flags, slot | no such field | N/A (no text) | `inv_e3_native_fields` (ep9_unit, PR-A: every field, rehashed; `open` gives `native-n/a` and a unit equal to the compiled one. ep9_cli, PR-C: for such units 0 warning lines, exit 0 under `--unit-strict`, output equal to the source run; a control unit with a `text` section warns and fails strict) |
| E4 | Engine source changed with no commit (dirty or unpinned build) | cache is off: no read, no store | not covered: `ep9c` warns (owner call OC-6) | `inv_e4_dirty_build_off` (ep9_cli: the line parser gives Clean, Dirty, Unknown; a run of this binary is on or off as its own `--version` line says. ep9_unit: `open` is `None` for Dirty, Unknown and another commit) |
| E5 | `jit` build and jitless build of one commit | KEEP (one id, one bytecode) | KEEP | `inv_e5_feature_sets` (CI: store with one, hit with the other) |
| E6 | Debug and release builds of one commit | KEEP | KEEP | `inv_e6_profiles` (CI) |
| E7 | Another hash seed | KEEP | KEEP | `inv_e7_hash_seed` (ep9_cli) |
| E8 | Envelope version, container version, hash algorithm id | DROP | LOAD ERROR | `inv_e8_format_versions` (ep9_unit) |
| E9 | `ep9c` built from another lock, profile or patch set | n/a | must not happen: guard | `inv_e9_lock_guard` (the guard's self-test) |
| E10 | Two source trees built with one `EP9_BUILD_ID` override | cache is off under an override: no read, no store | KEEP by the builder's word (H35:118); no `ep9c` warning for the override alone (section 4.1) | `inv_e10_override_build_off` (ep9_unit: `open` with an override id text is `None`, reason `override`. ep9c: the warning function gives no line for a pinned id on a tree that is not dirty) |
| F1 | `--gc-stress`, `--dispatch`, feedback threshold, stack size, `--verify-heap` | KEEP | KEEP | `inv_f1_runtime_flags` (ep9_cli) |
| F2 | A new CLI flag | must have a row "in key" or "neutral" | same | `inv_f2_flag_ledger` (ep9_cli: every flag of `args.rs` is in the table) |
| F3 | A debugger, coverage or profile session | KEEP (no session changes bytecode, 13:307) | KEEP | `inv_f3_sessions` (ledger row now; a run test with C2-b) |
| F4 | L1 lazy compile on or off | KEEP: an entry and a unit are always eager units (01-front-end.md:185) | KEEP | `inv_f4_lazy_equal` (with C3-b: the C3-a harness output equals the entry) |
| D1 | New, other or no startup snapshot | KEEP | N/A | `inv_d1_snapshot` (key text has no snapshot line now; a run test with C1-b) |
| D2 | An imported module changed | KEEP for the importer, MISS for the import | same per module | `inv_d2_import_changed` (ep9_cli) |
| D3 | `package.json` type or the extension changes the module kind | MISS (kind) | stale | `inv_d3_module_kind` (ep9_unit; the runtime half with lane L5) |
| D4 | cwd, environment, locale, time zone | KEEP | KEEP | `inv_d4_environment` (ep9_cli) |
| X1 | Truncated, empty or torn file | DROP | LOAD ERROR | `inv_x1_truncation` (every length) |
| X2 | Any bit flip | DROP | LOAD ERROR | `inv_x2_bit_flips` (10^5 random cases, no panic) |
| X3 | Each envelope and header field changed, hash made right again | DROP, by reason | the S3 outcome of the field | `inv_x3_field_mutations` (100% end in the listed outcome) |
| X4 | A good hash on a unit that fails the verifier | DROP | LOAD ERROR | `inv_x4_verifier` |
| X5 | An entry under another key's name | DROP (check 2) | n/a | `inv_x5_renamed_entry` |
| X6 | Sections that do not agree: build id, flags, source hash, a second source copy | DROP (checks 3, 5, 6) | LOAD ERROR | `inv_x6_cross_sections` |
| X7 | Read-only directory, full disk, no permission | cache off for the run; same exit status and output | `ep9c` exit 2 | `inv_x7_io_errors` (ep9_cli) |
| X8 | 8 threads store and read one key | each read is a hit with an equal unit, or a miss | n/a | `inv_x8_concurrent` (ep9_unit) |
| X9 | A text or unit above the size limits | not stored, no panic | `ep9c` exit 1 | `inv_x9_size_guard` (the guard function) |

- The list file `expectations/a1-invalidation.txt` holds: id, artifact, change, outcome, test name. A meta-test fails when a list row has no test or a test has no row.
- Each `inv_` test of a cache row sets the store floor to 0 (section 3.4) and checks the counts: a KEEP row needs `hit 1` and `compiles 0`, a MISS or DROP row needs `store 1`. A test that stores nothing fails; it does not pass by doing nothing. `compiles` counts file texts only (section 4.4).
- Tree state in the ep9_cli tests (KR-7). The `ep9` under test has its cache on only in a clean, pinned build, and any uncommitted change under `crates` (the new test file too) makes its line `dirty`; a tree with no git gives `commit unknown` (M: crates/ep9_cli/build.rs:77-83, :88-100). So each ep9_cli cache test, the e2e test of step S3 and the CI rows E5 and E6 first read the freshness line of the binary (`ep9 --version`, stderr; M: crates/ep9_cli/src/main.rs:37). `clean`, and `--load-stats` names no off reason: the test asserts the counts above. Else: it asserts 0 cache calls and the off reason in `--load-stats`, prints one line `cache-off: <reason>`, and passes. Row E4 is the one row whose subject is this switch. The ep9_unit tests do not depend on the tree: they give the tree state and the id text as arguments (section 3.6).
- A cache-off run never reads PASS. The CI step that writes `a1-invalidation.log` (step S4) sets `EP9_A1_NEED_CACHE=1`. Only the test code reads it, never `ep9`; with it the cache-off branch is a failure. The step also writes the freshness line of the tested binary into the log. The 8b reader takes a log only if that line says `clean` at a commit it can tie to HEAD (the "dirty 0" form of part 6); else the cell is OPEN.
- "100% of invalidation tests pass" (09:136) is read as (D): on each of the 4 CI targets the log holds `ok` for every test of the list, at a commit that the reader can tie to HEAD (the form of m4-exit part 6, m4_exit.rs:35). A row that waits for C1-b, C2-b or C3-b names its run test as `later:<item>`; the reader counts such a row OPEN, not PASS.
- Fuzz: 2 cargo-fuzz targets (cache entry, bytecode unit open) are added as files. They run only in the month-end fuzz (10:177).

## 7. G13 bench form

```
 pin (M4-PINS)                 generator                         build                     timed pair, one host, one binary
 typescript.js by npm    ->    ts1.js = typescript.js      ->    ep9c build --bytecode  -> A: EP9_CODE_CACHE=off ep9 ts1.js
 integrity hash                + "\n" + the 1-call tail          ts1.js -o ts1.ep9u        B: ep9 --unit ts1.ep9u --unit-strict
 (third_party, git-ignored)    (sha256 of ts1.js in the row)                               R = best_N(A) / best_N(B) >= 2.0
```

| Item | Rule | Mark |
|---|---|---|
| Workload | One script. The tail calls `ts.transpileModule` once on a fixed 1-line TS text and prints the output length and text. No `require`, so the plain `ep9` runs it | M: startup-set.txt:17-20 ("then one transpileModule call"). G: the file runs as a plain script on ep9 (not tried) |
| Pin | Not chosen here. The form takes any `typescript.js`. Candidate typescript@5.9.3 (the precedent numbers used it); typescript@6.0.3 would share the pin of exit 3. The row `typescript-js-1-call` gets the pin, the ts1.js digest and the tail digest | M: startup-set.txt:13-20; 07:163 |
| A | The default source path of the binary: read, parse, compile, run. Cache off. If L1 lazy compile is the default at the read, A is the lazy path (owner call OC-2) | M: 09:136 ("the ep9 cold source path") |
| B | The unit alone. `--unit-strict`, so SOURCE is exit 1 and the read stops | D |
| Before timing | (1) one binary digest for A and B; (2) `ep9c inspect` says `load` or `native-n/a`; (3) stdout of A == stdout of B; (4) `--load-stats`: A has `compiles 1`, B has `compiles 0` and 1 unit, and `string-compiles` is equal in A and B (section 4.4; whether typescript.js compiles a string is G: not checked); (5) the load guard of 10:152 | D |
| Timing | Class W: process wall time, N >= 20 paired rounds (the x64 box column: 31, see Host), alternating order, 5 warm-up runs (files are in the page cache), `EP9_HASH_SEED=1`. The gate uses best of N; the median ratio and its interval are reported; the IQR void rule of `tools/bench/lib/stats.mjs` holds | M: 10:148; tools/bench/startup/cold.mjs:17-21 |
| Host | Gate column: the Mac (`tools/bench/hosts/m5max-macos.toml`, the only host file) in a quiet window: the perf step alone, the load guard passes before and after (the M2X-MAC-PRE form). Information column: the x64 VM (ep9-x64, the protocol host) alone as a timed job, by the box protocol of 10:158: record the CPU model, family, model, stepping, microcode, CPU count, cgroup CPU limit, THP mode and kernel, and stop if the model is not the one the protocol names; measure the idle baseline and pass the load guard; pin every run (A, B and the `node` rows) to the same 2 CPUs; 31 paired rounds. It is for steering only. It is provisional: it names its host and load and never reads PASS or FAIL. R is a ratio of one binary on one host | M: 10:148 (class W: gate host only), :152, :156-158 (V12-D8: no rented cloud box is a gate host; the box protocol); docs/decisions-log.md rows RD-10 (ep9-x64 stays the protocol host), M2X-MAC-PRE |
| Builds | The read is made in the jit preset and in the jitless build. The cell passes only if both pass. A and B of one R are always one binary | M: 10:154 (V12-D6: every speed reading from M2). D: it holds for a class W ratio too |
| Information rows | C: warm code cache against A. D: first run with a store against A (the store cost). E: B's phases (hash, decode, verify, load, run). F: bytes of ts1.js, the unit and the entry (G15). N: `node` cold and with a warm compile cache (10:138) | D |
| Records | One prereg row before the data, one read row, read once. Report `docs/measurements/<date>-a1-g13.md` + JSON. `xtask m4-exit` part 8a reads the JSON: N, R, the 5 checks, the host id and both load guard values. A JSON whose host has no host file with `gate_host = true` reads OPEN, never PASS | D; M: m4_exit.rs:33 |
| Tool | `tools/bench/startup/g13.mjs` + `g13.test.mjs` (fake engines, as `cold.test.mjs`) | M: tools/bench/startup/ (file list) |

Exit 2b (warm `tsc` with the code cache >= 1.5x, 09:130) uses the same tool form with the runtime as subject: A = `--no-code-cache`, B = second run with the cache. It needs the runtime to run `tsc` and the provider hook of step S6. Its pin is `tsc/small-project` (TBD). [2026-12-30: pinned: `src/utils/url.ts` of hono with the DOM library and a full type check; read on 2026-12-30 (provisional, runs 52685577562, 52685582030, 52685586909, 52685592253): full `tsc/small-project` cold/warm is 1.050 / 1.064 / 1.136 / 1.086x plain (1.052 / 1.064 / 1.045 / 1.083x snapshot) — missed vs 1.5x line because type checking dominates; `tsc -v` cold/warm is 5.60 / 5.85 / 5.52 / 6.10x plain (5.80 / 5.85 / 5.10 / 6.15x snapshot, row DOCS-SYNC)]

### 7.1 Where the time goes, and the levers (all G until step S0)

```
 A = read + parse + scope + BytecodeGen + verify + load + run(1 call)
 B = read + hash + decode +               verify + load + run(1 call)
 R >= 2  <=>  parse + scope + BytecodeGen  >=  2 * (hash + decode) + verify + load + run + read
```

M inputs: load speed of random units: hash 440 MB/s scalar, hash + decode 295 MB/s, + verify 184 MB/s; hardware SHA-256 3,316 MB/s (H02:84). Parse + semantic of typescript.js: 45.8 ms warm (docs/research/03-parser-perf-and-features.md:43). No BytecodeGen time and no T0 run time for this file is in the repo (M: no hit in docs/measurements).

| Lever | Change | Where | Class |
|---|---|---|---|
| L-a | Make the isolate before the first hash (hardware SHA-256). It also moves the compile of the default `ep9 <file>` path to the hardware body | ep9_cli | PR-C2: off list by path, class E by effect; 1 merge, 1 read |
| L-b | Hash the container on a helper thread while the unit decodes; join before the first run | ep9_unit | off list |
| L-c | One hash of the source, not two (`verify` hashes the attached source again) | ep9_bytecode (a new checked-source entry) | on list, H0 |
| L-d | Per-function verify at first call (H02-Q4 names it) | ep9_bytecode + ep9_vm, with C3-b | on list, E; a section append if it needs data (route MC-w28-4) |
| L-e | Do not verify trusted bytes | none | owner call OC-4; not in the design |

Rule: S0 gives the phase numbers. L-a (PR-C2) merges before the prereg row, so A and B use one start order and one hash body. If the S0 estimate of R is under 2.0, L-b and L-c are built before the prereg row. L-d is planned only with C3-b. No line moves without owner words.

## 8. The 7 A1 routes

| Route (RT line) | Closed by this design? | How |
|---|---|---|
| MC-w27-7a (:115) | YES, at PR-A + PR-B | KR-2: no string compile reaches the disk cache; the check runs in `compile_with` before any compile hook, so a string cache below the hook cannot skip it. Tests I9 and the `ep9c` compile-call test |
| MC-w28-4 (:133) | YES, as a rule; the ADR fill needs the G13 read | A1 changes no CompiledUnit byte. The envelope is outside the unit. If L-d needs data, it is a new section (append), never a reserved header bit. H02-Q4 fill text: a1-adr-fill.md item 4 |
| A2-H27Q4 (:182) | YES, at PR-B | `ep9c` joins the matrix as a fourth set; the `ep9_unit` `aot` set stays (section 4.2); H27-Q1 and H27-Q4 fills: a1-adr-fill.md items 5, 6 |
| MC-w31-9 (:211) | A1 half YES; A3 half stays | B-3. Rule text: a1-adr-fill.md item 7. Re-due the writer check to A3 |
| MC-w32-5 (:232) | YES, at PR-A | KR-3 + test I10 + the golden key text |
| A1-SNAP-SLOT327 (:437) | NO: C1-b owns it | B-7: A1 has no need; advice only. The rehash and hash-cache rules are in the C1-a module doc already (snapshot.rs:114-121) |
| A1H-ITEM5-6-HINTSET (:616) | NO: not a design item | It is the counted SP-RegionCoverage run (exit cell 8e), a VM job of the orchestrator (FP:187). No report is in docs/measurements (M) [2026-12-25: run, `docs/measurements/2026-12-25-sp-region-coverage.md`] |

## 9. Merge classes, default state, contracts delta

| PR | Paths | Switch list | Class | Note |
|---|---|---|---|---|
| PR-A | crates/ep9_unit, expectations, fuzz | 0 paths | off list | cache, writer, open, tests |
| PR-B | crates/ep9c (own workspace), root `exclude`, `.gitignore`, tools/xtask (matrix), the lock guard | 0 paths | off list | `ep9c` |
| PR-C | crates/ep9_cli + `Cargo.lock` (the edge ep9_cli -> ep9_unit) | 1 path | H0, a batch slot, R-C 0 | flags only; cache OFF by default; today's start order on every path. The default path gains 1 environment read and no other step (D) |
| PR-C2 | crates/ep9_cli/src/run.rs: the isolate before the compile, the lookup and the unit open (lever L-a, rule B-6) | 0 paths | **E** by effect: 1 merge, 1 read, never in a batch; before the G13 prereg row | every gate kit's compile moves from the scalar to the hardware SHA-256 body (G: small, under 1% of the TS cell); R-C cannot see it |
| PR-D | tools/bench/startup, tools/xtask, scripts, expectations | 0 paths | off list | bench, readers, pin |
| PR-E | crates/ep9_rt (provider hook), with lane L5 | 0 paths (own lock) | off list | exit 2b subject |
| PR-F | the default: cache ON in `ep9 run` | default change | **E**: 1 merge, 1 read; after the M3 exit read | 07:127 |

Why OFF first (D). The gate kits and GR-n run `ep9 <file>`. With the cache ON a second run skips the compile, and the TS cell holds compile time (AR A2 (3)). R-C would not see it. So the default flips as a class E merge with its own read, and the bench kits set `EP9_CODE_CACHE=off` in any case.

Why PR-C2 is apart from PR-C (D). H0 means "no handler change, no engine effect" (docs/decisions-log.md row FWD-MERGE, M). Today the CLI compiles before it makes the isolate (run.rs:128, :157, M), and the compile hashes the source (crates/ep9_bytecode/src/builder.rs:949, M) with the scalar body, because the hardware body is set at the first isolate (set_arm_init.rs:10-11, M). "Isolate first" changes that for the default path. So it is an engine effect outside handlers, and it gets its own merge and its own read.

Contracts delta (the AR C12 form):

| Append point | A1 change |
|---|---|
| RuntimeTable entries, FunctionInfo end fields, ExecOptions fields, slot kind bytes, H13 stable indices | 0 |
| Bytecode ABI, container version, snapshot format version, the native contract versions | 0 |
| New numbers that A1 owns | cache envelope version 1; key text version 1 (2 new goldens) |
| H35 code tables | +1 line `extension 0x100 modules`, at stage 3 only |
| Ledger rows asked from L2 | 0 |
| Batch slots asked | 1 (PR-C); PR-C2 and PR-F are class E merges (1 read each) |

T1 and S2b: no A1 file holds T1 code, a tier state or a GC fact. A3-thin reuses `blob::write_unit`. C3-b must keep "a lazily compiled function equals the eager one" (row F4).

## 10. What code changes first

| Step | Files | Tests | Size (G) | Needs |
|---|---|---|---|---|
| S0 probe | `crates/ep9_unit/examples/a1_probe.rs` (dev-dependency `ep9_frontend` exists): phase times for a given file: parse + compile, `to_bytes`, hash, decode, verify. Run on a lane branch as a VM job | none (an example) | 0.5 day | the Octane `typescript.js` now; the pinned file later |
| S1 = PR-A | `crates/ep9_unit/src/cache.rs` (key text, envelope, lookup, store, sweep, stats), `src/blob.rs` (`aot`), `src/bunit.rs` (open), `src/lib.rs`; goldens `cache-key.txt`, `cache-entry-v1.hex`; `expectations/a1-invalidation.txt`; 2 fuzz target files | `tests/cache.rs`, `tests/bunit.rs`, `tests/invalidation.rs` (the `inv_` rows of ep9_unit, the meta-test, `hit_equals_compile_on_the_corpus`), `tests/blob.rs` (`aot`: `writer_equals_the_test_encoder`); `tests/common/mod.rs` is not changed; debug and release | 3-4 days | - |
| S2 = PR-B | `crates/ep9c/{Cargo.toml,Cargo.lock,build.rs,src/main.rs,src/build.rs,src/inspect.rs}`; the freshness step as one shared file that `crates/ep9_cli/build.rs` and `crates/ep9c/build.rs` include by `#[path]` (the xtask test that reads `ENGINE_PATHS` follows it); root `Cargo.toml` `exclude`; `.gitignore` (the line `/crates/ep9c/target/`); `tools/xtask/src/features.rs` (a fourth set `ep9c` with `--target-dir target`; the 3 sets stay); the lock guard. Every named `ep9c` build (CI, a VM job, the G13 build) uses `--target-dir target` | `crates/ep9c/tests/cli.rs`: build, inspect, exit codes, same bytes on 2 builds of one input, no string compile, the warning rule of 4.1 (6 cases; an override alone gives no line); the matrix reads 12 cells; the dry run of the fourth set shows `--target-dir target` | 1-2 days | S1 |
| S3 = PR-C | `crates/ep9_cli/src/args.rs` (`--unit`, `--unit-strict`, `--code-cache[=dir]`, `--no-code-cache`, `--load-stats`), `src/run.rs` (open or lookup; store; the tree state from `EP9_FRESHNESS`; today's start order kept), `Cargo.toml`, `Cargo.lock` | `crates/ep9_cli/tests/a1.rs` (the `inv_` rows of ep9_cli; `-e` makes 0 cache calls; the 342 e2e program files with the cache on and `EP9_CODE_CACHE_MIN=0`, run twice: equal output, and `--load-stats` of run 2 says `hit 1`, `compiles 0` for each program that compiles; a default run makes 0 cache calls). `compiles` counts file texts only: 3 of the programs call `eval` (M), and those compiles are in `string-compiles` on both runs. Each cache test follows the tree-state rule of section 6 (clean: the counts; else "cache off" and the reason). Unit files for the `--unit` tests are laid out by the `ep9_unit` test encoder, included by `#[path]`: it uses only public items of `ep9_unit` and `ep9_bytecode` (M: crates/ep9_unit/tests/common/mod.rs:10-11), so the `aot` writer stays out of the ep9 graph (dep-guards check 10) | 2 days + a slot | S1; R-C job |
| S3b = PR-C2 | `crates/ep9_cli/src/run.rs`: the isolate first, on every path | the e2e and `a1.rs` tests keep their results; `--load-stats` prints the phase order, and a run test reads "isolate" before the first hash or compile | 0.5 day + 1 read | S3; a class E read |
| S4 = PR-D | `tools/bench/startup/g13.mjs`, `g13.test.mjs`; `scripts/sync-typescript.sh` (by hash); `expectations/startup-set.txt` row; `tools/xtask/src/m4_exit.rs` readers 8a, 8b; CI step that writes `a1-invalidation.log` (with `EP9_A1_NEED_CACHE=1` and the freshness line of the tested binary, section 6) | node tests with fake engines; xtask reader tests with mutants | 2 days [2026-12-25: built by lane m4-readers, with `scripts/sync-startup-set.sh` in place of `sync-typescript.sh` and `m4-exit.log` (`scripts/m4-exit-log.sh`) in place of `a1-invalidation.log`] | the pin (M4-PINS) |
| S5 read | prereg row; the Mac quiet-window run (gate column, both builds); the x64 VM timed job by the box protocol of 10:158 (provisional column: the CPU record and the model stop, the idle baseline and the load guard, 2 pinned CPUs, 31 paired rounds); read row; report | - | Mac window < 1 h (G); VM < 1 h | S2-S4 and S3b merged |
| S6 = PR-E | `crates/ep9_rt/src/module/units.rs`: a provider (2 function pointers: lookup, store) under the in-memory cache; `ep9rt --code-cache`; `crates/ep9_rt/build.rs` (the shared freshness step: std only, no build-dependency) | rt tests: Module and CommonJs kinds, row D3 | 1-2 days | lane L5 review |
| S7 = PR-F | the default in `ep9 run` | its own read | class E | RT stage 6; the M3 exit read |
| S8 | the `modules` extension; `ep9c build --bytecode <dir>` | unit tests + 1 app e2e | 3-5 days | H35 item 3; a module graph source |

Order: S0, S1, then S2 and S3 side by side, S3b, S4, S5. S6-S8 follow the gate cells. Total to the 8a and 8b cells: 9-11 agent-days (G; M4M:159 has 8-15).

## 11. Risks

| # | Risk | Mark | Hold |
|---|---|---|---|
| 1 | R under 2.0: verify, load and the first T0 run are in A and B | G | S0 on day 1; levers L-a to L-c before the prereg row; L-d with C3-b |
| 2 | L1 lazy compile makes path A faster and R smaller | D | the prereg row names the L1 state; owner call OC-2 |
| 3 | A unit from a dirty build is read by another dirty build of one commit; two trees share one override id | M (build id text) | `ep9c` warns in a dirty or unpinned build (section 4.1), not for an override alone; the cache is off when the tree is dirty or unknown or the id is an override (KR-7, rows E4, E10); owner call OC-6 |
| 4 | `ep9c` in its own workspace drifts from the root lock | D | the lock guard (row E9); join the root workspace at RT stage 6 [2026-12-17, DL RT-JOIN, in the cell so no line moves: stage 6 is built without `ep9c`; it joins at A3, and the lock guard stays until then] |
| 5 | The cache ON moves gate cells | D | OFF by default; kits set the env; PR-F is class E |
| 6 | The pinned `typescript.js` does not run as a plain script on ep9 | G | S0 tries it; else the subject is the runtime binary and S6 comes before S5 |
| 7 | H35 container core freezes at the A3 gate; the `modules` form is not fixed | M: H35:7 | a1-adr-fill.md item 3 before A3 |
| 8 | G8 cap: high reading **+3**, low 0. G8 counts a rewrite of a Frozen part; a fill whose kind a reviewer can dispute counts +1. The 3 fills on Frozen ADRs (H02-Q4, H27-Q1, H27-Q4) are +1 each only on a dispute. The 5 H35 rows count 0: H35 is Accepted and freezes at the A3 gate, so its 1 rewrite (item 2) is pre-freeze churn | M: docs/adr/README.md section 3.3; docs/decisions-log.md rows M12-PRE-G8, M12-PLAN-D5; H35:5, :7 | 3 PRs, one per ADR; the cycle's G8 row lists the 3 fills at their high reading |
| 9 | The Mac gate host is a shared desktop: 16 of 18 GW13 tries were VOID (FP section 7, risk 8). A G13 read can wait days for a quiet window | M: FP:287 | the load guard and the VOID rule of 10; the x64 VM column steers and never gates; owner call OC-8 |
| 10 | PR-C2 waits for a class E read slot, and the G13 prereg row waits for PR-C2 | D | PR-C2 is small and comes right after PR-C; open point in section 13 |

## 12. Owner calls (not decided here; the design follows the current call)

| # | Call | Current call (design follows it) | Options and cost |
|---|---|---|---|
| OC-1 | The G13 line if R misses after L-a to L-c | 2.0 (09:136, "est.") | keep 2.0 and build L-d with C3-b (weeks, class E); or a new line (owner words, RD-12) |
| OC-2 | Path A when L1 lazy compile is the default | "the ep9 cold source path" = the default path at the read | (a) default path (harder for R); (b) the eager path by a flag (keeps the precedent form) |
| OC-3 | Code cache ON by default, its directory and its 512 MiB cap | 07:127: `ep9 run` reads and writes the cache | ON at PR-F (writes to the user cache directory); or opt-in only (no default writes; exit 2b still reads with a flag) |
| OC-4 | Trust in cache entries and units | never a crash (RK35): hash and verifier on every load | skip the verifier for bytes the user's own engine wrote (faster B; a changed file can then crash) |
| OC-5 | One file for many modules | the sketch `app/ -> app.ep9u` (07:66) | one file by the `modules` extension (3-5 days); or a directory of units + index (1-2 days, no format work) |
| OC-6 | Units and the cache in dirty, archive or override builds | the build id names no tree state (C-19); an override counts as one source (SB10). Design: units warn in a dirty or unpinned build and not for an override alone; the cache is off in all 3 | a source digest in the id text (also C1-a's call 4): the cache then works in every build; or a key line with the freshness commit: the cache works under an override in a clean checkout only; or keep and warn |
| OC-7 | Snapshot packaging | none yet | side file (now, B-5); embedded in the binary (2-pass release build; opens the digest-skip call of C1-a) |
| OC-8 | Gate host for the G13 read | 10:157: the shared Mac in a quiet window. The owner word of 2026-12-02 was for GW13 | the Mac again, by the owner's word for this read (a window on the owner's desktop); or a bare-metal gate host (a purchase; the x64 cell could then read PASS); a rented cloud box can never gate (V12-D8) |

## 13. Open points and limits

- Not read: docs/plan/04-execution.md, H21, H37 and H38 in full (no A1 rule depends on them, D); S/m2/m16/m17p2/plan.md; the OL log.
- Not measured: every time in 7.1 that has no M mark. S0 replaces them.
- The gate host of class W for M4 is the Mac (10:157; section 7). The prereg row names it, the window, the builds and where the Mac binaries are built (the GW13 form). No row gives the Mac to this read yet (owner call OC-8).
- PR-C2 and the FWD-MERGE order rule. The rule holds the class E default ON flips (S2b, L1 lazy) and T1 ON until the M3 exit read. PR-C2 is no default ON flip (D). If the orchestrator reads the rule to hold PR-C2 too, the G13 prereg row waits with it, or it names today's order for A and B (the scalar body in both; R is lower, G).
- Not checked (G): that a CI build of `ep9` reads `clean` on each of the 4 targets, and how a VM check job copies a tree (a copy with no `.git` reads `commit unknown`). If either fails, the ep9_cli cache tests pass only by the cache-off branch there, and the 8b cell stays OPEN until a clean log exists (section 6). Part 6 of m4-exit already asks "dirty 0" of its 3 logs (M: tools/xtask/src/m4_exit.rs:35).
- The store runs right after the compile, on the main thread (G: small for most files). If row D of the bench shows a cost, the store moves to process exit.
- `ep9c` stage 1 has no module graph. The plan crate `ep9_aot` owns the graph (08-repo.md:85); S8 waits for it or for the runtime's resolver.
- Engine-embedded units for the runtime's built-in JS (07:64 "JS shims") are not in this design. They are the next use of `blob::write_unit` after G13, and they bear on M4 exit 1.
