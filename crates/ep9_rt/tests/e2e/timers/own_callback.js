// stress-every: 1000
// What a timer does with itself in its own callback, and the state behind it.
const state = (t) =>
  [t._destroyed, t._idleTimeout, t._repeat, t._idleNext === null, typeof t._onTimeout, t._timerArgs, t.hasRef()]
    .map(String)
    .join(' ');
const steps = [];
const step = (name, f) => steps.push([name, f]);
const next = () => {
  const s = steps.shift();
  if (!s) return;
  print('--', s[0]);
  s[1](() => setTimeout(next, 3));
};

step('an interval that its callback cleared and set up again', (done) => {
  let n = 0;
  function run() {
    print(++n, state(this));
    clearTimeout(this);
    if (n === 3) return;
    this._onTimeout = run;
    this._idleTimeout = 0;
  }
  setInterval(run, 1);
  // (it does not keep the process alive after its clear)
  const alive = setInterval(() => {
    if (n < 3) return;
    clearInterval(alive);
    done();
  }, 1);
});

step('a clear', (done) => {
  const t = setTimeout(
    function (a) {
      print(a, state(this));
      clearTimeout(this);
      print(state(this));
      queueMicrotask(() => print('job', state(this)));
      done();
    },
    1,
    'x',
  );
});
step('the end', (done) => {
  const t = setTimeout(function () {
    process.nextTick(() => print('tick', state(t)));
    done();
  }, 1);
  print(state(t));
});
step('an interval clears itself in the 2nd run', (done) => {
  let n = 0;
  const t = setInterval(function () {
    print(++n, state(this));
    if (n === 2) {
      clearInterval(this);
      print(state(this));
      setTimeout(() => {
        print(state(t));
        done();
      }, 5);
    } else {
      queueMicrotask(() => print('job', state(this)));
    }
  }, 1);
});
step('a job of an interval clears it', (done) => {
  let n = 0;
  const t = setInterval(() => {
    print(++n);
    queueMicrotask(() => clearTimeout(t));
    setTimeout(done, 5);
  }, 1);
});
step('an interval refreshes itself', (done) => {
  let n = 0;
  const t = setInterval(() => {
    if (++n < 4) return t.refresh();
    print(n);
    clearInterval(t);
    done();
  }, 1);
});
step('_repeat = null ends an interval', (done) => {
  let n = 0;
  const t = setInterval(() => {
    print(++n);
    if (n > 1) return;
    t._repeat = null;
    setTimeout(() => {
      print(state(t));
      t.refresh();
      setTimeout(() => {
        print(n, state(t));
        done();
      }, 5);
    }, 5);
  }, 1);
});
step('_repeat = 1 makes an interval', (done) => {
  let n = 0;
  const t = setTimeout(() => {
    t._repeat = 1;
    if (++n === 3) {
      clearTimeout(t);
      print(n, state(t));
      done();
    }
  }, 1);
});
step('_onTimeout = null stops a timer', (done) => {
  const t = setTimeout(() => print('never'), 1);
  t._onTimeout = null;
  setTimeout(() => {
    print(state(t));
    done();
  }, 5);
});
step('another function and other arguments', (done) => {
  const t = setTimeout(() => print('never'), 1, 1);
  t._onTimeout = function (...args) {
    print(this === t, args.join());
    done();
  };
  t._timerArgs = { length: 2, 0: 'p', 1: 'q' };
});
step('a clear and a refresh in the callback', (done) => {
  const t = setTimeout(() => {
    clearTimeout(t);
    t.refresh();
    print(state(t));
    done();
  }, 1);
});
step('a second clear', (done) => {
  const t = setTimeout(() => print('never'), 1);
  clearTimeout(t);
  t._onTimeout = () => print('never');
  clearTimeout(t);
  print(state(t));
  done();
});
next();
