// JSON.stringify twin "small": the one-key answers of the HTTP bench rows HR2 and HR5
// (tools/bench/http/app.mjs), made fresh in each round. The cost of one call, not of the walk. It
// checks its own output.
let total = 0;
for (let i = 0; i < 200000; i++) {
  const a = JSON.stringify({ message: "Hello, World!" });
  const b = JSON.stringify({ id: "u" + (i & 63) });
  total = (total * 31 + a.length * 7 + b.length + b.charCodeAt(7)) % 1000003;
}
const want = 568666;
if (total !== want) throw new Error("t0-json-small: got " + total + ", want " + want);
print(total);
