// Ported for ep9 from Node.js test/parallel/test-util-inspect-getters-accessing-this.js at v26.14.0 (193c052e). MIT
// (THIRD-PARTY-LICENSE, "Node.js"). ep9 changes: the requires of ../common, assert and
// node:test name the stand-ins in ./lib (ep9_rt has no node:assert or node:test yet).
'use strict';

require('./lib/common');

// This test ensures that util.inspect logs getters
// which access this.

const assert = require('./lib/assert');

const { inspect } = require('util');

{
  class X {
    constructor() {
      this._y = 123;
    }

    get y() {
      return this._y;
    }
  }

  const result = inspect(new X(), {
    getters: true,
    showHidden: true
  });

  assert.strictEqual(
    result,
    'X { _y: 123, [y]: [Getter: 123] }'
  );
}

// Regression test for https://github.com/nodejs/node/issues/37054
{
  class A {
    constructor(B) {
      this.B = B;
    }
    get b() {
      return this.B;
    }
  }

  class B {
    constructor() {
      this.A = new A(this);
    }
    get a() {
      return this.A;
    }
  }

  const result = inspect(new B(), {
    depth: 1,
    getters: true,
    showHidden: true
  });

  assert.strictEqual(
    result,
    '<ref *1> B {\n' +
    '  A: A { B: [Circular *1], [b]: [Getter] [Circular *1] },\n' +
    '  [a]: [Getter] A { B: [Circular *1], [b]: [Getter] [Circular *1] }\n' +
    '}',
  );
}
