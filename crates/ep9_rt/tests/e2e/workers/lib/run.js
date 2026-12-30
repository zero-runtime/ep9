'use strict';
// run(entry, options, after): the events of one worker as a list of texts, after its 'exit'. They are
// grouped: 'online', the messages, the errors, 'exit'. A parent that got no time of the processor until
// the worker had ended sees 'online' after the messages (order.js has that order: options.raw).
const { Worker } = require('node:worker_threads');

function text(v) {
  if (v instanceof Error) return `${v.name}: ${v.message}${v.code ? ` (${v.code})` : ''}`;
  if (typeof v === 'symbol') return String(v);
  return typeof v === 'string' ? v : JSON.stringify(v);
}

const rank = (event) => ['online', 'message', 'messageerror', 'error'].indexOf(event.split(' ', 1)[0]);

function run(entry, options, after) {
  return new Promise((resolve) => {
    const events = [];
    let w;
    try {
      w = new Worker(entry, options);
    } catch (e) {
      resolve([`throws ${text(e)}`]);
      return;
    }
    w.on('online', () => events.push('online'));
    w.on('message', (m) => events.push(`message ${text(m)}`));
    w.on('messageerror', (e) => events.push(`messageerror ${text(e)}`));
    w.on('error', (e) => events.push(`error ${text(e)}`));
    w.on('exit', (code) => {
      if (!options?.raw) events.sort((a, b) => rank(a) - rank(b));
      events.push(`exit ${code}`);
      resolve(events);
    });
    after?.(w, events);
  });
}

// The common first line of the text of a worker.
const HEAD = "const { parentPort: p, workerData: d } = require('worker_threads');";

async function show(name, code, options, after) {
  console.log(`${name}: ${(await run(code, { eval: true, ...options }, after)).join(' | ')}`);
}

module.exports = { run, show, text, HEAD };
