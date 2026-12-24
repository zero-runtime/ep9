// node --test tools/bench/mvp1/read.test.mjs (tools/bench/cross/run.test.mjs imports this file, so the CI
// step `node --test tools/bench/cross/run.test.mjs` runs these tests too).
// The MVP-1 reader (read.mjs) on synthetic out dirs: cross runs made with cross/run.mjs's own analyze()
// and label() (the m2gate.test.mjs fakeRun form), JetStream results in the jetstream/run.mjs form,
// speed.mjs cells. The inputs are built in memory and written to a temp dir; no fixture file, no
// engine, no checkout. Each test has its own time guard.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

import { analyze, label } from "../cross/run.mjs";
import { EMPTY, OCTANE_7, TS_WORKLOAD, V8V7_7, V8V7_8 } from "../cross/workloads.mjs";
import { geomean, median } from "../lib/stats.mjs";
import {
  BUILD_LINE, BUILD_LINES, compare, counts, crossSuite, isBuildLine, JOB_SCHEMA, jetSuite, LABEL, loadDir, m2List,
  NAMED, NOT_A_LINE, parseArgs, readAll, readVm, renderText, rowsTable, SIDE_WORD, suiteWord, urlSuite, UsageError,
  words,
} from "./read.mjs";

const DIR = path.dirname(fileURLToPath(import.meta.url));
const READ = path.join(DIR, "read.mjs");
const T = { timeout: 30000 };
const H = "0123456789abcdef0123456789abcdef01234567";
const H2 = "89abcdef0123456789abcdef0123456789abcdef";
const JOB = "a".repeat(64);
const M2 = m2List();
const CROSS = [...OCTANE_7, ...V8V7_8, TS_WORKLOAD];
const CPU = { x64: "AMD EPYC 9V45 96-Core Processor", arm64: "Neoverse-V2" };

/**
 * A synthetic ep9-cross/v1 view: ep9 takes 100 ms per workload, each comparator `ratio(w, c)` times
 * ep9's net time (+ a 10 ms empty script on every engine), with a per-round jitter (the m2gate.test.mjs
 * fakeRun form). The VMs are no gate host, so the run is provisional (gateHost: a gate-host run, not
 * provisional). jitterOf(w): the jitter of one workload (default `jitter`). ep9Ms(w, r, ms): the ep9
 * sample of workload w in round r (default ms; the comparators still use ms).
 */
function fakeCross({ build = "jit", head = H, ratio = () => 1.2, rounds = 31, warmup = 1, jitter = 0.003, jitterOf = null, gateHost = false, comparators = ["node-jitless"], workloads = CROSS, dirty = [], buildCommit = head, buildDirty = false, line = BUILD_LINE[build], afterFail = false, ep9Ms = null } = {}) {
  const samples = [];
  let seq = 0;
  for (let r = 0; r < warmup + rounds; r++) {
    const j = 1 + 0.004 * ((r % 5) - 2);
    for (const w of [...workloads, EMPTY]) {
      const ep9 = w === EMPTY ? 10 : 100 * j;
      samples.push({ seq: seq++, round: r, warmup: r < warmup, workload: w, engine: "ep9", ms: ep9Ms ? ep9Ms(w, r, ep9) : ep9 });
      for (const c of comparators) {
        const jt = jitterOf ? jitterOf(w) : jitter;
        const ms = w === EMPTY ? 10 : 10 + ratio(w, c) * (ep9 - 10) * (1 + jt * (((r + 2) % 5) - 2));
        samples.push({ seq: seq++, round: r, warmup: r < warmup, workload: w, engine: c, ms });
      }
    }
  }
  const m = label(analyze(samples, { subject: "ep9", comparators, workloads, warmup }), !gateHost);
  return {
    schema: "ep9-cross/v1",
    label: "synthetic MVP-1 cross view (read.test.mjs)",
    started: "2026-12-23T00:00:00.000Z",
    finished: "2026-12-23T01:00:00.000Z",
    commit: { ep9: buildDirty ? null : buildCommit, binary: { commit: buildCommit, dirty: buildDirty }, runner: head, runner_dirty: false, dirty },
    host: { file: null, id: "az-mvp1-test", gate_host: gateHost, idle_baseline_load1: 0.2, measured: { cpu: "test cpu", cpus: 16, platform: "linux-arm64", os: "test", node: "v24.22.1", transparent_hugepage: null } },
    load: { margin: 0.5, before: { load1: 0.3, limit: 0.7, pass: true }, after: afterFail ? { load1: 2.1, limit: 0.7, pass: false, why: "test" } : { load1: 0.3, limit: 0.7, pass: true }, after_each_round: [] },
    provisional: !gateHost,
    provisional_reasons: gateHost ? [] : ["host az-mvp1-test is not a gate host"],
    options: { rounds, warmup },
    engines: [
      { id: "ep9", label: "ep9 T0", role: "subject", version: "ep9 0.0.0", engine_build: line, build: { commit: buildCommit, dirty: buildDirty }, bin: "pin-ep9-mvp", args: [] },
      ...comparators.map((c) => ({ id: c, label: c, role: c === "node-jitless" ? "gate" : "context", version: c === "node-jitless" ? "v24.22.1 v8=13.6.233.17-node.57" : "13.8.258.54", engine_build: null, build: null, bin: `pin-${c}`, args: ["--jitless"] })),
    ],
    workloads: [EMPTY, ...workloads].map((name) => ({ name, harness: name === EMPTY ? undefined : name.startsWith("octane-") ? "octane-base" : "base" })),
    M: { ratio: "t(engine) / t(ep9) per round; > 1: ep9 is faster", samples, ...m },
    R: null,
  };
}

const VERSION = { ep9: `ep9 0.0.0; ${BUILD_LINE.jit}`, "ep9-jitless": `ep9 0.0.0; ${BUILD_LINE.jitless}` };

/** A synthetic jetstream/run.mjs result: node 100 per row and rep, ep9 100 * ratio * repFactor(rep). */
function fakeJet({ reps = 7, head = H, names = M2, cfgs = ["ep9", "ep9-jitless", "node-jitless"], ratio = () => 1.2, repFactor = (r) => 1 + 0.004 * ((r % 3) - 1), drop = null, commit = head, nodeName = "node-jitless", configEdit = null } = {}) {
  const configs = cfgs.map((name) => {
    const n = name === "node-jitless" ? nodeName : name;
    if (name.startsWith("ep9")) return { name: n, engine: `ep9@${name}`, flags: [], cliFlags: [], hostFlags: [], kind: "ep9", version: VERSION[name], build: { commit: head, dirty: false }, bin: name };
    if (name === "node-jitless") return { name: n, engine: "node@node", flags: ["--jitless"], cliFlags: ["--no-prefetch"], hostFlags: [], kind: "node", version: "v24.22.1", bin: "node" };
    return { name: n, engine: "d8", flags: ["--jitless"], cliFlags: ["--no-prefetch"], hostFlags: [], kind: "d8", version: "13.8.258.54", bin: "d8" };
  });
  if (configEdit) for (const c of configs) configEdit(c);
  const runs = [];
  for (let rep = 0; rep < reps; rep++) {
    for (const name of names) {
      for (const c of configs) {
        if (drop && drop.rep === rep && drop.name === name && drop.config === c.name) {
          runs.push({ rep, name, config: c.name, error: "exit 1: test" });
          continue;
        }
        const score = c.kind === "node" ? 100 : c.kind === "d8" ? 80 : 100 * ratio(name, c.name) * repFactor(rep);
        runs.push({ rep, name, config: c.name, score, wall: 1 });
      }
    }
  }
  const table = names.map((name) => {
    const row = { name };
    for (const c of configs) {
      const xs = runs.filter((r) => r.name === name && r.config === c.name && r.score).map((r) => r.score);
      row[c.name] = xs.length ? median(xs) : null;
      row[`${c.name}_n`] = xs.length;
    }
    return row;
  });
  return {
    started: "2026-12-23T01:00:00.000Z",
    finished: "2026-12-23T03:00:00.000Z",
    host: { platform: "linux", arch: "arm64", cpus: 16, node: "v24.22.1" },
    loadavg_after_each_rep: [],
    ep9: { commit, dirty: false, binary: [{ commit: head, dirty: false }, { commit: head, dirty: false }], runner: head },
    jetstream_commit: "06785cf861ac44855f168cbbe829278c2802e6de",
    list: "expectations/jetstream-m2.txt",
    reps,
    configs,
    complete: !drop,
    missing: [],
    failures: [],
    summary: {},
    table,
    runs,
  };
}

/** A synthetic speed.mjs cells file: t(node-jitless) per round, t(ep9rt) = t(node-jitless) / ratio. */
function fakeCells({ rounds = 31, warmup = 1, engines = ["ep9rt", "ep9rt-jitless", "node-jitless", "node"], ratio = () => 1.1, jitter = 0.003, refused = {}, failed = {} } = {}) {
  const samples = [];
  for (let round = 0; round < warmup + rounds; round++) {
    const node = 1e9 * (1 + 0.004 * ((round % 5) - 2));
    for (const e of engines) {
      const key = `${e} href`;
      if (key in refused || key in failed) continue;
      const ns = e.startsWith("ep9rt") ? node / (ratio(e) * (1 + jitter * (((round + 2) % 5) - 2))) : e === "node" ? node / 3 : node;
      samples.push({ round, warmup: round < warmup, engine: e, mode: "href", ns });
    }
  }
  return { schema: "ep9-urlspeed/v1", kind: "cells", urls: 1000, passes: 10, rounds, warmup_rounds: warmup, engines: engines.map((name) => ({ name, argv: [name] })), modes: ["href"], engine_modes: {}, expect_from: "node", expected: { href: "x" }, refused, failed, samples };
}

function fakeMeta({ vm = "arm64", head = H, job = JOB, t1 = "", notPrereg = [], d8 = null, cpu = CPU[vm], rt = head, nodeVersion = "v24.22.1" } = {}) {
  return {
    schema: JOB_SCHEMA,
    head,
    job_sha256: job,
    prereg_row: "MVP1-PREREG",
    vm,
    host: { cpu, arch: vm === "x64" ? "x86_64" : "aarch64", platform: "linux" },
    node: { path: "/usr/bin/node", version: nodeVersion, sha256: "c".repeat(64) },
    builds: { ep9rt: { head: rt, dirty: false }, "ep9rt-jitless": { head: rt, dirty: false } },
    d8: d8 ?? { present: false, reason: `no ${vm} d8 13.8 build` },
    t1: { flag: t1 },
    not_prereg: notPrereg,
    parts: { cross: 0, jet: 0, url: 0 },
  };
}

/** One out dir with every file (skip: the files to leave out). */
function fullDir(base, vm, { meta = {}, cross = {}, jitless = {}, jet = {}, cells = {}, skip = [] } = {}) {
  const dir = path.join(base, vm);
  mkdirSync(dir, { recursive: true });
  const files = {
    "meta.json": fakeMeta({ vm, ...meta }),
    "cross-jit.json": fakeCross({ ...cross }),
    "cross-jitless.json": fakeCross({ build: "jitless", ...cross, ...jitless }),
    "jetstream.json": fakeJet({ ...jet }),
    "sblist.json": { schema: "ep9-urlspeed/v1", kind: "sblist", urls: 1002, kept: 1000, dropped: { fail_node: 2, fail_ep9rt_only: 0, differ: 0 } },
    "sb.json": fakeCells({ ...cells }),
  };
  for (const [f, data] of Object.entries(files)) if (!skip.includes(f)) writeFileSync(path.join(dir, f), JSON.stringify(data));
  return dir;
}

function withTmp(fn) {
  const tmp = mkdtempSync(path.join(os.tmpdir(), "ep9-mvp1-read-"));
  try {
    return fn(tmp);
  } finally {
    rmSync(tmp, { recursive: true, force: true });
  }
}

const vmOf = (base, vm, opts) => readVm(loadDir(vm, fullDir(base, vm, opts)), { names: M2 });
const sortedOf = (xs) => [...xs].sort((a, b) => a - b);

test("1: cross (a)-(c) at about 1.2 over 31 rounds read faster; the interval is ranks 10 and 22", T, () => {
  const res = fakeCross();
  for (const id of ["a", "b", "c"]) {
    const s = crossSuite(res, id);
    assert.equal(s.n, 31);
    assert.deepEqual(s.ranks, [10, 22]);
    const sorted = sortedOf(s.series);
    assert.deepEqual(s.interval, [sorted[9], sorted[21]]);
    assert.ok(Math.abs(s.value - 1.2) < 0.01, `${id} ${s.value}`);
    assert.equal(suiteWord(s).word, SIDE_WORD.above);
  }
  const b = crossSuite(res, "b");
  assert.deepEqual(b.workloads, V8V7_8);
  assert.deepEqual(b.beside.workloads, V8V7_7);
  withTmp((tmp) => {
    const v = vmOf(tmp, "arm64");
    for (const id of ["a", "b", "c"]) assert.equal(v.suites[id].mvp.word, "faster (whole interval above 1.00)");
  });
});

test("2: cross ratios about 0.8 read slower", T, () => {
  const res = fakeCross({ ratio: () => 0.8 });
  for (const id of ["a", "b", "c"]) assert.equal(suiteWord(crossSuite(res, id)).word, "slower (whole interval below 1.00)");
});

test("3: cross ratios around 1.0 read marginal", T, () => {
  const res = fakeCross({ ratio: () => 1.0 });
  for (const id of ["a", "b", "c"]) assert.equal(suiteWord(crossSuite(res, id)).word, "marginal (the interval holds 1.00; P10: run again with 2x rounds)");
});

test("4: a per-round IQR above 5% is void; so is a load guard that failed after the run", T, () => {
  // The same jitter on every kernel: the per-round geomean and each kernel row are void (P10 per kernel).
  const w = suiteWord(crossSuite(fakeCross({ jitter: 0.06 }), "a")).word;
  assert.match(w, /^no word: void \(IQR of the per-round geomeans \d+\.\d% > 5%; kernel octane-richards: IQR \d+\.\d% > 5% \(P10 per kernel\); /);
  assert.equal(w.match(/; kernel octane-[a-z-]+: IQR \d+\.\d% > 5% \(P10 per kernel\)/g).length, 7);
  const g = suiteWord(crossSuite(fakeCross({ afterFail: true }), "a")).word;
  assert.equal(g, "no word: void (the load guard failed after the run (load 2.1, limit 0.7))");
});

test("5: (b) without the regexp row is incomplete; the 7 gate kernels are read beside", T, () => {
  const res = fakeCross({ workloads: [...OCTANE_7, ...V8V7_7, TS_WORKLOAD] });
  const b = crossSuite(res, "b");
  assert.equal(suiteWord(b).word, "no word: incomplete (no node-jitless row for regexp)");
  assert.ok(b.beside.value > 1.1);
  assert.equal(b.beside.side, "above");
  assert.equal(suiteWord(crossSuite(res, "a")).word, SIDE_WORD.above);
});

test("6: JetStream with 7 reps: L_r per rep, paired; the interval is the min and max of the L_r", T, () => {
  const js = fakeJet({ ratio: (name) => (M2.indexOf(name) % 2 ? 1.1 : 1.3) });
  const s = jetSuite(js, "ep9", "node-jitless", M2);
  assert.equal(s.n, 7);
  assert.equal(s.series.length, 7);
  for (let r = 0; r < 7; r++) {
    const want = geomean(M2.map((name) => js.runs.find((x) => x.rep === r && x.name === name && x.config === "ep9").score / js.runs.find((x) => x.rep === r && x.name === name && x.config === "node-jitless").score));
    assert.ok(Math.abs(s.series[r] - want) < 1e-12);
  }
  assert.deepEqual(s.interval, [Math.min(...s.series), Math.max(...s.series)]);
  assert.equal(s.value, median(s.series));
  assert.equal(suiteWord(s).word, SIDE_WORD.above);
  assert.equal(s.rows.length, 34);
  assert.equal(s.rows[0].kind, "min-max of 7 reps (ranks 1, 7)");
});

test("7: JetStream with 3 reps gives no interval; the rows say range of 3 reps", T, () => {
  const s = jetSuite(fakeJet({ reps: 3 }), "ep9", "node-jitless", M2);
  assert.equal(suiteWord(s).word, "no word: 3 reps give no interval (information)");
  assert.deepEqual(s.range, [Math.min(...s.series), Math.max(...s.series)]);
  withTmp((tmp) => {
    const v = vmOf(tmp, "arm64", { jet: { reps: 3 } });
    assert.equal(v.suites.d.mvp.word, "no word: 3 reps give no interval (information)");
    const d = v.rows.filter((r) => r.suite === "d");
    assert.equal(d.length, 34);
    for (const r of d) {
      assert.equal(r.kind, "range of 3 reps (not a 95% interval)");
      assert.equal(r.word, "faster: range of 3 reps (not a 95% interval)");
    }
  });
});

test("8: a JetStream list range above 10% of the median is void", T, () => {
  const s = jetSuite(fakeJet({ repFactor: (r) => 1 + 0.06 * ((r % 3) - 1) }), "ep9", "node-jitless", M2);
  assert.match(suiteWord(s).word, /^no word: void \(the per-rep list range \d+\.\d% of the median > 10%\)$/);
  // Near the limit: a range of 9.9% of the median is not void, 10.1% is.
  const near = (d) => jetSuite(fakeJet({ repFactor: (r) => 1 + d * ((r % 3) - 1) }), "ep9", "node-jitless", M2);
  const lo = near(0.0495);
  assert.ok(Math.abs(lo.rangePct - 9.9) < 1e-9, String(lo.rangePct));
  assert.equal(suiteWord(lo).word, SIDE_WORD.above);
  const hi = near(0.0505);
  assert.ok(Math.abs(hi.rangePct - 10.1) < 1e-9, String(hi.rangePct));
  assert.equal(suiteWord(hi).word, "no word: void (the per-rep list range 10.1% of the median > 10%)");
});

test("9: a JetStream row without a score in one rep is incomplete", T, () => {
  const s = jetSuite(fakeJet({ drop: { rep: 2, name: "Air", config: "ep9" } }), "ep9", "node-jitless", M2);
  assert.equal(suiteWord(s).word, "no word: incomplete (no score for Air rep 2 (ep9))");
  assert.equal(s.value, null);
  assert.equal(s.rows.find((r) => r.row === "Air").value, null);
  assert.ok(s.rows.find((r) => r.row === "ai-astar").value > 1);
  // The table of jetstream.json must be the M2 list in its order.
  const js = fakeJet();
  js.table.reverse();
  assert.equal(suiteWord(jetSuite(js, "ep9", "node-jitless", M2)).word, "no word: incomplete (the jetstream.json rows are not the 34 rows of the M2 list)");
});

test("10: URL cells: the ratio is t(node-jitless) / t(ep9rt) per round; a refused cell is incomplete", T, () => {
  const cells = fakeCells({ ratio: () => 0.9 });
  const s = urlSuite(cells, "ep9rt", "node-jitless");
  const t = (e) => cells.samples.filter((x) => !x.warmup && x.engine === e).sort((a, b) => a.round - b.round).map((x) => x.ns);
  const a = t("ep9rt");
  const b = t("node-jitless");
  assert.equal(s.value, median(a.map((x, r) => b[r] / x)));
  assert.equal(s.n, 31);
  assert.equal(suiteWord(s).word, SIDE_WORD.below);
  const r = urlSuite(fakeCells({ refused: { "ep9rt href": "printed x" } }), "ep9rt", "node-jitless");
  assert.equal(suiteWord(r).word, "no word: incomplete (the ep9rt href cell is refused)");
  // The IQR of the per-round ratios above 5% is void (the prereg row names this rule).
  const v = urlSuite(fakeCells({ jitter: 0.08 }), "ep9rt", "node-jitless");
  assert.match(suiteWord(v).word, /^no word: void \(IQR of the per-round ratios \d+\.\d% > 5%\)$/);
  assert.ok(v.iqrPct > 5);
});

test("11: not fresh: a wrong build line, a dirty tree, a binary of another commit, JetStream ep9.commit null", T, () => {
  withTmp((tmp) => {
    const v = vmOf(path.join(tmp, "1"), "arm64", { cross: { line: "features none; preset jit" } });
    assert.equal(v.suites.a.mvp.word, 'no word: not fresh (cross-jit.json: the ep9 build line is "features none; preset jit", not "features jit,rx1; preset jit" or "features jit; preset jit")');
    assert.equal(v.suites.d.mvp.word, SIDE_WORD.above, "the cross line makes only the cross suites not fresh");
    const w = vmOf(path.join(tmp, "2"), "arm64", { cross: { dirty: ["crates/ep9_vm/src/lib.rs"] } });
    assert.equal(w.suites.b.mvp.word, "no word: not fresh (cross-jit.json: uncommitted changes in crates/ep9_vm/src/lib.rs)");
    assert.equal(w.suites.b.jitless.word, "no word: not fresh (cross-jitless.json: uncommitted changes in crates/ep9_vm/src/lib.rs)");
    const x = vmOf(path.join(tmp, "3"), "arm64", { cross: { buildCommit: H2 } });
    assert.match(x.suites.c.mvp.word, /^no word: not fresh \(cross-jit\.json: commit\.ep9 is 89abcdef0123, not the head; cross-jit\.json: the ep9 binary names 89abcdef0123 clean\)$/);
    const y = vmOf(path.join(tmp, "4"), "arm64", { jet: { commit: null } });
    assert.equal(y.suites.d.mvp.word, "no word: not fresh (jetstream.json: ep9.commit is null, not the head)");
    assert.equal(y.suites.d.jitless.word, "no word: not fresh (jetstream.json: ep9.commit is null, not the head)");
    const z = vmOf(path.join(tmp, "5"), "arm64", { meta: { rt: H2 } });
    assert.equal(z.suites.e.mvp.word, "no word: not fresh (meta.json: ep9rt was built at 89abcdef0123, not the head)");
    assert.equal(z.suites.e.jitless.word, "no word: not fresh (meta.json: ep9rt-jitless was built at 89abcdef0123, not the head)");
    assert.equal(z.fresh.length, 2);
    // The JetStream configs: the build line is the whole second line of ep9 --version ("features jit;
    // preset jitless" holds "features jit; preset jit" as a substring, but it is not that line).
    const cfg = (name, edit) => ({ jet: { configEdit: (c) => c.name === name && edit(c) } });
    const j1 = vmOf(path.join(tmp, "6"), "arm64", cfg("ep9", (c) => (c.version = "ep9 0.0.0; features jit; preset jitless")));
    assert.equal(j1.suites.d.mvp.word, 'no word: not fresh (jetstream.json: config ep9 build line is "features jit; preset jitless", not "features jit,rx1; preset jit" or "features jit; preset jit")');
    assert.equal(j1.suites.d.jitless.word, SIDE_WORD.above);
    // The jitless binary under the name ep9: ep9.commit is still the head, so only this check sees it.
    const j2 = vmOf(path.join(tmp, "7"), "arm64", cfg("ep9", (c) => (c.version = VERSION["ep9-jitless"])));
    assert.equal(j2.suites.d.mvp.word, 'no word: not fresh (jetstream.json: config ep9 build line is "features rx1; preset jitless", not "features jit,rx1; preset jit" or "features jit; preset jit")');
    const j3 = vmOf(path.join(tmp, "8"), "arm64", cfg("ep9-jitless", (c) => (c.build = { commit: H2, dirty: false })));
    assert.equal(j3.suites.d.jitless.word, "no word: not fresh (jetstream.json: config ep9-jitless names 89abcdef0123, not the head, clean)");
    assert.equal(j3.suites.d.mvp.word, SIDE_WORD.above);
    // The binary of the cross run is dirty (run.mjs then writes commit.ep9 null): both reasons.
    const k = vmOf(path.join(tmp, "9"), "arm64", { cross: { buildDirty: true } });
    assert.equal(k.suites.a.mvp.word, "no word: not fresh (cross-jit.json: commit.ep9 is null, not the head; cross-jit.json: the ep9 binary names 0123456789ab dirty)");
    // Historical RX0 build lines remain fresh alongside RX1 default lines; rx0/ic-stats/mismatched presets fail.
    const rx0Hist = vmOf(path.join(tmp, "10"), "arm64", {
      cross: { line: "features jit; preset jit" },
      jitless: { line: "features none; preset jitless" },
      jet: {
        configEdit: (c) => {
          if (c.name === "ep9") c.version = "ep9 0.0.0; features jit; preset jit";
          if (c.name === "ep9-jitless") c.version = "ep9 0.0.0; features none; preset jitless";
        },
      },
    });
    assert.deepEqual(rx0Hist.fresh, []);
    assert.equal(rx0Hist.suites.a.mvp.word, SIDE_WORD.above);
    assert.equal(rx0Hist.suites.d.jitless.word, SIDE_WORD.above);
    const badRx0 = vmOf(path.join(tmp, "11"), "arm64", {
      cross: { line: "features jit,rx0; preset jit" },
      jitless: { line: "features rx0; preset jitless" },
    });
    assert.equal(badRx0.fresh.length, 2);
    assert.ok(isBuildLine(BUILD_LINES.jit[0], "jit") && isBuildLine(BUILD_LINES.jit[1], "jit"));
    assert.ok(isBuildLine(BUILD_LINES.jitless[0], "jitless") && isBuildLine(BUILD_LINES.jitless[1], "jitless"));
    assert.ok(!isBuildLine("features jit,rx0; preset jit", "jit"));
    assert.ok(!isBuildLine("features rx0; preset jitless", "jitless"));
    assert.ok(!isBuildLine("features rx1; preset jit", "jit"));
    assert.ok(!isBuildLine("features jit,rx1; preset jitless", "jitless"));
  });
});

test("12: a NOT-PREREG line in meta.json gives no word (test run)", T, () => {
  withTmp((tmp) => {
    const v = vmOf(tmp, "arm64", { meta: { notPrereg: ["REPS=1 (prereg 3)"] } });
    for (const id of ["a", "b", "c", "e"]) assert.equal(v.suites[id].mvp.word, "no word: test run (NOT-PREREG)");
    assert.match(renderText(readAll({ dirs: [{ vm: "arm64", dir: path.join(tmp, "arm64") }] }, { names: M2 })), /^NOT-PREREG: REPS=1 \(prereg 3\)$/m);
  });
});

test("13: 2 dirs of 2 heads or of 2 job sha256 are a usage error", T, () => {
  withTmp((tmp) => {
    const x = fullDir(path.join(tmp, "a"), "x64");
    const y = fullDir(path.join(tmp, "a"), "arm64", { meta: { head: H2 } });
    assert.throws(() => readAll({ dirs: [{ vm: "x64", dir: x }, { vm: "arm64", dir: y }] }, { names: M2 }), (e) => e instanceof UsageError && /2 heads/.test(e.message));
    const z = fullDir(path.join(tmp, "b"), "arm64", { meta: { job: "b".repeat(64) } });
    assert.throws(() => readAll({ dirs: [{ vm: "x64", dir: x }, { vm: "arm64", dir: z }] }, { names: M2 }), (e) => e instanceof UsageError && /2 jobs/.test(e.message));
    const w = fullDir(path.join(tmp, "c"), "arm64", { meta: { vm: "x64" } });
    assert.throws(() => loadDir("arm64", w), /meta.json is of the VM "x64"/);
  });
});

test("14: 10 cells faster with T1 not built: MVP-1 OPEN (10 of 10 cells faster)", T, () => {
  withTmp((tmp) => {
    const dirs = ["x64", "arm64"].map((vm) => ({ vm, dir: fullDir(tmp, vm) }));
    const r = readAll({ dirs }, { names: M2 });
    assert.equal(r.mvp1.k, 10);
    assert.equal(r.mvp1.line, "MVP-1 OPEN (10 of 10 cells faster)");
    assert.deepEqual(r.mvp1.reasons, ["x64: T1 not built (W1-7 not on the line); MD-5 needs T1 on in the ep9 cells", "arm64: T1 not built (W1-7 not on the line); MD-5 needs T1 on in the ep9 cells"]);
    assert.equal(r.vms[0].suites.a.t1, "not built (W1-7 not on the line)");
    assert.equal(r.vms[0].suites.e.t1, "ep9rt runs T0 until the S6 join (MD-12)");
    assert.equal(r.exit, 0);
  });
});

test("15: 10 cells faster, T1 on, 7 reps: MVP-1 MET (VM, provisional)", T, () => {
  withTmp((tmp) => {
    const dirs = ["x64", "arm64"].map((vm) => ({ vm, dir: fullDir(tmp, vm, { meta: { t1: "--t1" } }) }));
    const r = readAll({ dirs }, { names: M2 });
    assert.equal(r.mvp1.line, "MVP-1 MET (VM, provisional)");
    assert.deepEqual(r.mvp1.reasons, []);
    const text = renderText(r);
    assert.match(text, /^MVP-1 MET \(VM, provisional\)$/m);
    assert.match(text, /^T1: on \(flag --t1\)\./m);
    // 3 reps never give MET (MD-4 needs 7).
    const t = path.join(tmp, "r3");
    const d3 = ["x64", "arm64"].map((vm) => ({ vm, dir: fullDir(t, vm, { meta: { t1: "--t1" }, jet: { reps: 3 } }) }));
    const r3 = readAll({ dirs: d3 }, { names: M2 });
    assert.equal(r3.mvp1.line, "MVP-1 OPEN (8 of 10 cells faster)");
    assert.ok(r3.mvp1.reasons.includes("x64: JetStream has 3 reps; MVP-1 needs 7 (MD-4)"));
    // Only the jitless build is not fresh (a wrong build line in cross-jitless.json): the 10 MVP cells
    // read faster, but the line is OPEN (MD-4: every part fresh).
    const tj = path.join(tmp, "jl");
    const dj = ["x64", "arm64"].map((vm) => ({ vm, dir: fullDir(tj, vm, { meta: { t1: "--t1" }, ...(vm === "x64" ? { jitless: { line: BUILD_LINE.jit } } : {}) }) }));
    const rj = readAll({ dirs: dj }, { names: M2 });
    assert.equal(rj.mvp1.k, 10);
    assert.equal(rj.mvp1.line, "MVP-1 OPEN (10 of 10 cells faster)");
    assert.deepEqual(rj.mvp1.reasons, ["x64: not fresh (1 reasons)"]);
  });
});

test("16: one dir: ... of 5 cells on arm64; x64 not read", T, () => {
  withTmp((tmp) => {
    const r = readAll({ dirs: [{ vm: "arm64", dir: fullDir(tmp, "arm64", { meta: { t1: "--t1" } }) }] }, { names: M2 });
    assert.equal(r.mvp1.line, "MVP-1 OPEN (5 of 5 cells on arm64; x64 not read)");
    assert.deepEqual(r.mvp1.reasons, ["x64 not read (MD-4: both VMs at one head)"]);
    assert.equal(words(r.vms).total, 5);
  });
});

test("17: the table has 51 rows; the slower counts, the ties and the worst row are beside it, not a line", T, () => {
  withTmp((tmp) => {
    // richards: the median is below 1.00 and the interval holds 1.00 (ranks 10, 22: 0.999 x [0.997, 1.003]).
    const ratio = (w) => (w === "octane-raytrace" ? 0.95 : w === "crypto" ? 1.001 : w === "richards" ? 0.999 : 1.2);
    const v = vmOf(tmp, "arm64", { cross: { ratio }, jet: { ratio: (name) => (M2.indexOf(name) < 10 ? 0.8 : 1.1) }, cells: { ratio: () => 0.9 } });
    assert.equal(v.rows.length, 51);
    assert.deepEqual(v.rows.map((r) => r.suite).join(""), `${"a".repeat(7)}${"b".repeat(8)}c${"d".repeat(34)}e`);
    const c = counts(v.rows);
    assert.equal(c.slower_median.n, 13);
    assert.deepEqual(c.slower_median.per, { a: 1, b: 1, c: 0, d: 10, e: 1 });
    assert.equal(c.slower_whole.n, 12);
    assert.deepEqual(c.slower_whole.per, { a: 1, b: 0, c: 0, d: 10, e: 1 });
    assert.equal(c.slower_median.n, c.slower_whole.n + 1, "richards is slower by the median, not by the whole interval");
    assert.deepEqual(c.holds_one.rows, ["b richards", "b crypto"]);
    assert.equal(v.rows.find((r) => r.row === "richards").word, "holds 1.00");
    assert.equal(c.worst.row, `d ${M2[0]}`);
    assert.equal(v.rows.find((r) => r.row === "crypto" && r.suite === "b").word, "holds 1.00");
    assert.equal(v.rows.find((r) => r.row === "octane-raytrace").word, "slower");
    assert.equal(v.rows.at(-1).word, "slower");
    const text = renderText(readAll({ dirs: [{ vm: "arm64", dir: path.join(tmp, "arm64") }] }, { names: M2 }));
    const lines = text.split("\n").filter((l) => /^(Slower rows|Rows whose|Worst row|Rows that fell)/.test(l));
    assert.equal(lines.length, 5);
    for (const l of lines) assert.ok(l.endsWith(NOT_A_LINE), l);
    assert.match(text, /^Slower rows by the median: 13 of 51 with a number \(a 1, b 1, c 0, d 10, e 1\) \(not a line, MD-1\)$/m);
    assert.match(text, /^Slower rows by the whole interval or range: 12 \(a 1, b 0, c 0, d 10, e 1\) \(not a line, MD-1\)$/m);
    assert.match(text, /^Worst row: d ai-astar 0\.8\d{3} \(not a line, MD-1\)$/m);
    assert.match(text, new RegExp(`^51 rows \\(${LABEL.replace(/[()]/g, "\\$&")};`, "m"));
  });
});

test("18: --last: a row 3% lower on the same host fell; 2 reads in a row on both VMs are named in the read row", T, () => {
  withTmp((tmp) => {
    const lastDirs = ["x64", "arm64"].map((vm) => ({ vm, dir: fullDir(path.join(tmp, "last"), vm) }));
    const last = readAll({ dirs: lastDirs }, { names: M2 });
    // Air fell in the last read on both VMs; Babylon on x64 only.
    for (const v of last.vms) v.fell = v.vm === "x64" ? ["d Air", "d Babylon"] : ["d Air"];
    const lastFile = path.join(tmp, "last.json");
    writeFileSync(lastFile, JSON.stringify(last));
    // Now: Air -3% on both VMs, Babylon -3% on x64 only, Basic -2.1% (fell) and Box2D -1.9% (not) on both.
    const now = { Air: 0.97, Basic: 0.979, Box2D: 0.981 };
    const ratioOf = (vm) => (name) => 1.2 * (now[name] ?? (vm === "x64" && name === "Babylon" ? 0.97 : 1));
    const dirs = ["x64", "arm64"].map((vm) => ({ vm, dir: fullDir(path.join(tmp, "now"), vm, { jet: { ratio: ratioOf(vm) } }) }));
    const r = readAll({ dirs, last: { x64: lastFile, arm64: lastFile } }, { names: M2 });
    for (const v of r.vms) {
      const row = (name) => v.rows.find((x) => x.suite === "d" && x.row === name);
      assert.ok(Math.abs(row("Air").change + 0.03) < 1e-9, String(row("Air").change));
      assert.equal(row("Air").fell, true);
      assert.ok(Math.abs(row("Basic").change + 0.021) < 1e-9, String(row("Basic").change));
      assert.equal(row("Basic").fell, true);
      assert.ok(Math.abs(row("Box2D").change + 0.019) < 1e-9, String(row("Box2D").change));
      assert.equal(row("Box2D").fell, false, "a fall of 1.9% is not a fall of more than 2%");
      assert.equal(row("Babylon").fell, v.vm === "x64");
    }
    const [x64, arm64] = r.vms;
    assert.deepEqual(x64.fell, ["d Air", "d Babylon", "d Basic"]);
    assert.deepEqual(x64.fell_twice, ["d Air", "d Babylon"]);
    assert.deepEqual(arm64.fell, ["d Air", "d Basic"]);
    assert.deepEqual(arm64.fell_twice, ["d Air"]);
    // R40 4.4: only a row that fell on both VMs in 2 reads in a row is named.
    assert.deepEqual(r.named, ["d Air"]);
    const text = renderText(r);
    assert.match(text, /^Rows that fell more than 2% since the last read: d Air, d Babylon, d Basic \(not a line, MD-1\)$/m);
    assert.match(text, /^Rows that fell more than 2% since the last read: d Air, d Basic \(not a line, MD-1\)$/m);
    assert.match(text, new RegExp(`^Rows that fell on both VMs in 2 reads in a row \\(${NAMED.replace(/[()]/g, "\\$&")}\\): d Air \\(not a line, MD-1\\)$`, "m"));
  });
});

test("18b: a cross row read on its gross ratio (net invalid) in this read or the last one shows its change, but never falls and is not named", T, () => {
  withTmp((tmp) => {
    const W = "octane-richards";
    const KEY = `a ${W}`;
    const VMS2 = ["x64", "arm64"];
    // W at net ratio r, the rest at 1.2. gross: one ep9 sample of W at 5 ms in round 8, below the
    // 10 ms empty script, so run.mjs analyze() finds W's net time <= 0 and reads W on its gross ratio
    // (net null, metric "gross"). The gross ratio holds the empty script: about (10 + 90 r) / 100.
    const readOf = (name, r, gross, lastFile) =>
      readAll({
        dirs: VMS2.map((vm) => ({ vm, dir: fullDir(path.join(tmp, name), vm, { cross: { ratio: (w) => (w === W ? r : 1.2), ep9Ms: gross ? (w, round, ms) => (w === W && round === 8 ? 5 : ms) : null } }) })),
        ...(lastFile ? { last: { x64: lastFile, arm64: lastFile } } : {}),
      }, { names: M2 });
    // A last read in which W fell on both VMs (its own fell list); edit changes it before the write.
    const save = (name, r, edit = () => {}) => {
      for (const v of r.vms) v.fell = [KEY];
      edit(r);
      const f = path.join(tmp, `${name}.json`);
      writeFileSync(f, JSON.stringify(r));
      return f;
    };
    const rowW = (r, vm) => r.vms.find((v) => v.vm === vm).rows.find((x) => x.suite === "a" && x.row === W);
    const namedLine = (names) => new RegExp(`^Rows that fell on both VMs in 2 reads in a row \\(${NAMED.replace(/[()]/g, "\\$&")}\\): ${names} \\(not a line, MD-1\\)$`, "m");
    const netLast = save("net-last", readOf("last-n", 1.5, false));
    // Control: net 1.5 -> net 1.45, a real fall of 3.3% on both VMs: FELL, and named.
    const ctl = readOf("ctl", 1.45, false, netLast);
    for (const vm of VMS2) {
      assert.ok(Math.abs(rowW(ctl, vm).change - (1.45 / 1.5 - 1)) < 1e-6, String(rowW(ctl, vm).change));
      assert.equal(rowW(ctl, vm).fell, true, vm);
    }
    assert.deepEqual(ctl.named, [KEY]);
    // The net speed of W is still 1.5, but this read has W on its gross ratio: the change shows, no fall.
    const now = readOf("now", 1.5, true, netLast);
    for (const vm of VMS2) {
      const x = rowW(now, vm);
      assert.match(x.kind, /, gross \(net invalid\)$/);
      assert.ok(x.change < -0.02 && x.change > -0.05, String(x.change));
      assert.equal(x.fell, null, `${vm}: a gross ratio against a net one is no fall (change ${x.change})`);
      assert.equal(x.metric, "gross");
      const v = now.vms.find((y) => y.vm === vm);
      assert.ok(!v.fell.includes(KEY), `${vm} fell ${v.fell}`);
      assert.deepEqual(v.fell_twice, []);
    }
    assert.deepEqual(now.named, []);
    assert.match(renderText(now), namedLine("none"));
    assert.match(renderText(now), /^\| a \| octane-richards \| .* \| -3\.\d% \| - \|$/m);
    // The reverse: the last read had W on its gross ratio (about 1.45), this one has net 1.4.
    const grossLast = save("gross-last", readOf("last-g", 1.5, true));
    // An old last read (no metric field in its rows): the gross row is found by the end of its kind.
    const oldLast = save("old-last", readOf("last-o", 1.5, true), (r) => {
      for (const v of r.vms) for (const x of v.rows) delete x.metric;
    });
    for (const [what, f] of [["gross last read", grossLast], ["old gross last read", oldLast]]) {
      const q = readOf(`rev-${path.basename(f, ".json")}`, 1.4, false, f);
      for (const vm of VMS2) {
        const x = rowW(q, vm);
        assert.ok(x.change < -0.02, `${what} ${vm} ${x.change}`);
        assert.equal(x.fell, null, `${what} ${vm}: a net ratio against a gross one is no fall (change ${x.change})`);
      }
      assert.deepEqual(q.named, [], what);
    }
  });
});

test("19: --last on another CPU and --last-jetstream (config jitless): the change is information, no fell flag", T, () => {
  withTmp((tmp) => {
    const last = readAll({ dirs: [{ vm: "arm64", dir: fullDir(path.join(tmp, "last"), "arm64", { meta: { cpu: "another cpu" } }) }] }, { names: M2 });
    const lastFile = path.join(tmp, "last.json");
    writeFileSync(lastFile, JSON.stringify(last));
    const dir = fullDir(path.join(tmp, "now"), "arm64", { jet: { ratio: (name) => (name === "Air" ? 1.2 * 0.9 : 1.2) } });
    const r = readAll({ dirs: [{ vm: "arm64", dir }], last: { arm64: lastFile } }, { names: M2 });
    const air = r.vms[0].rows.find((x) => x.row === "Air");
    assert.ok(air.change < -0.09);
    assert.equal(air.fell, null);
    assert.equal(r.vms[0].last.info_only, true);
    assert.equal(r.vms[0].last.same_host, false);
    // The same CPU name, but another platform or arch: another host too.
    for (const [k, x] of [["platform", "darwin"], ["arch", "x86_64"]]) {
      const l = readAll({ dirs: [{ vm: "arm64", dir: fullDir(path.join(tmp, `last-${k}`), "arm64") }] }, { names: M2 });
      l.vms[0].host[k] = x;
      const f = path.join(tmp, `last-${k}.json`);
      writeFileSync(f, JSON.stringify(l));
      const q = readAll({ dirs: [{ vm: "arm64", dir }], last: { arm64: f } }, { names: M2 });
      assert.equal(q.vms[0].last.same_host, false, k);
      assert.equal(q.vms[0].rows.find((y) => y.row === "Air").fell, null, k);
    }
    const js = path.join(tmp, "eia.json");
    writeFileSync(js, JSON.stringify(fakeJet({ reps: 3, nodeName: "jitless", ratio: () => 0.6 })));
    const q = readAll({ dirs: [{ vm: "arm64", dir }], lastJetstream: { arm64: js } }, { names: M2 });
    const v = q.vms[0];
    assert.equal(v.last.kind, "jetstream");
    assert.deepEqual(v.last.configs, { ep9: "ep9", node: "jitless" });
    assert.ok(Math.abs(v.last.list.geomean_of_medians - 0.6) < 0.01);
    const b = v.rows.find((x) => x.row === "Babylon");
    assert.ok(Math.abs(b.change - 1) < 0.02, String(b.change));
    assert.equal(b.fell, null);
    assert.equal(v.rows.find((x) => x.suite === "a").last, null);
    assert.match(renderText(q), /^Rows that fell more than 2%: not read \(the last read is information only/m);
  });
});

test("20: d8 13.8 absent and present", T, () => {
  withTmp((tmp) => {
    const a = vmOf(path.join(tmp, "a"), "arm64");
    assert.equal(a.suites.a.d8, null);
    const ta = renderText(readAll({ dirs: [{ vm: "arm64", dir: path.join(tmp, "a", "arm64") }] }, { names: M2 }));
    assert.match(ta, /\| not present: no arm64 d8 13\.8 build \|/);
    const d8 = { present: true, version: "13.8.258.54", tarball_sha256: "6535a7026063aa51eaac6da268a7bc9299a37fd30336a0c2e619c33eb74b2522" };
    const p = vmOf(path.join(tmp, "p"), "x64", {
      meta: { d8 },
      cross: { comparators: ["node-jitless", "d8-jitless"], ratio: (w, c) => (c === "d8-jitless" ? 1.5 : 1.2) },
      jet: { cfgs: ["ep9", "ep9-jitless", "node-jitless", "d8-138"] },
    });
    assert.ok(Math.abs(p.suites.a.d8.value - 1.5) < 0.01);
    assert.ok(Math.abs(p.suites.d.d8.value - 1.5) < 0.01);
    assert.ok(Math.abs(p.rows[0].d8 - 1.5) < 0.01);
    assert.equal(p.suites.a.mvp.word, SIDE_WORD.above, "d8 is beside: it changes no word");
    const tp = renderText(readAll({ dirs: [{ vm: "x64", dir: path.join(tmp, "p", "x64") }] }, { names: M2 }));
    assert.match(tp, /\| 1\.5\d{3} \[1\.\d{4}-1\.\d{4}\] ep9 faster \|/);
    assert.match(tp, /d8 13\.8: present \(13\.8\.258\.54, tarball sha256 6535a7026063\)/);
  });
});

test("21: the CLI: exit 0 written, 1 a suite incomplete, 2 a usage error", T, () => {
  withTmp((tmp) => {
    const cli = (...args) => spawnSync(process.execPath, [READ, ...args], { encoding: "utf8", timeout: 20000 });
    const out = (n) => ["--json", path.join(tmp, `${n}.json`), "--txt", path.join(tmp, `${n}.txt`)];
    const full = fullDir(path.join(tmp, "full"), "arm64");
    const r0 = cli("--dir", `arm64=${full}`, ...out("r0"));
    assert.equal(r0.status, 0, r0.stderr);
    assert.equal(JSON.parse(readFileSync(path.join(tmp, "r0.json"), "utf8")).schema, "ep9-mvp1/v1");
    assert.equal(readFileSync(path.join(tmp, "r0.txt"), "utf8"), r0.stdout);
    const part = fullDir(path.join(tmp, "part"), "arm64", { skip: ["sb.json"] });
    const r1 = cli("--dir", `arm64=${part}`, ...out("r1"));
    assert.equal(r1.status, 1, r1.stderr);
    assert.match(r1.stdout, /^\| \(e\) URL loop S-B \| - \| - \| no word: incomplete \(no sb\.json\) \|/m);
    assert.ok(existsSync(path.join(tmp, "r1.json")));
    const r2 = cli("--dir", `arm64=${full}`, "--bogus", ...out("r2"));
    assert.equal(r2.status, 2);
    assert.match(r2.stderr, /^read\.mjs: unknown option --bogus$/m);
    assert.ok(!existsSync(path.join(tmp, "r2.json")));
    const other = fullDir(path.join(tmp, "other"), "x64", { meta: { head: H2 } });
    assert.equal(cli("--dir", `arm64=${full}`, "--dir", `x64=${other}`, ...out("r3")).status, 2);
    const help = cli("--help");
    assert.equal(help.status, 0);
    assert.match(help.stdout, /^The MVP-1 reader/);
  });
});

test("22: a void kernel row voids its cross suite (P10: per kernel), on a VM run and on a gate-host run", T, () => {
  const noisy = (name) => (w) => (w === name ? 0.12 : 0.003);
  const res = fakeCross({ jitterOf: noisy("octane-richards") });
  const row = res.M.ratios.find((x) => x.workload === "octane-richards");
  assert.equal(row.void, true);
  const want = `no word: void (kernel octane-richards: IQR ${row.net.iqrPct.toFixed(1)}% > 5% (P10 per kernel))`;
  const a = crossSuite(res, "a");
  assert.ok(a.iqrPct < 5, `the per-round geomean alone is not void (${a.iqrPct})`);
  assert.equal(suiteWord(a).word, want);
  assert.equal(suiteWord(crossSuite(res, "c")).word, SIDE_WORD.above, "the kernel is not in (c)");
  // A gate-host run (not provisional): reading() names the row "not valid"; that is the void, not "incomplete".
  const g = fakeCross({ jitterOf: noisy("octane-richards"), gateHost: true });
  assert.equal(g.provisional, false);
  assert.equal(suiteWord(crossSuite(g, "a")).word, want);
  // (b) and its 7 gate kernels beside.
  const b = crossSuite(fakeCross({ jitterOf: noisy("richards") }), "b");
  assert.match(suiteWord(b).word, /^no word: void \(kernel richards: IQR \d+\.\d% > 5% \(P10 per kernel\)\)$/);
  assert.deepEqual(b.beside.voids, b.voids);
  withTmp((tmp) => {
    const v = vmOf(tmp, "arm64", { cross: { jitterOf: noisy("octane-richards") } });
    assert.equal(v.suites.a.mvp.word, want);
    assert.equal(v.suites.a.jitless.word, want);
    assert.equal(v.rows.find((r) => r.row === "octane-richards").word, `void (IQR ${row.net.iqrPct.toFixed(1)}% > 5%)`);
  });
});

test("23: a reading() reason that is not information makes the suite incomplete, also with a number; exit 1", T, () => {
  const res = fakeCross();
  for (const w of res.workloads) if (V8V7_8.includes(w.name)) w.harness = "stub";
  const b = crossSuite(res, "b");
  assert.ok(b.value != null);
  assert.equal(suiteWord(b).word, `no word: incomplete (harness is not base for ${V8V7_8.map((w) => `${w} (stub)`).join(", ")})`);
  assert.equal(suiteWord(crossSuite(res, "a")).word, SIDE_WORD.above);
  withTmp((tmp) => {
    const dir = fullDir(tmp, "arm64");
    const f = path.join(dir, "cross-jit.json");
    const j = JSON.parse(readFileSync(f, "utf8"));
    for (const w of j.workloads) if (w.name === TS_WORKLOAD) w.harness = "stub";
    writeFileSync(f, JSON.stringify(j));
    const r = readAll({ dirs: [{ vm: "arm64", dir }] }, { names: M2 });
    assert.ok(r.vms[0].suites.c.mvp.value != null);
    assert.equal(r.vms[0].suites.c.mvp.word, `no word: incomplete (harness is not octane-base for ${TS_WORKLOAD} (stub))`);
    assert.deepEqual(r.incomplete, ["arm64 (c)"]);
    assert.equal(r.exit, 1);
    assert.match(renderText(r), /^Exit 1: a suite of the MVP build is incomplete \(arm64 \(c\)\)\.$/m);
  });
});

test("24: the rows named in the read row are not read when a VM has no last read or an information-only one", T, () => {
  withTmp((tmp) => {
    const dirs = ["x64", "arm64"].map((vm) => ({ vm, dir: fullDir(path.join(tmp, "now"), vm, { jet: { ratio: (name) => (name === "Air" ? 1.2 * 0.97 : 1.2) } }) }));
    const line = (r) => renderText(r).split("\n").find((l) => l.startsWith("Rows that fell on both VMs"));
    const head = `Rows that fell on both VMs in 2 reads in a row (${NAMED}):`;
    const none = readAll({ dirs }, { names: M2 });
    assert.equal(none.named, null);
    assert.equal(line(none), `${head} not read (x64: no last read; arm64: no last read) ${NOT_A_LINE}`);
    const js = path.join(tmp, "eia.json");
    writeFileSync(js, JSON.stringify(fakeJet({ reps: 3, nodeName: "jitless" })));
    const both = readAll({ dirs, lastJetstream: { x64: js, arm64: js } }, { names: M2 });
    assert.equal(both.named, null);
    assert.equal(line(both), `${head} not read (x64: information only; arm64: information only) ${NOT_A_LINE}`);
    // x64 has an earlier MVP-1 read in which Air fell; arm64 has only a run.mjs JSON (CP-1 can see this).
    const last = readAll({ dirs: ["x64", "arm64"].map((vm) => ({ vm, dir: fullDir(path.join(tmp, "last"), vm) })) }, { names: M2 });
    for (const v of last.vms) v.fell = ["d Air"];
    const lastFile = path.join(tmp, "last.json");
    writeFileSync(lastFile, JSON.stringify(last));
    const mixed = readAll({ dirs, last: { x64: lastFile }, lastJetstream: { arm64: js } }, { names: M2 });
    assert.deepEqual(mixed.vms[0].fell_twice, ["d Air"]);
    assert.equal(mixed.vms[1].last.info_only, true);
    assert.equal(mixed.named, null);
    assert.equal(line(mixed), `${head} not read (arm64: information only) ${NOT_A_LINE}`);
    // One dir: no such line.
    assert.equal(line(readAll({ dirs: [dirs[0]] }, { names: M2 })), undefined);
  });
});

test("25: no sb.json and no sblist.json: (e) is incomplete, each reason once; no sblist.json alone: incomplete, exit 1", T, () => {
  withTmp((tmp) => {
    const v = vmOf(path.join(tmp, "a"), "arm64", { skip: ["sb.json", "sblist.json"] });
    assert.equal(v.suites.e.mvp.word, "no word: incomplete (no sb.json; no sblist.json)");
    assert.equal(v.suites.e.jitless.word, "no word: incomplete (no sb.json; no sblist.json)");
    const dir = fullDir(path.join(tmp, "b"), "arm64", { skip: ["sblist.json"] });
    const r = readAll({ dirs: [{ vm: "arm64", dir }] }, { names: M2 });
    assert.ok(r.vms[0].suites.e.mvp.value != null);
    assert.equal(r.vms[0].suites.e.mvp.word, "no word: incomplete (no sblist.json)");
    assert.equal(r.vms[0].suites.e.jitless.word, "no word: incomplete (no sblist.json)");
    assert.deepEqual(r.incomplete, ["arm64 (e)"]);
    assert.equal(r.exit, 1);
  });
});

test("26: a node other than v24.22.1 in meta.json is not the comparator of MD-3: a test run, no word", T, () => {
  withTmp((tmp) => {
    const v = vmOf(tmp, "arm64", { meta: { nodeVersion: "v26.1.0", t1: "--t1" } });
    assert.deepEqual(v.not_prereg, ["node v26.1.0 in meta.json, not v24.22.1 (the comparator of MD-3)"]);
    for (const id of ["a", "b", "c", "d", "e"]) assert.equal(v.suites[id].mvp.word, "no word: test run (NOT-PREREG)", id);
    const r = readAll({ dirs: [{ vm: "arm64", dir: path.join(tmp, "arm64") }] }, { names: M2 });
    assert.ok(r.mvp1.reasons.includes("arm64: test run (NOT-PREREG)"));
    assert.match(renderText(r), /^NOT-PREREG: node v26\.1\.0 in meta\.json, not v24\.22\.1 \(the comparator of MD-3\)$/m);
  });
});

test("parseArgs: the options and their errors", T, () => {
  const o = parseArgs(["--dir", "x64=/a", "--dir", "arm64=/b", "--last", "x64=/l.json", "--last-jetstream", "arm64=/j.json", "--json", "/o.json", "--txt", "/o.txt"]);
  assert.deepEqual(o.dirs, [{ vm: "x64", dir: "/a" }, { vm: "arm64", dir: "/b" }]);
  assert.deepEqual(o.last, { x64: "/l.json" });
  assert.deepEqual(o.lastJetstream, { arm64: "/j.json" });
  for (const [argv, re] of [
    [[], /--dir/],
    [["--dir", "x86=/a", "--json", "j", "--txt", "t"], /x64\|arm64/],
    [["--dir", "x64=/a", "--dir", "x64=/b", "--json", "j", "--txt", "t"], /given twice/],
    [["--dir", "x64=/a", "--json", "j"], /--txt/],
    [["--dir", "x64=/a", "--last", "arm64=/l", "--json", "j", "--txt", "t"], /no --dir arm64/],
    [["--dir", "x64=/a", "--last", "x64=/l", "--last-jetstream", "x64=/j", "--json", "j", "--txt", "t"], /not both/],
    [["--dir"], /needs a value/],
  ]) assert.throws(() => parseArgs(argv), (e) => e instanceof UsageError && re.test(e.message), JSON.stringify(argv));
});

test("compare and rowsTable: no last read gives no change; a missing part leaves its rows incomplete", T, () => {
  withTmp((tmp) => {
    const d = loadDir("arm64", fullDir(tmp, "arm64", { skip: ["jetstream.json"] }));
    const v = readVm(d, { names: M2 });
    assert.equal(v.suites.d.mvp.word, "no word: incomplete (no jetstream.json)");
    const rows = rowsTable(v, d, M2);
    assert.equal(rows.filter((r) => r.suite === "d" && r.word === "incomplete").length, 34);
    const c = compare(rows, null, v.host);
    assert.equal(c.rows, rows);
    assert.deepEqual(c.fell, []);
  });
});
