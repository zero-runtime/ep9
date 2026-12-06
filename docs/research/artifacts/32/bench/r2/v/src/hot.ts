export function hot(n: number): number {
  const xs: { a: number; b: string }[] = []
  for (let i = 0; i < n; i++) xs.push({ a: i, b: 'k' + (i % 97) })
  let acc = 0
  const m = new Map<string, number>()
  for (const x of xs) { acc = (acc + x.a * 31) % 1000003; m.set(x.b, (m.get(x.b) ?? 0) + 1) }
  return acc + m.size
}
