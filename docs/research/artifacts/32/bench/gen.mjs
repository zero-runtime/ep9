// Generates 20 local modules + barrel + 100 test files.
import fs from 'node:fs'
import path from 'node:path'
const root = process.argv[2]
const src = path.join(root, 'src'), test = path.join(root, 'test')
fs.rmSync(src, { recursive: true, force: true }); fs.rmSync(test, { recursive: true, force: true })
fs.mkdirSync(src, { recursive: true }); fs.mkdirSync(test, { recursive: true })
const N = 20
for (let i = 0; i < N; i++) {
  const prev = i > 0 ? `import { f${i - 1}, C${i - 1} } from './m${i - 1}'\n` : ''
  let body = `import { z } from 'zod'
import { addDays, format, differenceInDays } from 'date-fns'
import semver from 'semver'
import YAML from 'yaml'
${prev}
export const schema${i} = z.object({ id: z.number().int(), name: z.string().min(1), tags: z.array(z.string()).default([]) })
export type T${i} = z.infer<typeof schema${i}>

export function f${i}(n: number): number {
  let acc = ${i}
  for (let k = 0; k < n; k++) acc = (acc * 31 + k) % 1000003
  return ${i > 0 ? `acc + f${i - 1}(Math.min(n, 3))` : 'acc'}
}

export function day${i}(base: Date): string {
  return format(addDays(base, ${i}), 'yyyy-MM-dd')
}

export function span${i}(a: Date, b: Date): number {
  return differenceInDays(b, a) + ${i}
}

export function ver${i}(v: string): string | null {
  return semver.inc(v, 'minor')
}

export function yaml${i}(obj: unknown): string {
  return YAML.stringify(obj)
}

export class C${i} ${i > 0 ? `extends C${i - 1} ` : ''}{
  ${i === 0 ? 'items: number[] = []' : ''}
  add${i}(x: number): this { (this as any).items.push(x * ${i + 1}); return this }
  sum${i}(): number { return (this as any).items.reduce((a: number, b: number) => a + b, 0) }
}
`
  // pad with some extra code so each module has a realistic size (~120 lines)
  for (let j = 0; j < 8; j++) {
    body += `
export function util${i}_${j}(xs: readonly number[]): { min: number; max: number; avg: number } {
  let min = Infinity, max = -Infinity, sum = 0
  for (const x of xs) { if (x < min) min = x; if (x > max) max = x; sum += x }
  return { min, max, avg: xs.length ? sum / xs.length : 0 }
}
`
  }
  fs.writeFileSync(path.join(src, `m${i}.ts`), body)
}
fs.writeFileSync(path.join(src, 'index.ts'), Array.from({ length: N }, (_, i) => `export * from './m${i}'`).join('\n') + '\n')
for (let t = 0; t < 100; t++) {
  const i = t % N
  fs.writeFileSync(path.join(test, `t${String(t).padStart(3, '0')}.test.ts`), `import { describe, it, expect } from 'vitest'
import * as lib from '../src/index'
import { z } from 'zod'
import { addDays, format } from 'date-fns'
import semver from 'semver'
import YAML from 'yaml'

describe('file ${t}', () => {
  it('schema', () => {
    expect(lib.schema${i}.parse({ id: ${t}, name: 'n' })).toEqual({ id: ${t}, name: 'n', tags: [] })
    expect(() => lib.schema${i}.parse({ id: 1.5, name: '' })).toThrow(z.ZodError)
  })
  it('math', () => {
    expect(lib.f${i}(100)).toBeGreaterThan(0)
    expect(lib.util${i}_3([1, 2, 3])).toEqual({ min: 1, max: 3, avg: 2 })
  })
  it('dates', () => {
    const base = new Date(2026, 0, 1)
    expect(lib.day${i}(base)).toBe(format(addDays(base, ${i}), 'yyyy-MM-dd'))
    expect(lib.span${i}(base, addDays(base, 10))).toBe(${10 + i})
  })
  it('semver + yaml', () => {
    expect(lib.ver${i}('1.2.3')).toBe(semver.inc('1.2.3', 'minor'))
    expect(YAML.parse(lib.yaml${i}({ a: ${t} }))).toEqual({ a: ${t} })
  })
  it('class', () => {
    const c = new lib.C${i}()
    c.add${i}(1).add${i}(2)
    expect(c.sum${i}()).toBe(${3 * (i + 1)})
  })
})
`)
}
console.log('generated')
