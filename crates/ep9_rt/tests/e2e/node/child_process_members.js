// node:child_process: exports, descriptors, prototypes, ChildProcess.call, subclass, Socket, promisify.custom.
// node: 24.22.1
// stress-every: 400
'use strict';
const cp = require('child_process');
const EventEmitter = require('events');
const { Duplex } = require('stream');
const util = require('util');
const prog = require('./lib/program');

const isCtor = (f) => { try { Reflect.construct(Object, [], f); return 'C'; } catch { return 'm'; } };
const descOf = (o, k) => {
  const d = Object.getOwnPropertyDescriptor(o, k);
  const fl = (d.writable ? 'w' : '-') + (d.enumerable ? 'e' : '-') + (d.configurable ? 'c' : '-');
  if ('value' in d) {
    const v = d.value;
    if (typeof v === 'function') return `${String(k)}:fn:${v.name}:${v.length}:${isCtor(v)}:${fl}`;
    return `${String(k)}:${v === null ? 'null' : typeof v}:${fl}`;
  }
  return `${String(k)}:acc:${d.get?.name || '-'}:${d.set?.name || '-'}:${fl}`;
};

console.log('exports:', Reflect.ownKeys(cp).map((k) => descOf(cp, k)).join(' | '));
console.log('cpProto:', Object.getPrototypeOf(cp.ChildProcess) === EventEmitter, Object.getPrototypeOf(cp.ChildProcess.prototype) === EventEmitter.prototype);
console.log('cpProtoKeys:', Reflect.ownKeys(cp.ChildProcess.prototype).map((k) => descOf(cp.ChildProcess.prototype, k)).join(' | '));
const kCustom = Symbol.for('nodejs.util.promisify.custom');
console.log('execCustom:', descOf(cp.exec, kCustom));
console.log('execFileCustom:', descOf(cp.execFile, kCustom));

// ChildProcess.call(obj) and subclassing
const target = {};
const callRet = cp.ChildProcess.call(target);
console.log('callRet:', callRet, 'callKeys:', Object.keys(target).join(','));

class SubCP extends cp.ChildProcess {
  constructor(tag) {
    super();
    this.tag = tag;
  }
}
const sub = new SubCP('ok');
console.log('sub:', sub instanceof SubCP, sub instanceof cp.ChildProcess, sub instanceof EventEmitter, sub.tag, Object.keys(sub).join(','));

// Direct new ChildProcess().spawn(options)
const direct = new cp.ChildProcess();
const directOpts = { file: process.execPath, args: [process.execPath, ...prog, '-e', ''], envPairs: [] };
const spawnRet = direct.spawn(directOpts);
console.log('directSpawn:', spawnRet, Array.isArray(directOpts.stdio), directOpts.stdio.length, directOpts.stdio[0].type, directOpts.stdio[1].type);

// Socket getters & instanceof Duplex
const sIn = direct.stdin;
const sOut = direct.stdout;
console.log('socket:', sIn instanceof Duplex, sOut instanceof Duplex, sIn.constructor.name, sIn.pending, sOut.pending, sIn.readyState, sOut.readyState, sIn.bytesRead, sIn.bytesWritten, sOut.bytesRead, sOut.bytesWritten, sIn._handle !== null, sOut._handle !== null, sOut._handle.reading);

// promisify(exec) and promisify(execFile): sync throw on bad args, .child property, resolve/reject shapes
for (const name of ['exec', 'execFile']) {
  const fn = util.promisify(cp[name]);
  try {
    fn(123);
    console.log(name, 'syncThrow: none');
  } catch (e) {
    console.log(name, 'syncThrow:', e.name, e.code);
  }
}

(async () => {
  await new Promise((r) => direct.on('close', r));
  console.log('afterClose:', sIn.pending, sOut.pending, sIn._handle, sOut._handle);

  const p1 = util.promisify(cp.execFile)(process.execPath, [...prog, '-e', 'process.stdout.write("A"); process.stderr.write("B");']);
  console.log('p1.child:', p1.child instanceof cp.ChildProcess);
  const r1 = await p1;
  console.log('p1.res:', Object.keys(r1).join(','), JSON.stringify(r1));

  try {
    await util.promisify(cp.execFile)(process.execPath, [...prog, '-e', 'process.stdout.write("O"); process.stderr.write("E"); process.exit(2);']);
  } catch (e) {
    console.log('p2.err:', e.code, JSON.stringify(e.stdout), JSON.stringify(e.stderr));
  }

  // Socket.destroySoon()
  const c2 = cp.spawn(process.execPath, [...prog, '-e', 'process.stdin.resume();']);
  c2.stdin.write('hi');
  c2.stdin.destroySoon();
  await new Promise((r) => c2.on('close', r));
  console.log('destroySoon:', c2.stdin.destroyed, c2.exitCode);
})();
