# ep9 plan: repository and Cargo workspace

- One root workspace holds the engine, the runtime, the compilers and the tools. `exclude` keeps `third_party`, `fuzz` and `tools/ep9-typecheck` out of it [R09]. [2026-12-15: `exclude` has 13 paths today: also `spikes`, `crates/ep9_rt`, `crates/ep9_inspector`, `crates/ep9_url`, `crates/ep9c` (A1 PR-B, PR #73), `tools/calprobe`, `tools/cldr-tables`, `tools/hint-set`, `tools/cdp` and `tools/url-ref` (root `Cargo.toml`). 2026-12-16: 14 paths today: also `crates/ep9_http` (R40 W4-3). 2026-12-17 (DL RT-JOIN): 12 paths: `crates/ep9_rt`, `crates/ep9_url` and `crates/ep9_http` are root members now, and `tools/rolldown-plugin-ep9` is one more path.] [2026-12-30: 15 paths: also `tools/m4-tools` (PR #266), `tools/rolldown-gate` (PR #269) and `tools/napi-gate` (PR #341), no Cargo crates.] [2026-12-31 (DL NODE-BENCH): 16 paths: also `tools/node-bench`, no Cargo crate.] [2027-01-01, lane aot-bench:] 17 paths: also `tools/aot-gate`, no Cargo crate (row AOT-GATE).
- Dual mode adds 5 crates (`ep9_facts`, `ep9_hints`, `ep9_unit`, `ep9_aot`, `ep9c`) and renames 2 (`ep9_baseline`, `ep9_opt`). The deoptimizer runtime moves into `ep9_vm`.
- No engine crate depends on tsrs; the AOT review upholds this [R16][R17]. tsrs builds twice outside the root workspace: `tsrs_cli` for `ep9 check`, and `tools/ep9-typecheck` for AOT hints.
- The Cargo features `jit` and `aot` give three engine binaries. The jitless build keeps T0, the bytecode compiler, the unit loader and the deoptimizer (H5, H27).
- CI guards keep tsrs pins out of the engine graph and `ep9_hints` at zero dependencies. New xtask checks cover determinism, FP rules (`fp-check`, H36) and zero text relocations.

IDs used here: H2, H3, H5, H7, H13, H14, H16, H24, H26, H27, H30, H32, H34, H35, H36, H37; C10, C11; D1, D2, D4, D8, D12, D16, D17; A1h, A2, A3; K-A4H; M0; RX0, RX1, RX2; T0-T3; SP-tsrs-win; HINT-SET, TYPED-KERNELS, SHORT-RUN, JITLESS-SET; FactSnapshot, HINTED.

Evidence tags: [R02] [R03] [R04] [R08] [R09] [R13] [R14] [R16] [R17] [TSRS]. Paths are in the table at the end.

## 1. Tree

```
ep9/
├─ Cargo.toml            # [workspace] resolver = "3"; members = ["crates/*", "tools/*"]
│                        # exclude = ["third_party", "fuzz", "tools/ep9-typecheck"]   <- required [2026-12-15: + 10 more paths today; the line 3 note] [2026-12-30: + 12 more paths; the line 3 note] [2026-12-31: + 13 more paths; the line 3 note]
├─ rust-toolchain.toml   # channel = "1.99.1" (same as tsrs; D8) [2026-12-24: 1.100.1 since 2026-12-23, row RUST-1100; tsrs stays on 1.99.1] [2026-12-30: 1.101.0, row RUST-1101]
├─ .gitignore            # /target/  /third_party/*/  !/third_party/patches/
│                        # /tools/ep9-typecheck/target/  /tools/ep9-typecheck/Cargo.lock      (new)
├─ docs/adr/             # one ADR per H row (H1-H37); CODEOWNERS on contract crates [2026-12-30: the files are H01-H42 today]
├─ LICENSE-MIT, LICENSE-APACHE, THIRD-PARTY-LICENSE   # MIT OR Apache-2.0; no NOTICE file (12-governance §1)
├─ .gitattributes        # LF everywhere; *.patch -text; binary list (12-governance §6)
├─ expectations/         # test262.<target>.<mode>.txt (changed), test262-parse.<target>.txt, node-tests.txt, wpt.txt,
│                        # node-test-exclusions (D4), jetstream-m2.txt, jetstream-m7.txt, npm-ranking,
│                        # hint-set.txt, typed-kernels.txt, short-run.txt, jitless-set.txt   (new) [2026-12-14: also in the tree: startup-set.txt, a1-invalidation.txt, test262-gc-skip.txt, bytecode-corpus.digest, fp-check-allow.toml, adr-trailer-exceptions.txt; not in the tree yet: node-tests.txt, wpt.txt, node-test-exclusions, npm-ranking]
├─ third_party/          # pins and patches unchanged [2026-12-14: also the pins ada-url, icu4x, node-test, fuzzilli and hint-{hono,typescript,vscode}, each with its sync script] [2026-12-27: also the pins v8-mjsunit and wpt-fetch, and `npm-pins.txt` (npm packages by version and sha512)]
│  ├─ tsrs.commit        # 745eb10a...  (never a dependency of any root-workspace crate)
│  ├─ test262.commit     # d53ebc8b...
│  ├─ bench-octane.commit    # chromium/octane: Octane-7 kernels, TS workload
│  ├─ bench-v8v7.commit      # boa-dev/data branch benchmarks: bench/bench-v8/combined.js (v8-v7)
│  ├─ bench-jetstream.commit # WebKit/JetStream branch JetStream3.0
│  ├─ shells.toml            # reference shells: version, asset and sha256 per platform (sync-shells.sh)
│  ├─ regress.commit     # base of the RX0 fork
│  ├─ oxc.commit         # only while ep9 carries oxc patches (commit of the 0.155.0 release) [2026-11-25, M12-P1 L1-STACK-CHECK: present since M12-P1 (the vcs commit of the oxc_parser 0.158.0 package); its patches are third_party/patches/oxc (0001 manifest, 0002 layer 1; 01-front-end section 7)] [2026-12-08, DEPS-BUMP-3: the vcs commit of the oxc_parser 0.160.0 package (87e38f32); its patches are the pin folder third_party/patches/oxc/87e38f32.../ (0001, 0002, README.md); the 2 files of the 0.158.0 set stay] [2026-12-24, DEPS-BUMP-4: the vcs commit of the oxc_parser 0.163.0 package (fb1f146b), with the pin folder third_party/patches/oxc/fb1f146b.../] [2026-12-27, DEPS-OXC-164: that of the oxc_parser 0.164.0 package (949033f3), with the pin folder third_party/patches/oxc/949033f3.../ (0001 to 0003)] [2026-12-30, OXC-165: that of the oxc_parser 0.165.1 package (244b7e9c), with the pin folder third_party/patches/oxc/244b7e9c.../ (0001 to 0003)]
│  └─ patches/<name>/NNNN-*.patch   # <name> = the pin name: tsrs, oxc, regress, bench-jetstream, ...
├─ scripts/
│  ├─ sync-lib.sh        # shared: fetch pin, reset, apply patches in order, write stamp
│  ├─ sync-tsrs.sh       # sync-lib + build tsrs_cli + build tools/ep9-typecheck            (changed)
│  └─ sync-{oxc,regress,test262,bench,shells,node-tests,wpt}.sh   # sync-bench.sh syncs the 3 bench-* pins [2026-12-14, research 38 phase U5c: and a 4th, bench-url-dataset.commit (ada-url/url-dataset, out.txt = the data set DS1 of the URL speed read; read from its git-ignored checkout, never copied)] [2026-12-14: the scripts today: sync-{oxc,regress,test262,bench,shells,node-test,icu4x,ada-url,fuzzilli,hint-set,tsrs,lib}.sh; sync-wpt.sh is not written yet] [2026-12-30: also sync-{npm-pins,rolldown,startup-set,http-bench,v8-mjsunit,wpt-fetch,node-napi-test}.sh; sync-wpt.sh is still not written]
├─ crates/               # section 2
├─ tools/
│  ├─ test262/ bench/ difftest/ nodecompat/ xtask/   # root workspace members [2026-12-14: root members today: bench, test262, xtask; difftest and nodecompat are not built. Outside the root workspace: calprobe and cldr-tables (own workspaces), cdp, hint-set and url-ref (no Cargo crate); and `spikes/` at the root] [2026-12-30: also `rolldown-plugin-ep9`, `m4-tools`, `rolldown-gate` and `napi-gate` (no Cargo crates); difftest and nodecompat are still not built] [2026-12-31: also `node-bench` (no Cargo crate): node's own `benchmark/` programs in ep9 and in node] [2027-01-01, lane aot-bench:] Also `aot-gate` (no Cargo crate): ahead-of-time code in ep9 against node.
│  └─ ep9-typecheck/     # OWN [workspace]; tsrs crates by path; lock copied from tsrs      (new)
└─ fuzz/                 # cargo-fuzz targets (own workspace, nightly)
```

**Names (decision NAMING, 2026-10-20).** One pin per git checkout: `third_party/<name>.commit` pins `third_party/<name>/`, and its patches live in `third_party/patches/<name>/` (sync_dep, §5). Expectation files are `<suite>.<target>[.<mode>].txt`. `<target>` is the Rust target triple (for example `aarch64-apple-darwin`). `<mode>` is the `--force-mode` value (`jit`, `aot-baseline`, `aot-opt`, `hybrid`; only `jit` before A3). `test262-parse.<target>.txt` has no mode, because the front end is the same in every mode (H5).

| Excluded path | Why |
|---|---|
| `third_party` | Path deps under the root become members. The build then fails with "error inheriting edition" [R09]. The `[patch.crates-io]` paths into `third_party/oxc` also need it |
| `fuzz` | Own workspace on nightly |
| `tools/ep9-typecheck` | Own `[workspace]` root with tsrs's exact versions. Inside the root workspace, tsrs's Cargo.lock is ignored and its exact pins leak in [R09] [2026-12-15, a note for this table: 10 more excluded paths have no row here: `spikes`, `crates/ep9_rt`, `crates/ep9_inspector`, `crates/ep9_url`, `crates/ep9c`, `tools/calprobe` and `tools/cldr-tables` (own workspaces), and `tools/hint-set`, `tools/cdp` and `tools/url-ref` (no Cargo crate); see the line 3 note. 2026-12-17 (DL RT-JOIN): `crates/ep9_rt` and `crates/ep9_url` left this list: root members now] [2026-12-30: also with no row here: `tools/rolldown-plugin-ep9`, `tools/m4-tools`, `tools/rolldown-gate` and `tools/napi-gate` (no Cargo crates)] [2026-12-31: and `tools/node-bench` (no Cargo crate)] [2027-01-01, lane aot-bench:] And `tools/aot-gate` (no Cargo crate). |

The 4 new expectation files pin HINT-SET, TYPED-KERNELS, SHORT-RUN and JITLESS-SET ([10-quality.md](./10-quality.md)).

## 2. Crates

"x" = linked into that binary. "ep9 jitless" is the `ep9` CLI built without `jit`. The iOS library (D16) is the same set without `ep9_cli`.

| Crate | Purpose | unsafe | Feature | ep9 JIT | ep9 jitless | ep9c | ep9-typecheck |
|---|---|---|---|---|---|---|---|
| `ep9_platform` | VA reserve incl. the code range (H7); MAP_JIT/W^X under `jit`; stack bounds; signals/SEH; spill trampolines; unwind registration for JIT code and loaded units | yes | default | x | x | x | - |
| `ep9_value` | NaN-box `Value`, `JsResult`, `Throw`, tags, NaN purification. No deps | yes (Miri) | default | x | x | x | - |
| `ep9_heap` | Cage, pages, GC S0-S3, barrier, CSS, roots, verifier; + unit RW-data visitor hook [2026-12-30: beside it, the new root crate `ep9_mem` (H41, #325/#342/#354, reviewed `unsafe`) owns engine memory outside the GC heap (`Blocks`, `HugeBlocks`, `ParseBlocks`, `HugeParseBlocks`, `Arena`, `Kept`, `Room`, `Text`, `Pages`)] | yes | default | x | x | x | - |
| `ep9_bytecode` | Opcodes, encoding, verifier, disassembler; + ABI version, determinism, stable function ids, CompiledUnit serialization incl. TS flags and hint section (H2; the section stays empty: doc 13 F-R1) | no | default | x | x | x | - |
| `ep9_frontend` | The only oxc importer: parse, semantic, depth guard, scope pass, BytecodeGen + TS lowering, hint join from `.ep9h`, lone-surrogate shim, L1 cache | small, contained | default | x | x | x | - |
| `ep9_vm` | Isolate, realms, objects, strings, interpreter, ICs, frames; + deoptimizer runtime, fuse registry, dispatch slots with AOT kinds, pc->code registry (H14), FactSnapshot export | yes (reviewed) | default | x | x | x | - |
| `ep9_builtins` | ECMA-262 spec layer. Until M1a: one crate, one module per test262 area; its engine dependencies are `ep9_vm` and `ep9_math`, plus `ep9_temporal` for the Temporal modules (W4-BUILTINS-CRATE; dep-guards check 8; spec-temporal T1, H20:301). The split into one `ep9_builtins_*` crate per test262 area (C10) is checked again at M1a [2026-12-14: and `ep9_intl` for Intl (row INTL-I1-D1; dep-guards check 8)] | forbid | default | x | x | x | - |
| `ep9_numconv` | dtoa ports, radix, StringToNumber, f16 | no (Miri) | default | x | x | x | - |
| `ep9_math` (new) | One Rust Math (H36): CR libm-class functions, `pow_js`, V8 `hypot`, exact `fmod`, `fma_exact`. No dependencies | one fn (fma dispatch); Miri skips corpus tests | default | x | x | x | - |
| `ep9_bigint` (new) | BigInt digits on dashu; V8 `src/bigint` port at M8. Only `ep9_vm` depends on it (dep-guards check 17) | forbid | default | x | x | x | - |
| `ep9_regexp` | Backend trait. RX0 regress fork; RX1 and RX2 irregexp port [2026-12-14: the RX1 port is the crate `crates/ep9_rx1` (forbid; steps 1-4 built); nothing in the engine calls it before step 5, and then only `ep9_vm` may depend on it (dep-guards check 22)] [2026-12-24: RX1 is the backend of every ep9 build since 2026-12-18 (row RX-SWITCH-U17). RX2 is the crate `crates/ep9_rx2`; it runs only with T1 on (row RX2)] | backend only | default; RX2 under `jit` | x | x (RX1) | x | - |
| `ep9_intl` | ECMA-402 on ICU4X | forbid | `intl` [2026-12-14: no `intl` feature exists; `ep9_builtins` links `ep9_intl` in every build] | x | x | x | - |
| `ep9_temporal` | temporal_rs glue; tz provider (Date later, below ep9_vm) | forbid | default | x | x | x | - |
| `ep9_snapshot` | Heap serializer and deserializer, external-reference table; + stable index tables (H13) [2026-12-30: there is no separate `ep9_snapshot` crate; the snapshot format, validator, serializer and CLI live in `ep9_unit`, `ep9_vm` and `ep9_cli` (#327, row SNAPSHOT)] | yes | default | x | x | x | - |
| `ep9_facts` (new) | FactSnapshot schema (= feedback schema, H16), `.ep9prof` format, HINTED entries for the unit container `facts` section (kind 6, H35; the one home: doc 13 F-R1) | no | default | x | x | x | - |
| `ep9_hints` (new) | `.ep9h` reader and writer (H37). **Zero dependencies** | no | default | x | x | x | x |
| `ep9_unit` (new) | Unit container (`.ep9u`, `.o` sections), header and versions, verify; loader (map, register, resolve, install dispatch slots, fallback); writer (`object` crate) [2026-12-14: the writer is own code, `ep9_unit::obj` (row M8-P3-D5), with no `object` crate] | yes (loader) | loader default; writer `aot` | x (loader) | x (loader) | x | - |
| `ep9_masm` | MacroAssembler x64/arm64 with abstract relocation kinds (H34). JIT finalize, code space, dispatch-table writes, jitdump; unit finalize | yes | `jit` or `aot` | x | - | x | - |
| `ep9_baseline` (was `ep9_jit_baseline`) | T1 code generator: JIT emit (`jit`) and baseline-AOT emit (`aot`) [2026-12-15: since T1 PR 3 (PR #94, merge `d3b71b23`) the T1 code space and the stub runner tests are in the new internal crate `ep9_tier` (`jit`, on by default; no workspace member depends on it, dep-guards check 29); `ep9_baseline` is the translator only and is empty until the S4b translator PR] [2026-12-24: the translator is built. T1 runs JS code with `--tier=baseline` and is off by default; `ep9_cli` links `ep9_tier`, which links `ep9_baseline`] | yes | `jit` or `aot` | x | - | x | - |
| `ep9_opt` (was `ep9_jit_opt`) | T2 (later T3) IR, fact model (H30), passes, regalloc, deopt-metadata emission, OSR; JIT emit and optimized-AOT emit. No deoptimizer runtime [2026-12-24: the crate exists for aarch64 and x86-64 (T2, row T2-CRATE); no other crate links it yet] [2027-01-01, lane t2-seam:] `ep9_tier` links it, with the feature `jit` (row T2-SEAM; dep-guards check 29 names the one dependent). [2027-01-01, lane aot-opt:] `ep9c` is its second user, for optimized code in units (row AOT-OPT). | yes | `jit` or `aot` | x | - | x | - |
| `ep9_aot` (new) | AOT driver: module graph, `.ep9prof` and `.ep9h` loading, hot-set selection, FactSnapshot assembly; calls `ep9_baseline`/`ep9_opt`; writes units through `ep9_unit` [2026-12-27: not built] [2027-01-01, lane aot-link:] The first part is built (row AOT-LINK): the link step over the whole program, which gives facts. It calls no compiler and writes no unit; the driver is `ep9c`. It depends on `ep9_bytecode` and `ep9_facts` only (dep-guards check 44). | no | `aot` | - | - | x | - |
| `ep9` | Unstable embedding facade; + unit loading API [2026-12-27: not built] | minimal | default | x | x | - | - |
| `ep9_runtime` | Event loop, module loader (ESM/CJS/TS), workers, web APIs [2026-12-13, R38 phase U1a (DL URL-ADA-PORT, URL-CRATE; in the cell so no line moves): the WHATWG URL parser of the web APIs is the new crate `ep9_url` (`crates/ep9_url`), a Rust port of ada-url v4.1.1: its own workspace with 0 dependencies, `#![forbid(unsafe_code)]` until the SIMD phase U5b; `ep9_rt` (the built form of this row) depends on it from phase U4, and it becomes a root member with `ep9_rt` at the join (done: 2026-12-17, DL RT-JOIN; `ep9 run` of `ep9_cli` starts `ep9_rt`). Its port map is `crates/ep9_url/PORT.md`] [2026-12-26, lane node-process, in the cell so no line moves: the calls of the system that `ep9_rt` needs and std does not have are in the new crate `ep9_os` (`crates/ep9_os`, a root member: terminals, reads and writes of the standard streams, ids, facts for `node:os`), because `ep9_rt` has no unsafe code. Its unsafe code is in `src/unix.rs` and `src/windows.rs`, its dependencies are libc and windows-sys, and only `ep9_rt` uses it (rt-guards OSCRATE, dep-guards 36 and 37)] [2026-12-26, PR #280: more files with unsafe code came (random bytes, the pipes of a child process); the head of its `src/lib.rs` names them all] [2026-12-31, lane node-zlib, in the cell so no line moves: the codecs of `node:zlib` are in the new crate `ep9_zlib` (`crates/ep9_zlib`, a root member, no JS value and no unsafe code of ours) on zlib-rs, brotli, brotli-decompressor and structured-zstd, with no C code and no build script; only `ep9_rt` uses it (rt-guards ZLIBCRATE, dep-guards 42 and 43)] [2027-01-02, lane node-crypto, in the cell so no line moves: the cryptography of `node:crypto` is in the new crate `ep9_crypto` (`crates/ep9_crypto`, a root member, no JS value): own Rust for hash functions, HMAC, PBKDF2 and HKDF, the rest on aws-lc (`aws-lc-sys`, the first C library in the release program; its unsafe code is in `src/ffi/`; rt-guards CRYPTOCRATE, dep-guards 45 and 46)] [2027-01-02, lane node-tls, in the cell so no line moves: TLS of `node:tls` is in the new crate `ep9_tls` (`crates/ep9_tls`, a root member, no JS value, no IO and no unsafe code) on rustls and `ep9_crypto`; rt-guards TLSCRATE, dep-guards 47 and 48] | no | default | x | x | - | - |
| `ep9_node` | `node:*` modules, Buffer, V8 stack API [2026-12-27: there is no such crate; this code is in `ep9_rt` (`src/node`)] | no | default | x | x | - | - |
| `ep9_inspector` | CDP server, sampling profiler, heap-snapshot writer [2026-12-25, PR #267: the protocol is built here with no dependency, and the server and the pause loop are in `ep9_rt` (`src/inspect`); no profiler and no heap-snapshot writer yet] | no | default | x | x | - | - |
| `ep9_napi` | Node-API C ABI (D4); stack walks cover AOT frames [2026-12-30: built (#341, #362, rows NODE-API and NAPI-FAST; H42 Draft): 161 Node-API 10 functions + `node_module_register`, reviewed `unsafe`, linked into `ep9_cli`] | yes (FFI) | default | x | x | - | - |
| `ep9_cli` | Binary `ep9`: run, repl, eval, check, snapshot build, test262 host, Fuzzilli REPRL, JSC-shell API; flags `--jitless`, `--unit`, `--profile-out` [2026-12-30: built: `run`, `check` (PR #279), `snapshot build` / `check` (PR #327), `-e`, `--unit`, and `--reprl` on Linux and macOS (its coverage needs a build of its own); not built: a repl, the JSC-shell API (`tools/bench/jetstream/ep9-host.mjs` stands in for it), `--jitless`, `--profile-out`; the test262 host is `tools/test262`] | deny; two allowed modules (`reprl`, since M4-P0, and `snapshot`, since PR #327) | default | x | x | - | - |
| `ep9c` (new) | Binary `ep9c`: `build --bytecode`, `--baseline`, `--opt`, `--profile`, `--hints`, `--tsconfig`, `--emit obj\|blob`, `--all`; `inspect`; `--sound` only if the D17 rule picks (c) [2026-12-15: stage 1 is built (A1 PR-B, PR #73, merge `74d90c8c`): `crates/ep9c`, its own workspace until it joins the root, with `build --bytecode` and `inspect` only] [2027-01-01, lane aot-units:] `build --baseline [--facts <file>]` is built (row AOT-UNITS). `ep9c` has edges to `ep9_baseline`, `ep9_facts`, `ep9_masm` (default features off), `ep9_platform` and `ep9_vm`, and stays its own workspace. [2027-01-01, lane aot-link:] `link` and `facts` are built (row AOT-LINK). [2027-01-01, lane aot-bench:] `build` takes `.ts`, `.mts` and `.cts` files (row AOT-GATE). [2027-01-01, lane aot-opt:] `build --opt` is built (row AOT-OPT), with an edge to `ep9_opt`. | no | `aot` | - | - | x | - |

- `ep9c` links the engine core. So its compilers use the same intrinsic, builtin and ShapeId tables as the runtime.
- Tools in the root workspace: `tools/test262` (+ `--force-mode`), `tools/bench` (+ AOT benchmark sets), `tools/difftest` (+ mode x tier, hint chaos), `tools/nodecompat`, `tools/xtask` (§7). [2026-12-14: root tool members today: bench, test262 and xtask; difftest and nodecompat are not built]
- test262 and difftest build twice. `jit` + `aot` runs the jit and hybrid modes. `aot` without `jit` runs the AOT-jitless code kinds with no runtime codegen. That build differs from the shipped jitless `ep9` only by the AOT emitters and `ep9_aot` ([10-quality.md](./10-quality.md) §1).
- `fuzz/` adds targets for the unit loader and the `.ep9h` and `.ep9prof` parsers. CODEOWNERS adds `ep9_unit`, `ep9_aot` and `ep9_facts`.

## 3. Binaries

```
 root workspace (one Cargo.lock)                       outside the root workspace
 +-------------------------------------------------+   +---------------------------------------------+
 | ep9_cli -> ep9 facade -> ep9_runtime -> ep9_vm  |   | third_party/tsrs (tsrs's workspace + lock)  |
 |   always: T0, compiler, ep9_unit loader         |   |   tsrs_cli ----------------> binary `tsrs`  |
 |   `jit`:  ep9_masm, ep9_baseline, ep9_opt       |   | tools/ep9-typecheck (own [workspace])       |
 | ep9c -> ep9_aot -> ep9_baseline, ep9_opt        |   |   tsrs crates (path) + ep9_hints (path)     |
 |   `aot`:  ep9_masm unit finalize, unit writer   |   |   -------------> binary `ep9-typecheck`     |
 | ep9_frontend -> oxc_* =0.155.0, ep9_hints       |   +---------------------------------------------+ [2026-12-14: oxc_* =0.160.0 since DEPS-BUMP-3] [2026-12-24: oxc_* =0.163.0 since DEPS-BUMP-4] [2026-12-27: oxc_* =0.164.0 since DEPS-OXC-164] [2026-12-25: ep9_frontend -> ep9_math, ep9_value too, for the constants of TS enums (H36)] [2026-12-30: ep9_frontend -> ep9_platform and ep9_mem too (#282, #325, #358)] [2026-12-30: oxc_* =0.165.1 since OXC-165]
 +-------------------------------------------------+
 ep9 check --spawn--> tsrs                 ep9c build --hints --spawn--> ep9-typecheck --> .ep9h
```

| Binary | Workspace | Features | Contains | Leaves out | Serves |
|---|---|---|---|---|---|
| `ep9` (JIT build) | root | default (`jit`) | T0, bytecode compiler, T1, T2, JIT code space, unit loader, deoptimizer, runtime [2026-12-27: T1 is in it and off by default (row T1-DEFAULT); T2 is not linked yet] [2027-01-01, lane t2-seam:] T2 is in it and off by default (row T2-SEAM). | Unit writer, `ep9_aot` | JIT mode; hybrid mode with `--unit` |
| `ep9` (jitless build) | root | no `jit` | T0, bytecode compiler, unit loader, deoptimizer, runtime | `ep9_masm`, `ep9_baseline`, `ep9_opt`, all runtime codegen | AOT-jitless mode; locked-down hosts |
| iOS library (D16) | root | no `jit` | As the jitless build, without `ep9_cli`; units linked in as `.o` | As above | AOT-jitless mode on iOS |
| `ep9c` | root | `aot` | Engine core, `ep9_aot`, AOT emit in `ep9_baseline`/`ep9_opt`, unit finalize, unit writer | Runtime codegen, event loop, `node:*`, inspector, Node-API | Builds units |
| `ep9-typecheck` | `tools/ep9-typecheck` | n/a | tsrs crates, `ep9_hints` | Every engine crate | Writes `.ep9h` |
| `tsrs` | `third_party/tsrs` | n/a | `tsrs_cli` | Every ep9 crate | `ep9 check` |

- **Why jitless keeps the compiler and T0.** eval, `new Function` and `toString` must work in every mode (H5). Hermes' lean VM without its compiler aborts; the compiler is 2.4 MB of its 6.0 MB [R14].
- **Why jitless keeps the deoptimizer.** Optimized-AOT code deopts to T0 or baseline-AOT, and debugger attach deopts AOT frames (H24, H32).

## 4. Performance note (unchanged)

The hot code stays in one crate, `ep9_vm`: interpreter, ICs, shapes, strings and builtin fast paths. Release builds use fat LTO and `codegen-units = 1`, as the parser benchmarks did [R03] (C10).

## 5. How `third_party/tsrs` is consumed

1. **No root-workspace crate depends on tsrs.**
   - Its exact pins (`unicode-id-start =1.1.2`, `icu_normalizer =2.3.0`) would enter the engine graph. oxc would drop to Unicode 15.1 and fail 16 test262 identifier tests [R02][R09].
   - In-process use also brings a fixed 32 GiB reservation at 0x4001_0000_0000, arenas that live until exit, and about 220 globals [R09][R13].
2. **`exclude = ["third_party"]` stays** (§1).
3. **Two builds outside the root workspace** (C11):

| Build | Workspace | Lock | Toolchain | Output | Used by |
|---|---|---|---|---|---|
| `tsrs_cli` | tsrs's own (`third_party/tsrs`) | tsrs's Cargo.lock | tsrs's `rust-toolchain.toml` (1.99.1) | `tsrs` | `ep9 check` |
| `ep9-typecheck` | `tools/ep9-typecheck`, empty `[workspace]` | tsrs's lock, copied; unused entries pruned; 2 ep9 entries added | Same channel as tsrs (1.99.1, H26) | `ep9-typecheck` | `ep9c build --hints` |

4. **ep9-typecheck depends on tsrs crates and `ep9_hints` only.** Both are path deps. `ep9_hints` has zero dependencies, so the tool adds only 2 packages to tsrs's graph.
5. **Discovery.** `ep9 check` finds `tsrs` through `EP9_TSRS`, else next to the `ep9` binary. `ep9c` finds `ep9-typecheck` through `EP9_TYPECHECK`, else next to `ep9c`. [2026-12-26, EP9-CHECK, at the line end so no line moves:] As built, `ep9 check` has a third place: the absolute folders of `PATH`. A wrong `EP9_TSRS` is an error and no other place is tried; on Windows only an `.exe` counts.
6. **CI sync-check.** It runs on the unix targets when any `*.commit` or patch file changes. It re-syncs, re-applies patches and builds both tools. It runs `ep9 check` smoke tests and a hint-export golden test (`.ep9h` compared byte for byte). [2026-12-27: no such job on unix: the job SP-tsrs-win builds both tools and runs `ep9 check` on windows-x64 (recorded, not blocking), and dep-guards check 27 compares the two locks in each pull request.]
7. **SP-tsrs-win (M0 week 1, 0.25 PM est.).** Build `tsrs_cli` on x86_64-pc-windows-msvc and run the smoke tests.
   - Upstream builds a Windows x64 release binary and smoke-tests it (`--version`, exit 2 on a type error) [TSRS .github/workflows/release.yml:292-408]. Its one per-PR Windows CI job checks `tsrs_checker` and runs the `tsrs_api_transport` tests [TSRS .github/workflows/ci.yml:43-55]. The Windows release job (only when a release is cut) also runs the full conformance suite as PGO training; it fails on a crash, a timeout or fewer than 10,000 cases [TSRS .github/workflows/release.yml:295, :336-341; .github/scripts/pgo-train-windows.ps1:14-26]. On Windows tsrs uses plain pointers, because compressed_ptrs is unix-only [TSRS crates/tsrs_core/build.rs].
   - Budget: ≤ 2 local patches. It runs again for `ep9-typecheck` in A1h. On failure, `ep9 check` on Windows prints "not supported" and `ep9c --hints` stays unix-only (D2). [2026-12-26: it passes: `ep9 check` runs on windows-x64 too (PR #279). The CI job SP-tsrs-win runs it with the real tsrs; the job is recorded and blocks nothing.]
8. **Oracle build facts** [R13]. The prototype linked 21 tsrs crates (363k lines) through the public API, with no tsrs change. A clean build took 38 s; the stripped binary is 13.6 MB.
   - Drift: a 2-line fix against an 8-day-old tsrs, 6 compile errors against a 15-day-old one. Budget: ≤ 2 local tsrs patches (est., D12); upkeep above 1 PM per year trips K-A4H.
   - Limit: without tsrs regions, the fixed 32 GiB range aborted at about 4,800 composite projects (issue #597). Large monorepos may need one run per project.
9. The local `tsrs_cli` build has no PGO or BOLT; tsrs release binaries have both [TSRS Cargo.toml:86-89]. Type-check speed is not an engine gate.

`scripts/sync-lib.sh` (shared by every `sync-<name>.sh`; v1 plus `core.autocrlf=false` in each checkout, [12-governance §6](./12-governance.md#6-line-endings)):

```bash
# usage: sync_dep <name> <git-url>; caller sets: set -euo pipefail; root=...
patch_hash() { { for p in "$1"/*.patch; do [ -e "$p" ] && cat "$p"; done; true; } | git hash-object --stdin; }
sync_dep() {
  local name=$1 url=$2 dir="$root/third_party/$1" pdir="$root/third_party/patches/$1" rev want
  rev="$(tr -d '[:space:]' < "$root/third_party/$name.commit")"
  want="$rev $(patch_hash "$pdir")"
  [ -d "$dir/.git" ] || { git init -q "$dir"; git -C "$dir" remote add origin "$url"; }
  git -C "$dir" config core.autocrlf false           # LF on every OS: .gitattributes stops at this work tree
  [ "$(cat "$dir/.ep9-stamp" 2>/dev/null || true)" = "$want" ] && return 0
  git -C "$dir" fetch -q --depth 1 origin "$rev"
  git -C "$dir" checkout -q -f --detach FETCH_HEAD   # drops patches from earlier runs
  git -C "$dir" clean -q -fd                         # keeps ignored target/
  for p in "$pdir"/*.patch; do [ -e "$p" ] || continue; git -C "$dir" apply --whitespace=nowarn "$p"; done
  echo "$want" > "$dir/.ep9-stamp"                   # re-runs when the pin OR the patch set changes
}
```

`scripts/sync-tsrs.sh` (changed: it also builds `ep9-typecheck`):

```bash
#!/usr/bin/env bash
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
. "$root/scripts/sync-lib.sh"
sync_dep tsrs https://github.com/oxc-project/tsrs.git
tsrs="$root/third_party/tsrs"; tc="$root/tools/ep9-typecheck"
chan="$(sed -n 's/^channel *= *"\(.*\)"/\1/p' "$tsrs/rust-toolchain.toml")"   # 1.99.1 today
# 1) `ep9 check`: tsrs_cli in tsrs's own workspace (its lock, profile, toolchain; no PGO/BOLT)
(cd "$tsrs" && cargo build --release --locked -p tsrs_cli)
# 2) AOT type oracle: own empty [workspace]; start from tsrs's exact lock, add only ep9 entries
cp "$tsrs/Cargo.lock" "$tc/Cargo.lock"
(cd "$tc" && cargo "+$chan" update --workspace && cargo "+$chan" build --release --locked)
echo "tsrs:          $tsrs/target/release/tsrs"
echo "ep9-typecheck: $tc/target/release/ep9-typecheck"
```

- `cargo update --workspace` adds the `ep9-typecheck` and `ep9_hints` entries and drops unused tsrs entries. It keeps every other version. The lock guard (§7) checks this.

## 6. How oxc is consumed

- From crates.io with exact pins (D1 = E): `=0.160.0` on the 8 oxc crates of the root `Cargo.toml` since DEPS-BUMP-3 (2026-12-08); `=0.158.0` from DEPS-BUMP-1 (2026-11-10). DEPS-BUMP-2 (2026-11-24) kept 0.158.0: with 0.159.0 a debug parse at the depth cap leaves a 1.009x worker stack margin (the design wants 1.5x). DEPS-BUMP-3 raised the stack units with the pin (H01 B2), so a parse at the cap keeps the 1.5x margin on the 4 CI targets (T-D). [2026-12-17: `=0.163.0` since DEPS-BUMP-4 (PR #127).] [2026-12-27: `=0.164.0` since DEPS-OXC-164 (PR #315), with 2 of 3 source patches.] [2026-12-30: `=0.165.1` since OXC-165, with the same 2 source patches.]
- One bump PR at a time, every 2 weeks (user rule 2026-11-10, route DEPS-BUMP; it was about every 8 weeks). The same PR bumps the other Cargo deps that no other track holds. Each bump carries a test262 diff and an instruction-count diff [R04].
- Local patches only through the oxc track ([01-front-end.md](./01-front-end.md); ≤ 3 patches, each linked to an upstream PR). The depth-counter patch is the most likely one.
- `oxc_transformer` runs only for TS legacy decorators (D4). Those files get no hints. All other TS lowering is in BytecodeGen (H3). [2026-12-25, PR #256: not built: `oxc_transformer` is no dependency, and a decorator is a SyntaxError. The other TS lowering is a pass in front of `oxc_semantic` (row TS-RUN).]

## 7. Dependency guards and xtask checks

| Guard (every PR) | Rule | Evidence |
|---|---|---|
| Unicode pin | `cargo tree -i unicode-id-start` in the root workspace shows only ≥ 1.5.0 (Unicode 17) | [R02] |
| No tsrs in the engine | `cargo tree -i tsrs_core` is empty for the whole root workspace | [R09][R13] |
| `ep9_hints` | 0 normal and build dependencies [2026-12-13, R38 phase U1a (DL URL-CRATE; in the cell so no line moves): `ep9_url` too: 0 dependencies of any kind. While it is its own workspace, `.github/scripts/rt-guards.mjs` URLCRATE checks its manifest (no dependency or target table; the 2 profile tables equal the root ones); dep-guards check 31 (0 normal and build dependencies) reads it once it is a root member, and check 32 (only `ep9_rt` depends on it) reads the root members' edges to it now: none before the join. 2026-12-16, R40 W4-3: `ep9_http` has 1 dependency, httparse `=1.10.1` (no build, dev or target table); rt-guards.mjs HTTPCRATE checks its manifest while it is its own workspace; dep-guards check 33 (no dependency but httparse) reads it once it is a root member, and check 34 (only `ep9_rt` depends on it) reads the root members' edges to it now: none before the join. 2026-12-17 (DL RT-JOIN): `ep9_rt`, `ep9_url` and `ep9_http` are root members, checks 31 to 34 read them, and rt-guards.mjs MEMBER replaces the profile and exclude checks] | [R13] |
| ep9-typecheck lock | Every package in its Cargo.lock has the same version as in tsrs's lock. Only `ep9-typecheck` and `ep9_hints` are new | [R09] |
| Jitless build | The shipped jitless `ep9` has no `jit` feature and no `ep9_masm`, `ep9_baseline` or `ep9_opt`. The `aot`-only test build is exempt | H27 |
| `object` crate | Exact `=` pin; version chosen at A2 [2026-12-14: not used: A2-OBJ writes the `.o` form with no new dependency (row M8-P3-D5)] | H35 |
| cargo deny | Ban LGPL crates (malachite, rug). Track MPL file-level copyleft and tsrs's Apache-2.0 NOTICE; the NOTICE ships with `ep9-typecheck`. Licence allow list and notice rules: [12-governance §1](./12-governance.md#1-licence) | [R04][R08][R13] |

| xtask check | What it verifies | From |
|---|---|---|
| v1 checks (unchanged) | Tail-call disassembly (every release handler ends in an indirect branch, Win64 included); ≤ 4 handler arguments; size asserts (`Value`, `JsResult`, word0 = 8 B); ADR lint for H-row crates; pin-leak guard (the guards above) | M0 |
| Determinism (new) | Compile the test262 + bench corpus twice per target. CompiledUnit hashes must match (H2) | M0 week 3; gate at M0 exit |
| Unit golden files (new) | The H35 header struct and container spec v0 match committed golden files | M0 exit |
| Feature matrix (new) | `default` (`jit`), jitless (no `jit`) and `aot` build and test on 4 targets (H27) | M0 week 4 |
| fp-check (H36, new) | No banned libm symbol, no FMA instruction outside `ep9_math`, no second math crate; 5 targets; exceptions in `expectations/fp-check-allow.toml`. Root `clippy.toml` bans the std libm methods, `powi`, `rem_euclid`, `div_euclid`, `mul_add` and `algebraic_*` | Stub M0 week 2 |
| Zero text relocations (new) | Each unit text section has 0 relocations; the writer rejects HeapConst (H34, H35) | A2 |
| `ep9_hints` zero-deps (new) | The `ep9_hints` manifest lists no dependencies (H37) | A1h |

## Changes vs plan v1

| Area | v1 | v2 |
|---|---|---|
| `exclude` | `third_party`, `fuzz` | + `tools/ep9-typecheck` |
| New crates | n/a | `ep9_facts`, `ep9_hints`, `ep9_unit`, `ep9_aot`, `ep9c` |
| Renamed crates | `ep9_jit_baseline`, `ep9_jit_opt` | `ep9_baseline`, `ep9_opt` (JIT and AOT emit) |
| Deoptimizer runtime | In the JIT crates | In `ep9_vm`, linked in every build |
| tsrs builds | `tsrs_cli` only | + `tools/ep9-typecheck` (own workspace, copied lock); `sync-tsrs.sh` builds both |
| Binaries | `ep9` (JIT, jitless) | + `ep9c`, `ep9-typecheck`, iOS library (D16); composition table |
| Expectations | per target | per target and mode; 4 new benchmark set files |
| Guards and xtask | 3 guards, 5 xtask checks | + 4 guards, + 6 xtask checks |
| Unchanged | | `sync-lib.sh`, pins, patch flow, oxc pin policy, performance note |
| Decisions 2026-10-20 | | Pin and expectation names (NAMING); `ep9_math` (H36); `fp-check` replaces the FMA lint; licence files and `.gitattributes`; `--sound` by the D17 rule. See [decisions-log §5](../decisions-log.md#5-2026-10-20-decisions-made-by-the-agent-team-under-the-users-instruction) |

## Evidence tags

| Tag | Path |
|---|---|
| [R02] | [../research/02-tsrs-conformance.md](../research/02-tsrs-conformance.md) |
| [R03] | [../research/03-parser-perf-and-features.md](../research/03-parser-perf-and-features.md) |
| [R04] | [../research/04-parser-alternatives.md](../research/04-parser-alternatives.md) |
| [R08] | [../research/08-spec-subsystems.md](../research/08-spec-subsystems.md) |
| [R09] | [../research/09-critic.md](../research/09-critic.md) |
| [R13] | [../research/13-tsrs-type-oracle.md](../research/13-tsrs-type-oracle.md) |
| [R14] | [../research/14-dual-mode-architecture.md](../research/14-dual-mode-architecture.md) |
| [R16] | [../research/16-aot-synthesis.md](../research/16-aot-synthesis.md) |
| [R17] | [../research/17-aot-refutation.md](../research/17-aot-refutation.md) (wins over [R16]) |
| [TSRS] | `third_party/tsrs` at `tsrs.commit` (path:line allowed) |
