// Shared helpers for the R3 engine benches. Works on node, bun and deno (node compat).
const process = require('node:process');
const rt = typeof Bun !== 'undefined' ? 'bun-' + Bun.version
  : typeof Deno !== 'undefined' ? 'deno-' + Deno.version.deno : 'node-' + process.version.slice(1);
function gc() {
  if (typeof Bun !== 'undefined') { Bun.gc(true); Bun.gc(true); return; }
  if (typeof globalThis.gc === 'function') { globalThis.gc(); globalThis.gc(); return; }
  throw new Error('no gc: run node with --expose-gc, deno with --v8-flags=--expose-gc');
}
function mem() { const m = process.memoryUsage(); return { heap: m.heapUsed, rss: m.rss }; }
const now = () => performance.now();
function median(a) { const s = [...a].sort((x, y) => x - y); const n = s.length; return n % 2 ? s[(n - 1) / 2] : (s[n / 2 - 1] + s[n / 2]) / 2; }
function out(o) { console.log(JSON.stringify({ rt, ...o })); }
module.exports = { rt, gc, mem, now, median, out, argv: process.argv.slice(2) };
