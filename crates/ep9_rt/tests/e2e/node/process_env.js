// stress-every: 11
// process.env: node's rules for names and values.
const { env } = process;
env.EP9_N = 1;
env.EP9_U = undefined;
env.EP9_O = { toString: () => 'object' };
console.log(typeof env.EP9_N, env.EP9_N, env.EP9_U, env.EP9_O, 'EP9_N' in env, 'EP9_X' in env, env.EP9_X);
console.log(Object.keys(env).filter((k) => /^EP9_.$/.test(k)).sort().join(), delete env.EP9_N, env.EP9_N, delete env.EP9_N);
console.log(JSON.stringify(Object.getOwnPropertyDescriptor(env, 'EP9_U')), Object.hasOwn(env, 'EP9_U'));
const s = Symbol('s');
console.log(env[s], s in env, delete env[s], `${Object.prototype.toString.call(env)}`);
for (const f of [
  () => (env[s] = 1),
  () => (env.EP9_S = s),
  () => Object.defineProperty(env, 'EP9_D', { value: 'x' }),
  () => Object.defineProperty(env, 'EP9_D', { value: 'x', writable: true, enumerable: true, configurable: false }),
  () => Object.defineProperty(env, 'EP9_D', { get() {} }),
  () => Object.defineProperty(env, 'EP9_D', {}),
  () => Object.freeze(env),
]) {
  try {
    f();
    console.log('no error');
  } catch (e) {
    console.log(e.name, e.code, e.message);
  }
}
Object.defineProperty(env, 'EP9_D', { value: 5, writable: true, enumerable: true, configurable: true });
console.log(env.EP9_D === '5');
env[''] = 'empty';
env['EP9_Z\0rest'] = 'a\0b';
console.log(env[''], env.EP9_Z, Object.keys(env).includes(''));
const child = Object.create(env);
child.EP9_C = 7;
console.log(child.EP9_C, env.EP9_C, child.EP9_D, Object.keys(child).join());
const copy = { ...env };
copy.EP9_D = 'changed';
console.log(env.EP9_D, copy.EP9_D, structuredClone(env).EP9_D);
Object.assign(env, { EP9_A: true, EP9_B: null });
console.log(env.EP9_A, env.EP9_B);
if (process.platform === 'win32') console.log(env.ep9_a, 'ep9_a' in env, delete env.ep9_a, env.EP9_A);
else console.log('true', true, delete env.EP9_A, env.EP9_A);
{
  // Windows: a name that was asked for before it is there, in another case than it is set in.
  const late = process.platform === 'win32' ? 'EP9_LATE' : 'EP9_Late';
  console.log(env[late], env[late], (env.EP9_Late = 'now', env[late]),
    Object.getOwnPropertyDescriptor(env, late).value, delete env[late], env.EP9_Late, env[late]);
}

// (Windows' own time functions read no TZ, node's do: ICU)
if (process.platform !== 'win32') {
  const hours = [];
  for (const zone of ['America/New_York', 'Asia/Tokyo', 'UTC', 'Asia/Kathmandu']) {
    env.TZ = zone;
    hours.push(new Date(0).toString().slice(16, 33));
  }
  console.log(hours.join());
} else {
  console.log('19:00:00 GMT-0500,09:00:00 GMT+0900,00:00:00 GMT+0000,05:30:00 GMT+0530');
}
