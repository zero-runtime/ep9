#!/usr/bin/env node
// The K classifier of the node differential (docs/research/38-ada-url-port.md, R38 section 2.3,
// the node difference ledger, and section 9.4, differential (a) level 1; phase U3). The port
// (crates/ep9_url) and node (ada 4.0.0) may give different results only in the K classes of
// R38 section 2.3; every other difference is a bug in the port. This tool reads one run of the
// 3 programs on one corpus and puts each case in a class:
//
//   port = node, and port = ada (or the waiver below)    -> equal
//   port = node, port != ada                              -> unexplained (port != ada): node
//                                                            agreeing does not hide what ada shows
//   port != node, and rule 1 holds:                       -> the K row that the case shows,
//     the port equals ada C++ v4.1.1 on the case,            or "unexplained (no K row)"
//     or the waiver: a host has a code point Unicode 17
//     does not assign
//   port != node, rule 1 does not hold                    -> unexplained (port != ada)
//
// "The port equals ada" also holds for a case that --rucd names: the port and ada differ, and
// the replay of run (b) (tools/url-ref/run-b.py, run-chains.py: rule R-UCD of R38 section 6.3,
// both directions) shows that the table data of Unicode 17 and of ada's Unicode 18 make all of
// the difference. R38's rule 1 has only the "unassigned" branch for this; the replay also takes
// the 3 code points whose Bidi_Class moved (U+1B3A, U+1B3C, U+1B42), as run (b) does since U2.
// Such a case where node gives ada's result is the class R-UCD, not a K row: node's ada 4.0.0
// acts as ada v4.1.1 there, so the port differs from node only as it differs from ada (by the
// table data). The K rows are tried when node differs from ada too.
//
// The class "node form" (setter chains): node's URL setters do not call ada's setters on one
// URL; the binding (node v26.14.0 src/node_url.cc:482-565) parses the href again before each
// setter, and the URL takes the result only when the setter gives true (search and hash:
// always). A case is "node form" when port = ada (or R-UCD), and the port and ada in that form
// (--port-node-form: urldiff setters --reparse; --ada-node-form: ada_ref setters --reparse)
// give the same result, which is node's.
//
// The waiver (rule 1, its second branch) holds for a difference of 2 sides when a host of a side
// (port, node or ada) holds a code point that Unicode 17 does not assign, and the host can explain
// the first divergence of the 2 sides: one side fails (the parse), or the first setter whose
// results both sides give and differ is href, host or hostname, or (no such setter) the 2 hosts
// differ. For port != node it must hold for port and node, and for port and ada when ada differs.
//
// The K rows a case can show at level 1 (URL parse and setter chains), first match wins:
//
//   K4  the input is parsed against a file: base and reaches the file state with a Windows drive
//       letter: "file:" and a drive letter ("file:C:/x", "file:c|"), or a letter and "|" ("C|/x";
//       a letter and ":" start a scheme, so "C:/x" is the URL "c:/x" whatever the base). The case
//       has setters, both sides parse, and when both give setter results, the first that differ is
//       a pathname, host or hostname setter that node refuses (node sets has_opaque_path, so these
//       setters refuse; a parse alone shows no difference)
//   K5  the port parses, node fails, and the port's host is longer than 16,384 bytes
//   K1  the port fails, node parses, and node's host (its xn-- labels decoded) is a Bidi domain
//       (a label holds a code point of Bidi_Class R, AL or AN) with a label that holds none
//       (node skips CheckBidi on such a label: "1" in "1.<U+0627>")
//   K2  a host of a side that parses holds U+200C or U+200D (ContextJ)
//   K3  both parse to other hosts, and node's host (decoded) is not NFC (node's NFC quick check)
//   K6  a host of a side that parses holds a code point above U+007F (the stale v4.0.0 tables)
//   K7  URLPattern: not a level 1 case (block C, route URL-K7)
//
// K1, K2, K3, K5 and K6 are host rows: each needs the host to explain the first divergence of the
// port and node (the test of the waiver). Rule 1 is checked first, so a port bug in CheckBidi or
// ContextJ cannot hide as K1 or K2 (critic FIDELITY-1). The hosts are read from the hrefs of the
// sides that parse. Only the host of a special URL went through domain-to-ASCII, so only its xn--
// labels are decoded; an opaque host (a URL that is not special) is ASCII as it stands. The code
// point tests use the Unicode 17.0.0 files of --ucd (UnicodeData.txt for the assigned code
// points, DerivedBidiClass.txt for R, AL and AN, with its @missing defaults): the folder that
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
//            ok <href> <9 numbers> [<results>]  setters mode: one character per setter, t
//                                               (true), f (false) or - (search and hash give
//                                               nothing)
//            {"href": s, "numbers": [9 numbers], "results": [true/false/null, ...]}
//                                               the same as JSON; numbers and results are
//                                               optional (node_ref gives {"href": s}: node's URL
//                                               gives no offsets and its setters no result)
//   --rucd   (optional) one case line number per line: the cases where the port and ada differ
//            and the replay of run (b) explains it (above)
//   --port-node-form, --ada-node-form   (optional, both or neither) the port and ada answers in
//            node's form (above), one line per case
//   Two results are equal when both fail, or the hrefs are equal and so are the numbers and the
//   results that both sides give.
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

/** The setter results of a "[...]" word: t true, f false, - null. */
const RESULT_CHARS = { t: true, f: false, "-": null };

/** One result line as null (fail) or {href, numbers?, results?} (header). */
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
    return out;
  }
  if (!line.startsWith("ok ")) {
    throw new FormatError(`${where}: neither fail, nor "ok <href> <9 numbers>", nor JSON`);
  }
  const words = line.slice(3).split(" ");
  let results;
  const last = words[words.length - 1];
  if (/^\[[tf-]*\]$/.test(last)) {
    results = [...last.slice(1, -1)].map((ch) => RESULT_CHARS[ch]);
    words.pop();
  }
  if (words.length < 10) {
    throw new FormatError(`${where}: "ok" and fewer than an href and 9 numbers`);
  }
  const numbers = words.slice(-9).map((w) => (/^\d+$/.test(w) ? Number(w) : NaN));
  if (!isNumbers(numbers)) {
    throw new FormatError(`${where}: the 9 words before the end are not whole numbers`);
  }
  const out = { href: words.slice(0, -9).join(" "), numbers };
  if (results !== undefined) {
    out.results = results;
  }
  return out;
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
  return true;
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
 * The host of a result as the classifier reads it (header), or null when the side fails or the
 * href has no host: a special URL's host with its xn-- labels decoded, an opaque host as it is.
 */
function hostText(result) {
  const host = result === null ? null : hostOf(result.href);
  if (host === null) {
    return null;
  }
  const scheme = result.href.slice(0, result.href.indexOf(":")).toLowerCase();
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
 * The 2 Unicode tests of the classifier from the text of UnicodeData.txt and of
 * DerivedBidiClass.txt (Unicode 17.0.0): assigned(cp), whether the code point is assigned (in
 * UnicodeData.txt, the First/Last ranges included), and rtl(cp), whether its Bidi_Class is R, AL or
 * AN (the @missing defaults first, then the lines).
 */
export function ucdFrom(unicodeData, derivedBidiClass) {
  const assigned = new Uint8Array(0x110000);
  let first = -1;
  for (const line of unicodeData.split("\n")) {
    if (line.trim() === "") continue;
    const fields = line.split(";");
    const cp = parseInt(fields[0], 16);
    if (!(cp >= 0 && cp <= 0x10ffff) || fields.length < 2) {
      throw new FormatError("UnicodeData.txt: a line that is not code point;name;...");
    }
    if (fields[1].endsWith(", First>")) {
      first = cp;
    } else if (fields[1].endsWith(", Last>") && first >= 0) {
      assigned.fill(1, first, cp + 1);
      first = -1;
    } else {
      assigned[cp] = 1;
    }
  }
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
  return { assigned: (cp) => assigned[cp] === 1, rtl: (cp) => rtl[cp] === 1 };
}

/** ucdFrom on the 2 files of a folder of crates/ep9_url/data/fetch-ucd.sh. */
export function loadUcd(dir) {
  const read = (name) => readFileSync(path.join(dir, name), "utf8");
  return ucdFrom(read("UnicodeData.txt"), read("DerivedBidiClass.txt"));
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

/** The index of the first setter whose results both sides give and differ, or -1. */
function firstResultDiff(a, b) {
  if (!a.results || !b.results) {
    return -1;
  }
  const n = Math.min(a.results.length, b.results.length);
  for (let i = 0; i < n; i++) {
    if (a.results[i] !== b.results[i]) return i;
  }
  return -1;
}

/** Whether the host can explain the first divergence of 2 sides that differ (header). */
function hostExplains(c, a, b) {
  if (a === null || b === null) {
    return true;
  }
  const i = firstResultDiff(a, b);
  if (i >= 0) {
    return ["href", "host", "hostname"].includes(c.setters[i]?.[0]);
  }
  return hostOf(a.href) !== hostOf(b.href);
}

/** K4's result test (header): both parse, and node refused the first setter that differs. */
function k4Results(c, port, node) {
  if (port === null || node === null) {
    return false;
  }
  if (!port.results || !node.results) {
    return true;
  }
  const i = firstResultDiff(port, node);
  return i >= 0 && ["pathname", "host", "hostname"].includes(c.setters[i]?.[0]) && node.results[i] === false;
}

/**
 * The class of one case: {cls: "equal" | "K1" .. "K6" | "R-UCD" | "node form" | "unexplained",
 * reason}. `ada` is undefined when the run has no ada result for the case. `ucd` is the value of
 * ucdFrom. `rucd`: the case is one that --rucd names (the replay of run (b) explains port !=
 * ada). `form`: {port, ada}, the results in node's form (header), or undefined.
 */
export function classify(c, port, node, ada, ucd, rucd = false, form = undefined) {
  const portIsAda = ada !== undefined && (sameResult(port, ada) || rucd);
  const unassigned = [port, node, ada]
    .filter((r) => r !== undefined)
    .map(hostText)
    .some((h) => h !== null && codePoints(h).some((cp) => cp > 0x7f && !ucd.assigned(cp)));
  // The waiver of the header for the difference of 2 sides.
  const waived = (a, b) => unassigned && hostExplains(c, a, b);
  if (sameResult(port, node)) {
    if (ada === undefined || portIsAda || waived(port, ada)) {
      return { cls: "equal", reason: "" };
    }
    return { cls: "unexplained", reason: "port != ada" };
  }
  if (rucd && sameResult(node, ada)) {
    return { cls: "R-UCD", reason: "node = ada" };
  }
  let reason;
  if (portIsAda) {
    reason = rucd ? "port = ada by R-UCD" : "port = ada";
    if (form !== undefined && sameResult(form.port, form.ada) && sameResult(form.port, node)) {
      return { cls: "node form", reason };
    }
  } else if (waived(port, node) && (ada === undefined || waived(port, ada))) {
    reason = "unassigned in Unicode 17";
  } else {
    return { cls: "unexplained", reason: ada === undefined ? "no ada result" : "port != ada" };
  }
  const portHost = port === null ? null : hostOf(port.href);
  const nodeHost = node === null ? null : hostOf(node.href);
  const nodeText = hostText(node);
  const hosts = [hostText(port), nodeText].filter((h) => h !== null);
  // The host rows need the host to explain the first divergence of the port and node.
  const hostRow = hostExplains(c, port, node);
  let cls = null;
  if (k4Case(c) && k4Results(c, port, node)) {
    cls = "K4";
  } else if (!hostRow) {
    cls = null;
  } else if (port !== null && node === null && portHost !== null && portHost.length > K5_LIMIT) {
    cls = "K5";
  } else if (port === null && nodeText !== null && bidiDomainWithLtrLabel(nodeText, ucd)) {
    cls = "K1";
  } else if (hosts.some((h) => /[\u200c\u200d]/.test(h))) {
    cls = "K2";
  } else if (port !== null && nodeText !== null && portHost !== nodeHost && nodeText.normalize("NFC") !== nodeText) {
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
  for (const [side, flag] of sides) {
    const lines = linesOf(files[side]);
    if (lines.length !== cases.length) {
      throw new FormatError(`--${flag}: ${lines.length} lines for ${cases.length} cases`);
    }
    results[side] = lines.map((l, i) => parseResult(l, `${flag} line ${i + 1}`));
  }
  // The --rucd cases: each a case line where the port and ada differ.
  const rucd = new Set();
  for (const [i, l] of linesOf(files.rucd ?? "").entries()) {
    const n = /^[1-9]\d*$/.test(l) ? Number(l) : NaN;
    if (!(n <= cases.length) || rucd.has(n)) {
      throw new FormatError(`--rucd line ${i + 1}: not a case line number, or named twice`);
    }
    if (sameResult(results.port[n - 1], results.ada[n - 1])) {
      throw new FormatError(`--rucd line ${i + 1}: case ${n} has port = ada`);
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
