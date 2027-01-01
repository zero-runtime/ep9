// Queues: elements that go and come at the start of an array (shift, unshift, splice) inside of the hot loop that
// reads and writes them, for doubles, whole numbers, objects and holes. The start of the store moves then, and code
// that keeps its place over the call reads or writes the old one. 101 to 3,000 elements: small stores and large ones.
const filled = (length, of) => {
  const a = [];
  for (let i = 0; i < length; i++) a.push(of(i));
  return a;
};
const sum = (a) => {
  let s = 0;
  for (let i = 0; i < a.length; i++) s += a[i] === undefined ? 1000 : a[i];
  return s;
};

// The store moves in the middle of the loop that reads and writes it.
function decay(q, turns, every) {
  let s = 0;
  for (let t = 0; t < turns; t++) {
    for (let i = 0; i < q.length; i++) {
      q[i] = q[i] * 0.75 + i;
      if (i % every === 3) s += q.shift();
      s += q[i >> 1];
    }
    while (q.length < 101) q.unshift(s % 1000, t + 0.5);
  }
  return s;
}

// A walk over a grid of whole numbers, first in first out.
function walk(width, height) {
  const seen = new Uint8Array(width * height), next = [0];
  let steps = 0;
  seen[0] = 1;
  while (next.length > 0) {
    const at = next.shift();
    steps = (steps * 31 + at) | 0;
    const x = at % width;
    for (const to of [x > 0 ? at - 1 : -1, x < width - 1 ? at + 1 : -1, at - width, at + width]) {
      if (to >= 0 && to < seen.length && seen[to] === 0) {
        seen[to] = 1;
        next.push(to);
      }
    }
  }
  return steps;
}

// Jobs that go back to the end of the queue, and some to its front.
class Job {
  constructor(id, left) {
    this.id = id;
    this.left = left;
  }
  run() {
    this.left--;
    return this.id;
  }
}
function jobs(count) {
  const q = filled(count, (i) => new Job(i, 1 + (i % 4)));
  let out = 0;
  for (let n = 0; q.length > 0; n++) {
    const job = q.shift();
    out = (out * 33 + job.run()) | 0;
    if (job.left > 0) (n % 7 === 0 ? q.unshift(job) : q.push(job));
  }
  return out;
}

// splice near the start, in the middle and at the end, and the elements that it gives.
function cut(q, turns) {
  let s = 0;
  for (let t = 0; t < turns; t++) {
    const gone = q.splice(t % 5, 1 + (t % 3), t, t + 0.25);
    for (let i = 0; i < gone.length; i++) s += gone[i];
    if (t % 11 === 0) s += sum(q.splice(q.length >> 1, 2));
    if (t % 13 === 0) q.splice(-1, 1, s % 7);
    s += q[t % q.length];
  }
  return s + q.length;
}

for (const length of [101, 1000, 3000]) {
  console.log(length, 'decay', decay(filled(length, (i) => i + 0.5), 12, 40), decay(filled(length, (i) => i), 6, 9));
  console.log(length, 'jobs', jobs(length), 'cut', cut(filled(length, (i) => i), 4000), cut(filled(length, (i) => i / 2), 900));
  const holes = filled(length, (i) => i);
  for (let i = 5; i < length; i += 9) delete holes[i];
  let s = 0;
  for (let i = 0; i < length * 3; i++) {
    const v = holes.shift();
    s += v === undefined ? 1 : v;
    holes[holes.length] = i;
    s += holes[i % 7] ?? 2;
  }
  console.log(length, 'holes', s, holes.length, sum(holes));
}
console.log('walk', walk(90, 70), walk(300, 40));
