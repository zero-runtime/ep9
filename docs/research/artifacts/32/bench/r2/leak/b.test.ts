import { test, expect } from 'bun:test'
import { state } from './shared'
import { hello } from './target'
test('B observes', async () => {
  vi_real: {
    const out = {
      globalProp: (globalThis as any).__leak ?? null,
      protoPatch: ([] as any).__leakProto ?? null,
      sharedModuleCount: state.count,
      envVar: process.env.R2_LEAK ?? null,
      staticImportOfMockedModule: hello(),
      mathRandomSpied: Math.random() === 0.5,
      dateNowYear: new Date().getUTCFullYear(),
    }
    console.log('B-OBS ' + JSON.stringify(out))
  }
  await new Promise(r => globalThis.setTimeout ? r(0) : r(0))
})
