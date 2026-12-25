let swap = 0;
class A { constructor(x) { if (swap) { Object.setPrototypeOf(C, swap); } this.x = x; } }
class Z { constructor(x) { this.z = x; } }
class B extends A {}
class C extends B { }
class W extends C { w = 5; }
const one = (K, i) => Object.entries(new K(i)).join('/');
print(one(C, 1), one(C, 2), one(W, 3), one(W, 4));
swap = Z; print(one(C, 5)); swap = 0; print(one(C, 6), one(W, 7), one(W, 8));
const args = [1, 2];
Object.setPrototypeOf(C, B);
class P extends C { constructor() { super(...args, args.push(3)); } }
print(one(P), one(P), args.join());
