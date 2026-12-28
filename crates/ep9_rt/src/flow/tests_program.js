// The flows of tests.rs. Each one is written here as an async function too. The test runs this file with the
// functions in Rust (`hostFlows`) and without them; node wrote tests_program.txt. All three are equal.
'use strict';
const host = globalThis.hostFlows;

const first = host?.first ?? async function first(list, f) {
  for await (const x of list) {
    if (await f(x)) return x;
  }
};
const gather = host?.gather ?? async function gather(list) {
  const out = [];
  for (let i = 0; i < list.length; i++) {
    try {
      out.push(`ok ${await list[i]}`);
    } catch (e) {
      out.push(`no ${e}`);
    }
  }
  return out;
};
const walk = host?.walk ?? async function walk(tree, visit) {
  await visit(`${tree.name}>`);
  try {
    for (let i = 0; i < tree.kids.length; i++) await walk(tree.kids[i], visit);
  } finally {
    await visit(`<${tree.name}`);
  }
  return tree.name;
};
const now = host?.now ?? async function now(f) {
  return f();
};
const heads = host?.heads ?? async function heads(lists) {
  let sum = 0;
  for (let i = 0; i < lists.length; i++) {
    for await (const x of lists[i]) {
      sum += x;
      break;
    }
  }
  return sum;
};

const lines = [];
const log = (...a) => lines.push(a.join(' '));
const show = (v) => (Array.isArray(v) ? `[${v}]` : String(v));

// Runs `make()` beside a clock that logs one line for each job, so the lines show in which job each step runs.
async function run(name, make) {
  log(`--- ${name}`);
  let ticks = true;
  const clock = (async () => {
    for (let i = 1; ticks; i++) {
      await 0;
      log(i);
    }
  })();
  let p;
  try {
    p = make();
  } catch (e) {
    log('threw at once', show(e));
    ticks = false;
    return clock;
  }
  log('called', p instanceof Promise, Object.getPrototypeOf(p) === Promise.prototype, Reflect.ownKeys(p).length);
  await p.then((v) => log('gives', show(v)), (e) => log('fails', show(e)));
  ticks = false;
  await clock;
}

// An async iterator that logs what is called. `o` changes a part of it.
function iter(values, o = {}) {
  let i = 0;
  return {
    [Symbol.asyncIterator]() {
      log('open');
      return {
        next(...a) {
          log('next', a.length);
          if (o.next) return o.next(i++);
          return i < values.length ? Promise.resolve({ value: values[i++], done: false }) : { done: true };
        },
        ...('return' in o ? { return: o.return } : { return(...a) { log('return', a.length); return {}; } }),
      };
    },
  };
}
const thenable = (v, name = 'then') => ({ get then() { log(`get ${name}`); return (ok) => { log(`call ${name}`); ok(v); }; } });
const later = (v) => new Promise((ok) => { Promise.resolve().then(() => 0).then(() => ok(v)); });

(async () => {
  // The loop, its end, `return` out of it.
  await run('first: the second', () => first(iter([1, 2, 3]), (x) => { log('f', x); return x === 2; }));
  await run('first: none', () => first(iter([1]), async () => false));
  await run('first: a later promise', () => first(iter([5]), () => later(true)));
  await run('first: a sync iterable', () => first([1, Promise.resolve(2), 3], (x) => x === 2));
  await run('first: a rejection in a sync iterable', () => {
    const it = [1, Promise.reject(new Error('two'))][Symbol.iterator]();
    it.return = () => { log('sync return'); return {}; };
    return first(it, () => false);
  });
  await run('first: no iterable', () => first(7, () => true));
  await run('first: undefined', () => first(undefined, () => true));
  await run('first: an iterator that is no object', () => first({ [Symbol.asyncIterator]: () => 1 }, () => true));
  await run('first: f throws', () => first(iter([1]), () => { throw new Error('f'); }));
  await run('first: f rejects', () => first(iter([1]), async () => { throw new Error('f later'); }));
  // `next`: its throws and its results.
  await run('next throws', () => first(iter([], { next() { throw new Error('next'); } }), () => true));
  await run('next rejects', () => first(iter([], { next: async () => { throw new Error('next later'); } }), () => true));
  await run('next gives a number', () => first(iter([], { next: () => 3 }), () => true));
  await run('next gives a promise of a string', () => first(iter([], { next: async () => 'abc' }), () => true));
  await run('getters of a result', () => first(iter([], {
    next: (i) => ({ get done() { log('get done'); return i ? 'yes' : 0; }, get value() { log('get value'); return i; } }),
  }), () => false));
  await run('a getter of a result throws', () => first(iter([], { next: () => ({ done: false, get value() { throw new Error('value'); } }) }), () => true));
  await run('a thenable result', () => first(iter([], { next: (i) => thenable({ done: i > 0, value: 9 }) }), (x) => x === 9));
  // `return`.
  await run('no return', () => first(iter([1], { return: undefined }), () => true));
  await run('return is null', () => first(iter([1], { return: null }), () => true));
  await run('return is no function', () => first(iter([1], { return: 1 }), () => true));
  await run('return gives a number', () => first(iter([1], { return: () => 5 }), () => true));
  await run('return gives a promise of nothing', () => first(iter([1], { return: async () => {} }), () => true));
  await run('return throws', () => first(iter([1], { return() { throw new Error('return'); } }), () => true));
  await run('return rejects', () => first(iter([1], { return: async () => { throw new Error('return later'); } }), () => true));
  await run('f throws, return throws', () => first(iter([1], { return() { throw new Error('return'); } }), () => { throw new Error('f'); }));
  await run('f throws, return rejects', () => first(iter([1], { return: async () => { throw new Error('return'); } }), () => { throw new Error('f'); }));
  await run('f throws, return gives a number', () => first(iter([1], { return: () => 5 }), () => { throw new Error('f'); }));
  await run('a slow return', () => first(iter([1], { return: () => later({}) }), () => true));
  // `await` in `try`.
  await run('gather: values', () => gather([1, Promise.resolve('two'), later(3), thenable('four')]));
  await run('gather: reasons', () => gather([Promise.reject(1), (async () => { throw 2; })(), { then(ok, no) { no(3); } }, { get then() { throw 4; } }]));
  await run('gather: a constructor that throws', () => {
    const p = Promise.resolve(1);
    Object.defineProperty(p, 'constructor', { get() { log('get constructor'); throw 'constructor'; } });
    return gather([p, p, 2]);
  });
  await run('gather: a subclass', () => {
    class P extends Promise {}
    return gather([P.resolve(1), P.reject(2)]);
  });
  await run('gather: the empty list', () => gather([]));
  await run('gather: a changed then', () => {
    const p = Promise.resolve(1);
    p.then = () => log('never called');
    return gather([p]);
  });
  // Flows in flows, and `finally`.
  const leaf = (name) => ({ name, kids: [] });
  const tree = { name: 'a', kids: [{ name: 'b', kids: [leaf('c')] }, leaf('d')] };
  await run('walk', () => walk(tree, (s) => log(s)));
  await run('walk: a throw', () => walk(tree, (s) => { log(s); if (s === 'c>') throw new Error(s); }));
  await run('walk: a second throw', () => walk(tree, (s) => { log(s); if (s === 'c>' || s === '<b') throw new Error(s); }));
  // `return` of a promise, of a thenable, of an object with a getter `then`.
  await run('now: a value', () => now(() => 1));
  await run('now: a throw', () => now(() => { throw new Error('now'); }));
  await run('now: a promise', () => now(() => Promise.resolve(2)));
  await run('now: a rejected promise', () => now(() => Promise.reject(3)));
  await run('now: a thenable', () => now(() => thenable(4)));
  await run('now: then throws', () => now(() => ({ get then() { throw 5; } })));
  await run('now: then is no function', () => now(() => Object.assign(['x'], { then: 1 })));
  Object.defineProperty(Object.prototype, 'then', { configurable: true, get() { log('Object.prototype.then'); } });
  await run('now: a then of Object.prototype', () => now(() => ['y']));
  delete Object.prototype.then;
  // Closes one after the other, with and without a wait.
  const once = { [Symbol.asyncIterator]: () => ({ next: () => ({ value: 1, done: false }) }) };
  await run('heads', () => heads([[1, 2], once, iter([3]), once]));
  log('heads of many', await heads(Array(3000).fill(once)));
  // The rejection of a flow that nobody handles, handled in time.
  const lost = now(() => { throw new Error('lost'); });
  await 0;
  lost.catch((e) => log('caught', e.message));
  await 0;
})().then(() => console.log(lines.join('\n')), (e) => console.log('the program threw', e.stack));
