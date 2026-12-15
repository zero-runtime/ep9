// A var of sloppy direct eval code is a deletable binding of the function's declarative record.
// If code between the reference and PutValue deletes it, a store in strict (eval) code throws a
// ReferenceError and does not make it again (ECMA-262 SetMutableBinding of a declarative record,
// step 1.a); a sloppy store makes it again (step 1.b). M3C-3 (ep9_vm set_binding_value).
function f(code, init) {
  eval("var x = " + init + "; function removeX() { return delete x; }");
  try {
    eval("'use strict'; " + code);
    print(code, "no throw", typeof x);
  } catch (e) {
    print(code, e.constructor.name, typeof x);
  }
}
f("x += (removeX(), 2);", "1");
f("x = (removeX(), 2);", "1");
f("x++;", "{ valueOf() { removeX(); return 1; } }");
f("x ??= (removeX(), 2);", "null");
function g() {
  eval("var y = 1; function removeY() { return delete y; }");
  eval("y += (removeY(), 2);");
  print("sloppy", typeof y, y);
}
g();
