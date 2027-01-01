// stress-every: 100
// The store of an AsyncLocalStorage in the events and callbacks of a child process.
'use strict';
const { AsyncLocalStorage } = require('node:async_hooks');
const { execFile, spawn } = require('child_process');
const path = require('path');
const A = new AsyncLocalStorage();
const program = [...require('../node/lib/program'), path.join(__dirname, 'lib', 'say.js')];
const log = (...x) => console.log(...x, A.getStore());

A.run('exec', () => {
  execFile(process.execPath, [...program, 'one'], (e, out) => {
    log('callback', e, out.trim());
    A.run('spawn', () => {
      const child = spawn(process.execPath, [...program, 'two']);
      A.run('reader', () => child.stdout.on('data', (part) => log('data', String(part).trim())));
      child.on('spawn', () => log('spawn')).on('exit', () => log('exit')).on('close', () => {
        log('close');
        A.run('bad', () => {
          spawn(path.join(__dirname, 'no such program')).on('error', (e) => log(e.code));
        });
      });
    });
  });
});
log('main');
