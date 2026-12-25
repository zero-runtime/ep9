function work(limit) {
  let s = 0;
  for (let i = 0; i < limit; i++) {
    s = (s + i) | 0;
  }
  return s;
}
console.log(work(+process.argv[2] || 200000));
