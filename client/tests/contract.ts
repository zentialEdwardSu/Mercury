import type { Page } from '@playwright/test'
import type { Action, Snapshot } from '../src/model'

const base: Snapshot = {
  name: '我的手机',
  android: true,
  files: [],
  history: [],
  peers: [
    { id: 'abc025-01', name: '书房电脑', online: true, paired: true, auto: false },
    { id: 'def926-02', name: 'Kindle Scribe', online: true, paired: true, auto: false },
    { id: 'b23576-03', name: '客厅平板', online: true, paired: false, auto: false },
  ],
}

export const files = [
  { id: 'note-1', name: '阅读笔记.pdf', size: 4800000 },
  { id: 'note-2', name: '旅行手记.pdf', size: 1200000 },
  { id: 'note-3', name: '书单.txt', size: 12000 },
]

interface Driver {
  permissions?: boolean
  pickedFolder?: string
  openAfter?: boolean
  customFolder?: string
  snapshot: Snapshot
  requests: Action[]
  windowActions: string[]
  maximized: boolean
  drag: (action: string, paths: string[]) => void
}

declare global {
  interface Window { driver: Driver }
}

// Test-only boundary. Inject the bridge before importing the same React app
// as the desktop and Android webviews. The production bundle has no fixtures.
export async function launch(page: Page, override: Partial<Snapshot> = {}) {
  // Fulfil from the exact release files and avoid opening a listening port.
  await page.route('**/*', async route => {
    const url = new URL(route.request().url())
    if (url.origin !== 'http://mercury.test') return route.abort()
    if (url.pathname === '/') return route.fulfill({ path: 'dist/index.html' })
    if (/^\/assets\/[a-zA-Z0-9_-]+\.(js|css)$/.test(url.pathname)) {
      return route.fulfill({ path: 'dist' + url.pathname })
    }
    return route.abort()
  })
  await page.addInitScript(({ initial, files }) => {
    const callbacks: Array<(event: unknown) => void> = []
    const listeners = new Map<string, number>()
    window.driver = {
      requests: [],
      windowActions: [],
      maximized: false,
      snapshot: initial,
      drag(action, paths) {
        const event = 'tauri://drag-' + action
        callbacks[listeners.get(event)!]({ event, payload: { position: { x: 0, y: 0 }, paths } })
      },
    }
    Object.assign(window, {
      isTauri: true,
      __TAURI_INTERNALS__: {
        metadata: { currentWindow: { label: 'main' }, currentWebview: { label: 'main' } },
        transformCallback: (cb: (event: unknown) => void) => callbacks.push(cb) - 1,
        async invoke(command: string, args: { action: string; data: object; event: string; handler: number }) {
          if (command === 'plugin:event|listen') {
            listeners.set(args.event, args.handler)
            return args.handler
          }
          if (command.startsWith('plugin:window|')) {
            const action = command.slice('plugin:window|'.length)
            const driver = window.driver
            if (action === 'is_maximized') return driver.maximized
            driver.windowActions.push(action)
            if (action === 'toggle_maximize') {
              driver.maximized = !driver.maximized
              window.dispatchEvent(new Event('resize'))
            }
            return
          }
          if (command === 'preferences') {
            if (args.action === 'grant') window.driver.permissions = true
            if (!window.driver.snapshot.android) {
              const driver = window.driver
              if (args.action === 'enableOpen' || args.action === 'disableOpen') driver.openAfter = args.action === 'enableOpen'
              if (args.action === 'pickInbox' && driver.pickedFolder) driver.customFolder = driver.pickedFolder
              if (args.action === 'resetInbox') delete driver.customFolder
              return { version: '1.1.5', inbox: driver.customFolder ?? 'C:\\Users\\Alex\\Downloads\\Mercury',
                customInbox: !!driver.customFolder, openAfter: !!driver.openAfter }
            }
            return { version: '1.1.5', missing: window.driver.permissions ? [] : ['通知', '附近设备'] }
          }
          if (command !== 'mercury') throw new Error('unknown command')
          const request = { action: args.action, ...args.data } as Action
          const state = window.driver.snapshot
          if (request.action !== 'snapshot') window.driver.requests.push(request)
          switch (request.action) {
            case 'pick': state.files = files.slice(0, state.files.length + 1); break
            case 'add': state.files = files.slice(0, request.paths.length); break
            case 'remove': state.files = state.files.filter(f => f.id !== request.id); break
            case 'rename': state.name = request.name; break
            case 'auto': state.peers.find(p => p.id === request.id)!.auto = request.value; break
            case 'forget': state.peers = state.peers.filter(p => p.id !== request.id); break
            case 'deleteReceived': {
              const entry = state.history.find(r => r.id === request.id)!
              entry.status = '已删除'; entry.deletable = false
              break
            }
            case 'clear': state.history = []; break
            case 'dismiss': state.error = null; break
            case 'cancel': state.active = null; state.busy = false; break
            case 'pair':
              state.prompt = { kind: 'code', id: 'pair', code: '123456', message: '在客厅平板上输入' }
              break
            case 'respond':
              if (state.prompt?.kind === 'pin' && request.value === '001234') state.peers[2].paired = true
              state.prompt = null
              break
            case 'send':
              state.active = {
                name: state.files[0].name, bytes: 2400000, size: 4800000,
                peer: state.peers.find(p => p.id === request.id)!.name,
                incoming: false, index: 1, count: state.files.length,
              }
              break
          }
          return structuredClone(state)
        },
      },
    })
  }, { initial: { ...base, ...override }, files })
  await page.goto('/')
  await page.getByRole('button', { name: /修改本机名称/ }).waitFor()
}
