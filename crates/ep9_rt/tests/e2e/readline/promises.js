// node:readline/promises: question, its signal, the completer, the class Readline.
'use strict';
process.env.TERM = 'xterm';
const readline = require('node:readline');
const { Readline, createInterface, Interface } = require('node:readline/promises');
const { PassThrough, Writable } = require('node:stream');
const { promisify } = require('node:util');

let out = '';
const output = new Writable({ decodeStrings: false, write(s, _, cb) { out += s; cb(); } });
const take = () => { const s = out; out = ''; return JSON.stringify(s); };
const why = (e) => `${e.name} ${e.code} ${e.message} ${e.cause}`;

(async () => {
  const input = new PassThrough();
  const rl = createInterface({ input, output, terminal: false });
  print(rl instanceof Interface, rl instanceof readline.Interface);
  let answer = rl.question('one? ');
  input.write('1\n');
  print(await answer, take(), JSON.stringify(rl.getPrompt()));
  const ac = new AbortController();
  answer = rl.question('two? ', { signal: ac.signal });
  ac.abort('because');
  await answer.catch((e) => print(why(e)));
  await rl.question('three? ', { signal: ac.signal }).catch((e) => print(why(e)));
  await rl.question('four? ', { signal: 1 }).catch((e) => print(why(e)));
  answer = rl.question('five? ', { signal: new AbortController().signal });
  input.write('5\n');
  print(await answer, take());
  rl.close();
  await rl.question('six? ').catch((e) => print(why(e)));

  for (const key of ['\x03', '\x04']) {
    const terminal = createInterface({ input: new PassThrough(), output, terminal: true });
    answer = terminal.question('key? ');
    terminal.input.write(key);
    await answer.catch((e) => print(why(e), terminal.closed));
  }
  take();

  // An async completer, and one that fails.
  const tab = createInterface({
    input: new PassThrough(), output, terminal: true,
    async completer(line) { if (line === 'bad') throw new TypeError('no words'); return [['word', 'work'], line]; },
  });
  const tick = () => new Promise((done) => setTimeout(done, 1));
  tab.input.write('w\t');
  await tick();
  print(take(), tab.line);
  tab.input.write('\t');
  await tick();
  print(take());
  tab.close();

  const old = readline.createInterface({ input: new PassThrough(), output });
  const ask = promisify(old.question).bind(old);
  answer = ask('old? ');
  old.input.write('yes\n');
  print(await answer, take());
  await ask('old? ', { signal: AbortSignal.abort('gone') }).catch((e) => print(why(e)));
  const later = new AbortController();
  answer = ask('old? ', { signal: later.signal });
  later.abort('later');
  await answer.catch((e) => print(why(e)));
  take();

  const r = new Readline(output);
  r.cursorTo(3).cursorTo(4, 5).moveCursor(-1, 2).moveCursor(0, 0).moveCursor(1, -1).clearLine(-1).clearLine(0).clearLine(1).clearScreenDown();
  print(take());
  print(await r.commit(), take(), await r.commit(), take());
  r.clearScreenDown().rollback();
  await r.commit();
  print(take());
  const now = new Readline(output, { autoCommit: true });
  now.cursorTo(1).clearLine(0);
  print(take());
  await tick();
  print(take());

  // The completer and the output both throw, and a listener of 'resume' has a throw of its own.
  const broken = createInterface({ input: new PassThrough(), output: new PassThrough(), terminal: true, completer: async () => { throw new Error('no list'); } });
  broken.on('resume', () => { try { null.x; } catch { print('resumed'); } });
  broken.output.write = () => { throw new Error('no output'); };
  process.once('unhandledRejection', (e) => print(e.message));
  broken.input.emit('data', '\t');
  await tick();
  await tick();
})();
