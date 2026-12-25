const print = console.log;
class M {
  n = 1;
  constructor() {
    this.x = 1;
  }
  static s = print('s');
  get g() { return this.x; }

  one() { return 6; }
}
class Late extends M {
  more = 2;
}
function outer() {
  const o = {
    a() { return 1; },
    b() {
      return 2;
    },
  };
  if (o.a() > 1) {
    return [1].map((x) => x + 1);
  }
}
outer();
new Late().one();
{
  function inner(a) {
    if (a) return a;
  }
  inner(1);
}
