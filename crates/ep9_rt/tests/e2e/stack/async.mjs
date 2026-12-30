// stress-every: 1000
// The async lines of `stack` (V8's `--async-stack-traces`): the functions that wait for the running one, with
// nothing between them but `await`, a promise that an async function returned, or Promise.all, allSettled, any.
const show = (label, stack) => {
  const lines = String(stack).split('\n').slice(1).map((l) => l.trim());
  const mine = lines.filter((l) => !l.includes('node:'));
  print(`${label}: ${mine.join(' | ').replace(/file:\/\/\/[^ )]*\//g, 'file:').replace(/(?:[A-Z]:\\|\/)[^ )]*[\\/]/g, '')}`);
};
const S = () => new Error().stack.replace(/\n    at S .*/, '');
async function thrower() {
  await null;
  return S();
}
async function middle() {
  return await thrower();
}
async function noAwait() {
  return thrower();
}
show('plain', S());
show('chain', await middle());
show('return with no await', await noAwait());
show('a timer', await (async function timer() {
  await new Promise((r) => setTimeout(r, 1));
  return S();
})());
show('all', (await Promise.all([1, thrower()]))[1]);
show('allSettled', (await Promise.allSettled([1, thrower()]))[1].value);
show('any', await Promise.any([thrower()]));
show('race', await Promise.race([thrower()]));
show('all in a function', await (async function two() {
  return (await Promise.all([thrower(), thrower()]))[1];
})());
show('then', await Promise.resolve().then(() => S()));
show('then with a name', await Promise.resolve().then(function cb() {
  return S();
}));
show('then in a function', await (async function viaThen() {
  return await Promise.resolve().then(() => S());
})());
show('a chain of then', await Promise.resolve().then(() => 1).then(() => S()).then((x) => x));
show('finally', await (async () => {
  let s;
  await Promise.resolve().finally(() => {
    s = S();
  });
  return s;
})());
class C {
  async m() {
    await null;
    return S();
  }
  static async s() {
    await null;
    return S();
  }
  async o() {
    return await this.m();
  }
}
show('method', await new C().o());
show('static method', await C.s());
const arrow = async () => {
  await null;
  return S();
};
show('arrow', await arrow());
show('no name', await (async () => {
  await null;
  return S();
})());
show('method of an object', await { async m() {
  await null;
  return S();
} }.m());
async function* ag() {
  await null;
  yield S();
}
show('async generator', (await ag().next()).value);
for await (const s of ag()) show('for await', s);
async function* ag2() {
  for await (const s of ag()) yield s;
}
for await (const s of ag2()) show('for await in an async generator', s);
async function* ag3() {
  yield* ag();
}
for await (const s of ag3()) show('yield* in an async generator', s);
show('before the first await', await (async function sync() {
  return S();
})());
async function deep(n) {
  if (n === 0) return await thrower();
  return await deep(n - 1);
}
show('more than the limit', await deep(12));
show('sync call after an await', await (async function outer() {
  await null;
  return (function inner() {
    return S();
  })();
})());
show('two reactions', await (async function two() {
  const p = thrower();
  p.then(() => {});
  return await p;
})());
show('throw', await (async function catcher() {
  try {
    await (async function thrower() {
      await null;
      throw new Error();
    })();
  } catch (e) {
    return e.stack;
  }
})());
show('new Promise', await new Promise(async (r) => {
  await null;
  r(S());
}));
show('queueMicrotask', await new Promise((r) => {
  queueMicrotask(function task() {
    r(S());
  });
}));
show('a thenable', await { then(r) {
  r(S());
} });
// A promise that waits for another one through its own functions, or through `then`.
const later = (f) => f(thrower());
show('new Promise that hands on', await later((p) => new Promise((resolve, reject) => p.then(resolve, reject))));
show('new Promise that resolves with one', await later((p) => new Promise((resolve) => resolve(p))));
show('withResolvers', await later((p) => {
  const { promise, resolve, reject } = Promise.withResolvers();
  p.then(resolve, reject);
  return promise;
}));
show('a thenable that hands on', await later((p) => ({ then: (resolve, reject) => p.then(resolve, reject) })));
show('two functions that hand on', await later(async (p) => new Promise((r, j) => new Promise((r2, j2) => p.then(r2, j2)).then(r, j))));
show('a `then` that is read', await (async function outer() {
  let stack;
  await (async function inner() {
    await null;
    return { get then() { stack = S(); } };
  })();
  return stack;
})());
// The error of a file is made by the system; its lines are the functions that wait for it.
const files = await import('node:fs/promises');
const first = await files.open(new URL(import.meta.url));
const calls = {
  readFile: () => files.readFile('/no/such/file'),
  stat: () => files.stat('/no/such/file'),
  access: () => files.access('/no/such/file'),
  rename: () => files.rename('/no/such/file', '/no/such/other'),
  write: () => first.write('x'),
};
for (const [name, call] of Object.entries(calls)) {
  show(`fs.promises ${name}`, await (async function reader() {
    try {
      await call();
    } catch (e) {
      return e.stack;
    }
  })());
}
await first.close();
show('import() of a module', (await import('./files/made.mjs')).default);
try {
  await import('./files/throws.mjs');
} catch (e) {
  show('import() of a module that throws', e.stack);
}
// (a CommonJS file under import: no line of another file is there)
show('import() of a CommonJS file', (await import('./files/thrower.cjs')).default.split('\n').slice(0, 2).join('\n'));
