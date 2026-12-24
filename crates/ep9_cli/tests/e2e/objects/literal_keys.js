// The keys of object literals: repeats (early and after many keys), key spellings, accessors,
// __proto__ and computed keys. The same literals as elements of an array, too.
function show(label, o) {
  var out = [];
  for (var k of Object.keys(o)) out.push(k + "=" + o[k]);
  print(label + ": " + out.join(","));
}
// `n` distinct keys, then key `again` a second time, then one more key: n + 2 properties. The
// front end checks for repeats in a list up to 32 properties and in a set above. Only a few keys
// are printed, and the keys are made once: each allocation is a collection under --gc-stress.
function some(label, o, n, again) {
  var k = Object.keys(o);
  print(label + ":", k.length, k[0], k[n - 1], k[n], o.a0, o["a" + again], o.z);
}
var list = "", made = 0;
for (var n of [2, 30, 31, 33]) {
  for (; made < n; made++) list += "a" + made + ":" + made + ",";
  for (var again of [0, n - 1]) {
    var src = "{" + list + "a" + again + ":'again',z:'last'}";
    some(n + "/" + again, (0, eval)("(" + src + ")"), n, again);
    some(n + "/" + again + " in an array", (0, eval)("[" + src + "]")[0], n, again);
  }
}

// Integer keys come first; '1', 1, 0x1 and 1.0 are one key, '1.0' is another.
show("numbers", { b: 0, 1: "x", "1": "y", 0x1: "z", 0: "zero", "1.0": "text" });
show("number 1.0", { "1": 0, 1.0: 1 });
show("empty", { "": 0, "": 1 });
show("latin1 and two-byte", { "caf\u00e9": 0, "caf\u20ac": 1, caf\u00e9: 2, "caf\u20ac": 3 });

// A value is computed once, in source order, also for a repeated key.
var log = [];
function v(x) { log.push(x); return x; }
show("order", { a: v(1), b: v(2), a: v(3), c: v(4), b: v(5) });
print(log.join(" "));

// An accessor and a plain property of one name: the last one wins.
function kind(o, k) {
  var d = Object.getOwnPropertyDescriptor(o, k);
  return "value" in d ? "value " + d.value : "get " + typeof d.get + " set " + typeof d.set;
}
print(kind({ get p() { return 1; }, set p(x) {}, p: 2 }, "p"));
print(kind({ p: 2, get p() { return 1; } }, "p"));
print(kind({ p: 2, set p(x) {}, get p() { return 1; } }, "p"));
print(kind({ get p() { return 1; }, p: 2, set p(x) {} }, "p"));
print(kind({ p() {}, p: 3 }, "p"));

// __proto__: v sets the prototype; a shorthand, a method and a computed key define a property.
var proto = { inherited: "yes" };
function shorthand(__proto__) { return { a: 1, __proto__, b: 2 }; }
function protoOf(o) {
  var own = Object.prototype.hasOwnProperty.call(o, "__proto__");
  return (Object.getPrototypeOf(o) === proto) + " " + own + " " + o.inherited;
}
print(protoOf({ a: 1, __proto__: proto, b: 2 }));
print(protoOf({ a: 1, "__proto__": proto, b: 2 }));
print(protoOf(shorthand(proto)));
print(protoOf({ a: 1, ["__proto__"]: proto, b: 2 }));
print(protoOf({ __proto__: proto, __proto__() {}, ["__proto__"]: 1 }));
print(protoOf([{ a: 1, __proto__: proto }][0]));

// Two __proto__: v are an early error, also with many keys between them.
function early(between) {
  var s = "";
  for (var i = 0; i < between; i++) s += "a" + i + ":0,";
  try {
    new Function("return {__proto__: null, " + s + "'__proto__': null};");
    return "no error";
  } catch (e) {
    return e.name;
  }
}
print(early(0), early(33));

// A computed key with the name of an earlier key.
show("computed", { a: 0, ["b"]: 1, ["a"]: 2, b: 3 });
