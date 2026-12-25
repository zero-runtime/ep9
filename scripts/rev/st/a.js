class A {
  x = make(1);
  static y = make(2);
  constructor(a, b = make(a)) {
    this.a = a;
    if (b) this.b = b;
    else this.c = 1;
  }
  get v() { return this.a; }
  set v(z) { this.a = z; }
  *g() { const t = yield 1; yield t; return 3; }
}
class B extends A {
  constructor() {
    const q = 1;
    super(q);
    this.z = super.v;
  }
}
function make(n) {
  return { n };
}
const b = new B();
b.v = 5;
b.v;
const [p, , r = make(3)] = [1, 2];
const { n: m, ...rest } = make(4);
label: {
  if (m) break label;
  make(5);
}
const it = b.g();
it.next();
it.next(7);
it.return(9);
const t = b?.v ?? make(6);
const c = t ? make(7) : make(8);
make(make(9).n);
[1, 2].map((x) => x + make(x).n);
[3].forEach(function named(x) {
  make(x);
});
function rec(n) { return n ? rec(n - 1) : make(0); }
rec(2);
try {
  JSON.parse('{');
} catch (e) {
  make(10);
} finally {
  make(11);
}
switch (m) {
  case make(12).n:
    make(13);
    break;
  case 4:
    make(14);
  default:
    make(15);
}
do { make(16); } while (false);
let w = 2;
while (w) w--;
const tpl = `${make(17).n}${make(18)}`;
new (class { constructor() { make(19); } })();
void make(20), make(21);
var o = { get k() { return 1; }, f() { return this.k; }, [make(22).n]: 1 };
o.f();
delete o.k;
throwIt: try { throw make(23); } catch { }
