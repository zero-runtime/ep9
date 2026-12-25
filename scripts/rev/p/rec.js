const D = +process.argv[2];
function walk(n) {
  if (n === 0) return 0;
  return walk(n - 1) + 1;
}
let r; try { r = walk(D); } catch (e) { r = e.name; }
console.log(r);
let d = 0; (function over() { d++; over(); }).call === 0; try { (function over() { d++; over(); })(); } catch {} process.stderr.write('depth ' + d + '\n');
