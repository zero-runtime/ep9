// stress-every: 7
// `<`, `>`, `<=` and `>=` before a branch, and where no branch follows: int32 pairs, doubles, mixed
// pairs, and operands that need a conversion.
const out = [];
const pairs = [
  [1, 2], [2, 1], [3, 3], [-1, 0], [0, -1], [-2147483648, 2147483647], [2147483647, -2147483648],
  [2147483647, 2147483648], [2147483648, 2147483647], [0.5, 1], [1, 0.5], [1.5, 1.5], [-0, 0], [0, -0],
  [NaN, 1], [1, NaN], [NaN, NaN], [Infinity, 1], [1, -Infinity], ["a", "b"], ["b", "a"], ["10", 9],
  [9, "10"], ["x", 1], [null, 1], [undefined, 1], [true, 0], [10n, 9], [9, 10n], [{ valueOf: () => 4 }, 5],
];
const tests = {
  "if <": (a, b) => { if (a < b) return 1; return 0; },
  "if >": (a, b) => { if (a > b) return 1; return 0; },
  "if <=": (a, b) => { if (a <= b) return 1; return 0; },
  "if >=": (a, b) => { if (a >= b) return 1; return 0; },
  "if !<": (a, b) => { if (!(a < b)) return 1; return 0; },
  "if !>=": (a, b) => { if (!(a >= b)) return 1; return 0; },
  "value <": (a, b) => a < b,
  "value >": (a, b) => a > b,
  "value <=": (a, b) => a <= b,
  "value >=": (a, b) => a >= b,
  "kept": (a, b) => { const r = a < b; if (r) return r; return r; },
  "and": (a, b) => a < b && b > a,
  "or": (a, b) => a > b || a >= b,
  "ternary": (a, b) => (a <= b ? "le" : "not le"),
  "both": (a, b) => { let r = ""; if (a < b) r += "<"; else r += "!"; if (a >= b) r += ">="; return r; },
  "while": (a, b) => { let n = 0; while (a < b && n < 3) n++; return n; },
  "do": (a, b) => { let n = 0; do n++; while (a > b && n < 3); return n; },
};
for (let round = 0; round < 3; round++) {
  for (const [name, f] of Object.entries(tests)) out.push(name + " " + pairs.map(([a, b]) => f(a, b)).join());
}
// A branch over more than 255 bytes of code.
function far(a, b) {
  let n = 0;
  if (a < b) {
    n += a * 3; n ^= b; n += a * 5; n ^= b; n += a * 7; n ^= b; n += a * 9; n ^= b; n += a * 11; n ^= b;
    n += a * 3; n ^= b; n += a * 5; n ^= b; n += a * 7; n ^= b; n += a * 9; n ^= b; n += a * 11; n ^= b;
    n += a * 3; n ^= b; n += a * 5; n ^= b; n += a * 7; n ^= b; n += a * 9; n ^= b; n += a * 11; n ^= b;
    n += a * 3; n ^= b; n += a * 5; n ^= b; n += a * 7; n ^= b; n += a * 9; n ^= b; n += a * 11; n ^= b;
    n += a * 3; n ^= b; n += a * 5; n ^= b; n += a * 7; n ^= b; n += a * 9; n ^= b; n += a * 11; n ^= b;
  }
  return n;
}
out.push("far " + [far(1, 2), far(2, 1), far(2, 2), far(0.5, 1)].join());
let loops = 0;
for (let i = -5; i <= 5; i++) for (let j = 5; j > i; j--) loops += i >= j ? 100 : 1;
out.push("loops " + loops);
print(out.join("\n"));
