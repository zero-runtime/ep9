#!/usr/bin/env node
// ep9 code (R40 W4-0): a fake engine for b0.test.mjs. b0-run.mjs runs it as a cell command:
//   node fake-b0-engine.mjs [--us=<n>] [--text=<word>] [--text-case=<HRk>] [--text-timed=<word>]
//                           [--exit=<n>] [--sleep=<s>] [--fail-timed] [--fail-after=<n> --count=<file>]
//                           [--sink=<n>] [--bad=<n>] [--iters-off]
//                           <b0.mjs> <HRk> <mode> (check | <warm> <iters>)
// It prints a check text ("status 200", "x-case: <HRk>", "x-mode: ok", "", "body <HRk>"; --text
// changes the body word, for every case or only for --text-case). A timed run prints after it the
// line "b0: after the timed calls" and the check text again (--text-timed changes the body word of
// this second text only), and the b0 line on stderr with ns = us x 1000 x iters (default us 1; the
// case number is added: HR3 gives us + 3), sink = (warm + iters) x the size of the text (status +
// the length of each header name and value + the body length), bad = 0.
// --exit ends with that code; --sleep waits first (the --run-timeout test); --fail-timed exits 5 in
// timed runs only; --fail-after=<n> exits 5 in a timed run after <n> timed runs (the count is kept
// in the file --count); --sink, --bad set those values; --iters-off prints iters + 1.
import { readFileSync, writeFileSync } from 'node:fs';

const opts = {};
const rest = [];
for (const a of process.argv.slice(2)) {
  const m = /^--([a-z-]+)(?:=(.*))?$/.exec(a);
  if (m && rest.length === 0) opts[m[1]] = m[2] ?? true;
  else rest.push(a);
}
const [, id, mode, a, b] = rest;
if (opts.sleep) await new Promise((r) => setTimeout(r, Number(opts.sleep) * 1000));
if (opts.exit) process.exit(Number(opts.exit));
const timed = a !== 'check';
if (timed && opts['fail-timed']) process.exit(5);
if (timed && opts['fail-after']) {
  let n = 0;
  try {
    n = Number(readFileSync(opts.count, 'utf8'));
  } catch {}
  writeFileSync(opts.count, String(n + 1));
  if (n >= Number(opts['fail-after'])) process.exit(5);
}
const word = opts.text && (!opts['text-case'] || opts['text-case'] === id) ? opts.text : 'body';
const modeWord = mode === 'native' || mode === 'shim' ? 'ok' : mode;
const text = (w) => `status 200\r\nx-case: ${id}\nx-mode: ${modeWord}\n\n${w} ${id}\n`;
process.stdout.write(text(word));
if (timed) {
  process.stdout.write(`b0: after the timed calls\n${text(opts['text-timed'] ?? word)}`);
  const warm = Number(a);
  const iters = Number(b);
  const us = Number(opts.us ?? 1) + Number(id.slice(2));
  const size = 200 + 'x-case'.length + id.length + 'x-mode'.length + modeWord.length + `${word} ${id}`.length;
  const sink = opts.sink ?? (warm + iters) * size;
  process.stderr.write(`noise line\nb0 ns=${Math.round(us * 1000 * iters)} iters=${iters + (opts['iters-off'] ? 1 : 0)} sink=${sink} bad=${opts.bad ?? 0}\n`);
}
