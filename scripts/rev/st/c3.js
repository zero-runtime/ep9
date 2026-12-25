let done = 0;
function Outer() {
  const self = {
    a() { done++; },
    b() {
      done++;
    },
  };
  if (true) {
    setTimeout(() => done++, 0);
  }
  return self;
}
const o = Outer(); o.a(); o.b();
