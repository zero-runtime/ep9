// stress-every: 5
// An entry that throws: it is `require.main`, and in no cache.
// node: 24.22.1
exports.first = 1;
process.on('uncaughtException', (e) => {
  console.log(e.message);
  import('./lib/asks_main.mjs').then(({ show }) => show('late'));
});
throw new Error('told');
