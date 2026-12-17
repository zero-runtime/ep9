// Copyright 2008 the V8 project authors. All rights reserved.
// Redistribution and use in source and binary forms, with or without
// modification, are permitted provided that the following conditions are
// met:
//
//     * Redistributions of source code must retain the above copyright
//       notice, this list of conditions and the following disclaimer.
//     * Redistributions in binary form must reproduce the above
//       copyright notice, this list of conditions and the following
//       disclaimer in the documentation and/or other materials provided
//       with the distribution.
//     * Neither the name of Google Inc. nor the names of its
//       contributors may be used to endorse or promote products derived
//       from this software without specific prior written permission.
//
// THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS
// "AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT
// LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR
// A PARTICULAR PURPOSE ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT
// OWNER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL,
// SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT
// LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE,
// DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY
// THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT
// (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
// OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
//
// Ported for ep9 from V8 test/mjsunit/mjsunit.js at 40f4b69c3bc25f2a9c1c4137e27c545b6b1183d0:
// the assert functions that V8's mjsunit RegExp files call, for tests/rx_mjsunit.rs (RX1 step
// 5, the L4 corpus checks). Cut down and changed for ep9: fail is formatFailureText and fail in
// one, checkError is assertException, prettyPrinted is a short form of V8's, each assert that
// returns is counted (a host function of the test), and the asserts that no runnable RegExp
// file calls are left out. The names, arguments, checks and messages are V8's. The V8 licence
// text is in THIRD-PARTY-LICENSE (entry "V8 (BSD-3-Clause)"). The test runs it as a sloppy
// script before each file, in the same isolate. The mjsunit files stay in the git-ignored
// checkout third_party/v8-mjsunit (scripts/sync-v8-mjsunit.sh).
//
// A failed check throws an MjsUnitAssertionError, an Error, so the run reports its message.
// The functions keep the built-ins they use from the start: a test may replace
// RegExp.prototype.exec, Symbol.replace or an Array method.

var MjsUnitAssertionError = class MjsUnitAssertionError extends Error {};
MjsUnitAssertionError.prototype.name = "MjsUnitAssertionError";

var fail;
var failWithMessage;
var prettyPrinted;
var deepEquals;
var assertSame;
var assertEquals;
var assertNotEquals;
var assertArrayEquals;
var assertToStringEquals;
var assertTrue;
var assertFalse;
var assertNull;
var assertNotNull;
var assertMatches;
var assertThrows;
var assertDoesNotThrow;
var assertEarlyError;
var assertThrowsAtRuntime;
var assertInstanceof;
var assertUnreachable;

(function () {
  "use strict";
  const objectToString = Object.prototype.toString;
  const regexpToString = RegExp.prototype.toString;
  const regexpTest = RegExp.prototype.test;
  const sort = Array.prototype.sort;
  const ownNames = Object.getOwnPropertyNames;
  const protoOf = Object.getPrototypeOf;
  const quote = JSON.stringify;
  const toText = String;
  const is = Object.is;
  const indirectEval = eval;
  const FunctionCtor = Function;
  const RegExpCtor = RegExp;
  const SyntaxErrorCtor = SyntaxError;
  const AssertionError = MjsUnitAssertionError;
  const valueOfs = {
    Number: Number.prototype.valueOf,
    String: String.prototype.valueOf,
    Boolean: Boolean.prototype.valueOf,
    BigInt: BigInt.prototype.valueOf,
    Date: Date.prototype.valueOf,
  };
  const typedKinds = [
    "Int8Array", "Uint8Array", "Uint8ClampedArray", "Int16Array", "Uint16Array",
    "Int32Array", "Uint32Array", "Float32Array", "Float64Array", "BigInt64Array",
    "BigUint64Array",
  ];

  // The class tag: "Array" for [object Array].
  function tag(v) {
    const s = objectToString.call(v);
    let out = "";
    for (let i = 8; i < s.length - 1; i++) out += s[i];
    return out;
  }

  function isTyped(t) {
    for (let i = 0; i < typedKinds.length; i++) if (typedKinds[i] === t) return true;
    return false;
  }

  // A short text of a value for the failure message.
  function show(v, seen) {
    try {
      switch (typeof v) {
        case "string": return quote(v);
        case "bigint": return toText(v) + "n";
        case "number": return is(v, -0) ? "-0" : toText(v);
        case "object": break;
        default: return toText(v);
      }
      if (v === null) return "null";
      for (let i = 0; i < seen.length; i++) if (seen[i] === v) return "<...>";
      seen[seen.length] = v;
      const t = tag(v);
      if (t === "RegExp") return regexpToString.call(v);
      if (valueOfs[t] !== undefined) return t + "(" + show(valueOfs[t].call(v), seen) + ")";
      if (t === "Array" || isTyped(t)) {
        let parts = "";
        for (let i = 0; i < v.length; i++) {
          if (i > 0) parts += ",";
          if (t !== "Array" || i in v) parts += show(v[i], seen);
        }
        return (t === "Array" ? "" : t) + "[" + parts + "]";
      }
      if (t !== "Object") return t + "(" + toText(v) + ")";
      const names = ownNames(v);
      let parts = "";
      for (let i = 0; i < names.length; i++) {
        if (i > 0) parts += ",";
        parts += names[i] + ":" + show(v[names[i]], seen);
      }
      return "{" + parts + "}";
    } catch (e) {
      return "<error>";
    }
  }

  prettyPrinted = function prettyPrinted(v) {
    return show(v, []);
  };

  failWithMessage = function failWithMessage(message) {
    throw new AssertionError(message);
  };

  fail = function fail(expectedText, found, name_opt) {
    let message = "Failure" + (name_opt ? " (" + name_opt + ")" : "");
    const foundText = show(found, []);
    if (expectedText.length <= 40 && foundText.length <= 40) {
      message += ": expected <" + expectedText + "> found <" + foundText + ">";
    } else {
      message += ":\nexpected:\n" + expectedText + "\nfound:\n" + foundText;
    }
    throw new AssertionError(message);
  };

  // The own property names of an object, sorted.
  function sortedNames(o) {
    return sort.call(ownNames(o));
  }

  // Structural equality: -0 is not 0, NaN equals NaN; arrays by length, holes and elements;
  // typed arrays by elements; RegExps by their text; Number, String, Boolean, BigInt and Date
  // objects by their value; functions only by identity; other objects by their own property
  // names and the values of those properties.
  deepEquals = function deepEquals(a, b) {
    if (a === b) return a !== 0 || 1 / a === 1 / b;
    if (typeof a !== typeof b) return false;
    if (typeof a === "number") return a !== a && b !== b;
    if (typeof a !== "object" && typeof a !== "function") return false;
    if (a === null || b === null) return false;
    const t = tag(a);
    if (t !== tag(b)) return false;
    if (t === "RegExp") return regexpToString.call(a) === regexpToString.call(b);
    if (t === "Function") return false;
    if (valueOfs[t] !== undefined) return valueOfs[t].call(a) === valueOfs[t].call(b);
    if (t === "Array" || isTyped(t)) {
      if (a.length !== b.length) return false;
      for (let i = 0; i < a.length; i++) {
        if (t === "Array" && (i in a) !== (i in b)) return false;
        if (!deepEquals(a[i], b[i])) return false;
      }
      return true;
    }
    const na = sortedNames(a);
    const nb = sortedNames(b);
    if (!deepEquals(na, nb)) return false;
    for (let i = 0; i < na.length; i++) {
      if (!deepEquals(a[na[i]], b[na[i]])) return false;
    }
    return true;
  };

  assertSame = function assertSame(expected, found, name_opt) {
    if (!is(expected, found)) fail(show(expected, []), found, name_opt);
  };

  assertEquals = function assertEquals(expected, found, name_opt) {
    if (!deepEquals(found, expected)) fail(show(expected, []), found, name_opt);
  };

  assertNotEquals = function assertNotEquals(expected, found, name_opt) {
    if (deepEquals(found, expected)) fail("not equal to " + show(expected, []), found, name_opt);
  };

  assertArrayEquals = function assertArrayEquals(expected, found, name_opt) {
    const prefix = name_opt ? name_opt + " - " : "";
    assertEquals(expected.length, found.length, prefix + "array length");
    if (expected.length !== found.length) return;
    for (let i = 0; i < expected.length; i++) {
      assertEquals(expected[i], found[i], prefix + "array element at index " + i);
    }
  };

  assertToStringEquals = function assertToStringEquals(expected, found, name_opt) {
    if (expected !== toText(found)) fail(expected, found, name_opt);
  };

  assertTrue = function assertTrue(value, name_opt) {
    assertEquals(true, value, name_opt);
  };

  assertFalse = function assertFalse(value, name_opt) {
    assertEquals(false, value, name_opt);
  };

  assertNull = function assertNull(value, name_opt) {
    if (value !== null) fail("null", value, name_opt);
  };

  assertNotNull = function assertNotNull(value, name_opt) {
    if (value === null) fail("not null", value, name_opt);
  };

  assertMatches = function assertMatches(regexp, text, name_opt) {
    if (!regexpTest.call(regexp, text)) fail("a match of " + show(regexp, []), text, name_opt);
  };

  // A function is called; a string runs as a sloppy script in the global scope.
  function run(code) {
    if (typeof code === "function") return code();
    if (typeof code === "string") return indirectEval(code);
    failWithMessage("the code is neither a function nor a string: " + show(code, []));
  }

  function checkError(e, type_opt, cause_opt) {
    if (type_opt !== undefined) {
      assertEquals("function", typeof type_opt);
      assertInstanceof(e, type_opt);
    }
    if (cause_opt instanceof RegExpCtor) {
      assertMatches(cause_opt, e.message, "Error message");
    } else if (cause_opt !== undefined) {
      assertEquals(cause_opt, e.message, "Error message");
    }
  }

  assertThrows = function assertThrows(code, type_opt, cause_opt) {
    if (arguments.length > 1 && type_opt === undefined) {
      failWithMessage("assertThrows: the type argument is undefined");
    }
    if (type_opt !== undefined && typeof type_opt !== "function") {
      failWithMessage("assertThrows: the type argument is not a function");
    }
    try {
      run(code);
    } catch (e) {
      checkError(e, type_opt, cause_opt);
      return;
    }
    failWithMessage("Did not throw exception" + (type_opt && type_opt.name ? ", expected " + type_opt.name : ""));
  };

  assertDoesNotThrow = function assertDoesNotThrow(code, name_opt) {
    try {
      run(code);
    } catch (e) {
      if (e instanceof AssertionError) throw e;
      failWithMessage("threw an exception: " + (e && e.message ? e.message : toText(e)));
    }
  };

  // The source must fail to parse with a SyntaxError (as a function body).
  assertEarlyError = function assertEarlyError(code) {
    try {
      new FunctionCtor(code);
    } catch (e) {
      checkError(e, SyntaxErrorCtor);
      return;
    }
    failWithMessage("Did not throw exception while parsing");
  };

  // The source must parse (as a function body) and then throw when it runs.
  assertThrowsAtRuntime = function assertThrowsAtRuntime(code, type_opt) {
    const f = new FunctionCtor(code);
    if (type_opt !== undefined) assertThrows(f, type_opt);
    else assertThrows(f);
  };

  assertInstanceof = function assertInstanceof(obj, type) {
    if (obj instanceof type) return;
    let actual = "";
    const ctor = obj !== null && obj !== undefined ? protoOf(Object(obj)).constructor : undefined;
    if (typeof ctor === "function") actual = " but of <" + (ctor.name || toText(ctor)) + ">";
    failWithMessage("Object <" + show(obj, []) + "> is not an instance of <" + (type.name || type) + ">" + actual);
  };

  assertUnreachable = function assertUnreachable(name_opt) {
    failWithMessage("Failure: unreachable" + (name_opt ? " - " + name_opt : ""));
  };

  // ep9: count each assert that returns (tests/rx_mjsunit.rs keeps the count of a failing
  // file). An assert that another assert calls counts too: the same number on every run.
  const passed = __ep9_rx_assert_passed;
  const apply = Reflect.apply;
  function counted(f) {
    return function () {
      const r = apply(f, this, arguments);
      passed();
      return r;
    };
  }
  assertSame = counted(assertSame);
  assertEquals = counted(assertEquals);
  assertNotEquals = counted(assertNotEquals);
  assertArrayEquals = counted(assertArrayEquals);
  assertToStringEquals = counted(assertToStringEquals);
  assertTrue = counted(assertTrue);
  assertFalse = counted(assertFalse);
  assertNull = counted(assertNull);
  assertNotNull = counted(assertNotNull);
  assertMatches = counted(assertMatches);
  assertThrows = counted(assertThrows);
  assertDoesNotThrow = counted(assertDoesNotThrow);
  assertEarlyError = counted(assertEarlyError);
  assertThrowsAtRuntime = counted(assertThrowsAtRuntime);
  assertInstanceof = counted(assertInstanceof);
  assertUnreachable = counted(assertUnreachable);
})();
