// The receivers that the frames of an error have. In optimized code (`--force-tier=opt`, units) the small functions here
// are in the text of their callers, with a frame that the text writes at a call: each body, also one that does not read
// `this`, has the receiver of its own call there, and not one that an earlier body left in that place.
let ask = false;
let seen = '';
const line = (l) => l.trim().replace(/ \(.*/, '');
const text = (e, from) => e.stack.split('\n').slice(from, from + 2).map(line).join(' < ');
const site = (c) => [c.getFunctionName(), c.getTypeName(), c.getMethodName(), c.isToplevel()].join();
function look() {
  seen = text(new Error('x'), 3);
  Error.prepareStackTrace = (e, all) => all.slice(2, 4).map(site).join(' < ');
  seen += ` | ${new Error('y').stack}`;
  Error.prepareStackTrace = undefined;
}
function hook(a) { if (ask) { ask = false; look(); } return a; }

class K {
  constructor(x) { this.x = x; }
  reads(a) { const t = this.x; return hook(a) + t; }
  none(a) { return hook(a) + 1; }
  two(a) { return this.none(a) + hook(a); }
  fails(a, o) { hook(a); return o.x; }
}
function Old(x) { this.x = x; }
Old.prototype.none = function (a) { return hook(a) + 2; };
function loose(a) { return hook(a) + 3; }
function strict(a) { 'use strict'; return hook(a) + 4; }
Number.prototype.wrapped = function (a) { return hook(a) + 5; };
Number.prototype.plain = function (a) { 'use strict'; return hook(a) + 6; };

const k = new K(5), old = new Old(6), other = { loose };
const runs = {
  reads(n) { let s = 0; for (let i = 0; i < n; i++) { if (i === n - 2) ask = true; s = (s + k.reads(i)) | 0; } return s; },
  none(n) { let s = 0; for (let i = 0; i < n; i++) { if (i === n - 2) ask = true; s = (s + k.none(i)) | 0; } return s; },
  two(n) { let s = 0; for (let i = 0; i < n; i++) { if (i === n - 2) ask = true; s = (s + k.two(i)) | 0; } return s; },
  old(n) { let s = 0; for (let i = 0; i < n; i++) { if (i === n - 2) ask = true; s = (s + old.none(i)) | 0; } return s; },
  loose(n) { let s = 0; for (let i = 0; i < n; i++) { if (i === n - 2) ask = true; s = (s + loose(i)) | 0; } return s; },
  strict(n) { let s = 0; for (let i = 0; i < n; i++) { if (i === n - 2) ask = true; s = (s + strict(i)) | 0; } return s; },
  property(n) { let s = 0; for (let i = 0; i < n; i++) { if (i === n - 2) ask = true; s = (s + other.loose(i)) | 0; } return s; },
  wrapped(n) { let s = 0; for (let i = 0; i < n; i++) { if (i === n - 2) ask = true; s = (s + n.wrapped(i)) | 0; } return s; },
  plain(n) { let s = 0; for (let i = 0; i < n; i++) { if (i === n - 2) ask = true; s = (s + n.plain(i)) | 0; } return s; },
  // The frame of `loose` and of `strict` is at the place where the one of the method was.
  after(n) { let s = 0; for (let i = 0; i < n; i++) { s = (s + k.reads(i)) | 0; if (i === n - 2) ask = true; s = (s + loose(i)) | 0; } return s; },
  afterStrict(n) { let s = 0; for (let i = 0; i < n; i++) { s = (s + k.none(i)) | 0; if (i === n - 2) ask = true; s = (s + strict(i)) | 0; } return s; },
  // A check in the middle of the body fails: the frame goes on in T0.
  fails(n) { let s = 0; for (let i = 0; i < n; i++) s = (s + k.fails(i, i === n - 2 && n > 50 ? null : k)) | 0; return s; },
};
for (let round = 0; round < 3; round++) {
  for (const [name, run] of Object.entries(runs)) {
    for (let i = 0; i < 9; i++) run(40);
    seen = '';
    try { run(80); } catch (e) { seen = text(e, 1); }
    print(round, name, seen);
  }
}
