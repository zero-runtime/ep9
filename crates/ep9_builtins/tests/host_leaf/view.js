// The forms of the TypedArrays that copy, and the ways of a new one from an Array with no list of its values.
var types = [Int8Array, Uint8Array, Uint8ClampedArray, Int16Array, Uint16Array, Int32Array, Uint32Array, Float16Array, Float32Array, Float64Array, BigInt64Array, BigUint64Array];
function show(t) { var s = t.constructor.name + t.length + ':'; for (var i = 0; i < t.length && i < 24; i++) s += (Object.is(t[i], -0) ? '-0' : t[i]) + ','; return s; }
function tried(f) { try { var r = f(); return r && r.buffer ? show(r) : String(r); } catch (e) { return e.name + ' ' + e.message; } }
var o = { valueOf() { log.push('o'); return 7; } }, log = [];
var lists = { none: [], ints: [1, 2, 300, -4], doubles: [1.5, -0, NaN, 1e300], many: Array.from({ length: 200 }, (_, i) => i / 2), texts: ['1', '2.5', 'x', ''], odd: [undefined, null, true, false, '3'], holes: [1, , 3, , ,], big: [1n, -2n, 3n], bigMixed: [1n, '2', true], symbol: [1, Symbol()], bigLast: [1, 2, 3n], object: [1, o, , 2, o], array: [[5], [1, 2]], long: Object.assign([], { 0: 1, 100: 2, 5000: '3', 5001: 4 }), longObject: Object.assign([], { 0: 1, 99: o, 700: 2, 701: o }), sparse: Object.assign([], { 1: 5, 3000000: 6, length: 3000001 }) };
lists.sparse.length = 9000;
// (R is 1 for the run with a collection at each allocation: a part of the types and of the lists)
var names = R == 1 ? ['ints', 'odd', 'holes', 'big', 'symbol', 'object'] : Object.keys(lists);
for (var T of R == 1 ? [Uint8Array, Float32Array, BigInt64Array] : types) for (var name of names) { log = []; var a = lists[name]; print(T.name, name, tried(() => T.from(a)), tried(() => new T(a)), tried(() => T.of(...a.slice(0, 20))), log.join('')); }
// A conversion that changes the Array: the values were read before it.
for (var T of [Float64Array, Int16Array]) for (var how of [(a) => T.from(a), (a) => new T(a)]) { var a = [1, 2, , 4, 5]; a[1] = { valueOf() { a.length = 0; a[4] = 99; a[0] = 98; return 6; } }; print(tried(() => how(a)), a.length); a = [{ valueOf() { throw new Error('stop'); } }, Symbol()]; print(tried(() => how(a))); a = [Symbol(), o]; log = []; print(tried(() => how(a)), log.length); }
// A getter in the Array and on its prototype: all of them run before the first error.
for (var how of [(a) => Int8Array.from(a), (a) => new Int8Array(a)]) { log = []; var a = [Symbol(), 1, 2]; Object.defineProperty(a, 2, { get() { log.push('g'); return 1; } }); print(tried(() => how(a)), log.join()); Object.defineProperty(Array.prototype, 1, { get() { log.push('p'); return 3; }, configurable: true }); a = [Symbol(), , 2]; print(tried(() => how(a)), log.join()); a = [1, , 2]; print(tried(() => how(a)), log.join()); delete Array.prototype[1]; }
class Mine extends Float32Array { } print(tried(() => Mine.from([1, 2])), tried(() => Mine.of(1, 2)), tried(() => new Mine([1, 'x']))); print(tried(() => Int8Array.from([1, 2], (x) => x * 3)), tried(() => Int8Array.from.call(Array, [1, 2]).length), tried(() => Int8Array.of.call(Object, 1))); print(tried(() => new (createRealm().Int8Array)([1, o])));
// slice, set and with.
for (var T of R == 1 ? [Int16Array] : types.slice(0, 10)) { var t = T.from([1, 2, 3, 4, 5, 6, 7, 8, 9]); for (var i = 0; i < R; i++) { print(show(t.slice()), show(t.slice(2, -2)), show(t.slice(5, 1)), show(t.slice(-3))); print(show(t.with(0, -0)), show(t.with(-1, 255.5)), show(t.with(2, NaN)), tried(() => t.with(9, 1)), tried(() => t.with(-10, 1))); var u = new T(12); u.set(t); u.set(t.subarray(3, 6), 9); print(show(u)); u.set(u.subarray(0, 9), 1); u.copyWithin(0, 5); print(show(u)); print(tried(() => u.set(t, 4)), tried(() => u.set(t, -1))); } }
print(show(new BigInt64Array([1n, 2n]).with(-1, 9n)), show(new Mine([1, 2]).with(0, 5)), tried(() => new Uint8Array(2).with(0, { valueOf() { return 7; } })), tried(() => new Uint8Array(0).with(0, 1)));
var odd = new Uint8Array(new ArrayBuffer(9), 1); print(show(odd.slice(2)), tried(() => new Int16Array(new ArrayBuffer(9), 1))); var b = new ArrayBuffer(8, { maxByteLength: 16 }), r = new Uint8Array(b), f = new Uint8Array(b, 4, 4); for (var i = 0; i < R; i++) { r.fill(i + 1); b.resize(12); print(show(r.slice(6)), show(f.slice()), show(r.with(0, 9)), show(f.with(-1, 9))); b.resize(6); print(show(r.slice()), tried(() => f.slice()), tried(() => r.set(f)), tried(() => f.with(0, 1))); b.resize(8); }
var s = new Uint8Array(new SharedArrayBuffer(6)); s.set([1, 2, 3]); s.set(new Uint8Array([4, 5]), 3); print(show(s.slice(1)), s.slice().buffer.constructor.name, show(s.with(1, 9))); var gone = new Int32Array(3); gone.buffer.transfer(); print(tried(() => gone.slice()), tried(() => gone.set(new Int32Array(1))), tried(() => new Int32Array(2).set(gone)), tried(() => new Int32Array(gone)), tried(() => gone.with(0, 1)));
// Changing @@species on a TypedArray constructor invalidates the absent-species cache.
var u8 = new Uint8Array([1, 2, 3, 4, 5, 6]); print(show(u8.slice(1)), show(u8.subarray(2, 4)));
Object.defineProperty(Uint8Array, Symbol.species, { value: Int16Array, configurable: true });
print(show(u8.slice(1)), show(u8.subarray(2, 4)), tried(() => u8.subarray(1)));
delete Uint8Array[Symbol.species];
print(show(u8.slice(1)), show(u8.subarray(2, 4)));
