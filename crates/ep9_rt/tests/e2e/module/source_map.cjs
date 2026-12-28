// node: 24.22.1
// stress-every: 500
// SourceMap of node:module: the class, the search, the texts of mappings that are not right, sections with offsets that are no
// numbers, receivers and subclasses.
const module_ = require('node:module');
const { SourceMap } = module_;
const own = (label, o) => {
  for (const k of Reflect.ownKeys(o).filter((k) => typeof k === 'string')) {
    const d = Object.getOwnPropertyDescriptor(o, k);
    const what = 'value' in d ? (typeof d.value === 'function' ? `${d.value.name}/${d.value.length}` : typeof d.value) : `${d.get.name}/${d.get.length} ${d.set}`;
    print(label, k, what, d.writable, d.enumerable, d.configurable);
  }
};
own('class', SourceMap);
own('prototype', SourceMap.prototype);
const text = (r) => JSON.stringify(r, (k, v) => (v === undefined ? 'undefined' : typeof v === 'bigint' ? `${v}n` : v));
const attempt = (label, f) => {
  let r;
  try {
    r = f();
    r = typeof r === 'object' && r ? `${text(r)} ${Object.getPrototypeOf(r) === Object.prototype}` : String(r);
  } catch (e) {
    r = `${e.name} ${e.code} ${e.message}`;
  }
  print(label, r);
};
const M = { version: 3, sources: ['a', 'b'], names: ['x', 'y'], mappings: 'AAAA,CAAC;AACDA,CAACC,CCAA;;CAAC,C' };
const s = new SourceMap(M);
for (let l = -1; l < 6; l++) attempt(`findEntry ${l}`, () => [-1, 0, 1, 2, 3, 4].map((c) => s.findEntry(l, c)));
for (let l = 0; l < 6; l++) attempt(`findOrigin ${l}`, () => [0, 1, 2, 3, 4].map((c) => s.findOrigin(l, c)));
attempt('payload', () => s.payload);
attempt('a new payload each time', () => [s.payload === s.payload, s.payload.sources === M.sources]);
attempt('lineLengths', () => [s.lineLengths, new SourceMap(M, { lineLengths: [1, 2] }).lineLengths, new SourceMap(M, { lineLengths: [] }).lineLengths]);
for (const v of [undefined, null, [], () => 0, 'a', 5]) attempt('payload of the constructor', () => new SourceMap(v));
attempt('null for the options', () => new SourceMap(M, null));
attempt('no new', () => SourceMap(M));
for (const v of [{}, { mappings: 'AAAA' }, { sources: [] }, { sources: [], mappings: null }]) attempt('a part is missing', () => new SourceMap(v));
attempt('a number', () => new SourceMap({ sources: [], mappings: 5 }).findEntry(0, 0));
attempt('an array', () => new SourceMap({ sources: ['q'], mappings: ['AAAA'] }).findEntry(0, 0));

// Receivers.
const { findEntry, findOrigin } = SourceMap.prototype;
attempt('findEntry of {}', () => findEntry.call({}, 1, 1));
attempt('findEntry of 5', () => findEntry.call(5));
attempt('findOrigin of {}', () => findOrigin.call({}, 1, 1));
attempt('findOrigin of undefined', () => findOrigin.call(undefined, 1, 1));
attempt('findOrigin of a number', () => findOrigin.call({ findEntry: 1 }, 1, 1));
attempt('findOrigin of another object', () => findOrigin.call({
  findEntry: (l, c) => ({ l, c, originalSource: 's', originalLine: 1, originalColumn: 2, generatedLine: 3, generatedColumn: 4 }),
}, 9, 9));
for (const [label, recv] of [['{}', {}], ['prototype', SourceMap.prototype], ['[]', []], ['String', new String('a')]]) {
  for (const k of ['payload', 'lineLengths']) attempt(`${k} of ${label}`, () => Object.getOwnPropertyDescriptor(SourceMap.prototype, k).get.call(recv));
  attempt(`findEntry of ${label}`, () => findEntry.call(recv, 0, 0));
}
attempt('findOrigin of prototype', () => findOrigin.call(SourceMap.prototype, 1, 1));
attempt('String payload', () => new SourceMap(new String('abc')));
attempt('String sources', () => new SourceMap({ sources: new String('ab'), mappings: 'AAAA' }).findEntry(0, 0));

// Sections, with offsets that are no numbers.
attempt('sections', () => {
  const map = new SourceMap({ version: 3, sections: [{ offset: { line: 0, column: 0 }, map: M }, { offset: { line: 10, column: 5 }, map: M }] });
  return [0, 1, 3, 10, 11, 13].map((l) => map.findEntry(l, 9));
});
attempt('sections in another order', () => {
  const map = new SourceMap({ version: 3, sections: [{ offset: { line: 10, column: 5 }, map: M }, { offset: { line: 0, column: 0 }, map: M }] });
  return [0, 1, 3, 10, 11, 13].map((l) => map.findEntry(l, 9));
});
const offsets = [
  [undefined, 0], [0, undefined], ['1', '2'], [1n, 0], [0, 1n], [null, null], [true, false], [{ valueOf: () => 3 }, 1], [Symbol('q'), 1], [NaN, 1], [1e10, 0.5],
];
for (const [line, column] of offsets) {
  for (const mappings of ['AAAA,CAAC', 'AAAA;AACA,CAAC']) {
    attempt(`offset ${String(typeof line === 'object' && line ? 'object' : line)} ${String(column)} ${mappings}`, () => {
      const map = new SourceMap({ sections: [{ offset: { line, column }, map: { sources: ['a'], names: [], mappings } }] });
      return [0, 1, 3, 11].flatMap((l) => [0, 2].map((c) => text(map.findEntry(l, c)))).join(' ');
    });
  }
}
// Numbers after a section with another offset keep their rows.
attempt('mixed sections', () => {
  const map = (o) => ({ offset: o, map: { sources: ['a'], names: ['n'], mappings: 'AAAAA,CAAC;C' } });
  const m = new SourceMap({ sections: [map({ line: 0, column: 0 }), map({ line: '5', column: 0 }), map({ line: 9, column: 0 })] });
  return [0, 1, 5, 9, 10].map((l) => text(m.findEntry(l, 3))).join(' ');
});

// Texts.
const long = `${'g'.repeat(39)}B`;
for (const mappings of ['A', 'AA', 'AAA', 'g', long, '!!!!', '\u00ffAAA', 'A\u4e00AA', '++++', '////', 'D,D,D,D', ';;;', ',,,', ',;,;AAAA',
  'EAAA,FAAA,AAAA', 'AAAAZ', 'AADA', 'AEAA', 'AFCEA', 'ADCEA', 'gggggggD', 'hggggggE', 'AAAAA', 'AAAAE', '']) {
  attempt(`mappings ${mappings}`, () => {
    const map = new SourceMap({ sources: ['a', 'b'], names: ['n'], mappings });
    return [0, 1, 3].flatMap((l) => [-5, 0, 1e9].map((c) => text(map.findEntry(l, c)))).join(' ');
  });
}
// Negative source index (-2, -1) preserves originalLine/originalColumn/name in both numeric and JS-value parsers.
for (const mappings of ['AFCEA', 'ADCEA']) {
  attempt(`neg source fast ${mappings}`, () => new SourceMap({ sources: ['a'], names: ['nm'], mappings }).findEntry(0, 0));
  attempt(`neg source slow ${mappings}`, () => new SourceMap({
    sections: [{ offset: { line: '0', column: 0 }, map: { sources: ['a'], names: ['nm'], mappings } }],
  }).findEntry(0, 0));
}
for (const names of ['xyz', undefined, null, { 1: 'one' }]) {
  attempt('names', () => new SourceMap({ sources: ['a'], names, mappings: 'AAAAC' }).findEntry(0, 0));
}
attempt('arguments', () => [
  s.findEntry(), s.findEntry('1', '1'), s.findEntry(1n, 0n), s.findEntry(null, true), s.findEntry({ valueOf: () => 1 }, 1), s.findEntry([1], [1]),
]);
attempt('a symbol', () => s.findEntry(Symbol(), 1));
attempt('arguments of findOrigin', () => [s.findOrigin(), s.findOrigin('2', '2'), s.findOrigin(null, true)]);
attempt('a BigInt', () => s.findOrigin(1n, 1n));
{
  class Mine extends SourceMap {
    constructor(p) { super(p); this.q = 1; }
    findEntry(l, c) { print('Mine.findEntry', l, c); return super.findEntry(l, c); }
  }
  const mine = new Mine(M);
  attempt('a subclass', () => mine.findOrigin(1, 1));
  attempt('its keys', () => [Object.keys(mine), mine instanceof SourceMap, Object.prototype.toString.call(mine)]);
}
// 30,000 mappings, not in order.
{
  const D = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/';
  const vlq = (v) => { let x = v < 0 ? (-v << 1) | 1 : v << 1, r = ''; do { let d = x & 31; x >>>= 5; if (x) d |= 32; r += D[d]; } while (x); return r; };
  let mappings = '';
  let was = 0;
  for (let i = 0; i < 30000; i++) {
    const column = (i * 7919) % 30011;
    mappings += `${i ? ',' : ''}${vlq(column - was)}A${vlq(i % 2 ? 1 : 0)}${vlq(1)}`;
    was = column;
  }
  const map = new SourceMap({ sources: ['big'], names: [], mappings });
  attempt('a long map', () => [0, 1, 777, 15000, 30010, 40000].map((c) => text(map.findEntry(0, c))).join(' '));
}

// write_only: __proto__ mutation, numeric array-index setter, and preventExtensions on sink objects.
attempt('sources __proto__ setter', () => {
  const hits = [];
  new SourceMap({
    sources: ['__proto__', 'x'],
    sourcesContent: [{ set x(v) { hits.push(v); } }, 'hello'],
    mappings: '',
  });
  return hits;
});
attempt('sources array index setter', () => {
  let hits = '';
  Object.defineProperty(Object.prototype, '1', {
    configurable: true,
    set(v) { hits += `${v};`; },
  });
  try {
    new SourceMap({ sources: ['1'], sourcesContent: ['c1'], mappings: '' });
  } finally {
    delete Object.prototype['1'];
  }
  return hits;
});
attempt('sources non-extensible sink', () => {
  Object.defineProperty(Object.prototype, '__sm_freeze_test', {
    configurable: true,
    set() { Object.preventExtensions(this); },
  });
  try {
    new SourceMap({ sources: ['__sm_freeze_test', 'next'], mappings: '' });
    return 'no-throw';
  } finally {
    delete Object.prototype.__sm_freeze_test;
  }
});
attempt('sources later setter sees earlier key', () => {
  const seen = [];
  Object.defineProperty(Object.prototype, '__sm_later', {
    configurable: true,
    set(v) { seen.push([this.__sm_earlier, v]); },
  });
  try {
    new SourceMap({
      sources: ['__sm_earlier', '__sm_later'],
      sourcesContent: ['c1', 'c2'],
      mappings: '',
    });
  } finally {
    delete Object.prototype.__sm_later;
  }
  return seen;
});
attempt('sources prototype spans sections', () => {
  const hits = [];
  new SourceMap({
    sections: [
      { offset: { line: 0, column: 0 }, map: { sources: ['__proto__'], sourcesContent: [{ set y(v) { hits.push(v); } }], mappings: '' } },
      { offset: { line: 1, column: 0 }, map: { sources: ['y'], sourcesContent: ['from-s2'], mappings: '' } },
    ],
  });
  return hits;
});
attempt('sources preventExtensions spans sections', () => {
  Object.defineProperty(Object.prototype, '__sm_sec_freeze', {
    configurable: true,
    set() { Object.preventExtensions(this); },
  });
  try {
    new SourceMap({
      sections: [
        { offset: { line: 0, column: 0 }, map: { sources: ['__sm_sec_freeze'], mappings: '' } },
        { offset: { line: 1, column: 0 }, map: { sources: ['next'], mappings: '' } },
      ],
    });
    return 'no-throw';
  } finally {
    delete Object.prototype.__sm_sec_freeze;
  }
});

// Exact BigInt ordering in findEntry (beyond 2^53, beyond i128, fractional numbers, +/-Infinity).
attempt('findEntry bigint precision', () => {
  const sm53 = new SourceMap({
    sections: [{ offset: { line: 9007199254740992, column: 0 }, map: { sources: ['a'], mappings: 'AAAA' } }],
  });
  const smInf = new SourceMap({
    sections: [{ offset: { line: Infinity, column: 0 }, map: { sources: ['a'], mappings: 'AAAA' } }],
  });
  const smNinf = new SourceMap({
    sections: [{ offset: { line: -Infinity, column: 0 }, map: { sources: ['a'], mappings: 'AAAA' } }],
  });
  const smFrac = new SourceMap({
    sections: [{ offset: { line: 1.5, column: 0 }, map: { sources: ['a'], mappings: 'AAAA' } }],
  });
  const smNfrac = new SourceMap({
    sections: [{ offset: { line: -1.5, column: 0 }, map: { sources: ['a'], mappings: 'AAAA' } }],
  });
  const sm128 = new SourceMap({
    sections: [{ offset: { line: (1n << 128n) + 1n, column: 0 }, map: { sources: ['a'], mappings: 'AAAA' } }],
  });
  return [
    sm53.findEntry(9007199254740991n, 0),
    sm53.findEntry(9007199254740992n, 0),
    sm53.findEntry(9007199254740993n, 0),
    smInf.findEntry(10n ** 400n, 0),
    smNinf.findEntry(-(10n ** 400n), 0),
    smFrac.findEntry(1n, 0),
    smFrac.findEntry(2n, 0),
    smNfrac.findEntry(-2n, 0),
    smNfrac.findEntry(-1n, 0),
    sm128.findEntry(1n << 128n, 0),
    sm128.findEntry((1n << 128n) + 1n, 0),
    sm128.findEntry((1n << 128n) + 2n, 0),
  ];
});
