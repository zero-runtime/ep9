// How many steps each point of a 600 x 400 picture needs. Only double arithmetic and branches.
const ROUNDS = 5;
const WIDTH = 600;
const HEIGHT = 400;
const LIMIT = 1000;

function steps(cr: number, ci: number): number {
  let zr = 0;
  let zi = 0;
  let n = 0;
  while (n < LIMIT) {
    const r2 = zr * zr;
    const i2 = zi * zi;
    if (r2 + i2 > 4) {
      break;
    }
    zi = 2 * zr * zi + ci;
    zr = r2 - i2 + cr;
    n++;
  }
  return n;
}

function picture(shift: number): number {
  let hash = 0;
  for (let y = 0; y < HEIGHT; y++) {
    const ci = (y * 2) / HEIGHT - 1;
    for (let x = 0; x < WIDTH; x++) {
      const cr = (x * 3) / WIDTH - 2 + shift;
      hash = (hash * 31 + steps(cr, ci)) | 0;
    }
  }
  return hash;
}

for (let round = 0; round < ROUNDS; round++) {
  const start = performance.now();
  const result = picture(round * 0.001);
  const end = performance.now();
  console.log("time " + round + " " + (end - start).toFixed(4));
  console.log("result " + round + " " + result);
}
