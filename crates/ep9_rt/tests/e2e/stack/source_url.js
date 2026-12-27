// The name of a file stays, if the text of a comment `//# sourceURL=` stands in a template at its end, as in a loader
// that makes code for eval.
const line = (stack) => stack.split('\n')[1].trim().replace(/\((?:[A-Z]:\\|\/).*[\\/]/, '(');
const work = () => new Error('x');
const wrap = (code, id) => `${code}\n//# sourceURL=${id}`;
print(line(work().stack));
print(line((0, eval)(wrap('(function inner() { return new Error("x"); })()', 'shown.js')).stack));
const loader = (code, id) => `${code}
//# sourceURL=${id}`;
print(line((0, eval)(loader('(function inner() { return new Error("x"); })()', 'other.js')).stack));
