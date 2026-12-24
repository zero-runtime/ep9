// The function that throws is parsed alone, also if it has more than 4 KB and most of its text around it.
function text(e) { return e.name + ': ' + e.message; }
function pad(n) { return '/*' + ' '.repeat(n) + '*/'; }
function run(name, f) { try { print(name, f()); } catch (e) { print(name, text(e)); } }
class A {
  eval(t) { return eval(t); }
  static eval(t) { return eval(t); }
}
class B extends A {
  constructor(t) { super(); this.r = eval(t); }
  eval(t) { return eval(t); }
}
for (var n of [100, 4100, 7900]) {
  var p = pad(n);
  // The text of the eval does not parse without the method around it.
  run('new.target, function', () => new A().eval(`new.target; (function (o) { ${p} return o['k'](1); })({})`));
  run('new.target, arrow', () => new A().eval(`new.target; ((o) => { ${p} return o['k'](1); })({})`));
  run('super, method', () => new B().eval(`super.eval; ({ m(o) { ${p} return o['k'](1); } }).m({})`));
  run('super call', () => new B(`(() => { ${p} return this['k'](1); })()`));
  // Each kind of function, with 9 KB behind it.
  var after = pad(9000);
  run('private method', () => (0, eval)(`(class { static #m(o) { ${p} return o['k'](1); } static r() { this.#m({}); } }).r(); ${after}`));
  run('private getter', () => (0, eval)(`(class { static get #m() { ${p} var o = {}; return o['k'](1); } static r() { this.#m; } }).r(); ${after}`));
  run('async arrow', () => (0, eval)(`var r = 'no text'; (async (o) => { ${p} return o['k'](1); })({}).catch((e) => print('async arrow', text(e))); r; ${after}`));
  run('arrow with new.target', () => (0, eval)(`new (function (o) { (() => { ${p} new.target; o['k'](1); })(); })({}); ${after}`));
  run('field', () => (0, eval)(`new (class { a = {}; ${p} b = this.a['k'](1); }); ${after}`));
  run('static block', () => (0, eval)(`(class { static { ${p} this['k'](1); } }); ${after}`));
  run('constructor', () => (0, eval)(`new (class extends Object { constructor(o) { super(); ${p} o['k'](1); } })({}); ${after}`));
  run('generator', () => (0, eval)(`[...(function* (o) { ${p} yield o['k'](1); })({})]; ${after}`));
}
