// node --test tools/url-ref/compare.test.mjs
// The K classifier (compare.mjs) on small cases: the line forms (urldiff, ada_ref, node_ref), the
// host and Punycode helpers, the 2 Unicode tests on a few lines in the form of the Unicode 17.0.0
// files (written here, not the files), rule 1 (a K feature counts only when the port equals ada,
// or a host holds an unassigned code point and explains the first divergence, or --rucd names
// the case), the port against ada when node agrees, each K row of a level 1 case, the summary,
// and the command line (exit 0, 1, 2; no case bytes without --show). Not a CI step (R38 section
// 9.4 keeps tools/url-ref out of CI).
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

import {
  classify,
  compare,
  FormatError,
  hostOf,
  K5_LIMIT,
  loadUcd,
  parseArgs,
  parseCase,
  parseResult,
  punycodeDecode,
  sameResult,
  toUnicodeHost,
  ucdFrom,
} from "./compare.mjs";

const COMPARE = path.join(path.dirname(fileURLToPath(import.meta.url)), "compare.mjs");

// A few lines in the form of UnicodeData.txt (code point; name; category; ...).
const UNICODE_DATA = [
  "0030;DIGIT ZERO;Nd;0;EN;;0;0;0;N;;;;;",
  "0031;DIGIT ONE;Nd;0;EN;;1;1;1;N;;;;;",
  "0041;LATIN CAPITAL LETTER A;Lu;0;L;;;;;N;;;;0061;",
  "0061;LATIN SMALL LETTER A;Ll;0;L;;;;;N;;;0041;;0041",
  "0062;LATIN SMALL LETTER B;Ll;0;L;;;;;N;;;0042;;0042",
  "0065;LATIN SMALL LETTER E;Ll;0;L;;;;;N;;;0045;;0045",
  "00DF;LATIN SMALL LETTER SHARP S;Ll;0;L;;;;;N;;;;;",
  "00E9;LATIN SMALL LETTER E WITH ACUTE;Ll;0;L;0065 0301;;;;N;;;00C9;;00C9",
  "0301;COMBINING ACUTE ACCENT;Mn;230;NSM;;;;;N;;;;;",
  "05D0;HEBREW LETTER ALEF;Lo;0;R;;;;;N;;;;;",
  "0627;ARABIC LETTER ALEF;Lo;0;AL;;;;;N;;;;;",
  "0661;ARABIC-INDIC DIGIT ONE;Nd;0;AN;;1;1;1;N;;;;;",
  "200C;ZERO WIDTH NON-JOINER;Cf;0;BN;;;;;N;;;;;",
  "4E00;<CJK Ideograph, First>;Lo;0;L;;;;;N;;;;;",
  "9FFF;<CJK Ideograph, Last>;Lo;0;L;;;;;N;;;;;",
  "",
].join("\n");

// A few lines in the form of DerivedBidiClass.txt: the @missing defaults (long names), then lines
// (short names).
const DERIVED_BIDI_CLASS = [
  "# DerivedBidiClass-17.0.0.txt",
  "# @missing: 0000..10FFFF; Left_To_Right",
  "# @missing: 0590..05FF; Right_To_Left",
  "# @missing: 0600..07BF; Arabic_Letter",
  "0030..0039    ; EN # Nd  [10] DIGIT ZERO..DIGIT NINE",
  "0301          ; NSM # Mn       COMBINING ACUTE ACCENT",
  "0591..05BD    ; NSM # Mn  [45] HEBREW ACCENT ETNAHTA..HEBREW POINT METEG",
  "0661          ; AN # Nd       ARABIC-INDIC DIGIT ONE",
  "200C          ; BN # Cf       ZERO WIDTH NON-JOINER",
  "",
].join("\n");

const UCD = ucdFrom(UNICODE_DATA, DERIVED_BIDI_CLASS);

const ok = (href, extra = {}) => ({ href, ...extra });
const c = (input, base = null, setters = []) => ({ input, base, setters });

test("the result lines: fail, ok + an href and 9 numbers (a space in the href), the setter results, JSON", () => {
  assert.equal(parseResult("fail"), null);
  assert.deepEqual(parseResult("ok https://example.com/ 6 8 8 19 4294967295 19 4294967295 4294967295 2"), {
    href: "https://example.com/",
    numbers: [6, 8, 8, 19, 4294967295, 19, 4294967295, 4294967295, 2],
  });
  assert.deepEqual(parseResult("ok data:,a 1 2 5 5 5 5 4294967295 5 4294967295 4294967295 0"), {
    href: "data:,a 1 2",
    numbers: [5, 5, 5, 5, 4294967295, 5, 4294967295, 4294967295, 0],
  });
  // The setters mode of urldiff and ada_ref: one character per setter, also none.
  assert.deepEqual(parseResult("ok sc:x 3 3 3 3 4294967295 3 4294967295 4294967295 0 [tf-]"), {
    href: "sc:x",
    numbers: [3, 3, 3, 3, 4294967295, 3, 4294967295, 4294967295, 0],
    results: [true, false, null],
  });
  assert.deepEqual(parseResult("ok data:a [b] 5 5 5 5 4294967295 5 4294967295 4294967295 1 []"), {
    href: "data:a [b]",
    numbers: [5, 5, 5, 5, 4294967295, 5, 4294967295, 4294967295, 1],
    results: [],
  });
  // node_ref: JSON with the href only.
  assert.deepEqual(parseResult('{"href":"sc:x"}'), { href: "sc:x" });
  assert.deepEqual(parseResult('{"href":"sc:x","results":[true,false,null]}'), { href: "sc:x", results: [true, false, null] });
  for (const bad of [
    "",
    "ok https://example.com/",
    "https://example.com/ 6 8 8 19 4294967295 19 4294967295 4294967295 2",
    "ok https://e/ 1 2 3 4 5 6 7 8 x",
    "ok https://e/ 1 2 3 4 5 6 7 8 9 [x]",
    "ok [t]",
    "{nope",
    '{"href":1}',
    '{"href":"a:","numbers":[1]}',
    '{"href":"a:","results":[1]}',
  ]) {
    assert.throws(() => parseResult(bad), FormatError, JSON.stringify(bad));
  }
});

test("the case lines: a string, [input, base], an object with a base and setters", () => {
  assert.deepEqual(parseCase('"http://a"'), c("http://a"));
  assert.deepEqual(parseCase('["/x","http://b/"]'), c("/x", "http://b/"));
  assert.deepEqual(parseCase('{"input":"x","base":"http://b/","setters":[["host","h"],["hash",""]]}'), c("x", "http://b/", [["host", "h"], ["hash", ""]]));
  // A lone surrogate survives the JSON reader.
  assert.equal(parseCase('"\\ud800"').input, "\ud800");
  for (const bad of [
    "x",
    "1",
    "null",
    "[1]",
    '["a"]',
    '["a","b","c"]',
    '["a",null]',
    '{"base":"a"}',
    '{"input":"a","base":1}',
    '{"input":"a","setters":[["nope","v"]]}',
    '{"input":"a","setters":{}}',
    // A limit is not a level 1 case (node has none).
    '{"input":"a","limit":60,"setters":[]}',
  ]) {
    assert.throws(() => parseCase(bad), FormatError, bad);
  }
});

test("equal results: the href, and the numbers and setter results that both give", () => {
  assert.ok(sameResult(null, null));
  assert.ok(!sameResult(null, ok("a:")));
  assert.ok(sameResult(ok("a:", { numbers: [1, 2, 3, 4, 5, 6, 7, 8, 9] }), ok("a:")));
  assert.ok(!sameResult(ok("a:", { numbers: [1, 2, 3, 4, 5, 6, 7, 8, 9] }), ok("a:", { numbers: [1, 2, 3, 4, 5, 6, 7, 8, 0] })));
  assert.ok(!sameResult(ok("a:", { results: [true] }), ok("a:", { results: [false] })));
  assert.ok(!sameResult(ok("a:", { results: [true] }), ok("a:", { results: [true, true] })));
  assert.ok(!sameResult(ok("a:"), ok("b:")));
});

test("the host of an href", () => {
  assert.equal(hostOf("https://example.com/a"), "example.com");
  assert.equal(hostOf("https://u:p@host.invalid:8080/a?b#c"), "host.invalid");
  assert.equal(hostOf("http://[::1]:80/"), "[::1]");
  assert.equal(hostOf("file:///C:/x"), "");
  assert.equal(hostOf("sc://h?q"), "h");
  assert.equal(hostOf("sc://h#f"), "h");
  assert.equal(hostOf("sc:/.//p"), null);
  assert.equal(hostOf("mailto:x"), null);
});

test("Punycode: RFC 3492 sample A, short labels, the invalid forms", () => {
  assert.equal(punycodeDecode("egbpdaj6bu4bxfgehfvwxn"), "\u0644\u064a\u0647\u0645\u0627\u0628\u062a\u0643\u0644\u0645\u0648\u0634\u0639\u0631\u0628\u064a\u061f");
  assert.equal(punycodeDecode("mgb"), "\u0627");
  assert.equal(punycodeDecode("zca"), "\u00df");
  assert.equal(punycodeDecode("ab-j1t"), "a\u200cb");
  assert.equal(punycodeDecode("e-xbb"), "e\u0301");
  assert.equal(punycodeDecode("1-zmc"), "1\u0627");
  assert.equal(punycodeDecode("e28h"), "\u{1f600}");
  assert.equal(punycodeDecode("a-"), "a");
  assert.equal(punycodeDecode(""), "");
  for (const bad of ["-", "-a", "999999999999", "a\u00e9", "!"]) {
    assert.equal(punycodeDecode(bad), null, bad);
  }
  assert.equal(toUnicodeHost("1.xn--mgb.XN--zca.xn--!.example"), "1.\u0627.\u00df.xn--!.example");
});

test("the Unicode tests: assigned (First/Last ranges), R/AL/AN with the @missing defaults", () => {
  assert.ok(UCD.assigned(0x41) && UCD.assigned(0x4e00) && UCD.assigned(0x5000) && UCD.assigned(0x9fff));
  assert.ok(!UCD.assigned(0x42) && !UCD.assigned(0xa000) && !UCD.assigned(0x10ffff));
  assert.ok(UCD.rtl(0x627) && UCD.rtl(0x661) && UCD.rtl(0x5d0) && UCD.rtl(0x5ff) && UCD.rtl(0x7bf));
  assert.ok(!UCD.rtl(0x41) && !UCD.rtl(0x31) && !UCD.rtl(0x5a0) && !UCD.rtl(0x7c0) && !UCD.rtl(0x200c));
  assert.throws(() => ucdFrom("nope", ""), FormatError);
  assert.throws(() => ucdFrom("", "0041 L"), FormatError);
});

test("equal, and rule 1: a K feature counts only when the port equals ada", () => {
  assert.equal(classify(c("x"), null, null, null, UCD).cls, "equal");
  assert.equal(classify(c("x"), ok("a:"), ok("a:"), undefined, UCD).cls, "equal");
  // K1's feature, and ada = node (so the port differs from ada): a port bug, not K1.
  const node = ok("https://1.xn--mgb/");
  assert.deepEqual(classify(c("https://1.\u0627/"), null, node, node, UCD), { cls: "unexplained", reason: "port != ada" });
  assert.deepEqual(classify(c("https://1.\u0627/"), null, node, null, UCD), { cls: "K1", reason: "port = ada" });
  assert.deepEqual(classify(c("https://1.\u0627/"), null, node, undefined, UCD), { cls: "unexplained", reason: "no ada result" });
  // An ASCII difference has no K row even when the port equals ada.
  assert.deepEqual(classify(c("http://a/"), ok("http://a/"), ok("http://a/x"), ok("http://a/"), UCD), { cls: "unexplained", reason: "no K row" });
  assert.deepEqual(classify(c("http://a/"), ok("http://a/"), ok("http://a/x"), ok("http://a/y"), UCD), { cls: "unexplained", reason: "port != ada" });
});

test("port = node is no reason to skip ada: the fields both give are compared", () => {
  const port = ok("https://a/p", { numbers: [6, 8, 8, 9, 4294967295, 9, 4294967295, 4294967295, 2] });
  const node = ok("https://a/p");
  // ada fails: a port bug that node does not show.
  assert.deepEqual(classify(c("https://a/p"), port, node, null, UCD), { cls: "unexplained", reason: "port != ada" });
  // node gives no numbers; ada's differ from the port's.
  const adaOther = ok("https://a/p", { numbers: [6, 8, 8, 9, 4294967295, 10, 4294967295, 4294967295, 2] });
  assert.deepEqual(classify(c("https://a/p"), port, node, adaOther, UCD), { cls: "unexplained", reason: "port != ada" });
  // Setter results that node does not give.
  const p = ok("https://a/", { results: [true] });
  assert.deepEqual(classify(c("https://a/", null, [["port", "1"]]), p, ok("https://a/"), ok("https://a/", { results: [false] }), UCD), {
    cls: "unexplained",
    reason: "port != ada",
  });
  assert.equal(classify(c("https://a/p"), port, node, ok("https://a/p"), UCD).cls, "equal");
  // The waiver: an unassigned code point in the host, and ada fails (the parse), or ada's host
  // holds it (any side's host shows the input's host).
  assert.equal(classify(c("x"), ok("https://xn--wl7a/"), ok("https://xn--wl7a/"), null, UCD).cls, "equal");
  assert.equal(classify(c("x"), ok("https://a/"), ok("https://a/"), ok("https://xn--wl7a/"), UCD).cls, "equal");
});

test("the waiver: the host must explain the first divergence, and only a special host is decoded", () => {
  // An opaque host is ASCII: xn--zva is not U+0378 there. A pathname bug of the port stays
  // unexplained.
  assert.equal(toUnicodeHost("xn--zva"), "\u0378");
  const chain = [["pathname", "/b"]];
  const ada = ok("foo://xn--zva/b", { results: [true] });
  assert.deepEqual(classify(c("foo://xn--zva/a", null, chain), ok("foo://xn--zva/a", { results: [true] }), ada, ada, UCD), {
    cls: "unexplained",
    reason: "port != ada",
  });
  // Opaque hosts that differ (the host explains the divergence): still not decoded, no waiver.
  assert.deepEqual(classify(c("x"), ok("foo://xn--zva/"), ok("foo://a/"), ok("foo://a/"), UCD), { cls: "unexplained", reason: "port != ada" });
  // A special host with an unassigned code point, the same on all sides: the first divergence is
  // the path, so the host does not explain it.
  const adaS = ok("https://xn--wl7a/b", { results: [true] });
  assert.deepEqual(classify(c("x", null, chain), ok("https://xn--wl7a/a", { results: [true] }), adaS, adaS, UCD), {
    cls: "unexplained",
    reason: "port != ada",
  });
  assert.deepEqual(classify(c("x"), ok("https://xn--wl7a/a"), ok("https://xn--wl7a/b"), ok("https://xn--wl7a/b"), UCD), {
    cls: "unexplained",
    reason: "port != ada",
  });
  // The first setter that differs sets the host: the waiver holds.
  const hostChain = [["host", "h"], ["pathname", "/b"]];
  const nodeH = ok("https://xn--wl7a/b", { results: [true, true] });
  assert.deepEqual(classify(c("https://a/", null, hostChain), ok("https://a/b", { results: [false, true] }), nodeH, nodeH, UCD), {
    cls: "K6",
    reason: "unassigned in Unicode 17",
  });
  // The host explains port != node, but not port != ada (equal results and hosts): no waiver.
  assert.deepEqual(classify(c("https://a/", null, hostChain), ok("https://a/b", { results: [false, true] }), nodeH, ok("https://a/c", { results: [false, true] }), UCD), {
    cls: "unexplained",
    reason: "port != ada",
  });
  // A pathname setter differs first: no waiver.
  assert.deepEqual(
    classify(c("https://a/", null, [["pathname", "/b"], ["host", "h"]]), ok("https://a/", { results: [false, true] }), ok("https://xn--wl7a/b", { results: [true, true] }), nodeH, UCD),
    { cls: "unexplained", reason: "port != ada" },
  );
});

test("the host rows: the host must explain the first divergence of the port and node", () => {
  // port = ada; the hosts are equal and non-ASCII, the paths differ: no K row (not K6).
  const port = ok("https://xn--zca/a");
  assert.deepEqual(classify(c("x"), port, ok("https://xn--zca/b"), port, UCD), { cls: "unexplained", reason: "no K row" });
  // Opaque hosts that differ: ASCII as they stand, so no K6.
  const opaque = ok("foo://xn--zca/");
  assert.deepEqual(classify(c("x"), opaque, ok("foo://xn--9ca/"), opaque, UCD), { cls: "unexplained", reason: "no K row" });
  // The same hosts in a special URL: K6.
  assert.equal(classify(c("x"), ok("https://xn--zca/"), ok("https://xn--9ca/"), ok("https://xn--zca/"), UCD).cls, "K6");
  // K2 needs it too: a joiner in both hosts, and a pathname setter differs first.
  const p = ok("https://xn--ab-j1t/a", { results: [true] });
  assert.deepEqual(classify(c("x", null, [["pathname", "/a"]]), p, ok("https://xn--ab-j1t/", { results: [false] }), p, UCD), {
    cls: "unexplained",
    reason: "no K row",
  });
});

test("--rucd: the replay of run (b) explains port != ada, so rule 1 holds; its lines are checked", () => {
  // U+00DF (assigned): the port and ada differ, no waiver. With --rucd the case is equal when
  // node agrees with the port, and a K row (K6) when node differs.
  const port = ok("https://xn--zca/");
  const ada = ok("https://ss/");
  assert.deepEqual(classify(c("x"), port, port, ada, UCD), { cls: "unexplained", reason: "port != ada" });
  assert.equal(classify(c("x"), port, port, ada, UCD, true).cls, "equal");
  assert.deepEqual(classify(c("x"), port, ok("https://xn--9ca/"), ada, UCD, true), { cls: "K6", reason: "port = ada by R-UCD" });
  // node gives ada's result: the class R-UCD, whatever the hosts (here ASCII, after a setter).
  assert.deepEqual(classify(c("x"), null, ada, ada, UCD, true), { cls: "R-UCD", reason: "node = ada" });
  assert.deepEqual(classify(c("x"), ok("https://a/"), ok("https://b/"), ok("https://b/", { numbers: [6, 8, 8, 9, 4294967295, 9, 4294967295, 4294967295, 2] }), UCD, true), {
    cls: "R-UCD",
    reason: "node = ada",
  });
  // Without --rucd the same case is unexplained (port != ada).
  assert.deepEqual(classify(c("x"), null, ada, ada, UCD), { cls: "unexplained", reason: "port != ada" });
  // An ASCII difference with node (node != ada) still has no K row.
  assert.deepEqual(classify(c("x"), ok("https://a/"), ok("https://a/x"), ok("https://b/"), UCD, true), { cls: "unexplained", reason: "no K row" });
  const files = {
    cases: '"https://\u00df/"\n"https://a/"\n',
    port: '{"href":"https://xn--zca/"}\n{"href":"https://a/"}\n',
    node: '{"href":"https://xn--zca/"}\n{"href":"https://a/"}\n',
    ada: '{"href":"https://ss/"}\n{"href":"https://a/"}\n',
  };
  assert.equal(compare(files, UCD).unexplained, 1);
  const { lines, unexplained } = compare({ ...files, rucd: "1\n" }, UCD);
  assert.equal(unexplained, 0);
  assert.ok(lines.includes("R-UCD 0 (node = ada; --rucd names 1 cases: port != ada, explained by the replay of run (b))"));
  for (const bad of ["2\n", "3\n", "0\n", "x\n", "1\n1\n"]) {
    assert.throws(() => compare({ ...files, rucd: bad }, UCD), FormatError, bad);
  }
});

test("node form: node's binding parses the href again before each setter", () => {
  // The chain of the run (U3): host "localhost", then protocol "file", then protocol "https".
  // ada and the port keep "https://localhost/x"; node takes "file:" (its file URL keeps the host
  // "localhost") and then parses "file://localhost/x" again ("file:///x": an empty host), so
  // the last protocol setter refuses and the href stays "file://localhost/x".
  const chain = c("https://a/x", null, [["host", "localhost"], ["protocol", "file"], ["protocol", "https"]]);
  const port = ok("https://localhost/x", { results: [true, true, true] });
  const node = ok("file://localhost/x");
  const formed = ok("file://localhost/x", { results: [true, true, false] });
  assert.deepEqual(classify(chain, port, node, port, UCD), { cls: "unexplained", reason: "no K row" });
  assert.deepEqual(classify(chain, port, node, port, UCD, false, { port: formed, ada: formed }), { cls: "node form", reason: "port = ada" });
  // The port and ada must agree in node's form too, and give node's result.
  const other = ok("file://localhost/x", { results: [true, true, true] });
  assert.equal(classify(chain, port, node, port, UCD, false, { port: formed, ada: other }).cls, "unexplained");
  assert.equal(classify(chain, port, node, port, UCD, false, { port: port, ada: port }).cls, "unexplained");
  // port != ada is not hidden by node's form.
  assert.deepEqual(classify(chain, port, node, ok("https://b/x"), UCD, false, { port: formed, ada: formed }), { cls: "unexplained", reason: "port != ada" });
});

test("rule 1, its second branch: a host with a code point that Unicode 17 does not assign", () => {
  // U+A000 (xn--wl7a) is not in the fixture's UnicodeData lines: "unassigned" here. The port
  // differs from ada, and the branch makes the case a K row (a non-ASCII host: K6).
  assert.equal(toUnicodeHost("xn--wl7a"), "\ua000");
  assert.deepEqual(classify(c("x"), ok("https://xn--zca/"), ok("https://xn--wl7a/"), ok("https://other/"), UCD), {
    cls: "K6",
    reason: "unassigned in Unicode 17",
  });
  assert.deepEqual(classify(c("x"), null, ok("https://xn--wl7a/"), ok("https://xn--wl7a/"), UCD), {
    cls: "K6",
    reason: "unassigned in Unicode 17",
  });
  // A host whose code points are all assigned: the branch does not hold.
  assert.deepEqual(classify(c("x"), ok("https://xn--zca/"), ok("https://xn--9ca/"), ok("https://other/"), UCD), { cls: "unexplained", reason: "port != ada" });
  // An ASCII host is never "unassigned", whatever the lines hold (U+0042 is not in them).
  assert.deepEqual(classify(c("x"), ok("https://b/"), ok("https://bb/"), ok("https://other/"), UCD), { cls: "unexplained", reason: "port != ada" });
});

test("K1: node parses a Bidi domain with a label that holds no R, AL or AN; the port fails", () => {
  assert.equal(classify(c("x"), null, ok("https://1.xn--mgb/"), null, UCD).cls, "K1");
  assert.equal(classify(c("x"), null, ok("https://a.xn--4db/"), null, UCD).cls, "K1");
  // A label with an AN digit (U+0661, xn--9hb) makes a Bidi domain too.
  assert.equal(toUnicodeHost("xn--9hb"), "\u0661");
  assert.equal(classify(c("x"), null, ok("https://a.xn--9hb/"), null, UCD).cls, "K1");
  // Every label holds an R or AL code point: not K1 (a non-ASCII host: K6).
  assert.equal(classify(c("x"), null, ok("https://xn--mgb.xn--4db/"), null, UCD).cls, "K6");
  // The port parses and node fails: not K1.
  assert.equal(classify(c("x"), ok("https://1.xn--mgb/"), null, ok("https://1.xn--mgb/"), UCD).cls, "K6");
});

test("K2: a host with U+200C or U+200D", () => {
  assert.equal(classify(c("x"), null, ok("https://xn--ab-j1t/"), null, UCD).cls, "K2");
  assert.equal(toUnicodeHost("xn--ab-m1t"), "a\u200db");
  assert.equal(classify(c("x"), null, ok("https://xn--ab-m1t/"), null, UCD).cls, "K2");
  assert.equal(classify(c("x"), ok("https://xn--ab-j1t/"), null, ok("https://xn--ab-j1t/"), UCD).cls, "K2");
});

test("K3: both parse, and node's host is not NFC", () => {
  assert.equal(classify(c("x"), ok("https://xn--9ca/"), ok("https://xn--e-xbb/"), ok("https://xn--9ca/"), UCD).cls, "K3");
  // node's host is NFC: not K3 (a non-ASCII host: K6).
  assert.equal(classify(c("x"), ok("https://xn--e-xbb/"), ok("https://xn--9ca/"), ok("https://xn--e-xbb/"), UCD).cls, "K6");
});

test("K4: a drive letter against a file: base, then a setter", () => {
  const port = ok("file:///C:/y");
  const node = ok("file:///C:/x");
  for (const input of ["C|/x", "c|", " \tC|\\x", "file:C:/x", "FILE:c:", "file:c|"]) {
    assert.equal(classify(c(input, "file:///a/b", [["pathname", "y"]]), port, node, port, UCD).cls, "K4", input);
  }
  // A letter and ":" with no "file:" is a scheme: "C:/x" is the URL "c:/x", not K4.
  for (const input of ["C:/x", "c:", " C:\\x"]) {
    assert.equal(classify(c(input, "file:///a/b", [["pathname", "y"]]), port, node, port, UCD).cls, "unexplained", input);
  }
  // No setter, no file: base, or no drive letter: not K4 (ASCII hosts: no K row).
  assert.equal(classify(c("C|/x", "file:///a/b"), port, node, port, UCD).cls, "unexplained");
  assert.equal(classify(c("C|/x", "http://a/", [["pathname", "y"]]), port, node, port, UCD).cls, "unexplained");
  assert.equal(classify(c("C|x/y", "file:///a/b", [["pathname", "y"]]), port, node, port, UCD).cls, "unexplained");
  assert.equal(classify(c("CD:/x", "file:///a/b", [["pathname", "y"]]), port, node, port, UCD).cls, "unexplained");
  // The results: a side that fails, or a first difference that node did not refuse, is not K4.
  const k4 = (setters, p, n) => classify(c("C|/x", "file:///a/b", setters), p, n, p, UCD).cls;
  assert.equal(k4([["pathname", "y"]], null, node), "unexplained");
  assert.equal(k4([["pathname", "y"]], ok("file:///C:/y", { results: [true] }), ok("file:///C:/x", { results: [false] })), "K4");
  assert.equal(k4([["hostname", "h"]], ok("file://h/C:/x", { results: [true] }), ok("file:///C:/x", { results: [false] })), "K4");
  assert.equal(k4([["search", "q"], ["pathname", "y"]], ok("file:///C:/y?q", { results: [null, true] }), ok("file:///C:/x", { results: [null, false] })), "K4");
  assert.equal(k4([["port", "1"]], ok("file:///C:/x", { results: [true] }), ok("file:///C:/y", { results: [false] })), "unexplained");
  assert.equal(k4([["pathname", "y"]], ok("file:///C:/x", { results: [false] }), ok("file:///C:/y", { results: [true] })), "unexplained");
  assert.equal(k4([["pathname", "y"]], ok("file:///C:/y", { results: [true] }), ok("file:///C:/x", { results: [true] })), "unexplained");
});

test("K5: the port parses an ASCII host longer than 16,384 bytes, node fails", () => {
  const long = ok(`https://${"a".repeat(K5_LIMIT + 1)}/`);
  assert.equal(classify(c("x"), long, null, long, UCD).cls, "K5");
  const edge = ok(`https://${"a".repeat(K5_LIMIT)}/`);
  assert.deepEqual(classify(c("x"), edge, null, edge, UCD), { cls: "unexplained", reason: "no K row" });
  // node parses and the port fails: not K5.
  assert.equal(classify(c("x"), null, long, null, UCD).cls, "unexplained");
});

test("K6: another non-ASCII host; setter results count as a difference", () => {
  assert.equal(classify(c("x"), null, ok("https://xn--zca/"), null, UCD).cls, "K6");
  const p = ok("https://xn--zca/", { results: [false] });
  const n = ok("https://xn--zca/", { results: [true] });
  assert.equal(classify(c("x", null, [["host", "\u00df"]]), p, n, p, UCD).cls, "K6");
});

test("the summary: counts, reasons, no case bytes without show", () => {
  // The 3 line forms mixed; a file may end with a newline or not.
  const files = {
    cases: '"https://a/secret-path"\n"https://1.\\u0627/"\n{"input":"https://b/other-secret"}\n',
    port: 'ok https://a/secret-path 6 8 8 9 4294967295 9 4294967295 4294967295 2\nfail\n{"href":"https://b/other-secret"}\n',
    node: '{"href":"https://a/secret-path"}\n{"href":"https://1.xn--mgb/"}\n{"href":"https://b/x"}',
    ada: '{"href":"https://a/secret-path"}\nfail\n{"href":"https://b/y"}',
  };
  const { lines, unexplained } = compare(files, UCD);
  assert.equal(unexplained, 1);
  assert.deepEqual(lines, [
    "compare: 3 cases: 1 equal, 2 differ",
    "K1 1",
    "K2 0",
    "K3 0",
    "K4 0",
    "K5 0",
    "K6 0",
    "R-UCD 0 (node = ada; --rucd names 0 cases: port != ada, explained by the replay of run (b))",
    "node form 0 (port = ada; in node's form the port and ada give node's result; not run)",
    "unexplained 1 (port != ada 1, no ada result 0, no K row 0)",
    "#2 K1 (port = ada)",
    "#3 unexplained (port != ada)",
  ]);
  assert.ok(!lines.join("\n").includes("secret"));
  const shown = compare(files, UCD, true).lines.join("\n");
  assert.ok(shown.includes("other-secret") && shown.includes("\u0627"));
  // A side with another line count is a format error.
  assert.throws(() => compare({ ...files, ada: "fail\n" }, UCD), /--ada: 1 lines for 3 cases/);
});

test("the command line: exit 0, 1 and 2", () => {
  const dir = mkdtempSync(path.join(os.tmpdir(), "url-ref-compare-"));
  try {
    const write = (name, text) => {
      const p = path.join(dir, name);
      writeFileSync(p, text);
      return p;
    };
    // loadUcd reads the 2 files of a folder.
    const ucdDir = mkdtempSync(path.join(dir, "ucd-"));
    writeFileSync(path.join(ucdDir, "UnicodeData.txt"), UNICODE_DATA);
    writeFileSync(path.join(ucdDir, "DerivedBidiClass.txt"), DERIVED_BIDI_CLASS);
    assert.ok(loadUcd(ucdDir).rtl(0x627));
    const cases = write("cases.jsonl", '"https://a/secret-path"\n');
    const same = write("same.out", "ok https://a/secret-path 6 8 8 9 4294967295 9 4294967295 4294967295 2\n");
    const other = write("other.out", '{"href":"https://a/other"}\n');
    const run = (...args) => spawnSync(process.execPath, [COMPARE, ...args], { encoding: "utf8" });
    const base = ["--cases", cases, "--port", same, "--ucd", ucdDir];

    let r = run(...base, "--node", same, "--ada", same);
    assert.equal(r.status, 0, r.stderr);
    assert.match(r.stdout, /^compare: 1 cases: 1 equal, 0 differ\n/);

    r = run(...base, "--node", other, "--ada", other);
    assert.equal(r.status, 1, r.stderr);
    assert.match(r.stdout, /#1 unexplained \(port != ada\)/);
    assert.ok(!r.stdout.includes("secret"));
    r = run(...base, "--node", other, "--ada", other, "--show");
    assert.ok(r.stdout.includes("secret-path"));

    assert.equal(run(...base, "--node", same).status, 2);
    assert.equal(run(...base, "--node", same, "--ada", write("bad.out", "nope\n")).status, 2);
    assert.equal(run(...base, "--node", same, "--ada", same, "--extra").status, 2);
    // A --ucd folder without the 2 files.
    assert.equal(run("--cases", cases, "--port", same, "--node", same, "--ada", same, "--ucd", dir).status, 2);
    // --rucd: case 1 differs from ada, the replay explains it, node agrees with the port: equal.
    const rucd = write("rucd.txt", "1\n");
    r = run(...base, "--node", same, "--ada", other, "--rucd", rucd);
    assert.equal(r.status, 0, r.stderr);
    assert.match(r.stdout, /^compare: 1 cases: 1 equal, 0 differ\nK1 0\n(?:K\d 0\n){5}R-UCD 0 \(node = ada; --rucd names 1 cases/);
    // A --rucd line that names a case with port = ada.
    assert.equal(run(...base, "--node", same, "--ada", same, "--rucd", rucd).status, 2);
    // node form: port = ada, node differs; in node's form both give node's result.
    r = run(...base, "--node", other, "--ada", same, "--port-node-form", other, "--ada-node-form", other);
    assert.equal(r.status, 0, r.stderr);
    assert.match(r.stdout, /\nnode form 1 \(port = ada; in node's form the port and ada give node's result\)\n/);
    assert.equal(run(...base, "--node", other, "--ada", same, "--port-node-form", other).status, 2);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("the arguments: each once, all 5 given, --rucd and the node form files may be", () => {
  assert.deepEqual(parseArgs(["--cases", "c", "--port", "p", "--node", "n", "--ada", "a", "--ucd", "u", "--show"]), {
    cases: "c",
    port: "p",
    node: "n",
    ada: "a",
    ucd: "u",
    show: true,
  });
  assert.equal(parseArgs(["--cases", "c", "--port", "p", "--node", "n", "--ada", "a", "--ucd", "u", "--rucd", "r"]).rucd, "r");
  assert.equal(parseArgs(["--cases", "c", "--port", "p", "--node", "n", "--ada", "a", "--ucd", "u", "--ada-node-form", "f"])["ada-node-form"], "f");
  assert.throws(() => parseArgs(["--rucd", "r", "--rucd", "s"]), FormatError);
  assert.throws(() => parseArgs(["--cases", "c", "--cases", "d"]), FormatError);
  assert.throws(() => parseArgs(["--cases"]), FormatError);
  assert.throws(() => parseArgs(["--cases", "c", "--port", "p", "--node", "n", "--ada", "a"]), /--ucd is missing/);
});
