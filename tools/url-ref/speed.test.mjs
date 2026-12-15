// The runner and reader of the URL speed read (speed.mjs) on made-up runs: the line parsers, the
// orders, the S-B list filter, the readings and words, and sa, cells and counts end to end with
// fake engines and a fake valgrind (no URL data, no timing).
//   node --test tools/url-ref/speed.test.mjs
import assert from "node:assert/strict";
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { test } from "node:test";

import {
  analyzeCells,
  analyzeSa,
  aimWord,
  BAR_COMPARATOR,
  barWord,
  cachegrindIr,
  cellSchedule,
  cmdCells,
  cmdCounts,
  cmdSa,
  dhatTotals,
  LABEL,
  MODES,
  normalize,
  parseArgs,
  parseBenchLine,
  parseUrlNewNs,
  passesFor,
  rotate,
  saSchedule,
  saWord,
  sbFilter,
  scBarWord,
  summarize,
} from "./speed.mjs";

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
