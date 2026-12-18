// T1 Core Unblock: class constructors, truthy obj/str, TestTypeOf, TestEqualStrict,
// TestReferenceEqual, JumpIfJSReceiver, context ops (Push/Pop/Lda/Sta*ContextSlot),
// and SetKeyedProperty for non-int32 elements.

// 1. Base & derived classes, private fields, return overrides, calling without new.
class Base {
  #secret;
  constructor(x, override) {
    this.x = x;
    this.#secret = x * 10;
    if (override === 'prim') return 42;
    if (override === 'obj') return { x: -x, custom: true };
  }
  secret() {
    return this.#secret;
  }
}

class Derived extends Base {
  constructor(x, mode) {
    if (mode === 'no-super-undef') return;
    if (mode === 'no-super-prim') return 7;
    if (mode === 'no-super-obj') return { bypassed: x };
    super(x);
    this.y = x + 1;
    if (mode === 'after-super-prim') return 'ignored';
    if (mode === 'after-super-obj') return { replaced: x };
  }
}

function testClasses() {
  const res = [];
  for (let i = 0; i < 4; i++) {
    const b = new Base(i + 1);
    res.push(b.x + ':' + b.secret());
  }
  res.push(new Base(3, 'prim').x);
  res.push(new Base(3, 'obj').x);
  res.push(new Derived(5).x + '/' + new Derived(5).y + '/' + new Derived(5).secret());
  res.push(new Derived(6, 'no-super-obj').bypassed);
  res.push(new Derived(7, 'after-super-obj').replaced);
  for (const fn of [
    () => Base(1),
    () => Derived(1),
    () => new Derived(1, 'no-super-undef'),
    () => new Derived(1, 'no-super-prim'),
    () => new Derived(1, 'after-super-prim'),
  ]) {
    try {
      fn();
      res.push('ok');
    } catch (e) {
      res.push(e.name);
    }
  }
  const rc = Reflect.construct(Base, [9]);
  res.push(rc instanceof Base && rc.x === 9 && rc.secret() === 90);
  return res.join(',');
}

// 2. truthy on objects, strings (empty, flat, rope, sliced), primitives, BigInts.
function checkTruthy(v) {
  let a = v ? 1 : 0;
  let b = !v ? 0 : 1;
  return a * 2 + b;
}

function testTruthy() {
  const rope = 'alpha_rope_part_1_' + 'beta_rope_part_2';
  const sliced = rope.slice(6, 16);
  const emptySlice = rope.slice(5, 5);
  const vals = [
    '',
    'a',
    rope,
    sliced,
    emptySlice,
    {},
    [],
    () => {},
    0,
    -0,
    1,
    NaN,
    0.5,
    null,
    undefined,
    true,
    false,
    0n,
    1n,
  ];
  return vals.map(checkTruthy).join(',');
}

// 3. TestTypeOf across every JS kind (including callable & non-callable Proxy).
function classifyTypeOf(v) {
  if (typeof v === 'undefined') return 'u';
  if (typeof v === 'boolean') return 'b';
  if (typeof v === 'number') return 'n';
  if (typeof v === 'string') return 's';
  if (typeof v === 'symbol') return 'y';
  if (typeof v === 'bigint') return 'i';
  if (typeof v === 'function') return 'f';
  if (typeof v === 'object') return 'o';
  if (typeof v === 'nonexistent') return 'x';
  return '?';
}

function testTypeOf() {
  const bound = (function () {}).bind(null);
  const pObj = new Proxy({}, {});
  const pFn = new Proxy(() => {}, {});
  const vals = [
    undefined,
    true,
    false,
    0,
    1.5,
    NaN,
    '',
    'hi',
    Symbol('k'),
    2n,
    null,
    {},
    [],
    () => {},
    Base,
    bound,
    pObj,
    pFn,
  ];
  return vals.map(classifyTypeOf).join(',') + '|' + (typeof {} === 'other');
}

// 4. TestEqualStrict & TestEqual across objects, null, undefined, symbols, booleans, doubles, strings, BigInts.
function strictEq(a, b) {
  return a === b;
}
function looseEq(a, b) {
  return a == b;
}

function testEquality() {
  const o1 = {};
  const o2 = {};
  const arr = [1];
  const s1 = Symbol('a');
  const s2 = Symbol('b');
  const pairs = [
    [NaN, NaN],
    [-0, +0],
    [arr, null],
    [null, arr],
    [o1, o1],
    [o1, o2],
    [s1, s1],
    [s1, s2],
    [true, true],
    [true, false],
    [true, 1],
    [1, true],
    ['ab', 'a' + 'b'],
    [1n, 1n],
    [1n, 2n],
    [null, undefined],
    [0, null],
    [o1, 'x'],
  ];
  const s = pairs.map(([a, b]) => (strictEq(a, b) ? '1' : '0')).join('');
  const l = pairs.map(([a, b]) => (looseEq(a, b) ? '1' : '0')).join('');
  return s + '/' + l;
}

// 5. Context ops: PushContext, PopContext, LdaCurrentContext, StaCurrentContextSlot, StaContextSlot (depths 0..3).
function testContexts() {
  let d0 = 'init';
  function makeLevel1() {
    let d1 = 10;
    const readD1 = () => d1;
    function makeLevel2() {
      let d2 = 100;
      const readD2 = () => d2;
      function makeLevel3() {
        let d3 = 1000;
        const readD3 = () => d3;
        return function mutateAll(tag) {
          let localCtx = tag;
          const readLocal = () => localCtx;
          d3 = d3 + 1;        // StaContextSlot depth 1
          d2 = d2 + 2;        // StaContextSlot depth 2
          d1 = d1 + 3;        // StaContextSlot depth 3 (family_access fallback)
          d0 = tag + ':' + d3; // StaContextSlot depth 4
          localCtx = tag + '!'; // StaCurrentContextSlot depth 0
          return [readLocal(), readD3(), readD2(), readD1(), d0].join('/');
        };
      }
      return makeLevel3();
    }
    return makeLevel2();
  }
  const m = makeLevel1();
  const r = [m('a'), m('b'), m('c')];
  // Block PushContext / PopContext in a loop
  const fns = [];
  for (let i = 0; i < 3; i++) {
    let v = i * 2;
    fns.push(() => {
      v = v + 1;
      return v;
    });
  }
  r.push(fns.map((f) => f()).join(':'));
  return r.join('|');
}

// 6. SetKeyedProperty with non-int32 values (PACKED_ELEMENTS, HOLEY_ELEMENTS, widening, frozen).
function setAt(a, i, v) {
  a[i] = v;
  return a[i];
}

function testKeyedStore() {
  const out = [];
  const packed = ['a', 'b', 'c'];
  for (let k = 0; k < 3; k++) {
    out.push(String(setAt(packed, 0, 's' + k)));
    out.push(String(setAt(packed, 1, { n: k }).n));
    out.push(String(setAt(packed, 2, k % 2 === 0 ? null : undefined)));
  }
  const holey = ['x', , 'z'];
  out.push(String(setAt(holey, 0, true)));
  out.push(String(setAt(holey, 2, 1.5)));
  out.push(String(setAt(holey, 1, 'filled')));
  // Widening from PACKED_INT32 to PACKED_ELEMENTS
  const ints = [1, 2, 3];
  out.push(String(setAt(ints, 0, 9)));
  out.push(String(setAt(ints, 1, 'wide')));
  out.push(String(setAt(ints, 2, { ok: 7 }).ok));
  // Frozen array must not mutate
  const frozen = Object.freeze(['keep', 'safe']);
  setAt(frozen, 0, 'bad');
  out.push(frozen[0]);
  return out.join(',');
}

print('classes: ' + testClasses());
print('truthy: ' + testTruthy());
print('typeof: ' + testTypeOf());
print('eq: ' + testEquality());
print('ctx: ' + testContexts());
print('keyed: ' + testKeyedStore());
