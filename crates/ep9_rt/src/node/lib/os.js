// `node:os` (a port of node's lib/os.js, v24.22.1; MIT, see THIRD-PARTY-LICENSE).
//
// The completion value is a function n -> the exports. The host functions in `n` (node/sys.rs) ask the
// system; a negative number is the errno of a call that failed. `process` (for its env) and the errors load
// at their first use.
(function (n) {
  'use strict';

  const errorsOf = () => n.load('ep9:uv');
  const processOf = () => n.load('node:process');
  const envOf = () => processOf().env;
  const isWindows = n.platform === 'win32';

  function fail(errno, syscall) {
    const uv = errorsOf();
    throw new uv.ERR_SYSTEM_ERROR(uv.context(errno, syscall));
  }

  // The value of a host function, or its error.
  function checked(value, syscall) {
    if (typeof value === 'number' && value < 0) fail(value, syscall);
    return value;
  }

  // node asks for these 4 texts once, when the module is loaded.
  const { 0: type, 1: version, 2: release, 3: machine } = checked(n.uname(), 'uv_os_uname');
  const getOSRelease = () => release;
  const getOSType = () => type;
  const getOSVersion = () => version;
  const getMachine = () => machine;

  function env(name) {
    const v = envOf()[name];
    return v === undefined || v === '' ? undefined : v;
  }

  // (libuv: the variable, also an empty one on Linux and macOS; else the user database)
  const homedir = function wrappedFn() {
    const dir = envOf()[isWindows ? 'USERPROFILE' : 'HOME'];
    if (dir !== undefined && !(isWindows && dir.length < 3)) return dir;
    if (dir !== undefined) fail(-4058, 'uv_os_homedir');
    return checked(n.user(false), 'uv_os_homedir')[3];
  };
  const hostname = function wrappedFn() {
    return checked(n.hostname(), 'uv_os_gethostname');
  };
  const uptime = function wrappedFn() {
    return checked(n.uptime(), 'uv_uptime');
  };
  const { availableParallelism, freemem, totalmem } = {
    availableParallelism: () => n.parallelism(),
    freemem: () => n.memory()[1],
    totalmem: () => n.memory()[0],
  };
  // (native functions in node, with an empty name)
  for (const f of [availableParallelism, freemem, totalmem]) {
    Object.defineProperty(f, 'name', { __proto__: null, value: '', configurable: true });
  }

  function loadavg() {
    return n.loadavg();
  }

  function cpus() {
    const data = n.cpus();
    const result = [];
    let i = 0;
    while (i < data.length) {
      result.push({
        model: data[i++],
        speed: data[i++],
        times: {
          user: data[i++],
          nice: data[i++],
          sys: data[i++],
          idle: data[i++],
          irq: data[i++],
        },
      });
    }
    return result;
  }

  function arch() {
    return processOf().arch;
  }

  function platform() {
    return processOf().platform;
  }

  // node's rule: Windows: TEMP, TMP, else SystemRoot (or windir) + \temp; one trailing \ is dropped, but
  // not after a drive (C:\). Elsewhere TMPDIR, TMP or TEMP, else /tmp; one trailing / is dropped.
  function tmpdir() {
    if (isWindows) {
      const vars = envOf();
      const path = vars.TEMP || vars.TMP || `${vars.SystemRoot || vars.windir}\\temp`;
      if (path.length > 1 && path[path.length - 1] === '\\' && path[path.length - 2] !== ':') {
        return path.slice(0, -1);
      }
      return path;
    }
    const dir = env('TMPDIR') ?? env('TMP') ?? env('TEMP') ?? '/tmp';
    return dir.length > 1 && dir.endsWith('/') ? dir.slice(0, -1) : dir;
  }

  function endianness() {
    return 'LE';
  }

  function countBinaryOnes(n) {
    let ones = 0;
    for (; n !== 0; n >>>= 1) ones += n & 1;
    return ones;
  }

  // node's getCIDR (lib/internal/util.js): `address/ones`; null for a mask with a one after a zero.
  function getCIDR(address, netmask, family) {
    let ones = 0;
    let split = '.';
    let range = 10;
    let groupLength = 8;
    let hasZeros = false;
    if (family === 'IPv6') {
      split = ':';
      range = 16;
      groupLength = 16;
    }
    for (const part of netmask.split(split)) {
      if (part === '') continue;
      if (hasZeros) {
        if (part !== '0') return null;
        continue;
      }
      const binary = Number.parseInt(part, range);
      const binaryOnes = countBinaryOnes(binary);
      ones += binaryOnes;
      if (binaryOnes !== groupLength) {
        if (binary.toString(2).includes('01')) return null;
        hasZeros = true;
      }
    }
    return `${address}/${ones}`;
  }

  function networkInterfaces() {
    const data = checked(n.interfaces(), 'uv_interface_addresses');
    const result = {};
    for (let i = 0; i < data.length; i += 7) {
      const name = data[i];
      const entry = {
        address: data[i + 1],
        netmask: data[i + 2],
        family: data[i + 3],
        mac: data[i + 4],
        internal: data[i + 5],
        cidr: getCIDR(data[i + 1], data[i + 2], data[i + 3]),
      };
      if (data[i + 6] !== -1) entry.scopeid = data[i + 6];
      if (Object.hasOwn(result, name)) result[name].push(entry);
      else result[name] = [entry];
    }
    return result;
  }

  function setPriority(pid, priority) {
    const { validateInt32 } = errorsOf();
    if (priority === undefined) {
      priority = pid;
      pid = 0;
    }
    validateInt32(pid, 'pid');
    validateInt32(priority, 'priority', -20, 19);
    checked(n.setPriority(pid, priority), 'uv_os_setpriority');
  }

  function getPriority(pid) {
    if (pid === undefined) pid = 0;
    else errorsOf().validateInt32(pid, 'pid');
    return checked(n.getPriority(pid), 'uv_os_getpriority')[0];
  }

  function userInfo(options) {
    if (typeof options !== 'object') options = null;
    const encoding = options?.encoding;
    const text = typeof encoding !== 'string' || encoding === 'utf8' || encoding === 'utf-8';
    const user = checked(n.user(!text), 'uv_os_get_passwd');
    if (!text && encoding.toLowerCase() !== 'buffer') {
      // (an encoding that is not there is utf8)
      const to = user[2].constructor.isEncoding(encoding) ? encoding : 'utf8';
      for (const i of [2, 3, 4]) user[i] = user[i]?.toString(to) ?? null;
    }
    const { 0: uid, 1: gid, 2: username, 3: homedir, 4: shell } = user;
    return { __proto__: null, uid, gid, username, homedir, shell };
  }

  const exports = {
    arch,
    availableParallelism,
    cpus,
    endianness,
    freemem,
    getPriority,
    homedir,
    hostname,
    loadavg,
    networkInterfaces,
    platform,
    release: getOSRelease,
    setPriority,
    tmpdir,
    totalmem,
    type: getOSType,
    userInfo,
    uptime,
    version: getOSVersion,
    machine: getMachine,
  };

  // `${os.type}` is `${os.type()}`.
  for (const f of [arch, availableParallelism, endianness, freemem, homedir, hostname, platform, getOSRelease,
    tmpdir, totalmem, getOSType, uptime, getOSVersion, getMachine]) {
    f[Symbol.toPrimitive] = () => f();
  }

  Object.freeze(n.constants.signals);
  Object.defineProperties(exports, {
    constants: { __proto__: null, configurable: false, enumerable: true, value: n.constants },
    EOL: {
      __proto__: null,
      configurable: true,
      enumerable: true,
      writable: false,
      value: isWindows ? '\r\n' : '\n',
    },
    devNull: {
      __proto__: null,
      configurable: true,
      enumerable: true,
      writable: false,
      value: isWindows ? '\\\\.\\nul' : '/dev/null',
    },
  });
  return exports;
})
