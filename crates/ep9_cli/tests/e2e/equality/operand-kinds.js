// stress-every: 7
// `==`, `===`, `!=` and `!==` with every pair of operand kinds, as a value and in a condition (the
// shared routines of T1; `t1_shared.rs` of ep9_cli runs this program too). Each site first sees 1
// kind of pair a few times, then all pairs.
let out = '';
const o1 = { id: 1 }, o2 = { id: 2 }, f1 = () => 1, sym = Symbol('s'), sym2 = Symbol('s'), box = { valueOf() { return 1; }, toString() { return 'a'; } };
const part = 'xabcdefghijklmnopqrstuvwxyz0123456789y', rope = (n) => 'left part of a rope ' + n;
const V = [0, -0, 1, 2147483647, -2147483648, 0.5, NaN, Infinity, 3000000000, '', '0', '1', 'a', 'ab', 'ac',
  part.slice(1, 37), 'abcdefghijklmnopqrstuvwxyz0123456789', rope(1), rope(2), 'left part of a rope 1',
  null, undefined, true, false, o1, o2, f1, [], [1], box, new Proxy({}, {}), sym, sym2, 0n, 1n, 12345678901234567890n, 12345678901234567891n];
// 1 line per test: the warm results, the number of equal pairs, a hash of each result (no string
// per pair: the program also runs with a collection before each allocation).
function test(name, f, warm) {
  let r = '', n = 0, h = 0, throws = 0;
  for (let i = 0; i < 4; i++) for (const [a, b] of warm) r += f(a, b) ? 1 : 0;
  for (const a of V) for (const b of V) { let s = 2; try { s = f(a, b) ? 1 : 0; n += s; } catch (e) { throws++; } h = (Math.imul(h, 31) + s + 1) | 0; }
  out += name + ' ' + r + ' ' + n + ' ' + h + ' ' + throws + '\n';
}
const INT = [[1, 1], [1, 2]], NUM = [[0.5, 0.5], [1, 0.5]], STR = [['a', 'a'], ['a', 'ab']], ROPE = [[rope(1), rope(1)], [rope(3), 'a']],
  OBJ = [[o1, o1], [o1, o2]], NIL = [[null, undefined], [o1, null]], SYM = [[sym, sym], [sym, sym2]], BOOL = [[true, true], [true, false]],
  BIG = [[1n, 1n], [1n, 2n]], MIX = [[1, '1'], [o1, 'a'], [null, 0]];

test('int ==', (a, b) => a == b, INT); test('int ===', (a, b) => a === b, INT); test('int !=', (a, b) => a != b, INT); test('int !==', (a, b) => a !== b, INT);
test('num ==', (a, b) => a == b, NUM); test('num ===', (a, b) => a === b, NUM); test('num if', (a, b) => { if (a === b) return 1; return 0; }, NUM);
test('str ==', (a, b) => a == b, STR); test('str ===', (a, b) => a === b, STR); test('str !==', (a, b) => a !== b, STR); test('str if', (a, b) => { if (a !== b) return 0; return 1; }, STR);
test('rope ==', (a, b) => a == b, ROPE); test('rope ===', (a, b) => a === b, ROPE);
test('obj ==', (a, b) => a == b, OBJ); test('obj ===', (a, b) => a === b, OBJ); test('obj while', (a, b) => { let n = 0; while (a === b && n < 1) n++; return n; }, OBJ);
test('nil ==', (a, b) => a == b, NIL); test('nil ===', (a, b) => a === b, NIL);
test('sym ==', (a, b) => a == b, SYM); test('sym ===', (a, b) => a === b, SYM);
test('bool ==', (a, b) => a == b, BOOL); test('bool ===', (a, b) => a === b, BOOL);
test('big ==', (a, b) => a == b, BIG); test('big ===', (a, b) => a === b, BIG);
test('mix ==', (a, b) => a == b, MIX); test('mix ===', (a, b) => a === b, MIX);
test('self', (a, b) => (a == a) + (b === b) * 2 === 3, NUM);
test('all', (a, b) => a === b, [...INT, ...NUM, ...STR, ...OBJ, ...NIL, ...SYM, ...BOOL, ...BIG]);

// null and undefined as the right operand: each site sees 1 kind first.
function nil(name, f, warm) {
  let r = '';
  for (let i = 0; i < 4; i++) for (const a of warm) r += f(a) ? 1 : 0;
  r += ':'; for (const a of V) r += f(a) ? 1 : 0;
  out += name + ' ' + r + '\n';
}
nil('== null o', (a) => a == null, [o1, f1]); nil('== null n', (a) => a == null, [null, undefined]); nil('== null b', (a) => a == null, [o1, null, undefined]); nil('== null i', (a) => a == null, [1, 0.5, 'a']);
nil('!= null b', (a) => a != null, [o1, null]); nil('=== null b', (a) => a === null, [o1, null]); nil('!== null b', (a) => a !== null, [o1, null]);
nil('== undefined b', (a) => a == undefined, [o1, undefined]); nil('=== undefined b', (a) => a === undefined, [o1, undefined]); nil('!== undefined b', (a) => a !== undefined, [o1, undefined]);
nil('if == null b', (a) => { if (a == null) return 1; return 0; }, [o1, null]); nil('if != null b', (a) => { if (a != null) return 1; return 0; }, [o1, null]);
nil('if === undefined b', (a) => { if (a === undefined) return 1; return 0; }, [o1, undefined]); nil('and', (a) => a != null && a !== o1 && a === f1, [o1, null, f1]);
nil('null ==', (a) => null == a, [o1, null]); nil('void 0 ===', (a) => void 0 === a, [o1, undefined]);
// A jump to the compare: the accumulator is not always null there.
nil('cond', (a) => a == (a === o1 ? o1 : null), [o1, null, o2]); nil('or', (a) => a === (a || undefined), [o1, null, 0]);
print(out.trimEnd());
