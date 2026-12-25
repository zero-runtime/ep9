const a = Array.from({ length: 1e6 }, (_, i) => i); const u = new Uint8Array(3e7);
let t = Date.now(); for (let i = 0; i < 5; i++) console.log(a); const d1 = Date.now() - t;
t = Date.now(); console.log(u); const d2 = Date.now() - t;
process.stderr.write(`array 1e6 x5: ${d1} ms, Uint8Array 3e7: ${d2} ms\n`);
