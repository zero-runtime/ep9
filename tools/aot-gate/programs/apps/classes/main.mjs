// Classes: private names, static blocks, getters and setters, super, new.target, species, field order.
class Account {
  #balance = 0; #log = []; static #made = 0; static names = [];
  static { this.names.push('block'); this.make = (n) => new this(n); }
  constructor(start) { this.#balance = start; Account.#made++; }
  get balance() { return this.#balance; }
  set balance(v) { this.#note('set'); this.#balance = v; }
  #note(what) { this.#log.push(what); }
  get #size() { return this.#log.length; }
  add(n) { this.#balance += n; this.#note('add ' + n); return this; }
  static made() { return Account.#made; }
  static is(o) { return #balance in o; }
  describe() { return `${this.constructor.name} ${this.#balance} ${this.#size}`; }
}
class Saving extends Account {
  rate = this.balance / 100; ['comp' + 'uted'] = 'c'; static kind = 'saving';
  constructor(n) { super(n); this.after = new.target === Saving; }
  describe() { return 'S:' + super.describe(); }
  get balance() { return super.balance + 0.5; }
  set balance(v) { super.balance = v * 2; }
}
const a = Account.make(10); a.add(5).add(6); a.balance = 3;
const s = new Saving(200); s.balance = 4; s.add(1);
console.log(a.describe(), s.describe(), s.balance, s.rate, s.computed, s.after, Saving.kind, Saving.names.join());
console.log(Account.made(), Account.is(a), Account.is({}), Object.keys(s).join());
try { Account.prototype.add.call({}, 1); } catch (e) { console.log(e.name); }
try { Account(); } catch (e) { console.log(e.name, e.message); }
class List extends Array { static get [Symbol.species]() { return Array; } last() { return this.at(-1); } }
const l = List.from([1, 2, 3]); console.log(l.last(), l.map((x) => x) instanceof List, l.length, l instanceof List);
class Temp { static #c = 0; static next() { return ++Temp.#c; } accessorLike = { get x() { return this.y * 2; }, set x(v) { this.y = v; }, y: 1 }; }
const t = new Temp(); t.accessorLike.x = 21; console.log(t.accessorLike.x, Temp.next(), Temp.next());
const mix = (B) => class extends B { hello() { return 'mix ' + (super.hello?.() ?? 'none'); } };
class Base { hello() { return 'base'; } }
console.log(new (mix(Base))().hello(), new (mix(Object))().hello());
let sum = 0; for (let i = 0; i < 20000; i++) { const x = i % 3 ? new Account(i) : new Saving(i); x.add(1); sum += x.balance; } console.log('sum', sum, Account.made());
console.log(Object.getOwnPropertyNames(Account.prototype).join(), String(class { a = 1 }), typeof Object.getOwnPropertyDescriptor(Account.prototype, 'balance').set);
const o = { __proto__: { v: 1 }, get v() { return super.v + 1; } }; console.log(o.v);
