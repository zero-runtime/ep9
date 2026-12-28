// node: 24.22.1
// stress-every: 10
// SourceMap of node:module, the steps: what it reads of the payload, of the options and of the offsets, in which order and how often.
const { SourceMap } = require('node:module');
const log = [];
const watched = (o, name) => new Proxy(o, {
  get(t, k, r) { log.push(`${name}.${String(k)}`); return Reflect.get(t, k, r); },
  has(t, k) { log.push(`${name}?${String(k)}`); return Reflect.has(t, k); },
  ownKeys(t) { log.push(`${name}.keys`); return Reflect.ownKeys(t); },
  getOwnPropertyDescriptor(t, k) { log.push(`${name}.own ${String(k)}`); return Reflect.getOwnPropertyDescriptor(t, k); },
});
const word = (name, s) => ({ toString() { log.push(`text of ${name}`); return s; } });
const number = (name, n) => ({ valueOf() { log.push(name); return n; } });
const step = (label, f) => {
  log.length = 0;
  let r;
  try {
    r = f();
  } catch (e) {
    r = `${e.name} ${e.message}`;
  }
  print(label, String(r), '|', log.join('; '));
};
const map = (mappings) => watched({
  version: 3, sources: watched(['a', word('u', 'b')], 'sources'), sourcesContent: watched(['x', 'y'], 'content'), names: watched(['n', 'm'], 'names'), mappings,
}, 'map');
step('a map', () => new SourceMap(map('AAAAA,CCCCC;AAAAD'), watched({ lineLengths: watched([1, 2], 'lengths') }, 'options')));
step('a map with sections', () => new SourceMap({
  sections: watched([watched({ offset: watched({ line: 1, column: 2 }, 'offset'), map: map(word('mappings', 'AAAAA')) }, 'section')], 'sections'),
}));
step('a text with a length', () => new SourceMap({
  sources: ['a'], names: ['q'], mappings: { get length() { log.push('length'); return 4; }, toString() { log.push('text'); return 'AAAA'; } },
}).findEntry(0, 0).originalSource);
step('the search', () => JSON.stringify(new SourceMap({ sources: ['a'], names: ['q'], mappings: 'AAAA,CAAC,CAAC;AAAC,CAAC;AAAC' })
  .findEntry(number('line', 1), number('column', 1))));
step('findOrigin', () => SourceMap.prototype.findOrigin.call(watched({
  findEntry() {
    log.push('a call');
    return watched({ originalSource: 1, originalLine: 2, originalColumn: 3, generatedLine: 4, generatedColumn: 5, name: 6 }, 'entry');
  },
}, 'this'), number('line', 1), number('column', 1)).fileName);
step('findOrigin of a mapping with no source', () => JSON.stringify(SourceMap.prototype.findOrigin.call({
  findEntry: () => watched({ generatedLine: 4, generatedColumn: 5 }, 'entry'),
}, number('line', 1), number('column', 1))));
step('the class of an array', () => {
  class A extends Array {}
  const s = new SourceMap({ sources: A.from(['a']), names: ['q'], mappings: 'AAAA' }, { lineLengths: A.of(3, 4) });
  return [s.payload.sources.constructor.name, s.lineLengths.constructor.name];
});
step('new.target', () => Reflect.construct(SourceMap, [watched({}, 'map'), watched({}, 'options')], watched(function () {}, 'target')));
step('a setter of Object.prototype', () => {
  Object.defineProperty(Object.prototype, 'zz', { configurable: true, set(v) { log.push(`set ${v}`); } });
  try {
    return new SourceMap({ sources: ['zz'], sourcesContent: ['cc'], names: [], mappings: 'AAAA' }).findEntry(0, 0).originalSource;
  } finally {
    delete Object.prototype.zz;
  }
});
step('lineLengths later', () => {
  const lengths = [1, 2];
  const s = new SourceMap({ sources: [], mappings: '' }, { lineLengths: lengths });
  lengths.push(3);
  return s.lineLengths;
});
{
  // The methods of Array.prototype that a program replaces after the first use of the class.
  const { slice, sort, push } = Array.prototype;
  const fail = () => { throw new Error('a method of the program'); };
  Object.assign(Array.prototype, { slice: fail, sort: fail, push: fail });
  let r;
  try {
    r = new SourceMap({ sources: ['a'], names: [], mappings: 'CAAA,DAAA' }, { lineLengths: [1] });
    r = [r.findEntry(0, 5).generatedColumn, r.payload.sources[0], r.lineLengths[0]].join();
  } catch (e) {
    r = e.message;
  }
  Object.assign(Array.prototype, { slice, sort, push });
  print('replaced methods of Array', r);
}
