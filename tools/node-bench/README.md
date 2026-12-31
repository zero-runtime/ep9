# tools/node-bench

node's own benchmark programs (`benchmark/<module>/` of node, at the commit in `third_party/node-test.commit`) in ep9 and
in node, on one machine, as a table. It answers one question: is each function of a node module in ep9 at least as fast as in
node, with the same kind of engine under it?

| Pair | ep9 | node | Must be |
|---|---|---|---|
| T0/jitless | `ep9 run` | `node --jitless` | at or above 1.00 in every row |
| T1/sparkplug | `ep9 run --tier=baseline` | `node --no-maglev --no-turbofan` | at or above 1.00 in every row |
| T1/node | `ep9 run --tier=baseline` | `node` | for information |

A row is one program with one configuration, for example `buffers/buffer-from.js len=100 source=array`. A ratio is
operations per second in ep9 divided by the same in node: above 1.00 ep9 is faster.

## One command

```bash
bash tools/node-bench/job.sh out                       # Linux or macOS: builds ep9, gets the programs, all modules
node tools/node-bench/table.mjs out/rows.json          # the table
```

One machine needs about 13 hours for all configurations of all modules. So split it: the same command with `--part 0/48` to
`--part 47/48` on 48 machines of one kind, all started together, takes about 30 minutes (6 of them are the build).
`table.mjs` takes all the `rows.json` files, also of two systems.

```bash
bash tools/node-bench/job.sh out --maxconf 999 --part 3/48 --minutes 45      # one machine of the reading
node tools/node-bench/table.mjs --below below.json */rows.json > table.md    # the table, and the names of the rows under 1.20
bash tools/node-bench/job.sh out2 --rows below.json                          # these rows once more, on another machine
node tools/node-bench/table.mjs */rows.json > table.md                       # both readings together (*/ takes out2 too)
node tools/node-bench/profile.mjs --src target/node-bench-src --out prof --ep9 target/release/ep9 --names below.json rows.json
```

A reading that is named twice counts once. A machine that stopped leaves the rows that it has and the names of those that it
owes: `table.mjs` says so and puts the names under "Not read", if no other machine read them.

`job.sh out -- buffers url/url-format.js` takes two modules or files. The head of each file lists its options.

`--maxconf 12` reads a spread of 12 configurations of each program, about half of all. It is good for a first look and not for
a count: in the first reading the configurations outside the spread had more rows below 1.00 than those inside. Read the rows
under 1.20 a second time, not only those under 1.00: some rows just above 1.00 are below it on another machine.

## Files

| File | What it does |
|---|---|
| `job.sh` | build, sync, run: what one machine does |
| `sync.sh` | the checkout of node with the programs and the files that they read. It is a folder of its own (`target/node-bench-src`, or `NODE_BENCH_SRC`): the script stops at a folder with files that it did not make |
| `run.mjs` | the runner; writes `rows.json` |
| `configs.mjs` | the modules, the folders and files that are left out with the reason, the flags that only open a module, the argument that holds the amount of work, the choice of the configurations |
| `list.cjs` | prints the configurations of a program, runs its `setup` |
| `harness.cjs` | takes the place of `benchmark/common.js` in the checkout |
| `table.mjs` | `rows.json` files to a table in Markdown |
| `profile.mjs` | `perf record` and `perf stat` for chosen rows |
| `node-bench.test.mjs` | `node --test tools/node-bench/node-bench.test.mjs` (30 s, no ep9 and no checkout needed); `testdata/` has the planted programs |

## What makes a ratio fair

- **The programs do not change.** Only `benchmark/common.js`, the harness of node, gets a layer around it (`harness.cjs`). The
  time is still taken between `bench.start()` and `bench.end()`, so the start of the process is not in it.
- **The same work.** Both engines of a pair get the same `n`. The runner finds it: the slower engine of the pair needs about
  300 ms. T0/jitless and T1/sparkplug have their own `n`, or the faster pair would measure its warm-up only. Plain node, which
  is for information, gets an `n` of its own for about 1 second: with the `n` of T1 many of its rows would end before its
  compilers are done.
- **The question of the program stays.** Where `n` is also the data (the length of an array, the number of modules or of
  timers that wait), the program runs with node's own `n`, and each `n` is a row (`SHAPE` in `configs.mjs`). A program that asks
  for a cache gets an `n` that fills it (`LEAST`); its ratio still depends on `n`. If an engine fails with an amount that the
  runner chose, node's own amount decides, and the row keeps the first failure as `back` in `rows.json`. A failure with node's
  own amount stays a failure.
- **In turn.** Round 1 goes through the engines in one direction, round 2 in the other. The ratio is taken inside each round;
  the row has the median of the rounds.
- **At least 3 rounds.** A pair that is not clearly at or above 1.00 after 3 rounds gets up to 9. With 6 rounds and more the
  interval is the 95% interval of the median, below that the lowest and the highest round.
- **Words.** `below`: the whole interval is under 1.00. `unclear` (`?` in the table): 1.00 is inside the interval, so the row
  says nothing alone. `short` (`s`): less than 20 ms of work in one of the two engines.
- **CPU time.** Each row has the ratio of the CPU time of the process for one operation too. A ratio under 1.00 with a CPU ratio
  of 1.00 means that ep9 waits longer, not that it works more. Children are not in the CPU time.
- **A failure is a row.** A program that runs in node and not in ep9 has the word FAIL and the first line of its error. A row
  whose engine of node fails too has no reference and stands in a list of its own.
- **Children run the same engine.** `process.execPath` is a small script that starts the engine with its flags; without it a
  child of `node --jitless` is a node with all compilers.

## What is left out

- Programs that plain node cannot run without a flag (`--expose-internals` and others). Each configuration is asked:
  many files name a flag that they do not need, or that only some of their configurations need.
- Files whose flag changes what the engine does (`fs/readfile-permission-enabled.js` with `--permission`): they run without it,
  but then they measure something else. A flag that is not in `OPENS` (`configs.mjs`) counts as one of these.
- Programs whose own filter keeps no configuration (`assert/match.js` and 3 more): node does not run them either.
- The folders of modules that ep9 does not have, and those that need an HTTP server. `NOT_MEASURED` in `configs.mjs` has them.
  A new module moves from there to `MODULES`.

Every reading prints these lists with the reasons.
