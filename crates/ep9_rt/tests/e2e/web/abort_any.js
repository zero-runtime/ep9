// AbortSignal.any and AbortSignal.timeout: the conversion of the argument, the order of the events, signals of
// signals, and what keeps the process open.
'use strict';
const show = (label, f) => {
  try {
    const v = f();
    print(label, v?.constructor?.name, v?.aborted, String(v?.reason));
  } catch (e) {
    print(label, 'throws', e?.name, e?.code, e?.message);
  }
};
const log = [];
for (const v of [undefined, null, 1, 'x', {}, [1], [null], [{}], [new EventTarget()], { [Symbol.iterator]: 1 }, { [Symbol.iterator]: () => 1 },
                 { [Symbol.iterator]: () => ({}) }, { [Symbol.iterator]: () => ({ next: () => 1 }) }, [], new Set(),
                 [Object.create(AbortSignal.abort())], [AbortSignal.abort(1), 5]])
  show('any', () => AbortSignal.any(v));
const watch = (name, o) => new Proxy(o, { get(t, k) { log.push(`${name}.${String(k)}`); const v = t[k]; return typeof v === 'function' ? v.bind(t) : v; } });
let i = 0;
AbortSignal.any(watch('list', { [Symbol.iterator]: () => watch('iterator', { next: () => watch('result', i++ < 2 ? { done: 0, value: new AbortController().signal } : { done: 1 }), return() {} }) }));
print(log.splice(0).join());
show('throws', () => AbortSignal.any({ *[Symbol.iterator]() { try { yield 1; } finally { log.push('closed'); } } }));
print(log.splice(0).join());

const a = new AbortController(), b = new AbortController();
const both = AbortSignal.any([a.signal, b.signal, a.signal]);
const second = AbortSignal.any([both, b.signal]);
const name = (s, n) => s.addEventListener('abort', () => log.push(`${n} ${both.aborted} ${second.aborted} ${both.reason}`));
name(second, 'second');
name(both, 'both');
name(b.signal, 'b');
name(a.signal, 'a');
print(both.aborted, second.aborted);
b.abort('from b');
print(log.splice(0).join('\n'));
a.abort('from a');
print(log.splice(0).join('\n'), both.reason, second.reason);
const late = AbortSignal.any([a.signal, b.signal]);
print(late.aborted, late.reason, AbortSignal.any([both]).reason, AbortSignal.any([AbortSignal.any([]), second]).reason);

const keys = (s) => Object.getOwnPropertySymbols(s).map((k) => `${String(k)}=${s[k]?.constructor?.name ?? s[k]}`.replace('SafeSet', 'Set').replace('SafeWeakRef', 'WeakRef')).join('\n ');
print(keys(AbortSignal.any([])), keys(AbortSignal.any([new AbortController().signal])), keys(AbortSignal.any([AbortSignal.timeout(1e6)])), keys(AbortSignal.timeout(1e6)));
const source = new AbortController();
const follows = AbortSignal.any([source.signal]);
print(keys(source.signal), follows.aborted);
const f = () => log.push('never');
follows.addEventListener('abort', f);
follows.removeEventListener('abort', f);
source.abort();
print(follows.aborted, log.length);

for (const v of [undefined, null, '1', 1.5, -1, NaN, Infinity, 2 ** 32, 1n, {}]) show('timeout', () => AbortSignal.timeout(v));
show('timeout', () => AbortSignal.timeout(2 ** 32 - 1));
const quick = AbortSignal.timeout(5);
quick.onabort = function(e) {
  print(this === quick, e.isTrusted, quick.reason.name, quick.reason.message, quick.reason.code, quick.reason.constructor.name);
  print(AbortSignal.any([quick]).reason === quick.reason);
};
const any = AbortSignal.any([AbortSignal.timeout(6), new AbortController().signal]);
any.addEventListener('abort', () => { print('any', any.reason.name); });
// A timeout of a signal does not keep the process open: this one never fires.
AbortSignal.timeout(100_000).onabort = () => print('never');
setTimeout(() => print('end'), 60);

// Objects of a program among the WeakRefs of the sources and of the followers: their `deref` is called.
const symbolOf = (s, text) => Object.getOwnPropertySymbols(s).find((k) => k.description === text);
const base = new AbortController(), made = () => AbortSignal.any([base.signal]);
const fake = (label, value) => ({ deref() { log.push(label); return value; } });
const sources = symbolOf(made(), 'kSourceSignals');
for (const [label, ref] of [['aborted', fake('aborted', AbortSignal.abort('fake'))], ['gone', fake('gone', undefined)], ['zero', fake('zero', 0)], ['null', fake('null', null)], ['nothing', {}], ['number', { deref: 1 }]]) {
  const s = made();
  s[sources].add(ref);
  show(label, () => { s.aborted; return s; });
  show(label, () => AbortSignal.any([s]));
  print(label, s[sources].size, log.splice(0).join());
}
made();
base.signal[symbolOf(base.signal, 'kDependantSignals')].add(fake('follower', 0));
base.abort('base');
print(log.splice(0).join());
