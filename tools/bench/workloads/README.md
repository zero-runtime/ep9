# T0 workloads

Fixed JS programs for the T0 interpreter. Each one checks its own result and throws on a wrong one, so a wrong answer cannot pass as a fast run. The expected values come from node (`print` = `console.log`).

| File | Use | Content |
|---|---|---|
| `ci-v0.js` | perf CI v0 (instruction count, 10-quality §2) | fib, objects, strings, a loop; about 7 ms |
| `t0-loop.js` | H15 dispatch kernels | counted loops of small-integer arithmetic; predictable branches |
| `t0-branchy.js` | H15 dispatch kernels | xorshift32 stream; data-dependent branches, about half mispredict |
| `t0-call.js` | H15 dispatch kernels | JS-to-JS calls with 0-3 arguments, recursion, a closure |
| `t0-prop.js` | H15 dispatch kernels | named properties, class methods, array elements |
| `t0-gen.js` | generator kernel (P1-GEN-VM); a BENCH-SET row and a jitless-set row of `.github/scripts/bench-set.mjs`; not in `DEFAULT_WORKLOADS` of perf CI v0 | generator resume and suspend: for-of over a generator, `next(v)` with sent values, `yield*` |
| `strings-m1.js` | H19 string speed record (plan v9 V9-D17; a value, not a gate; not in `DEFAULT_WORKLOADS`) | 8 named micros: concat-rope, index-chars, rope-keys, number-keys, number-strings, compare, substrings, slices; `var ONLY = "<name>";` before the file runs one; the record is in `docs/adr/H19-strings.md` |
| `noelem-astar.js`, `noelem-astar-proxy.js` | twin pair (E1 NOELEM-SCOPED, instruction count); in no set and no default list | A* on a 64 x 64 grid with a binary heap: `push`, `pop`, `indexOf`. The 2 files differ in one line: in `-proxy` the JetStream 3 driver's 3 proxies are prototypes, so the fuse "no-elements prototypes" pops |
| `noelem-store.js`, `noelem-store-proxy.js` | twin pair, as above; information only | stores of missing elements (appends, hole fills, a plain object), reads of holes, `k in t`. The same one-line difference |
| `t0-dispatch.mjs` | runner | paired rounds of two configs, PERF-NOISE statistics (10-quality §3) |

```text
cargo build --release -p ep9_cli
node tools/bench/workloads/t0-dispatch.mjs --ep9 target/release/ep9                 # match vs sibling, 31 rounds
node tools/bench/workloads/t0-dispatch.mjs --ep9 old/ep9 --ep9-b new/ep9 --configs sibling,sibling
node tools/bench/workloads/t0-dispatch.mjs --ep9 target/release/ep9 --cachegrind    # Linux, valgrind
node --test tools/bench/workloads/t0-dispatch.test.mjs
```

Results: [docs/measurements/2026-10-21-t0-dispatch-x64.md](../../../docs/measurements/2026-10-21-t0-dispatch-x64.md).
