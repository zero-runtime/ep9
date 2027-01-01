// stress-every: 60
// An Interface on a terminal: what each key writes to the output.
'use strict';
process.env.TERM = 'xterm';
const readline = require('node:readline');
const { PassThrough, Writable } = require('node:stream');

const seq = { up: '\x1b[A', down: '\x1b[B', right: '\x1b[C', left: '\x1b[D', home: '\x1b[H', end: '\x1b[F', del: '\x1b[3~', cleft: '\x1b[1;5D', cright: '\x1b[1;5C', cdel: '\x1b[3;5~', csdel: '\x1b[3;6~', mb: '\x1bb', mf: '\x1bf', md: '\x1bd', mbs: '\x1b\x7f', my: '\x1by', bs: '\x7f', undo: '\x1f', redo: '\x1e', tab: '\t' };
const ctrl = (c) => String.fromCharCode(c.charCodeAt(0) - 96);

function terminal(options = {}, columns = 20) {
  let out = '';
  const output = new Writable({ decodeStrings: false, write(s, _, cb) { out += s; cb(); } });
  output.columns = columns;
  const input = new PassThrough();
  // (With the default of crlfDelay a pause of 100 ms between \r and \n makes two lines of them.)
  const rl = readline.createInterface({ input, output, terminal: true, crlfDelay: Infinity, ...options });
  rl.on('line', (line) => { out += `<line ${line}>`; });
  const type = (...keys) => {
    for (const key of keys) {
      input.emit('data', key);
      print(JSON.stringify(key), JSON.stringify(out), JSON.stringify(rl.line), rl.cursor, JSON.stringify(rl.getCursorPos()));
      out = '';
    }
  };
  return { rl, input, output, type, take: () => { const s = out; out = ''; return JSON.stringify(s); } };
}
{
  const t = terminal();
  t.rl.prompt();
  print(t.take(), t.rl.columns, t.rl.terminal, t.rl.prevRows);
  t.type('h', 'ello', ' wor.ld', seq.left, seq.left, 'X', seq.home, 'Y', seq.right, seq.del, seq.end, seq.bs);
  t.type(seq.cleft, seq.cleft, seq.cleft, seq.cright, seq.cright, seq.mb, seq.mf, seq.md, seq.mbs, seq.cdel);
  t.type(ctrl('a'), ctrl('e'), ctrl('b'), ctrl('f'), ctrl('h'), ctrl('w'), seq.undo, seq.undo, seq.redo, seq.redo);
  t.type('one two three', ctrl('u'), 'more', ctrl('a'), ctrl('k'), ctrl('y'), ctrl('y'), seq.my, seq.my, ctrl('d'), ctrl('l'), '\r');
  t.type('second\r', 'third\n', seq.up, seq.up, seq.down, seq.down, 'se', seq.up, seq.up, seq.down, seq.down, ctrl('p'), ctrl('n'), ctrl('n'), '\r\n');
  t.type('a long line that does not fit into one row of it', seq.home, seq.end, seq.cleft, 'x', '\u4e00\u4e01', '\u{1f600}', seq.left, seq.left, seq.bs, seq.del, 'e\u0301', '\r');
  t.type('pasted\ntext with\r\nlines', seq.csdel, '\t', 'q', seq.tab);
  print(JSON.stringify(t.rl.history), t.rl.historyIndex, t.rl.historySize);
  t.output.emit('resize');
  print(t.take());
  t.rl.write('by write');
  t.rl.write(null, { ctrl: true, name: 'u' });
  t.rl.write(null, { name: 'x' });
  print(t.take(), t.rl.line);
  t.rl.setPrompt('? ');
  t.rl.prompt(true);
  print(t.take());
  for (const c of ['c', 'd']) {
    const other = terminal();
    other.rl.on('close', () => print('closed by', c));
    other.type(ctrl(c));
  }
  t.rl.on('SIGINT', () => print('SIGINT'));
  t.rl.on('SIGTSTP', () => print('SIGTSTP'));
  t.input.emit('data', ctrl('c'));
  t.input.emit('data', ctrl('z'));
  // (node has no such event on Windows)
  if (process.platform === 'win32') print('SIGTSTP');
  t.input.emit('end');
  print(t.rl.closed, t.take());
}
{
  // Many lines in one.
  const t = terminal({ history: ['first\rand\rlast', 'plain'], historySize: 4 }, 30);
  t.type(seq.up, seq.up, seq.left, seq.up, seq.up, seq.down, seq.down, seq.home, 'A', '\r');
  print(JSON.stringify(t.rl.history));
}
{
  // The history: no duplicates, a listener, a size, blank lines.
  const t = terminal({ removeHistoryDuplicates: true, historySize: 3 });
  t.rl.on('history', (h) => { print('history', JSON.stringify(h)); if (h[0] === 'secret') h.shift(); });
  t.type('a\r', 'b\r', 'a\r', '  \r', '\r', 'c\r', 'd\r', 'secret\r');
  t.rl.history = ['x'];
  t.rl.historyIndex = -1;
  t.type(seq.up);
}
{
  // The completion, with and without a callback.
  const words = ['foo', 'foobar', 'foobaz', '', '\u4e00\u4e01', 'b\x1b[1mold\x1b[22m'];
  const t = terminal({ completer: (line) => [words.filter((w) => w.startsWith(line) || line === '*'), line] }, 40);
  t.type('f', '\t', '\t', '\t', 'b', '\t', '\t', 'r', '\t', ctrl('u'), '*', '\t', '\t', ctrl('u'), 'zz', '\t', '\t');
  const u = terminal({ completer: (line, cb) => cb(line === 'e' ? new Error('no words') : null, [['Ab', 'Abc'], 'a']) });
  u.type('a', '\t');
  u.rl.on('error', print);
  const v = terminal({ completer: (line, cb) => cb('text only', null), tabSize: 4 });
  v.type('a', '\t', '\t');
  const w = terminal({ tabSize: 4 });
  w.type('\t', 'a\tb', seq.bs);
}
{
  // question, with the prompt before it.
  const t = terminal({ prompt: 'p> ' });
  t.rl.question('name? ', (answer) => print('answer', answer));
  t.rl.question('other? ', () => print('never'));
  t.type('me', '\r');
  print(t.rl.getPrompt());
  const ac = new AbortController();
  t.rl.question('again? ', { signal: ac.signal }, () => print('never'));
  t.type('x');
  ac.abort();
  print(t.take(), t.rl.getPrompt(), JSON.stringify(t.rl.line));
  // A method of the program writes stars.
  t.rl._writeToOutput = (s) => t.output.write(s.replace(/\w/g, '*'));
  t.type('pass', seq.left, 'w', '\r');
}
{
  const t = terminal({ escapeCodeTimeout: 5 });
  t.rl.input.on('keypress', (s, k) => print('key', k.name, k.meta));
  t.input.emit('data', '\x1b');
  setTimeout(() => t.type('x', '\x1b[1;5D'), 20);
}
