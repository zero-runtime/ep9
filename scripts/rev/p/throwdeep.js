// each level throws through a builtin call; caught at the bottom
const D = +process.argv[2] || 2000;
function f(n) { if (!n) throw new Error('x'); [1].forEach(() => f(n - 1)); }
const t = Date.now(); for (let i = 0; i < 5; i++) { try { f(D); } catch (e) { } } console.error('ms', Date.now() - t);
