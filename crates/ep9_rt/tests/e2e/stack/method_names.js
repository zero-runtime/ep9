// `[as x]` in the lines, and CallSite.getMethodName: the property of the receiver that has the function.
const at = (e) => e.stack.split('\n')[1].trim().replace(/ \(.*/, '');
const f = () => new Error('x');
const show = (name, v) => print(name.padEnd(34), v);
const maker = function own() { return new Error('x'); };
show('another name', at({ a: maker }.a()));
show('two names', at({ a: maker, b: maker }.b()));
show('not a property', at(Reflect.apply(maker, { z: 1 }, [])));
show('a key that is no name', at({ '': maker }['']()));
show('a getter', at({ get a() { return new Error('x'); } }.a));
// The name of the call that a host function made, not the one of the property that JS reads there.
const target = { b: 1 };
const called = [];
Error.prepareStackTrace = function (e, sites) { called.push(at({ stack: `\n${sites[0]}` })); return 'text'; };
const read = { get inner() { return Reflect.apply(maker, { q: 5 }, []).stack; } };
show('a function that a host calls', read.inner);
show('its first line', called.join());
Error.prepareStackTrace = undefined;
show('Object.defineProperty', at(Object.defineProperty({}, 'a', { value: maker }).a()));
const big = {};
for (let i = 0; i < 20; i++) big[`k${i}`] = i;
big.m = maker;
for (let i = 0; i < 12; i++) delete big[`k${i}`]; // (one delete makes no dictionary)
show('a dictionary', at(big.m()));
show('an element', at({ 5: maker }[5]()));
show('an element and a name', at({ 5: maker, a: maker }.a()));
const key = 'a';
show('an element and a name, no text', at({ 5: maker, a: maker }[key]()));
show('the same name twice, no text', at({ __proto__: { a: maker }, a: maker }[key]()));
show('two names in a chain, no text', at({ __proto__: { b: maker }, a: maker }[key]()));
show('up the chain', at(Object.create(Object.create({ a: maker })).a()));
class A { constructor() { this.e = new Error('x'); } get g() { return new Error('x'); } static s() { return new Error('x'); } }
show('a constructor', at(new A().e));
show('a getter of a class', at(new A().g));
show('a static method', at(A.s()));
// A function that is a property of the global object.
Error.prepareStackTrace = (e, sites) => {
  const [s] = sites;
  return [s.getFunctionName(), s.getMethodName(), s.getTypeName(), s.isToplevel()].join();
};
globalThis.same = new Function('return function same() { return new Error("g"); }')();
globalThis.other = new Function('return function named() { return new Error("g"); }')();
globalThis.strict = new Function('"use strict"; return function strict() { return new Error("g"); }')();
globalThis.first = globalThis.second = new Function('return function twice() { return new Error("g"); }')();
(0, eval)('function declared() { return new Error("g"); }');
show('global', same().stack);
show('global, another name', other().stack);
show('global, strict', strict().stack);
show('global, two names', first().stack);
show('global, declared', declared().stack);
show('global, receivers', [same.call(null), same.call({}), same.call({ same }), same.call(globalThis)].map((e) => e.stack).join(' '));
show('no global', new Function('return function local() { return new Error("g"); }')()().stack);
