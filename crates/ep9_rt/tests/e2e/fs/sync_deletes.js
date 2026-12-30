// The sync functions of node:fs that take away, move or overwrite something: only what the system says about the path
// decides, never a function that the program put in the place of one of node:fs or of its classes.
// node: 24.22.1
// stress-every: 1500
'use strict';
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const own = { ...fs };
const top = own.mkdtempSync(path.join(os.tmpdir(), 'ep9-fs-deletes-'));
const at = (...names) => path.join(top, 'w', ...names);
const [file, other, folder, full, empty, link, none] = ['file', 'other', 'folder', 'full', 'empty', 'link', 'none'].map((name) => at(name));
function fresh() {
  own.rmSync(at(), { recursive: true, force: true });
  own.mkdirSync(at('folder', 'in'), { recursive: true });
  own.writeFileSync(at('folder', 'x'), '1');
  own.writeFileSync(at('folder', 'in', 'y'), '2');
  own.mkdirSync(full);
  own.writeFileSync(at('full', 'z'), '3');
  own.mkdirSync(empty);
  own.writeFileSync(file, 'file');
  own.writeFileSync(other, 'other');
  own.symlinkSync(folder, link, 'junction');
}
// All that is there: a folder ends with /, a link with @, a file shows its text.
function tree(dir, before = '') {
  return own.readdirSync(dir).sort().map((name) => {
    const [full, shown] = [path.join(dir, name), before + name];
    const stats = own.lstatSync(full);
    if (stats.isSymbolicLink()) return `${shown}@`;
    if (stats.isDirectory()) return [`${shown}/`, tree(full, `${shown}/`)].filter(Boolean).join(' ');
    return `${shown}=${own.readFileSync(full, 'latin1')}`;
  }).join(' ');
}
// What the program says about each path.
const { prototype } = fs.Stats;
const methods = Object.getPrototypeOf(prototype);
const { isDirectory, isFile, isSymbolicLink } = methods;
function lie(kind, run) {
  const said = { isDirectory: () => kind === 'a folder', isFile: () => kind === 'a file', isSymbolicLink: () => false };
  const answer = kind === 'nothing' ? undefined : { ...said, mode: kind === 'a folder' ? 0o40777 : 0o100666, size: 0, dev: 1, ino: 1 };
  for (const name of ['lstatSync', 'statSync', 'fstatSync']) fs[name] = () => answer;
  Object.assign(fs, { existsSync: () => kind !== 'nothing', accessSync: () => {}, readdirSync: () => [] });
  Object.assign(methods, said);
  try { return run(); } finally {
    for (const name of ['lstatSync', 'statSync', 'fstatSync', 'existsSync', 'accessSync', 'readdirSync']) fs[name] = own[name];
    Object.assign(methods, { isDirectory, isFile, isSymbolicLink });
  }
}
const calls = {
  'rmSync folder': () => fs.rmSync(folder),
  'rmSync folder force': () => fs.rmSync(folder, { force: true }),
  'rmSync empty': () => fs.rmSync(empty),
  'rmSync file': () => fs.rmSync(file),
  'rmSync file recursive': () => fs.rmSync(file, { recursive: true }),
  'rmSync link': () => fs.rmSync(link),
  'rmSync link recursive': () => fs.rmSync(link, { recursive: true, force: true }),
  'rmSync folder recursive': () => fs.rmSync(folder, { recursive: true, force: true }),
  'rmSync none': () => fs.rmSync(none, { recursive: true, force: true }),
  'rmdirSync folder': () => fs.rmdirSync(folder),
  'rmdirSync empty': () => fs.rmdirSync(empty),
  'rmdirSync file': () => fs.rmdirSync(file),
  'unlinkSync folder': () => fs.unlinkSync(folder),
  'unlinkSync empty': () => fs.unlinkSync(empty),
  'unlinkSync link': () => fs.unlinkSync(link),
  'unlinkSync file': () => fs.unlinkSync(file),
  'renameSync file folder': () => fs.renameSync(file, folder),
  'renameSync folder full': () => fs.renameSync(folder, full),
  'renameSync file other': () => fs.renameSync(file, other),
  'renameSync link none': () => fs.renameSync(link, none),
  'copyFileSync file folder': () => fs.copyFileSync(file, folder),
  'copyFileSync file link': () => fs.copyFileSync(file, link),
  'copyFileSync file other': () => fs.copyFileSync(file, other),
  'copyFileSync file other new': () => fs.copyFileSync(file, other, fs.constants.COPYFILE_EXCL),
  'cpSync file folder': () => fs.cpSync(file, folder),
  'cpSync folder file': () => fs.cpSync(folder, file, { recursive: true }),
  'cpSync file other': () => fs.cpSync(file, other),
  'cpSync file other keep': () => fs.cpSync(file, other, { force: false }),
  'cpSync folder full': () => fs.cpSync(folder, full, { recursive: true }),
  'truncateSync folder': () => fs.truncateSync(folder),
  'truncateSync file': () => fs.truncateSync(file, 2),
  'truncateSync none': () => fs.truncateSync(none),
  'writeFileSync folder': () => fs.writeFileSync(folder, 'new'),
  'writeFileSync link': () => fs.writeFileSync(link, Buffer.from('new')),
  'writeFileSync file': () => fs.writeFileSync(file, 'new'),
  'writeFileSync file wx': () => fs.writeFileSync(file, 'new', { flag: 'wx' }),
  'writeFileSync file wx view': () => fs.writeFileSync(file, Buffer.from('new'), { flag: 'wx' }),
  'writeFileSync file ax': () => fs.writeFileSync(file, 'new', { flag: 'ax' }),
  'writeFileSync file r+': () => fs.writeFileSync(file, 'new', { flag: 'r+' }),
  'writeFileSync none r+': () => fs.writeFileSync(none, 'new', { flag: 'r+' }),
  'appendFileSync folder': () => fs.appendFileSync(folder, 'new'),
  'appendFileSync file': () => fs.appendFileSync(file, 'new'),
  'openSync file wx+': () => fs.closeSync(fs.openSync(file, 'wx+')),
  'openSync folder w': () => fs.closeSync(fs.openSync(folder, 'w')),
  'openSync file w': () => fs.closeSync(fs.openSync(file, 'w')),
  'mkdirSync file': () => fs.mkdirSync(file, { recursive: true }),
  'mkdirSync folder': () => fs.mkdirSync(folder),
  'mkdtempSync': () => fs.renameSync(fs.mkdtempSync(at('t-')), none),
  'mkdtempDisposableSync': () => { const made = fs.mkdtempDisposableSync(at('t-')); own.writeFileSync(path.join(made.path, 'a'), ''); made.remove(); },
};
// (the first call of cpSync takes the functions of node:fs)
fresh();
fs.cpSync(file, none);
let before = '';
for (const [name, call] of Object.entries(calls)) {
  for (const kind of ['the truth', 'a file', 'a folder', 'nothing']) {
    fresh();
    before = tree(at());
    let result = 'ok';
    // (the systems have other codes for one mistake, and cpSync looks more than once)
    try { if (kind === 'the truth') call(); else lie(kind, call); } catch (err) { result = `error${name.startsWith('rmSync') ? ` ${err.code}` : ''}`; }
    const after = tree(at());
    console.log(`${name}, ${kind}: ${result} ${after === before ? 'all is there' : after}`);
  }
}
own.rmSync(top, { recursive: true });
