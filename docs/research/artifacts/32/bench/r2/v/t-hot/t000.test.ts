import { it, expect } from 'vitest'
import { hot } from '../src/hot'
it('hot 0', () => { expect(hot(200000)).toBeGreaterThan(0) })
