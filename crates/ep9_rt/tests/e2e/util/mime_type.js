// node: 24.22.1
// stress-every: 20
// util.MIMEType and util.MIMEParams.
const util = require('util');
const S = (v) => {
  try {
    return util.inspect(v, { depth: 4, breakLength: Infinity });
  } catch (e) {
    return 'I:' + e.message;
  }
};
const show = (n, f) => {
  try {
    const r = f();
    console.log(n, S(r));
  } catch (e) {
    console.log(n, e?.name, e?.code, e?.message);
  }
};
const { MIMEType, MIMEParams } = util;
for (
  const s of [
    'text/html',
    ' text/HTML ; Charset=UTF-8 ',
    'text/html;charset="a b"',
    'text/html;charset="a\\"b"',
    'text/html;charset="unclosed',
    'text/html;a=1;a=2;b',
    'text/html;=x;;;c=3',
    'text',
    '/x',
    'text/',
    'te xt/html',
    'text/ht ml',
    'text/html;é=1',
    'text/html;a=é',
    'text/html;a="é"',
    'text/html;a=\u0100',
    '',
    '*/*',
    'a/b;c=',
    'a/b;c=""',
    'a/b;c="x"y;d=1',
    'a/b; c = d',
    'a/b;c=d e',
    'application/json;charset=utf-8;q="1,2"',
    'x/y;a="\\\\"',
    'X/Y+Z',
  ]
) {
  show('MIME ' + JSON.stringify(s), () => {
    const m = new MIMEType(s);
    return [m.type, m.subtype, m.essence, String(m), JSON.stringify(m), [...m.params], m];
  });
}
show('M none', () => new MIMEType());
show('M sym', () => new MIMEType(Symbol()));
show('M call', () => MIMEType('a/b'));
show('M obj', () =>
  String(
    new MIMEType({
      toString() {
        return 'a/b';
      },
    }),
  ));
{
  const m = new MIMEType('text/plain;a=1');
  for (
    const [k, v] of [
      ['type', 'X'],
      ['type', 'a b'],
      ['type', ''],
      ['subtype', 'Y+z'],
      ['subtype', '/'],
      ['subtype', 5],
      ['essence', 'a/b'],
      ['params', 1],
    ]
  ) {
    show('set ' + k + v, () => {
      m[k] = v;
      return String(m);
    });
  }
  const p = m.params;
  show(
    'p',
    () => [
      p.get('a'),
      p.get('A'),
      p.has('a'),
      p.has('b'),
      [...p.keys()],
      [...p.values()],
      [...p.entries()],
      String(p),
      p.toJSON && p.toJSON(),
      p,
    ],
  );
  for (
    const a of [
      ['b', '2'],
      ['c d', '1'],
      ['', '1'],
      ['e', '\n'],
      ['f', 'x y'],
      ['g', '"q\\'],
      ['h', ''],
      ['i', 'é'],
      ['j', '\u0100'],
      ['k'],
      [],
      ['l', undefined],
      ['M', 'N'],
    ]
  ) {
    show('pset ' + JSON.stringify(a), () => {
      p.set(...a);
      return String(p);
    });
  }
  show('pdel', () => [p.delete('a'), p.delete('zz'), String(p)]);
  show('pcall', () => MIMEParams());
  show('pnew', () => String(new MIMEParams('a=1')));
  show('pget0', () => p.get());
  show('bad', () => MIMEParams.prototype.get.call({}, 'a'));
  show(
    'protos',
    () => [
      Object.getOwnPropertyNames(MIMEType.prototype),
      Object.getOwnPropertyNames(MIMEParams.prototype),
      MIMEType.length,
      MIMEParams.length,
      MIMEType.name,
    ],
  );
}

{ // (the text of the whole is kept: each change is seen)
  const m = new MIMEType('Text/Plain;A=1;b="x y"');
  const s = () => console.log(String(m), m.params.toString(), m.essence);
  s();
  s();
  m.type = 'image';
  s();
  m.subtype = 'png';
  s();
  m.params.set('a', '2');
  s();
  s();
  m.params.delete('b');
  s();
  m.params.delete('a');
  s();
  s();
  m.params.set('q', '');
  s();
  m.type = 'x';
  s();
  try {
    m.type = ' ';
  } catch (e) {
    console.log(e.message);
  }
  s();
  try {
    m.params.set('q', '\n');
  } catch (e) {
    console.log(e.message);
  }
  s();
  const e = new MIMEType('a/b');
  console.log(String(e), JSON.stringify({ e }), String(e.params) === '');
}
