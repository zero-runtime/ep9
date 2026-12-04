// import of built-in modules (design 7.4): the default export is the module object, and the
// named exports are its properties.
import path, { join, sep } from 'node:path';
import EventEmitter, { once } from 'events';
import proc, { argv, nextTick } from 'node:process';
import { readFileSync, existsSync } from 'fs';
import { setTimeout as st } from 'node:timers';
import { EOL } from 'node:os';
import { createRequire } from 'node:module';
print(path.join === join, sep, typeof EventEmitter, EventEmitter.once === once);
print(proc === process, argv === process.argv, typeof nextTick, JSON.stringify(EOL));
print(typeof readFileSync, existsSync(process.argv[1]), st === setTimeout);
const require = createRequire(process.argv[1]);
print(require('node:path') === path, typeof require('./lib/value.js'));
const ns = await import('node:path');
print(ns.default === path, ns.join === join);
nextTick(() => print('tick'));
