#!/usr/bin/env node
// ep9 code, not ported from ada-url (R38 section 9.4: the differential tool, node side).
//
// node_ref: the node side of differential run (a) of research 38 section 9.4 (the port
// crates/ep9_url against node's `new URL`, which runs ada 4.0.0 in node 26). It reads the input
// lines of crates/ep9_url/examples/urldiff.rs (JSON lines, the same file) and writes one answer
// line per input line, for tools/url-ref/compare.mjs. Not a test: CI never runs it.
//
//   node tools/url-ref/node_ref.mjs url | setters < JSON lines
//
//   input line   url: a JSON string (the input) or an array [input, base]
//                setters: an object {"input": s, "base": s or null, "setters": [[name, value],
//                ...]}: the setter chain on the URL of input and base (name = href, protocol,
//                username, password, host, hostname, port, pathname, search or hash). A
//                "limit" member stops the run: node has no length limit (R38 section 2.3)
//                JSON.parse keeps a lone surrogate (\uD800); `new URL` and the setters take
//                USVString, so it becomes U+FFFD there, as urldiff's transcoder makes it
//   answer       "fail" (`new URL` throws: the input, or the base), or JSON: url mode
//                {"href": s}; setters mode {"href": s, "steps": [s0, s1, ...]}, the href after
//                the chain and the href before the first setter (s0) and after each setter.
//                node's URL gives no offsets and its setters give no result (a setter that
//                fails leaves the URL as it was; only href throws, and the chain goes on), so
//                the line has no "numbers" and no "results"
//
// A line that is not in the form of its mode stops the run (exit 2, its line number on stderr).
import { readFileSync } from "node:fs";

/** The setter names of a chain (the URL Standard attributes with a setter). */
const SETTERS = new Set(["href", "protocol", "username", "password", "host", "hostname", "port", "pathname", "search", "hash"]);

/** The answer line of a URL, or "fail". */
function answer(make) {
  let url;
  try {
    url = make();
  } catch {
    return "fail";
  }
  return url;
}

/** One url-mode line, or null when it is not in the form. */
function urlLine(value) {
  let input;
  let base;
  if (typeof value === "string") {
    input = value;
  } else if (Array.isArray(value) && value.length === 2 && value.every((v) => typeof v === "string")) {
    [input, base] = value;
  } else {
    return null;
  }
  const url = answer(() => (base === undefined ? new URL(input) : new URL(input, base)));
  return url === "fail" ? url : JSON.stringify({ href: url.href });
}

/** One setters-mode line, or null when it is not in the form. */
function settersLine(value) {
  if (value === null || typeof value !== "object" || Array.isArray(value) || typeof value.input !== "string") {
    return null;
  }
  if (Object.keys(value).some((k) => !["input", "base", "setters"].includes(k))) {
    return null;
  }
  const base = value.base ?? null;
  const steps = value.setters;
  if ((base !== null && typeof base !== "string") || !Array.isArray(steps)) {
    return null;
  }
  for (const s of steps) {
    if (!Array.isArray(s) || s.length !== 2 || !SETTERS.has(s[0]) || typeof s[1] !== "string") {
      return null;
    }
  }
  const url = answer(() => (base === null ? new URL(value.input) : new URL(value.input, base)));
  if (url === "fail") {
    return url;
  }
  // The href before the first setter, then the href after each setter.
  const hrefs = [url.href];
  for (const [name, v] of steps) {
    try {
      url[name] = v;
    } catch {
      // Only href throws (an input that does not parse); the URL stays as it was.
    }
    hrefs.push(url.href);
  }
  return JSON.stringify({ href: url.href, steps: hrefs });
}

function main() {
  const mode = process.argv[2];
  if (process.argv.length !== 3 || (mode !== "url" && mode !== "setters")) {
    process.stderr.write("usage: node_ref.mjs url | setters < JSON lines\n");
    process.exit(2);
  }
  const text = readFileSync(0, "utf8");
  const lines = text.split("\n");
  if (lines.length > 0 && lines[lines.length - 1] === "") lines.pop();
  const out = [];
  for (let i = 0; i < lines.length; i++) {
    let value;
    try {
      value = JSON.parse(lines[i].replace(/\r$/, ""));
    } catch {
      value = undefined;
    }
    const line = value === undefined ? null : mode === "url" ? urlLine(value) : settersLine(value);
    if (line === null) {
      process.stderr.write(`node_ref.mjs: line ${i + 1} is not a ${mode} line\n`);
      process.exit(2);
    }
    out.push(line);
  }
  process.stdout.write(out.length === 0 ? "" : `${out.join("\n")}\n`);
}

main();
