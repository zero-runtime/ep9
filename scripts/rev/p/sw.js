let v = 0;
function f(x) { v++; return x; }
function a(k) {
  switch (f(k)) {
    case f(1): v += 10; break;
    default: v += 100;
  }
  return v;
}
function b(k) {
  switch (((x) => { v++; return x; })(k)) {
    case 1: v += 10; break;
    default: v += 100;
  }
  return v;
}
function c(k) {
  switch (((x) => {
    v++;
    return x; })(k)) {
    case 1: v += 10; break;
  }
  return v;
}
function d(k) {
  if (((x) => {
    v++; return x; })(k)) { v += 10; }
  while (((x) => {
    v++; return v < 300; })(k)) { v += 100; }
  for (const q of ((x) => {
    v++; return [x]; })(k)) { v += q; }
  return ((x) => { v++; return x; })(k);
}
a(1); b(1); c(1); d(1);
console.log(v);
