// A top-level `const require`: a SyntaxError in the CommonJS wrapper (require is a parameter
// there), valid in a module, so an ES module.
const require = 'mine';
print('const', require, typeof module);
