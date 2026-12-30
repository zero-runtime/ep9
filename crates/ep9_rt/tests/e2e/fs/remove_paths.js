// Paths that name a folder in another way (a link, `x/`, `x/.`, `x/..`): what rm, rmdir and cp do to every
// file around them. The files lib/remove_paths.<system>.txt have the lines of node on each system
// (`node remove_paths.js write` makes the one of its system).
// node: 24.22.1
// stress-every: 200
'use strict';
const fs = require('fs'), os = require('os'), path = require('path');
const { dir, p, say, tree } = require('./lib/kit')('fs remove paths');
// (this program removes `..`: only in a folder that it made below the one for temporary files)
if (!dir.startsWith(fs.realpathSync(os.tmpdir()) + path.sep) || fs.readdirSync(dir).length !== 0) throw new Error(`not a new folder: ${dir}`);
const win = process.platform === 'win32';
const fresh = () => {
  fs.rmSync(p('t'), { recursive: true, force: true });
  for (const d of [['t', 'w', 'd', 'e'], ['t', 'w', 'empty'], ['t', 'out', 'in']]) fs.mkdirSync(p(...d), { recursive: true });
  for (const f of [['w', 'd', 'x'], ['w', 'd', 'e', 'y'], ['w', 'file'], ['out', 'z'], ['out', 'in', 'u'], ['v']]) fs.writeFileSync(p('t', ...f), f.at(-1));
  for (const [to, at] of [[['w', 'd'], 'link'], [['out'], 'far'], [['none'], 'lost']]) fs.symlinkSync(p('t', ...to), p('t', 'w', at), 'junction');
};
const kinds = {
  'rm': ['rm', (at) => [at, { recursive: true }]],
  'rm force': ['rm', (at) => [at, { recursive: true, force: true }]],
  'rmdir': ['rmdir', (at) => [at, { recursive: true }]],
  'cp from': ['cp', (at) => [at, p('t', 'new'), { recursive: true, force: true }]],
  'cp to': ['cp', (at) => [p('t', 'out'), at, { recursive: true, force: true }]],
};
const forms = {
  sync: async (k, a) => fs[`${k}Sync`](...a),
  callback: (k, a) => new Promise((ok, no) => fs[k](...a, (e) => (e ? no(e) : ok()))),
  promise: (k, a) => fs.promises[k](...a),
};
const paths = ['w/d', 'w/d/', 'w/d//', 'w/d/.', 'w/d/..', 'w/..', 'w/link', 'w/link/', 'w/link//', 'w/link/.', 'w/far/', 'w/far/in/..', 'w/lost', 'w/lost/', 'w/empty/', 'w/empty/.', 'w/file', 'w/file/', 'w/file/.', 'w/none', 'w/none/', 'w/none/..'];
process.removeAllListeners('warning');
(async () => {
  const lines = [];
  for (const [label, [k, args]] of Object.entries(kinds)) {
    for (const at of paths) {
      for (const form in forms) {
        // (node ends with an abort in the C++ library, or copies until a path is too long)
        if (k === 'cp' && /\.\.?$|lost/.test(at)) continue;
        fresh();
        let end = 'ok';
        try { await forms[form](k, args(p('t') + path.sep + at.replaceAll('/', path.sep))); } catch (e) { end = `${e.code || 'EINVAL'} ${e.syscall ?? '-'}`; }
        const left = fs.existsSync(p('t')) ? tree(p('t')).map((s) => s.replace(/(=|->).*/, (m, c) => c)).join(' ').replaceAll('\\', '/') : 'nothing';
        lines.push(`${label}, ${form}, ${at}: ${end}: ${left}`);
      }
    }
  }
  const file = path.join(__dirname, 'lib', `remove_paths.${process.platform}.txt`);
  if (process.argv[2] === 'write') return fs.writeFileSync(file, lines.join('\n') + '\n');
  const read = (at) => fs.readFileSync(at, 'utf8').trimEnd().split(/\r?\n/), want = read(file);
  // (rmdir says of `x/..` that it is not empty on macOS 15, as on Linux, and EINVAL on macOS 27)
  const old = process.platform === 'darwin' ? read(file.replace('darwin', 'linux')) : [];
  // (the callbacks and promises of node remove the files of a folder at the same time: below `x/..` a file can stay, if `x` goes first)
  const inNode = path.basename(process.execPath).startsWith('node');
  const more = (line, all = '') => {
    const [head, end, left] = line.split(': '), [h, e, l] = all.split(': ');
    return inNode && /, (callback|promise), .*\.\.$/.test(head) && head === h && end === e && l.split(' ').every((s) => s === '' || left.split(' ').includes(s));
  };
  for (const [i, line] of lines.entries()) if (line !== want[i] && !(line.includes('..:') && old.includes(line)) && !more(line, want[i]) && !more(line, old[i])) say(line, 'node', want[i]);
  say(lines.length, lines.length === want.length, win || lines.some((s) => s.includes('ENOTDIR')));
})();
