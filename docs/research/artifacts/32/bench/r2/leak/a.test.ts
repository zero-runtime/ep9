import { test, expect, mock, spyOn, vi, setSystemTime } from 'bun:test'
import { state } from './shared'
test('A writes leaks', async () => {
  (globalThis as any).__leak = 'from A'
  ;(Array.prototype as any).__leakProto = 'from A'
  state.count++
  process.env.R2_LEAK = 'from A'
  mock.module('./target', () => ({ hello: () => 'MOCK_A' }))
  const m = await import('./target')
  expect(m.hello()).toBe('MOCK_A')
  spyOn(Math, 'random').mockReturnValue(0.5)
  vi.useFakeTimers()
  setSystemTime(new Date('2001-01-01T00:00:00Z'))
  ;(globalThis as any).__timerFired = []
  setTimeout(() => { (globalThis as any).__timerFired?.push('A timer') ; console.log('A timer fired in later file') }, 30)
})
