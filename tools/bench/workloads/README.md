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
| `t0-json-walk.js` | JSON.stringify twin (JSON-KEY-FAST, JSON-NUM-DIRECT); in no default list | one tree of 3,000 objects of 98 key orders, 40 calls; a mix close to the JetStream json-stringify-inspector payload (counted, not copied) |
| `t0-json-answer.js` | JSON.stringify twin; in no default list | one web answer of about 1 KB made fresh in each of 20,000 rounds: 22 keys, nested objects, 3 items with prices |
| `t0-json-list.js` | JSON.stringify twin; in no default list | 100 objects of one shape with 100 prices of 2 decimals, 2,000 calls |
| `t0-json-small.js` | JSON.stringify twin; in no default list | the one-key answers of the HTTP bench rows HR2 and HR5, 200,000 rounds: the cost of one call |
| `t0-private.js` | private-name kernel (E8 PRIVATE-NAME-IC); in no set and not in `DEFAULT_WORKLOADS` | 3 small classes with private fields, a private method, a private accessor pair, a static private field, `#x in o` |
| `t0-private-pub.js` | the public twin of `t0-private.js` (E8); in no set and not in `DEFAULT_WORKLOADS` | the same text with `_x` for `#x`; the ratio of the two is the cost of a private name |
| `t0-private-fresh.js` | the cost of a bad case of the private-name cache, not an upper limit (E8); in no set and not in `DEFAULT_WORKLOADS` | a class with 8 private fields, evaluated on every iteration: each of its 24 private accesses misses the cache and fills it |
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
