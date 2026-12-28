// stress-every: 17
// node-flag: --expose-gc
// Order of getters/traps/callbacks and edge cases for process, os, and readline.
const os = require('node:os');
const readline = require('node:readline');

const check = (label, fn) => {
  try {
    console.log(label, 'ok', fn());
  } catch (e) {
    console.log(label, e.name, e.code, e.message);
  }
};

// 1. process.exitCode string/float/NaN/Infinity/safe-int coercion
{
  const saved = process.exitCode;
  for (const [label, v] of [
    ['str-int', '42'],
    ['str-space', ' '],
    ['str-neg', '-5'],
    ['str-empty', ''],
    ['str-float', '1.5'],
    ['str-inf', 'Infinity'],
    ['str-nan', 'NaN'],
    ['str-big', String(2 ** 53)],
    ['null', null],
    ['undef', undefined],
    ['max-safe', 2 ** 53 - 1],
  ]) {
    check('ec:' + label, () => {
      process.exitCode = v;
      return process.exitCode;
    });
  }
  process.exitCode = saved;
}

// 2. process.env NUL truncation, '=' keys, and UTF-16 surrogates
{
  const { env } = process;
  env['EP9_EQ=BAD'] = 'no';
  env['EP9_NUL\u0000TAIL'] = 'val\u0000tail';
  env['EP9_U16_\u2603\u0000X'] = 'ok\u2603\u0000drop';
  console.log('env-edge', 'EP9_EQ=BAD' in env, env.EP9_NUL, env['EP9_U16_\u2603']);
  delete env.EP9_NUL;
  delete env['EP9_U16_\u2603'];
}

// 3. process.cpuUsage getter read order & error types
{
  const order = [];
  const prev = {
    get user() { order.push('u'); return 1; },
    get system() { order.push('s'); return 2; },
  };
  const r = process.cpuUsage(prev);
  console.log('cpu-order', order.join(','), typeof r.user, typeof r.system);

  const badOrder = [];
  check('cpu-bad-user', () => process.cpuUsage({
    get user() { badOrder.push('u'); return -1; },
    get system() { badOrder.push('s'); return 1; },
  }));
  console.log('cpu-bad-order', badOrder.join(','));
}

// 4. process.emitWarning option getter order
{
  const order = [];
  const opts = {
    get ctor() { order.push('ctor'); return undefined; },
    get code() { order.push('code'); return 'W_ORD'; },
    get detail() { order.push('detail'); return 'det'; },
    get type() { order.push('type'); return 'MyType'; },
  };
  const onW = () => {};
  process.on('warning', onW);
  process.emitWarning('ord', opts);
  console.log('warn-opt-order', order.join(','));
  process.nextTick(() => process.off('warning', onW));
}

// 5. os.userInfo options handling (function treated as non-object, getter called once)
{
  const u0 = os.userInfo();
  const fnOpt = function () {};
  fnOpt.encoding = 'buffer';
  const uFn = os.userInfo(fnOpt);
  let calls = 0;
  const uGet = os.userInfo({ get encoding() { calls++; return 'hex'; } });
  console.log('userinfo-opts', typeof uFn.username, calls, uGet.username === Buffer.from(u0.username).toString('hex'));
}

// 6. process.kill coercion edge cases (pid and signal)
{
  check('kill-null', () => process.kill(null));
  check('kill-float', () => process.kill(1.5));
  check('kill-sym', () => process.kill(Symbol('p')));
  const orig = process._kill;
  const seen = [];
  process._kill = (p, s) => { seen.push([p, s]); return 0; };
  try {
    for (const [label, sig] of [
      ['0n', 0n],
      ['sym', Symbol('s')],
      ['boxed', new String('SIGTERM')],
      ['obj', { toString() { return 'SIGTERM'; } }],
      ['undef', undefined],
      ['empty', ''],
      ['zero', 0],
      ['nan', NaN],
    ]) {
      try {
        process.kill(123, sig);
        console.log('kill-sig:' + label, 'ok', JSON.stringify(seen.pop()));
      } catch (e) {
        console.log('kill-sig:' + label, e.name, e.code);
      }
    }
  } finally {
    process._kill = orig;
  }
}

// 7. process.umask octal string edge cases
{
  check('umask-empty', () => process.umask(''));
  check('umask-huge-oct', () => process.umask('77777777777777777777'));
  check('umask-neg', () => process.umask('-1'));
  const cur = process.umask();
  console.log('umask-cur', typeof cur, cur >= 0);
}

// 8. readline cursorTo / moveCursor / clearLine errors & BigInt/NaN handling
{
  const out = [];
  const s = { write(c) { out.push(c); return true; } };
  check('rl-x-str', () => readline.cursorTo(s, 'a'));
  check('rl-y-str', () => readline.cursorTo(s, 0, 'b'));
  check('rl-x-nan', () => readline.cursorTo(s, NaN));
  check('rl-y-nan', () => readline.cursorTo(s, 0, NaN));
  check('rl-cb-bad', () => readline.cursorTo(s, 0, 0, 'nope'));
  check('rl-mc-cb-bad', () => readline.moveCursor(s, 0, 0, 123));
  check('rl-cl-cb-bad', () => readline.clearLine(s, 0, 123));
  check('rl-csd-cb-bad', () => readline.clearScreenDown(s, 123));
  check('rl-mc-bigint', () => readline.moveCursor(s, 1n, -1n));
  console.log('rl-out', JSON.stringify(out));
}

// 9. process.finalization register, unregister, invalid unregister token
{
  const events = [];
  const obj = {};
  const obj2 = {};
  process.finalization.register(obj, (o, ev) => events.push(['exit', o === obj, ev]));
  process.finalization.registerBeforeExit(obj2, (o, ev) => events.push(['beforeExit', o === obj2, ev]));
  process.finalization.unregister(obj);
  check('fin-unreg-null', () => process.finalization.unregister(null));
  check('fin-unreg-num', () => process.finalization.unregister(42));
  const badObj = {};
  check('fin-reg-bad-cb', () => process.finalization.register(badObj, 123));
  process.finalization.unregister(badObj);
  check('fin-reg-prim', () => process.finalization.register(123, () => {}));
  process.on('exit', () => {
    console.log('fin-events', JSON.stringify(events));
  });
}

// 10. process.report.getReport skips Symbol/boxed-Symbol/null-proto/throwing error properties
// while preserving valid metadata (matching Node 24.22.1).
{
  const err = new Error('sym-err');
  err.ok1 = 1;
  err.symProp = Symbol('ep9-sym');
  err.boxedSym = Object(Symbol('ep9-boxed'));
  err.nullProto = Object.create(null);
  Object.defineProperty(err, 'throws', { enumerable: true, get() { throw new Error('boom'); } });
  err.ok2 = 'yes';
  process.report.excludeNetwork = true;
  process.report.excludeEnv = true;
  const r = process.report.getReport(err);
  console.log('report-err-props', JSON.stringify(r.javascriptStack.errorProperties));
}
