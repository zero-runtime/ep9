// The name `undefined`: the value, unless a scope binds the name.
print(undefined, typeof undefined, undefined === void 0, [undefined].length);
undefined = 1;
print(undefined);
(function () { 'use strict'; try { undefined = 1; } catch (e) { print(e.name, e.message); } })();
print((function (undefined) { return undefined; })(5));
print((function () { var undefined = 6; return (() => undefined)(); })());
print((function () { { let undefined = 7; if (undefined) return undefined; } })());
print((function () { try { undefined; let undefined = 7; } catch (e) { return e.message; } })());
print(Function('o', 'with (o) return [undefined, typeof undefined, undefined == null].join()')({ undefined: 8 }));
print(Function('eval("var undefined = 9"); return undefined;')());
print((0, eval)('undefined'), eval('typeof undefined'));
print(Function('a = undefined', 'return a')(), Function('return delete undefined')());
try { (0, eval)('let undefined = 1; print(undefined)'); } catch (e) { print(e.name); }
print(undefined == null, undefined != null, undefined ?? 'n', undefined?.x, !undefined, undefined + 1);
