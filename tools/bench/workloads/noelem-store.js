// No-elements fuse twins "noelem-store" and "noelem-store-proxy" (E1 NOELEM-SCOPED): keyed
// stores and reads that meet a missing element: appends `r[i] = v`, hole fills from the end, a
// hash table with open slots (reads of holes and `k in t`), and indexed stores on a plain
// object. It checks its output.
//
// The 2 files differ in one line, the one that sets `roots`. Both make the 3 proxies of the
// JetStream 3 driver and both build `globalThis.JetStream`. In the -proxy file the proxies are
// the prototypes of its 3 objects, as in the driver, so a Proxy is a prototype in this realm; in
// the other file those prototypes are null. No object of the work has a Proxy on its chain.
const throwOnAccess = (name) =>
  new Proxy(
    {},
    {
      get(target, property) {
        throw new Error(name + "." + String(property) + " is not defined.");
      },
    },
  );
const proxies = [throwOnAccess("JetStream"), throwOnAccess("JetStream.preload"), throwOnAccess("JetStream.resources")];
const roots = [null, null, null];
globalThis.JetStream = {
  __proto__: roots[0],
  preload: { __proto__: roots[1] },
  resources: { __proto__: roots[2] },
};

function appends(n) {
  const r = [];
  for (let i = 0; i < n; i++) r[i] = i * 3;
  let s = 0;
  for (let i = 0; i < n; i += 7) s += r[i];
  return s + r.length;
}

function fillFromEnd(n) {
  const r = new Array(n);
  for (let i = n - 1; i >= 0; i--) r[i] = i ^ 5;
  let s = 0;
  for (let i = 0; i < n; i += 5) s += r[i];
  return s;
}

function hashTable(n, size) {
  const t = new Array(size);
  let probes = 0;
  for (let i = 0; i < n; i++) {
    const key = (i * 2654435) % 1000003;
    let at = key % size;
    while (t[at] !== undefined) {
      at = (at + 1) % size;
      probes++;
    }
    t[at] = key;
  }
  let open = 0;
  for (let k = 0; k < size; k++) if (!(k in t)) open++;
  let found = 0;
  for (let q = 0; q < n * 2; q++) {
    const key = (q * 2654435) % 1000003;
    let at = key % size;
    for (let v = t[at]; v !== undefined && v !== key; v = t[at]) at = (at + 1) % size;
    if (t[at] === key) found++;
  }
  return probes + open * 3 + found * 7;
}

function plainObject(n) {
  const o = {};
  for (let i = 0; i < n; i++) o[i] = i + 1;
  let s = 0;
  for (let i = 0; i < n; i += 3) s += o[i];
  return s;
}

let total = 0;
for (let r = 0; r < 20; r++) {
  total = (total * 31 + appends(2000 + r)) % 1000003;
  total = (total * 31 + fillFromEnd(2000 + r)) % 1000003;
  total = (total * 31 + hashTable(700 + r, 2048)) % 1000003;
  total = (total * 31 + plainObject(500 + r)) % 1000003;
}
const want = 565943;
if (total !== want) throw new Error("noelem-store: got " + total + ", want " + want);
print(total);
