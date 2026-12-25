// timers.promises before its first use, and the parts of node:util, node:timers/promises and node:http that
// come from the runtime, not from what a program wrote to a global or to another module before.
// node: 24.22.1
// stress-every: 20
'use strict';
const log = (...a) => console.log(...a);
const G = { TextEncoder, TextDecoder, MessageEvent };
Object.defineProperty(globalThis, 'TextEncoder', { get() { throw new Error('a getter of the program'); }, configurable: true });
delete globalThis.TextDecoder;
delete globalThis.MessageEvent;
const util = require('util');
log(util.TextEncoder === G.TextEncoder, util.TextDecoder === G.TextDecoder, require('http').MessageEvent === G.MessageEvent);

// A method of url.Url that a program writes before the first call of node:url stays.
const url = require('url');
url.Url.prototype.parseHost = function() { this.hostname = 'mine'; };
log(url.parse('http://a:1/b').href, url.Url.prototype.parse.name, Object.keys(url.Url.prototype).join());

const timers = require('timers');
let calls = 0;
for (const name of Object.keys(timers)) if (name !== 'promises') timers[name] = () => { calls++; };
// A program can have a class Promise of its own, with no withResolvers().
const { Promise: P } = globalThis; globalThis.Promise = class {}; delete P.withResolvers;
const tp = timers.promises;
log(timers.promises === tp, Object.keys(tp).join(), 'setTimeout' in tp, Object.hasOwn(tp, 'scheduler'));
// A write and a delete before the first read.
const own = tp.setImmediate = () => 'mine';
delete tp.setInterval;
log(tp.setImmediate === own, tp.setInterval, tp.setTimeout.name, require('timers/promises') === tp);
for (const name of ['setTimeout', 'setImmediate', 'scheduler']) {
  const d = Object.getOwnPropertyDescriptor(tp, name);
  log(name, typeof d.value, d.writable, d.enumerable, d.configurable);
}
const child = Object.create(tp); child.setTimeout = 1; log(child.setTimeout, typeof tp.setTimeout);
const p = tp.setTimeout(1, 'v'); log(p instanceof P);
p.then((v) => log(v, calls));
