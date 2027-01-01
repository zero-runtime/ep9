// node-flag: --expose-gc
// stress-every: 200
// What a listener, a signal and a weak listener keep alive: of 200 objects of a kind, whether more than half are collected.
'use strict';
const N = 200;
const turn = () => new Promise((done) => setTimeout(done, 1));
const registries = [];
/**
 * Counts with a registry and makes 20 objects in a turn: a WeakRef puts its target into a list that lives to the end of
 * the turn, and one old word on the stack that a collector finds would keep the whole list. One run on Windows gave
 * `mixed` for a kind that gives `collected`, so that answer counts again with new objects. A leak gives it each time.
 */
const count = async (label, make, turns = 100) => {
  let answer;
  for (let round = 0; round < 3 && (round === 0 || answer === 'mixed'); round++) {
    let gone = 0;
    const registry = new FinalizationRegistry(() => { gone++; });
    registries.push(registry);
    for (let i = 0; i < N; i++) {
      (function one() { registry.register(make(i), i); })();
      if (i % 20 === 19) await turn();
    }
    for (let i = 0; i < turns && gone <= N / 2; i++) { await turn(); gc(); }
    answer = gone > N / 2 ? 'collected' : gone === 0 ? 'kept' : 'mixed';
  }
  print(label, answer);
};
(async () => {
  const f = () => {};
  await count('new target', () => new EventTarget());
  await count('target with a listener', () => { const t = new EventTarget(); t.addEventListener('a', () => t); return t; });
  await count('event', () => new Event('a', { cancelable: true }));
  const target = new EventTarget();
  await count('dispatched event', () => { const e = new Event('a'); target.dispatchEvent(e); return e; });
  await count('listener', (i) => { const g = () => i; target.addEventListener('l', g); return g; }, 4);
  await count('removed listener', (i) => { const g = () => i; target.addEventListener('r', g); target.removeEventListener('r', g); return g; });
  await count('once listener', (i) => { const g = () => i; target.addEventListener('o', g, { once: true }); target.dispatchEvent(new Event('o')); return g; });

  const c = new AbortController();
  await count('target behind a signal', () => { const t = new EventTarget(); t.addEventListener('a', f, { signal: c.signal }); return t; });
  await count('controller', () => new AbortController());
  await count('signal', () => new AbortController().signal);
  await count('aborted signal', () => { const s = new AbortController(); s.signal.addEventListener('abort', f); s.abort(); return s.signal; });
  await count('any', () => AbortSignal.any([c.signal]));
  await count('any with a listener', () => { const s = AbortSignal.any([c.signal]); s.addEventListener('abort', f); return s; }, 4);
  await count('any with a removed listener', () => { const s = AbortSignal.any([c.signal]); s.addEventListener('abort', f); s.removeEventListener('abort', f); return s; });
  await count('any of no source', () => { const s = AbortSignal.any([]); s.addEventListener('abort', f); return s; });
  let fired = 0;
  await count('timeout', () => AbortSignal.timeout(1e6));
  await count('timeout with a listener', () => { const s = AbortSignal.timeout(1e6); s.addEventListener('abort', () => fired++); return s; }, 4);
  await count('any of a timeout', () => { const s = AbortSignal.any([AbortSignal.timeout(1e6)]); s.addEventListener('abort', () => fired++); return s; }, 4);
  for (let i = 0; i < 9; i++) AbortSignal.any([AbortSignal.timeout(20)]).addEventListener('abort', () => fired++);
  for (let i = 0; i < 3; i++) { await turn(); gc(); }
  while (fired < 9) await turn();
  print('fired', fired);
  c.abort();
  await count('any after the abort', () => AbortSignal.any([c.signal]));
  await count('port', () => { const { port1, port2 } = new MessageChannel(); port1.close(); return port2; });
})();
