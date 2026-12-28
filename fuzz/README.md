# ep9 fuzz targets

17 cargo-fuzz targets (front end, the front end on a small worker, regexp, unit loader, A1, URL, HTTP), in their own
workspace on the nightly of `rust-toolchain.toml` (the root `Cargo.toml` excludes `fuzz`). Plan:
docs/plan/10-quality.md section 4 ("Front end (source -> verified bytecode)": no panics, no aborts,
the bytecode verifier passes); budget 24 CPU-h at M1 (plan v9 V9-D24).

```text
input bytes ──> target (fuzz_targets/*.rs) ──> ep9_frontend compile entry ──> VerifiedUnit
                                                                                │
                      to_bytes ──> CompiledUnit::from_bytes (decode + verify) ──┘ same bytes?
crash = a panic or an abort anywhere (also on the front-end worker thread), an Internal
        BytecodeGen error, or a unit that does not reload
```

| Target | Entry | Input form |
|---|---|---|
| `frontend_compile` | `ep9_frontend::compile` | byte 0: goal (0 sloppy script, 1 strict script, 2 module; mod 3), then the source |
| `function_ctor` | `ep9_frontend::compile_function_ctor` | byte 0: kind (Function, Generator, Async, AsyncGenerator; mod 4), then `params NUL body` (no NUL: all body) |
| `eval_context` | `ep9_frontend::compile_eval` | bytes 0-1: EvalContext bits (see the target's doc), then the eval text |
| `regexp` | `ep9_rx1::parse`, `ep9_frontend::check_early_errors` and `ep9_regexp::Rx0` (RX1 and the front end agree on valid or not; RX1 and RX0 agree on valid or not and the group count; RX0 exec with a poll budget; the RX1 class sets against RX0; see the target's doc) | byte 0: flags (bits 0-7 = d g i m s u v y), then the pattern text |
| `unit_loader` | `ep9_unit::check` (H35 S4 steps 1-4), then on `Load` `ep9_bytecode::decode_unit` and `verify`, `ep9_unit::functions::decode` and `Cx::run_script_with_unit_code` in a new jitless isolate (it never installs unit code; a watchdog ends each run after 250 ms; see the target's doc). ASan runs with `detect_stack_use_after_return=0` (`common.rs`, `vm_asan_options`; route FUZZ-UL-M8P5): the ASan fake stack put a `Local` off the thread stack, so the debug on-stack check of `ep9_vm` failed a correct run. The engine and the check do not change, and the check still fails a `Local` in heap memory; only this target loses ASan's stack-use-after-return reports | a unit container with the zero bytes before its first section cut out; the target puts them back and writes this build's engine build id and the content hash before `check`. The seeds: `EP9_BLESS=1 cargo test -p ep9_unit --test fuzz_seeds` writes them; without `EP9_BLESS` that test fails when a seed would stop at the H35 S4 checks of this build (route MC-w41-8) |
| `frontend_small_stack` | `CompileOptions::fuzz_compile_small_stack` (only in a `cfg(fuzzing)` build) on a small worker, checked against `ep9_frontend::compile` on the full worker (the same unit bytes or error), or RangeError StackLimit (see the target's doc) | byte 0: mode and goal (below 0x80: text mode, the rest is the source; 0x80 and up: form mode; goal mod 3). Form mode: bytes 1-2 (u16 LE) a row of FORMS then the `compile` rows of T-HOLES (not the `timing` rows; mod the row count), bytes 3-4 (low 15 bits) the level count, then a UTF-8 tail. The `form-*` and `hole-*` seeds hold that row index, not the row name: a row added to, removed from or moved in `crates/ep9_frontend/src/forms.rs` or `crates/ep9_frontend/tests/stack_holes.tsv` (also a row that becomes a `timing` row or stops being one) gives each later seed another row, with no error (nothing checks the seed names). After such a change, write the seeds again |
- `dict/js.dict`: a token for every nesting form of `crates/ep9_frontend/src/forms.rs` (G6:
  the 13 M0 forms, the 7 M1 forms, the other recursive productions), then general JavaScript.
- `seeds/<target>/`: small committed seeds: every forms.rs form at 8 levels (sloppy and strict;
  the module form as a module), the PRE-1 forms, and Function / eval context cases.
- `scripts/seed-test262.sh <test262> <corpus root> [max]`: a test262 sample (test/language, below
  4 KiB, at most 1,500 files, front matter cut) in each target's input form.
- `scripts/run.sh`: the only way to run a target here and in CI (below).
- `scripts/record.sh`: writes one `ep9-fuzz/v1` record (below) from a run.sh summary or from a
  Fuzzilli box session.
- `scripts/self-test.sh`: proves run.sh's output rule on a fixture crash, that (with a stub
  `cargo`) a libFuzzer `slow-unit-*` file is not counted as a crash, that a sealed crash file
  holds no input bytes, and the record rules for both tools (with a stub FuzzilliCli for
  `infra/fuzz/run.sh`).
- `crash-recipient.pem`: the public recipient certificate of the sealed crash files (below).

## Rules

- **No input bytes leave the run** (the repo is public; plan v9 rule 14, V9-A17). libFuzzer and
  cargo-fuzz print a crash input as text, hex, Base64 and Debug bytes. `scripts/run.sh` sends all
  fuzzer output to `logs/<target>.log` and prints only the crash count, the SHA-256 of each
  crash file (and of each `slow-unit-*` file, which is listed but does not fail the run) and
  `stat::` numbers. CI uploads no log, no corpus and no plain crash file;
  `fuzz.yml` uploads one `ep9-fuzz/v1` record per target (names, numbers and hashes) and, when
  a crash fails the job, the sealed crash files (below). Crash files (`artifacts/`), corpora
  (`corpus/`) and logs (`logs/`) are git-ignored.

| Place | May go out | Never goes out |
|---|---|---|
| GitHub job log, step summary, artifact | counts, SHA-256, `stat::` numbers, the `ep9-fuzz/v1` record, sealed crash files (`.p7m`, 7 days) | plain crash files, corpus, fuzzer log |
| Cloudflare fuzz box [2026-12-14: now the Azure fuzz VMs ep9-x64 and ep9-arm64 (rows M15-FUZZ-H, M16-FUZZ-H); crash files are sealed on the VM] | everything stays on the box | - |
| Repo | counted records (hashes only, at M1 exit); a regression test only in the fix commit, once the fix is public | raw crash inputs before the fix; Fuzzilli logs |
| PR text, commit message, decisions log, review focus text | hashes and triage group ids | program text of a crash |
- **The Mac builds and replays only** (plan v9 rule 23, V9-A6): `run.sh build` and
  `run.sh <target> replay <dirs>` (`-runs=0`: each input once, no mutation). Mutation runs go to
  the CI `fuzz-smoke` job (60 s per target, every PR) and to `fuzz.yml` (dispatch, the
  orchestrator).
- AddressSanitizer is on (cargo-fuzz default; oxc has unsafe code). The front-end worker stack
  (crates/ep9_frontend/src/stack.rs) is sized from the debug-assertion frame costs, and a
  replay of every forms.rs form at 3,000 to 25,000 levels (up to the caps) passes under ASan.

## Commands

```sh
# from the repo root; cargo-fuzz 0.12.0 (cargo install cargo-fuzz --version 0.12.0 --locked)
bash fuzz/scripts/run.sh build
bash fuzz/scripts/seed-test262.sh third_party/test262 fuzz/corpus
bash fuzz/scripts/run.sh frontend_compile replay fuzz/corpus/frontend_compile fuzz/seeds/frontend_compile
bash fuzz/scripts/self-test.sh
# CI / campaign host only (mutation):
bash fuzz/scripts/run.sh frontend_compile 60 fuzz/corpus/frontend_compile fuzz/seeds/frontend_compile
FUZZ_FORK=4 FUZZ_SUMMARY=s.json bash fuzz/scripts/run.sh eval_context 7200 fuzz/corpus/eval_context fuzz/seeds/eval_context
```

A crash found in CI is reproduced off GitHub (on a fuzz box, never the Mac; plan v10
V10-D26): the same commit, the same seed corpus and the libFuzzer seed that run.sh prints
(`INFO: Seed: <n>`) replay a single-process run; the SHA-256 tells when the same input is
found. Since M8-P2 the input also leaves the job sealed (below), so a one-input replay needs no
re-run. The fix gets a regression test in the crate; the input goes into the repo only once the
fix is public. [2026-12-14: a fuzz box is now an Azure fuzz VM, ep9-x64 or ep9-arm64.]

### Sealed crash files (route FUZZ-CRASH-SEAL; decisions log M6-ORCH-544)

`fuzz.yml` runs the campaign with `FUZZ_SEAL_TO=fuzz/crash-recipient.pem`. After the summary,
`scripts/run.sh` seals each crash file with `openssl cms -encrypt -binary -aes256 -outform DER`
to that certificate (RSA-4096, CN=ep9-fuzz-crash-recipient; no name or e-mail) as
`artifacts/<target>.sealed/<kind>-<sha256>.p7m` (the SHA-256 of the plain file, the record's
crash id); the envelope gets that name by a rename after openssl ends with 0, and only then is the plain file deleted (a file that does not seal stays plain in `artifacts/<target>/`, run.sh prints `seal failed` with its hash, and the run fails). A failed job uploads only those `.p7m` files (artifact
`fuzz-sealed-<target>`, kept 7 days). The output, the log rule, the summary and the record do
not change: hashes only. The private key is not in the repo and not in CI; only the
orchestrator holds it and opens a file off GitHub:

```sh
openssl cms -decrypt -inform DER -in crash-<sha256>.p7m -recip fuzz/crash-recipient.pem \
  -inkey <private key> -out crash-<sha256>
shasum -a 256 crash-<sha256>    # must be the record's crash id
```

The self-test seals a stub crash and checks that the `.p7m` file is CMS enveloped data with
AES-256 and holds no input bytes, that the plain file is gone, that a seal that fails (a recipient file that is not a cert) keeps the plain file out of the sealed dir and fails the run, and that the lines, the summary
and the record equal those of the same run without the seal.

The triage box runs the `infra/fuzz` image (built from a `git archive` of the crash's commit,
so `/src` is that tree): it holds the fuzz nightly of `rust-toolchain.toml` here and
cargo-fuzz 0.12.0. On the box (an orchestrator run, plan v9 rule 17):

```sh
cd /src
bash scripts/sync-test262.sh                                   # the seed corpus source (network)
bash fuzz/scripts/seed-test262.sh third_party/test262 fuzz/corpus
bash fuzz/scripts/run.sh build <target>
# single process, the CI seed, until the crash file's SHA-256 shows up (or the time ends)
bash fuzz/scripts/run.sh <target> <seconds> fuzz/corpus/<target> fuzz/seeds/<target> -- -seed=<n>
```

The crash file stays on the box (`fuzz/artifacts/<target>/`); only its SHA-256 and the triage
notes leave it. Fetch the file to the private scratchpad (never the repo or a public log) only
to debug the fix, then destroy the box. [2026-12-14: the fuzz runs moved from the Cloudflare boxes to the Azure VMs ep9-x64 and ep9-arm64 (rows M15-FUZZ-H, M16-FUZZ-H). Read "box" here as such a VM, and stop the VM after the work.]

## Records (`ep9-fuzz/v1`)

`cargo xtask m1-exit --fuzz <record>...` reads them (M1 exit item 5). One record per
cargo-fuzz target run (`fuzz.yml`) or per Fuzzilli box session (`infra/fuzz/run.sh`), one JSON
line, written by `scripts/record.sh`:

| Field | cargo-fuzz (`fuzz.yml`) | Fuzzilli (`infra/fuzz/run.sh`) |
|---|---|---|
| `schema`, `tool` | `ep9-fuzz/v1`, `cargo-fuzz` | `ep9-fuzz/v1`, `fuzzilli` |
| `campaign` | `gh<run id>-<attempt>-<target>` | `fz-<UTC date>-<box>-<session>` (`FUZZ_BOX`, `FUZZ_SESSION`) |
| `target` | the cargo-fuzz target | `reprl`, or `reprl-jitless` for the jitless ep9 |
| `commit` | the checked-out HEAD | `/opt/ep9/SOURCE` (the image build arg `EP9_SOURCE_COMMIT`), else `unknown` |
| `dirty` | `git status --porcelain --untracked-files=no` before the build or after the run is not empty | the build arg `EP9_SOURCE_DIRTY`; **no field** when unknown |
| `cpu_hours` | the measured run seconds x `-fork` workers / 3600 | the child-seconds / 3600: the sum over the samples (every `FUZZ_CHILD_SAMPLE_S` s, 1..60, default 5) of the REPRL children seen (at most `JOBS`) x the sample interval (at most 2 intervals: a longer gap is cut and prints a WARN line); the start, the samples and the end read one clock (`/proc/uptime` on Linux, not stepped by NTP), so the child-seconds stay at most `seconds` x `JOBS` |
| `counted` | the dispatch input `counted` (default false) | `COUNTED` (default false) |
| `crashes` | `[{id, state: "open"}]`, id = the crash file SHA-256 | id = the SHA-256 of the triage key (`infra/fuzz/triage.sh --ids`) |
| `binary_sha256` | the target binary | the ep9 that ran (`/opt/ep9/bin/ep9` or `ep9-jitless`) |

Extra fields: `seconds`, `workers`, `runner`, `run` (run.sh's summary), for Fuzzilli
`child_seconds`, `children_max` and `children_mean` (`workers` is `JOBS`), and, when a run that
was asked to count ended abnormally (libFuzzer exit not 0 with no crash file, FuzzilliCli exit
not 0, no binary hash, no REPRL child seen), `counted: false` with `uncounted_reason`. m1-exit
counts a record only when it is `counted`, has a campaign id, says `"dirty": false` and is fresh
at HEAD; a counted run is pre-registered by a decisions-log row before it starts (plan v10 rule
41), and a bug-finding run keeps `counted: false`. record.sh refuses (exit 2) any string that is
not a name, a hash or a fixed text, so no input text can reach a record.

## Fuzzilli (REPRL)

Fuzzilli (Google Project Zero's JavaScript fuzzer) drives `ep9 --reprl`
(`crates/ep9_cli/src/reprl.rs`, plan v9 §5.5): the REPRL loop on fds 100-103, a fresh isolate
per script, the `fuzzilli('FUZZILLI_CRASH', n)` / `fuzzilli('FUZZILLI_PRINT', s)` builtin and
the SanitizerCoverage callbacks. The status word is 0 (ok) or 0x100 (JS error); a panic, a
wild store or a trap kills the child by a signal (a crash for Fuzzilli); a full GC heap exits
71 with no status word (a failed run, not a crash).

```text
third_party/fuzzilli.commit + patches/fuzzilli/0001-ep9-profile.patch
   │ scripts/sync-fuzzilli.sh (Swift >= 6.3)                infra/fuzz/build-ep9.sh (stable rustc)
   ▼                                                         ▼
FuzzilliCli --profile=ep9, REPRLRun ──── fds 100-103 ───▶ target/sancov/<triple>/release/ep9 --reprl
                                                           (--jitless: target/sancov-jitless/...)
```

Two builds of the child, both with SanitizerCoverage (plan v10 §3.6, MC-w15-13): the default
one (`jit` feature; image `/opt/ep9/bin/ep9`, record target `reprl`) and the jitless one
(`build-ep9.sh --jitless` = `-p ep9_cli --no-default-features`; image
`/opt/ep9/bin/ep9-jitless`, record target `reprl-jitless`). `infra/fuzz/run.sh` names the
target from line 2 of `ep9 --version`. The child's host functions are `print`, `fuzzilli` and
`gc(kind)`: `gc('minor')` is a minor GC (`Cx::collect_garbage_minor`; with the S1 heap only the
young cells), `gc()` and `gc('major')` a full GC, and any other argument a full GC too (ep9 does
not convert it). The ep9 profile calls all three forms.

```sh
# Mac: build and check only (no fuzz run, plan v9 rule 23)
bash scripts/sync-fuzzilli.sh                # prints the FuzzilliCli and REPRLRun paths
bash infra/fuzz/build-ep9.sh                 # prints the ep9 path
bash infra/fuzz/build-ep9.sh --jitless        # the jitless ep9
printf '42\nthrow 1\n' | <REPRLRun> <ep9> --reprl     # REPRLRun's own tests, then status 0 and 256
cargo test --locked -p ep9_cli reprl         # the fake-parent test (200 scripts, crashes, OOM,
                                             # gc kinds under each preset, the settings)
# infra/fuzz image only (Cloudflare, the orchestrator; never the Mac). [2026-12-14: the venue is now the Azure VMs ep9-x64 and ep9-arm64; rows M15-FUZZ-H, M16-FUZZ-H] Build the image with the
# EP9_SOURCE_COMMIT and EP9_SOURCE_DIRTY build args (infra/fuzz/Dockerfile header):
FUZZ_BOX=b1 FUZZ_SESSION=s1 infra/fuzz/run.sh 10 /work/fuzz-out   # exit 0: Fuzzilli exit 0,
                                             # coverage grew; hashes only; /work/fuzz-out/record.json
EP9="$EP9_JITLESS" FUZZ_BOX=b1 FUZZ_SESSION=s2 infra/fuzz/run.sh 10 /work/fuzz-out-jitless
infra/fuzz/triage.sh /work/fuzz-out/storage/crashes        # groups, each with its id
```

Settings of the child (environment): `EP9_REPRL_HEAP_MB` (512), `EP9_REPRL_STACK_MB` (64),
`EP9_REPRL_GC_STRESS` (0), `EP9_REPRL_PRESET` (`jit` or `jitless`; default the build's own;
`jit` in the jitless build is a usage error, exit 2); the ep9 profile forwards each one that
FuzzilliCli's environment sets (the child gets only the profile's environment).
`EP9_REPRL_GENERATIONAL` (1: S1, the generational heap, so `gc('minor')` is a minor GC; 0: S0)
defaults to 1; the profile does not forward it, so a Fuzzilli run is S1.
`EP9_REPRL_LAZY_EVAL` (`off`, `on`, `force`: `ep9 --lazy-eval`, default the engine's own; the
profile forwards it): the child checks each lazy unit against the eager unit of the same text
and aborts on a difference (A1 EVAL-LAZY). The record of a
Fuzzilli session (`infra/fuzz/run.sh`) names the effective preset as `preset`: the
`EP9_REPRL_PRESET` setting, else the build's own; a setting the child would refuse stops
`run.sh` with exit 2. Fuzz hooks of
later features (fuse pop, tier-up, deopt) go in the per-isolate seat of `ep9_vm`'s
`ExecOptions`, never in a static (MODES-CHECK-w16 O7, V10-D27). A mutation run is an orchestrator run on Cloudflare `infra/fuzz` (at
most 4 boxes), asked for by a request file (plan v9 rule 17, V9-A6, V9-D24). [2026-12-14: since month 15 a mutation run is an orchestrator job on the Azure VMs ep9-x64 and ep9-arm64, with its decisions-log row first (rows M15-FUZZ-H, M16-PLAN-D17); crash files are sealed on the VM.] Crash files and the
Fuzzilli log hold program text: they stay on the box or in the scratchpad, never in the repo
or a public log (rule 14).

### Fuzzilli on GitHub (`fuzz.yml`, `tool: fuzzilli`)

One dispatch runs a campaign on up to 100 machines (4 cores each, at most 5.5 hours). The builds are
made once for each system. No job needs a secret.

```text
 plan ─▶ build ep9, Fuzzilli ─▶ shard 01: self-test with a planted crash ─▶ campaign ─▶ seal ─┐
         (each system once)     shard 02: ...                                                 ├─▶ summary
                                shard ..: ...                                                 ┘   PASS / CRASH / FAIL
```

```sh
gh workflow run fuzz.yml --ref <branch or tag> -f tool=fuzzilli -f seconds=19800 \
  -f shards="linux-x64=10 linux-arm64=6" -f modes="t0-gc" -f need="linux-x64=192 linux-arm64=96"
bash infra/fuzz/shard.sh modes         # the modes; the table at the top of that file says what each one runs
```

- **Modes.** The shards of a system take the modes in turn. All run the coverage build with debug
  assertions and overflow checks: T0 as the month-end runs have it (`t0-gc`: GC stress 16), T0 as
  `ep9 <file>` runs it (`t0`), lazy files and lazy eval (`lazy`), sampled T1 (`t1`), and T1 from the
  first call, with GC stress and with the other call form (`t1-force`, `t1-force-gc`, `t1-nested`).
  `t1` runs a build of its own, with the feature `tier-stress` (`build-ep9.sh --tier-stress`), which the
  plan asks for only with this mode: most random programs end before a normal build takes a sample.
  The RegExp code generator is on in every `t1` mode.
- **Settings of the child** that the modes use, forwarded by the profile as those above:
  `EP9_REPRL_TIER` (`interpreter`, `baseline`, `force`: as `--tier` and `--force-tier`; not set: T0
  with all feedback), `EP9_REPRL_DISPATCH` (`match`, `sibling`; T1 has form T only with `sibling`) and
  `EP9_REPRL_LAZY_FILES` (`off`, `on`, `force`: as `--lazy-files`; each lazy unit is checked against
  the eager one).
- **Seeds.** Fuzzilli has no seed: it asks the kernel for each random number. So no two shards do
  the same work, and nothing has to be set. A run cannot be repeated; a crash can, from its file.
- **No corpus from an earlier run.** A corpus is program text and may hold a crash, so it never
  leaves a machine. Each shard makes its own again.
- **What a program can reach.** The language, `print`, `gc` and `fuzzilli`: no file, no module of
  node, no process, no worker, no network (the test `a_script_sees_only_the_language`).
- **The record.** Each shard has one, campaign `fz-<date>-gh-<system>-<shard>-<run>-<attempt>`, with
  the hours of the children that were seen. A shard that is cut counts what ran; a machine that is
  lost counts 0. The artifact `fuzzilli-records` holds them all, for `cargo xtask m3-exit` (one `--fuzz`
  for each file: `$(printf -- '--fuzz %s ' records/*.json)`).
- **The result.** The end of the summary reads `verdict=PASS`, `CRASH` or `FAIL` (the table in
  `infra/fuzz/summary.sh`). PASS means that every shard is explained. A shard whose machine went away is
  lost: with enough hours in the others (`need`) that is no fault, and the summary names it, with a link to
  its job. A shard that failed and whose files did not come out gives FAIL.
- **The hours** count children that exist, not children that work. A shard whose children hang shows it in the
  last table of the summary: few programs per second, many timeouts.
- **A find in the self-test.** The self-test of a shard takes one minute, and a crash in it that nobody
  planted is a find: the shard ends there, and its sealed artifact has the file.
- **Timeouts.** A program that reaches the time limit (300 to 1500 ms) is a number in the summary,
  not a file: most of them are endless loops of their own. The summary names each shard with more than 6%.
- **A crash in time.** The child asks Linux for no core dump, and its backtrace gets 200 ms: a slower
  crash would reach the time limit and count as a timeout. So a crash on a very busy machine can have
  no frames, and then it has an id of its own beside the one with frames.
- **The last 30 seconds.** Fuzzilli makes a crash program smaller before it writes the file. A crash that is
  not ready when the time of the shard is over has no file. That is under 0.2% of a shard of 5.5 hours, but in
  runs of 2 minutes it was 6 of 33: a short run with no crash file shows little.
- Do not start a shard again with "re-run": dispatch a new campaign. An artifact name is taken once
  in a run, so the files of the first try stay.

**A sealed crash.** The artifacts `fuzzilli-sealed-<system>-<shard>` (kept 7 days) hold
`program-<sha256>.p7m` (a crash program), `double-<sha256>.p7m` (one with no new coverage) and
`triage-<sha256>.p7m` (the text of `infra/fuzz/triage.sh`: panic text, frames, file names). The
summary names the mode. The holder of the private key opens a file and runs it again, off GitHub:

```sh
gh run download <run id> -n fuzzilli-sealed-linux-x64-07 -D sealed
openssl cms -decrypt -inform DER -in sealed/program-<sha256>.p7m -recip fuzz/crash-recipient.pem \
  -inkey <private key> -out crash.js
shasum -a 256 crash.js                 # must be the hash in the name
bash scripts/sync-fuzzilli.sh          # prints the REPRLRun path (needs Swift >= 6.3)
bash infra/fuzz/build-ep9.sh           # prints the ep9 path (mode t1: build-ep9.sh --tier-stress)
printf ':load %s\n' "$PWD/crash.js" | <REPRLRun> /usr/bin/env RUST_BACKTRACE=1 \
  $(bash infra/fuzz/shard.sh env t1-force) <ep9> --reprl      # the mode of the shard
```

REPRLRun gives the child no environment, so `/usr/bin/env` sets it. A crash ends the child by a
signal and prints the panic. Without Swift, `ep9 crash.js` with the flags of the mode often does it
too (`--force-tier=baseline --dispatch=sibling`, `--gc-stress=16`, `--lazy-files=force`), with
`globalThis.fuzzilli = () => {};` as a first line.

The aarch64 Linux build (route FUZZ-AARCH64-LINK): GNU ld, the cc default there, does not link
the sancov ep9 ("hidden symbol ... isn't defined": with the sancov pass and thin local LTO, some
hidden references to dead local copies stay in sections that `--gc-sections` drops, and GNU ld
checks them too). So on an aarch64 Linux host `build-ep9.sh` adds
`-Clink-arg=-fuse-ld=lld -Clink-arg=-B<sysroot>/lib/rustlib/aarch64-unknown-linux-gnu/bin/gcc-ld/`
to RUSTFLAGS (`<sysroot>` = `rustc --print sysroot`): the same rust-lld that x86_64 Linux uses
by default. It stops with exit 2 when the toolchain has no `gcc-ld/ld.lld`. The x86_64 build
and a cross build keep their flags as they are.

## A1 targets (month-end fuzz only)

The A1 code cache entry reader and bytecode unit opener (docs/plan/notes/a1-design.md section 6), and
the readers of the startup snapshot.
They run only in the month-end fuzz: not in `FUZZ_SMOKE` (CI `fuzz-smoke` builds them, as it
builds every target, but runs none of them) and not in the `fuzz.yml` default list. They have no
seeds yet. None enables the `aot` feature of ep9_unit.

| Target | Entry | Input form |
|---|---|---|
| `cache_entry` | `ep9_unit::cache::read_entry` (A1 code cache steps 1-7, no file I/O); on `Ok` the unit fits the key and the text, and a store of it reads back to an equal unit (see the target's doc) | byte 0: mode (bits 0-1 kind, bit 2 strict, bit 3 the TypeScript bit, bit 7 fix-up form), bytes 1-2: text length (u16 LE), the text, then the entry (raw form) or the CompiledUnit bytes (fix-up form: the target writes the build id, the unit content hash and the envelope) |
| `bunit_open` | `ep9_unit::bunit::open` against `ep9_unit::check` on `HostInfo::current()` (the outcome table of the target's doc) | byte 0: mode (bit 0 fix-up form: the target writes this host's build id into the header and into the bytecode section's unit, the unit content hash and the container content hash), then the container |
| `snapshot_blob` | `ep9_unit::snapshot::validate` and `Embedded::open`, the two readers of the startup snapshot, against the snapshot of this build | byte 0: mode (bit 0 edit form, bit 1 the header hash again, bit 2 the sum again), then the bytes of an embedded blob, or edits of the good one (5 bytes each: place, xor) |

## URL targets (seed replay only)

The URL parser `crates/ep9_url`, the ada-url port (docs/research/38-ada-url-port.md section 9.5,
phases U1c, U2, U3, U5a, U5b and U6b). Each but `url_simd` (ep9's own rule) mirrors a file of ada-url's
`fuzz/` at v4.1.1 in its own code (no ada code is copied). `fuzz-smoke` builds them and replays
their seeds (`FUZZ_REPLAY` of ci.yml: `-runs=0`, no mutation); they are not in `FUZZ_SMOKE` and not
in the `fuzz.yml` matrix. `url_parse`, `url_idna` and `url_setters` join `FUZZ_SMOKE` only after a
first clean mutation run, an uncounted VM run of the orchestrator (route URL-FUZZ-FIRST; R38 section
9.5 rules 2 to 4); `url_transcode`, `url_can_parse`, `url_fast_paths`, `url_simd` and `url_pattern` are
month-end only. `run.sh` gives every `url_*` target `dict/url.dict` (own entries, from the code point sets of
the URL Standard, and the step starts of `url_setters`). Their seeds in `seeds/<target>/` are own
inputs, not WPT copies. The crate test `tests/support/mutation.rs` runs the checks of `url_parse` on
200,000 seeded inputs and those of `url_setters` on 100,000 seeded setter chains;
`tests/support/fast_paths.rs` runs the compares of `url_fast_paths` and `url_can_parse` on the L1
data, 200,000 seeded inputs and ada's simple-absolute fuzzers; the SIMD twin tests (parts 1 and 2 in
`src/simd/mod.rs`, part 3 in `tests/support/simd_twin.rs`) run the compare of `url_simd`; the U6b
goldens (`tests/support/pattern_compile.rs`) run `exec` and `test` of `url_pattern` with a provider
that runs no regex, against ada. The 2 U5a
targets call 4 hidden `Options` methods that only a `cargo fuzz build` has (`cfg(fuzzing)`): the
general parser and the general `can_parse` with no fast path, and each fast path alone; `url_simd`
calls the hidden `ep9_url::simd::fuzz_twin` (the same build only). [2026-12-14: the first mutation run of `url_parse`, `url_idna` and `url_setters` was clean (row URL-FUZZ-FIRST-READ: 3 of 3 targets, 0 crashes), so they may join `FUZZ_SMOKE`. Until a PR adds them (and reads the job time again), CI replays their seeds only.]

| Target | Entry | Input form |
|---|---|---|
| `url_parse` | `ep9_url::parse_with` and `can_parse_with`, the mirror of ada's `parse.cc` (its parse part) and of the parse part of `max_length.cc`: the input alone, against the base, against a fixed base, and (bit 2) the base text again against that result. Each parse: `can_parse_with` equals the parses succeeding. Each URL: an ASCII href (I-1), `validate()` (I-2), the href fits the limit, the getters rebuild the href, the href parses again to itself (see the target's doc) | byte 0: flags (bit 0: the rest is `input NUL base`; bit 1: bytes 1-2 are the length limit, u16 LE; bit 2: the chain), then the text |
| `url_transcode` | `ep9_url::transcode::latin1_to_utf8` against a char loop and `utf16_to_utf8_lossy` against `String::from_utf16_lossy` (the part of ada's `unicode.cc` the port has in its own form); each appends, and grows no buffer that has room; the output then goes through `ep9_url::parse` | the bytes, read as Latin-1 and as UTF-16 LE units (an odd last byte is not read) |
| `url_idna` | `ep9_url::idna::to_ascii` and `to_unicode`, the mirror of ada's `idna.cc` on the port's public IDNA API: an ASCII result that is a fixed point of `to_ascii`; for a non-ASCII input, each `xn--` label of the result decodes, and `to_ascii(to_unicode(x))` = x for each such label and for the result when the decode fits the 16,384-byte input bound (a decode can be longer: seed `map-expands-past-bound`); `to_unicode` twice = once; the URL form `https://` + input + `/x`: an ASCII href, `validate()` (see the target's doc) | the bytes, the domain (to `to_unicode` as UTF-8, or their lossy UTF-8 form) |
| `url_setters` | the setters of `ep9_url::Url` on one URL, the mirror of the setter parts of ada's `parse.cc` and `max_length.cc` and of `length_fuzz` in `tests/basic_fuzzer.cpp`: a chain of the 10 setters, the 3 clear methods, `href_from_file_with` and `origin`, or ada's fixed order of 9 setters, with an optional length limit. Each step: a setter that gives false leaves the URL equal to its clone (rule P-2), `set_href` equals `can_parse_with` and, when true, gives the URL of `parse_with`, a clear method clears its part, and on a `file:` URL a host setter leaves no host `localhost` and `set_pathname` no first drive letter with `\|`. Each URL: an ASCII href (I-1), `validate()` (I-2), the href fits the limit, the getters rebuild the href, the href parses again to the same URL (see the target's doc for the 2 classes it does not compare); the origin and an `href_from_file` result parse again to themselves | byte 0: flags (bits 0-3: a fixed start URL, or 15: the first piece is its text; bit 4: bytes 1-2 are the length limit, u16 LE; bit 5: ada's fixed order), then pieces cut at NUL: each step is an op byte (mod 15; bit 7: a 0x01 byte of the value is a NUL) and its value |
| `url_can_parse` | `ep9_url::can_parse_with` and its 2 fast fronts, the mirror of ada's `can_parse.cc`: each front that decides equals the general `can_parse` with no base (the validation-only parse) and `parse`; `can_parse_with` of the source, and of the source against the base, equals the general `can_parse` and the parses (the base first), with the default limit and the given one; the empty string; `can_parse` of an href is true and the href parses again to itself | byte 0: flags (bit 0: bytes 1-2 are the length limit, u16 LE), then `source NUL base` (no NUL: no base) |
| `url_fast_paths` | the simple absolute and relative fast paths of `ep9_url` (`src/fast.rs`), the mirror of ada's `simple_absolute.cc`: a candidate from ada's lists, the raw bytes after `http://` or `https://`, ada's 22 anchors; `parse_with` equals the general parser (both fail, or the same URL), a fast path alone (no gate) gives a valid ASCII URL equal to the general one or declines; each URL parses again to itself and `set_href` of its href keeps it | bytes 0-4: the list index of the scheme, host, path, query and fragment; byte 5: flags (bit 0: an insert of a length byte mod 25, a position byte and the bytes; bit 1: a position byte and a byte to set; bit 2: also against 3 fixed bases, and the raw input with no prefix against them: the relative fast path); the rest: the raw input (at most 512 bytes) |
| `url_simd` | the SIMD bodies of `ep9_url` (`src/simd/`, phase U5b; ep9's own rule): every body of the 4 tables (url-tabs, url-delim, url-scan, url-pct) that the CPU and the build can run, each function against its scalar twin: the index, the flags or the bytes, exactly (the compare of the crate's twin tests) | bytes 0-1: the start (u16 LE, mod the length of the rest + 1); the rest: the bytes to scan (at most 8,192) |
| `url_pattern` | `ep9_url::pattern` (phase U6b): `UrlPattern::new`, `exec`, `test`, `test_components` and `match`, the mirror of ada's `url_pattern.cc` with a regex provider that runs no regex (a hash of the source and the input decides a match): 2 pattern strings (one from the input) alone, with a base and with the options; 4 inits (one member with a base, all members, a baseURL member, a subset); for each pattern the getters, and `exec` and `test` on a test input (alone, with a base, as an init pathname), which must agree; each regex source and component input is ASCII | byte 0: flags (bit 0: ignore case; bits 1-3: the member of the one-member init), byte 1: the subset mask, then 26 pieces cut at NUL, each byte mod 128 (see the target's doc) |

## HTTP target (seed replay only)

The HTTP/1.1 request parser `crates/ep9_http` (R40 W4-3, section 3.2; ep9's own target, no fuzz code
of llhttp or node is copied). `fuzz-smoke` builds `http_feed` and replays its seeds (`FUZZ_REPLAY`
of ci.yml: `-runs=0`, no mutation); it joins `FUZZ_SMOKE` only after a first clean mutation run, an
uncounted VM run of the orchestrator (route HTTP-FUZZ-FIRST). `run.sh` gives every `http_*` target
`dict/http.dict` (own entries: methods, versions, line ends, the framing fields, chunk lines). Its
seeds in `seeds/http_feed/` come from the vector files of the crate
(`crates/ep9_http/data/make-seeds.py`: the flags of the case options (bit 0 for the tiny limits, bit 1 for `host=off`), no cut, then the first 4,094 bytes of the input of one case, so a seed fits `-max_len`; `--check`
compares the committed blobs); `.gitattributes` keeps them binary, so their CR LF bytes stay. The
checks are in `crates/ep9_http/tests/support/audit.rs`, which the target takes with `#[path]`; the
crate test `tests/mutation.rs` runs them on 200,000 seeded inputs (20,000 in debug).

| Target | Entry | Input form |
|---|---|---|
| `http_feed` | `ep9_http::Conn` (`feed`, `next`, `release`) on the whole input and again in cuts, where the first `Busy` of a piece waits for the next piece: the 2 transcripts are equal; each accepted head passes a plain rescan (rules F1 to F12 and F18 to F21); each body equals a strict plain reading of the input (rules F1 and F13 to F17 in chunk lines and trailers); a `Reject` is 400, 413, 431 or 505 and sticky, a `Close` is sticky; at most 2 x (data length) + 16 events | byte 0: flags (bit 0: tiny limits, head 256, headers 8, body 512; bit 1: the Host rule off); byte 1: k (k mod 9 cuts); k cut offsets (u16 LE, each mod the data length + 1); then the data |
