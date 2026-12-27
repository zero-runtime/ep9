// `import 'node:fs'`: each export is there; the classes work before anything else used them.
// node: 24.22.1
// stress-every: 11
import fs, { constants, createReadStream, Dir, FileReadStream, promises, ReadStream, WriteStream } from 'node:fs';
import * as all from 'node:fs';
import * as P from 'node:fs/promises';
import { Readable } from 'node:stream';
class Mine extends ReadStream { get mine() { return true; } }
console.log(ReadStream === fs.ReadStream, ReadStream === FileReadStream, all.WriteStream === WriteStream, Dir === fs.Dir, P.default === promises, constants === fs.constants);
const s = new Mine(import.meta.filename); let n = 0;
for await (const b of s) n += b.length;
console.log(n > 100, s.mine, s instanceof ReadStream, s instanceof Readable, createReadStream === fs.createReadStream);
console.log(Object.keys(all).filter((k) => !/^lchmod/.test(k)).join());
console.log(Object.keys(P).join());
console.log(Object.keys(all).filter((k) => !/^lchmod/.test(k) && all[k] === undefined).join() === '');
// Stats and Dirent before their first use: one value from the start on.
{
  const { Stats, Dirent } = fs, stats = fs.statSync('.'), entry = fs.readdirSync('.', { withFileTypes: true })[0];
  class Mine extends Dirent { mine() { return this.name; } }
  const mine = new Mine('n', 'p', 2);
  console.log(Stats === fs.Stats, stats instanceof Stats, Object.getPrototypeOf(stats) === Stats.prototype, Stats.length, entry instanceof Dirent, entry.constructor === Dirent, Dirent.name, Dirent.length, mine.mine(), mine.isDirectory(), mine instanceof Dirent, new Stats(1, 2).dev);
  try { Dirent('n'); } catch (e) { console.log(e.name); }
}
