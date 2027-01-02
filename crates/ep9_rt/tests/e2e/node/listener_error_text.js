// What is told of an error that a listener of `uncaughtException` throws: its class, its code and its text.
'use strict';
const { spawnSync } = require('node:child_process');
const program = require('./lib/program');

const head = "process.on('exit', (code) => console.log('exit', code)); process.on('uncaughtException', (e) => {";
for (const [listener, first] of [
  ['throw e;', 'new URL()'],
  ['throw e;', 'Buffer.alloc(null)'],
  ['throw e;', "throw new TypeError('own')"],
  ["throw 'a text';", "throw new Error('first')"],
  ["throw Object.assign(new Error('second'), { code: 'OWN' });", "throw new Error('first')"],
  ['require("fs").readFileSync(1.5);', "throw new Error('first')"],
]) {
  const code = `${head} ${listener} }); ${first};`;
  const { status, stdout, stderr } = spawnSync(process.execPath, [...program, '-e', code], { encoding: 'utf8' });
  // (node on Windows ends the lines of this text with both signs; the program itself is in the text too)
  const error = /^(?:.*Uncaught )?(\w*Error(?: \[\w+\])?: .*|'?a text'?)$/m.exec(stderr.replaceAll('\r', ''));
  print(listener, status, stdout.trim(), error?.[1]);
}
