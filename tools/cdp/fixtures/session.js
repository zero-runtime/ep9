// M4 exit 5: the target of tools/cdp/scripts/session.json (attach, breakpoint, step, scopes, eval).
function add(a, b) {
  const sum = a + b;
  return sum;
}
function outer(n) {
  let x = n;
  let y = 0;
  y = add(x, 2);
  return x + y;
}
console.log("result", outer(1));
