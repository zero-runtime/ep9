import { defineConfig } from 'vitest/config'
export default defineConfig({
  test: {
    include: ['test/**/*.test.ts'],
    reporters: ['default', './phase-reporter.mjs'],
    watch: false,
  },
})
