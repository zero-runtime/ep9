// Values of another realm, and Buffer in a worker.
// stress-every: 100
'use strict';
const vm = require('vm'), { StringDecoder } = require('string_decoder'), out = [];
const show = (n, f) => { try { out.push(`${n} ${f()}`); } catch (e) { out.push(`${n} ${e.name} ${e.code} ${e.message}`); } };
const other = (s) => vm.runInNewContext(s), u = other('new Uint8Array([97, 98, 99])');
show('from view', () => Buffer.from(u).toString()); show('from u16', () => Buffer.from(other('new Uint16Array([1, 300])')).join()); show('from list', () => Buffer.from(other('[1, 2, 3]')).join());
show('from buffer', () => { const ab = other('new ArrayBuffer(4)'), b = Buffer.from(ab, 1, 2); return [b.length, b.byteOffset, b.buffer === ab].join(); }); show('from object', () => Buffer.from(other('({ type: "Buffer", data: [1, 2] })')).join()); show('from String', () => Buffer.from(other('new String("abc")')).toString());
show('concat', () => Buffer.concat([u, Buffer.from('x')]).toString()); show('concat list', () => Buffer.concat(other('[new Uint8Array(2)]')).join()); show('isBuffer', () => Buffer.isBuffer(u)); show('equals', () => Buffer.from('abc').equals(u)); show('compare', () => Buffer.compare(u, Buffer.from('abd')));
show('toString', () => Buffer.prototype.toString.call(u, 'hex')); show('slice', () => Buffer.prototype.subarray.call(u, 1).constructor === Buffer); show('decoder', () => new StringDecoder().write(u)); show('byteLength', () => Buffer.byteLength(other('new ArrayBuffer(5)')));
show('bad', () => Buffer.from(other('({})'))); show('in a context', () => vm.runInNewContext('b.slice(1).toString() + B.from([65]).toString() + B.isBuffer(b)', { b: Buffer.from('abc'), B: Buffer }));
show('context change', () => { const c = vm.createContext({ B: Buffer }); vm.runInContext('Object.getPrototypeOf(Uint8Array.prototype).set = () => { throw 1; }; Object.prototype.valueOf = () => "no";', c); return vm.runInContext('[B.from([1, 2]).join(), B.from(new Uint8Array([3, 4])).join(), B.from(B.from("ab")).join()].join(" ")', c); });
const { Worker } = require('worker_threads');
const w = new Worker(`const { parentPort, workerData } = require('worker_threads'); const { StringDecoder } = require('string_decoder'); const d = new StringDecoder('utf8');
  parentPort.postMessage([Buffer.from(workerData).toString(), Buffer.isBuffer(workerData), workerData.constructor.name, d.write(Buffer.from([0xe2, 0x82])) + d.write(Buffer.from([0xac])), Buffer.concat([Buffer.from('a'), Buffer.alloc(2, 'b')]).toString(), Buffer.poolSize]);`, { eval: true, workerData: Buffer.from('abc') });
w.on('message', (m) => { out.push(JSON.stringify(m)); }); w.on('exit', (code) => { out.push(`exit ${code}`); console.log(out.join('\n')); });
