import { defineConfig } from '@playwright/test'

export default defineConfig({
  testDir: './tests',
  outputDir: './target/playwright',
  workers: 2,
  use: {
    locale: 'zh-CN',
    baseURL: 'http://mercury.test',
    viewport: { width: 950, height: 692 },
    channel: process.platform === 'win32' ? 'chrome' : undefined,
    reducedMotion: 'reduce',
  },
})
