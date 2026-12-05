// 'beforeExit' runs each time the loop is empty; work that a listener starts keeps the run
// going, then 'beforeExit' runs again.
let n = 0;
process.on('beforeExit', (code) => {
  print('beforeExit', code, n);
  if (n++ < 2) setTimeout(() => print('more', n), 1);
});
process.on('exit', (code) => print('exit', code));
print('body');
