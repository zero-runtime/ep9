// T0 kernel "private-fresh" (E8 PRIVATE-NAME-IC): the cost of a bad case of the private-name cache.
// Each iteration evaluates its class again, so its 8 private names and the shapes of its object are
// new. Each of the 24 private accesses (8 adds, 8 reads, 8 writes) runs one time for its name: it
// misses the stub cache and fills an entry that no later access reads. t0-private.js is the good
// case (no class is evaluated in its loop). This is no upper limit. It checks its own output.
function make() {
  return class {
    #a = 1;
    #b = 2;
    #c = 3;
    #d = 4;
    #e = 5;
    #f = 6;
    #g = 7;
    #h = 8;
    sum() {
      return this.#a + this.#b + this.#c + this.#d + this.#e + this.#f + this.#g + this.#h;
    }
    set(k) {
      this.#a = k;
      this.#b = k + 1;
      this.#c = k + 2;
      this.#d = k + 3;
      this.#e = k + 4;
      this.#f = k + 5;
      this.#g = k + 6;
      this.#h = k + 7;
      return k;
    }
  };
}

function run(n) {
  let s = 0;
  for (let i = 0; i < n; i++) {
    const o = new (make())();
    s = (s * 3 + o.sum() + o.set(i & 63)) % 1000003;
  }
  return s;
}

let total = 0;
for (let r = 0; r < 4; r++) total = (total * 31 + run(5000 + r)) % 1000003;
const want = 891493;
if (total !== want) throw new Error("t0-private-fresh: got " + total + ", want " + want);
print(total);
