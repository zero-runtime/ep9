function* g(n) {
  yield n;
  n--;
}
console.log([...g(3)].join());
function k(a) {
  try {
    if (a) return a;
  } finally {
    a = 5;
  }
  return 2;
}
console.log(k(1), k(0));
async function f(n) {
  await n;
  return n;
}
f(1);
async function h(n) {
  if (n) return 5;
  n++;
}
h(0);
