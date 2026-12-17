// Private methods, accessors and static private elements on warm sites (E8 PRIVATE-NAME-IC): a
// call checks the brand of the receiver, which is one private element per class.
class Account {
  #total = 0;
  static #open = 0;
  static #log = [];
  constructor() { Account.#open++; }
  #check(n) { if (n < 0) throw new RangeError("negative: " + n); return n; }
  get #sum() { return this.#total; }
  set #sum(v) { this.#total = v; }
  get #readOnly() { return "r"; }
  static #note(text) { Account.#log.push(text); return Account.#log.length; }
  put(n) { this.#sum = this.#sum + this.#check(n); return this; }
  static peek(o) { return o.#sum; }
  static call(o) { return o.#check(1); }
  static write(o) { o.#readOnly = 1; }
  static note(text) { return Account.#note(text); }
  static open() { return Account.#open; }
  static is(o) { return #check in o && #sum in o; }
}
const a = new Account(), b = new Account();
for (let i = 0; i < 100; i++) { a.put(i); if (i & 1) b.put(1); }
print(Account.peek(a), Account.peek(b), Account.open());
for (let i = 0; i < 3; i++) print(Account.note("n" + i), Account.is(a), Account.is({}), Account.is(Account));
const errors = [() => a.put(-1), () => Account.call({}), () => Account.peek([]), () => Account.write({})];
for (const f of errors) {
  for (let i = 0; i < 3; i++) {
    try { f(); print("no throw"); } catch (e) { if (i === 2) print(e.constructor.name, e.message); }
  }
}
// A write through a getter with no setter (the message is not node's, so only the class).
for (let i = 0; i < 3; i++) try { Account.write(a); } catch (e) { print(e instanceof TypeError); }
print(Account.peek(a), Account.call(a));
// A subclass instance has the brands of both classes.
class Child extends Account {
  #own() { return "own"; }
  both() { return this.#own() + Account.call(this); }
}
for (let i = 0; i < 3; i++) print(new Child().both(), Account.is(new Child()));
print(Account.open());
