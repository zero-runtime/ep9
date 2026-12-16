#!/usr/bin/env node
// ep9 code (R40 W4-0): a fake engine for b0.test.mjs. b0-run.mjs runs it as a cell command:
//   node fake-b0-engine.mjs [--us=<n>] [--text=<word>] [--text-case=<HRk>] [--exit=<n>]
//                           [--sleep=<s>] [--fail-timed] <b0.mjs> <HRk> <mode> (check | <warm> <iters>)
// It prints a check text ("status 200", "x-case: <HRk>", "", "body <HRk>"; --text changes the body
// word, for every case or only for --text-case), and for a timed run the b0 line with
// ns = us x 1000 x iters (default us 1; the case number is added: HR3 gives us + 3).
// --exit ends with that code; --sleep waits first (the --run-timeout test); --fail-timed exits 5
// in timed runs only (a FAILED in a later round).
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
const word = opts.text && (!opts['text-case'] || opts['text-case'] === id) ? opts.text : 'body';
process.stdout.write(`status 200\r\nx-case: ${id}\nx-mode: ${mode === 'native' || mode === 'shim' ? 'ok' : mode}\n\n${word} ${id}\n`);
if (timed) {
  const iters = Number(b);
  const us = Number(opts.us ?? 1) + Number(id.slice(2));
  process.stderr.write(`noise line\nb0 ns=${Math.round(us * 1000 * iters)} iters=${iters} sink=0\n`);
}
