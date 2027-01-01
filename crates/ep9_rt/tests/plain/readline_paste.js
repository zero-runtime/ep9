// A paste of 100 KB into a line: each character is a key, and the line keeps the states for undo. The states share
// the text of the line: 2,048 copies of it would be 200 MB.
'use strict';
process.env.TERM = 'xterm';
const readline = require('node:readline');
const { PassThrough, Writable } = require('node:stream');

const output = new Writable({ decodeStrings: false, write(s, _, cb) { cb(); } });
output.columns = 80;
const input = new PassThrough();
const rl = readline.createInterface({ input, output, terminal: true });
input.emit('data', 'start ');
const before = process.memoryUsage().rss;
const text = 'pasted ab '.repeat(10000);
for (let i = 0; i < text.length; i += 4096) input.emit('data', text.slice(i, i + 4096));
print(rl.line === 'start ' + text, rl.cursor, process.memoryUsage().rss - before < 100e6);
input.emit('data', '\x1f');
print(rl.line.length, rl.cursor);
input.emit('data', '\x1e');
print(rl.line.length, rl.cursor);
rl.close();
