export function work(n) { let x = 1; for (let i = 1; i < n; i++) x = (x * 31 + i) % 1000003; return x; }
