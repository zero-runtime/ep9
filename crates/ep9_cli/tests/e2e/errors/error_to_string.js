// node: 24.22.1
// Error.prototype.toString (sec-error.prototype.tostring): the parts are joined as code units, in the order
// of the steps.
function units(s) {
  var out = [];
  for (var i = 0; i < s.length; i++) out.push(s.charCodeAt(i).toString(16));
  return out.join(' ');
}
var toText = Error.prototype.toString;
function text(o) {
  try {
    return toText.call(o);
  } catch (e) {
    return 'throws ' + e.name;
  }
}

// A lone surrogate stays, on both sides and next to the colon.
print(units(text(new Error('\ud800'))));
print(units(text({ name: '\udc00a', message: '\u4e2d\ud83d' })));
print(units(text({ name: '\ud83d', message: '' })));
print(units(text({ name: '', message: '\ude00' })));
print(units(String(new RangeError('\ud83d\ude00'))));

// undefined is "Error" and ""; an empty part takes the colon with it.
print([
  text({}),
  text({ name: undefined, message: 'm' }),
  text({ name: 'N' }),
  text({ name: 'N', message: undefined }),
  text({ name: '', message: 'm' }),
  text({ name: '', message: '' }),
  text({ name: null, message: 0 }),
  text({ name: 'a long name of an error', message: 'and a long message for it' }),
].join('|'));

// The order: Get name, ToString, Get message, ToString.
var log = [];
var o = {
  get name() {
    log.push('get name');
    return { toString: function () { log.push('name'); return 'N'; } };
  },
  get message() {
    log.push('get message');
    return { toString: function () { log.push('message'); return 'm'; } };
  },
};
print(text(o), log.join(', '));
print(text({ name: Symbol('s'), get message() { log.push('no'); } }), log.length);
print(text({ name: 'N', message: Symbol('s') }), text(1), text(undefined));
