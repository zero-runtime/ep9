// stress-every: 5
// As late_main_throws.cjs, with a module object from the start: it is `require.main`, and in no cache.
// node: 24.22.1
module.exports.first = 1;
process.on('uncaughtException', (e) => {
  console.log(e.message);
  import('./lib/asks_main.mjs').then(({ show }) => show('late'));
});
throw new Error('told');
