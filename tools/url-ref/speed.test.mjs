// The runner and reader of the URL speed read (speed.mjs) on made-up runs: the line parsers, the
// orders, the S-B list filter, the readings and words, and sa, cells and counts end to end with
// fake engines and a fake valgrind (no URL data, no timing). The A-1 split (R39 ticket A-1): the
// modes, --engine-modes, analyzeSplit, the closure word, the summary block, and the modes of the
// real url-new.js on this node (made-up URLs; the check lines only, no timing). The A-2 probes
// (R39 ticket A-2, NA1-NA9): the modes j6-j16, analyzeResidual (the parts, the A-2 closure, the
// twin bounds, the P2 words), the identity per round, the summary block, j6-j16 of the real
// url-new.js on this node (plain and --jitless; the bench modes with a stand-in ep9UrlBench), the
// keys of the dict twin's prototype against url_basics.out, and the loop bookkeeping in each term.
// The A-2 classes read (phase P2, NB1-NB5): analyzeClasses on a made-up run of 4 url.js variants
// (the falls, the bounds, the d words, K1, K2, the keep words, the total, S-B and its fall), its
// UsageErrors (also a kind in 2 variants), a "+" kind that sums the bounds, the summary block
// (also end to end), and a measured K1 or K2 failure next to a cell with no number. The A-3 read
// (R39 ticket A-3, NV1-NV6): the mode s4n, analyzeVm on a made-up run of 3 engine variants
// (share9, the falls, the d words, K1, K2, the keep words, the total and its net d, S-B and its
// fall), its UsageErrors, a "+" kind (a confirm variant), a measured rise next to a missing cell
// and a fix variant, the summary block (also end to end), and s4n of the real url-new.js on this
// node.
//   node --test tools/url-ref/speed.test.mjs
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

import {
  A2_MODES,
  A2_WHAT,
  A3_MODES,
  ALL_MODES,
  analyzeCells,
  analyzeClasses,
  analyzeResidual,
  analyzeSa,
  analyzeSplit,
  analyzeVm,
  aimWord,
  BAR_COMPARATOR,
  barWord,
  BENCH_MODES,
  BOUND_KINDS,
  cachegrindIr,
  cellSchedule,
  cellSeries,
  CLOSURE_BOUND,
  closureWord,
  cmdCells,
  cmdCounts,
  cmdSa,
  CLASS_CELLS,
  CLASS_STEPS,
  dhatTotals,
  dWord,
  LABEL,
  MODES,
  normalize,
  parseArgs,
  parseBenchLine,
  parseUrlNewNs,
  parseVariantKinds,
  passesFor,
  RESIDUAL_PARTS,
  residualSeries,
  rotate,
  saSchedule,
  saWord,
  sbFilter,
  scBarWord,
  SPLIT_MODES,
  SPLIT_NOTES,
  SPLIT_WHAT,
  splitSeries,
  STEP_MODES,
  summarize,
  takeWord,
  UsageError,
  VM_API,
  VM_CELLS,
  VM_KINDS,
} from "./speed.mjs";
import { verdict } from "../bench/lib/stats.mjs";

const LINE = "URLBENCH impl=ada-4.0.0 urls=9 bytes=863 passes=20 warmup=1 ok=9 hrefbytes=863 ns=12345";

test("the tool lines", () => {
  const b = parseBenchLine(`SIMD x\n${LINE}\n`);
  assert.equal(b.impl, "ada-4.0.0");
  assert.equal(b.ns, 12345);
  assert.equal(b.warmup, 1);
  assert.throws(() => parseBenchLine(`${LINE}\n${LINE}`), /want 1/);
  assert.throws(() => parseBenchLine(LINE.replace(" ok=9", "")), /ok is not a count/);
  assert.throws(() => parseBenchLine(LINE.replace("ns=12345", "ns=1.5")), /ns is not a count/);
  assert.equal(parseUrlNewNs("x\nurl-new ns=42\n"), 42);
  assert.throws(() => parseUrlNewNs("url-new ns=\n"));
  assert.equal(cachegrindIr("desc: x\ncmd: y\nevents: Ir\nfl=a\n1 2\nsummary: 98765\n"), 98765);
  assert.equal(cachegrindIr("events: Dr Ir\nsummary: 5 77\n"), 77);
  assert.throws(() => cachegrindIr("events: Dr\nsummary: 5\n"), /no Ir/);
  assert.deepEqual(dhatTotals("==1== Total:     1,234 bytes in 56 blocks\n"), { bytes: 1234, blocks: 56 });
  assert.throws(() => dhatTotals("==1== nothing"));
  assert.equal(normalize("a\r\nb \n"), "a\nb");
  assert.equal(passesFor(2_000_000, 100_025), 20);
  assert.equal(passesFor(5, 9), 1);
});

test("the orders: every run once per round, each side in each position equally", () => {
  assert.deepEqual(rotate([1, 2, 3], 4), [2, 3, 1]);
  const sets = ["ds1", "ds2", "ds3", "ds4"];
  const sides = ["ep9_url", "ada-4.0.0", "ada-4.1.1"];
  const plan = saSchedule(sets, sides, 12);
  assert.equal(plan.length, 12 * 4 * 3);
  for (const set of sets) {
    const pos = new Map();
    for (let r = 0; r < 12; r++) {
      const order = plan.filter((p) => p.round === r && p.set === set).map((p) => p.side);
      assert.deepEqual([...order].sort(), [...sides].sort());
      order.forEach((s, i) => pos.set(`${s}@${i}`, (pos.get(`${s}@${i}`) ?? 0) + 1));
    }
    for (const n of pos.values()) assert.equal(n, 4);
  }
  // The set order moves too: each set goes first in 3 of the 12 rounds.
  const firsts = Array.from({ length: 12 }, (_, r) => plan.find((p) => p.round === r).set);
  for (const set of sets) assert.equal(firsts.filter((f) => f === set).length, 3);
  const cells = cellSchedule(["a", "b", "c"], 3).map((c) => c.cell).join("");
  assert.equal(cells, "abcbcacab");
});

test("the S-B list keeps the lines both engines parse to one href", () => {
  const { kept, drop } = sbFilter(["u1", "u2", "u3", "u4"], ["h1", "fail", "h3", "h4"], ["h1", "fail", "fail", "x4"]);
  assert.deepEqual(kept, ["u1"]);
  assert.deepEqual(drop, { fail_node: [2], fail_ep9rt_only: [3], differ: [4] });
  assert.throws(() => sbFilter(["u1"], [], ["h1"]), /dump lengths/);
});

/** A made-up sa run: ns per entry of ada = 100 (x the set's base), ep9 = ada x k[set] x a small
 * spread; warm-up rounds hold wild values that must not count. */
function fakeSa(k, rounds = 31) {
  const sets = Object.keys(k).map((id) => ({ id, urls: 10, bytes: 100, withBase: 0, file: `${id}.hex` }));
  const sides = ["ep9_url", "ada-4.0.0", "ada-4.1.1"];
  const samples = [];
  for (let r = 0; r < rounds + 1; r++) {
    for (const [si, set] of sets.entries()) {
      for (const side of sides) {
        const spread = 1 + ((r * 7 + si) % 5) / 1000;
        const ada = 100 * (si + 1) * 10 * 20;
        const ns = r === 0 ? 1e12 : side === "ep9_url" ? ada * k[set.id] * spread : side === "ada-4.1.1" ? ada * 0.9 : ada;
        samples.push({ round: r, warmup: r === 0, set: set.id, side, urls: 10, bytes: 100, passes: 20, ok: 10, hrefbytes: 90, ns });
      }
    }
  }
  return { schema: "ep9-urlspeed/v1", kind: "sa", sets, sides, rounds, warmup_rounds: 1, parses: 200, cpu: null, samples };
}

test("S-A: the paired ratios per set, the per-round geomean, the words", () => {
  const sa = fakeSa({ ds1: 0.9, ds2: 0.95, ds3: 0.98, ds4: 0.97 });
  const a = analyzeSa(sa, "ada-4.0.0");
  assert.equal(a.sets.length, 4);
  assert.ok(Math.abs(a.sets[0].median - 0.9 * 1.002) < 1e-9);
  assert.equal(a.sets[0].n, 31);
  assert.deepEqual(a.sets[0].ranks, [10, 22]);
  assert.equal(a.word, "aim met");
  const b = analyzeSa(sa, "ada-4.1.1");
  assert.ok(Math.abs(b.sets[0].median - (0.9 * 1.002) / 0.9) < 1e-9);
  assert.equal(b.word, "aim not met"); // geomean above 1.00
  assert.equal(analyzeSa(fakeSa({ ds1: 0.8, ds2: 1.2 }), "ada-4.0.0").word, "aim not met"); // a set above 1.10
  assert.equal(analyzeSa(fakeSa({ ds1: 0.998, ds2: 0.998 }), "ada-4.0.0").word, "marginal (an interval contains its aim line)");
  const short = fakeSa({ ds1: 0.9 });
  short.samples = short.samples.filter((s) => !(s.round === 5 && s.side === "ada-4.0.0"));
  assert.throws(() => analyzeSa(short, "ada-4.0.0"), /30 of 31/);
  const v = (side, extra = {}) => ({ side, void: false, ...extra });
  assert.equal(saWord(v("below"), [v("below", { void: true })]), "no word (void: IQR above 5%, the host was not quiet)");
  assert.equal(saWord(v("insufficient data"), []), "no word (too few rounds)");
  assert.equal(aimWord(v("below")), "aim met");
  assert.equal(aimWord(v("above")), "aim not met");
  assert.equal(aimWord(v("marginal")), "marginal (the interval contains the aim line)");
});

test("S-A: no word when the 2 sides' ok/hrefbytes differ on a set (checked first)", () => {
  const sa = fakeSa({ ds1: 0.9, ds2: 0.95 });
  for (const s of sa.samples) if (s.set === "ds2" && s.side === "ep9_url") s.ok = 9;
  const a = analyzeSa(sa, "ada-4.0.0");
  assert.equal(a.word, "no word (outputs differ on ds2: 9/90 vs 10/90)");
  assert.deepEqual(a.sets.map((s) => s.outputs_differ), [false, true]);
  assert.match(summarize({ sa }).text, /^ {2}word: no word \(outputs differ on ds2: 9\/90 vs 10\/90\) /m);
  // One measured sample of one comparator differs: no word for that comparator only.
  const one = fakeSa({ ds1: 0.9 });
  one.samples.find((s) => !s.warmup && s.side === "ada-4.1.1").hrefbytes = 91;
  assert.equal(analyzeSa(one, "ada-4.0.0").word, "aim met");
  assert.equal(analyzeSa(one, "ada-4.1.1").word, "no word (outputs differ on ds1: 10/90 vs 10/91,10/90)");
  // Before the void rule; a warm-up sample is not read.
  const noisy = fakeSa({ ds1: 0.9 });
  for (const s of noisy.samples) if (s.side === "ep9_url" && s.round % 2) s.ns *= 1.5;
  assert.match(analyzeSa(noisy, "ada-4.0.0").word, /^no word \(void/);
  for (const s of noisy.samples) if (s.side === "ep9_url") s.hrefbytes = 80;
  assert.equal(analyzeSa(noisy, "ada-4.0.0").word, "no word (outputs differ on ds1: 10/80 vs 10/90)");
  const warm = fakeSa({ ds1: 0.9 });
  warm.samples.find((s) => s.warmup && s.side === "ep9_url").ok = 1;
  assert.equal(analyzeSa(warm, "ada-4.0.0").word, "aim met");
});

test("S-A CHECK: read from every measured sample, as the word; a later mismatch is not equal (values, rounds)", () => {
  const sa = fakeSa({ ds1: 0.9, ds2: 0.95 });
  // Round 20 of 1-31 (round 0 is the warm-up), not the first measured sample.
  sa.samples.find((s) => s.round === 20 && s.set === "ds2" && s.side === "ada-4.0.0").hrefbytes = 91;
  const { text, json } = summarize({ sa });
  const check = text.slice(text.indexOf("\nCHECK:")).split("\n");
  const line = (id) => check.find((l) => l.startsWith(`  ${id}  `));
  assert.equal(line("ds1"), "  ds1  ep9_url 10/90; ada-4.0.0 10/90; ada-4.1.1 10/90  (equal)");
  assert.doesNotMatch(line("ds2"), /\(equal\)/);
  assert.match(line("ds2"), /NOT equal/);
  assert.match(line("ds2"), /ada-4\.0\.0 10\/90 in rounds 1-19,21-31, 10\/91 in round 20;/);
  assert.match(line("ds2"), /ep9_url 10\/90 in rounds 1-31;/);
  // The same comparison drives the word: no word against ada-4.0.0, a word against ada-4.1.1.
  assert.equal(json.sa["ada-4.0.0"].word, "no word (outputs differ on ds2: 10/90 vs 10/90,10/91)");
  assert.equal(json.sa["ada-4.1.1"].word, "aim not met"); // a word (the fake 4.1.1 is faster)
  assert.deepEqual([json.sa_check.ds1.equal, json.sa_check.ds2.equal], [true, false]);
  assert.deepEqual(json.sa_check.ds2.sides["ada-4.0.0"].map((o) => [o.value, o.rounds.length]), [["10/90", 30], ["10/91", 1]]);
  // A side with one value that the other sides do not give: every round is named.
  const other = fakeSa({ ds1: 0.9 });
  for (const s of other.samples) if (s.side === "ep9_url") s.ok = 9;
  const t = summarize({ sa: other }).text;
  assert.match(t, /^ {2}ds1 {2}ep9_url 9\/90 in rounds 1-31; ada-4\.0\.0 10\/90 in rounds 1-31; ada-4\.1\.1 10\/90 in rounds 1-31 {2}\(NOT equal/m);
});

test("S-A': the bar word against ada 4.1.1 (medians at most 1.00), next to the S-A aim word", () => {
  assert.equal(BAR_COMPARATOR, "ada-4.1.1");
  // The fake ada-4.1.1 is 0.9 x ada-4.0.0, so ep9_url / ada-4.1.1 = k / 0.9 x a spread of 1.000-1.004.
  const met = analyzeSa(fakeSa({ ds1: 0.85, ds2: 0.88, ds3: 0.89, ds4: 0.86 }), "ada-4.1.1");
  assert.equal(barWord(met), "bar met");
  // Every set at a median of 1.002 (k = 0.9): above 1.00 by the median, though its interval holds 1.00.
  const edge = analyzeSa(fakeSa({ ds1: 0.9, ds2: 0.9 }), "ada-4.1.1");
  assert.ok(edge.sets.every((s) => s.median > 1 && s.median < 1.005));
  assert.equal(barWord(edge), "bar not met");
  // The geomean at most 1.00 but one set above: not met.
  const one = analyzeSa(fakeSa({ ds1: 0.7, ds2: 0.95 }), "ada-4.1.1");
  assert.ok(one.geomean.median <= 1 && one.sets[1].median > 1);
  assert.equal(barWord(one), "bar not met");
  // Every set at most 1.00 but the geomean above: not met (barWord reads the geomean median too).
  const fake = { sets: [{ set: "ds1", median: 0.99, outputs_differ: false }], geomean: { median: 1.01 } };
  assert.equal(barWord(fake), "bar not met");
  fake.geomean.median = 1.0;
  assert.equal(barWord(fake), "bar met"); // at most 1.00
  // Unequal work on a set: no bar word, as no S-A word.
  const differ = fakeSa({ ds1: 0.8, ds2: 0.8 });
  for (const s of differ.samples) if (s.set === "ds2" && s.side === "ada-4.1.1") s.hrefbytes = 91;
  assert.equal(barWord(analyzeSa(differ, "ada-4.1.1")), "no bar word (outputs differ on ds2)");
  // The summary: one bar line, in the S-A' block of ada-4.1.1; the S-A aim word of ada-4.0.0 stays.
  const { text, json } = summarize({ sa: fakeSa({ ds1: 0.85, ds2: 0.88 }) });
  assert.match(text, /^S-A {2}ep9_url::parse time per URL \/ ada-4\.0\.0 /m);
  assert.match(text, /^S-A' {2}ep9_url::parse time per URL \/ ada-4\.1\.1 /m);
  assert.doesNotMatch(text, /S-A also/);
  assert.match(text, /^ {2}bar \(route URL-PARSE-SPEED, the done line with the S-C ds4 word\): every set median and the geomean median at most 1\.00$/m);
  assert.equal(text.match(/^ {2}bar word: /gm).length, 1);
  assert.match(text, /^ {2}bar word: bar met \(provisional \(no gate host\)\)$/m);
  assert.match(text, /^ {2}word: aim met \(provisional \(no gate host\)\)$/m); // S-A against ada-4.0.0
  assert.match(text, /^ {2}word: aim met \(provisional \(no gate host\)\) \(the S-A aim form, information\)$/m);
  assert.equal(json.sa["ada-4.1.1"].bar.word, "bar met");
  assert.equal(json.sa["ada-4.0.0"].bar, undefined);
  // The S-A' block comes after the S-A block (the aim line is the first comparator's).
  assert.ok(text.indexOf("S-A'  ") > text.indexOf("S-A  "));
  assert.equal(text.match(/^ {2}aim: geomean over the data sets at most 1\.00, no set above 1\.10 \(G\)$/gm).length, 1);
  // A run with ada-4.1.1 as the only comparator: its block is S-A' with the aim line and the bar.
  const solo = fakeSa({ ds1: 0.85 });
  solo.sides = ["ep9_url", "ada-4.1.1"];
  solo.samples = solo.samples.filter((s) => s.side !== "ada-4.0.0");
  const t = summarize({ sa: solo }).text;
  assert.match(t, /^S-A' {2}ep9_url::parse time per URL \/ ada-4\.1\.1 /m);
  assert.match(t, /^ {2}aim: geomean over the data sets at most 1\.00/m);
  assert.match(t, /^ {2}bar word: bar met /m);
});

test("S-C: the ds4 word of the done line (ep9_url heap blocks per entry at most ada-4.1.1's)", () => {
  const rows = (ep9, ada) => [
    { set: "ds3", side: "ep9_url", blocks_per_entry: 2, bytes_per_entry: 160 },
    { set: "ds3", side: "ada-4.1.1", blocks_per_entry: 2, bytes_per_entry: 180 },
    { set: "ds4", side: "ep9_url", blocks_per_entry: ep9, bytes_per_entry: 150 },
    { set: "ds4", side: "ada-4.0.0", blocks_per_entry: 1, bytes_per_entry: 170 },
    { set: "ds4", side: "ada-4.1.1", blocks_per_entry: ada, bytes_per_entry: 170 },
  ];
  assert.equal(scBarWord(rows(2.6364, 2.0909)).word, "not met");
  assert.equal(scBarWord(rows(2.0909, 2.0909)).word, "met"); // at most
  assert.equal(scBarWord(rows(2.0, 2.0909)).word, "met");
  assert.equal(scBarWord(rows(2.0, 2.0909)).set, "ds4");
  assert.equal(scBarWord(rows(1, 1).filter((r) => r.side !== "ada-4.1.1")), null);
  assert.equal(scBarWord(rows(1, 1).filter((r) => r.set !== "ds4")), null);
  const { text, json } = summarize({ dhat: { rows: rows(2.6364, 2.0909) } });
  assert.match(text, /^ {2}bar \(route URL-PARSE-SPEED, the done line with the S-A' bar\): ep9_url blocks per entry on ds4 at most ada-4\.1\.1's \(2\.636 vs 2\.091\); word: not met \(provisional \(no gate host\)\)$/m);
  assert.equal(json.sc_bar.word, "not met");
  // No ds4 row of both sides: no word line.
  const none = summarize({ dhat: { rows: rows(1, 1).filter((r) => r.set !== "ds4") } });
  assert.doesNotMatch(none.text, /bar \(route/);
  assert.equal(none.json.sc_bar, null);
});

/** A made-up cells run: ns per URL per engine and mode, with a small spread. */
function fakeCells(base, modes, rounds = 15) {
  const samples = [];
  for (let r = 0; r < rounds + 1; r++) {
    for (const [engine, perMode] of Object.entries(base)) {
      for (const mode of modes) samples.push({ round: r, warmup: r === 0, engine, mode, ns: r === 0 ? 1 : perMode[mode] * (1 + (r % 3) / 1000) * 10 * 100 });
    }
  }
  return { kind: "cells", urls: 100, passes: 10, rounds, warmup_rounds: 1, engines: Object.keys(base).map((name) => ({ name, argv: [] })), modes, refused: {}, failed: {}, samples };
}

test("cells: the S-B ratios and the boundary steps", () => {
  const sb = fakeCells({ ep9rt: { href: 600 }, "node-jitless": { href: 400 }, node: { href: 120 } }, ["href"]);
  const a = analyzeCells(sb, { subject: "ep9rt", mode: "href" });
  assert.deepEqual(a.ratios.map((r) => r.comparator), ["node-jitless", "node"]);
  assert.ok(Math.abs(a.ratios[0].median - 1.5) < 1e-9);
  assert.equal(a.ratios[0].side, "above");
  const bw = fakeCells({ ep9rt: { loop: 10, canparse: 200, new: 500, href: 560 } }, ["loop", "canparse", "new", "href"]);
  const s = analyzeCells(bw, { stepEngine: "ep9rt" }).steps;
  assert.deepEqual(s.map((x) => `${x.from}>${x.to}`), ["loop>canparse", "canparse>new", "new>href"]);
  assert.ok(Math.abs(s[0].median - 190 * 1.001) < 1e-6);
  assert.ok(s[0].interval);
  // A refused or failed cell, or one without every measured round, has no number.
  const cut = fakeCells({ ep9rt: { href: 600 }, "node-jitless": { href: 400 }, node: { href: 120 } }, ["href"]);
  cut.refused = { "node-jitless href": "round 15: printed x" };
  cut.samples = cut.samples.filter((x) => !(x.engine === "node" && x.round === 15));
  const c = analyzeCells(cut, { subject: "ep9rt", mode: "href" });
  assert.deepEqual(c.perCell.map((x) => x.engine), ["ep9rt"]);
  assert.equal(c.ratios.length, 0);
  bw.failed = { "ep9rt new": "round 2: exit 1" };
  assert.deepEqual(analyzeCells(bw, { stepEngine: "ep9rt" }).steps.map((x) => `${x.from}>${x.to}`), ["loop>canparse"]);
});

test("summary: the label on every reading, the words, the S-C note", () => {
  const sa = fakeSa({ ds1: 0.9, ds2: 0.95 });
  const ir = { rows: [{ set: "ds1", side: "ep9_url", ir_per_entry: 900, ir_per_byte: 9 }, { set: "ds1", side: "ada-4.0.0", ir_per_entry: 1000, ir_per_byte: 10 }] };
  const dhat = { rows: [{ set: "ds3", side: "ep9_url", blocks_per_entry: 1, bytes_per_entry: 64 }] };
  const sblist = { urls: 5, kept: 4, dropped: { fail_node: 1, fail_ep9rt_only: 0, differ: 0 } };
  const sb = fakeCells({ ep9rt: { href: 600 }, "node-jitless": { href: 400 }, node: { href: 120 } }, ["href"]);
  sb.refused = { "node href": "round 3: printed x" };
  const bw = fakeCells({ ep9rt: { loop: 10, canparse: 200, new: 500, href: 560 } }, MODES);
  const { text, json } = summarize({ meta: ["head: abc"], sa, ir, dhat, sblist, sb, bw });
  assert.match(text, /^URL-SPEED summary: .*provisional \(no gate host\)\.$/m);
  assert.match(text, /^head: abc$/m);
  assert.match(text, /^ {2}word: aim met \(provisional \(no gate host\)\)$/m);
  assert.match(text, /ep9_url\/ada-4\.0\.0 0\.9000/);
  assert.match(text, /S-B list: 4 of the 5 DS1 lines/);
  assert.match(text, /aim: at most 1\.00 \(G\); word: aim not met/);
  assert.match(text, /REFUSED node href: round 3/);
  assert.match(text, /^ {2}ns per URL: ep9rt [\d.]+ \[[^\]]+\]; node-jitless [\d.]+ \[[^\]]+\]$/m); // no number for the refused cell
  // The S-A harness note, in each S-A block: each side's work per entry, then the sentence; no
  // claim on the direction of the ratio.
  assert.equal(text.match(/^ {2}harness work per entry of each timed loop \(ada: tools\/url-ref\/ada_ref\.c bench_pass .*; ep9_url: crates\/ep9_url\/examples\/urlbench\.rs parse_entry\):$/gm).length, 2);
  assert.equal(text.match(/^ {4}ada {6}ada_parse = one new ada::result .*ada_parse_with_base: .*then ada_is_valid, ada_get_href \(checks valid again\), ada_free = delete; .*$/gm).length, 2);
  assert.equal(text.match(/^ {4}ep9_url {2}ep9_url::parse\(input\) by value; with a base, .*one Box::new\(result\) under black_box .*one Result read .*the drop of the Box$/gm).length, 2);
  assert.equal(text.match(/^ {2}harness work is close, not equal; the C side makes 2 more API calls per entry \(ada_is_valid, ada_get_href; .*\); the read row states it$/gm).length, 2);
  assert.doesNotMatch(text, /toward 1\.00|shared cost/);
  assert.match(text, /new ada::result/);
  assert.match(text, /each side's blocks include the result object of each entry .*: the parse's own count is blocks - 1;/);
  assert.match(text, /^boundary workloads: end-to-end URL-class timings \(ep9rt/m);
  assert.match(text, /^ {2}the steps are API differences, not R38 10\.3's component costs/m);
  assert.match(text, /^ {2}steps: canparse - loop \(call \+ view \+ can_parse\) [\d.]+ \[[^\]]+\]; new - canparse \(parse - can_parse \+ 9 numbers \+ href string \+ URL object\) [\d.]+ \[[^\]]+\]; href - new \(getter \+ checksum\) [\d.]+ \[[^\]]+\]$/m);
  assert.match(text, /\(equal\)/);
  assert.equal(json.label, LABEL);
});

test("the command line", () => {
  const o = parseArgs(["sa", "--sets", "d", "--ada", "a=x", "--ada", "b=y", "--rounds", "7", "--cpu", "1"]);
  assert.deepEqual(o.ada, ["a=x", "b=y"]);
  assert.equal(o.rounds, 7);
  assert.equal(o.cpu, 1);
  assert.equal(o.warmupRounds, 1);
  assert.equal(parseArgs(["counts"]).parses, 100_000);
  assert.deepEqual(parseArgs(["cells", "--modes", "loop,href", "--out-list", "f"]).modes, ["loop", "href"]);
  assert.throws(() => parseArgs(["sa", "--rounds", "x"]), /whole number/);
  assert.throws(() => parseArgs(["sa", "--rounds"]), /bad argument/);
  // A-1: --engine-modes collects as --ada and --engine do; those still collect.
  const c = parseArgs(["cells", "--engine", "a=x", "--engine-modes", "a=loop,s1", "--engine", "b=y", "--engine-modes", "b=loop", "--ada", "n=z"]);
  assert.deepEqual(c.engineModes, ["a=loop,s1", "b=loop"]);
  assert.deepEqual(c.engine, ["a=x", "b=y"]);
  assert.deepEqual(c.ada, ["n=z"]);
  assert.deepEqual(parseArgs(["cells"]).engineModes, []);
  assert.equal(parseArgs(["summary", "--split", "s.json"]).split, "s.json");
});

// ---- the A-1 split (R39 ticket A-1) ----

test("A-1: the split modes and their texts", () => {
  assert.deepEqual(SPLIT_MODES, ["s1", "s2", "s3", "s4", "j1", "j2", "j3", "j4", "j5"]);
  assert.deepEqual(ALL_MODES.slice(0, MODES.length + SPLIT_MODES.length), [...MODES, ...SPLIT_MODES]); // A-2 adds its modes after these (NA1)
  for (const m of SPLIT_MODES) assert.equal(typeof SPLIT_WHAT[m], "string");
  assert.equal(CLOSURE_BOUND, 0.05);
});

/** A made-up split run: per engine its own modes (the keys of its object), ns per URL with one
 * spread factor per round (1 + (r % 3) / 1000, the same for every cell of a round). */
function fakeSplit(base, rounds = 31) {
  const samples = [];
  const modes = [...new Set(Object.values(base).flatMap((m) => Object.keys(m)))];
  const all = ALL_MODES.filter((m) => modes.includes(m));
  for (let r = 0; r < rounds + 1; r++) {
    for (const [engine, perMode] of Object.entries(base)) {
      for (const mode of all) if (mode in perMode) samples.push({ round: r, warmup: r === 0, engine, mode, ns: r === 0 ? 1 : perMode[mode] * (1 + (r % 3) / 1000) * 10 * 100 });
    }
  }
  const engine_modes = {};
  for (const [engine, perMode] of Object.entries(base)) if (all.some((m) => !(m in perMode))) engine_modes[engine] = all.filter((m) => m in perMode);
  return { kind: "cells", urls: 100, passes: 10, rounds, warmup_rounds: 1, engines: Object.keys(base).map((name) => ({ name, argv: [name] })), modes: all, engine_modes, expect_from: "ep9rt", refused: {}, failed: {}, samples };
}

const SPLIT_BASE = {
  ep9rt: { loop: 10, canparse: 150, new: 800, href: 920, s1: 60, s2: 90, s3: 160, s4: 250, j1: 260, j2: 230, j3: 210, j4: 220, j5: 30 },
  "node-jitless": { loop: 20, canparse: 200, new: 650, href: 700, j1: 150, j2: 140, j3: 120, j4: 100, j5: 40 },
  "ep9rt-default": { href: 930 },
};

const near = (a, b, eps = 1e-9) => assert.ok(Math.abs(a - b) <= eps * Math.max(1, Math.abs(b)), `${a} != ${b}`);

test("A-1: analyzeSplit, the steps, twins, contrasts, node residual, closure and bench check", () => {
  const a = analyzeSplit(fakeSplit(SPLIT_BASE));
  // Round factors 1.001, 1.002, 1.000 (r = 1..31): the median factor of a difference is 1.001.
  const f = 1.001;
  assert.deepEqual(a.steps.map((s) => `${s.step} ${s.to}-${s.from}`), ["step 1 s1-loop", "step 2 s2-s1", "step 3 s3-s2", "step 4 s4-s3", "host s4-loop"]);
  [50, 30, 70, 90, 240].forEach((x, i) => near(a.steps[i].v.median, x * f));
  near(a.steps[0].share, (50 * f) / (920 * f));
  assert.equal(a.steps[0].v.n, 31);
  assert.ok(a.steps[0].v.interval);
  assert.equal(a.steps[3].what, SPLIT_WHAT.s4);
  // API steps of both engines.
  assert.deepEqual(a.apiSteps.ep9rt.map((s) => `${s.to}-${s.from}`), ["canparse-loop", "new-canparse", "href-new"]);
  near(a.apiSteps["node-jitless"][1].v.median, 450 * f);
  // Twins: net = mode - loop, and the paired gap.
  const j1 = a.twins.find((w) => w.mode === "j1");
  near(j1.subject.median, 250 * f);
  near(j1.comparator.median, 130 * f);
  near(j1.gap.median, 120 * f);
  near(a.twins.find((w) => w.mode === "j5").subject.median, 20 * f);
  near(a.contrasts.private_premium.ep9rt.median, 30 * f);
  near(a.contrasts.private_premium["node-jitless"].median, 10 * f);
  near(a.contrasts.host_over_js.median, 30 * f);
  // node residual = new - j1 - j4 + loop = 650 - 150 - 100 + 20; the gap to ep9rt's s4 - loop.
  near(a.nodeHost.median, 420 * f);
  near(a.hostGap.median, -180 * f);
  // Closure: pred = 250 + 250 + 210 + 200 = 910; 910 / 920 in every round.
  near(a.closure.ratio.median, 910 / 920);
  assert.equal(a.closure.ratio.n, 31);
  near(a.closure.residual.median, 10 * f);
  assert.equal(a.closure.word, "holds (within 5%)");
  assert.deepEqual(a.closureMissing, []);
  near(a.closureNew.median, 710 / 800);
  near(a.benchCheck.median, 930 / 920);
  // Every cell with a number: 13 + 9 + 1.
  assert.equal(a.perCell.length, 23);
});

test("A-1: the closure word, and no closure when a needed cell has no number", () => {
  const ratios = (n, f) => Array.from({ length: n }, (_, i) => f(i));
  const word = (xs) => closureWord(verdict(xs, 1));
  assert.equal(word(ratios(31, (i) => 1 + ((i % 3) - 1) / 1000)), "holds (within 5%)");
  assert.equal(word(ratios(31, (i) => 1.0 + (0.08 * i) / 30)), "marginal (an interval end is outside 0.95-1.05)");
  assert.equal(word(ratios(31, () => 1.1)), "fails (the median is outside 0.95-1.05)");
  assert.equal(word(ratios(31, () => 0.9)), "fails (the median is outside 0.95-1.05)");
  assert.equal(word(ratios(31, (i) => (i % 2 ? 0.9 : 1.1))), "no word (void: IQR above 5%, the host was not quiet)");
  assert.equal(word(ratios(5, () => 1)), "no word (too few rounds)");
  // s4 refused, j3 failed, or a round of loop missing: no closure, the missing cells named.
  const refused = fakeSplit(SPLIT_BASE);
  refused.refused = { "ep9rt s4": "round 3: printed x" };
  assert.equal(analyzeSplit(refused).closure, null);
  assert.deepEqual(analyzeSplit(refused).closureMissing, ["ep9rt s4"]);
  const failed = fakeSplit(SPLIT_BASE);
  failed.failed = { "ep9rt j3": "check run: exit 1" };
  assert.deepEqual(analyzeSplit(failed).closureMissing, ["ep9rt j3"]);
  const cut = fakeSplit(SPLIT_BASE);
  cut.samples = cut.samples.filter((x) => !(x.engine === "ep9rt" && x.mode === "loop" && x.round === 7));
  const c = analyzeSplit(cut);
  assert.equal(c.closure, null);
  assert.deepEqual(c.closureMissing, ["ep9rt loop"]);
  assert.equal(c.steps[0].v, null); // step 1 needs loop
  assert.ok(c.steps[1].v); // step 2 does not
  assert.equal(c.nodeHost === null, false); // the comparator's cells are all there
  assert.equal(c.hostGap, null);
});

/** A split run of ep9rt alone (the 13 modes) with the raw ns of each mode, the same in each of
 * `rounds` measured rounds (+1 warm-up); passes x urls = 100. */
function rawSplit(ns, rounds = 7) {
  const modes = [...MODES, ...SPLIT_MODES];
  const samples = [];
  for (let r = 0; r < rounds + 1; r++) for (const mode of modes) samples.push({ round: r, warmup: r === 0, engine: "ep9rt", mode, ns: r === 0 ? 1 : ns[mode] });
  return { kind: "cells", urls: 10, passes: 10, rounds, warmup_rounds: 1, engines: [{ name: "ep9rt", argv: ["ep9rt"] }], modes, engine_modes: {}, expect_from: "ep9rt", refused: {}, failed: {}, samples };
}

// pred = s4 + (j1 - loop) + (j4 - loop) + (j3 - loop) = 51200 + 3 x 15360 = 97280 = 0.95 x href.
const RAW = { loop: 20480, canparse: 50000, new: 90000, href: 102400, s1: 30000, s2: 40000, s3: 45000, s4: 51200, j1: 35840, j2: 35000, j3: 35840, j4: 35840, j5: 25000 };

test("A-1: the split reader pairs cells by round id: a duplicate round id cannot hide a missing round", () => {
  // Review row 2 C4: s4's first measured sample carries round 2, so round 1 has no s4 sample and
  // round 2 has 2. The count rule of cellSeries (analyzeCells) still takes the 7 samples; the
  // split reader gives no number, so no closure word comes from a list that lacks a round.
  const dup = rawSplit(RAW);
  dup.samples.find((x) => x.mode === "s4" && !x.warmup).round = 2;
  assert.equal(cellSeries(dup, "ep9rt", "s4").length, 7);
  assert.equal(splitSeries(dup, "ep9rt", "s4"), null);
  const a = analyzeSplit(dup);
  assert.equal(a.closure, null);
  assert.deepEqual(a.closureMissing, ["ep9rt s4"]);
  assert.equal(a.steps[3].v, null);
  assert.equal(a.perCell.some((c) => c.mode === "s4"), false);
  // A measured sample with a round id outside the measured rounds: no number.
  const out = rawSplit(RAW);
  out.samples.find((x) => x.mode === "j3" && !x.warmup).round = 99;
  assert.equal(splitSeries(out, "ep9rt", "j3"), null);
  // Per-round drift, the same factor for every cell of a round: the ratio of each round is the
  // same, in any order of the sample list (the pairing is by round id).
  const drift = rawSplit(RAW);
  for (const x of drift.samples) if (!x.warmup) x.ns *= 1 + x.round / 10;
  const back = structuredClone(drift);
  back.samples.reverse();
  const d = analyzeSplit(drift);
  near(d.closure.ratio.median, 0.95);
  near(d.closure.ratio.interval[0], 0.95);
  near(d.closure.ratio.interval[1], 0.95);
  assert.deepEqual(analyzeSplit(back).closure, d.closure);
});

test("A-1: the closure ratio is the quotient of 2 raw sums: an exact 0.95 or 1.05 holds", () => {
  // Review row 2 C5: with ns per URL first, 0.95 came out as 0.9499999999999997 ("fails").
  const lo = analyzeSplit(rawSplit(RAW));
  assert.equal(lo.closure.ratio.median, 0.95);
  assert.deepEqual(lo.closure.ratio.interval, [0.95, 0.95]);
  assert.equal(lo.closure.word, "holds (within 5%)");
  near(lo.closure.residual.median, 51.2);
  // pred = 61440 + 46080 = 107520 = 1.05 x href.
  const hi = analyzeSplit(rawSplit({ ...RAW, s4: 61440 }));
  assert.equal(hi.closure.ratio.median, 1.05);
  assert.equal(hi.closure.word, "holds (within 5%)");
  // 1 ns past each bound fails.
  assert.equal(analyzeSplit(rawSplit({ ...RAW, s4: 51199 })).closure.word, "fails (the median is outside 0.95-1.05)");
  assert.equal(analyzeSplit(rawSplit({ ...RAW, s4: 61441 })).closure.word, "fails (the median is outside 0.95-1.05)");
  // The steps in ns per URL: raw differences divided once by passes x urls.
  near(lo.steps[0].v.median, (30000 - 20480) / 100);
  near(lo.perCell.find((c) => c.mode === "href").ns_per_url.median, 1024);
  assert.match(summarize({ split: rawSplit(RAW) }).text, /pred \/ href = 0\.9500 \[0\.9500-0\.9500\] IQR 0\.0%; residual href - pred = 51\.2 \[51\.2-51\.2\] ns; word: holds/);
});

test("A-1: the summary block", () => {
  const split = fakeSplit(SPLIT_BASE);
  split.refused = { "ep9rt-default href": "round 2: printed x" };
  const { text, json } = summarize({ split, bw: fakeCells({ ep9rt: { loop: 10, canparse: 200, new: 500, href: 560 } }, MODES) });
  assert.match(text, /^A-1 split \(R39 ticket A-1; R38 10\.3 steps, R39 2\.5 twins\): ns per URL, median \[95% interval\]; 31 paired rounds \(\+1 warm-up\), 10 timed passes per run, 100 URLs; provisional \(no gate host\)$/m);
  assert.match(text, /^ {2}engines: ep9rt = ep9rt; node-jitless = node-jitless; ep9rt-default = ep9rt-default \(the builds: the meta lines\)$/m);
  assert.match(text, /^ {4}s1 +60\.\d \[[\d.]+-[\d.]+\] +- \(no bench host function in node\)$/m);
  assert.match(text, /^ {4}j1 +260\.\d \[[\d.]+-[\d.]+\] +150\.\d \[[\d.]+-[\d.]+\]$/m);
  assert.match(text, /^ {4}step 1 +s1 - loop +host call \(\+ the loop-body difference: note\) +50\.\d \[[\d.]+-[\d.]+\] +5\.4%$/m);
  assert.match(text, /^ {4}host +s4 - loop +host part of new URL \(\+ the body difference\) +240\.\d /m);
  // C1: the note on what step 1 and host hold besides the host call (a label and a bound).
  assert.ok(text.includes(`\n    note: ${SPLIT_NOTES.body}\n`));
  assert.match(SPLIT_NOTES.body, /loop-body difference .* in net j5 too and s1 - j5 holds none of it/);
  assert.match(text, /^ {4}j1 {2}250\.\d \[[^\]]+\]; 130\.\d \[[^\]]+\]; 120\.\d \[[^\]]+\] {2}construct: /m);
  // C3, F1: the node figure is a residual with node's own constructor JS inside, not node's host part.
  assert.match(text, /^ {2}node residual \(D, not measured; not node's host part alone\): node-jitless new - j1 - j4 \+ loop = 420\.\d /m);
  assert.ok(text.includes(`\n    note: ${SPLIT_NOTES.node}\n`));
  assert.match(SPLIT_NOTES.node, /markTransferMode.*Uint32Array.*lower bound of the host gap/);
  assert.doesNotMatch(text, /node host part/);
  assert.match(text, /^ {2}closure \(href\): pred = s4 \+ \(j1 - loop\) \+ \(j4 - loop\) \+ \(j3 - loop\); pred \/ href = 0\.9891 \[0\.9891-0\.9891\] IQR 0\.0%; residual href - pred = 10\.\d \[[^\]]+\] ns; word: holds \(within 5%\) \(provisional \(no gate host\)\)$/m);
  assert.match(text, /^ {2}closure \(new, information\): \(s4 \+ \(j1 - loop\) \+ \(j4 - loop\)\) \/ new = 0\.8875 /m);
  // The refused default-build cell: no bench check number, its REFUSED line.
  assert.match(text, /^ {2}bench build check: ep9rt-default href \/ ep9rt href = - \(information\)$/m);
  assert.match(text, /^ {2}REFUSED ep9rt-default href: round 2: printed x$/m);
  assert.equal(json.split.closure.word, "holds (within 5%)");
  // The boundary workload block keeps its line start; its parenthesis names the split block.
  assert.match(text, /^ {2}the steps are API differences, not R38 10\.3's component costs \(R38 10\.3's steps: the A-1 split block, an ep9rt with --features url-bench\)$/m);
  // A closure with a missing cell: the no-word line.
  const miss = fakeSplit(SPLIT_BASE);
  miss.failed = { "ep9rt j3": "check run: exit 1" };
  assert.match(summarize({ split: miss }).text, /^ {2}closure \(href\): pred = .*; no word \(no number for: ep9rt j3\)$/m);
  assert.match(summarize({ split: miss }).text, /^ {4}j3 +no number \(refused, failed or a round missing\) +120\.\d /m);
});

// ---- end to end with fake tools ----

const dir = mkdtempSync(path.join(tmpdir(), "urlspeed-"));

/** An executable that runs a node script: `node <script> <fixed args> "$@"`. */
function tool(name, script, ...fixed) {
  const js = path.join(dir, `${name}.mjs`);
  writeFileSync(js, script);
  const sh = path.join(dir, name);
  writeFileSync(sh, `#!/bin/sh\nexec "${process.execPath}" "${js}" ${fixed.map((a) => `"${a}"`).join(" ")} "$@"\n`);
  chmodSync(sh, 0o755);
  return sh;
}

// A fake urlbench / ada_ref: ns = urls x passes x K (K per side), the URLBENCH line.
const FAKE_BENCH = `
import { readFileSync } from "node:fs";
const [k, mode, passes, warmup] = process.argv.slice(2);
if (mode !== "run" && mode !== "bench") process.exit(9);
const lines = readFileSync(0, "utf8").split("\\n").filter((l) => l !== "");
const n = lines.length;
console.error("SIMD-REPORT-URL target=fake");
console.log(\`URLBENCH impl=fake urls=\${n} bytes=\${n * 4} passes=\${passes} warmup=\${warmup} ok=\${n} hrefbytes=\${n * 5} ns=\${n * passes * Number(k)}\`);
`;

function fakeSets() {
  const sets = path.join(dir, "sets");
  mkdirSync(sets, { recursive: true });
  writeFileSync(path.join(sets, "a.hex"), "61\n62\n");
  writeFileSync(path.join(sets, "b.hex"), "61 62\n63\n64\n");
  writeFileSync(path.join(sets, "sets.tsv"), "id\tfile\turls\tbytes\twith_base\na\ta.hex\t2\t2\t0\nb\tb.hex\t3\t4\t1\n");
  return sets;
}

test("sa end to end: the warm-up round flag, the ratios of the fake sides", () => {
  const sets = fakeSets();
  const sa = cmdSa({ sets, ep9: tool("ep9", FAKE_BENCH, 90), ada: [`ada-4.0.0=${tool("a400", FAKE_BENCH, 100)}`, `ada-4.1.1=${tool("a411", FAKE_BENCH, 80)}`], rounds: 6, warmupRounds: 1, parses: 10 });
  assert.equal(sa.samples.length, 7 * 2 * 3);
  assert.equal(sa.samples.filter((s) => s.warmup).length, 6);
  assert.ok(sa.samples.every((s) => s.warmup_passes === 1 && s.simd === "SIMD-REPORT-URL target=fake"));
  assert.equal(sa.samples.find((s) => s.set === "b").passes, 4); // ceil(10 / 3)
  const a = analyzeSa(sa, "ada-4.0.0");
  assert.ok(a.sets.every((s) => Math.abs(s.median - 0.9) < 1e-12));
  assert.ok(Math.abs(analyzeSa(sa, "ada-4.1.1").geomean.median - 1.125) < 1e-12);
});

// A fake url-new.js engine: prints the right line, but its 4th run and later print sum=0 when it
// is "late", its 8th run and later when it is "last"; "bad" always exits 1.
const FAKE_URLNEW = `
import { existsSync, readFileSync, writeFileSync } from "node:fs";
const [kind, count, , , mode, passes] = process.argv.slice(2);
const n = existsSync(count) ? Number(readFileSync(count, "utf8")) + 1 : 1;
writeFileSync(count, String(n));
if (kind === "bad") process.exit(1);
const sum = n >= ({ late: 4, last: 8 }[kind] ?? Infinity) ? 0 : 7;
console.log(\`url-new mode=\${mode} urls=2 passes=\${passes} sum=\${sum} mix=0\`);
console.error("url-new ns=" + 1000 * (kind === "ok" ? 2 : 3));
`;

test("cells end to end: a cell that prints another line later is refused, a failing cell has no number", () => {
  const list = path.join(dir, "list.txt");
  writeFileSync(list, "u1\nu2\n");
  const ok = tool("eng-ok", FAKE_URLNEW, "ok", path.join(dir, "n-ok"));
  const late = tool("eng-late", FAKE_URLNEW, "late", path.join(dir, "n-late"));
  const bad = tool("eng-bad", FAKE_URLNEW, "bad", path.join(dir, "n-bad"));
  const r = cmdCells({ list, script: "url-new.js", engine: [`ep9rt=${late}`, `node=${ok}`, `x=${bad}`], modes: ["href"], expectFrom: "node", rounds: 6, warmupRounds: 1, passes: 2, work: path.join(dir, "cells") });
  assert.equal(readFileSync(path.join(dir, "cells", "expected-href.txt"), "utf8"), "url-new mode=href urls=2 passes=2 sum=7 mix=0\n");
  assert.match(r.refused["ep9rt href"], /^round 3: printed/);
  assert.match(r.failed["x href"], /check run: exit 1/);
  assert.equal(r.samples.filter((s) => s.engine === "ep9rt").length, 2); // the runs before round 3
  assert.equal(r.samples.filter((s) => s.engine === "node").length, 7);
  assert.equal(analyzeCells(r, { subject: "ep9rt", mode: "href" }).ratios.length, 0);
});

test("cells end to end: a mismatch in the last measured round leaves the cell with no number", () => {
  const list = path.join(dir, "list-last.txt");
  writeFileSync(list, "u1\nu2\n");
  // Runs of "last": the check run (1), then rounds 1-7 (2-8): round 7, the last measured one,
  // prints sum=0 (rounds + 2 = 8).
  const last = tool("eng-last", FAKE_URLNEW, "last", path.join(dir, "n-last"));
  const ok = tool("eng-ok2", FAKE_URLNEW, "ok", path.join(dir, "n-ok2"));
  const r = cmdCells({ list, script: "url-new.js", engine: [`ep9rt=${last}`, `node=${ok}`], modes: ["href"], expectFrom: "node", rounds: 6, warmupRounds: 1, passes: 2, work: path.join(dir, "cells-last") });
  assert.match(r.refused["ep9rt href"], /^round 7: printed/);
  assert.equal(r.samples.filter((s) => s.engine === "ep9rt" && !s.warmup).length, 5); // the 5 rounds before
  const a = analyzeCells(r, { subject: "ep9rt", mode: "href" });
  assert.deepEqual(a.perCell.map((c) => c.engine), ["node"]);
  assert.equal(a.ratios.length, 0);
  const text = summarize({ sb: r }).text;
  assert.match(text, /^ {2}ns per URL: node 500\.0 \[500\.0-500\.0\]$/m); // 2000 ns / (2 passes x 2 URLs)
  assert.doesNotMatch(text, /ns per URL: .*ep9rt/);
  assert.match(text, /^ {2}REFUSED ep9rt href: round 7: printed/m);
});

test("A-1 cells end to end: --engine-modes, each engine runs only its modes in the one paired run", () => {
  const list = path.join(dir, "list-split.txt");
  writeFileSync(list, "u1\nu2\n");
  const a = tool("eng-sa", FAKE_URLNEW, "ok", path.join(dir, "n-sa"));
  const b = tool("eng-sb", FAKE_URLNEW, "ok", path.join(dir, "n-sb"));
  const c = tool("eng-sc", FAKE_URLNEW, "ok", path.join(dir, "n-sc"));
  const o = (extra) => ({ list, script: "url-new.js", engine: [`ep9rt=${a}`, `node-jitless=${b}`, `ep9rt-default=${c}`], modes: ["loop", "href", "s1", "j1"], expectFrom: "ep9rt", rounds: 6, warmupRounds: 1, passes: 2, work: path.join(dir, "cells-split"), ...extra });
  const r = cmdCells(o({ engineModes: ["node-jitless=loop,href,j1", "ep9rt-default=href"] }));
  assert.deepEqual(r.engine_modes, { "node-jitless": ["loop", "href", "j1"], "ep9rt-default": ["href"] });
  const ran = (engine) => [...new Set(r.samples.filter((x) => x.engine === engine).map((x) => x.mode))].sort();
  assert.deepEqual(ran("ep9rt"), ["href", "j1", "loop", "s1"]);
  assert.deepEqual(ran("node-jitless"), ["href", "j1", "loop"]);
  assert.deepEqual(ran("ep9rt-default"), ["href"]);
  // cmdCells writes each measured round of each cell once: the split reader takes every cell.
  for (const e of ["ep9rt", "node-jitless", "ep9rt-default"]) for (const m of r.engine_modes[e] ?? r.modes) assert.equal(splitSeries(r, e, m)?.length, 6, `${e} ${m}`);
  // 7 rounds (6 + 1 warm-up) of 4 + 3 + 1 cells; runs: 4 expected-line runs, 8 check runs, 56 timed runs.
  assert.equal(r.samples.length, 7 * 8);
  assert.deepEqual(r.refused, {});
  assert.deepEqual(r.failed, {});
  assert.equal(Number(readFileSync(path.join(dir, "n-sa"), "utf8")), 4 + 4 + 7 * 4);
  assert.equal(Number(readFileSync(path.join(dir, "n-sb"), "utf8")), 3 + 7 * 3);
  assert.equal(Number(readFileSync(path.join(dir, "n-sc"), "utf8")), 1 + 7);
  // Without --engine-modes every engine runs every mode, and the JSON says so.
  assert.deepEqual(cmdCells(o({ modes: ["loop"], engineModes: undefined })).engine_modes, {});
  // The usage errors.
  const bad = (engineModes, re, extra = {}) => assert.throws(() => cmdCells(o({ engineModes, ...extra })), (e) => e instanceof UsageError && re.test(e.message));
  bad(["node=loop"], /node is not an --engine/);
  bad(["node-jitless=loop,canparse"], /mode canparse is not in --modes/);
  bad(["node-jitless=loop", "node-jitless=href"], /given twice/);
  bad(["ep9rt=loop,href"], /must run every mode/);
  bad(["node-jitless"], /wants NAME=MODE/);
  assert.throws(() => cmdCells(o({ modes: ["loop", "xx"] })), (e) => e instanceof UsageError && /unknown mode xx/.test(e.message));
});

// ---- the real url-new.js on this node (no timing: the check lines only) ----

const URLNEW = fileURLToPath(new URL("./url-new.js", import.meta.url));

test("A-1: url-new.js on node: the old modes and j1-j5 print the computed lines; s1-s4 need ep9UrlBench", () => {
  const urls = Array.from({ length: 20 }, (_, i) => (i % 4 === 3 ? `HTTP://EXAMPLE.ORG/a/../p${i}?q=${i}` : i % 4 === 2 ? `https://example.com/caf\u00e9/${i}` : `https://example.net/x${i}#h${i}`));
  const list = path.join(dir, "urlnew-list.txt");
  writeFileSync(list, urls.join("\n") + "\n");
  const mixOf = (hs) => hs.reduce((m, h) => (Math.imul(m, 31) + h.charCodeAt(h.length >> 1)) >>> 0, 0);
  const lenOf = (hs) => hs.reduce((a, h) => a + h.length, 0);
  const hrefs = urls.map((u) => new URL(u).href);
  // j3: the ring holds the hrefs of new URL (review row 2 C2), not the raw inputs; on this list the
  // 2 differ (an upper-case scheme and host, a dot segment, a non-ASCII path).
  const ring = Array.from({ length: 16 }, (_, k) => new URL(urls[k % urls.length]).href);
  const j3 = urls.map((_, i) => ring[i & 15]);
  const rawJ3 = urls.map((_, i) => urls[(i & 15) % urls.length]);
  assert.notDeepEqual([lenOf(rawJ3), mixOf(rawJ3)], [lenOf(j3), mixOf(j3)]);
  const n = urls.length;
  const want = {
    loop: [lenOf(urls), 0],
    canparse: [n, 0],
    new: [n, 0],
    href: [lenOf(hrefs), mixOf(hrefs)],
    j1: [n, 0],
    j2: [n, 0],
    j3: [lenOf(j3), mixOf(j3)],
    j4: [n, 0],
    j5: [n, 0],
  };
  for (const [mode, [sum, mix]] of Object.entries(want)) {
    const r = spawnSync(process.execPath, [URLNEW, list, mode, "2"], { encoding: "utf8" });
    assert.equal(r.status, 0, `${mode}: ${r.stderr}`);
    assert.equal(r.stdout, `url-new mode=${mode} urls=${n} passes=2 sum=${sum} mix=${mix}\n`, mode);
    assert.match(r.stderr, /^url-new ns=\d+$/m);
  }
  for (const mode of ["s1", "s2", "s3", "s4"]) {
    const r = spawnSync(process.execPath, [URLNEW, list, mode, "2"], { encoding: "utf8" });
    assert.equal(r.status, 2, mode);
    assert.equal(r.stdout, "");
    assert.match(r.stderr, /^url-new: mode s\d needs the global ep9UrlBench \(an ep9rt built with --features url-bench\)$/m);
  }
  const bad = spawnSync(process.execPath, [URLNEW, list, "xx", "2"], { encoding: "utf8" });
  assert.equal(bad.status, 2);
  assert.match(bad.stderr, /usage: url-new\.js <list> <loop\|canparse\|new\|href\|s1\|s2\|s3\|s4\|s4n\|j1\|j2\|j3\|j4\|j5\|j6\|j7\|j8\|j9\|j10\|j11\|j12\|j13\|j14\|j15\|j16> <passes>/);
  // The fixture of the a1-s1 smoke: 16 URLs, every one parses on this node.
  const smoke = readFileSync(fileURLToPath(new URL("./split-smoke.txt", import.meta.url)), "utf8").split("\n").filter((l) => l !== "");
  assert.equal(smoke.length, 16);
  for (const u of smoke) assert.ok(URL.canParse(u), u);
});

test("counts end to end: (count at 2a - count at a) / (a x entries) with a fake valgrind", async () => {
  const sets = fakeSets();
  // The fake valgrind runs the command; its count is a fixed 500 plus 7 per parse (cachegrind)
  // or 3 plus 1 per parse (dhat), with 64 bytes per block.
  const valgrind = tool(
    "valgrind",
    `
import { spawnSync } from "node:child_process";
import { writeFileSync } from "node:fs";
const args = process.argv.slice(2);
const opt = (p) => args.find((a) => a.startsWith(p))?.slice(p.length);
const cmd = args.filter((a) => !a.startsWith("--"));
const r = spawnSync(cmd[0], cmd.slice(1), { stdio: ["inherit", "pipe", "inherit"], encoding: "utf8" });
process.stdout.write(r.stdout);
const m = /urls=(\\d+) .*passes=(\\d+)/.exec(r.stdout);
const parses = Number(m[1]) * Number(m[2]);
if (opt("--tool=") === "cachegrind") {
  writeFileSync(opt("--cachegrind-out-file="), "events: Ir\\nsummary: " + (500 + 7 * parses) + "\\n");
  writeFileSync(opt("--log-file="), "");
} else {
  writeFileSync(opt("--log-file="), "==1== Total:     " + (64 * (3 + parses)).toLocaleString("en-US") + " bytes in " + (3 + parses) + " blocks\\n");
}
process.exit(r.status);
`,
  );
  const sides = { ep9: tool("ep9c", FAKE_BENCH, 1), ada: [`ada-4.0.0=${tool("a400c", FAKE_BENCH, 1)}`] };
  const ir = await cmdCounts({ tool: "cachegrind", valgrind, sets, ...sides, parses: 10, jobs: 3, work: path.join(dir, "ir") });
  assert.equal(ir.rows.length, 4);
  assert.ok(ir.rows.every((r) => r.ir_per_entry === 7));
  assert.equal(ir.rows.find((r) => r.set === "b").a, 4);
  const dh = await cmdCounts({ tool: "dhat", valgrind, sets, ...sides, parses: 10, jobs: 2, work: path.join(dir, "dhat") });
  assert.ok(dh.rows.every((r) => r.blocks_per_entry === 1 && r.bytes_per_entry === 64));
  await assert.rejects(cmdCounts({ tool: "perf", valgrind, sets, ...sides, work: dir }), /cachegrind or dhat/);
});

// ---- the A-2 probes (R39 ticket A-2; README "The A-2 residual and class reads") ----

test("A-2 NA1: the modes; cells takes j6-j16 and refuses j17", () => {
  assert.deepEqual(A2_MODES, ["j6", "j7", "j8", "j9", "j10", "j11", "j12", "j13", "j14", "j15", "j16"]);
  assert.deepEqual(ALL_MODES, [...MODES, ...SPLIT_MODES, ...A2_MODES, ...A3_MODES]); // A-3 adds s4n (NV6)
  assert.deepEqual(BENCH_MODES, ["s1", "s2", "s3", "s4", "j8", "j9", "j10", "j16", "s4n"]);
  assert.deepEqual(STEP_MODES, ["s1", "s2", "s3", "s4"]);
  for (const m of A2_MODES) assert.equal(typeof A2_WHAT[m], "string", m);
  assert.deepEqual(RESIDUAL_PARTS.map((p) => p[0]), ["U1", "U2", "U5", "I", "I0", "X", "N", "L"]);
  assert.deepEqual(Object.keys(BOUND_KINDS), ["F-1", "C1", "S-MIN"]);
  const list = path.join(dir, "list-a2.txt");
  writeFileSync(list, "u1\nu2\n");
  const e = tool("eng-a2", FAKE_URLNEW, "ok", path.join(dir, "n-a2"));
  const o = (modes) => ({ list, script: "url-new.js", engine: [`ep9rt=${e}`], modes, expectFrom: "ep9rt", rounds: 6, warmupRounds: 1, passes: 2, work: path.join(dir, "cells-a2") });
  const r = cmdCells(o(A2_MODES));
  assert.deepEqual(r.modes, A2_MODES);
  assert.deepEqual([r.refused, r.failed], [{}, {}]);
  for (const m of A2_MODES) assert.equal(splitSeries(r, "ep9rt", m)?.length, 6, m);
  assert.throws(() => cmdCells(o(["j6", "j17"])), (x) => x instanceof UsageError && /unknown mode j17/.test(x.message));
});

// The NA2 run: SPLIT_BASE with the A-2 modes. ep9rt: pred = 910, I 40, I0 80, U1 40, U2 30, U5
// 20, X -10, N 30, L -120 (sum 10 = href - pred), pred2 1020. node --jitless: U1 5, U2 1, U5 2;
// bounds F-1 3 ; 1, C1 5, S-MIN 85 ; 10.
const A2_BASE = {
  ep9rt: { ...SPLIT_BASE.ep9rt, j6: 300, j7: 240, j8: 950, j9: 1010, j10: 1040, j11: 110, j12: 90, j13: 200, j14: 190, j15: 190, j16: 800 },
  "node-jitless": { ...SPLIT_BASE["node-jitless"], j6: 155, j7: 121, j11: 50, j12: 48, j13: 95, j14: 140, j15: 110 },
  "ep9rt-default": { href: 930 },
};

test("A-2 NA2: analyzeResidual on a made-up run: the parts, the A-2 closure, the copy check, the bounds and the P2 words", () => {
  const a = analyzeResidual(fakeSplit(A2_BASE));
  // Round factors 1.001, 1.002, 1.000: the median of a difference is its value x 1.001.
  const f = 1.001;
  const part = (id) => a.parts.find((p) => p.id === id);
  const want = { U1: 40, U2: 30, U5: 20, I: 40, I0: 80, X: -10, N: 30, L: -120 };
  for (const [id, x] of Object.entries(want)) near(part(id).ep9rt.median, x * f);
  assert.equal(part("U1").ep9rt.n, 31);
  assert.ok(part("U1").ep9rt.interval);
  // The parts add up to href - pred = 10 (the medians here, as every round has one factor).
  near(["I", "U1", "U2", "X", "N", "L"].reduce((s, id) => s + part(id).ep9rt.median, 0), 10 * f);
  // The comparator gets U1, U2 and U5 only (no bench modes: no pred).
  near(part("U1")["node-jitless"].median, 5 * f);
  near(part("U2")["node-jitless"].median, 1 * f);
  near(part("U5")["node-jitless"].median, 2 * f);
  for (const id of ["I", "I0", "X", "N", "L"]) assert.equal("node-jitless" in part(id), false, id);
  assert.deepEqual(a.parts.map((p) => [p.id, p.formula]), RESIDUAL_PARTS.map((p) => [p[0], p[1]]));
  // The A-2 closure: pred2 = 950 + 40 + 30 = 1020 against href 920 in every round.
  near(a.closure2.ratio.median, 1020 / 920);
  assert.equal(a.closure2.ratio.median.toFixed(4), "1.1087");
  near(a.closure2.residual.median, -100 * f);
  assert.equal(a.closure2.word, "fails (the median is outside 0.95-1.05)");
  assert.deepEqual(a.closure2Missing, []);
  near(a.copyCheck.median, 1040 / 920);
  assert.equal(a.copyCheck.median.toFixed(4), "1.1304");
  // The bounds (ns per URL), both engines.
  const b = (kind, e, k) => a.bounds[kind][e][k];
  near(b("F-1", "ep9rt", "newc").median, 20 * f);
  near(b("F-1", "ep9rt", "hrefn").median, 30 * f);
  near(b("F-1", "ep9rt", "new").median, 40 * f);
  near(b("F-1", "ep9rt", "canparse").median, 20 * f);
  near(b("C1", "ep9rt", "newc").median, 20 * f);
  assert.equal(b("C1", "ep9rt", "hrefn"), null);
  near(b("S-MIN", "ep9rt", "newc").median, 260 * f);
  near(b("S-MIN", "ep9rt", "hrefn").median, 20 * f);
  near(b("F-1", "node-jitless", "newc").median, 3 * f);
  near(b("C1", "node-jitless", "newc").median, 5 * f);
  near(b("S-MIN", "node-jitless", "newc").median, 85 * f);
  near(b("S-MIN", "node-jitless", "hrefn").median, 10 * f);
  assert.deepEqual(a.take, { "F-1": "in", C1: "in", "S-MIN": "in" });
});

test("A-2 NA3: the P2 word: in when an interval's lower end is above 0, out at 0 or below, no word without a number", () => {
  const iv0 = (lo, hi) => ({ median: (lo + hi) / 2, interval: [lo, hi] });
  assert.equal(takeWord({ newc: iv0(0.1, 2), hrefn: iv0(-5, 1) }, "S-MIN"), "in");
  assert.equal(takeWord({ newc: iv0(0, 2), hrefn: iv0(-5, 1) }, "S-MIN"), "out"); // 0 is not above 0
  assert.equal(takeWord({ newc: iv0(-3, -1), hrefn: null }, "C1"), "out"); // C1 has no href - new bound
  assert.equal(takeWord({ newc: null, hrefn: iv0(1, 2) }, "S-MIN"), "in");
  assert.equal(takeWord({ newc: null, hrefn: null }, "S-MIN"), "no word");
  assert.equal(takeWord({ newc: { median: 1, interval: null }, hrefn: iv0(-1, 0) }, "S-MIN"), "no word"); // fewer than 6 rounds
  assert.equal(takeWord({ newc: { median: 1, interval: null }, hrefn: iv0(1, 2) }, "S-MIN"), "in");
  // A bound of the kind with no number is not "out": "out" needs an interval for each bound.
  assert.equal(takeWord({ newc: null, hrefn: iv0(-5, -1) }, "S-MIN"), "no word");
  assert.equal(takeWord({ newc: iv0(-3, -1), hrefn: null }, "F-1"), "no word");
  assert.equal(takeWord({ newc: null, hrefn: null }, "C1"), "no word");
  assert.throws(() => takeWord({ newc: iv0(1, 2), hrefn: null }, "C2"), /unknown kind C2/);
  // On a run: F-1 with U1 = U5 and U2 = 0 (both bounds 0 in every round): out.
  const zero = structuredClone(A2_BASE);
  Object.assign(zero.ep9rt, { j6: 260, j7: 210, j11: 90, j12: 90 });
  assert.equal(analyzeResidual(fakeSplit(zero)).take["F-1"], "out");
  // C1 below 0: out.
  zero.ep9rt.j13 = 230;
  assert.equal(analyzeResidual(fakeSplit(zero)).take.C1, "out");
  // j14 refused: the S-MIN newc bound is null, the word comes from hrefn alone; j15 too: no word.
  const r14 = fakeSplit(A2_BASE);
  r14.refused = { "ep9rt j14": "round 3: printed x" };
  const a14 = analyzeResidual(r14);
  assert.equal(a14.bounds["S-MIN"].ep9rt.newc, null);
  assert.ok(a14.bounds["S-MIN"].ep9rt.hrefn);
  assert.equal(a14.take["S-MIN"], "in");
  r14.failed = { "ep9rt j15": "check run: exit 1" };
  assert.equal(analyzeResidual(r14).take["S-MIN"], "no word");
  // j14 refused and j3 - j15 at or below 0 in every round: no word (its newc bound was never
  // measured), not out. With j14 measured and newc at or below 0 too: out.
  const low = structuredClone(A2_BASE);
  low.ep9rt.j15 = 215;
  const r14b = fakeSplit(low);
  r14b.refused = { "ep9rt j14": "round 3: printed x" };
  assert.ok(analyzeResidual(r14b).bounds["S-MIN"].ep9rt.hrefn.interval[1] < 0);
  assert.equal(analyzeResidual(r14b).take["S-MIN"], "no word");
  low.ep9rt.j14 = 460;
  assert.equal(analyzeResidual(fakeSplit(low)).take["S-MIN"], "out");
  // F-1: j11 failed (no U5, so no newc) and U2 = 0: no word.
  const f1 = structuredClone(A2_BASE);
  f1.ep9rt.j7 = 210;
  const r11 = fakeSplit(f1);
  r11.failed = { "ep9rt j11": "check run: exit 1" };
  assert.equal(analyzeResidual(r11).take["F-1"], "no word");
  // j13 missing: C1 has no bound, and S-MIN loses newc as well.
  const r13 = fakeSplit(A2_BASE);
  r13.samples = r13.samples.filter((x) => !(x.engine === "ep9rt" && x.mode === "j13" && x.round === 4));
  const a13 = analyzeResidual(r13);
  assert.equal(a13.take.C1, "no word");
  assert.equal(a13.bounds["S-MIN"].ep9rt.newc, null);
  // Fewer than 6 rounds: no interval, no word.
  assert.deepEqual(analyzeResidual(fakeSplit(A2_BASE, 5)).take, { "F-1": "no word", C1: "no word", "S-MIN": "no word" });
  // A missing cell of the closure: no closure2, the cells named; j10 missing: no copy check.
  const r10 = fakeSplit(A2_BASE);
  r10.failed = { "ep9rt j10": "check run: exit 1", "ep9rt j7": "check run: exit 1" };
  const a10 = analyzeResidual(r10);
  assert.equal(a10.closure2, null);
  assert.deepEqual(a10.closure2Missing, ["ep9rt j7"]);
  assert.equal(a10.copyCheck, null);
  for (const id of ["U2", "X", "N", "L"]) assert.equal(a10.parts.find((p) => p.id === id).ep9rt, null, id);
  assert.ok(a10.parts.find((p) => p.id === "U1").ep9rt);
});

test("A-2 NA4: the identity per round: I + U1 + U2 + X + N + L = href - pred, for random raw ns", () => {
  let seed = 12345;
  const rnd = () => ((seed = (Math.imul(seed, 1103515245) + 12345) >>> 0) / 2 ** 32);
  const rounds = 9;
  const modes = ALL_MODES;
  const samples = [];
  for (let r = 0; r < rounds + 1; r++) for (const mode of modes) samples.push({ round: r, warmup: r === 0, engine: "ep9rt", mode, ns: Math.round(1e5 + rnd() * 9e6) + rnd() });
  // Any sample order: the pairing is by round id.
  samples.reverse();
  const cells = { kind: "cells", urls: 7, passes: 3, rounds, warmup_rounds: 1, engines: [{ name: "ep9rt", argv: ["ep9rt"] }], modes, engine_modes: {}, expect_from: "ep9rt", refused: {}, failed: {}, samples };
  const s = residualSeries(cells, "ep9rt");
  assert.equal(s.href.length, rounds);
  for (let r = 0; r < rounds; r++) {
    const lhs = s.I[r] + s.U1[r] + s.U2[r] + s.X[r] + s.N[r] + s.L[r];
    const rhs = s.href[r] - s.pred[r];
    assert.ok(Math.abs(lhs - rhs) <= 1e-9 * Math.max(1, Math.abs(s.href[r])), `round ${r}: ${lhs} != ${rhs}`);
    near(s.pred2[r], s.pred[r] + s.I[r] + s.U1[r] + s.U2[r]);
    assert.ok(Math.abs(s.href[r] - s.pred2[r] - (s.X[r] + s.N[r] + s.L[r])) <= 1e-9 * Math.max(1, Math.abs(s.href[r])));
  }
  // The values per round come from the cells of that round: round 4's I is j8 - pred of round 4.
  const at = (m, r) => samples.find((x) => x.mode === m && x.round === r + 1).ns;
  const p4 = at("s4", 4) + (at("j1", 4) - at("loop", 4)) + (at("j4", 4) - at("loop", 4)) + (at("j3", 4) - at("loop", 4));
  near(s.I[4], at("j8", 4) - p4);
});

test("A-2 NA5: the summary: the A-1 block, then the A-2 block with its closure and bound lines", () => {
  const cells = fakeSplit(A2_BASE);
  const { text, json } = summarize({ split: cells, residual: cells });
  assert.ok(text.indexOf("\nA-1 split ") >= 0 && text.indexOf("\nA-2 residual ") > text.indexOf("\nA-1 split "));
  assert.match(text, /^A-2 residual \(R39 ticket A-2; README "The A-2 residual and class reads"\): ns per URL, median \[95% interval\], paired by round; ep9rt \(url-bench build\); 31 paired rounds \(\+1 warm-up\), 10 timed passes per run, 100 URLs; provisional \(no gate host\)$/m);
  assert.match(text, /^ {2}U1 {2}j6 - j1 +cold construct \(dictionary-mode class\) +40\.0 \[40\.0-40\.1\] +node-jitless 5\.0 \[5\.0-5\.0\]$/m);
  assert.match(text, /^ {2}L {3}href - j10 +the real URL beyond its copy +-120\.1 \[-120\.2--120\.0\]$/m);
  assert.match(text, /^ {2}identity per round: href - pred = I \+ U1 \+ U2 \+ X \+ N \+ L, /m);
  assert.match(text, /^ {2}closure \(A-2\): pred2 = j8 \+ \(j6 - j1\) \+ \(j7 - j3\); pred2 \/ href = 1\.1087 \[1\.1087-1\.1087\] IQR 0\.0%; href - pred2 = -100\.1 \[[^\]]+\] ns \(= X \+ N \+ L per round\); word: fails \(the median is outside 0\.95-1\.05\)$/m);
  assert.match(text, /^ {2}copy check \(information\): j10 \/ href = 1\.1304 /m);
  assert.match(text, /^ {4}F-1 {4}new - canparse U1 - U5 = 20\.0 \[[^\]]+\] \(node-jitless 3\.0 \[[^\]]+\]\); href - new U2 = 30\.0 \[[^\]]+\] \(node-jitless 1\.0 \[[^\]]+\]\); \(new - loop U1 = 40\.0 .*, canparse - loop U5 = 20\.0 .*\) {3}P2: in$/m);
  assert.match(text, /^ {4}C1 {5}new - canparse j4 - j13 = 20\.0 \[[^\]]+\] \(node-jitless 5\.0 \[[^\]]+\]\); href - new: none {3}P2: in$/m);
  assert.match(text, /^ {4}S-MIN {2}new - canparse j1 \+ j13 - j14 - loop = 260\.3 \[[^\]]+\] \(node-jitless 85\.1 \[[^\]]+\]\); href - new j3 - j15 = 20\.0 \[[^\]]+\] \(node-jitless 10\.0 \[[^\]]+\]\) {3}P2: in$/m);
  assert.match(text, /^ {4}rule: "in" on this host when a bound's 95% interval is above 0; P2 takes a change that is "in" on both hosts$/m);
  assert.equal(json.residual.take["S-MIN"], "in");
  // The A-1 block shows node's bench modes as such, and j6 with its number.
  assert.match(text, /^ {4}j8 +951\.0 \[[^\]]+\] +- \(no bench host function in node\)$/m);
  assert.match(text, /^ {4}j6 +300\.\d \[[^\]]+\] +155\.\d \[[^\]]+\]$/m);
  // The A-1 closure still prints in the A-1 block.
  assert.match(text, /^ {2}closure \(href\): pred = s4 \+ \(j1 - loop\) /m);
  // A closure cell with no number: the no-word line.
  const miss = fakeSplit(A2_BASE);
  miss.failed = { "ep9rt j8": "check run: exit 1" };
  const t = summarize({ residual: miss }).text;
  assert.match(t, /^ {2}closure \(A-2\): pred2 = j8 \+ \(j6 - j1\) \+ \(j7 - j3\); no word \(no number for: ep9rt j8\)$/m);
  assert.match(t, /^ {2}I {3}j8 - pred +the 4 parts in one loop body +-$/m);
});

test("A-2 NA6: url-new.js on node: j6, j7 and j11-j15 print the computed lines (plain and --jitless); j8, j9, j10 and j16 need ep9UrlBench", () => {
  const urls = Array.from({ length: 20 }, (_, i) => (i % 4 === 3 ? `HTTP://EXAMPLE.ORG/a/../p${i}?q=${i}` : i % 4 === 2 ? `https://example.com/café/${i}` : `https://example.net/x${i}#h${i}`));
  const list = path.join(dir, "urlnew-a2-list.txt");
  writeFileSync(list, urls.join("\n") + "\n");
  const mixOf = (hs) => hs.reduce((m, h) => (Math.imul(m, 31) + h.charCodeAt(h.length >> 1)) >>> 0, 0);
  const lenOf = (hs) => hs.reduce((a, h) => a + h.length, 0);
  const n = urls.length;
  const hrefs = urls.map((u) => new URL(u).href);
  const ring = Array.from({ length: 16 }, (_, k) => new URL(urls[k % n]).href);
  const j3 = urls.map((_, i) => ring[i & 15]);
  const j3Line = [lenOf(j3), mixOf(j3)];
  const want = { j6: [n, 0], j7: j3Line, j11: [n, 0], j12: [n, 0], j13: [n, 0], j14: [n, 0], j15: j3Line };
  const runMode = (mode, pre = []) => spawnSync(process.execPath, [...pre, URLNEW, list, mode, "2"], { encoding: "utf8" });
  for (const pre of [[], ["--jitless"]]) {
    for (const [mode, [sum, mix]] of Object.entries(want)) {
      const r = runMode(mode, pre);
      assert.equal(r.status, 0, `${pre} ${mode}: ${r.stderr}`);
      assert.equal(r.stdout, `url-new mode=${mode} urls=${n} passes=2 sum=${sum} mix=${mix}\n`, `${pre} ${mode}`);
      assert.match(r.stderr, /^url-new ns=\d+$/m);
    }
  }
  for (const mode of ["j8", "j9", "j10", "j16"]) {
    const r = runMode(mode);
    assert.equal(r.status, 2, mode);
    assert.equal(r.stdout, "");
    assert.match(r.stderr, new RegExp(`^url-new: mode ${mode} needs the global ep9UrlBench \\(an ep9rt built with --features url-bench\\)$`, "m"));
  }
  // The same 4 with a stand-in ep9UrlBench (echo gives its argument; parse gives node's href):
  // j8, j9 and j16 count 3 per URL plus j3's sum, with j3's mix; j10 gives href's sum and mix.
  const fake = path.join(dir, "fake-bench.cjs");
  writeFileSync(fake, "globalThis.ep9UrlBench = { echo(s) { return s; }, parse(s, base, out) { try { return new URL(s, base).href; } catch { return undefined; } } };\n");
  const benchWant = { j8: [3 * n + j3Line[0], j3Line[1]], j9: [3 * n + j3Line[0], j3Line[1]], j16: [3 * n + j3Line[0], j3Line[1]], j10: [lenOf(hrefs), mixOf(hrefs)] };
  for (const [mode, [sum, mix]] of Object.entries(benchWant)) {
    const r = runMode(mode, ["--require", fake]);
    assert.equal(r.status, 0, `${mode}: ${r.stderr}`);
    assert.equal(r.stdout, `url-new mode=${mode} urls=${n} passes=2 sum=${sum} mix=${mix}\n`, mode);
  }
  // The old modes do not see the A-2 globals.
  const g = spawnSync(process.execPath, ["-e", `process.argv.splice(1, 0, ${JSON.stringify(URLNEW)}); require(${JSON.stringify(URLNEW)}); process.stderr.write("globals " + ["A2TwinPrivateDict", "A2StaticDict", "A2StaticFast", "A2TwinMin", "A2CopyURL"].filter((k) => k in globalThis).join(",") + "\\n");`, list, "j3", "1"], { encoding: "utf8" });
  assert.equal(g.status, 0, g.stderr);
  assert.match(g.stderr, /^globals $/m);
});

test("A-2 NA7: the command line: --residual, --variant-kind; summary --split --residual end to end", () => {
  assert.equal(parseArgs(["summary", "--residual", "r.json"]).residual, "r.json");
  assert.deepEqual(parseArgs(["summary", "--variant-kind", "v1=F-1", "--variant-kind", "v2=C1+S-MIN"]).variantKind, ["v1=F-1", "v2=C1+S-MIN"]);
  assert.deepEqual(parseArgs(["summary"]).variantKind, []);
  const f = path.join(dir, "probe.json");
  writeFileSync(f, JSON.stringify(fakeSplit(A2_BASE)));
  const txt = path.join(dir, "probe-summary.txt");
  const js = path.join(dir, "probe-summary.json");
  const speed = fileURLToPath(new URL("./speed.mjs", import.meta.url));
  const r = spawnSync(process.execPath, [speed, "summary", "--split", f, "--residual", f, "--txt", txt, "--json", js], { encoding: "utf8" });
  assert.equal(r.status, 0, r.stderr);
  const text = readFileSync(txt, "utf8");
  assert.match(text, /^A-1 split /m);
  assert.match(text, /^A-2 residual /m);
  assert.deepEqual(JSON.parse(readFileSync(js, "utf8")).residual.take, { "F-1": "in", C1: "in", "S-MIN": "in" });
});

test("A-2 NA8: the dict twin's prototype holds URL.prototype's keys, in order, after the same move (a table of the same kind)", () => {
  // ep9's URL.prototype string keys (crates/ep9_rt/tests/e2e/web/url_basics.out line 7, the same
  // list as node's), then its 2 symbols: [customInspectSymbol] (a class member) and @@toStringTag
  // (lib/url.js adds it in the move). At the move it has 16 keys; ep9_vm's to_dictionary gives a
  // table above LINEAR_MAX keys a hash index (PROPS_INDEXED) and a smaller one a linear scan, so
  // j7 and j9 time the lookup that url.js's href pays only when the twin has as many keys.
  const root = fileURLToPath(new URL("../../", import.meta.url));
  const urlKeys = readFileSync(path.join(root, "crates/ep9_rt/tests/e2e/web/url_basics.out"), "utf8").split("\n")[6].split(" | ");
  assert.equal(urlKeys[0], "constructor");
  assert.equal(urlKeys.at(-1), "toJSON");
  const linearMax = Number(/^pub\(crate\) const LINEAR_MAX: usize = (\d+);$/m.exec(readFileSync(path.join(root, "crates/ep9_vm/src/shape.rs"), "utf8"))[1]);
  const list = path.join(dir, "urlnew-a2-keys.txt");
  writeFileSync(list, "https://example.com/a\n");
  const probe = path.join(dir, "keys-probe.cjs");
  writeFileSync(probe, `process.on("exit", () => {
  const d = (o) => Reflect.ownKeys(o).map((k) => { const x = Object.getOwnPropertyDescriptor(o, k); return [String(k), "value" in x ? "value" : "accessor", x.enumerable, x.configurable]; });
  process.stderr.write("keys " + JSON.stringify({ dict: d(A2TwinPrivateDict.prototype), copy: d(A2CopyURL.prototype), tag: A2TwinPrivateDict.prototype[Symbol.toStringTag] }) + "\\n");
});
`);
  const r = spawnSync(process.execPath, ["--require", probe, URLNEW, list, "j7", "1"], { encoding: "utf8" });
  assert.equal(r.status, 0, r.stderr);
  const k = JSON.parse(/^keys (.*)$/m.exec(r.stderr)[1]);
  const names = (xs) => xs.map((x) => x[0]);
  assert.deepEqual(names(k.dict), [...urlKeys, "Symbol(nodejs.util.inspect.custom)", "Symbol(Symbol.toStringTag)"]);
  assert.ok(k.dict.length - 1 > linearMax, `${k.dict.length - 1} keys at the move, LINEAR_MAX ${linearMax}`);
  // The same keys and attributes as the j10 copy of url.js: the 14 members enumerable after the
  // move; constructor and the inspect symbol not; @@toStringTag a value, configurable only.
  assert.deepEqual(k.dict, k.copy);
  assert.equal(k.dict.filter((x) => x[2]).length, 14);
  assert.deepEqual(k.dict.at(-1), ["Symbol(Symbol.toStringTag)", "value", false, true]);
  assert.equal(k.tag, "URL");
});

test("A-2 NA9: the loop bookkeeping in each term (README, the known biases), on an additive cost model", () => {
  // ns per URL of each step of a loop body: C the loop step (i < urls.length, i++), Lu the urls[i]
  // load, G a string's .length get, A the add into sum, K a count step (if (x) sum++), Q the href
  // checksum (h.length, the add, mix). P: the parts; g: the href getters of the 3 rings. No step
  // costs more next to another one (no interaction), so each term is its parts plus bookkeeping.
  const [C, Lu, G, A, K, Q] = [3, 2, 5, 1, 4, 12];
  const P = { s1: 50, s2: 70, s3: 200, s4: 240, s4n: 220, j1: 250, j2: 240, j4: 210, j5: 20, j6: 290, j11: 100, j12: 80, j13: 190, j14: 180, copy: 700, url: 760, canparse: 90, new: 500 };
  const g = { j3: 100, j7: 130, j15: 80 };
  const count = (p) => C + Lu + p + K;
  const cost = {
    loop: C + Lu + G + A,
    canparse: count(P.canparse),
    new: count(P.new),
    href: C + Lu + P.url + Q,
    ...Object.fromEntries(["s1", "s2", "s3", "s4", "s4n", "j1", "j2", "j4", "j5", "j6", "j11", "j12", "j13", "j14"].map((m) => [m, count(P[m])])),
    j3: C + g.j3 + Q,
    j7: C + g.j7 + Q,
    j15: C + g.j15 + Q,
    j8: C + Lu + (P.s4 + K) + (P.j1 + K) + (P.j4 + K) + g.j3 + Q,
    j9: C + Lu + (P.s4 + K) + (P.j6 + K) + (P.j4 + K) + g.j7 + Q,
    j16: C + Lu + (P.s1 + K) + (P.j1 + K) + (P.j4 + K) + g.j3 + Q,
    j10: C + Lu + P.copy + Q,
  };
  assert.deepEqual(Object.keys(cost).sort(), [...ALL_MODES].sort());
  const rounds = 6;
  const per = 3 * 7;
  const samples = [];
  for (let r = 0; r < rounds + 1; r++) for (const mode of ALL_MODES) samples.push({ round: r, warmup: r === 0, engine: "ep9rt", mode, ns: cost[mode] * per });
  const cells = { kind: "cells", urls: 7, passes: 3, rounds, warmup_rounds: 1, engines: [{ name: "ep9rt", argv: ["ep9rt"] }], modes: ALL_MODES, engine_modes: {}, expect_from: "ep9rt", refused: {}, failed: {}, samples };
  const s = residualSeries(cells, "ep9rt");
  const at = (xs) => xs[2] / per;
  // I and I0: up by one urls[i] load and 3 x (a .length get and an add).
  assert.equal(at(s.I), 0 + Lu + 3 * (G + A));
  assert.equal(at(s.I0), 0 + Lu + 3 * (G + A));
  // N: down by the 3 count steps of j9 (j10 does not count).
  assert.equal(at(s.N), P.copy - (P.s4 + P.j6 + P.j4 + g.j7) - 3 * K);
  // href - pred holds both: the A-1 closure's own bookkeeping.
  assert.equal(at(s.href) - at(s.pred), P.url - (P.s4 + P.j1 + P.j4 + g.j3) + Lu + 3 * (G + A) - 3 * K);
  // The S-MIN new - canparse bound: 1 count step less 1 loop body.
  assert.equal(at(s.bounds["S-MIN"].newc), P.j1 + P.j13 - P.j14 + K - (G + A));
  // No bookkeeping in the rest: the bodies they pair have the same form.
  assert.equal(at(s.U1), P.j6 - P.j1);
  assert.equal(at(s.U2), g.j7 - g.j3);
  assert.equal(at(s.U5), P.j11 - P.j12);
  assert.equal(at(s.X), 0);
  assert.equal(at(s.L), P.url - P.copy);
  assert.equal(at(s.bounds["F-1"].newc), P.j6 - P.j1 - (P.j11 - P.j12));
  assert.equal(at(s.bounds.C1.newc), P.j4 - P.j13);
  assert.equal(at(s.bounds["S-MIN"].hrefn), g.j3 - g.j15);
});

// The A-2 classes read: v0 is the base url.js with the twins, v1-v3 one kept change each.
const CLASS_TWINS = { j1: 260, j3: 210, j4: 220, j6: 300, j7: 240, j11: 110, j12: 90, j13: 200, j14: 190, j15: 190 };
const CLASS_BASE = {
  v0: { loop: 10, canparse: 150, new: 800, href: 960, ...CLASS_TWINS },
  v1: { loop: 10, canparse: 140, new: 760, href: 880 },
  v2: { loop: 10, canparse: 140, new: 750, href: 870 },
  v3: { loop: 10, canparse: 160, new: 500, href: 590 },
  "node-jitless": { loop: 20, canparse: 200, new: 650, href: 700 },
  "ep9rt-default": { href: 600 },
};
const CLASS_KINDS = { v1: "F-1", v2: "C1", v3: "S-MIN" };

test("A-2 NB1: analyzeClasses on a made-up 4-variant run: falls, bounds, d words, K1, K2, keep words, total, S-B fall", () => {
  const a = analyzeClasses(fakeSplit(CLASS_BASE), { kinds: CLASS_KINDS });
  // The round factors (fakeSplit) put each median at 1.001 x the value, the interval at 1.000-1.002.
  const f = 1.001;
  assert.deepEqual(a.variants, ["v0", "v1", "v2", "v3"]);
  assert.deepEqual(a.kinds, { v0: "base", v1: "F-1", v2: "C1", v3: "S-MIN" });
  near(a.steps.v0.newc.median, 650 * f);
  near(a.steps.v3.hrefn.median, 90 * f);
  near(a.steps.v1.canparse.median, 130 * f);
  assert.deepEqual(a.changes.map((c) => `${c.from}>${c.to} ${c.kind}`), ["v0>v1 F-1", "v1>v2 C1", "v2>v3 S-MIN"]);
  const [c1, c2, c3] = a.changes;
  // F-1: bounds U1 - U5 = 40 - 20 and U2 = 30 (v0's twins); falls 30 and 40: d 10 and 10, met.
  assert.equal(c1.bound.newc.formula, "U1 - U5");
  near(c1.bound.newc.v.median, 20 * f);
  near(c1.bound.hrefn.v.median, 30 * f);
  near(c1.fall.newc.median, 30 * f);
  near(c1.fall.hrefn.median, 40 * f);
  near(c1.d.newc.v.median, 10 * f);
  assert.deepEqual([c1.d.newc.word, c1.d.hrefn.word], ["met", "met"]);
  near(c1.fall.href.median, 80 * f);
  near(c1.fall.loop.median, 0);
  assert.equal(c1.K1, true);
  assert.deepEqual(c1.K2, { ok: true, rises: [], missing: [] });
  assert.equal(c1.word, "keep (K1, K2)");
  // C1: bound j4 - j13 = 20, fall 10: d -10, the whole interval below 0: not met; no href - new bound.
  near(c2.d.newc.v.median, -10 * f);
  assert.equal(c2.d.newc.word, "not met");
  assert.equal(c2.bound.hrefn.formula, null);
  assert.equal(c2.d.hrefn.word, "no bound");
  assert.equal(c2.word, "keep (K1, K2)");
  // S-MIN: bounds 260 and 20, falls 270 and 30: met; canparse rose 140 -> 160: K2 fails, revert.
  near(c3.bound.newc.v.median, 260 * f);
  near(c3.d.hrefn.v.median, 10 * f);
  assert.deepEqual([c3.d.newc.word, c3.d.hrefn.word], ["met", "met"]);
  assert.equal(c3.K1, true);
  assert.deepEqual(c3.K2, { ok: false, rises: ["canparse"], missing: [] });
  assert.match(c3.word, /^revert \(K1 or K2 failed: K2: canparse rose/);
  // The total v0 -> v3: bounds 20 + 20 + 260 = 300 and 30 + 20 = 50; falls 310 and 70.
  assert.equal(a.total.kind, "F-1+C1+S-MIN");
  assert.equal(a.total.bound.newc.formula, "U1 - U5 + j4 - j13 + j1 + j13 - j14 - loop");
  assert.equal(a.total.bound.hrefn.formula, "U2 + j3 - j15");
  near(a.total.bound.newc.v.median, 300 * f);
  near(a.total.bound.hrefn.v.median, 50 * f);
  near(a.total.d.newc.v.median, 10 * f);
  near(a.total.d.hrefn.v.median, 20 * f);
  assert.deepEqual([a.total.d.newc.word, a.total.d.hrefn.word], ["met", "met"]);
  // S-B per variant and its fall (the same factor in a round: exact ratios).
  near(a.sb.v0.median, 960 / 700);
  near(a.sb.v3.median, 590 / 700);
  near(a.sbFall.median, 590 / 960);
  assert.equal(a.sbFall.word, "falls");
  near(a.benchCheck.median, 600 / 590);
});

test("A-2 NB1: the d word: met, short, not met, no bound, no word", () => {
  assert.equal(dWord({ median: 0, interval: [-1, 1] }, true), "met");
  assert.equal(dWord({ median: -1, interval: [-2, 0] }, true), "short");
  assert.equal(dWord({ median: -1, interval: [-2, -0.5] }, true), "not met");
  assert.equal(dWord(null, false), "no bound");
  assert.equal(dWord(null, true), "no word");
  assert.equal(dWord({ median: 3, interval: null }, true), "no word");
  // Fewer than 6 rounds: no interval, so no d word and no keep word.
  const a = analyzeClasses(fakeSplit(CLASS_BASE, 5), { kinds: CLASS_KINDS });
  assert.equal(a.changes[0].d.newc.word, "no word");
  assert.equal(a.changes[0].K1, null);
  assert.match(a.changes[0].word, /^no word/);
  assert.equal(a.sbFall.word, "no word (too few rounds)");
  assert.deepEqual(CLASS_CELLS, ["loop", "canparse", "new", "href"]);
  assert.deepEqual(CLASS_STEPS.map(([k]) => k), ["newc", "hrefn"]);
});

test("A-2 NB5: a measured K1 or K2 failure is a revert even when a cell has no number; a missing cell alone gives no word", () => {
  const two = (v1) => analyzeClasses(fakeSplit({ v0: CLASS_BASE.v0, v1 }), { kinds: { v1: "F-1" } }).changes[0];
  // v1 has no loop cell. href falls 960 -> 880 (K1 holds), canparse rises 150 -> 160 (K2 fails).
  const c = two({ canparse: 160, new: 760, href: 880 });
  assert.equal(c.K1, true);
  assert.deepEqual(c.K2, { ok: false, rises: ["canparse"], missing: ["loop"] });
  assert.equal(c.word, "revert (K1 or K2 failed: K2: canparse rose past v(k-1)'s interval; no number or no interval for: loop)");
  // href stays (K1 fails: the fall's interval is [0, 0]), no cell rises: a revert too.
  const k1 = two({ canparse: 140, new: 760, href: 960 });
  assert.equal(k1.K1, false);
  assert.deepEqual(k1.K2, { ok: null, rises: [], missing: ["loop"] });
  assert.match(k1.word, /^revert \(K1 or K2 failed: K1: the href fall's interval is not above 0; no number or no interval for: loop\)$/);
  // No failure, a cell missing: no word.
  const nw = two({ canparse: 140, new: 760, href: 880 });
  assert.deepEqual([nw.K1, nw.K2.ok], [true, null]);
  assert.equal(nw.word, "no word (no number or no interval for: loop)");
  // The summary line names both.
  const s = summarize({ classes: fakeSplit({ v0: CLASS_BASE.v0, v1: { canparse: 160, new: 760, href: 880 } }), variantKind: ["v1=F-1"] });
  assert.match(s.text, /^    K1 \(the href fall's interval above 0\): yes; K2 \(no cell's median above v0's interval\): no \(canparse; no number: loop\)$/m);
});

test("A-2 NB2: the UsageErrors of the variant engines and their kinds", () => {
  const run = fakeSplit(CLASS_BASE);
  const bad = (kinds, re, r = run) => assert.throws(() => analyzeClasses(r, { kinds }), (e) => e instanceof UsageError && re.test(e.message));
  const { v1: _drop, ...noV1 } = CLASS_BASE;
  bad({ v2: "C1", v3: "S-MIN" }, /v0\.\.vN/, fakeSplit(noV1));
  bad({}, /v0\.\.vN/, fakeSplit({ v0: CLASS_BASE.v0, "node-jitless": CLASS_BASE["node-jitless"] }));
  bad({ ...CLASS_KINDS, v0: "F-1" }, /v0 is the base/);
  bad({ v1: "F-1", v2: "C1" }, /v3 has no kind/);
  bad({ ...CLASS_KINDS, v2: "F-2" }, /a kind is F-1, C1, S-MIN/);
  bad({ ...CLASS_KINDS, v2: "C1+C1" }, /no repeat/);
  bad({ ...CLASS_KINDS, v4: "C1" }, /v4: not a variant engine/);
  // A kind in 2 variants (a fix commit after its change): its bound would count twice in the total.
  bad({ ...CLASS_KINDS, v4: "S-MIN" }, /v4=S-MIN: S-MIN is also the kind of v3/, fakeSplit({ ...CLASS_BASE, v4: CLASS_BASE.v3 }));
  bad({ v1: "F-1", v2: "C1+F-1", v3: "S-MIN" }, /v2=C1\+F-1: F-1 is also the kind of v1/);
  assert.deepEqual(parseVariantKinds(["v1=F-1", "v2=C1+S-MIN"]), { v1: "F-1", v2: "C1+S-MIN" });
  assert.throws(() => parseVariantKinds(["v1"]), UsageError);
  assert.throws(() => parseVariantKinds(["v1=F-1", "v1=C1"]), /given twice/);
  assert.throws(() => summarize({ classes: run }), /v1 has no kind/);
});

test("A-2 NB3: a + kind (a confirm variant) sums the bounds of its kinds per round", () => {
  const run = fakeSplit({ v0: CLASS_BASE.v0, v1: CLASS_BASE.v3, "node-jitless": CLASS_BASE["node-jitless"] });
  const a = analyzeClasses(run, { kinds: { v1: "F-1+C1+S-MIN" } });
  const f = 1.001;
  const c = a.changes[0];
  assert.equal(c.kind, "F-1+C1+S-MIN");
  near(c.bound.newc.v.median, (20 + 20 + 260) * f);
  near(c.bound.hrefn.v.median, (30 + 20) * f);
  near(c.d.newc.v.median, (310 - 300) * f);
  assert.deepEqual(a.total.bound, c.bound);
  // A kind with no formula for a step adds nothing: C1 alone has no href - new bound.
  assert.equal(analyzeClasses(run, { kinds: { v1: "C1" } }).changes[0].d.hrefn.word, "no bound");
  // A twin cell with no number: the sum has no number, so no word (not "no bound").
  const { j14: _gone, ...noJ14 } = CLASS_BASE.v0;
  const b = analyzeClasses(fakeSplit({ v0: noJ14, v1: CLASS_BASE.v3 }), { kinds: { v1: "F-1+S-MIN" } });
  assert.equal(b.changes[0].bound.newc.v, null);
  assert.equal(b.changes[0].d.newc.word, "no word");
  near(b.changes[0].bound.hrefn.v.median, 50 * f);
  // The comparator and the default build are not needed for the changes.
  assert.equal(b.sb.v0, null);
  assert.equal(b.benchCheck, null);
});

test("A-2 NB4: the summary block of a classes read: the label, one block per change with its keep word (also end to end)", () => {
  const run = fakeSplit(CLASS_BASE);
  const s = summarize({ classes: run, variantKind: ["v1=F-1", "v2=C1", "v3=S-MIN"] });
  const head = s.text.split("\n").find((l) => l.startsWith("A-2 classes "));
  assert.ok(head && head.endsWith(LABEL), head);
  assert.match(s.text, /variants \(ep9rt --features url-bench, one build per url\.js\): v0 base; v1 F-1; v2 C1; v3 S-MIN/);
  for (const [v, kind] of [["v1", "F-1"], ["v2", "C1"], ["v3", "S-MIN"]]) assert.match(s.text, new RegExp(`^  change ${v} ${kind} \\(v\\d -> ${v}\\):$`, "m"));
  const keep = s.text.split("\n").filter((l) => l.startsWith("    keep word: "));
  assert.deepEqual(keep.map((l) => l.split(": ")[1].split(" ")[0]), ["keep", "keep", "revert"]);
  assert.match(s.text, /^    new - canparse  fall .* vs bound U1 - U5 = .*: met$/m);
  assert.match(s.text, /^    href - new      fall .* vs no bound; d = fall - bound -: no bound$/m);
  assert.match(s.text, /^  total v0 -> v3 \(F-1\+C1\+S-MIN; the bounds summed per round; the ticket word\):$/m);
  assert.match(s.text, /^  S-B fall: href v3 \/ href v0 = 0\.6\d+ .*; word: falls$/m);
  assert.deepEqual(Object.keys(s.json.classes.sb), ["v0", "v1", "v2", "v3"]);
  // End to end: summary --classes with --variant-kind; parseArgs takes --classes.
  assert.equal(parseArgs(["summary", "--classes", "c.json"]).classes, "c.json");
  const f = path.join(dir, "classes.json");
  writeFileSync(f, JSON.stringify(run));
  const txt = path.join(dir, "classes-summary.txt");
  const js = path.join(dir, "classes-summary.json");
  const speed = fileURLToPath(new URL("./speed.mjs", import.meta.url));
  const r = spawnSync(process.execPath, [speed, "summary", "--classes", f, "--variant-kind", "v1=F-1", "--variant-kind", "v2=C1", "--variant-kind", "v3=S-MIN", "--txt", txt, "--json", js], { encoding: "utf8" });
  assert.equal(r.status, 0, r.stderr);
  assert.match(readFileSync(txt, "utf8"), /^A-2 classes /m);
  assert.equal(JSON.parse(readFileSync(js, "utf8")).classes.changes[2].K2.ok, false);
  // No kinds: a usage error (exit 2).
  const u = spawnSync(process.execPath, [speed, "summary", "--classes", f, "--txt", txt, "--json", js], { encoding: "utf8" });
  assert.equal(u.status, 2);
  assert.match(u.stderr, /v1 has no kind/);
});

// ---- the A-3 read (R39 ticket A-3; README "The A-3 boundary VM read") ----

// v0 the base engine, v1 after B-1 (the 9 numbers in one call), v2 after B-2 (the href string from
// its bytes). share9 = s4 - s4n on v0 = 50, the href step s4n - s3 = 40; B-1: href and s4 fall 40,
// the numbers cost 10 after it (s4 - s4n on v1); B-2: s4n and href fall 20.
const VM_BASE = {
  v0: { loop: 10, canparse: 150, new: 800, href: 960, s3: 160, s4: 250, s4n: 200 },
  v1: { loop: 10, canparse: 150, new: 760, href: 920, s3: 160, s4: 210, s4n: 200 },
  v2: { loop: 10, canparse: 150, new: 740, href: 900, s3: 160, s4: 190, s4n: 180 },
  "node-jitless": { loop: 20, canparse: 200, new: 650, href: 700 },
  "ep9rt-default": { href: 880 },
};
const VM_KIND_LIST = ["v1=B-1", "v2=B-2"];

test("A-3 NV1: analyzeVm on a made-up 3-variant run: share9, falls, d words, K1, K2, numbers, carry, total d, net d, S-B fall", () => {
  const a = analyzeVm(fakeSplit(VM_BASE, 8), { kinds: { v1: "B-1", v2: "B-2" } });
  // 8 measured rounds: the factors 1.000 x 2, 1.001 x 3, 1.002 x 3: the median 1.001, the interval 1.000-1.002.
  const f = 1.001;
  assert.deepEqual(a.variants, ["v0", "v1", "v2"]);
  assert.deepEqual(a.kinds, { v0: "base", v1: "B-1", v2: "B-2" });
  near(a.share9.median, 50 * f);
  assert.deepEqual(a.share9.interval.map((x) => Math.round(x * 1000) / 1000), [50, 50.1]);
  near(a.hrefStep.median, 40 * f);
  near(a.numbers.v0.median, 50 * f);
  near(a.numbers.v1.median, 10 * f);
  near(a.numbers.v2.median, 10 * f);
  const [b1, b2] = a.changes;
  // B-1: href falls 40 against share9 50: d -10, the whole interval below 0: not met; K1 (href) and K2 hold.
  assert.equal(b1.kind, "B-1");
  near(b1.fall.href.median, 40 * f);
  near(b1.fall.s4.median, 40 * f);
  near(b1.d.v.median, -10 * f);
  assert.equal(b1.d.word, "not met");
  near(b1.numbers.median, 10 * f);
  near(b1.carry.median, 0);
  assert.deepEqual(b1.K1, { ok: true, targets: ["href"], information: false });
  assert.deepEqual(b1.K2, { ok: true, rises: [], missing: [] });
  assert.equal(b1.word, "keep (K1, K2)");
  // B-2: no bound; K1 reads its step cell s4n (falls 20).
  assert.equal(b2.d.v, null);
  assert.equal(b2.d.word, "no bound");
  near(b2.fall.s4n.median, 20 * f);
  near(b2.fall.href.median, 20 * f);
  assert.deepEqual(b2.K1, { ok: true, targets: ["s4n"], information: false });
  assert.equal(b2.word, "keep (K1, K2)");
  // The total v0 -> v2: href falls 60 against share9 50: d 10, met (the ticket word); net d = 60 - (50 - 10) = 20.
  assert.equal(a.total.kind, "B-1+B-2");
  near(a.total.fall.href.median, 60 * f);
  near(a.total.d.v.median, 10 * f);
  assert.equal(a.total.d.word, "met");
  near(a.total.net.v.median, 20 * f);
  assert.equal(a.total.net.word, "met");
  assert.deepEqual(a.total.K1.targets, ["href", "s4n"]);
  assert.equal(a.total.word, "keep (K1, K2)");
  // S-B per variant and its fall (the same factor in a round: exact ratios).
  near(a.sb.v0.median, 960 / 700);
  near(a.sb.v2.median, 900 / 700);
  near(a.sbFall.median, 900 / 960);
  assert.equal(a.sbFall.word, "falls");
  near(a.benchCheck.median, 880 / 900);
  assert.deepEqual(Object.keys(VM_KINDS), ["B-1", "B-2", "fix"]);
  assert.deepEqual(VM_CELLS, ["loop", "canparse", "new", "href", "s3", "s4", "s4n"]);
  assert.deepEqual(VM_API, ["loop", "canparse", "new", "href"]);
});

test("A-3 NV2: the UsageErrors of the variant engines and their kinds", () => {
  const run = fakeSplit(VM_BASE, 8);
  const bad = (kinds, re, r = run) => assert.throws(() => analyzeVm(r, { kinds }), (e) => e instanceof UsageError && re.test(e.message));
  const { v1: _drop, ...noV1 } = VM_BASE;
  bad({ v2: "B-2" }, /v0\.\.vN/, fakeSplit(noV1, 8));
  bad({}, /v0\.\.vN/, fakeSplit({ v0: VM_BASE.v0, "node-jitless": VM_BASE["node-jitless"] }, 8));
  bad({ v0: "B-1", v1: "B-1", v2: "B-2" }, /v0 is the base engine/);
  bad({ v1: "B-1" }, /v2 has no kind/);
  bad({ v1: "B-1", v2: "B-3" }, /a kind is B-1, B-2, fix/);
  bad({ v1: "B-1", v2: "B-2+B-2" }, /no repeat/);
  bad({ v1: "B-1", v2: "B-2", v3: "fix" }, /v3: not a variant engine/);
  // A kind other than fix in 2 variants; fix may be in 2.
  bad({ v1: "B-1", v2: "B-1" }, /v2=B-1: B-1 is also the kind of v1/);
  bad({ v1: "B-1+B-2", v2: "B-2" }, /v2=B-2: B-2 is also the kind of v1/);
  const three = fakeSplit({ ...VM_BASE, v3: VM_BASE.v2 }, 8);
  assert.equal(analyzeVm(three, { kinds: { v1: "B-1+fix", v2: "B-2", v3: "fix" } }).total.kind, "B-1+fix+B-2");
  assert.throws(() => summarize({ vm: run }), /v1 has no kind/);
});

test("A-3 NV3: a + kind (a confirm variant): K1 needs both target cells; the bound is share9 (B-2 adds none)", () => {
  const confirm = (v1) => analyzeVm(fakeSplit({ v0: VM_BASE.v0, v1, "node-jitless": VM_BASE["node-jitless"] }, 8), { kinds: { v1: "B-1+B-2" } }).changes[0];
  const f = 1.001;
  const c = confirm(VM_BASE.v2);
  assert.equal(c.kind, "B-1+B-2");
  assert.deepEqual(c.K1, { ok: true, targets: ["href", "s4n"], information: false });
  near(c.d.v.median, (60 - 50) * f);
  assert.equal(c.word, "keep (K1, K2)");
  // s4n does not fall (B-2's step cell): K1 fails, a revert, though href falls.
  const n = confirm({ ...VM_BASE.v2, s4n: 200, s4: 210 });
  assert.equal(n.K1.ok, false);
  assert.match(n.word, /^revert \(K1 or K2 failed: K1: the s4n fall's interval is not above 0\)$/);
});

test("A-3 NV4: a measured rise in new next to a missing loop cell is a revert; a fix variant is information and counts in the total", () => {
  // v1 has no loop cell; new rises 800 -> 820 (a paired fall wholly below 0): K2 fails.
  const { loop: _l, ...noLoop } = VM_BASE.v1;
  const a = analyzeVm(fakeSplit({ v0: VM_BASE.v0, v1: { ...noLoop, new: 820 } }, 8), { kinds: { v1: "B-1" } });
  const c = a.changes[0];
  assert.deepEqual(c.K2, { ok: false, rises: ["new"], missing: ["loop"] });
  assert.equal(c.word, "revert (K1 or K2 failed: K2: new rose (the paired fall's interval is below 0); no number or no interval for: loop)");
  // A missing cell alone: no word.
  const nw = analyzeVm(fakeSplit({ v0: VM_BASE.v0, v1: noLoop }, 8), { kinds: { v1: "B-1" } }).changes[0];
  assert.equal(nw.word, "no word (no number or no interval for: loop)");
  // A fix variant v3 (href 890): its change is information; the total reads v0 -> v3.
  const fix = analyzeVm(fakeSplit({ ...VM_BASE, v3: { ...VM_BASE.v2, href: 890, new: 730 } }, 8), { kinds: { v1: "B-1", v2: "B-2", v3: "fix" } });
  const c3 = fix.changes[2];
  assert.equal(c3.kind, "fix");
  assert.deepEqual(c3.K1, { ok: null, targets: [], information: true });
  assert.equal(c3.word, "information (fix)");
  assert.equal(c3.d.word, "no bound");
  assert.equal(fix.total.kind, "B-1+B-2+fix");
  assert.equal(fix.total.to, "v3");
  near(fix.total.fall.href.median, 70 * 1.001);
  assert.equal(fix.total.word, "keep (K1, K2)");
  // A fix variant whose API cell rises: a revert word (a measured failure is reported).
  const up = analyzeVm(fakeSplit({ ...VM_BASE, v3: { ...VM_BASE.v2, canparse: 170 } }, 8), { kinds: { v1: "B-1", v2: "B-2", v3: "fix" } });
  assert.match(up.changes[2].word, /^revert \(K1 or K2 failed: K2: canparse rose/);
  // Fewer than 6 rounds: no interval, no word.
  const few = analyzeVm(fakeSplit(VM_BASE, 5), { kinds: { v1: "B-1", v2: "B-2" } });
  assert.equal(few.total.d.word, "no word");
  assert.match(few.changes[0].word, /^no word/);
  assert.equal(few.sbFall.word, "no word (too few rounds)");
});

test("A-3 NV5: the summary block of an A-3 read (also end to end); --classes with --vm is a usage error", () => {
  const run = fakeSplit(VM_BASE, 8);
  const s = summarize({ vm: run, variantKind: VM_KIND_LIST });
  const lines = s.text.split("\n");
  const head = lines.find((l) => l.startsWith("A-3 read "));
  assert.equal(head, `A-3 read (R39 ticket A-3; README "The A-3 boundary VM read"), ns per URL, median [95% interval], paired by round; ${LABEL}`);
  assert.match(s.text, /^  the 9 numbers on v0: share9 = s4 - s4n 50\.0 \[50\.0-50\.1\]; the href step s4n - s3 40\.0 \[.*\] \(information\)$/m);
  assert.match(s.text, /^  v0 -> v1 B-1: href fall 40\.0 \[.*\] vs share9 50\.0: d -10\.0 \[.*\] not met; s4 fall 40\.0; numbers v1 10\.0; carry 0\.0; K1 yes, K2 ok: keep \(K1, K2\)$/m);
  assert.match(s.text, /^  v1 -> v2 B-2: s4n fall 20\.0 \[.*\]; href fall 20\.0 \[.*\]; K1 yes, K2 ok: keep \(K1, K2\)$/m);
  assert.match(s.text, /^  total v0 -> v2 \(B-1\+B-2\): href fall 60\.1 \[.*\] vs share9 50\.0: d 10\.0 \[.*\] met \(the ticket word\); net d 20\.0 \[.*\] met \(information: share9 less the numbers of v2, 10\.0\); K1 yes, K2 ok: keep \(K1, K2\)$/m);
  assert.match(s.text, /^  S-B ep9rt \/ node-jitless: v0 1\.3714 .*, v1 1\.3143 .*, v2 1\.2857 .*; v2 \/ v0 0\.9375 .* falls$/m);
  assert.match(s.text, /^  default build href \/ v2 href 0\.9778 .* \(information\)$/m);
  assert.deepEqual(Object.keys(s.json.vm.sb), ["v0", "v1", "v2"]);
  assert.throws(() => summarize({ classes: fakeSplit(CLASS_BASE), vm: run, variantKind: VM_KIND_LIST }), (e) => e instanceof UsageError && /--classes or --vm, not both/.test(e.message));
  // End to end: summary --vm with --variant-kind; parseArgs takes --vm.
  assert.equal(parseArgs(["summary", "--vm", "vm.json"]).vm, "vm.json");
  const f = path.join(dir, "vm.json");
  writeFileSync(f, JSON.stringify(run));
  const txt = path.join(dir, "vm-summary.txt");
  const js = path.join(dir, "vm-summary.json");
  const speed = fileURLToPath(new URL("./speed.mjs", import.meta.url));
  const r = spawnSync(process.execPath, [speed, "summary", "--vm", f, "--variant-kind", "v1=B-1", "--variant-kind", "v2=B-2", "--txt", txt, "--json", js], { encoding: "utf8" });
  assert.equal(r.status, 0, r.stderr);
  assert.match(readFileSync(txt, "utf8"), /^A-3 read /m);
  assert.equal(JSON.parse(readFileSync(js, "utf8")).vm.total.d.word, "met");
  const u = spawnSync(process.execPath, [speed, "summary", "--vm", f, "--classes", f, "--variant-kind", "v1=B-1", "--variant-kind", "v2=B-2", "--txt", txt, "--json", js], { encoding: "utf8" });
  assert.equal(u.status, 2);
  assert.match(u.stderr, /--classes or --vm, not both/);
});

test("A-3 NV6: the mode s4n: cells takes it; url-new.js on node needs ep9UrlBench for it, and with a stand-in counts the URLs that parse", () => {
  assert.deepEqual(A3_MODES, ["s4n"]);
  const list = path.join(dir, "list-a3.txt");
  writeFileSync(list, "u1\nu2\n");
  const e = tool("eng-a3", FAKE_URLNEW, "ok", path.join(dir, "n-a3"));
  const r = cmdCells({ list, script: "url-new.js", engine: [`ep9rt=${e}`], modes: ["s4", "s4n"], expectFrom: "ep9rt", rounds: 6, warmupRounds: 1, passes: 2, work: path.join(dir, "cells-a3") });
  assert.deepEqual(r.modes, ["s4", "s4n"]);
  assert.equal(splitSeries(r, "ep9rt", "s4n")?.length, 6);
  const urls = ["https://example.com/", "HTTP://EXAMPLE.ORG/a/../b", "https://example.com/café", "not a url"];
  const ulist = path.join(dir, "urlnew-a3-list.txt");
  writeFileSync(ulist, urls.join("\n") + "\n");
  const plain = spawnSync(process.execPath, [URLNEW, ulist, "s4n", "2"], { encoding: "utf8" });
  assert.equal(plain.status, 2);
  assert.equal(plain.stdout, "");
  assert.match(plain.stderr, /^url-new: mode s4n needs the global ep9UrlBench \(an ep9rt built with --features url-bench\)$/m);
  const fake = path.join(dir, "fake-bench-a3.cjs");
  writeFileSync(fake, "globalThis.ep9UrlBench = { parseNoNumbers(s, base, out) { try { return new URL(s, base).href; } catch { return undefined; } } };\n");
  const r2 = spawnSync(process.execPath, ["--require", fake, URLNEW, ulist, "s4n", "2"], { encoding: "utf8" });
  assert.equal(r2.status, 0, r2.stderr);
  assert.equal(r2.stdout, "url-new mode=s4n urls=4 passes=2 sum=3 mix=0\n");
});
