const g = otherRealm(`var sub = (P) => class X extends P {}, subf = (P) => class X extends P { f = 1; }, NT = function F() {};
  var OC = class { constructor(a) { this.o = a; } }, OO = class extends Object { constructor() { return 1; } };`);
const { sub, subf, OC, OO, NT } = g, own = (P) => class M extends P {};
const who = (e) => (e instanceof TypeError ? 'own TypeError' : e instanceof g.TypeError ? 'other TypeError' : e instanceof ReferenceError ? 'own ReferenceError' : e instanceof g.ReferenceError ? 'other ReferenceError' : 'other error');
const t = (n, f) => { const all = new Set(); for (let i = 0; i < 12; i++) { try { all.add(JSON.stringify(f())); } catch (e) { all.add(who(e)); } } print(n, [...all].join(' | ')); };
class A { constructor(a) { this.a = a; } }
const X = sub(A), XX = sub(X), MX = own(X), XF = subf(A), MXF = own(XF), XM = sub(own(A));
t('plain', () => [new X(1), new XX(2), new MX(3), new XF(4), new MXF(5), new XM(6)]);
t('kinds', () => [new X(1) instanceof A, new MX(1) instanceof X, new XX(1).constructor === XX, new XM(1) instanceof A]);
// The result of a derived constructor: §10.2.2 step 13 is in the realm of its caller, the class below it.
class One extends A { constructor() { return 1; } } const XO = sub(One), MXO = own(XO), XOF = subf(One), MXOF = own(XOF), MO = own(One);
t('1 own', () => new One()); t('1 own, own', () => new MO()); t('1 other', () => new XO()); t('1 own, other', () => new MXO()); t('1 other fields', () => new XOF()); t('1 own, other fields', () => new MXOF());
class No extends A { constructor() { } } const XN = sub(No), MXN = own(XN); t('no super own', () => new No()); t('no super other', () => new XN()); t('no super own, other', () => new MXN());
const XZ = sub(A), MXZ = own(XZ); Object.setPrototypeOf(XZ, null); t('null other', () => new XZ()); t('null own, other', () => new MXZ());
// Reflect.construct of the other realm, and of this one.
const RC = g.Reflect.construct;
t('RC', () => [RC(X, [1]), RC(A, [2]), RC(XF, [3])]); t('RC 1', () => RC(One, [1])); t('RC 1 other', () => RC(XO, [1])); t('RC bad', () => RC(() => 1, [1]));
t('Reflect', () => [Reflect.construct(X, [1]), Reflect.construct(MX, [2]), Reflect.construct(OC, [3])]); t('Reflect 1', () => Reflect.construct(One, [])); t('Reflect 1 other', () => Reflect.construct(XO, [])); t('Reflect 1 by other', () => Reflect.construct(OO, []));
// A `prototype` that is no object: %Object.prototype% of the realm of the new.target.
NT.prototype = 1; t('new.target', () => [Object.getPrototypeOf(Reflect.construct(X, [1], NT)) === g.Object.prototype, Object.getPrototypeOf(Reflect.construct(A, [1], NT)) === g.Object.prototype]);
// A builtin of each realm as the parent, bound classes.
const XMap = sub(Map), MXMap = own(XMap), OM = own(g.Map), OMF = (class F extends OM { f = 1; }); const kv = [[1, 1]];
t('host', () => [new XMap(kv).size, new MXMap(kv).size, new OM(kv).size, new OMF(kv).size, new OM() instanceof Map, new OM() instanceof g.Map]); t('host bad', () => new MXMap(5)); t('other host bad', () => new OM(5)); t('other host bad, fields', () => new OMF(5));
t('bound', () => [new (X.bind(null, 1))(), new (MX.bind(null))(2), new (OC.bind(null, 3))()]); t('bound 1', () => new (XO.bind(null))());
