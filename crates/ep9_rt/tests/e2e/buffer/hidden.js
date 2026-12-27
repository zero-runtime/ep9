// The global Buffer is that of the module also when the exports are changed before its first read, and no
// step reads a hidden member through Object.prototype.
const fs = require('fs');
const lib = require('buffer');
const real = lib.Buffer;
lib.Buffer = { alloc() { throw new Error('the changed one'); } };
const out = [`global ${typeof Buffer} ${Buffer === real}`];
lib.Buffer = real;

const seen = [];
const names = ['codes', 'message', 'code', 'type'];
for (const code of ['ERR_UNKNOWN_ENCODING', 'ERR_BUFFER_OUT_OF_BOUNDS', 'ERR_OUT_OF_RANGE']) names.push(code, `text:${code}`);
for (const name of names) {
  const get = () => { seen.push(`get ${name}`); };
  const set = () => { seen.push(`set ${name}`); };
  Object.defineProperty(Object.prototype, name, { __proto__: null, configurable: true, get, set });
}
const { StringDecoder } = require('string_decoder');
const steps = {
  from: () => Buffer.from('ab', 'no'),
  again: () => Buffer.from('ab', 'no'),
  bounds: () => Buffer.from(new ArrayBuffer(1), 5),
  size: () => Buffer.alloc(-1),
  toString: () => Buffer.from('ab').toString('no'),
  decoder: () => new StringDecoder('no'),
  toJSON: () => JSON.stringify(Buffer.from('ab')),
  write: () => new StringDecoder('utf8').write(Buffer.from('ab')),
};
for (const name of Object.keys(steps)) {
  let r;
  seen.length = 0;
  try { r = steps[name](); } catch (e) { r = `${e.name} ${Object.hasOwn(e, 'code') && e.code} ${e.message}`; }
  out.push(`${name} | ${seen.join()} | ${r}`);
}
for (const name of names) delete Object.prototype[name];
fs.writeSync(1, `${out.join('\n')}\n`);
