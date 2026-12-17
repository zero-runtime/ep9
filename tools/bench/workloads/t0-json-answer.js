// JSON.stringify twin "answer" (JSON-KEY-FAST, JSON-NUM-DIRECT): one web answer of about 1 KB,
// made fresh in each round: 22 top keys, a nested object, an array of strings and 3 items whose
// prices are from 16 fixed prices. It checks its own output.
const PRICES = [19.99, 5.49, 120.5, 0.99, 14.25, 8.75, 33.1, 249.95, 2.5, 61.3, 7.07, 99.9, 45.45, 12.8, 3.33, 1080.01];

function answer(i) {
  return {
    id: i,
    uuid: "5f2b7c1e-9a4d-4c55-8c37-0d6f1b2a" + (1000 + (i & 1023)),
    status: "shipped",
    customer: { id: 7000 + (i & 255), name: "Ada Lovelace", email: "ada@example.com", verified: true, address: { street: "12 St James's Square", city: "London", zip: "SW1Y 4JH", country: "GB" } },
    currency: "EUR",
    createdAt: "2026-12-17T10:15:30.000Z",
    updatedAt: "2026-12-17T11:20:45.000Z",
    deletedAt: null,
    total: PRICES[i & 15],
    tax: PRICES[(i + 5) & 15],
    discount: 0,
    itemCount: 3,
    paid: true,
    gift: false,
    channel: "web",
    locale: "en-GB",
    version: 12,
    etag: "W/a1b2c3d4",
    notes: "Leave the parcel at the back door and ring the bell twice, the dog is friendly and likes books",
    tags: ["new", "priority", "fragile", "insured"],
    items: [
      { sku: "BK-" + (i & 511), title: "Analytical Engine", quantity: 1 + (i & 3), price: PRICES[(i * 3) & 15], inStock: true },
      { sku: "PN-" + (i & 255), title: "Pencil \"HB\"", quantity: 12, price: PRICES[(i * 7) & 15], inStock: true },
      { sku: "NB-" + (i & 127), title: "Notebook A5", quantity: 2, price: PRICES[(i + 9) & 15], inStock: false },
    ],
    self: "/v1/orders/" + i + "?expand=customer,items",
  };
}

let total = 0;
for (let i = 0; i < 20000; i++) {
  const s = JSON.stringify(answer(i));
  total = (total * 31 + s.length * 7 + s.charCodeAt(i % s.length)) % 1000003;
}
const want = 945857;
if (total !== want) throw new Error("t0-json-answer: got " + total + ", want " + want);
print(total);
