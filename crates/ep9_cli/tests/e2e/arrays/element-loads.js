// The keyed load of an array element: Values, doubles, holes, and each key and receiver that the
// first step does not take.
const out = [];
const show = (name, v) => out.push(name + " " + v.map((x) => (Object.is(x, -0) ? "-0" : typeof x === "string" ? "'" + x + "'" : String(x))).join());
function at(a, i) { return a[i]; }

const values = [1, "two", undefined, null, true, -0, 2147483648];
const ints = [5, 6, 7, 8];
const doubles = [0.5, -0, 0, 1, -1, 2147483647, 2147483648, -2147483648, -2147483649, NaN, Infinity, -Infinity, 1e300, 5e-324, 4294967296];
const holes = [1, , 3, , , 6];
const doubleHoles = [1.5, , 2.5];
const long = [];
long.length = 100;
long[3] = 3;
const huge = [];
huge.length = 4294967295;
huge[4294967294] = "last";
huge[2] = "two";
const popped = [1, 2, 3];
popped.length = 1;

for (let round = 0; round < 3; round++) {
  show("values", values.map((_, i) => at(values, i)));
  show("ints", ints.map((_, i) => at(ints, i)));
  show("doubles", doubles.map((_, i) => at(doubles, i)));
  show("holes", [0, 1, 2, 3, 4, 5, 6].map((i) => at(holes, i)));
  show("double holes", [0, 1, 2, 3].map((i) => at(doubleHoles, i)));
  show("long", [2, 3, 99, 100].map((i) => at(long, i)));
  show("huge", [2, 3, 4294967294, 4294967295, -1, -2].map((i) => at(huge, i)));
  show("popped", [0, 1, 2, 3].map((i) => at(popped, i)));
  show("keys", [-1, -2147483648, 1.5, -0, 0.0, 1e10, NaN, Infinity, "0", "1", "01", "length", null, undefined, true].map((k) => at(ints, k)));
}
// A hole and an index past the end read the prototype.
Array.prototype[1] = "from the prototype";
Object.prototype[7] = "from Object";
show("prototype", [at(holes, 1), at(ints, 1), at(holes, 7), at(doubleHoles, 1), at(ints, 7)]);
delete Array.prototype[1];
delete Object.prototype[7];
show("after", [at(holes, 1), at(holes, 7)]);
// Other receivers.
const view = new Float64Array([0.5, -0, 3]);
class Named extends Array {}
const named = Named.from([1, 2.5]);
const object = { 0: "zero", 1: 1, "-1": "minus" };
(function () { show("others", [at(arguments, 0), at(arguments, 5), at("text", 1), at("text", 9), at(view, 1), at(view, 3), at(named, 1), at(object, 0), at(object, -1), at(new Proxy(ints, {}), 2), at(5, 0), at(true, 0)]); })("argument");
for (const v of [undefined, null]) {
  try { at(v, 0); } catch (e) { out.push(e.name + ": " + e.message); }
}
// A sum over doubles that turn into int32s and back.
let sum = 0;
for (let k = 0; k < 40; k++) for (let i = 0; i < 9; i++) sum += at(doubles, i) / 4;
show("sum", [sum]);
print(out.join("\n"));
