import { test } from 'bun:test'
import fs from 'node:fs'
import path from 'node:path'
test('D observes builtins', async () => {
  console.log('D-OBS ' + JSON.stringify({ fsProp: (fs as any).__r2patched ?? null, pathJoin: path.join('a', 'b') }))
  await new Promise(r => setTimeout(r, 120))
})
