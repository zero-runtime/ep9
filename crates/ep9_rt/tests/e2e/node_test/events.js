// exit: 1
// stress-every: 61
'use strict';
// Each event of a run with all its members, in order, for a file of the same process (isolation "none").
const { run } = require('node:test');
const path = require('node:path');

const show = (v, depth = 0) => {
  if (typeof v === 'string') return JSON.stringify(v.replace(/^duration_ms .*/, 'duration_ms'));
  if (v === null || typeof v !== 'object') return String(v);
  if (v instanceof Error) {
    const cause = 'cause' in v ? show(v.cause) : '-';
    return `<${v.name} ${v.code} ${v.failureType} ${JSON.stringify(v.message)} ${cause}>`;
  }
  if (Array.isArray(v)) return `[${v.map((v) => show(v, depth + 1))}]`;
  const member = (k) => {
    if (k === 'duration_ms') return `${k}: ${typeof v[k]}`;
    return `${k}: ${k === 'file' ? path.basename(v[k]) : show(v[k], depth + 1)}`;
  };
  return `{ ${Object.keys(v).map(member).join(', ')} }`;
};

const files = [path.join(__dirname, 'lib', 'mixed.js')];
const stream = run({ files, isolation: 'none' });
stream.on('data', ({ type, data }) => { print(type, show(data)); });
stream.on('test:summary', ({ success }) => { print('event', success); });
stream.on('end', () => { print(globalThis.mixedLog.join('\n')); print(process.exitCode); });
