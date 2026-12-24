// `(f) = function () {}` gives the function no name: IsIdentifierRef of `(f)` is false (§13.15.2).
var f, g, h, i, j, k, o;
(f) = function () {};
g = function () {};
(h) ??= () => {};
[(i) = function () {}, j = class {}] = [];
({ a: (k) = () => {}, b: (o) = class {} } = {});
print([f, g, h, i, j, k, o].map((x) => JSON.stringify(x.name)).join());
(f) = 1;
[(g)] = [2];
({ a: (h) } = { a: 3 });
[...(i)] = [4];
print(f, g, h, i);
