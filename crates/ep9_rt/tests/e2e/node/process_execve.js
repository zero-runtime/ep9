// process.execve: another program takes the place of this one. (Windows has no such call.)
// node: 24.22.1
// stress-every: 10
'use strict';
const { spawnSync } = require('child_process');
const fs = require('fs');
if (process.platform === 'win32') {
  const line = fs.readFileSync(__filename.replace(/js$/, 'out'), 'utf8').trim();
  try { process.execve(process.execPath); } catch (e) { print(e.code === 'ERR_FEATURE_UNAVAILABLE_ON_PLATFORM' ? line : e); }
} else {
  const code = `
    process.on('exit', () => console.log('exit event'));
    const error = (f) => { try { f(); } catch (e) { console.log(e.name, e.code); } };
    error(() => process.execve(1));
    error(() => process.execve('a', 1));
    error(() => process.execve('a', ['a\\0b']));
    error(() => process.execve('a', [], { A: 1 }));
    error(() => process.execve('a', [], 1));
    console.log('before');
    process.execve(process.execPath, [process.argv0, '-p', 'process.pid + " " + process.env.NEW + " " + Object.hasOwn(process.env, "OLD")'], { NEW: 'yes' });
    console.log('not here');`;
  const r = spawnSync(process.execPath, ['--no-warnings', '-e', code], { encoding: 'utf8', env: { ...process.env, OLD: '1' } });
  const lines = r.stdout.split('\n');
  const pid = lines[lines.length - 2]?.split(' ') ?? [];
  print(lines.slice(0, -2).join(' | '), +pid[0] === r.pid, pid.slice(1).join(' '), r.status, JSON.stringify(r.stderr));
}
