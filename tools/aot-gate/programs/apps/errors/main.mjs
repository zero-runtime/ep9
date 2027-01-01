// Exceptions: the text of the stack in each kind of frame, finally, cause, errors of the engine.
const clean = (e) => String(e.stack).split('\n').filter((l) => !/node:|\(native\)/.test(l))
  .map((l) => (/^ {4}at /.test(l) ? l.replace(/\(?(file:\/\/)?\/?[^\s()]*[/\\]errors[/\\]([^)]*)\)?$/, '[$2]') : l)).join('\n');
const show = (name, f) => { try { console.log(name, 'gave', f()); } catch (e) { console.log(name + ': ' + clean(e)); } };
function one(x) { return two(x) + 1; }
function two(x) { if (x > 2) throw new TypeError('too big: ' + x); return x; }
show('deep', () => one(3));
show('fine', () => one(2));
class K { static s() { throw new Error('static'); } m() { return this.missing.name; } get g() { throw new RangeError('getter'); } constructor(b) { if (b) null.x; } }
show('static', () => K.s()); show('method', () => new K().m()); show('getter', () => new K().g); show('new', () => new K(1));
show('undefined', () => nothing); show('call', () => ({}).f()); show('const', () => { const c = 1; c = 2; });
show('array', () => new Array(-1)); show('callback', () => [1, 2].map(function cb(x) { return x.y.z; }));
show('json', () => JSON.parse('{"a":')); show('iter', () => { const [x] = 5; });
show('cause', () => { try { one(9); } catch (e) { throw new Error('outer', { cause: e }); } });
const order = [];
function fin() { for (let i = 0; i < 3; i++) { try { order.push('t' + i); if (i === 1) continue; if (i === 2) return 'ret'; } finally { order.push('f' + i); } } }
console.log(fin(), order.join());
function over() { try { throw 1; } catch (e) { throw 2; } finally { return 3; } } console.log(over());
let caught = 0; function maybe(i) { if (i % 7 === 0) throw new Error('seven ' + i); return i; }
for (let i = 0; i < 20000; i++) { try { caught += maybe(i) & 1; } catch (e) { caught += e.message.length; } } console.log('caught', caught);
function deep(n) { return n === 0 ? one(5) : deep(n - 1); }
Error.stackTraceLimit = 4; show('limit', () => deep(20)); Error.stackTraceLimit = 10;
function rec() { return rec() + 1; } try { rec(); } catch (e) { console.log(e.name, e.message); }
async function late() { await null; return one(4); }
await late().catch((e) => console.log('async: ' + clean(e)));
const o = {}; Error.captureStackTrace(o, show); console.log(typeof o.stack);
process.exitCode = 3;
