export default (function inner() {
  return new Error('made in a module').stack;
})();
