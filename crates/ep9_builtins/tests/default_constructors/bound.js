class A { constructor(...a) { this.v = a.join(); this.t = new.target.name; } }
class B extends A {} class C extends B { c = 1; }
function F(a, b) { this.v = a + '-' + b; this.t = new.target === F; }
const say = (o) => o.v + ' ' + o.t + ' ' + Object.keys(o).length;
const bA = A.bind(1, 'x', 'y'), bB = B.bind(2, 'z'), bC = C.bind(null), bF = F.bind({}, 1), bb = bB.bind(3, 'w'), bM = Map.bind(null, [[1, 2]]), bP = new Proxy(A, {}).bind(null, 9);
for (let i = 0; i < 3; i++) { print(say(new bA(i)), say(new bB(i, 5)), say(new bC(i)), say(new bF(i)), say(new bb(i)), new bM().size, say(new bP(i)), say(new bA(...[i, i])));
  print(say(Reflect.construct(bA, [i], bA)), say(Reflect.construct(bB, [i], C)), say(Reflect.construct(A, [i, i], bB)), say(Reflect.construct(bb, [], bB)), say(Reflect.construct(bF, [i], bF))); }
for (const f of [() => new (() => 1).bind(), () => new (Math.max.bind())(1), () => bA(1)]) try { f(); print('no error'); } catch (e) { print(e.name); }
