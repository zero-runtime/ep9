import { test } from 'bun:test'
import fs from 'node:fs'
import path from 'node:path'
test('C patches builtins', () => {
  (fs as any).__r2patched = 'from C'
  ;(path as any).join = () => 'PATCHED'
  setTimeout(() => console.log('C-TIMER fired after C ended'), 50)
})
