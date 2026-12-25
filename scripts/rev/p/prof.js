function deep(n) { if (n) return deep(n - 1); let k = 0; for (let i = 0; i < 3; i++) { k += i; } return k; }
const D = +process.argv[2]; console.log(deep(D));
