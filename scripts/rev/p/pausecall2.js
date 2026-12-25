function main() {
  let n = 0;
  const f = function () { n = (n + 1) | 0; };
  debugger;
  for (;;) {
    f();
    f();
    f(); f(); f(); f(); f();
  }
}
main();
