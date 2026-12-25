function f() {
  debugger;
  let b = 1;
  const g = () => c;
  let c = 2;
  return g() + b;
}
const own = function named() { debugger; return typeof named; };
const strict = function named() { 'use strict'; debugger; return typeof named; };
f(); own(); strict();
