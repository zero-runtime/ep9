// ep9 code, not ported from ada-url (R38 section 9.4: differential run (a) level 2, the JS side).
//
// level2.js: one script that runs on ep9rt and on node (research 38 section 9.4, run (a) level 2,
// the done line of phase U4b): `new URL`, `URL.canParse`, the getters, the 10 setters and
// node:url's domainToASCII and domainToUnicode, on the input lines of
// crates/ep9_url/examples/urldiff.rs. tools/url-ref/run-level2.py runs it on both runtimes and
// compares the answers. Not a test: CI never runs it.
//
//   ep9rt tools/url-ref/level2.js url | setters | domains <in.jsonl> > answers
//   node  tools/url-ref/level2.js url | setters | domains <in.jsonl> > answers
//
//   input line   url: a JSON string (the input) or an array [input, base]
//                setters: an object {"input": s, "base": s or null, "setters": [[name, value],
//                ...]} (no "limit": node has none)
//                domains: a JSON string (the domain)
//   answer       one JSON line per input line:
//                url: [canParse, href, origin, protocol, username, password, host, hostname,
//                port, pathname, search, hash], or [canParse, "fail", name, code, message,
//                input, base] of the exception when `new URL` throws (null for a missing one)
//                setters: {"steps": [href before the first setter, href after each setter],
//                "throws": [null, or [name, code] of the exception, for each setter],
//                "getters": [href, origin, ... hash after the chain]}, or "fail"; an href
//                setter that throws leaves the URL as it was (node_ref.mjs's rule)
//                domains: [domainToASCII(d), domainToUnicode(d)]
//
// The input file is a path (ep9rt reads no stdin with readFileSync); the answers go to stdout in
// chunks. A line that is not in the form of its mode stops the run (exit 2).
'use strict';
const fs = require('fs');
const { domainToASCII, domainToUnicode } = require('url');

const SETTERS = new Set(['href', 'protocol', 'username', 'password', 'host', 'hostname', 'port', 'pathname', 'search', 'hash']);
const GETTERS = ['href', 'origin', 'protocol', 'username', 'password', 'host', 'hostname', 'port', 'pathname', 'search', 'hash'];

function getters(url) {
  return GETTERS.map((name) => url[name]);
}

function urlLine(value) {
  let input;
  let base;
  if (typeof value === 'string') {
    input = value;
  } else if (Array.isArray(value) && value.length === 2 && value.every((v) => typeof v === 'string')) {
    [input, base] = value;
  } else {
    return null;
  }
  const can = base === undefined ? URL.canParse(input) : URL.canParse(input, base);
  let url;
  try {
    url = base === undefined ? new URL(input) : new URL(input, base);
  } catch (e) {
    return JSON.stringify([can, 'fail', e?.name, e?.code, e?.message, e?.input, e?.base]);
  }
  return JSON.stringify([can, ...getters(url)]);
}

function settersLine(value) {
  if (value === null || typeof value !== 'object' || Array.isArray(value) || typeof value.input !== 'string') {
    return null;
  }
  if (Object.keys(value).some((k) => !['input', 'base', 'setters'].includes(k))) return null;
  const base = value.base ?? null;
  const steps = value.setters;
  if ((base !== null && typeof base !== 'string') || !Array.isArray(steps)) return null;
  for (const s of steps) {
    if (!Array.isArray(s) || s.length !== 2 || !SETTERS.has(s[0]) || typeof s[1] !== 'string') return null;
  }
  let url;
  try {
    url = base === null ? new URL(value.input) : new URL(value.input, base);
  } catch {
    return '"fail"';
  }
  const hrefs = [url.href];
  const throws = [];
  for (const [name, v] of steps) {
    let thrown = null;
    try {
      url[name] = v;
    } catch (e) {
      // Only href throws (a value that does not parse); the URL stays as it was.
      thrown = [e?.name, e?.code];
    }
    hrefs.push(url.href);
    throws.push(thrown);
  }
  return JSON.stringify({ steps: hrefs, throws, getters: getters(url) });
}

function domainLine(value) {
  if (typeof value !== 'string') return null;
  return JSON.stringify([domainToASCII(value), domainToUnicode(value)]);
}

function main() {
  const [mode, path] = process.argv.slice(2);
  const run = { url: urlLine, setters: settersLine, domains: domainLine }[mode];
  if (process.argv.length !== 4 || run === undefined) {
    process.stderr.write('usage: level2.js url | setters | domains <in.jsonl>\n');
    process.exit(2);
  }
  const lines = fs.readFileSync(path, 'utf8').split('\n');
  if (lines.length > 0 && lines[lines.length - 1] === '') lines.pop();
  let chunk = [];
  for (let i = 0; i < lines.length; i++) {
    let value;
    try {
      value = JSON.parse(lines[i]);
    } catch {
      value = undefined;
    }
    const line = value === undefined ? null : run(value);
    if (line === null) {
      process.stderr.write(`level2.js: line ${i + 1} is not a ${mode} line\n`);
      process.exit(2);
    }
    chunk.push(line);
    if (chunk.length === 4096) {
      process.stdout.write(`${chunk.join('\n')}\n`);
      chunk = [];
    }
  }
  if (chunk.length > 0) process.stdout.write(`${chunk.join('\n')}\n`);
}

main();
