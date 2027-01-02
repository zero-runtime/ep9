// fork: the messages in both serializations, the end of the channel from both sides, and the errors of `send`.
// node: 24.22.1
// stress-every: 10
'use strict';
const { fork, spawn, spawnSync } = require('child_process');
const path = require('path');
const program = path.join(__dirname, 'lib', 'fork_child.js');
const sent = {
  json: [null, 12.5, 'é\u20ac\u{1F600}\n', [1, [2, { a: null }]], { toJSON() { return 'json'; } }, { u: undefined, d: new Date(0) }, 'x'.repeat(300000)],
  advanced: [null, [12n], 'é\u20ac\u{1F600}', [1, , 3], new Map([[{ k: 1 }, new Set([1])]]), { b: Buffer.from('hi'), f: new Float64Array([1.5]) },
    new Date(0), /x/gi, new RangeError('boom'), 'x'.repeat(300000)],
};
const done = (child) => new Promise((ok) => { child.on('close', ok); });

(async () => {
  for (const serialization of ['json', 'advanced']) {
    const child = fork(program, ['echo'], { serialization, silent: true });
    let out = '';
    child.stdout.on('data', (text) => { out += text; });
    const log = [];
    child.on('message', ({ m, text }) => {
      const same = typeof m === 'string' ? m.length : Buffer.isBuffer(m?.b) ? m.b.toString() : typeof m;
      log.push(String(text).replace(/\n[^]*?(?=$|\]$)/, ' ..') + ' | ' + same);
      // (not before: what the child still writes when its channel closes is lost)
      if (m === sent[serialization].at(-1)) child.send('bye');
    });
    child.on('disconnect', () => log.push(`disconnect ${child.connected} ${child.channel}`));
    child.on('exit', (code, signal) => log.push(`exit ${code} ${signal}`));
    for (const m of sent[serialization]) child.send(m);
    await done(child);
    print(serialization);
    // (the exit and the end of the channel come in any order)
    const messages = log.filter((line) => !/^(exit|disconnect)/.test(line));
    for (const line of messages) print('  ' + line);
    print('  ' + log.filter((line) => !messages.includes(line)).sort().join(', '), JSON.stringify(out));
  }

  // What the child sees.
  {
    const child = fork(program, ['look'], { silent: true, execArgv: ['--no-warnings'], env: { ...process.env } });
    let out = '';
    child.stdout.on('data', (text) => { out += text; });
    child.on('message', (m) => print('look', JSON.stringify(m)));
    await done(child);
    print(out);
  }

  // A child with no listener ends by itself, also one that lets its channel go; messages wait for a listener.
  for (const mode of ['idle', 'unref']) {
    const child = fork(program, [mode]);
    child.on('message', (m) => print(m, child.connected));
    await done(child);
    print(mode, child.exitCode, child.connected);
  }
  {
    const child = fork(program, ['late']);
    child.send('first');
    child.on('message', (m) => { print(m); child.disconnect(); });
    await done(child);
  }

  // The errors.
  {
    const child = fork(program, ['idle']);
    await done(child);
    const error = (f) => { try { return String(f()); } catch (e) { return `${e.name} ${e.code}`; } };
    print(error(() => child.send()), error(() => child.send(() => {})), error(() => child.send('a', {})), error(() => child.send('a', null, 1)));
    print(await new Promise((ok) => { child.once('error', (e) => ok(`error ${e.code} ${e.message}`)); print(child.send('a')); }));
    print(await new Promise((ok) => { child.send('a', (e) => ok(`callback ${e.code}`)); }));
    print(await new Promise((ok) => { child.once('error', (e) => ok(`error ${e.code}`)); child.disconnect(); }));
    print(error(() => fork(program, ['idle'], { stdio: ['pipe', 'pipe', 'pipe', 'pipe'] })), error(() => fork(program, ['idle'], { stdio: 'ipcs' })),
      error(() => fork(program, ['idle'], { serialization: 'x' })), error(() => fork(program, 1)), error(() => fork(1)),
      error(() => spawn(process.execPath, [], { stdio: ['ipc', 'ipc'] })), error(() => spawnSync(process.execPath, [], { stdio: ['ipc'] })));
  }

  // 'ipc' at another place, and a program that is started with spawn.
  {
    const child = spawn(process.execPath, [program, 'echo'], { stdio: ['ignore', 'pipe', 'inherit', 'ignore', 'ipc'] });
    child.on('message', ({ text }) => { print('spawn', text, child.stdio[4]); child.send('bye'); });
    child.send([1]);
    child.stdout.resume();
    await done(child);
  }
})();
