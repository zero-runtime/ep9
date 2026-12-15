// util.inherits, stripVTControlCharacters, toUSVString, markPromiseAsHandled.
const util = require('util');
function Animal(name) {
  this.name = name;
}
Animal.prototype.speak = function () {
  return `${this.name} speaks`;
};
function Dog(name) {
  Animal.call(this, name);
}
util.inherits(Dog, Animal);
const d = new Dog('rex');
console.log(d.speak(), d instanceof Animal, Dog.super_ === Animal, Object.keys(Dog), Object.getOwnPropertyDescriptor(Dog, 'super_').enumerable);
for (const [ctor, sup] of [[null, Animal], [Dog, null], [Dog, {}], [Dog, () => {}]]) {
  try {
    util.inherits(ctor, sup);
  } catch (e) {
    console.log(e.code, e.message);
  }
}
console.log(JSON.stringify(util.stripVTControlCharacters('\u001b[31mred\u001b[39m \u001b]8;;http://x\u0007link\u001b]8;;\u0007 \u009b1mcsi')));
console.log(util.stripVTControlCharacters('plain'));
try {
  util.stripVTControlCharacters(5);
} catch (e) {
  console.log(e.code, e.message);
}
console.log(JSON.stringify(util.toUSVString('a\ud800b\udc00c😀')), util.toUSVString(12), util.toUSVString({ toString() { return 'obj'; } }));
const rejected = Promise.reject(new Error('handled'));
util.markPromiseAsHandled(rejected);
for (const bad of [{ then() {} }, 1]) {
  try {
    util.markPromiseAsHandled(bad);
  } catch (e) {
    console.log(e.code, e.message);
  }
}
setTimeout(() => console.log('no unhandled rejection'), 5);
