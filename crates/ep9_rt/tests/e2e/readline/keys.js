// stress-every: 40
// The key objects of emitKeypressEvents.
'use strict';
const readline = require('node:readline');
const { PassThrough } = require('node:stream');

const show = (s, k) => `${JSON.stringify(s)} ${JSON.stringify(k)} ${Object.keys(k)}`;
const input = new PassThrough();
readline.emitKeypressEvents(input);
readline.emitKeypressEvents(input);
input.on('keypress', (s, k) => print(show(s, k)));
print(input.listenerCount('data'));
const letters = ['a', 'Z', '7', '.', ' ', '\u00e9', '\u{1f600}', '\ud83d', '\0', '\x01', '\x03', '\x1a', '\x1c', '\x7f', '\b', '\r', '\n', '\t'];
for (const s of letters) input.emit('data', s);
for (const s of ['\x1ba', '\x1bA', '\x1b\r', '\x1b\t', '\x1b ', '\x1b\x7f', '\x1b.', '\x1b\u{1f600}', '\x1b\x1ba']) input.emit('data', s);
for (const code of ['A', 'B', 'C', 'D', 'E', 'F', 'H', 'P', 'Q', 'R', 'S', 'Z', 'a', 'e', 'x', '1~', '2~', '3$', '5^', '6~', '7~', '8$', '11~', '15~', '17~', '24~', '24^', '200~', '201~', '[A', '[E', '[5~', '1;5C', '1;2H', '1;10A', '3;5~', '24;2~', '5A', '123;4~', '1;x', '99', ';', '12x', '0;0A']) {
  input.emit('data', `\x1b[${code}`);
  input.emit('data', '|');
}
for (const code of ['A', 'E', 'F', 'P', 'S', 'a', 'e', '5P', '0A', 'x', '5x']) input.emit('data', `\x1bO${code}`);
input.emit('data', '\x1b\x1b[A');
input.emit('data', 'ab\x1b[Ac');
// A sequence in pieces.
for (const s of ['\x1b', '[', '1', ';', '5', 'C']) input.emit('data', s);
input.emit('data', Buffer.from([0xc3]));
input.emit('data', Buffer.from([0xa9]));

{
  // A listener that throws: the next key comes all the same.
  const stream = new PassThrough();
  readline.emitKeypressEvents(stream);
  let bad = true;
  stream.on('keypress', (s) => {
    if (bad) throw new Error(`no ${s}`);
    print('good', s);
  });
  try { stream.emit('data', 'xyz'); } catch (e) { print(e.message); }
  bad = false;
  stream.emit('data', 'xyz');
  // Data inside of a listener.
  stream.removeAllListeners('keypress');
  stream.once('keypress', () => { try { stream.emit('data', 'q'); } catch (e) { print(e.name, e.message); } });
  stream.emit('data', 'p');
}
{
  // Nobody listens: the listener of 'data' goes, and comes back.
  const stream = new PassThrough();
  readline.emitKeypressEvents(stream);
  const count = () => `${stream.listenerCount('data')} ${stream.listenerCount('newListener')}`;
  print(count());
  const f = (s) => print('key', s);
  stream.on('keypress', f);
  print(count());
  stream.emit('data', 'a');
  stream.off('keypress', f);
  stream.emit('data', 'b');
  print(count());
  stream.on('keypress', f);
  stream.emit('data', 'c');
  print(count());
}
{
  // The ESC key, after the time is over.
  const stream = new PassThrough();
  const face = { escapeCodeTimeout: 5 };
  readline.emitKeypressEvents(stream, face);
  let n = 0;
  stream.on('keypress', (s, k) => {
    print('timed', show(s, k), JSON.stringify(face));
    if (++n === 1) setImmediate(() => stream.emit('data', '\x1b\x1b'));
  });
  stream.emit('data', '\x1b');
}
