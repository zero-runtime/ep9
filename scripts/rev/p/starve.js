// an ordinary loop whose time is in builtins
const how = process.argv[2]; const end = Date.now() + 15000; let n = 0, s = 0;
const holes = []; holes.length = 200000; holes[199999] = 1;
const big = Array.from({ length: 30000 }, (_, i) => ({ id: i, name: 'n' + i }));
const text = JSON.stringify(big);
const px = new Proxy([], { });
while (Date.now() < end) {
  n++;
  if (how === 'holes') s += holes.indexOf(1);
  else if (how === 'stringify') s += JSON.stringify(big).length;
  else if (how === 'parse') s += JSON.parse(text).length;
  else if (how === 'sort') s += big.map((x) => x.id).sort().length;
  else if (how === 'keys') s += Object.keys(holes).length;
  else if (how === 'join') s += holes.join('').length;
  else if (how === 'cb') { [1, 2, 3].forEach((x) => { s += x; }); s += holes.indexOf(1); }
}
console.log('n', n);
