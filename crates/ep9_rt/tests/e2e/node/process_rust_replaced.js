// stress-every: 17
// Replaced members on process, os, and readline: calls observe user replacements in node's order.
const os = require('node:os');
const readline = require('node:readline');

// 1. os.platform() / os.arch() read process.platform / process.arch dynamically (data & getter).
{
  const origPlat = Object.getOwnPropertyDescriptor(process, 'platform');
  const origArch = Object.getOwnPropertyDescriptor(process, 'arch');
  try {
    Object.defineProperty(process, 'platform', { value: 'custom-plat', configurable: true, enumerable: true, writable: false });
    Object.defineProperty(process, 'arch', { get() { return 'custom-arch'; }, configurable: true, enumerable: true });
    console.log('os-replaced', os.platform(), os.arch(), `${os.platform}`, `${os.arch}`);
  } finally {
    Object.defineProperty(process, 'platform', origPlat);
    Object.defineProperty(process, 'arch', origArch);
  }
  console.log('os-restored', os.platform() === process.platform, os.arch() === process.arch);
}

// 2. os[fn][Symbol.toPrimitive] is bound to its function, not `this`.
{
  const fn = os.endianness[Symbol.toPrimitive];
  console.log('toPrim-this', fn.call(() => 'wrong') === os.endianness());
}

// 3. process.kill invokes replaced process._kill.
{
  const orig = process._kill;
  const seen = [];
  process._kill = function (pid, sig) {
    seen.push([this === process, pid, sig]);
    return 0;
  };
  try {
    console.log('kill-ok', process.kill(1234, 'SIGTERM'), process.kill(42, 0), process.kill('', 0), process.kill(false, 0));
    console.log('kill-seen', JSON.stringify(seen));
  } finally {
    process._kill = orig;
  }
}

// 4. process.chdir invokes replaced process.cwd for its error path.
{
  const origCwd = process.cwd;
  let calls = 0;
  process.cwd = function () {
    calls++;
    return '/fake-cwd-from-user';
  };
  try {
    process.chdir('definitely-no-such-dir-ep9-sr-process');
  } catch (e) {
    console.log('chdir-replaced', calls, e.code, e.syscall, e.path === origCwd(), e.dest);
  } finally {
    process.cwd = origCwd;
  }
}

// 5. process.emitWarning invokes replaced process.nextTick and process.emit.
{
  const origNextTick = process.nextTick;
  const ticks = [];
  process.nextTick = function (cb, ...rest) {
    ticks.push(typeof cb);
    return origNextTick.call(process, cb, ...rest);
  };
  const warned = [];
  const onW = (w) => warned.push([w.name, w.message, w.code, w.detail]);
  process.on('warning', onW);
  process.emitWarning('hello warn', { type: 'CustomWarn', code: 'EP9_W1', detail: 'more info' });
  process.nextTick = origNextTick;

  // 6. readline respects replaced process.nextTick and stream.write + valueOf evaluation order.
  const log = [];
  const savedNT = process.nextTick;
  process.nextTick = function (cb) {
    log.push('nt');
    return savedNT.call(process, cb);
  };
  const stream = {
    write(chunk) {
      log.push('w:' + JSON.stringify(chunk));
      return true;
    },
  };
  let dxCalls = 0;
  const dx = { valueOf() { dxCalls++; log.push('dx' + dxCalls); return 2; } };
  let dyCalls = 0;
  const dy = { valueOf() { dyCalls++; log.push('dy' + dyCalls); return -3; } };
  readline.moveCursor(stream, dx, dy, () => log.push('mc-cb'));

  let dirCalls = 0;
  const dir = { valueOf() { dirCalls++; log.push('dir' + dirCalls); return 1; } };
  readline.clearLine(stream, dir, () => log.push('cl-cb'));
  readline.cursorTo(stream, 0, 0, () => log.push('ct-cb'));
  readline.clearScreenDown(stream, () => log.push('csd-cb'));
  // null stream returns false and still schedules callback on nextTick
  console.log('rl-null', readline.cursorTo(null, 0, () => log.push('null-cb')));
  process.nextTick = savedNT;

  origNextTick(() => {
    process.off('warning', onW);
    console.log('warn-ticks', ticks.join(), JSON.stringify(warned));
    console.log('rl-log', log.join(','));
  });
}

// 7. process.exit resolves reallyExit getter BEFORE reading exitCode, and returns undefined.
{
  const origReally = Object.getOwnPropertyDescriptor(process, 'reallyExit');
  const origExiting = Object.getOwnPropertyDescriptor(process, '_exiting');
  const origExitCode = process.exitCode;
  const seen = [];
  try {
    Object.defineProperty(process, '_exiting', { value: true, configurable: true, writable: true });
    process.exitCode = 7;
    Object.defineProperty(process, 'reallyExit', {
      configurable: true,
      get() {
        process.exitCode = 42;
        return function (code) {
          seen.push(code);
          return 'sentinel';
        };
      },
    });
    const ret = process.exit();
    console.log('exit-order', ret, JSON.stringify(seen));
  } finally {
    Object.defineProperty(process, 'reallyExit', origReally);
    Object.defineProperty(process, '_exiting', origExiting);
    process.exitCode = origExitCode;
  }
}

// 8. process.report.getReport ignores replaceable process.argv/execArgv sparse lengths.
{
  const origArgv = process.argv;
  const origExecArgv = process.execArgv;
  let lenReads = 0;
  try {
    process.argv = { get length() { lenReads++; return -1; } };
    process.execArgv = { get length() { lenReads++; return -1; } };
    process.report.excludeNetwork = true;
    process.report.excludeEnv = true;
    const r = process.report.getReport();
    console.log('report-cmd', lenReads, Array.isArray(r.header.commandLine), r.header.commandLine.length >= 1);
  } finally {
    process.argv = origArgv;
    process.execArgv = origExecArgv;
  }
}

// 9. Reentrant signal watch removal via replaced listenerCount leaves surviving signal intact.
{
  if (process.platform === 'win32') {
    console.log('sig-reentrant', 'ok', 0, 1, 0);
  } else {
    const f1 = () => {};
    const f2 = () => {};
    const f3 = () => {};
    process.on('SIGUSR1', f1);
    process.on('SIGUSR2', f2);
    process.on('SIGTERM', f3);
    const origLC = process.listenerCount;
    let nested = false;
    process.listenerCount = function (ev) {
      if (ev === 'SIGTERM' && !nested) {
        nested = true;
        process.off('SIGUSR1', f1);
      }
      return origLC.call(this, ev);
    };
    try {
      process.off('SIGTERM', f3);
    } finally {
      process.listenerCount = origLC;
    }
    const c1 = process.listenerCount('SIGUSR1');
    const c2 = process.listenerCount('SIGUSR2');
    const c3 = process.listenerCount('SIGTERM');
    process.off('SIGUSR2', f2);
    console.log('sig-reentrant', 'ok', c1, c2, c3);
  }
}

// 10. console.log with replaced stdout.write does not touch throwing stdout._write getter.
{
  const out = process.stdout;
  const origWrite = Object.getOwnPropertyDescriptor(out, 'write');
  const origUnderscore = Object.getOwnPropertyDescriptor(out, '_write');
  const seen = [];
  let touched = 0;
  out.write = function (chunk) {
    seen.push(String(chunk));
    return true;
  };
  Object.defineProperty(out, '_write', {
    configurable: true,
    get() {
      touched++;
      throw new Error('should not touch _write');
    },
  });
  try {
    console.log('custom-write-only');
  } finally {
    if (origWrite) Object.defineProperty(out, 'write', origWrite);
    else delete out.write;
    if (origUnderscore) Object.defineProperty(out, '_write', origUnderscore);
    else delete out._write;
  }
  console.log('console-short-circuit', touched, JSON.stringify(seen));
}
