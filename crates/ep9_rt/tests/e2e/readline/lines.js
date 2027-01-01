// The lines of an input that is no terminal: the ends of lines, pieces, a delay after \r, history has no part.
'use strict';
const readline = require('node:readline');
const { PassThrough } = require('node:stream');

function lines(chunks, options) {
  const input = new PassThrough();
  const rl = readline.createInterface({ input, ...options });
  const got = [];
  rl.on('line', (line) => got.push(line));
  rl.on('close', () => got.push('close'));
  for (const chunk of chunks) input.emit('data', chunk);
  input.emit('end');
  return JSON.stringify(got);
}
print(lines(['a\nb\n\nc']));
print(lines(['a\r\nb\r\r\nc\rd\u2028e\u2029f']));
print(lines(['a\r', '\nb\r', 'c\n', '\r', '\n', 'd']));
print(lines([Buffer.from('gr\u00fc\u00dfe \u{1f600}\n').subarray(0, 9), Buffer.from('gr\u00fc\u00dfe \u{1f600}\n').subarray(9)]));
print(lines(['x', 'y', 'z\n', 'end']));
print(lines(['', '\n', '']));
print(lines(['no end']));
print(lines(['a\r', '\nb'], { crlfDelay: 0 }), lines(['a\r', '\nb'], { crlfDelay: Infinity }));
{
  const input = new PassThrough();
  const rl = readline.createInterface({ input, terminal: false });
  const got = [];
  rl.on('line', (line) => { got.push(line); if (line === 'b') rl.close(); });
  rl.on('pause', () => got.push('pause'));
  input.emit('data', 'a\nb\nc\nd');
  print(JSON.stringify(got), rl.closed, rl.paused, input.listenerCount('data'), input.listenerCount('end'));
  for (const call of [() => rl.pause(), () => rl.resume(), () => rl.write('x'), () => rl.question('?', () => {})]) {
    try { call(); print('no error'); } catch (e) { print(e.name, e.code, e.message); }
  }
  print(rl.close());
}
{
  // Another method of the program in the place of ours.
  class Mine extends readline.Interface {
    _onLine(line) { super._onLine(`<${line}>`); }
  }
  const input = new PassThrough();
  const rl = new Mine({ input });
  rl.on('line', (line) => print('line', line));
  input.emit('data', '1\n2\n');
  rl._onLine = (line) => print('own', line);
  input.emit('data', '3\n');
  rl.write('4\n5');
  print(rl._line_buffer, rl.line === '', rl.cursor);
  rl.close();
}
{
  const old = Object.create(readline.Interface.prototype);
  readline.Interface.call(old, new PassThrough());
  print(old instanceof readline.Interface, old.terminal, old.getPrompt(), JSON.stringify(old.getCursorPos()));
  const plain = readline.Interface(new PassThrough());
  print(plain instanceof readline.Interface, plain.constructor === readline.Interface);
}
(async () => {
  const input = new PassThrough();
  const rl = readline.createInterface({ input, crlfDelay: Infinity });
  setImmediate(() => input.end('one\ntwo\r\nthree'));
  const got = [];
  for await (const line of rl) got.push(line);
  print(got.join());
  const again = new PassThrough();
  const rl2 = readline.createInterface({ input: again });
  setImmediate(() => again.write('1\n2\n3\n'));
  for await (const line of rl2) { print('only', line); break; }
  print(rl2.closed, rl2[Symbol.asyncIterator]() === rl2[Symbol.asyncIterator]());
  const ac = new AbortController();
  const rl3 = readline.createInterface({ input: new PassThrough(), signal: ac.signal });
  rl3.on('close', () => print('closed by the signal'));
  ac.abort();
  const rl4 = readline.createInterface({ input: new PassThrough(), signal: ac.signal });
  rl4.on('close', () => print('closed in the next tick'));
  print(rl4.closed);
  const rl5 = readline.createInterface({ input: new PassThrough() });
  rl5.on('error', (e) => print('error', e.message));
  rl5.input.emit('error', new Error('of the input'));
  rl5[Symbol.dispose]();
  print(rl5.closed);
})();
