// The errors of the URL class (research 38 phase U4) as node's: the error of node's binding for a
// URL that does not parse (a TypeError with the own properties code, input and base), node's
// ERR_INVALID_URL of the href setter (its NodeError form), ERR_MISSING_ARGS, the TypeError of a
// value that does not become a string, and V8's TypeErrors of a private member on a wrong
// receiver (node's URL has no ERR_INVALID_THIS). The rows leave out the place of `stack` among
// the own properties (V8 makes it first).
'use strict';
const own = (e) => Object.getOwnPropertyNames(e).filter((k) => k !== 'stack').join(',');
function report(label, fn) {
  try {
    fn();
    print(label, 'no throw');
  } catch (e) {
    const fields = ['name', 'code', 'message', 'input', 'base'].map((k) => `${k}=${JSON.stringify(e[k])}`).join(' ');
    print(label, `${e}`, fields);
    print('  own', own(e), 'keys', Object.keys(e).join(','), 'TypeError', e instanceof TypeError,
      Object.getPrototypeOf(e) === TypeError.prototype, e.constructor === TypeError,
      Object.prototype.propertyIsEnumerable.call(e, 'message'), 'input' in e, 'base' in e);
  }
}

report('bad', () => new URL('not a url'));
report('bad base', () => new URL('x', 'not a base'));
report('null base', () => new URL('http://a/', null));
report('undefined base', () => new URL('bad', undefined));
report('object base', () => new URL('bad', { toString: () => 'still bad' }));
report('empty', () => new URL(''));
report('lone surrogate', () => new URL('http://[\ud800'));
report('lone surrogate base', () => new URL('x', 'b\udc00'));
report('host', () => new URL('http://exa mple.com/'));
report('port', () => new URL('http://example.com:99999/'));
report('ipv6', () => new URL('http://[::1/'));
report('no args', () => new URL());
report('parse no args', () => URL.parse());
report('canParse no args', () => URL.canParse());
report('symbol', () => new URL(Symbol('s')));
report('symbol base', () => new URL('x', Symbol('s')));
report('throwing toString', () => new URL({ toString() { throw new RangeError('mine'); } }));

const u = new URL('http://example.com/path?q=1#h');
report('set href', () => { u.href = 'not a url'; });
print('  after', u.href);
report('set href empty', () => { u.href = ''; });
report('set href lone surrogate', () => { u.href = '\ud800'; });
report('set href relative', () => { u.href = '/x'; });
report('set href symbol', () => { u.href = Symbol('s'); });
print('  after', u.href);
let e1;
try { u.href = 'bad'; } catch (e) { e1 = e; }
print('href error', e1.input === 'bad', e1.toString === TypeError.prototype.toString,
  typeof Object.getOwnPropertyDescriptor(e1, 'code').value,
  JSON.stringify(Object.getOwnPropertyDescriptor(e1, 'message')));
let e2;
try { u.href = '\ud800'; } catch (e) { e2 = e; }
print('href error keeps the input', e2.input === '\ud800');
let e3;
try { new URL('x\ud800'); } catch (e) { e3 = e; }
print('binding error makes the input well-formed', e3.input === 'x�');

// Wrong receivers: V8's TypeErrors of a private member or method (node's URL has no
// ERR_INVALID_THIS).
const wrongThis = [{}, Object.create(URL.prototype), new URLSearchParams()];
const names = Object.getOwnPropertyNames(URL.prototype).filter((k) => k !== 'constructor');
for (const recv of wrongThis) {
  for (const k of names) {
    const d = Object.getOwnPropertyDescriptor(URL.prototype, k);
    const tries = [];
    if (typeof d.value === 'function') tries.push(['call', () => d.value.call(recv)]);
    if (d.get) tries.push(['get', () => d.get.call(recv)]);
    if (d.set) tries.push(['set', () => d.set.call(recv, 'x')]);
    for (const [how, fn] of tries) {
      try {
        fn();
        print(k, how, 'no throw');
      } catch (e) {
        print(k, how, e.constructor.name, e.message);
      }
    }
  }
}
// (undefined and null are out: V8 names the class in its message, ep9_vm writes #<brand>.)
for (const v of [1, 'http://a/']) {
  try {
    Object.getOwnPropertyDescriptor(URL.prototype, 'href').get.call(v);
  } catch (e) {
    print('href get on', String(v), e.constructor.name, e.message);
  }
}
try {
  URL();
} catch (e) {
  print('call', e.constructor.name, e.message);
}
