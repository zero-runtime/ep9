// node:fs boolean options (Codex rt-s3 F2): a recursive or force option that is not a boolean
// throws ERR_INVALID_ARG_TYPE before the path is touched (a string 'false' must not delete a
// tree); undefined is false.
const fs = require('fs');
const os = require('os');
const path = require('path');
const d = path.join(os.tmpdir(), `ep9rt-bool-${process.pid}`);
fs.mkdirSync(path.join(d, 'sub'), { recursive: true });
fs.writeFileSync(path.join(d, 'sub', 'f'), 'x');
const tryIt = (what, fn) => {
  try {
    fn();
    print(what, 'no throw');
  } catch (e) {
    print(what, e.code, e.name, e.message);
  }
};
tryIt('rm recursive string', () => fs.rmSync(d, { recursive: 'false' }));
print('file still there', fs.existsSync(path.join(d, 'sub', 'f')));
tryIt('rm recursive 1', () => fs.rmSync(d, { recursive: 1 }));
tryIt('rm recursive null', () => fs.rmSync(d, { recursive: null }));
tryIt('rm force string', () => fs.rmSync(path.join(d, 'none'), { force: 'yes' }));
tryIt('rm force object', () => fs.rmSync(path.join(d, 'none'), { force: {} }));
tryIt('mkdir recursive string', () => fs.mkdirSync(path.join(d, 'm', 'n'), { recursive: 'yes' }));
print('mkdir made nothing', fs.existsSync(path.join(d, 'm')));
tryIt('rm force true', () => fs.rmSync(path.join(d, 'none'), { force: true }));
tryIt('mkdir recursive false', () => fs.mkdirSync(path.join(d, 'm2'), { recursive: false }));
fs.rmSync(d, { recursive: true });
print('cleaned', fs.existsSync(d));
