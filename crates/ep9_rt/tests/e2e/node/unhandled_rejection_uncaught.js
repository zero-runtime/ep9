// node: 24.22.1
// With no 'unhandledRejection' listener the rejection is an uncaught error with the origin
// 'unhandledRejection'. A reason that has no own stack comes in an error of its own.
process.on('exit', (c) => print('exit', c, process.exitCode));
process.on('uncaughtExceptionMonitor', (e, origin) => print('monitor', e.name, origin));
process.on('uncaughtException', (e, origin) => {
  print('listener', origin, String(e));
  print(e.code, Object.keys(e).join(), e instanceof Error, e.constructor.name);
});
class Thing { toString() { print('never'); return 'x'; } }
for (const reason of [5, 'text', undefined, null, 10n, true, -0, Symbol('s'), {}, new Thing(), [1, 2], Object.create(null), () => 1, function f(a) {}, new Date(NaN), /a/g, new Map(), Promise.resolve(1), { stack: 'own' }, new TypeError('an error'), Object.assign(new Error('m'), { code: 'E1' })]) Promise.reject(reason);
print('end of the body');
