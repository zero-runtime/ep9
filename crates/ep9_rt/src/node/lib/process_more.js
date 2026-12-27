// The parts of `process` that few programs use: ports of node's lib/internal/process/per_thread.js
// (cpuUsage, threadCpuUsage, resourceUsage, memoryUsage, the class of allowedNodeEnvironmentFlags),
// lib/internal/process/report.js, lib/internal/process/finalization.js and
// lib/internal/bootstrap/switches/does_own_process_state.js (the user and group ids); v24.22.1; MIT, see
// THIRD-PARTY-LICENSE.
//
// The completion value is a function (process, n, uv) -> the record `ep9:process_more`, which
// lib/process.js loads at the first use of one of them.
(function (process, n, uv) {
  'use strict';

  const errors = n.errors();
  const { codes, makeNodeErrorWithCode, validateNumber, validateObject, validateString } = errors;
  const { ErrnoException, UVException, notBuilt } = uv;
  const isWindows = process.platform === 'win32';

  // The value of a host function, or its error.
  function checked(value, syscall) {
    if (typeof value === 'number' && value < 0) throw new UVException({ errno: value, syscall });
    return value;
  }

  function validateArray(value, name) {
    if (!Array.isArray(value)) throw new codes.ERR_INVALID_ARG_TYPE(name, 'Array', value);
  }

  function validateBoolean(value, name) {
    if (typeof value !== 'boolean') throw new codes.ERR_INVALID_ARG_TYPE(name, 'boolean', value);
  }

  function validateUint32(value, name) {
    if (typeof value !== 'number') throw new codes.ERR_INVALID_ARG_TYPE(name, 'number', value);
    if (!Number.isInteger(value)) throw new codes.ERR_OUT_OF_RANGE(name, 'an integer', value);
    if (value < 0 || value > 4294967295) throw new codes.ERR_OUT_OF_RANGE(name, '>= 0 && <= 4294967295', value);
  }

  function parseFileMode(value, name) {
    if (typeof value === 'string') {
      if (!/^[0-7]+$/.test(value)) {
        const reason = 'must be a 32-bit unsigned integer or an octal string';
        throw new codes.ERR_INVALID_ARG_VALUE(name, value, reason);
      }
      value = Number.parseInt(value, 8);
    }
    validateUint32(value, name);
    // Coerce -0 to +0.
    return value + 0;
  }

  // ---- the numbers ---------------------------------------------------------------------------------

  // ERR_INVALID_ARG_VALUE.RangeError of node.
  const ArgRangeError = makeNodeErrorWithCode(RangeError, 'ERR_INVALID_ARG_VALUE',
    (name, value) => new codes.ERR_INVALID_ARG_VALUE(name, value).message);

  const valid = (num) => typeof num === 'number' && num <= Number.MAX_SAFE_INTEGER && num >= 0;

  // node's cpuUsage and threadCpuUsage: `now` is [user, system].
  function usageSince(prevValue, now) {
    if (prevValue) {
      if (!valid(prevValue.user)) {
        validateObject(prevValue, 'prevValue');
        validateNumber(prevValue.user, 'prevValue.user');
        throw new ArgRangeError('prevValue.user', prevValue.user);
      }
      if (!valid(prevValue.system)) {
        validateNumber(prevValue.system, 'prevValue.system');
        throw new ArgRangeError('prevValue.system', prevValue.system);
      }
    }
    const { 0: user, 1: system } = now();
    if (prevValue) return { user: user - prevValue.user, system: system - prevValue.system };
    return { user, system };
  }

  function rss() {
    return checked(n.rss(), 'uv_resident_set_memory');
  }

  // heapTotal is what the heap has from the system. ep9 does not count the live bytes between two
  // collections, so heapUsed is the same number. The bytes of array buffers are all of `external`.
  function memoryUsage() {
    const { 0: heap, 1: external } = n.heap();
    return { rss: rss(), heapTotal: heap, heapUsed: heap, external, arrayBuffers: external };
  }

  function resourceUsage() {
    const v = checked(n.usage(), 'uv_getrusage');
    return {
      userCPUTime: v[0],
      systemCPUTime: v[1],
      maxRSS: v[2],
      sharedMemorySize: v[3],
      unsharedDataSize: v[4],
      unsharedStackSize: v[5],
      minorPageFault: v[6],
      majorPageFault: v[7],
      swappedOut: v[8],
      fsRead: v[9],
      fsWrite: v[10],
      ipcSent: v[11],
      ipcReceived: v[12],
      signalsCount: v[13],
      voluntaryContextSwitches: v[14],
      involuntaryContextSwitches: v[15],
    };
  }

  // ---- what keeps the process alive ----------------------------------------------------------------

  const streamsInUse = () => (n.hasStreams() ? n.load('ep9:stdio').active() : []);

  function getActiveResourcesInfo() {
    const names = streamsInUse().map((h) => `${h.constructor.name === 'TTY' ? 'TTY' : 'Pipe'}Wrap`);
    const { 0: timers, 1: immediates } = n.alive();
    for (let i = 0; i < timers; i++) names.push('Timeout');
    for (let i = 0; i < immediates; i++) names.push('Immediate');
    return names;
  }

  function _getActiveHandles() {
    return n.hasStreams() ? streamsInUse().map(n.load('ep9:stdio').owner) : [];
  }

  // ---- users and groups ----------------------------------------------------------------------------

  const ERR_UNKNOWN_CREDENTIAL = makeNodeErrorWithCode(Error, 'ERR_UNKNOWN_CREDENTIAL',
    (type, id) => `${type} identifier does not exist: ${id}`);

  function validateId(id, name) {
    if (typeof id === 'number') validateUint32(id, name);
    else if (typeof id !== 'string') throw new codes.ERR_INVALID_ARG_TYPE(name, ['number', 'string'], id);
  }

  function credential(result, syscall) {
    if (result < 0) throw uv.credentialError(result, syscall);
    return result;
  }

  // `which`: 0 to 3 for uid, euid, gid, egid.
  function setId(which, id) {
    validateId(id, 'id');
    if (typeof id === 'number') id >>>= 0;
    const syscall = ['setuid', 'seteuid', 'setgid', 'setegid'][which];
    if (credential(n.setId(which, id), syscall) === 1) throw new ERR_UNKNOWN_CREDENTIAL(which < 2 ? 'User' : 'Group', id);
  }

  function getgroups() {
    return credential(n.groups(), 'getgroups');
  }

  function setgroups(groups) {
    validateArray(groups, 'groups');
    for (let i = 0; i < groups.length; i++) validateId(groups[i], `groups[${i}]`);
    const result = credential(n.setGroups(groups), 'setgroups');
    if (result > 0) throw new ERR_UNKNOWN_CREDENTIAL('Group', groups[result - 1]);
  }

  function initgroups(user, extraGroup) {
    validateId(user, 'user');
    validateId(extraGroup, 'extraGroup');
    const result = credential(n.initGroups(user, extraGroup), 'initgroups');
    if (result === 1) throw new ERR_UNKNOWN_CREDENTIAL('User', user);
    if (result === 2) throw new ERR_UNKNOWN_CREDENTIAL('Group', extraGroup);
  }

  // ---- warnings ------------------------------------------------------------------------------------

  // node's warning path (lib/internal/process/warning.js). Not here: --no-warnings, --disable-warning,
  // --redirect-warnings and the warning's stack frames (node captures them at emitWarning).
  let traceWarningHelperShown = false;
  function onWarning(warning) {
    if (!(warning instanceof Error)) return;
    const isDeprecation = warning.name === 'DeprecationWarning';
    if (isDeprecation && process.noDeprecation) return;
    const trace = process.traceProcessWarnings || (isDeprecation && process.traceDeprecation);
    let msg = `(${process.release.name}:${process.pid}) `;
    if (warning.code) msg += `[${warning.code}] `;
    if (trace && warning.stack) {
      msg += `${warning.stack}`;
    } else {
      msg += typeof warning.toString === 'function' ? `${warning.toString()}` : Error.prototype.toString.call(warning);
    }
    if (typeof warning.detail === 'string') msg += `\n${warning.detail}`;
    if (!trace && !traceWarningHelperShown) {
      const flag = isDeprecation ? '--trace-deprecation' : '--trace-warnings';
      let argv0 = String(process.argv0 || 'node');
      argv0 = argv0.slice(argv0.lastIndexOf('/') + 1);
      if (argv0.endsWith('.exe')) argv0 = argv0.slice(0, -4);
      msg += `\n(Use \`${argv0} ${flag} ...\` to show where the warning was created)`;
      traceWarningHelperShown = true;
    }
    n.writeErr(`${msg}\n`);
  }

  function emitWarning(warning, type, code, ctor) {
    if (process.noDeprecation && type === 'DeprecationWarning') return;
    let detail;
    if (type !== null && typeof type === 'object' && !Array.isArray(type)) {
      ctor = type.ctor;
      code = type.code;
      if (typeof type.detail === 'string') detail = type.detail;
      type = type.type || 'Warning';
    } else if (typeof type === 'function') {
      ctor = type;
      code = undefined;
      type = 'Warning';
    }
    if (type !== undefined) validateString(type, 'type');
    if (typeof code === 'function') {
      ctor = code;
      code = undefined;
    } else if (code !== undefined) {
      validateString(code, 'code');
    }
    if (typeof warning === 'string') {
      warning = new Error(warning);
      warning.name = String(type || 'Warning');
      if (code !== undefined) warning.code = code;
      if (detail !== undefined) warning.detail = detail;
    } else if (!(warning instanceof Error)) {
      throw new codes.ERR_INVALID_ARG_TYPE('warning', ['Error', 'string'], warning);
    }
    if (warning.name === 'DeprecationWarning') {
      if (process.noDeprecation) return;
      if (process.throwDeprecation) {
        // node: the throw waits, so the warnings before it are written first.
        return process.nextTick(() => {
          throw warning;
        });
      }
    }
    process.nextTick(() => process.emit('warning', warning));
  }

  // ---- the errors of process.kill, process.hrtime and of a rejection -------------------------------

  // node's process.kill (lib/internal/process/per_thread.js).
  let signals;
  function kill(pid, sig) {
    // eslint-disable-next-line eqeqeq
    if (pid != (pid | 0)) throw new codes.ERR_INVALID_ARG_TYPE('pid', 'number', pid);
    let err;
    if (sig === (sig | 0)) {
      err = process._kill(pid, sig);
    } else {
      sig ||= 'SIGTERM';
      const number = (signals ??= n.signals())[sig];
      if (!number) throw new uv.ERR_UNKNOWN_SIGNAL(sig);
      err = process._kill(pid, number);
    }
    if (err) throw new ErrnoException(err, 'kill');
    return true;
  }

  function badTime(time) {
    if (!Array.isArray(time)) throw new codes.ERR_INVALID_ARG_TYPE('time', 'Array', time);
    throw new codes.ERR_OUT_OF_RANGE('time', 2, time.length);
  }

  const functionText = Function.prototype.toString;
  const objectText = Object.prototype.toString;

  // The value of the data property `key` of `o` or of its prototypes; an accessor does not run.
  function dataOf(o, key) {
    for (; o !== null; o = Reflect.getPrototypeOf(o)) {
      const d = Reflect.getOwnPropertyDescriptor(o, key);
      if (d !== undefined) return d.value;
    }
    return undefined;
  }

  // V8's text of a value in a message: it calls no toString of the program.
  function plainText(v) {
    if (typeof v === 'function') return functionText.call(v);
    if (typeof v !== 'object' || v === null) return String(v);
    if (dataOf(v, 'toString') === objectText) {
      const c = dataOf(v, 'constructor');
      const name = typeof c === 'function' ? dataOf(c, 'name') : '';
      if (typeof name === 'string' && name !== '') return `#<${name}>`;
    }
    return objectText.call(v);
  }

  // node's error for a rejection whose reason has no stack of its own.
  class UnhandledPromiseRejection extends Error {
    code = 'ERR_UNHANDLED_REJECTION';
    constructor(reason) {
      super(
        'This error originated either by throwing inside of an async function without a catch ' +
          'block, or by rejecting a promise which was not handled with .catch(). The promise ' +
          `rejected with the reason "${plainText(reason)}".`,
      );
      this.name = 'UnhandledPromiseRejection';
    }
  }

  // ---- one function each ---------------------------------------------------------------------------

  // The new capture function of the uncaught errors.
  function captureCallback(fn, old) {
    if (fn === null) return null;
    if (typeof fn !== 'function') throw new codes.ERR_INVALID_ARG_TYPE('fn', ['Function', 'null'], fn);
    if (old !== null) {
      const E = makeNodeErrorWithCode(Error, 'ERR_UNCAUGHT_EXCEPTION_CAPTURE_ALREADY_SET', () =>
        '`process.setupUncaughtExceptionCapture()` was called while a capture callback was already active');
      throw new E();
    }
    return fn;
  }

  function setSourceMapsEnabled(val) {
    validateBoolean(val, 'enabled');
    if (val) throw notBuilt('process.setSourceMapsEnabled(true)');
  }

  // ---- process.release, process.config -------------------------------------------

  const base = `https://nodejs.org/download/release/${process.version}`;
  const release = {
    name: 'node',
    lts: 'Krypton',
    sourceUrl: `${base}/node-${process.version}.tar.gz`,
    headersUrl: `${base}/node-${process.version}-headers.tar.gz`,
  };
  if (isWindows) release.libUrl = `${base}/win-${process.arch}/node.lib`;

  function freezeAll(o) {
    if (typeof o === 'object' && o !== null) {
      for (const key of Object.keys(o)) freezeAll(o[key]);
      Object.freeze(o);
    }
    return o;
  }

  // The values of node's own build for this system, but not the list of its source files: a program that
  // builds or loads something for node asks here.
  function config() {
    const { target_defaults, variables, changes } = JSON.parse(n.nodeConfig());
    const own = changes[`${process.platform}-${process.arch}`] ?? {};
    for (const key of Object.keys(own)) {
      if (own[key] === null) delete variables[key];
      else variables[key] = own[key];
    }
    return freezeAll({ target_defaults, variables });
  }

  // ep9 reads no NODE_OPTIONS, so the set is empty. Its functions do not change it, as in node.
  function allowedFlags() {
    class NodeEnvironmentFlagsSet extends Set {
      add() {
        return this;
      }
      delete() {
        return false;
      }
      clear() {}
    }
    Object.freeze(NodeEnvironmentFlagsSet.prototype.constructor);
    Object.freeze(NodeEnvironmentFlagsSet.prototype);
    return Object.freeze(new NodeEnvironmentFlagsSet());
  }

  // ---- process.finalization ------------------------------------------------------------------------

  // (a modified version of the on-exit-leak-free module on npm, as in node)
  function createFinalization() {
    let registry = null;
    const refs = { __proto__: null, exit: new Set(), beforeExit: new Set() };
    const functions = {
      __proto__: null,
      exit: () => callRefsToFree('exit'),
      beforeExit: () => callRefsToFree('beforeExit'),
    };

    function warn(name) {
      process.emitWarning(`${name} is an experimental feature and might change at any time`, 'ExperimentalWarning');
    }

    function install(event) {
      if (refs[event].size > 0) return;
      process.on(event, functions[event]);
    }

    function uninstall(event) {
      if (refs[event].size > 0) return;
      process.removeListener(event, functions[event]);
      if (refs.exit.size === 0 && refs.beforeExit.size === 0) registry = null;
    }

    function callRefsToFree(event) {
      for (const ref of refs[event]) {
        const obj = ref.deref();
        const fn = ref.fn;
        if (obj !== undefined) fn(obj, event);
      }
      refs[event].clear();
    }

    function clear(ref) {
      for (const event of ['exit', 'beforeExit']) {
        if (refs[event].delete(ref)) uninstall(event);
      }
    }

    function add(event, obj, fn) {
      if ((typeof obj !== 'object' && typeof obj !== 'function') || obj === null) {
        throw new codes.ERR_INVALID_ARG_TYPE('obj', 'Object', obj);
      }
      install(event);
      const ref = new WeakRef(obj);
      ref.fn = fn;
      registry ||= new FinalizationRegistry(clear);
      registry.register(obj, ref);
      refs[event].add(ref);
    }

    return {
      register(obj, fn) {
        warn('process.finalization.register');
        add('exit', obj, fn);
      },
      registerBeforeExit(obj, fn) {
        warn('process.finalization.registerBeforeExit');
        add('beforeExit', obj, fn);
      },
      unregister(obj) {
        warn('process.finalization.unregister');
        if (!registry) return;
        registry.unregister(obj);
        for (const event of ['exit', 'beforeExit']) {
          for (const ref of refs[event]) {
            const o = ref.deref();
            if (!o || o === obj) refs[event].delete(ref);
          }
          uninstall(event);
        }
      },
    };
  }

  // ---- process.report ------------------------------------------------------------------------------

  const settings = {
    directory: '',
    filename: '',
    compact: false,
    excludeNetwork: false,
    signal: 'SIGUSR2',
    reportOnFatalError: false,
    reportOnSignal: false,
    reportOnUncaughtException: false,
    excludeEnv: false,
  };
  let count = 0;

  function synthetic() {
    const E = makeNodeErrorWithCode(Error, 'ERR_SYNTHETIC', () => 'JavaScript Callstack');
    const e = new E();
    // (without the frames of this function and of the class)
    errors.captureStackTrace(e, synthetic);
    return e;
  }

  function javascriptStack(err) {
    const lines = typeof err?.stack === 'string' ? err.stack.split('\n') : [];
    if (lines.length === 0) return { message: 'No stack.', stack: ['Unavailable.'], errorProperties: {} };
    const errorProperties = {};
    for (const key of Object.keys(err)) errorProperties[key] = String(err[key]);
    return { message: lines[0], stack: lines.slice(1).map((l) => l.trim()), errorProperties };
  }

  const two = (v) => String(v).padStart(2, '0');

  // The report of node, version 5. The parts that show the inside of V8 (heap spaces, handles) and the
  // native stack have the numbers that ep9 knows, or nothing.
  function makeReport(event, trigger, filename, err) {
    const os = n.load('node:os');
    const now = new Date();
    const { 0: glibc, 1: sharedObjects, 2: limits } = n.reportFacts();
    const { 0: total, 1: free, 2: available, 3: constrained } = n.memory();
    const { 0: heap, 1: external } = n.heap();
    const usage = resourceUsage();
    const seconds = process.uptime();
    const cpu = (user, system) => ({
      userCpuSeconds: user / 1e6,
      kernelCpuSeconds: system / 1e6,
      cpuConsumptionPercent: ((user + system) / 1e4) / seconds,
      userCpuConsumptionPercent: (user / 1e4) / seconds,
      kernelCpuConsumptionPercent: (system / 1e4) / seconds,
    });
    const report = {
      header: {
        reportVersion: 5,
        event,
        trigger,
        filename,
        dumpEventTime: isWindows ? now.toISOString().replace(/\.\d+Z$/, 'Z') :
          `${now.getFullYear()}-${two(now.getMonth() + 1)}-${two(now.getDate())}T` +
          `${two(now.getHours())}:${two(now.getMinutes())}:${two(now.getSeconds())}Z`,
        dumpEventTimeStamp: String(now.getTime()),
        processId: process.pid,
        threadId: 0,
        cwd: process.cwd(),
        commandLine: [process.execPath, ...process.execArgv, ...process.argv.slice(1)],
        nodejsVersion: process.version,
        ...(glibc === undefined ? {} : { glibcVersionRuntime: glibc }),
        wordSize: 64,
        arch: process.arch,
        platform: process.platform,
        componentVersions: { ...process.versions },
        release: { ...process.release },
        osName: os.type(),
        osRelease: os.release(),
        osVersion: os.version(),
        osMachine: os.machine(),
        cpus: os.cpus().map(({ model, speed, times }) => ({ model, speed, ...times })),
        ...(settings.excludeNetwork ? {} : { networkInterfaces: networkInterfaces(os) }),
        host: os.hostname(),
      },
      javascriptStack: javascriptStack(err),
      javascriptHeap: {
        totalMemory: heap,
        totalCommittedMemory: heap,
        usedMemory: heap,
        externalMemory: external,
        heapSpaces: {},
      },
      nativeStack: [],
      resourceUsage: {
        free_memory: free,
        total_memory: total,
        rss: rss(),
        ...(constrained === 0 ? {} : { constrained_memory: constrained }),
        available_memory: available,
        ...cpu(usage.userCPUTime, usage.systemCPUTime),
        maxRss: usage.maxRSS * 1024,
        pageFaults: { IORequired: usage.majorPageFault, IONotRequired: usage.minorPageFault },
        fsActivity: { reads: usage.fsRead, writes: usage.fsWrite },
      },
      uvthreadResourceUsage: cpu(...checked(n.threadTime(), 'uv_getrusage_thread')),
      libuv: [],
      workers: [],
    };
    if (!settings.excludeEnv) report.environmentVariables = { ...process.env };
    if (!isWindows) {
      report.userLimits = {};
      for (let i = 0; i < limits.length; i += 3) {
        report.userLimits[limits[i]] = { soft: limits[i + 1] ?? 'unlimited', hard: limits[i + 2] ?? 'unlimited' };
      }
    }
    report.sharedObjects = sharedObjects;
    return report;
  }

  function networkInterfaces(os) {
    const all = [];
    const table = os.networkInterfaces();
    for (const name of Object.keys(table)) {
      for (const { internal, mac, address, netmask, family, scopeid } of table[name]) {
        all.push({ name, internal, mac, address, netmask, family, ...(scopeid === undefined ? {} : { scopeid }) });
      }
    }
    return all;
  }

  // node: report.YYYYMMDD.HHMMSS.PID.TID.SEQ.json
  function reportName() {
    const d = new Date();
    const day = `${d.getFullYear()}${two(d.getMonth() + 1)}${two(d.getDate())}`;
    const time = `${two(d.getHours())}${two(d.getMinutes())}${two(d.getSeconds())}`;
    return `report.${day}.${time}.${process.pid}.0.${String(++count).padStart(3, '0')}.json`;
  }

  function write(event, trigger, file, err) {
    const name = file || settings.filename || reportName();
    const text = JSON.stringify(makeReport(event, trigger, name, err), null, settings.compact ? 0 : 2);
    if (name === 'stdout' || name === 'stderr') {
      n.writeFile(name === 'stdout' ? 1 : 2, `${text}\n`);
      return name;
    }
    const path = settings.directory === '' ? name : `${settings.directory}${isWindows ? '\\' : '/'}${name}`;
    n.rawDebug(`\nWriting Node.js report to file: ${name}`);
    try {
      n.load('node:fs').writeFileSync(path, `${text}\n`);
    } catch (e) {
      n.rawDebug(`\nFailed to open Node.js report file: ${name}${settings.directory === '' ? '' :
        ` directory: ${settings.directory}`} (errno: ${-e.errno})`);
      return '';
    }
    n.rawDebug('Node.js report completed');
    return name;
  }

  function signalHandler(sig) {
    write(sig, 'Signal', undefined, undefined);
  }

  function watchSignal() {
    process.removeListener(settings.signal, signalHandler);
    if (settings.reportOnSignal) process.on(settings.signal, signalHandler);
  }

  const report = {
    writeReport(file, err) {
      if (typeof file === 'object' && file !== null) {
        err = file;
        file = undefined;
      } else if (file !== undefined) {
        validateString(file, 'file');
      }
      if (err === undefined) err = synthetic();
      else validateObject(err, 'err');
      return write('JavaScript API', 'API', file, err);
    },
    getReport(err) {
      if (err === undefined) err = synthetic();
      else validateObject(err, 'err');
      return JSON.parse(JSON.stringify(makeReport('JavaScript API', 'GetReport', null, err)));
    },
  };
  // A setting: `check` throws for a bad value.
  function setting(name, check) {
    Object.defineProperty(report, name, {
      __proto__: null,
      enumerable: true,
      configurable: true,
      get: () => settings[name],
      set: check,
    });
  }
  for (const name of ['directory', 'filename']) {
    setting(name, (value) => {
      validateString(value, name);
      settings[name] = value;
    });
  }
  for (const name of ['compact', 'excludeNetwork']) {
    setting(name, (value) => {
      validateBoolean(value, name);
      settings[name] = value;
    });
  }
  setting('signal', (sig) => {
    validateString(sig, 'signal');
    const signals = n.signals();
    if (signals[sig] === undefined) {
      const capitals = signals[sig.toUpperCase()] !== undefined ? ' (signals must use all capital letters)' : '';
      throw new uv.ERR_UNKNOWN_SIGNAL(`${sig}${capitals}`);
    }
    process.removeListener(settings.signal, signalHandler);
    settings.signal = sig;
    watchSignal();
  });
  // (these two need a report from the end of the process: not built)
  function notYet(name) {
    setting(name, (trigger) => {
      validateBoolean(trigger, 'trigger');
      if (trigger) throw notBuilt(`process.report.${name} = true`);
      settings[name] = trigger;
    });
  }
  notYet('reportOnFatalError');
  setting('reportOnSignal', (trigger) => {
    validateBoolean(trigger, 'trigger');
    settings.reportOnSignal = trigger;
    watchSignal();
  });
  notYet('reportOnUncaughtException');
  setting('excludeEnv', (value) => {
    validateBoolean(value, 'excludeEnv');
    settings.excludeEnv = value;
  });

  // ---- small ones ----------------------------------------------------------------------------------

  // (M: node 24.22.1 throws ERR_OUT_OF_RANGE for process.exitCode = 2 ** 53)
  function exitCodeOf(code) {
    let v = code;
    if (typeof code === 'string' && code !== '' && Number.isInteger(+code)) v = +code;
    if (typeof v !== 'number') throw new codes.ERR_INVALID_ARG_TYPE('code', 'number', code);
    if (!Number.isInteger(v)) throw new codes.ERR_OUT_OF_RANGE('code', 'an integer', v);
    if (!Number.isSafeInteger(v)) {
      throw new codes.ERR_OUT_OF_RANGE('code', '>= -9007199254740991 && <= 9007199254740991', v);
    }
    return v;
  }

  function chdir(directory) {
    validateString(directory, 'directory');
    const from = process.cwd();
    const errno = n.chdir(directory);
    if (errno !== 0) throw new UVException({ errno, syscall: 'chdir', path: from, dest: directory });
  }

  function callRef(o, name) {
    if (o == null) return;
    const fn = o[Symbol.for(`nodejs.${name}`)] || o[name];
    if (typeof fn === 'function') fn.call(o);
  }

  // A descriptor that process.env does not take.
  function badEnv(d) {
    const e = new TypeError(!('value' in d) && ('get' in d || 'set' in d) ?
      "'process.env' does not accept an accessor(getter/setter) descriptor" :
      "'process.env' only accepts a configurable, writable, and enumerable data descriptor");
    e.code = 'ERR_INVALID_OBJECT_DEFINE_PROPERTY';
    throw e;
  }

  // console.clear() for the stream `s`
  function clear(s) {
    if (!s.isTTY || process.env.TERM === 'dumb') return;
    const { cursorTo, clearScreenDown } = n.load('node:readline');
    cursorTo(s, 0, 0);
    clearScreenDown(s);
  }

  return {
    UnhandledPromiseRejection,
    allowedFlags,
    availableMemory: () => n.memory()[2],
    badEnv,
    badTime,
    binding: (name) => {
      throw notBuilt(`process.binding(${String(name)})`);
    },
    captureCallback,
    chdir,
    clear,
    config,
    constrainedMemory: () => n.memory()[3],
    cpuUsage: (prevValue) => usageSince(prevValue, () => checked(n.usage(), 'uv_getrusage')),
    createFinalization,
    dlopen: () => {
      throw notBuilt('process.dlopen (native addons)');
    },
    emitWarning,
    execve: () => {
      throw notBuilt('process.execve');
    },
    exitCodeOf,
    getActiveResourcesInfo,
    _getActiveHandles,
    _getActiveRequests: () => [],
    getuid: () => n.ids()[0],
    geteuid: () => n.ids()[1],
    getgid: () => n.ids()[2],
    getegid: () => n.ids()[3],
    getgroups,
    initgroups,
    kill,
    memoryUsage,
    onWarning,
    openStdin: () => {
      process.stdin.resume();
      return process.stdin;
    },
    rawDebug: (args) => n.rawDebug(n.load('node:util').format(...args)),
    ref: (o) => callRef(o, 'ref'),
    release,
    report,
    resourceUsage,
    rss,
    setuid: (id) => setId(0, id),
    seteuid: (id) => setId(1, id),
    setgid: (id) => setId(2, id),
    setegid: (id) => setId(3, id),
    setSourceMapsEnabled,
    setgroups,
    threadCpuUsage: (prevValue) => usageSince(prevValue, () => checked(n.threadTime(), 'uv_getrusage_thread')),
    umask: (mask) => n.umask(mask === undefined ? undefined : parseFileMode(mask, 'mask')),
    unref: (o) => callRef(o, 'unref'),
  };
})
