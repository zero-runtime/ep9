// In a timer callback: its jobs run first, then the immediates it set (the check phase of the
// same loop iteration), then a timer it set (a later iteration).
setTimeout(() => {
  print('timeout');
  setTimeout(() => print('timeout 0'), 0);
  setImmediate(() => print('immediate 1'));
  setImmediate(() => print('immediate 2'));
  Promise.resolve().then(() => print('job'));
}, 1);
