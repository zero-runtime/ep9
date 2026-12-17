# R42: the hono note: what one hono request costs in T0, why, and the first 3 levers

Date 2026-12-17. Base ep9 at c21723ae. Lane HONO-HOT (risk MR-2 of [R40](40-mvp-plan.md)). Nothing here is a registered read, except the B0 read that section 5 cites by name. The prototypes are scratch patches: never merge them.

**Every number in this note is provisional (no gate host).** Each table says how its numbers were made and names the run.

**Marks.** M = measured, or read in the named file or line. D = derived; the text or [`derive.py`](artifacts/hono-hot/scripts/derive.py) says how. G = guess.

**Words (once).**
- HR1 to HR5 = the 5 hono 5.0.3 routes of `tools/bench/http/cases.mjs`: text, JSON, param + query, JSON body, 5 middlewares.
- kIr = 1,000 instructions per request, user code only, by `valgrind --tool=cachegrind`: (a run of 2,400 requests - a run of 400) / 2,000. All on Linux arm64 (Neoverse-N2, the shared boxes of the VM queue).
- "server path" = the whole `serve-ep9.mjs` process, with real sockets and 8 kept connections. "B0 loop" = `app.fetch(new Request(..))` in one process plus a read of all headers.
- The start point = c21723ae + the serve branch (506bd084) + E8 (20bd3734) + B1 (1112ccd9), run hhr-s3. None of the 3 was merged on 2026-12-17.
- L1 to L7 = the levers of this note. "all levers" = L1, L2, L3, L5, L6, L7 together.
- [AF] = [artifacts/hono-hot/](artifacts/hono-hot/README.md): the numbers of each run, the patches, the scripts.

---

## 0. The answer in one screen

```text
 (all provisional)                            HR1     HR2     HR3     HR4     HR5
 server path, kIr, start point (M)            53.5   127.5   117.8   196.1   645.6
   L1 header text in Rust (M)                  0     -37%     -9%    -24%    -15%
   L2 fast path for finally (M)                0       0       0      -1%     -9%
   L3 global object stays fast (M)           -11%     -5%     -6%     -3%     -3%
   L1 + L2 + L3 in one build (M)             -11%    -42%    -15%    -28%    -26%

 req/s, ep9 as a multiple of node 24 (JIT), 1 core, 100 connections
 arm64, start point (M, 9 rounds)             2.70    1.64    1.75    1.63    1.26
 arm64, + L1 + L2 + L3 (M, 6 rounds)          2.98    2.20    1.94    1.97    1.54
 x64, + L1 + L2 + L3, NOT measured, 2 sums (D)
   if JS time and server time just add up     1.09    0.96    0.90    0.88    0.67
   if x64 loses as much as arm64 does         0.82    0.62    0.53    0.47    0.41
```

1. **arm64: ahead of node on all 5 routes with the serve branch alone** (HR5 by only 1.14), and more so with the 3 levers. This is scratch data, not the read that the goal needs.
2. **x64: no route is shown to be ahead.** ep9's server never ran there. The 2 rows are sums, not measurements. The truth can be in between, so one x64 run comes before any more tuning.
3. **Build first, in parallel: L1, L2, L3.** No lane has them. About 0.8 lane days (G). Together they take 11% to 42% off a request. The prototypes give node's output on all check scripts.
4. **The largest cost that no lever touches is not JS.** In the server one user instruction takes 1.4 to 1.8 times the cycles that it takes in the process, and the kernel takes 8 to 22 us per request (arm64, M). Likely cause: the CPU waits for code (D, section 4).
5. **HR5 needs more than levers.** `secureHeaders()` alone is 184 kIr, and ep9 is level with `node --jitless` there (227 kIr each for the step in the B0 loop, run hhr-t1). It needs T1, or the header work has to move out of JS.

```text
 L1 header text ----+
 L2 finally --------+--> one x64 run against node, with full warm-up --> HR1-HR3 behind:  the server's own cost (4)
 L3 global object --+        (decides; nothing here is measured on x64)  HR3, HR4 behind: L4-L6, T1
                                                                         HR5 behind:      T1, or 2 header jobs (3.5)
```

## 1. Method, and how far to trust it

| Question | Method | Test of the method |
|---|---|---|
| Cost of a part | A ladder: the B0 loop with one more piece of hono at each step. A part = one step minus the step before | The steps add up to the whole B0 call within 0.1% to 1.1% (M, runs hhr-t1, hhr-t2) |
| Cost in the server | The whole server under cachegrind, with a client on real sockets | The same tree built and run twice: at most 0.4% apart (M, hhc-pf2 against hhr-s3). 2 different trees can differ by up to 3% on HR5 with no real cause |
| Gain of a lever | A patch on the same tree, the server path again | The order of the levers was turned round (runs hhr-q1 to hhr-q3). L1, L2, L3, L5 do not overlap |
| Cause | Counters in a probe build, callgrind by function, small scripts, then the patch as the proof | Each lever has its own proof in section 3 |
| req/s and CPU time | `oha`, server on 1 core, 10 s warm-up + 5 s, rounds in pairs with node | Noisy: the highest pair can be 43% over the lowest. Medians of 3, 6 or 9 pairs |

Instructions do not see waits. Section 4 shows that this matters in the server.

## 2. Where a request goes

### 2.1 The server path

Provisional, M, kIr. Runs hhr-s1 and hhr-q5 (serve alone), hhr-s3 and hhn-lad1 (start point), hhc-co1 and hhn-lad1 (all levers), hhr-n1 (the same JS on `node --jitless`). The server row is a rest (D): the whole server minus the ladder, without the `await` loop of the bench, which the server does not run.

| Route | Part | serve alone | start point | share | all levers | node --jitless | What it is |
|---|---|---|---|---|---|---|---|
| HR1 | Request | 4.0 | 3.5 | 7% | 3.2 | 4.6 | |
| | route | 7.2 | 7.1 | 13% | 6.5 | 3.3 | hono walks the URL char by char |
| | `new Context` | 12.0 | 7.8 | 15% | 7.9 | 4.2 | 12 private fields |
| | `c.text` + Response | 16.5 | 15.7 | 29% | 11.7 | 13.8 | global reads that miss |
| | rest of the app | 3.4 | 2.8 | 5% | 4.4 | 3.3 | |
| | **server + bridge to JS** | 16.3 | **16.6** | **31%** | **14.2** | - | section 4.2 |
| HR2 | Request, route, Context | 25.2 | 20.3 | 16% | 19.5 | 25.0 | |
| | **`c.json` + Response** | **92.8** | **87.2** | **68%** | **35.1** | 39.3 | a JS loop over each char of each header (L1) |
| | rest of the app | 3.2 | 3.5 | 3% | 4.5 | 5.6 | |
| | server + bridge | 12.6 | 16.4 | 13% | 14.3 | - | |
| HR3 | Request | 4.0 | 3.6 | 3% | 3.1 | 3.8 | |
| | route | 15.9 | 15.6 | 13% | 14.8 | 16.9 | the route RegExp |
| | `new Context` | 12.0 | 7.9 | 7% | 8.0 | 3.6 | |
| | **param, query, header, text** | **75.6** | **69.3** | **59%** | **54.3** | 55.1 | spread over many operations, no single cause |
| | rest of the app | 3.1 | 2.8 | 2% | 4.2 | 5.2 | |
| | server + bridge | 18.2 | 18.5 | 16% | 15.7 | - | |
| HR4 | Request, route, Context | 25.4 | 20.5 | 10% | 19.5 | 16.8 | |
| | `await c.req.json()` | 47.5 | 44.0 | 22% | 41.0 | 36.1 | a chain of promises in hono |
| | **`c.json` + Response** | **88.1** | **86.9** | **44%** | **35.1** | 43.4 | as HR2 |
| | rest of the app | 10.8 | 10.7 | 5% | 11.6 | 10.0 | |
| | server + bridge | 35.6 | 34.0 | 17% | 31.7 | - | request headers to JS, the body, GC |
| HR5 | Request, route, Context | 34.5 | 29.6 | 5% | 28.4 | 18.4 | |
| | `c.json`, no middleware | 102.5 | 98.3 | 15% | 46.0 | 55.2 | as HR2 |
| | **5 empty middleware levels** | **181.3** | **158.3** | **25%** | **107.2** | 56.6 | `.finally()` in hono `compose.js:20` (L2) |
| | `c.set` | 4.1 | 4.0 | 1% | 4.1 | 1.6 | |
| | `cors()` | - | 51.8 | 8% | 71.4 | - | its `set`s; `set res` copies the Response (`context.js:64`) |
| | **`secureHeaders()`** | - | **184.4** | **29%** | **112.9** | - | 11 `headers.set`, no copy |
| | `c.header` after `next()` | - | 64.5 | 10% | 36.9 | - | makes a new Response each time (`context.js:89`) |
| | the 3 middlewares together | 322.5 | 300.6 | 47% | 221.2 | 344.6 | |
| | rest of the app | 8.7 | 10.2 | 2% | 4.6 | 5.1 | |
| | server + bridge | 49.9 | 44.4 | 7% | 39.3 | - | |

- The 3 middleware rows cannot move one by one. With `cors()` the headers of `c.json` go through `Headers.set` and not through the char loop, so about 40 kIr move between the rows (M, callgrind run hhr-c6: the functions of the loop go to 0). Their sum is right.
- With all levers, every bold JS row but one is level with the same JS on `node --jitless` or below it. The one is the 5 middleware levels. ep9's interpreter is then not the odd one out. The JS is long.

### 2.2 The B0 loop (native classes)

Provisional, M, kIr, run hhr-t1, c21723ae with no lane merged. "a / b" = ep9 / the same `fetch.js` and hono on `node --jitless`. The last row is run hhr-t2. All steps: [AF] `derived/ladder-b0.tsv`.

| Part | HR1 | HR2 | HR3 | HR4 | HR5 | Main cause |
|---|---|---|---|---|---|---|
| `new Request` | 40.6 / 16.6 | 40.8 / 20.5 | 41.4 / 19.9 | 108.6 / 50.6 | 41.2 / 20.2 | 36 global reads of `undefined` (L3); HR4: the char loop (L1) |
| route | 7.2 / 7.4 | 9.1 / 2.8 | 15.9 / 9.9 | 9.2 / 7.7 | 18.4 / 10.3 | |
| `new Context` | 12.0 / 6.6 | 12.2 / 8.5 | 12.0 / 6.2 | 12.0 / 7.7 | 12.1 / 7.3 | private names (E8, L4) |
| `c.req.json` | - | - | - | 41.2 / 22.2 | - | promises |
| handler + Response | 18.4 / 10.8 | 96.0 / 44.1 | 77.6 / 62.2 | 90.4 / 44.6 | 104.6 / 50.0 | the char loop (L1) |
| 5 middleware levels | - | - | - | - | 181.8 / 58.0 | `finally` (L2) |
| middleware work | - | - | - | - | 333.1 / 346.6 | header copies in JS |
| read the headers | 21.5 / 14.8 | 18.0 / 13.7 | 27.6 / 16.1 | 21.2 / 12.5 | 177.4 / 133.9 | iterator results (L5) |
| async loop, rest | 20.5 / 5.6 | 20.6 / 5.7 | 19.5 / 7.0 | 29.1 / 8.0 | 28.1 / 9.8 | promise jobs (B1, B2) |
| **sum** | **120.2** / 61.7 | **196.7** / 95.3 | **194.1** / 121.2 | **311.7** / 153.4 | **896.6** / 636.1 | |
| `b0.mjs`, the whole call | 120.5 | 196.5 | 194.6 | 312.3 | 886.6 | the test of the ladder: 0.1% to 1.1% off |
| node's own classes, `--jitless` | 282.6 | 327.9 | 400.8 | 513.5 | 1,364.4 | |

**Do not rank by this loop.** The whole server process costs 20% to 49% less than this loop on the same build (D, hhr-s1), because it makes no `new Request` from a string and an init object and reads no header in JS. L3 is worth 23% of HR1 here and 11% on the server path.

**The gap of the registered B0 read.** On the kit's JS classes ep9 needs 2.78 (x64) and 2.36 (arm64) times the time of `node --jitless` (geomean; the time rows below are from that read: c21723ae, 31 rounds in pairs, HTTP-B0-PREREG-3). On arm64 it runs 2.03 to 2.31 times the instructions (M, runs hhe-cg1, hhe-un1). So on arm64 the gap is mostly more work, not waits. On x64 about 1.2 times more is left that no run of this note explains.

| Provisional | HR1 | HR2 | HR3 | HR4 | HR5 |
|---|---|---|---|---|---|
| time, x64, ep9 / `node --jitless` | 2.81 | 2.82 | 2.70 | 2.72 | 2.92 |
| time, arm64 | 2.27 | 2.47 | 2.26 | 2.30 | 2.50 |
| instructions, arm64 | 2.21 | 2.31 | 2.03 | 2.19 | 2.28 |

## 3. The causes and the levers

Provisional, M unless marked. Gain = change of the server path, each lever alone on the start point. The kIr are in [AF] `derived/gains-srv.tsv`. "Days" = lane days with reviews, G.

| # | Lever | HR1 | HR2 | HR3 | HR4 | HR5 | Run | Days |
|---|---|---|---|---|---|---|---|---|
| **L1** | Header text in Rust | 0 | **-37.3%** | -8.7% | **-24.0%** | **-15.4%** | hhc-co1 | 0.2 |
| **L2** | `finally` fast path | 0 | 0 | 0 | -0.6% | **-8.9%** | hhc-fo1 | 0.3 |
| **L3** | Global object stays fast; `undefined` is a constant | **-11.0%** | -5.0% | -6.5% | -3.0% | -3.0% | hhr-g3 | 0.3 |
| | **L1 + L2 + L3** | **-10.7%** | **-42.1%** | **-15.1%** | **-27.8%** | **-25.6%** | hhn-ir1 | 0.8 |
| L5 | Iterator results from a kept shape | 0 | 0 | 0 | 0 | -3.8% | hhr-i3 | 0.2 |
| L6 | `===` of texts with other lengths, array literal store, header name table | 0 | -0.7% | -1.1% | -0.6% | -4.0% (-0.5% after L1) | hhr-i3, hhr-q3 | 0.2 |
| L4 | Private names in the fast handler, form S-F | -2.1% | -1.1% | -2.9% | -1.3% | -1.7% | hhc-pf1 | 0.5 |
| | L4, upper limit: the names made public | -7.5% | -3.5% | -6.5% | -3.0% | -4.3% | hhr-d6 | |
| L7 | `call` through a bound `call` | 0 | -13.7%, 0 after L1 | 0 | -9.8%, 0 after L1 | 0 | hhr-k4, hhr-q2 | skip |
| | **all levers** | -10.6% | -42.4% | -15.0% | -29.2% | -30.2% | hhc-co1 | |

L5, L6 and L7 add 0 to 1.4 points on HR1 to HR4 and 4.6 points on HR5 to the first 3. On arm64 req/s they add nothing that the noise lets me see (section 5).

**The other lanes** (server path):

| Lane | Gain | Basis |
|---|---|---|
| E8 + B1 (both planned) | -10.1 / -4.7 / -8.6 / -5.4 / -8.2% | M: hhr-s3 against hhr-s1. They are in the start point |
| E1 (fuse 11) | 0 | M: runs hhj-lv-base, hhj-lv-e1, B0 loop: -0.4% to +0.1% |
| B2 (promises) | not measured; the promise and job code is 0.1% to 0.2% on HR1 to HR3, 2.5% on HR4, 3.5% on HR5 | D: limit from callgrind, hhr-cg2 |
| D-set (JSON) | at most 2.6% HR2, 1.7% HR4, 0.5% HR5 | D: `JSON.stringify` 5.6k against 2.3k in node, hhe-un1 |
| F7, F8 of R41 (Ldar, Star, Mov, Wide) | under 2% together on each route | D: Star, Ldar and Mov are 2.1% to 3.9% of the instructions, Wide forms 0.3% to 0.8%; runs hhr-cg1, hhr-cg2 |
| T1 | a part of the 31% to 47% that is handlers | D: hhr-cg2, [AF] `data/areas.tsv`; the rest is calls, shapes, strings and server code |

### 3.1 L1: header text in Rust

- **Cause (M).** `byteString` in `crates/ep9_rt/src/web/lib/fetch.js:170-174` tests each char of a header with `call(StringPrototypeCharCodeAt, s, i)`. `call` is a bound `Function.prototype.call` (line 106) and goes the slow call path: 1.6 kIr for each char. A loop of 28 chars costs 45 kIr, and 11 kIr with `s.charCodeAt(i)` (run hhj-red3). `c.json` sends a header record through it (`convertRecord`, line 288).
- **Change.** `fetch.js`: no loop in `byteString` (one host call), no error text before there is an error, no second check of a list that comes from a `Headers`. `web/fetch/headers.rs`: one host function for `Headers.set` on the flat list. Without the list change: -34.9 / -5.7 / -22.8 / -9.2% (hhc-co2).
- **Rule.** Check every string at once, in the order of today. The first prototype checked later: a getter that must not run did run, and 7 of 16 lines of `hdr2.mjs` differed from node (M, hhc-chk2). The corrected one (`copyok.patch`) is equal to node and gains more on HR3 and HR5.
- **Frozen rules.** None. H40 names no fetch function. No new VM hook.

### 3.2 L2: a fast path for `finally`

- **Cause (M).** hono calls `.finally()` once for each middleware level (`compose.js:20`). `finally` in `crates/ep9_builtins/src/promise.rs:1126` does the full species lookup, makes 3 closures and calls `then` twice by name. One `await p.finally(f)` costs 20.7 kIr against 3.4 in `node --jitless`; `await p.then(f)` costs 5.7 against 1.9 (run hhe-un1). With no `.finally()` in hono, HR5 is 13.5% cheaper (hhr-d6): that is the limit.
- **Change.** `promise.rs` and `crates/ep9_vm/src/abi/jobs.rs`: one reaction and 2 small jobs when `then` and the species are the built-in ones. The same number of ticks.
- **Rule: test `then` and the species in the job, not at the call.** The first prototype tested at the call. It never called the `then` of a promise that the callback returned: 2 new test262 failures (`Promise/prototype/finally/resolved-observable-then-calls.js` and `rejected-observable-then-calls.js`, run hhc-t262-t). The corrected one (`finok.patch`) has 0 new failures (hhc-t262-2), and 337 check lines are equal to node (hhc-fo1).
- **What the job must change on purpose.** 2 tests that count fast-path hits (`ep9_builtins/tests/promise.rs:701` and `promise_resolve_fast.rs:199` of the start point) expect 4 and get 2. The root-slot golden and 9 tests of `h20_core` move, because there is a new atom and a new `Cx` method (M, hhc-vm-t).
- **Frozen rules.** H13: append an atom and a root slot. H22-Q10: the realm of a reaction job. B1 leaves `finally` out.

### 3.3 L3: the global object stays fast

```text
 first read of Headers, Request or Response
   -> the lazy getter makes a data property       crates/ep9_rt/src/node/event_target.rs:151, :161
   -> a changed attribute: to_dictionary          crates/ep9_vm/src/props.rs:447-449
   -> the global IC is SLOW on a dictionary       crates/ep9_vm/src/ic.rs:1368-1371
   -> every global read of the process is a full lookup, for good
 and `undefined` is such a read                   crates/ep9_frontend/src/bytecodegen/func.rs:534
```

- **Proof (M).** 48 of 48 global reads of HR1 miss (run hhe-pr2, B0 loop). One read costs 623 instructions and not 167 (hhe-un1). Either half gives most of the gain: object only -10.3% HR1, `undefined` only -7.4% (hhr-k4).
- **Change.** Keep a fast shape when an attribute of a global changes (`props.rs`, `shape.rs`), or make the lazy globals another way in `ep9_rt`. And load a constant for an unresolved `undefined`, as V8 does.
- **Rule.** H17, row "Dictionary mode (OM-10)", makes an attribute change a trigger. The first form changes that row for the global object, so it needs the H17 words first. The second form needs none. Near N0B-1 and N0B-5 of R41, not the same.
- **Checks (M).** 21 lines of `glob2.mjs` equal to node; test262 0 new; no `ep9_vm` failure from it; `golden_disassembly` passes with the constant (hhc-vm-t). The corpus digest check is off by default and was not run.

### 3.4 L5, L6, L4

- **L5 (M).** `iter_result` builds `{value, done}` with 2 generic defines, in 7 places: `ep9_vm/src/natives.rs:1159` (the one in the prototype), `ep9_vm/src/generator.rs:94`, `ep9_builtins/src/{array.rs:3137, collections.rs:370, iterator.rs:344, regexp/iter.rs:50}`, `ep9_intl/src/segmenter.rs:662`. Rules: H13 root slot (append), one shape for each realm (H22). The prototype has one shape for the thread, which is wrong with 2 realms.
- **L6 (M).** 3 small ones: a length test in `TestEqualStrict` (`interp/ops.rs:1440`, H15 and H16), the array literal store (`literal_site.rs:196`, H18), the header name table (`web/fetch/headers.rs`; L1 takes it).
- **L4 comes last.** After E8 a private name hits in the cold handler. The 2 ways to a hit in the fast handler already have a "no": form P (the site's slot) is a rewrite of a Frozen H16 rule (E8 plan, section 4); form S-F was taken back on x86-64, +16 instructions for each Array load (`keyed_ic.rs:384-386`). I built S-F: 1% to 3%. The Array path did not get slower on arm64 (910 against 906 instructions). x86-64 was not run.

### 3.5 HR5: what is left after the levers

420 kIr in the ladder: 107 middleware levels, 113 `secureHeaders`, 71 `cors`, 37 the late `c.header`, 46 `c.json`. These are 2 separate jobs, and no lever here does them:
1. `secureHeaders` calls `headers.set` 11 times, 10 kIr each with all levers, nearly all in JS. One host call for each `set` is in L1. Less than that needs T1.
2. A `c.header` after `next()` makes a new Response and copies its headers (hono `context.js:89`). `cors()` reads `c.res` before `next()`, so `set res` copies once more (`context.js:64`). A copy that shares the header list until the first write would take both away (not built, G).

## 4. The cost that is not instructions

### 4.1 The same instruction is dearer in the server

Provisional, M, arm64, hardware counters (`perf stat`), start point, 100 connections. Runs hhn-pmu1 (counts for each 1,000 instructions), hhr-u4, hhn-cpu1, hhn-cpu2 (the kernel row).

| For each 1,000 instructions | in process, HR1 to HR5 | ep9 server | node server, HR1 |
|---|---|---|---|
| user: cycles | 329 to 363 | 487 to 627 | 1,652 |
| user: cycles with no instruction ready (front-end stall) | 44 to 54 | 117 to 262 | 1,081 |
| user: cycles that wait for data or units (back-end stall) | 19 to 41 | 44 to 76 | 198 |
| user: wrong branches | 0.2 to 0.8 | 2.4 to 6.0 | 16.9 |

| Kernel, for each request | hello server | HR1 | HR2 | HR3 | HR4 | HR5 |
|---|---|---|---|---|---|---|
| instructions, k | 22.2 | 21.1 | 21.8 | 22.0 | 22.3 | 23.3 |
| cycles for each instruction | 0.86 | 1.19 | 1.46 | 1.57 | 1.86 | 2.63 |
| us | 6.4 | 8.9 | 12.0 | 13.0 | 15.3 | 21.8 |

```text
 the kernel runs the SAME 21k to 23k instructions on every route;
 they get slower as more JS runs between 2 system calls
   -> its code and the branch history are gone each time, and the CPU waits for code
 the user part has the same trouble: kernel, server and interpreter push each other out
```

- The picture is D, the counts are M. For the kernel, front-end stalls make up 88% of the extra cycles of HR5 over HR1 (1,487 of 1,694 for each 1,000 instructions, hhn-pmu1).
- 8 connections in place of 100 move the cycles by -10% to +13%, with no direction (M, hhn-pmu1, hhn-pmu2). So the data of the connections is not the cause.
- That the missing thing is the instruction cache is D, from the front-end stalls and the wrong branches. The VM gives no direct count: the events for the instruction cache, the L2 cache and the TLBs read 0.
- node suffers more: 1,081 stall cycles, so 47 us a request on arm64 for HR1. This is why ep9 is so far ahead on arm64, and this lead says little about x64 (D).
- It is the first question after the 3 levers: fewer instructions between 2 system calls help twice. Work that could help and is not tried: more than one request for each turn of the loop, a code layout by profile (G).

### 4.2 The server part: 14 to 17 kIr on HR1 to HR3

Provisional, D from callgrind, HR1, runs hhn-cg1 and hhn-cg2: the server minus the ladder, by function name.

| Group | start point | all levers |
|---|---|---|
| server in Rust (`ep9_http`, httparse, tokio, `ep9_rt`) | 8,323 | 8,324 |
| strings and atoms of the VM | 2,460 | 2,368 |
| property, global and shape lookups | 2,616 | 428 |
| interpreter handlers | 815 | 887 |
| calls from Rust into JS | 797 | 797 |
| libc (memory, time, read, write) | 746 | 758 |
| rest | 553 | 511 |
| **sum** | **16,310** | **14,073** |

- On HR1 this is the largest part, and no lever names it.
- A cause for the strings row (M, serve branch at 506bd084): the server looks its own record up by text on each request: `"dispatch"` (`serve.rs:265`, `:458-471`), `"length"` (`:772`), and the `Symbol.for` key, the ticks and the modules table in `keep.rs:86`, `:113`, `:383`. About 8 texts are hashed and interned each time. Kept atoms would take most of this away: at most 2 to 3 kIr, 5% of HR1 (D, not built).

## 5. The race against node

### 5.1 arm64, measured

Provisional, M. `oha`, 1 core for the server, 100 connections, 10 s warm-up + 5 s, rounds in pairs. Runs hhr-u2 (serve alone, 3 rounds), hhr-u4 + hhn-cpu1 + hhn-cpu2 (start point, 9 rounds), hhn-cpu1 + hhn-cpu2 (the 2 others, 6 rounds, 2 boxes).

| ep9 / node req/s, median (lowest to highest pair) | HR1 | HR2 | HR3 | HR4 | HR5 |
|---|---|---|---|---|---|
| serve alone | 2.44 (2.43-2.65) | 1.63 (1.44-1.71) | 1.64 (1.47-1.80) | 1.52 (1.48-1.69) | **1.14** (1.13-1.24) |
| start point (+ E8 + B1) | 2.70 (2.39-3.24) | 1.64 (1.54-1.85) | 1.75 (1.45-1.83) | 1.63 (1.48-1.75) | 1.26 (1.20-1.34) |
| + L1 + L2 + L3 | 2.98 (2.47-3.43) | 2.20 (2.09-2.50) | 1.94 (1.77-1.96) | 1.97 (1.69-2.05) | 1.54 (1.49-1.68) |
| all levers | 2.98 (2.70-3.50) | 2.09 (1.80-2.58) | 1.98 (1.78-2.14) | 1.84 (1.59-2.13) | 1.54 (1.51-1.60) |

CPU us for each request, user + kernel: start point 8.5+8.9, 17.8+12.0, 21.2+13.0, 33.6+15.3, 97.0+21.8; with L1 + L2 + L3 7.7+8.2, 12.5+10.1, 18.0+12.3, 26.8+15.3, 76.0+20.5; node 27+21, 28+21, 35+23, 50+28, 107+41.

**In one process ep9 is still behind node's JIT.** us for each B0 call, 100,000 warm calls, median of 8 pairs, run hhn-tm1, provisional:

| | HR1 | HR2 | HR3 | HR4 | HR5 |
|---|---|---|---|---|---|
| ep9, start point | 10.5 | 17.7 | 18.0 | 28.6 | 82.3 |
| ep9, + L1 + L2 + L3 | 8.0 | 11.1 | 14.5 | 17.4 | 63.8 |
| node 24, its own classes | 6.1 | 7.3 | 8.2 | 12.7 | 23.7 |
| ep9 with the levers / node | 1.31 | 1.51 | 1.77 | 1.38 | 2.68 |

So ep9's lead on arm64 comes from node's HTTP layer, not from faster JS.

### 5.2 x64, not measured

The queue has only arm64 boxes. Two sums (D), both from the same inputs:
- n = 1 / node's req/s from the x64 smoke of HTTP-N0-PREREG-4: 71,996 / 71,606 / 66,133 / 57,144 / 30,804. **It is a smoke, not the read: 1 s of warm-up, 2 s of measuring.** A warmer node can be faster.
- k = 9.27 us: the Rust hello server in the same smoke (107,837 req/s).
- j = the kIr of the server path x 0.071 to 0.082 ns, from the registered B0 x64 read (ep9 us / the instructions of the same loop on arm64). Both j and k hold a small server part, so the sum counts about 0.6 us twice.

| Provisional, D | HR1 | HR2 | HR3 | HR4 | HR5 |
|---|---|---|---|---|---|
| n, us | 13.9 | 14.0 | 15.1 | 17.5 | 32.5 |
| **Sum A: ep9 = j + k.** start point, ep9 / node | 1.06 | 0.76 | 0.83 | 0.73 | 0.52 |
| + L1 + L2 + L3 | 1.09 | 0.96 | 0.90 | 0.88 | 0.67 |
| **Sum B: ep9 = (j + k) x what arm64 shows.** start point | 0.77 | 0.53 | 0.49 | 0.43 | 0.34 |
| + L1 + L2 + L3 | 0.82 | 0.62 | 0.53 | 0.47 | 0.41 |
| kIr that fit under n in sum A | 64 | 66 | 77 | 111 | 284 |
| kIr with L1 + L2 + L3 | 48 | 74 | 100 | 142 | 480 |

**Which sum is nearer?** The same sum can be tested where a measurement exists (measured us / (j + k), provisional, D):

| | HR1 | HR2 | HR3 | HR4 | HR5 |
|---|---|---|---|---|---|
| ep9, arm64, start point | 1.37 | 1.44 | 1.70 | 1.73 | 1.54 |
| ep9, arm64, + L1 + L2 + L3 | 1.34 | 1.56 | 1.70 | 1.89 | 1.62 |
| node, arm64 | 3.57 | 3.51 | 3.79 | 4.08 | 4.81 |
| node, x64 | 1.08 | 1.04 | 1.09 | 1.06 | 1.53 |

- On arm64 the sum is far too low for both. So a forecast from it alone was wrong, and the first draft of this work made that mistake.
- On x64 the sum is nearly right for node on HR1 to HR4. node has the larger trouble with code waits on arm64, and it is nearly gone on x64. This speaks for a place nearer to sum A for ep9 too. It is no proof: node's j is its own classes in one process, not its server adapter.
- **So: HR1 can be near or above node on x64, HR2 to HR4 are open to clearly behind, HR5 is behind in both.** To pass in sum A, HR5 must lose 41% more instructions after the 3 levers, HR3 and HR4 22% to 23%, HR2 11%.

## 6. What to do, in order

| Step | What | Where it goes | Done when |
|---|---|---|---|
| 1 | L1, L2, L3: 3 PRs, separate files, at the same time | L1: the fetch classes (`ep9_rt`). L2: B-set, after B1. L3: `ep9_rt` or `ep9_vm` (H17 words first) | the 5 check scripts of [AF] equal to node, test262 0 new, the gain on the server path |
| 2 | One x64 run of ep9 against node with the N0 kit: 10 s warm-up, 10 rounds in pairs | the HTTP lane (R40 W4) | a row for each route. Until then no plan text says "ahead on x64" |
| 3a | If HR1 to HR3 are behind: section 4. The instruction cost of the server first, then the 2 to 3 kIr of text lookups | the serve lane | cycles for each instruction in the server near those in the process |
| 3b | If HR3 or HR4 are behind: L5, L6, then T1; a look at param, query and header (54 kIr, no single cause) | L1-B, T1 lanes | |
| 3c | HR5: T1, and the shared header list of 3.5 | T1 lanes, the fetch classes | |
| - | L4 only with a new form; L7 never for this goal | | |

Nothing of E8, B1, E1 or R41 changes place.

## 7. What changed against the working notes

The work had 2 reports, a ranking, a critic, and this round. This round made the numbers again from the run logs and added 10 runs (hhn-*; one of them, hhn-ladn, gave no data).

| Finding of the critic | Checked how | Result |
|---|---|---|
| 1. The x64 forecast uses a sum that fails on arm64 | all logs again; 6 new paired rounds; hardware counters (hhn-pmu1, hhn-pmu2) | Right. New: the cause (4.1), and node as a test on both hosts (5.2), which makes sum B the hard case and not the likely one |
| 2. The server table held the `await` loop of the bench | the code of `dispatch`; callgrind hhn-cg1, hhn-cg2 | Right. The loop is out, the server part is 14 to 17 kIr, with its groups (4.2) |
| 3. L4 is a refused form and its number is a limit | the E8 plan; runs hhc-pf1, hhr-d6 | Right. 1% to 3%, last in the order |
| 4. The L2 prototype broke `finally` | test262, `fin2.mjs` | Right. -8.9%, with the rule "test in the job" |
| 5. The L1 prototype ran getters that must not run | `hdr2.mjs` | Right. The corrected one: -37.3 / -8.7 / -24.0 / -15.4% |
| 6. The Response copy of HR5 is not in `secureHeaders` | hono's source; 2 new ladder steps (hhn-lad1) | Right. 184 + 52 + 65 kIr are now 3 rows |
| 7. node's x64 numbers are from a smoke | its text | Right. The newer smoke is used; it is still a smoke |
| 8. The golden files of L3 | hhc-vm-t | Right. No disassembly golden moves; the digest check was not run |

Also new: L1 + L2 + L3 in one build (Ir, times, req/s). Before, only each alone and all 7 together were known.

## 8. Limits

- **No x64 run of ep9's server.** Every x64 line about ep9 is D. The code stalls of 4.1 are arm64 only.
- Shared boxes: pairs of req/s spread by up to 43%. The order of "L1 + L2 + L3" and "all levers" in 5.1 is noise.
- Instruction counts: 2 builds can differ by 3% on HR5, so L4, L5 and L6 there are weak.
- The start point holds 3 branches as they were on 2026-12-17. serve and E8 moved on after that.
- E1 is not in the start point (3 files conflict).
- The prototypes: no GC stress, no 2 realms, no x86-64. If a value has 2 errors, the order of L1's checks was tested on 52 lines only. L5 is wrong with 2 realms.
- node's parts for `cors`, `secureHeaders` and the late `c.header` were not measured one by one: the 2 new steps fail on node, cause not looked at.
- The scratch folder was shared. The critic deleted and overwrote a few scratch scripts there. The numbers here come from the run logs, which nobody overwrote.

## 9. Checks of this note

Docs only. `derive.py` makes every D table from `data/`. The patches in [AF] were applied to the start point again. The commit message names the lint runs.
