const o = { get g() { debugger; return 4; } };
function f() {
  const r = [1].map((x) => {
    debugger;
    return x;
  });
  let q = r.length;
  q += o.g;
  q += 1;
  q += 2;
  return q;
}
console.log(f());
