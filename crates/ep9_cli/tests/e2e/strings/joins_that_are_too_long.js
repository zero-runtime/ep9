// `+` and a template literal with a text that is too long. (A program of its own: texts of this size start
// a collection, and ../../t1_shared.rs compares the facts of joins_of_each_kind.js, which needs a run without one.)
const out = [];
const attempt = (f, ...a) => { try { return f(...a).length; } catch (e) { return e.constructor.name + ' ' + e.message; } };
{
  const big = 'z'.repeat(2 ** 28), f = (a, b) => a + b, g = (a, b) => `${a}${b}`;
  for (let k = 0; k < 20; k++) { f('p', 'q'); g('p', 'q'); }
  const h = f(big, big.slice(1000));
  out.push(h.length, attempt(f, h, h), attempt(g, h, h), f(h, 'more').length);
}
print(out.join('\n'));
