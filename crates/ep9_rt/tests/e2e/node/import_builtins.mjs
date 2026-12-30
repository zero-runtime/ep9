// stress-every: 23
// import of built-in modules (design 7.4): the default export is the module object, and the
// named exports are its properties.
import path, { join, sep } from 'node:path';
import EventEmitter, { once } from 'events';
import proc, { argv, nextTick } from 'node:process';
import only from 'process';
import { readFileSync, existsSync } from 'fs';
import { setTimeout as st } from 'node:timers';
import { EOL } from 'node:os';
import { createRequire } from 'node:module';
// sep and EOL differ by platform in node too: each line prints whether it is this platform's.
const win = process.platform === 'win32';
print(path.join === join, sep === (win ? '\\' : '/'), typeof EventEmitter, EventEmitter.once === once);
print(proc === process, argv === process.argv, typeof nextTick, EOL === (win ? '\r\n' : '\n'));
print(typeof readFileSync, existsSync(process.argv[1]), st === setTimeout);
const require = createRequire(process.argv[1]);
print(require('node:path') === path, typeof require('./lib/value.js'));
const ns = await import('node:path');
print(ns.default === path, ns.join === join);
const all = await import('process');
print(only === process, all.default === only, all.argv === argv, typeof all.nextTick);
nextTick(() => print('tick'));
