// node:fs, the sync subset of stage 3.
const fs = require('fs');
const os = require('os');
const path = require('path');
const dir = path.join(os.tmpdir(), `ep9rt-fs-${process.pid}-${Date.now()}`);
print(fs === require('node:fs'), fs.existsSync(dir));
const win = process.platform === 'win32';
// The first directory made: dir. node on Windows gives another form of it (likely the \\?\ form),
// so there the line checks only that it is an absolute path with dir's name.
const first = fs.mkdirSync(path.join(dir, 'a', 'b'), { recursive: true });
print(win ? typeof first === 'string' && path.isAbsolute(first) && path.basename(first) === path.basename(dir) : first === dir);
print(fs.mkdirSync(path.join(dir, 'a'), { recursive: true }));
const f = path.join(dir, 'a', 'f.txt');
fs.writeFileSync(f, 'hello\n');
fs.appendFileSync(f, 'world\n');
print(JSON.stringify(fs.readFileSync(f, 'utf8')), fs.readFileSync(f, { encoding: 'utf-8' }).length);
const bytes = fs.readFileSync(f);
print(bytes instanceof Uint8Array, bytes.length, bytes[0]);
const st = fs.statSync(f);
print(st.isFile(), st.isDirectory(), st.size, typeof st.mtimeMs, st.mtime instanceof Date);
print(fs.statSync(path.join(dir, 'a')).isDirectory(), fs.statSync(path.join(dir, 'none'), { throwIfNoEntry: false }));
fs.writeFileSync(path.join(dir, 'a', 'g.txt'), 'g');
print(JSON.stringify(fs.readdirSync(path.join(dir, 'a')).sort()));
const ents = fs.readdirSync(path.join(dir, 'a'), { withFileTypes: true }).sort((x, y) => (x.name < y.name ? -1 : 1));
print(ents.map((e) => `${e.name}:${e.isFile()}:${e.isDirectory()}`).join(' '));
print(fs.realpathSync(dir) === fs.realpathSync(fs.realpathSync(dir)), fs.existsSync(f));
for (const fn of [() => fs.readFileSync(path.join(dir, 'missing')), () => fs.mkdirSync(path.join(dir, 'a')), () => fs.rmSync(path.join(dir, 'a'))]) {
  try {
    fn();
  } catch (e) {
    print(e.code, e.syscall, e.code === 'ERR_FS_EISDIR' ? '-' : e.message.split(',')[0]);
  }
}
fs.unlinkSync(path.join(dir, 'a', 'g.txt'));
print(fs.existsSync(path.join(dir, 'a', 'g.txt')));
fs.rmSync(dir, { recursive: true });
fs.rmSync(dir, { recursive: true, force: true });
print(fs.existsSync(dir));
