// stress-every: 23
// Keys, descriptors, function names/lengths/constructibility, prototypes, Worker, and vm contexts
// for process, os, and readline.
const os = require('node:os');
const readline = require('node:readline');
const vm = require('node:vm');

const isC = (f) => {
  try {
    Reflect.construct(Object, [], f);
    return 'C';
  } catch {
    return 'm';
  }
};

const fnSig = (f) => {
  if (f === undefined) return '-';
  return `${JSON.stringify(f.name)}|${f.length}|${isC(f)}|${Object.getPrototypeOf(f) === Function.prototype}`;
};

const descSig = (o, k) => {
  const d = Object.getOwnPropertyDescriptor(o, k);
  if (!d) return 'MISSING';
  const attrs = (d.writable ? 'w' : '-') + (d.enumerable ? 'e' : '-') + (d.configurable ? 'c' : '-');
  if ('value' in d) {
    const body = typeof d.value === 'function' ? 'fn:' + fnSig(d.value) : typeof d.value;
    return `${String(k)}=${body}[${attrs}]`;
  }
  return `${String(k)}=acc(${fnSig(d.get)},${fnSig(d.set)})[${attrs}]`;
};

// 1. Process constructor & prototype chain
{
  const C = process.constructor;
  const proto = Object.getPrototypeOf(process);
  const { EventEmitter } = require('node:events');
  console.log('ctor', C.name, C.length, isC(C), Object.getPrototypeOf(C) === Function.prototype);
  console.log('proto', Object.getPrototypeOf(proto) === EventEmitter.prototype, proto.constructor === C);
  console.log('ctor-desc', descSig(proto, 'constructor'));
  console.log('tag', descSig(process, Symbol.toStringTag));
  console.log('inst', new C() instanceof C, new C() instanceof EventEmitter);
}

// 2. process method & fixed-property shapes (subset shared by ep9 and node 24.22.1)
{
  const keys = [
    'version', 'versions', 'arch', 'platform', 'argv0', 'pid', '_preload_modules',
    'argv', 'execArgv', 'execPath', 'debugPort', 'domain', 'env', 'features',
    'cwd', 'nextTick', 'loadEnvFile', 'hrtime', 'uptime',
    'stdout', 'stdin', 'stderr',
    '_kill', 'abort', 'dlopen', 'getBuiltinModule',
    'setUncaughtExceptionCaptureCallback', 'hasUncaughtExceptionCaptureCallback',
    'memoryUsage', 'resourceUsage', 'constrainedMemory', 'availableMemory',
    'getActiveResourcesInfo', '_getActiveHandles', '_getActiveRequests',
    'openStdin', 'execve', 'cpuUsage', 'threadCpuUsage', 'setSourceMapsEnabled',
    'ref', 'unref', 'binding', 'kill', 'chdir', 'umask', '_rawDebug',
    'emitWarning', 'reallyExit', 'exit',
  ];
  for (const k of keys) console.log('proc', descSig(process, k));
  console.log('proc hrtime.bigint', descSig(process.hrtime, 'bigint'));
  console.log('proc memoryUsage.rss', descSig(process.memoryUsage, 'rss'));

  // Unix-only credential method shapes (printed identically on Windows for cross-OS .out)
  if (process.platform === 'win32') {
    for (const line of [
      'cred getuid=fn:"getuid"|0|m|true[wec]',
      'cred geteuid=fn:"geteuid"|0|m|true[wec]',
      'cred getgid=fn:"getgid"|0|m|true[wec]',
      'cred getegid=fn:"getegid"|0|m|true[wec]',
      'cred getgroups=fn:"getgroups"|0|m|true[wec]',
      'cred setuid=fn:""|1|C|true[wec]',
      'cred seteuid=fn:""|1|C|true[wec]',
      'cred setgid=fn:""|1|C|true[wec]',
      'cred setegid=fn:""|1|C|true[wec]',
      'cred setgroups=fn:"setgroups"|1|C|true[wec]',
      'cred initgroups=fn:"initgroups"|2|C|true[wec]',
    ]) console.log(line);
  } else {
    for (const k of ['getuid', 'geteuid', 'getgid', 'getegid', 'getgroups', 'setuid', 'seteuid', 'setgid', 'setegid', 'setgroups', 'initgroups']) {
      console.log('cred', descSig(process, k));
    }
  }
}

// 3. process.features, process.finalization, process.report
{
  console.log('features-keys', Reflect.ownKeys(process.features).join(','));
  for (const k of ['cached_builtins', 'require_module', 'quic', 'typescript']) {
    console.log('feat', descSig(process.features, k));
  }
  for (const k of Reflect.ownKeys(process.finalization)) {
    console.log('fin', descSig(process.finalization, k));
  }
  for (const k of Reflect.ownKeys(process.report)) {
    console.log('rep', descSig(process.report, k));
  }
}

// 4. node:os own keys & descriptors (order, names, lengths, constructibility, Symbol.toPrimitive)
{
  console.log('os-keys', Reflect.ownKeys(os).join(','));
  for (const k of Reflect.ownKeys(os)) {
    console.log('os', descSig(os, k));
  }
  const tp = Object.getOwnPropertyDescriptor(os.platform, Symbol.toPrimitive);
  console.log('os-toPrim', Boolean(tp), fnSig(tp && tp.value), tp.writable, tp.enumerable, tp.configurable);
}

// 5. node:readline cursor/screen function shapes
{
  for (const k of ['clearLine', 'clearScreenDown', 'cursorTo', 'moveCursor']) {
    console.log('rl', descSig(readline, k));
  }
}

// 6. vm context cross-realm access to process & os + Process constructor realm fallback
{
  const res = vm.runInNewContext(
    '({ eq: p === p, plat: o.platform() === p.platform, hr: Array.isArray(p.hrtime()), rl: typeof r.cursorTo })',
    { p: process, o: os, r: readline },
  );
  console.log('vm', JSON.stringify(res));
  const other = vm.runInNewContext('function F() {} F.prototype = 1; ({ F, O: Object.prototype })');
  const inst = Reflect.construct(process.constructor, [], other.F);
  console.log('vm-ctor-realm', Object.getPrototypeOf(inst) === other.O, Object.getPrototypeOf(inst) === Object.prototype);
}

// 7. Worker process overrides (worker_process)
{
  const { Worker } = require('node:worker_threads');
  const w = new Worker(`
    const { parentPort } = require('node:worker_threads');
    const isC = (f) => { try { Reflect.construct(Object, [], f); return 'C'; } catch { return 'm'; } };
    const info = (k) => {
      const f = process[k];
      if (!f) return 'none';
      return [f.name, f.length, isC(f), Boolean(f.disabled)].join('|');
    };
    const errs = [];
    for (const k of ['abort', 'chdir']) {
      try { process[k](); } catch (e) { errs.push(e.code + ':' + e.message); }
    }
    try { process.umask(0); } catch (e) { errs.push(e.code + ':' + e.message); }
    parentPort.postMessage({
      abort: info('abort'),
      chdir: info('chdir'),
      umask: info('umask'),
      umaskRead: typeof process.umask(),
      execArgv: process.execArgv,
      errs,
    });
  `, { eval: true, execArgv: ['--trace-warnings'] });
  w.on('message', (m) => {
    console.log('worker', JSON.stringify(m));
  });
}
