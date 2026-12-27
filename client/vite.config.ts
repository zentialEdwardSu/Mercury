import { defineConfig } from 'vite'
import react from '@vitejs/plugin-react'

const host = process.env.TAURI_DEV_HOST

export default defineConfig({
  define: { __MERCURY_DEV__: JSON.stringify(process.env.MERCURY_DISTRIBUTION !== '1') },
  plugins: [react()],
  clearScreen: false,
  server: {
    host: host || 'localhost',
    port: 1420,
    strictPort: true,
    hmr: host ? { protocol: 'ws', host, port: 1421 } : undefined,
    watch: { ignored: ['**/src-tauri/**'] },
  },
  build: { target: 'chrome100' },
})
