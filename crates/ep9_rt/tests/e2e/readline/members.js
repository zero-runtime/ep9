// The members of node:readline and node:readline/promises, their attributes and their errors.
'use strict';
process.env.TERM = 'xterm';
const readline = require('node:readline');
const promises = require('node:readline/promises');
const { PassThrough } = require('node:stream');
const { inspect, promisify } = require('node:util');

const name = (key) => (typeof key === 'symbol' ? key.toString() : key);
const f = (v) => (typeof v === 'function' ? `${v.name}/${v.length}${Object.hasOwn(v, 'prototype') ? '/p' : ''}` : typeof v);
function members(o, title) {
  print(title);
  for (const key of Reflect.ownKeys(o)) {
    // (only the REPL of node has them)
    if (['Symbol(_addNewLineOnTTY)', 'Symbol(_multilineMove)', 'initialize'].includes(name(key))) continue;
    const d = Object.getOwnPropertyDescriptor(o, key);
    const what = d.get || d.set ? `get ${f(d.get)} set ${f(d.set)}` : f(d.value);
    print(`  ${name(key)}: ${what} ${d.writable ? 'w' : '-'}${d.enumerable ? 'e' : '-'}${d.configurable ? 'c' : '-'}`);
  }
}
members(readline, 'readline');
members(promises, 'promises');
print(readline.promises === promises);
const symbols = (o) => Object.getOwnPropertySymbols(o).map(String).sort().join();
members(readline.Interface, 'Interface');
members(readline.Interface.prototype, 'Interface.prototype');
const Base = Object.getPrototypeOf(readline.Interface);
const all = Object.fromEntries(Object.getOwnPropertyNames(Base.prototype).map((k) => [k, k]));
print(Base.name, Base.length, Object.keys(all).join(), symbols(Base.prototype).replace(/Symbol\(_(addNewLineOnTTY|multilineMove)\),/g, ''));
print(Object.getPrototypeOf(Base).name, Object.getPrototypeOf(Base).length);
members(promises.Interface.prototype, 'promises.Interface.prototype');
members(promises.Readline.prototype, 'Readline.prototype');
print(f(readline.Interface.prototype.question[promisify.custom]));

const output = new PassThrough();
const rl = readline.createInterface({ input: new PassThrough(), output, terminal: true });
members(rl, 'an Interface');
members(rl.historyManager, 'its history');
const H = rl.historyManager.constructor;
print(H.name, H.length, Object.getOwnPropertyNames(H.prototype).filter((k) => k !== 'initialize').join());
const of = (o, event) => o.listeners(event).map((f) => `${f.name}/${f.length}`).join();
print(of(rl.input, 'data'), of(rl.input, 'keypress'), of(rl.input, 'end'), of(rl.input, 'error'), of(output, 'resize'), of(rl, 'close'));
print(inspect(rl, { depth: 0 }).replace(/columns: .*\n/, ''));
rl.close();
print(rl.input.listenerCount('keypress'), output.listenerCount('resize'));

const input = new PassThrough();
const fails = (f) => { try { f(); print('no error'); } catch (e) { print(e.name, e.code, e.message); } };
fails(() => readline.createInterface());
fails(() => readline.createInterface(null));
fails(() => readline.createInterface({ input, completer: 'x' }));
fails(() => readline.createInterface(input, output, 5));
fails(() => readline.createInterface({ input, history: 'x' }));
fails(() => readline.createInterface({ input, historySize: -1 }));
fails(() => readline.createInterface({ input, historySize: 'x' }));
fails(() => readline.createInterface({ input, tabSize: 0 }));
fails(() => readline.createInterface({ input, tabSize: 1.5 }));
fails(() => readline.createInterface({ input, tabSize: '4' }));
fails(() => readline.createInterface({ input, escapeCodeTimeout: NaN }));
fails(() => readline.createInterface({ input, escapeCodeTimeout: '5' }));
fails(() => readline.createInterface({ input, signal: {} }));
fails(() => Reflect.apply(Base, undefined, [input]));
fails(() => Reflect.apply(promises.Interface, undefined, [input]));
fails(() => new promises.Readline({}));
fails(() => new promises.Readline(output, { autoCommit: 1 }));
fails(() => Reflect.apply(promises.Readline.prototype.rollback, {}, []));
fails(() => Reflect.apply(promises.Readline.prototype.cursorTo, {}, [1]));
const r = new promises.Readline(output);
fails(() => r.cursorTo('1'));
fails(() => r.cursorTo(1, 1.5));
fails(() => r.moveCursor(1));
fails(() => r.clearLine(2));
print(inspect(r), r.cursorTo(1) === r, r.rollback() === r);
const plain = readline.createInterface(new PassThrough());
fails(() => plain.question('x', { signal: 5 }, () => {}));
fails(() => plain._writeToOutput(5));
print(plain.question('x'), plain.columns, plain.setPrompt('y'), plain._prompt, plain.pause() === plain, plain.pause(), plain.resume() === plain, plain.resume());
