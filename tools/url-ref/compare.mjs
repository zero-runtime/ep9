#!/usr/bin/env node
// The K classifier of the node differential (docs/research/38-ada-url-port.md, R38 section 2.3,
// the node difference ledger, and section 9.4, differential (a) level 1; phase U3). The port
// (crates/ep9_url) and node (ada 4.0.0) may give different results only in the K classes of
// R38 section 2.3; every other difference is a bug in the port. This tool reads one run of the
// 3 programs on one corpus and puts each case in a class:
//
//   port = node, and port = ada                           -> equal
//   port = node, port != ada                              -> unexplained (port != ada): node
//                                                            agreeing does not hide what ada shows
//   port != node, and rule 1 holds (the port equals ada   -> the K row that the case shows,
//     C++ v4.1.1 on the case)                                or "unexplained (no K row)"
//   port != node, rule 1 does not hold                    -> unexplained (port != ada)
//
// "The port equals ada" also holds for a case that --rucd names with the digest of its port and
// ada lines: the port and ada differ, and the replay of run (b) (tools/url-ref/run-b.py,
// run-chains.py: rule R-UCD of R38 section 6.3, both directions) showed on those 2 answers that
// the table data of Unicode 17 and of ada's Unicode 18 make all of the difference. Nothing else
// explains a port/ada difference (R38's rule 1 also names a host with a code point that Unicode
// 17 does not assign; that alone proves nothing, so this tool does not take it). Such a case
// where node gives ada's result is the class R-UCD, not a K row: node's ada 4.0.0 acts as ada
// v4.1.1 there, so the port differs from node only as it differs from ada (by the table data).
// The K rows are tried when node differs from ada too.
//
// The class "node form" (setter chains): node's URL setters do not call ada's setters on one
// URL; the binding (node v26.14.0 src/node_url.cc:482-565) parses the href again before each
// setter, and the URL takes the result only when the setter gives true (search and hash:
// always). A case is "node form" when port = ada (or R-UCD), and the port and ada in that form
// (--port-node-form: urldiff setters --reparse; --ada-node-form: ada_ref setters --reparse)
// give the same result, which is node's.
//
// A setter chain gives the URL before the first setter (state 0) and the URL after each setter
// (state i after setter i - 1) on each side. The first divergence of 2 sides that parse is the
// first state where they differ (the href, and the numbers and setter result when both give
// them); in url mode the one URL is state 0.
//
// The K rows a case can show at level 1 (URL parse and setter chains), first match wins:
//
//   K4  the input is parsed against a file: base and reaches the file state with a Windows drive
//       letter: "file:" and a drive letter ("file:C:/x", "file:c|"), or a letter and "|" ("C|/x";
//       a letter and ":" start a scheme, so "C:/x" is the URL "c:/x" whatever the base). Both
//       sides parse to the same state 0, and the first divergence is after a pathname, host or
//       hostname setter that node refused (its href stays the one before) and the port applied
//       (its href changes): node sets has_opaque_path, so these setters refuse
//   K5  the port parses, node fails, and the port's host is longer than 16,384 bytes
//   K1  the port fails, node parses, and node's host (its xn-- labels decoded) is a Bidi domain
//       (a label holds a code point of Bidi_Class R, AL or AN) with a label that holds none
//       (node skips CheckBidi on such a label: "1" in "1.<U+0627>")
//   K2  a host of a side that parses holds U+200C or U+200D (ContextJ)
//   K3  both parse to other hosts, and node's host (decoded) is not NFC (node's NFC quick check)
//   K6  a host of a side that parses holds a code point above U+007F (the stale v4.0.0 tables)
//   K7  URLPattern: not a level 1 case (block C, route URL-K7); its 6 lines are in
//       crates/ep9_url/PORT.md, "The K7 lines"
//
// K1, K2, K3, K5 and K6 are host rows: the host must explain the first divergence of the port
// and node. A side fails (then the hosts are those of state 0, the parse), or the first
// divergence is at state 0 or after an href, host or hostname setter, and the 2 hosts of that
// state differ; the rows read the hosts of that state. Rule 1 is checked first, so a port bug
// in CheckBidi or ContextJ cannot hide as K1 or K2 (critic FIDELITY-1). Only the host of a
// special URL went through domain-to-ASCII, so only its xn-- labels are decoded; an opaque host
// (a URL that is not special) is ASCII as it stands. K1 reads Bidi_Class from the Unicode
// 17.0.0 DerivedBidiClass.txt of --ucd (with its @missing defaults): the folder that
// crates/ep9_url/data/fetch-ucd.sh fills (phase U2).
//
// Input: the line protocol of crates/ep9_url/examples/urldiff.rs (the port), tools/url-ref/
// ada_ref.c (ada C++ v4.1.1) and tools/url-ref/node_ref.mjs (node's `new URL`):
//
//   --cases  the input file of the 3 programs, one JSON value per line: a string (the input), an
//            array [input, base] (url mode), or {"input": s, "base": s or null, "setters":
//            [[name, value], ...]} (setters mode: a setter chain on the URL that input and base
//            give; name = href, protocol, username, password, host, hostname, port, pathname,
//            search or hash). A "limit" member is not a level 1 case (node has no limit: R38
//            section 2.3) and stops the run
//   --port, --node, --ada   one line per case, in the same order:
//            fail                               the parse failed
//            ok <href> <9 numbers>              url mode of urldiff and ada_ref: the href and the
//                                               9 numbers (the href can hold a space in an opaque
//                                               path: the 9 numbers are the last 9 words)
//            ok <href> <9 numbers>\t<r> <href> <9 numbers>...
//                                               setters mode: state 0, then for each setter a tab,
//                                               its result r (t true, f false, - for search and
//                                               hash: they give nothing) and the state after it (an
//                                               href holds no tab)
//            {"href": s, "numbers": [9 numbers], "results": [true/false/null, ...], "steps":
//            [s0, s1, ...]}                     the same as JSON; numbers, results and steps (the
//                                               href of each state; the last is href) are optional
//                                               (node_ref gives {"href": s}, and in setters mode
//                                               {"href": s, "steps": [...]}: node's URL gives no
//                                               offsets and its setters no result)
//   --rucd   (optional) one line per case where the port and ada differ and the replay of run (b)
//            explains it (above): "<case line> <SHA-256 of the port line, a newline and the ada
//            line, in lower case hex>"; a digest of other lines stops the run
//   --port-node-form, --ada-node-form   (optional, both or neither) the port and ada answers in
//            node's form (above), one line per case
//   Two results are equal when both fail, or the hrefs are equal and so are the numbers, the
//   results and the states (each href, and the numbers when both give them) that both sides give.
//
// Output: one summary line, one line per class (each K row, R-UCD and node form, also at 0; the
// R-UCD line also counts the --rucd cases), the unexplained count with its 3 reasons, then one
// line per case that differs: "#<line> <class> (<reason>)". No byte of a
// case is printed (the corpora of the fuzz targets go through this tool, and the fuzz rule of
// fuzz/README.md holds: no input bytes leave the run); --show adds each case and its 3 results.
//
//   node tools/url-ref/compare.mjs --cases c.jsonl --port p.out --node n.out --ada a.out \
//     --ucd <dir> [--rucd r.txt] [--port-node-form pf.out --ada-node-form af.out] [--show]
//   node --test tools/url-ref/compare.test.mjs          (the tests; not a CI step: R38 section 9.4
//                                                         keeps tools/url-ref out of CI)
//
// Exit status: 0 no case is unexplained (the line of R38 section 9.4: 0 unexplained); 1 a case is
// unexplained; 2 usage error or a line that is not in the form above.
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

/** The K rows of a level 1 case, in the order the classifier tries them (header). */
export const K_ROWS = ["K1", "K2", "K3", "K4", "K5", "K6"];

/** The reasons of an unexplained case. */
export const REASONS = ["port != ada", "no ada result", "no K row"];

/** The setter names of a chain (the URL Standard attributes with a setter). */
export const SETTERS = ["href", "protocol", "username", "password", "host", "hostname", "port", "pathname", "search", "hash"];

/** node's ada 4.0.0 limit on a to_ascii input (K5; a400 src/ada_idna.cpp:6210). */
export const K5_LIMIT = 16384;

/** A line that is not in the form of the header (exit 2). */
export class FormatError extends Error {}

/** One line of --cases as {input, base, setters} (header). */
export function parseCase(line, where = "case") {
  let value;
  try {
    value = JSON.parse(line);
  } catch {
    throw new FormatError(`${where}: not JSON`);
  }
  if (typeof value === "string") {
    return { input: value, base: null, setters: [] };
  }
  if (Array.isArray(value)) {
    if (value.length !== 2 || value.some((v) => typeof v !== "string")) {
      throw new FormatError(`${where}: an array that is not [input, base]`);
    }
    return { input: value[0], base: value[1], setters: [] };
  }
  if (value === null || typeof value !== "object" || typeof value.input !== "string") {
    throw new FormatError(`${where}: neither a string, nor [input, base], nor an object with an input string`);
  }
  if (value.limit !== undefined) {
    throw new FormatError(`${where}: a limit (node has none: not a level 1 case)`);
  }
  const base = value.base ?? null;
  if (base !== null && typeof base !== "string") {
    throw new FormatError(`${where}: the base is neither a string nor null`);
  }
  const setters = value.setters ?? [];
  if (!Array.isArray(setters)) {
    throw new FormatError(`${where}: setters is not an array`);
  }
  for (const s of setters) {
    if (!Array.isArray(s) || s.length !== 2 || !SETTERS.includes(s[0]) || typeof s[1] !== "string") {
      throw new FormatError(`${where}: a setter is not [name, value]`);
    }
  }
  return { input: value.input, base, setters };
}

/** The setter result of a state word: t true, f false, - null. */
const RESULT_CHARS = { t: true, f: false, "-": null };

/** "<href> <9 numbers>" as {href, numbers}, or null when it is not in that form. */
function hrefAndNumbers(text) {
  const words = text.split(" ");
  if (words.length < 10) {
    return null;
  }
  const numbers = words.slice(-9).map((w) => (/^\d+$/.test(w) ? Number(w) : NaN));
  return isNumbers(numbers) ? { href: words.slice(0, -9).join(" "), numbers } : null;
}

/** One result line as null (fail) or {href, numbers?, results?, steps?} (header); steps are the
 * states, each {href, numbers?}. */
export function parseResult(line, where = "result") {
  if (line === "fail") {
    return null;
  }
  if (line.startsWith("{")) {
    let value;
    try {
      value = JSON.parse(line);
    } catch {
      throw new FormatError(`${where}: not JSON`);
    }
    if (typeof value.href !== "string") {
      throw new FormatError(`${where}: no href string`);
    }
    const out = { href: value.href };
    if (value.numbers !== undefined) {
      if (!isNumbers(value.numbers)) {
        throw new FormatError(`${where}: numbers is not 9 whole numbers`);
      }
      out.numbers = value.numbers;
    }
    if (value.results !== undefined) {
      if (!Array.isArray(value.results) || value.results.some((r) => r !== true && r !== false && r !== null)) {
        throw new FormatError(`${where}: results is not a list of true, false and null`);
      }
      out.results = value.results;
    }
    if (value.steps !== undefined) {
      const steps = value.steps;
      if (!Array.isArray(steps) || steps.length === 0 || steps.some((h) => typeof h !== "string") || steps[steps.length - 1] !== value.href) {
        throw new FormatError(`${where}: steps is not a list of hrefs that ends with the href`);
      }
      if (out.results !== undefined && out.results.length !== steps.length - 1) {
        throw new FormatError(`${where}: results and steps do not go together`);
      }
      out.steps = steps.map((href) => ({ href }));
    }
    return out;
  }
  if (!line.startsWith("ok ")) {
    throw new FormatError(`${where}: neither fail, nor "ok <href> <9 numbers>", nor JSON`);
  }
  const parts = line.slice(3).split("\t");
  const first = hrefAndNumbers(parts[0]);
  if (first === null) {
    throw new FormatError(`${where}: "ok" and not an href and 9 numbers`);
  }
  if (parts.length === 1) {
    return first;
  }
  const steps = [first];
  const results = [];
  for (const part of parts.slice(1)) {
    const state = /^[tf-] /.test(part) ? hrefAndNumbers(part.slice(2)) : null;
    if (state === null) {
      throw new FormatError(`${where}: a state that is not "<t, f or -> <href> <9 numbers>"`);
    }
    results.push(RESULT_CHARS[part[0]]);
    steps.push(state);
  }
  const last = steps[steps.length - 1];
  return { href: last.href, numbers: last.numbers, results, steps };
}

function isNumbers(list) {
  return Array.isArray(list) && list.length === 9 && list.every((n) => Number.isSafeInteger(n) && n >= 0);
}

/** Whether 2 results are equal (header). */
export function sameResult(a, b) {
  if (a === null || b === null) {
    return a === b;
  }
  if (a.href !== b.href) {
    return false;
  }
  if (a.numbers && b.numbers && a.numbers.some((n, i) => n !== b.numbers[i])) {
    return false;
  }
  if (a.results && b.results && (a.results.length !== b.results.length || a.results.some((r, i) => r !== b.results[i]))) {
    return false;
  }
  if (a.steps && b.steps && (a.steps.length !== b.steps.length || a.steps.some((s, i) => !sameState(s, b.steps[i])))) {
    return false;
  }
  return true;
}

/** Whether 2 states are equal: the hrefs, and the numbers when both give them. */
function sameState(a, b) {
  return a.href === b.href && !(a.numbers && b.numbers && a.numbers.some((n, i) => n !== b.numbers[i]));
}

/** The states of a result that parses: its steps, or (url mode) the one URL. */
function statesOf(r) {
  return r.steps ?? [r];
}

/** Whether 2 results that parse both give states, as many on each side. */
function staged(a, b) {
  return a.steps !== undefined && b.steps !== undefined && a.steps.length === b.steps.length;
}

/**
 * The first divergence of 2 results that parse (header): the index of the first state where
 * they differ (the href, the numbers when both give them, and from state 1 on the result of the
 * setter before it when both give it), or -1. When a side gives no states (url mode), the 2
 * URLs are compared as state 0.
 */
export function firstDivergence(a, b) {
  if (!staged(a, b)) {
    return sameState(a, b) ? -1 : 0;
  }
  for (let i = 0; i < a.steps.length; i++) {
    const results = i > 0 && a.results && b.results && a.results[i - 1] !== b.results[i - 1];
    if (!sameState(a.steps[i], b.steps[i]) || results) {
      return i;
    }
  }
  return -1;
}

/**
 * The host of a serialized href (ASCII), or null when it has none: after "scheme://", up to the
 * path, query or fragment, without the credentials and the port.
 */
export function hostOf(href) {
  const colon = href.indexOf(":");
  if (colon < 0 || !href.startsWith("//", colon + 1)) {
    return null;
  }
  let rest = href.slice(colon + 3);
  const end = rest.search(/[/?#]/);
  if (end >= 0) {
    rest = rest.slice(0, end);
  }
  const at = rest.lastIndexOf("@");
  if (at >= 0) {
    rest = rest.slice(at + 1);
  }
  if (rest.startsWith("[")) {
    const close = rest.indexOf("]");
    return close < 0 ? rest : rest.slice(0, close + 1);
  }
  const port = rest.indexOf(":");
  return port < 0 ? rest : rest.slice(0, port);
}

// RFC 3492 (Punycode) parameters.
const BASE = 36;
const TMIN = 1;
const TMAX = 26;
const SKEW = 38;
const DAMP = 700;
const INITIAL_BIAS = 72;
const INITIAL_N = 128;

function adapt(delta, points, first) {
  let d = first ? Math.floor(delta / DAMP) : Math.floor(delta / 2);
  d += Math.floor(d / points);
  let k = 0;
  while (d > ((BASE - TMIN) * TMAX) >> 1) {
    d = Math.floor(d / (BASE - TMIN));
    k += BASE;
  }
  return k + Math.floor(((BASE - TMIN + 1) * d) / (d + SKEW));
}

function digitOf(c) {
  if (c >= 0x30 && c <= 0x39) return c - 0x30 + 26;
  if (c >= 0x41 && c <= 0x5a) return c - 0x41;
  if (c >= 0x61 && c <= 0x7a) return c - 0x61;
  return -1;
}

/** The code points of a Punycode string (the part after "xn--"), or null when it is not valid. */
export function punycodeDecode(input) {
  const out = [];
  const last = input.lastIndexOf("-");
  const basic = last > 0 ? last : 0;
  for (let j = 0; j < basic; j++) {
    const c = input.charCodeAt(j);
    if (c >= 0x80) return null;
    out.push(c);
  }
  let n = INITIAL_N;
  let i = 0;
  let bias = INITIAL_BIAS;
  for (let pos = last > 0 ? last + 1 : 0; pos < input.length; ) {
    const old = i;
    let w = 1;
    for (let k = BASE; ; k += BASE) {
      if (pos >= input.length) return null;
      const digit = digitOf(input.charCodeAt(pos++));
      if (digit < 0) return null;
      i += digit * w;
      if (i > 0x7fffffff) return null;
      const t = k <= bias ? TMIN : k >= bias + TMAX ? TMAX : k - bias;
      if (digit < t) break;
      w *= BASE - t;
      if (w > 0x7fffffff) return null;
    }
    bias = adapt(i - old, out.length + 1, old === 0);
    n += Math.floor(i / (out.length + 1));
    i %= out.length + 1;
    if (n > 0x10ffff) return null;
    out.splice(i, 0, n);
    i++;
  }
  return String.fromCodePoint(...out);
}

/** The special schemes of the URL Standard: their hosts go through domain-to-ASCII. */
const SPECIAL = new Set(["http", "https", "ws", "wss", "ftp", "file"]);

/**
 * The host of a state as the classifier reads it (header), or null when the side fails or the
 * href has no host: a special URL's host with its xn-- labels decoded, an opaque host as it is.
 */
function hostText(state) {
  const host = state === null ? null : hostOf(state.href);
  if (host === null) {
    return null;
  }
  const scheme = state.href.slice(0, state.href.indexOf(":")).toLowerCase();
  return SPECIAL.has(scheme) ? toUnicodeHost(host) : host;
}

/** A host with each "xn--" label decoded (a label that does not decode stays as it is). */
export function toUnicodeHost(host) {
  return host
    .split(".")
    .map((label) => {
      if (!label.toLowerCase().startsWith("xn--")) return label;
      const decoded = punycodeDecode(label.slice(4));
      return decoded === null ? label : decoded;
    })
    .join(".");
}

/** The Bidi classes that make a Bidi domain (RFC 5893 section 1.4: R, AL, AN; long and short names). */
const RTL_CLASSES = new Set(["R", "AL", "AN", "Right_To_Left", "Arabic_Letter", "Arabic_Number"]);

/**
 * The Unicode test of the classifier from the text of DerivedBidiClass.txt (Unicode 17.0.0):
 * rtl(cp), whether its Bidi_Class is R, AL or AN (the @missing defaults first, then the lines).
 */
export function ucdFrom(derivedBidiClass) {
  const rtl = new Uint8Array(0x110000);
  const lines = [];
  for (const line of derivedBidiClass.split("\n")) {
    const missing = line.match(/^#\s*@missing:\s*([0-9A-Fa-f]+)\.\.([0-9A-Fa-f]+)\s*;\s*(\w+)/);
    if (missing) {
      // The @missing lines come in the file's order, the whole range first.
      rtl.fill(RTL_CLASSES.has(missing[3]) ? 1 : 0, parseInt(missing[1], 16), parseInt(missing[2], 16) + 1);
      continue;
    }
    const body = line.replace(/#.*/, "").trim();
    if (body === "") continue;
    const m = body.match(/^([0-9A-Fa-f]+)(?:\.\.([0-9A-Fa-f]+))?\s*;\s*(\w+)$/);
    if (!m) {
      throw new FormatError("DerivedBidiClass.txt: a line that is not range ; class");
    }
    lines.push(m);
  }
  for (const m of lines) {
    const lo = parseInt(m[1], 16);
    rtl.fill(RTL_CLASSES.has(m[3]) ? 1 : 0, lo, parseInt(m[2] ?? m[1], 16) + 1);
  }
  return { rtl: (cp) => rtl[cp] === 1 };
}

/** ucdFrom on the DerivedBidiClass.txt of a folder of crates/ep9_url/data/fetch-ucd.sh. */
export function loadUcd(dir) {
  return ucdFrom(readFileSync(path.join(dir, "DerivedBidiClass.txt"), "utf8"));
}

function codePoints(s) {
  return [...s].map((c) => c.codePointAt(0));
}

/** Whether a decoded host is a Bidi domain with a label that holds no R, AL or AN (K1). */
function bidiDomainWithLtrLabel(host, ucd) {
  const labels = host.split(".").filter((l) => l !== "");
  const rtl = labels.map((l) => codePoints(l).some((cp) => ucd.rtl(cp)));
  return rtl.some(Boolean) && rtl.some((r) => !r);
}

/** Whether a text starts with a Windows drive letter (URL Standard): a letter, ":" or "|", then the end or / \ ? #. */
function startsWithDriveLetter(s) {
  return /^[A-Za-z][:|]($|[/\\?#])/.test(s);
}

/** The input as the parser sees it: the leading and trailing C0 controls and spaces cut, tabs and newlines out. */
function prepared(s) {
  return s.replace(/^[\u0000- ]+|[\u0000- ]+$/g, "").replace(/[\t\n\r]/g, "");
}

/** K4's input test (header). */
function k4Case(c) {
  if (c.setters.length === 0 || c.base === null || !/^file:/i.test(prepared(c.base))) {
    return false;
  }
  const input = prepared(c.input);
  if (/^file:/i.test(input)) {
    return startsWithDriveLetter(input.slice(5));
  }
  // No "file:": a letter and ":" start a scheme (the scheme state), so only "|" reaches the file
  // state of the base.
  return input[1] === "|" && startsWithDriveLetter(input);
}

/** The setters after which a first divergence is K4's (header). */
const K4_SETTERS = ["pathname", "host", "hostname"];

/** The setters after which the host can explain a first divergence (header). */
const HOST_SETTERS = ["href", "host", "hostname"];

/**
 * The class of one case: {cls: "equal" | "K1" .. "K6" | "R-UCD" | "node form" | "unexplained",
 * reason}. `ada` is undefined when the run has no ada result for the case. `ucd` is the value of
 * ucdFrom. `rucd`: the case is one that --rucd names (the replay of run (b) explains port !=
 * ada on these answers). `form`: {port, ada}, the results in node's form (header), or undefined.
 */
export function classify(c, port, node, ada, ucd, rucd = false, form = undefined) {
  const portIsAda = ada !== undefined && (sameResult(port, ada) || rucd);
  if (sameResult(port, node)) {
    return ada === undefined || portIsAda ? { cls: "equal", reason: "" } : { cls: "unexplained", reason: "port != ada" };
  }
  if (rucd && sameResult(node, ada)) {
    return { cls: "R-UCD", reason: "node = ada" };
  }
  if (!portIsAda) {
    return { cls: "unexplained", reason: ada === undefined ? "no ada result" : "port != ada" };
  }
  const reason = rucd ? "port = ada by R-UCD" : "port = ada";
  if (form !== undefined && sameResult(form.port, form.ada) && sameResult(form.port, node)) {
    return { cls: "node form", reason };
  }
  // The first divergence of the port and node, and the 2 states there (header); when a side
  // fails, the parse (state 0) of the other.
  const both = port !== null && node !== null;
  const at = both ? firstDivergence(port, node) : 0;
  const stateOf = (r) => {
    if (r === null) return null;
    if (!both) return statesOf(r)[0];
    return staged(port, node) ? r.steps[Math.max(at, 0)] : r;
  };
  const p = stateOf(port);
  const n = stateOf(node);
  const setter = at > 0 ? c.setters[at - 1]?.[0] : undefined;
  const portHost = p === null ? null : hostOf(p.href);
  const nodeHost = n === null ? null : hostOf(n.href);
  const nodeText = hostText(n);
  const hosts = [hostText(p), nodeText].filter((h) => h !== null);
  const hostRow = !both || ((at === 0 || HOST_SETTERS.includes(setter)) && portHost !== nodeHost);
  const k4 =
    both &&
    staged(port, node) &&
    at > 0 &&
    K4_SETTERS.includes(setter) &&
    node.steps[at].href === node.steps[at - 1].href &&
    port.steps[at].href !== port.steps[at - 1].href;
  let cls = null;
  if (k4Case(c) && k4) {
    cls = "K4";
  } else if (!hostRow) {
    cls = null;
  } else if (port !== null && node === null && portHost !== null && portHost.length > K5_LIMIT) {
    cls = "K5";
  } else if (port === null && nodeText !== null && bidiDomainWithLtrLabel(nodeText, ucd)) {
    cls = "K1";
  } else if (hosts.some((h) => /[\u200c\u200d]/.test(h))) {
    cls = "K2";
  } else if (both && nodeText !== null && portHost !== nodeHost && nodeText.normalize("NFC") !== nodeText) {
    cls = "K3";
  } else if (hosts.some((h) => /[^\u0000-\u007f]/u.test(h))) {
    cls = "K6";
  }
  return cls === null ? { cls: "unexplained", reason: "no K row" } : { cls, reason };
}

/** The lines of a file, without the empty line after the last newline. */
function linesOf(text) {
  const lines = text.split("\n");
  if (lines.length > 0 && lines[lines.length - 1] === "") lines.pop();
  return lines;
}

/**
 * The classifier on the texts of the files: {lines, unexplained}. `files` = {cases, port, node,
 * ada, rucd, portNodeForm, adaNodeForm} (texts; the last 3 may be left out, the last 2 both or
 * neither); `show` adds each case that differs and its 3 results.
 */
export function compare(files, ucd, show = false) {
  const cases = linesOf(files.cases).map((l, i) => parseCase(l, `cases line ${i + 1}`));
  const results = {};
  const hasForm = files.portNodeForm !== undefined;
  if (hasForm !== (files.adaNodeForm !== undefined)) {
    throw new FormatError("usage: --port-node-form and --ada-node-form go together");
  }
  const sides = [
    ["port", "port"],
    ["node", "node"],
    ["ada", "ada"],
    ...(hasForm ? [["portNodeForm", "port-node-form"], ["adaNodeForm", "ada-node-form"]] : []),
  ];
  const raw = {};
  for (const [side, flag] of sides) {
    const lines = linesOf(files[side]);
    if (lines.length !== cases.length) {
      throw new FormatError(`--${flag}: ${lines.length} lines for ${cases.length} cases`);
    }
    raw[side] = lines;
    results[side] = lines.map((l, i) => {
      const r = parseResult(l, `${flag} line ${i + 1}`);
      // A chain answer gives a state for the parse and one per setter, or none (url mode).
      if (r !== null && r.steps !== undefined && r.steps.length !== cases[i].setters.length + 1) {
        throw new FormatError(`${flag} line ${i + 1}: ${r.steps.length} states for ${cases[i].setters.length} setters`);
      }
      return r;
    });
  }
  // The --rucd cases: each a case line where the port and ada differ, with the digest of the 2
  // lines that the replay explained.
  const rucd = new Set();
  for (const [i, l] of linesOf(files.rucd ?? "").entries()) {
    const m = /^([1-9]\d*) ([0-9a-f]{64})$/.exec(l);
    const n = m ? Number(m[1]) : NaN;
    if (!(n <= cases.length) || rucd.has(n)) {
      throw new FormatError(`--rucd line ${i + 1}: not "<case line> <digest>", or a case named twice`);
    }
    if (sameResult(results.port[n - 1], results.ada[n - 1])) {
      throw new FormatError(`--rucd line ${i + 1}: case ${n} has port = ada`);
    }
    if (createHash("sha256").update(`${raw.port[n - 1]}\n${raw.ada[n - 1]}`).digest("hex") !== m[2]) {
      throw new FormatError(`--rucd line ${i + 1}: the replay of case ${n} explained other answers`);
    }
    rucd.add(n);
  }
  const counts = Object.fromEntries(["equal", ...K_ROWS, "R-UCD", "node form", "unexplained"].map((k) => [k, 0]));
  const reasons = Object.fromEntries(REASONS.map((r) => [r, 0]));
  const differ = [];
  cases.forEach((c, i) => {
    const form = hasForm ? { port: results.portNodeForm[i], ada: results.adaNodeForm[i] } : undefined;
    const got = classify(c, results.port[i], results.node[i], results.ada[i], ucd, rucd.has(i + 1), form);
    counts[got.cls]++;
    if (got.cls === "equal") return;
    if (got.cls === "unexplained") reasons[got.reason]++;
    differ.push(`#${i + 1} ${got.cls} (${got.reason})`);
    if (show) {
      differ.push(`  case ${JSON.stringify(c)}`);
      for (const side of ["port", "node", "ada"]) {
        differ.push(`  ${side} ${JSON.stringify(results[side][i])}`);
      }
    }
  });
  const lines = [
    `compare: ${cases.length} cases: ${counts.equal} equal, ${cases.length - counts.equal} differ`,
    ...K_ROWS.map((k) => `${k} ${counts[k]}`),
    `R-UCD ${counts["R-UCD"]} (node = ada; --rucd names ${rucd.size} cases: port != ada, explained by the replay of run (b))`,
    `node form ${counts["node form"]} (port = ada; in node's form the port and ada give node's result${hasForm ? "" : "; not run"})`,
    `unexplained ${counts.unexplained} (${REASONS.map((r) => `${r} ${reasons[r]}`).join(", ")})`,
    ...differ,
  ];
  return { lines, unexplained: counts.unexplained };
}

/** The command line (header) as {cases, port, node, ada, ucd, rucd?, port-node-form?,
 * ada-node-form?, show}. */
export function parseArgs(argv) {
  const out = { show: false };
  const names = ["cases", "port", "node", "ada", "ucd"];
  const optional = ["rucd", "port-node-form", "ada-node-form"];
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (a === "--show") {
      out.show = true;
    } else if (a.startsWith("--") && [...names, ...optional].includes(a.slice(2)) && i + 1 < argv.length && out[a.slice(2)] === undefined) {
      out[a.slice(2)] = argv[++i];
    } else {
      throw new FormatError(`usage: an unknown or repeated argument ${JSON.stringify(a)}`);
    }
  }
  for (const n of names) {
    if (out[n] === undefined) throw new FormatError(`usage: --${n} is missing`);
  }
  return out;
}

function main() {
  let result;
  try {
    const args = parseArgs(process.argv.slice(2));
    const read = (p) => readFileSync(p, "utf8");
    const files = { cases: read(args.cases), port: read(args.port), node: read(args.node), ada: read(args.ada) };
    if (args.rucd !== undefined) {
      files.rucd = read(args.rucd);
    }
    if (args["port-node-form"] !== undefined) {
      files.portNodeForm = read(args["port-node-form"]);
    }
    if (args["ada-node-form"] !== undefined) {
      files.adaNodeForm = read(args["ada-node-form"]);
    }
    result = compare(files, loadUcd(args.ucd), args.show);
  } catch (e) {
    process.stderr.write(`compare.mjs: ${e.message}\n`);
    process.exit(2);
  }
  process.stdout.write(`${result.lines.join("\n")}\n`);
  process.exit(result.unexplained === 0 ? 0 : 1);
}

if (process.argv[1] && fileURLToPath(import.meta.url) === path.resolve(process.argv[1])) {
  main();
}
