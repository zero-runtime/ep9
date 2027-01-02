// node: 24.22.1
// stress-every: 20
// util.debounce, util.throttle and util.aborted: what is called, with which values, what each promise gets, and the
// order of them. (The waits are long or end by a call, so a slow machine gives the same lines.)
const { debounce, throttle, aborted } = require('util');
const sleep = (n) => new Promise((ok) => setTimeout(ok, n));
const turn = () => new Promise((ok) => setImmediate(() => setImmediate(ok)));
const log = (...a) => console.log(...a);
const ev = (p, n) => p.then((v) => log(n, 'ok', v), (e) => log(n, 'no', e?.name, e?.code, e?.message, e?.cause));
const LONG = 1e6;
(async () => {
  {
    const seen = [];
    const d = debounce(function f(a, b) {
      seen.push([a, b, this === d]);
      return a;
    }, LONG);
    ev(d(1), 1);
    ev(d(2), 2);
    log(d.pending instanceof Promise, d.pendingCount);
    ev(d(3, 4), 3);
    d.flush();
    await turn();
    log(seen, d.pending, d.pendingCount, d.length, d.name);
    ev(d(6), 6);
    d.cancel('why');
    ev(d(7), 7);
    d.cancel();
    d.cancel();
    await turn();
    log(seen, d.ref() === d, d.unref() === d, d.hasRef?.());
  }
  {
    const d = debounce(
      (x) => {
        if (x === 1) throw new TypeError('t');
        return Promise.reject(new RangeError('r' + x));
      },
      LONG,
      { leading: true, rejectOnCancel: true },
    );
    ev(d(1), 'l1');
    ev(d(2), 'l2');
    ev(d(3), 'l3');
    d.flush();
    await turn();
    ev(d(4), 'l4');
    d.cancel('c');
    await turn();
  }
  {
    const ac = new AbortController();
    const d = debounce((x) => x, LONG, { signal: ac.signal });
    ev(d(1), 's1');
    ac.abort('bye');
    ev(d(2), 's2');
    await turn();
    try {
      debounce(() => {}, 1, { signal: ac.signal });
    } catch (e) {
      log(e.name, e.cause);
    }
  }
  {
    // (a call inside the function)
    const order = [];
    const d = debounce((x) => {
      order.push('call' + x);
      if (x < 3) ev(d(x + 1), 'n' + x);
      return x;
    }, 5);
    ev(d(1), 'n0');
    while (order.length < 3) await sleep(5);
    await turn();
    log(order);
  }
  for (const strict of [false, true]) {
    const seen = [];
    const t = throttle(
      function (x) {
        seen.push([x, this === t]);
        return x * 2;
      },
      2,
      LONG,
      { strict },
    );
    log(t.hasImmediateCapacity(), t.pending, t.pendingCount, t.activeCount, t.name, t.length);
    for (let i = 0; i < 5; i++) ev(t(i), 't' + i);
    log(seen.length, t.pendingCount, t.hasImmediateCapacity(), t.activeCount);
    await turn();
    t.cancel('over');
    await turn();
    log(seen, t.pendingCount, t.activeCount, t.hasImmediateCapacity());
  }
  {
    const seen = [];
    const t = throttle(
      (x) => {
        seen.push(x);
        return x;
      },
      1,
      5,
    );
    log(await Promise.all([t(1), t(2), t(3)]), seen);
  }
  {
    const open = [];
    const t = throttle(
      (x) => new Promise((ok, no) => open.push(() => x % 2 ? no(new Error('odd')) : ok(x))),
      10,
      0,
      { concurrency: 2, maxPending: 2 },
    );
    for (let i = 0; i < 6; i++) ev(t(i), 'c' + i);
    log(open.length, t.activeCount, t.pendingCount);
    while (open.length) {
      open.shift()();
      await turn();
      log(open.length, t.activeCount, t.pendingCount);
    }
  }
  {
    const t = throttle((x) => x, 1, LONG, { overflow: 'drop' });
    ev(t(1), 'd1');
    ev(t(2), 'd2');
    const e = await t(3).catch((e) => e);
    log(Object.keys(e), e.toString());
  }
  {
    const ac = new AbortController();
    const t = throttle(
      (x) => {
        if (x === 1) ac.abort(new Error('mid').message);
        return x;
      },
      2,
      LONG,
      { signal: ac.signal },
    );
    for (let i = 0; i < 4; i++) ev(t(i), 'a' + i);
    await turn();
    t.cancel('z');
    log(t.activeCount);
  }
  {
    const t = throttle(
      () => {
        throw 5;
      },
      1,
      LONG,
    );
    ev(t(), 'e0');
    ev(t(), 'e1');
    t.cancel();
    await turn();
  }
  const f = () => {};
  for (
    const a of [
      [f, 0, 1],
      [f, 1, -1],
      [f, 1.5, 1],
      [f, 1, 1, { concurrency: 0 }],
      [f, 1, 1, { concurrency: '1' }],
      [f, 1, 1, { maxPending: -1 }],
      [f, 1, 1, { overflow: 'x' }],
      [f, 1, 1, { strict: 1 }],
      [f, 1, 1, { signal: {} }],
      [f, 2 ** 53, 1],
      [f, 1, 2 ** 31],
      [f, 1, 1, null],
    ]
  ) {
    try {
      throttle(...a);
      log('ok');
    } catch (e) {
      log(e.name, e.code, e.message);
    }
  }
  for (
    const a of [
      [f, 2 ** 31],
      [f, 1, { leading: 0 }],
      [f, 1, { rejectOnCancel: 'x' }],
      [f, 1, { signal: 1 }],
      [f, 1, null],
      [f, NaN],
      [f, 1, { trailing: false }],
      [f, 1, { trailing: false, leading: false }],
    ]
  ) {
    try {
      debounce(...a);
      log('ok');
    } catch (e) {
      log(e.name, e.code, e.message);
    }
  }
  // (a function of node has an own `prototype` here)
  const members = (f) =>
    Object.entries(Object.getOwnPropertyDescriptors(f)).filter(([k]) => k !== 'prototype')
      .map(([k, d]) => [k, typeof (d.value ?? d.get), typeof d.set, d.writable, d.enumerable, d.configurable].join());
  log(members(debounce(f, 1)), members(throttle(f, 1, 1)));
  // aborted: the order of what it rejects with, and of its answer
  const order = [];
  const all = [[], [1], [null, {}], [AbortSignal.abort()], [AbortSignal.abort(), 1], [AbortSignal.abort(), {}]].map((
    a,
    i,
  ) => aborted(...a).then((v) => order.push([i, v]), (e) => order.push([i, e.code])));
  Promise.resolve().then(() => order.push('one')).then(() => order.push('two')).then(() => order.push('three'));
  await Promise.all(all);
  log(order);
  const r = {};
  const ac = new AbortController();
  aborted(ac.signal, r).then((v) => log('aborted', v?.type));
  ac.abort();
  const d = debounce(() => log('never'), LONG);
  d(1);
  d.unref();
  process.on('exit', () => log('exit', typeof r));
})();
