// The bytes that node:fs writes (Codex rt-s3 F4): a string in the latin1 or ascii encoding is
// the low byte of each UTF-16 unit; a TypedArray or a DataView is the bytes that it views (a
// Uint16Array is 2 bytes per element in memory order). A name that is no encoding throws.
const fs = require('fs');
const os = require('os');
const path = require('path');
const f = path.join(os.tmpdir(), `ep9rt-bytes-${process.pid}`);
const show = (what, write) => {
  try {
    write();
    print(what, Array.from(fs.readFileSync(f)).join(','));
  } catch (e) {
    print(what, e.code, e.message);
  }
};
show('utf8', () => fs.writeFileSync(f, 'ÿ€'));
show('latin1', () => fs.writeFileSync(f, 'ÿĀ', 'latin1'));
show('ascii', () => fs.writeFileSync(f, 'ÿ', { encoding: 'ascii' }));
show('append latin1', () => fs.appendFileSync(f, 'é', 'latin1'));
show('LATIN1', () => fs.writeFileSync(f, 'é', 'LATIN1'));
show('nope', () => fs.writeFileSync(f, 'x', 'nope'));
show('u16', () => fs.writeFileSync(f, new Uint16Array([0x0102, 0x0304])));
show('i8', () => fs.writeFileSync(f, new Int8Array([-1, -128, 127])));
show('f64', () => fs.writeFileSync(f, new Float64Array([1])));
show('u32 sub', () => fs.writeFileSync(f, new Uint32Array([0x04030201, 0x08070605, 0x0c0b0a09]).subarray(1, 2)));
show('sub', () => fs.writeFileSync(f, new Uint8Array([1, 2, 3, 4]).subarray(1, 3)));
show('dataview', () => fs.writeFileSync(f, new DataView(new Uint8Array([7, 8]).buffer)));
show('dataview part', () => fs.writeFileSync(f, new DataView(new Uint8Array([1, 2, 3, 4, 5]).buffer, 1, 3)));
show('append u16', () => fs.appendFileSync(f, new Uint16Array([0x0a09])));
fs.unlinkSync(f);
// process.stdout.write takes the same views: 0x0a41 is the bytes 'A', '\n'.
process.stdout.write(new Uint16Array([0x0a41]));
process.stdout.write(new DataView(new Uint8Array([0x42, 0x0a]).buffer));
