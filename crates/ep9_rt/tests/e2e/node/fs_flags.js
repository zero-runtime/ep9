// node:fs write flags and mode (Codex rt-s3 F1): an x flag on a file that is there throws
// EEXIST and keeps the file; r+ writes over the start; a flag that node does not know throws
// before the open; the mode of a new file (unix; a umask of 022 or 002 keeps these modes).
const fs = require('fs');
const os = require('os');
const path = require('path');
const f = path.join(os.tmpdir(), `ep9rt-flags-${process.pid}`);
const show = (what, write) => {
  try {
    write();
    print(what, 'ok', fs.readFileSync(f, 'utf8'));
  } catch (e) {
    print(what, e.code, fs.existsSync(f) ? fs.readFileSync(f, 'utf8') : '-');
  }
};
fs.writeFileSync(f, 'old');
for (const flag of ['wx', 'xw', 'ax', 'xa', 'wx+', 'ax+']) show(flag, () => fs.writeFileSync(f, 'new', { flag }));
show('append wx', () => fs.appendFileSync(f, 'new', { flag: 'wx' }));
show('r+', () => fs.writeFileSync(f, 'N', { flag: 'r+' }));
show('a+', () => fs.writeFileSync(f, '!', { flag: 'a+' }));
show('append w', () => fs.appendFileSync(f, 'w', { flag: 'w' }));
show('w+', () => fs.writeFileSync(f, 'plus', { flag: 'w+' }));
try {
  fs.writeFileSync(f, 'q', { flag: 'q' });
} catch (e) {
  print('q', e.code, e.name, e.message);
}
fs.unlinkSync(f);
show('r+ none', () => fs.writeFileSync(f, 'x', { flag: 'r+' }));
show('wx new', () => fs.writeFileSync(f, 'fresh', { flag: 'wx' }));
fs.unlinkSync(f);
show('ax new', () => fs.appendFileSync(f, 'fresh', { flag: 'ax' }));
fs.unlinkSync(f);
const unix = process.platform !== 'win32';
for (const mode of [0o600, '640']) {
  fs.writeFileSync(f, 'x', { mode });
  print('mode', typeof mode, !unix || (fs.statSync(f).mode & 0o777) === (typeof mode === 'string' ? 0o640 : 0o600));
  fs.unlinkSync(f);
}
for (const mode of ['9', true, 1.5, -1]) {
  try {
    fs.writeFileSync(f, 'x', { mode });
    print('mode', mode, 'no throw');
  } catch (e) {
    print('mode', String(mode), e.code, e.message);
  }
}
print('left', fs.existsSync(f));
