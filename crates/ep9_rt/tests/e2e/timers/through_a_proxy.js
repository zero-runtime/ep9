// stress-every: 1000
// A timer behind a Proxy (a program can keep its timers in an object that wraps what it holds) and an
// object that inherits from a timer: clear, unref and refresh work, and the process does not wait for a
// timer that they ended.
const log = [];
const never = () => log.push('never');
const wrap = (t) => new Proxy(t, {});
clearTimeout(wrap(setTimeout(never, 60000)));
clearTimeout(wrap(wrap(setInterval(never, 60000))));
clearTimeout(Object.create(setTimeout(never, 60000)));
wrap(setTimeout(never, 60000)).close();
const p = wrap(setInterval(never, 60000));
print(p.unref() === p, p.hasRef(), Object.create(setTimeout(never, 60000)).unref().hasRef());

// The callback gets the object that was refreshed the last time.
const timer = setTimeout(function () {
  log.push(`a proxy ${this === q} ${this === timer}`);
}, 60000);
const q = wrap(timer);
q._idleTimeout = 1;
print(q.refresh() === q, timer._destroyed);
const plain = setTimeout(function () {
  log.push(`the timer ${this === plain} ${plain._destroyed}`);
}, 60000);
plain._idleTimeout = 1;
wrap(plain).refresh();
plain.refresh();
// (after its end)
setTimeout(() => {
  log.push(`ended ${timer._destroyed} ${plain._destroyed}`);
  wrap(timer).refresh();
  clearTimeout(timer);
}, 20);

// Not a timer: a Proxy that is revoked, and an object behind itself.
const { proxy, revoke } = Proxy.revocable(setTimeout(never, 60000).unref(), {});
const { refresh } = proxy;
revoke();
for (const f of [() => clearTimeout(proxy), () => refresh.call(proxy)]) {
  try {
    f();
  } catch (e) {
    print(e.name);
  }
}
process.on('exit', () => {
  for (const line of log.sort()) print(line);
});
