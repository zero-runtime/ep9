import { defineConfig } from 'vitest/config'
export default defineConfig({
  test: {
    include: ['t-*/**/*.test.ts'],
    reporters: ['default', './phase-reporter.mjs'],
    watch: false,
  },
})
