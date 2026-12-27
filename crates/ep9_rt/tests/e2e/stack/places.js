// stress-every: 30
// The line and the column of each frame, as plain node 24 has them. Each line of `cases` is a program of its own;
// `%` stands for a backtick and `$[` for the start of a template's expression.
const T = () => {
  throw new Error('T');
};
const thr = function* () {
  throw new Error('x');
};
const id = (x) => x;
const places = (e) =>
  String(e?.stack)
    .split('\n')
    .map((l) => /<anonymous>:(\d+):(\d+)\)?$/.exec(l))
    .filter(Boolean)
    .map((m) => `${m[1] - 2}:${m[2]}`)
    .slice(0, 3)
    .join(' ');
function run(source) {
  const o = {
    f: T, catch: T, delete: T, get: T, async: T, of: T, let: T, static: T, yield: T, await: T, new: T,
    'a b': T,
    a: { f: T, delete: T, b: 1 },
    m: {
      get g() { return 1; },
      set g(v) { throw new Error('s'); },
    },
    it: { [Symbol.iterator]: () => thr() },
    self() { return o; },
    id,
    thr,
    get g() { throw new Error('g'); },
    set g(v) { throw new Error('s'); },
  };
  const bad = {
    valueOf() { throw new Error('v'); },
    toString() { throw new Error('t'); },
  };
  let f;
  try {
    f = new Function('u', 'o', 'bad', 'T', 'arr', 'thr', 'id', source);
  } catch (e) {
    return e.name;
  }
  try {
    f(undefined, o, bad, T, [T, [T]], thr, id);
    return 'no error';
  } catch (e) {
    return places(e);
  }
}
const cases = String.raw`
T()
T ()
(T)()
((T))()
(0, T)()
o.f()
o.catch()
o.delete()
o.get()
o.async()
o.of()
o.let()
o.static()
o.yield()
o.await()
o.new()
o /**/ . /* ( */ f /* ( */ ()
(o.f)()
(o.f /* ) */ ) ()
o['f']()
o["a b"]()
o[ 'f' ] ()
arr[0]()
arr[1][0]()
o.self().f()
o.self()['f']()
o.id(T)()
o.id(o.id)(T)()
o?.f()
o.f?.()
o?.['f']()
o?.["f"]?.()
T?.()
o.a?.f(1)
o.a?.delete(1)
T%x%
o.f%x%
o['f']%x%
o.f %x$[1}%
(() => { T(); })()
new T()
new o.f()
new (class { constructor() { T(); } })()
new (class { constructor() { T(); } })
(class { static m() { T(); } }).m()
T(1, 2, ...[3])
o.f(...[3])
o['f'](...[3])
o['f'](1, ...[3], 4)
T(o.id(1), o.id(2))
void T()
!T()
await0 = T()
x: T()
return T()
return o.a.f()
return o['f']()
var a = T()
var a = o['f'](), b
var {a = T()} = {}
var [a = T()] = []
if (T()) ;
for (T();;) ;
for (;T();) ;
while (T()) ;
do ; while (T())
switch (T()) {}
throw T()
[T()]
[1, T()]
({ a: T() })
({ [T()]: 1 })
%$[T()}%
%$[1}$[T()}%
T(), 1
1, T()
T() ? 1 : 2
1 ? T() : 2
T() && 1
1 && T()
null ?? T()
T() + 1
1 + T()
1 + o.f()
1 + o['f']()
o.x = T()
o[T()] = 1
o[T()]
T().x
T()()
T()(1)
T().f()
T()['f']()
typeof T()
delete T()
o.f().g
o.f(T())
o.f(T)
eval('T()')
(0, eval)('nope()')
for (const x of T()) ;
for (const x in T()) ;
for (const x of [1]) T()
(() => T())()
[...T()]
({ ...T() })
class A extends T() {}
class A { [T()]() {} }
o.a\n.f()
o.a\n.f\n()
o\n['f']\n()
T\n()
(T\n)\n()
super0 = o.f(1,\n2)
class A { m() {} } class B extends A { m() { super.m(T()); } } new B().m()
class A { m() { T(); } } class B extends A { m() { super['m'](); } } new B().m()
class A { #p() { T(); } m() { this.#p(); } } new A().m()
class A { #p() { T(); } m() { this .#p (1); } } new A().m()
class A { static #p() { T(); } static m() { A.#p(); } } A.m()
class A { constructor() { T(); } } class B extends A { constructor() { super(); } } new B()
class A { constructor() { T(); } } class B extends A { constructor() { 1, super (1); } } new B()
u.x
u['x']
u [ 'x' ]
u[0]
u[ T ]
o.zz.x
o.zz['x']
u?.x + u.y
u.x.y
o.zz.x()
u.x()
u['x']()
u[bad]
o[bad]
o.a[bad]
o?.[bad]
o.g
o['g']
o?.g
o?.['g']
o.zz.a.b.c
u.x = 1
u['x'] = 1
u . x   =   1
u[ 'x' ]  = 1 + 2
o.zz.x = 1
o.g = 1
o['g'] = 1
o[bad] = 1
u[bad] = 1
u.x += 1
o.m.g += 1
o.m['g'] += 1
o.m.g++
++o.m.g
o.m['g']--
--o.m['g']
u.x++
++u.x
u['x']++
o.m.g &&= 1
o.zz ??= T()
u.x ??= 1
nope
nope()
const c = 1; c = 2
const c = 1; c += 2
const c = 1; c++
const c = 1; ++c
const c = 1; [c] = [1]
const c = 1; ({ a: c } = {})
const c = 1; for (c of [1]) ;
c = 1; let c
c; let c
1 + c; let c
c++; let c
let c = c
c(); let c
c.x; let c
'use strict'; Object.freeze(o).x = 1
'use strict'; Object.freeze(o)['x'] = 1
'use strict'; undefined.x = 1
'use strict'; undefined = 1
'use strict'; Object.freeze(o).a = 1
1 + bad
bad + 1
bad * 2
1 * 2 + bad
1 + 2 + bad + 4
bad - 1 - 2
1n + 1
1 + 1n
1n * 2
1 + 1n + 2
1n - 1
1n < Symbol()
bad < 1
1 < bad
bad == 1
bad == 'a'
bad != 1
1 in u
'a' in 5
bad in {}
o instanceof u
o instanceof 5
bad ** 2
2 ** bad
bad & 1
1 << bad
+bad
-bad
~bad
- - bad
1 + +bad
1n >>> 0n
+1n
let b = bad; b++
let b = bad; ++b
let b = bad; b += 1
let b = 1; b += bad
let b = 1; b *= bad
let b = 1n; b += 1
o.a.b += bad
o.a['b'] -= bad
%a$[bad}%
%a$[ bad }b$[1}%
%$[Symbol()}%
({ [bad]: 1 })
({ [bad]() {} })
class A { [bad] = 1 }
var { a } = u
var { } = u
var {a: { b }} = {}
var { a, b } = null
var { [bad]: a } = {}
var {a, ...b} = u
var {...b} = u
var [a] = u
var [a] = {}
var [[a]] = [1]
var {a: [b]} = {}
var {a: [b]} = {a: 1}
var [{ a }] = []
var [ , a] = 5
(({ a }) => a)()
(({ a }) => a)(null)
((x, { a }) => a)(1)
(function ({ a: { b } }) {})({})
(({ a } = u) => a)()
({ a0 } = u)
[a0] = u
[a0] = 5
({ a: { a0 } } = {})
[o.g] = [1]
[o['g']] = [1]
({ a: o.g } = {})
[...u]
[1, ...u]
[1, ... 5]
[...[1], ...u]
T(...u)
o.id(...u)
o.id(1, ...5)
o.id(...u, 1)
new T(...u)
({ a: 1, ...new Proxy({}, { ownKeys: T }) })
[...(function* () { yield* u; })()]
[...(function* () { yield T(); })()]
class A extends u {}
class A extends T {}
A()
class A { static t(x) { return x.#p; } #p } A.t({})
class A { static t(x) { x.#p = 1; } #p } A.t({})
class A { static t(x) { x.#p(); } #p() {} } A.t({})
class A { #p() {} t() { this.#p = 1; } } new A().t()
class A { get #p() { return 1; } t() { this.#p = 1; } } new A().t()
class A { set #p(v) {} t() { return this.#p; } } new A().t()
class A extends Object { constructor() { this.x; } } new A()
class A extends Object { constructor() { super(); super(); } } new A()
class A extends Object { constructor() { return 1; } } new A()
new u
new u()
new u(1)
new o.a.b()
new o.zz.x()
new (u)()
new 5
with (o) { zz.x; }
switch (u.x) {}
throw u.x
return u.x
do { } while (u.x)
x: u.x
var a = 1, b = u.x
[1, u.x]
({ a: 1, b: u.x })
(1, u.x)
true ? u.x : 1
u && 1 || u.x
u ?? u.x
o.a.b.c.d
o.a.b.c.d.e
o.id(u.x)
o.id(1, u.x, 2)
o.id(u).x
o.id(u).x.y
o.id(u)()
o.id(u)(1)(2)
o.a.nope()
o.nope()
o['nope']()
arr[7]()
(void 0)()
null()
(1)()
super0
null.x
(null).x
undefined.foo
JSON.parse('{');JSON.parse(T());[].reduce(T);[1].map(T);[1].map(x => T());[3, 1].sort(T);'a'.replace('a', T);new Map([5]);Reflect.construct(1);Symbol() + '';Object.defineProperty(1);new Array(-1);Array(-1);new Proxy(1);'x'.repeat(-1);(1).toFixed(101);null[Symbol.iterator];Object.setPrototypeOf(Object.preventExtensions({}), {});new (class { constructor() { u.x; } })();structuredClone(() => {})
[...(function* () { yield* thr(); })()]
[...(function* () { const q = yield* o.m(); })()]
[...(function* () { return yield* (thr()); })()]
[...(function* () { return yield*   o.it; })()]
[...(function* () { return yield* (0, thr)(); })()]
[...(function* () { return yield* id(thr)(); })()]
[...(function* () { return yield* [thr()][0]; })()]
[...(function* () { return yield* (yield 1, thr()); })()]
[...(function* () { return yield* null; })()]
[...(function* () { return yield* o; })()]
[...(function* () { return yield* new (class { [Symbol.iterator]() { return thr(); } })(); })()]
[...(function* () { const g = thr; return yield* g(); })()]
[...(function* () { const g = o.it; return yield* g; })()]
[...(function* () { const g = o.it; return (yield*g); })()]
[...(function* () { return yield* o.it ?? 5; })()]
[...(function* () { return yield* true ? thr() : 0; })()]
[...(function* () { return yield* thr.call(o); })()]
[...(function* () { return yield* o?.m(); })()]
[...(function* () { return yield* (function* () { throw new Error('f'); })(); })()]
[...(function* () { const g = o.it; const q = yield* g; })()]
[...(function* () { const g = o.it; let q; q = yield* g; })()]
[...(function* () { const g = o.it; id(yield* g); })()]
[...(function* () { const g = o.it; return [1, yield* g]; })()]
[...(function* () { const g = o.it; if (yield* g) return 1; })()]
[...(function* () { const g = [o.it]; for (const a of g) yield* a; })()]
[...(function* () { const g = o.it; id(5); return 1 + (yield* g); })()]
[...(function* () { this; o.it; yield* this; })()]
u.a.b += 1
o.nope.b += 1
o.nope.b++
++o.nope.b
o.nope.c.d += 1
o.nope['c'].d += 1
o['nope'].d += 1
o.a.nope.d += 1
o.self().nope.d += 1
o.self().nope.d++
o.id(u).x += 1
o.id(u).x++
let v = o.nope.b++
let v = u.x++
let v = (u.x++)
let v = u.x += 1
return u.x++
return u.x += 1
return (u.x += 1)
return u['x']++
id(u.x++)
id(u.x += 1)
id(1, u.x++)
id(o.b, u.x++)
if (u.x++) { }
if (u.x += 1) { }
while (u.x++) { }
[u.x++]
[1, u.x++]
({ a: u.x++ })
u.x++ + 1
1 + u.x++
o.b + u.x++
(() => u.x++)()
(() => u.x += 1)()
(() => (u.x++))()
(() => ++u.x)()
(() => o.nope.x++)()
(() => o.nope.x += 1)()
(() => { u.x++; })()
(() => { return u.x++; })()
(function () { 'use strict'; this.x++; })()
(function () { 'use strict'; this.x += 1; })()
(function () { 'use strict'; this.a.x += 1; }).call({})
(function () { 'use strict'; ++this.x; })()
(function () { 'use strict'; return this.x++; })()
(function () { 'use strict'; const y = this.x++; })()
(() => { 'use strict'; return u.x ||= 1; })()
u.x ||= 1
u.x &&= 1
u.a.x ??= 1
let v = u.x ??= 1
o.g++
o.g += 1
o.a.g2 += T()
({ a: o.g } = { a: 1 })
({ a: o.g, b: o.zz } = { a: 1 })
({ zz: o.zz, a: o.g } = { a: 1 })
({ a: o['g'] } = { a: 1 })
({ a: o.g = 5 } = { })
[o.zz, o.g] = [1, 2]
({ ...o.g } = { a: 1 })
({ a: { b: o.g } } = { a: { b: 1 } })
({ a: u.x } = { a: 1 })
const { [T()]: q } = { }
const { [id('a')]: q } = null
const { [id('a')]: q, b } = u
const { a } = null
const { a, b } = u
const { a: { b } } = { }
const { a: { b } = null } = { }
const { } = null
const { ...r } = null
const [a] = u
const [a, b] = o.it
const [a, ...r] = o.it
[...o.it]
[1, ...o.it]
[1, ...o.it, 2]
[...o.self().it]
[...id(o.it)]
[...o.nope]
id(...o.it)
id(1, ...o.it)
new Map([...o.it])
for (const x of o.it) { }
for (const x of o.nope) { }
for (const x of u) { }
for (const { a } of [null]) { }
for (const { a: { b } } of [{ }]) { }
'a' + bad
'a' + bad + 'b'
let v = 'a' + bad
x1; let x1
x1 + 1; let x1
let y = x1; let x1
let y = x1 + 1; let x1
let y = 1 + x1; let x1
let y = id(x1); let x1
id(x1); let x1
id(1, x1); let x1
x1.a; let x1
x1.a.b; let x1
x1(); let x1
x1.a(); let x1
new x1(); class x1 { }
x1.y = 1; let x1
x1 = 1; let x1
x1 += 1; let x1
x1++; let x1
if (x1) { } let x1
if (x1 > 5) { } let x1
if (!x1) { } let x1
while (x1) { } let x1
return x1; let x1
return x1 + 1; let x1
return id(x1); let x1
return [x1]; let x1
return { a: x1 }; let x1
return { x1 }; let x1
throw x1; let x1
typeof x1; let x1
let x1 = x1
let x1 = x1 + 1
let x1 = id(x1)
const x1 = () => x1; const y = x1(z1); let z1
(() => x1)(); let x1
(() => x1.a)(); let x1
(() => { return x1; })(); let x1
(() => id(x1))(); let x1
for (const a of x1) { } let x1
for (let i = 0; i < x1; i++) { } let x1
for (let i = x1; i < 5; i++) { } let x1
switch (x1) { } let x1
x1 ? 1 : 2; let x1
x1 || 1; let x1
let y = x1 || 1; let x1
let y = x1 ? 1 : 2; let x1
let y = [1, x1]; let x1
let y = [...x1]; let x1
let y = { ...x1 }; let x1
let { a } = x1; let x1
let [a] = x1; let x1
class A extends x1 { } let x1
await2(x1); let x1; function await2() { }
class A { a = u.x; } new A()
class A { a = T(); } new A()
class A { #a = T(); } new A()
class A { a = 1; b = u.x; } new A()
class A { a = 1; b = u.x; constructor() { } } new A()
class A { static [T()] = 1; }
class A { [T()]() { } }
class A { [u.x] = 1; }
class A { static a = () => T(); } A.a()
class B { } class A extends B { a = u.x; } new A()
class B { } class A extends B { a = u.x; constructor() { super(); } } new A()
class A extends null { } new A()
class A extends undefined { }
class A extends o.nope { }
class A extends u { }
class A { constructor() { this.a.b; } } new A()
class A { constructor() { this.a.b = 1; } } new A()
class A { m() { this.a.b += 1; } } new A().m()
class A { #p; static m(o) { return o.#p; } } A.m({ })
class A { #p; static m(o) { return o.#p; } } A.m(null)
class A { #p; static m(o) { o.#p = 1; } } A.m({ })
class A { #m() { } static m(o) { o.#m(); } } A.m({ })
return bad * 2
return bad + 1
return -bad
return +bad
let v = -bad
let v = +bad
id(-bad)
bad++
++bad
bad--
let v = bad++
o.b2 = bad; o.b2++
o.b2 = bad; o.b2 += 1
o.b2 = bad; let v = o.b2++
o.b2 = bad; return o.b2 * 5
o.b2 = bad; return 5 * o.b2
let v = bad < 1
let v = 'a' + Symbol()
let v = Symbol() + 1
let v = +Symbol()
const { g } = o
const { g: x } = o
const { b, g: x } = o
({ b: o.zz, g: o.g } = o)
({ g: o.zz } = o)
let z; ({ g: z } = o)
let z; ({ g: z = 5 } = o)
const { g: { h } } = o
const [a, b, c] = (function* () { yield 1; T(); })()
const [a, b, c] = (function* () { yield 1; yield 2; T(); })()
const [a = 1, b = 2] = (function* () { yield 1; T(); })()
const [[a], [b]] = [[1]]
const [{ a }, { b }] = [1]
for (let i = 0; i < u.x; i++) { }
for (let i = 0; u.x++; i++) { }
for (let i = 0; ; u.x++) { }
for (u.x++; ;) { }
do { } while (u.x++)
do { u.x++; } while (0)
for (const k in x1) { } let x1
for (const k of [1]) u.x++
for (const k of [1]) { x1 } let x1
lb: u.x++
try { u.x++ } catch (e) { throw e }
try { throw 1 } catch (e) { u.x++ }
try { } finally { u.x++ }
{ u.x++ }
switch (u.x++) { }
switch (1) { case u.x++: }
switch (1) { case 1: u.x++ }
throw u.x++
throw new Error(u.x++)
throw (u.x++, 1)
return u.x++, 1
return !u.x++
return -x1; let x1
return x1.y.z; let x1
return x1?.y; let x1
return x1.y(5); let x1
return x1.y%a%; let x1
return x1 ?? 5; let x1
return x1 in o; let x1
return 5 in x1; let x1
return x1 instanceof T; let x1
return o instanceof x1; let x1
return o.b + x1; let x1
return o.f + x1; let x1
return (x1); let x1
return x1, 5; let x1
delete x1.y; let x1
delete u.x
void x1; let x1
o.zz = x1; let x1
o.zz = o.b + x1; let x1
o.a.zz = x1; let x1
let y = o.zz = x1; let x1
x1 = x1 + 1; let x1
x1[0] = 1; let x1
x1[T()] = 1; let x1
o[x1] = 1; let x1
o[x1]; let x1
o.a[x1]; let x1
let a = 1, b = x1; let x1
let y = function () { return x1; }; y(); let x1
let y = () => { x1.z(); }; y(); let x1
let y = () => x1.z(); y(); let x1
let y = () => x1(5); y(); let x1
let y = () => x1 + 1; y(); let x1
let y = () => 1 + x1; y(); let x1
let y = () => [x1]; y(); let x1
let y = () => ({ x1 }); y(); let x1
let y = () => x1 ? 1 : 2; y(); let x1
let y = () => x1 && 2; y(); let x1
let y = () => !x1; y(); let x1
let y = () => new x1(); y(); let x1
let y = () => x1.a.b; y(); let x1
let y = () => x1['a']; y(); let x1
let y = () => x1 = 5; y(); let x1
let y = () => x1.z = 5; y(); let x1
let y = (a = x1) => a; y(); let x1
let y = (a = x1.b) => a; y(); let x1
let y = ({ a = x1 } = {}) => a; y(); let x1
class A { m() { return x1; } } new A().m(); let x1
class A { get m() { return x1; } } new A().m; let x1
class A { a = x1; } new A(); let x1
const q = zz()
let q; q = zz
let q; q = zz()
let q = 1, r = zz
zz
zz()
zz.a
zz.a()
zz + 1
1 + zz
[zz]
({ zz })
o.id(zz)
o.id(zz())
o.id(1, zz())
o.id(o.id(zz(2)))
zz(zz2(zz3()))
new zz()
new zz
new zz.a()
throw zz
throw zz()
return zz
return zz()
return zz.a
return id(zz)
if (zz) { }
if (zz()) { }
while (zz) { }
while (zz.a) { }
do { } while (zz)
for (; zz;) { }
for (const x of zz) { }
for (const x of zz()) { }
for (const x of zz.a) { }
for (const x in zz) { }
for (const x of x1) { } let x1
for (const x in x1) { } let x1
for (const x of x1.a) { } let x1
switch (zz) { }
let y = () => zz; y()
let y = () => zz(); y()
let y = () => zz.a; y()
let y = () => { return zz; }; y()
let y = zz ? 1 : 2
let y = zz || 2
let y = !zz
let y = -zz
let y = %a$[zz]%
let y = { a: zz }
let y = { a: 1, b: zz() }
let y = [1, zz]
let y = 1; y += zz
zz += 1
zz++
zz.a = 1
zz[0] = 1
zz[0]
zz%x%
o.a = zz
o.f(zz.a)
1;\nzz()
1; { zz() }
`;
for (const c of cases.trim().split('\n')) print(run(c.replaceAll('%', '`').replaceAll('$[', '${').replaceAll('\\n', '\n')).padEnd(16), c);
