import type { Page } from '@playwright/test'
import type { Action, RunningTransfer, Snapshot } from '../src/model'

const base: Snapshot = {
  tasks: [],
  completions: [],
  name: '我的手机',
  android: true,
  files: [],
  history: [],
  peers: [
    { id: 'abc025-01', name: '书房电脑', online: true, paired: true, auto: false },
    { id: 'def926-02', name: 'Kindle Scribe', kindle: true, online: true, paired: true, auto: false },
    { id: 'b23576-03', name: '客厅平板', online: true, paired: false, auto: false },
  ],
}

export const files = [
  { id: 'note-1', name: '阅读笔记.pdf', size: 4800000 },
  { id: 'note-2', name: '旅行手记.pdf', size: 1200000 },
  { id: 'note-3', name: '书单.txt', size: 12000 },
]

interface Driver {
  updateActions: string[]
  updateAvailable?: boolean
  updateReady?: boolean
  updateError?: string
  exportResult?: 'cancel' | 'fail'
  running(): RunningTransfer
  failedReads: number
  holdAction?: Action['action']
  rejectAction?: Action['action']
  releaseAction?: () => void
  permissions?: boolean
  pickedFolder?: string
  openAfter?: boolean
  customFolder?: string
  snapshot: Snapshot
  snapshotReads: number
  holdNextSnapshot?: boolean
  releaseSnapshot?: () => void
  requests: Action[]
  windowActions: string[]
  maximized: boolean
  drag: (action: string, paths: string[]) => void
  notify: () => void
}

declare global {
  interface Window { driver: Driver }
}

// Test-only boundary. Inject the bridge before importing the same React app
// as the desktop and Android webviews. The production bundle has no fixtures.
export async function launch(page: Page, override: Partial<Snapshot> = {}, failSubscription = false) {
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
  await page.addInitScript(({ initial, files, failSubscription }) => {
    const callbacks: Array<(event: unknown) => void> = []
    const listeners = new Map<string, number>()
    let revision = 0
    window.driver = {
      updateActions: [],
      requests: [],
      windowActions: [],
      maximized: false,
      snapshot: initial,
      running() {
        if (!this.snapshot.tasks.length) throw new Error('Expected a running operation')
        return this.snapshot.tasks[0]
      },
      failedReads: 0,
      snapshotReads: 0,
      notify() {
        const event = 'mercury-change'
        const id = listeners.get(event)
        if (id !== undefined) callbacks[id]({ event, id, payload: ++revision })
      },
      drag(action, paths) {
        const event = 'tauri://drag-' + action
        callbacks[listeners.get(event)!]({ event, payload: { position: { x: 0, y: 0 }, paths } })
        if (action === 'drop' && !this.snapshot.prompt && paths.length) {
          this.snapshot.files = files.slice(0, paths.length)
          this.notify()
        }
      },
    }
    Object.assign(window, {
      isTauri: true,
      __TAURI_EVENT_PLUGIN_INTERNALS__: { unregisterListener: () => {} },
      __TAURI_INTERNALS__: {
        metadata: { currentWindow: { label: 'main' }, currentWebview: { label: 'main' } },
        transformCallback: (cb: (event: unknown) => void) => callbacks.push(cb) - 1,
        async invoke(command: string, args: { preference?: string; action: string; data: object; event: string; handler: number }) {
          if (command === 'plugin:event|listen') {
            if (failSubscription && args.event === 'mercury-change') {
              failSubscription = false
              throw new Error('registration failed')
            }
            listeners.set(args.event, args.handler)
            return args.handler
          }
          if (command === 'plugin:event|unlisten') {
            listeners.delete(args.event)
            return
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
          const log = JSON.parse(localStorage.getItem('test-journal') ?? '{"enabled":false,"entries":[]}')
          if (command === 'diagnostics') {
            if (args.action === 'enable') log.enabled = true
            if (args.action === 'disable') log.enabled = false
            if (args.action === 'clear') log.entries = []
            if (args.action === 'export') {
              if (window.driver.exportResult === 'fail') throw 'log_write_short'
              return { saved: window.driver.exportResult !== 'cancel', records: log.entries.length }
            }
            localStorage.setItem('test-journal', JSON.stringify(log))
            return { ...log, limit: 500, storageError: false }
          }
          if (command === 'language') {
            if (args.preference) localStorage.setItem('test-language', args.preference)
            const preference = localStorage.getItem('test-language') ?? 'system'
            const system = navigator.language.startsWith('zh') ? 'zh-CN' : 'en'
            return { preference, language: preference === 'system' ? system : preference }
          }
          if (command === 'update') {
            const driver = window.driver
            driver.updateActions.push(args.action)
            if (localStorage.getItem('test-dev')) {
              return { automatic: false, development: true, ready: false, offer: null }
            }
            if (driver.updateError) throw driver.updateError
            if (args.action === 'enable' || args.action === 'disable') {
              localStorage.setItem('test-auto', String(args.action === 'enable'))
            }
            if (args.action === 'download') driver.updateReady = true
            return {
              automatic: localStorage.getItem('test-auto') !== 'false',
              offer: driver.updateAvailable ? { version: '1.2.0', size: 3145728,
                notes: '## Mercury v1.2.0\n### Fixes\n- **client** - Improve file transfers ([deadbee](https://github.com/zentialEdwardSu/Mercury/commit/deadbeef))' } : null,
              ready: !!driver.updateReady,
            }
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
            return { version: '1.1.5', missing: window.driver.permissions ? [] : ['notifications', 'nearby'] }
          }
          if (command !== 'mercury') throw new Error('unknown command')
          const request = { action: args.action, ...args.data } as Action
          const state = window.driver.snapshot
          if (request.action !== 'snapshot') window.driver.requests.push(request)
          if (request.action === window.driver.rejectAction) {
            delete window.driver.rejectAction
            throw new Error('action_failed')
          }
          switch (request.action) {
            case 'pick':
              state.files = files.slice(0, state.files.length + 1)
              break
            case 'pickFolder':
              state.files.push({ id: 'folder', name: '旅行/照片/01.jpg', size: 400 })
              break
            case 'addContent':
              state.files.push({ id: 'content-' + revision, name: 'image' in request ? 'paste.png' : 'paste.txt',
                size: 48 })
              break
            case 'remove': state.files = state.files.filter(f => f.id !== request.id); break
            case 'rename': state.name = request.name; break
            case 'setMiShare': state.miShare = request.value ? 'on' : 'off'; break
            case 'auto': state.peers.find(p => p.id === request.id)!.auto = request.value; break
            case 'forget': {
              const peer = state.peers.find(p => p.id === request.id)!
              peer.forgetPending = true
              peer.auto = false
              break
            }
            case 'deleteReceived': {
              const entry = state.history.find(r => r.id === request.id)!
              entry.status = 'deleted'; entry.deletable = false
              break
            }
            case 'clear': state.history = []; break
            case 'dismiss': state.error = null; break
            case 'pause':
            case 'resume':
            case 'retry': {
              const task = state.tasks.find(t => t.id === request.id)!
              task.canResume = request.action === 'pause'
              task.canPause = !task.canResume
              task.canRetry = false
              task.active!.phase = task.canResume ? 'paused' : task.active!.incoming ? 'receiving' : 'sending'
              break
            }
            case 'cancel':
              state.tasks = state.tasks.filter(t => t.id !== request.id || !t.canCancel)
              break
            case 'dismissCompletion':
              state.completions = state.completions.filter(item => item.id !== request.id)
              break
            case 'invite':
              state.tasks.push({ id: request.id, stage: 'inviting', active: null, canCancel: true })
              break
            case 'endSession':
              state.peers.find(peer => peer.id === request.id)!.temporary = false
              break
            case 'upgradeRoute': {
              const peer = state.peers.find(p => p.id === request.id)
              if (peer) {
                peer.route = request.path
                peer.carrier = 'quic'
                peer.upgradeCandidates = []
              }
              for (const task of state.tasks) {
                if (task.peerId === request.id) {
                  task.route = request.path
                  task.carrier = 'quic'
                  task.upgradeCandidates = []
                }
              }
              break
            }
            case 'pair':
              if (log.enabled) {
                log.entries.unshift({ seq: 1, time: Date.now(), level: 'info', message: 'Pairing started' })
                localStorage.setItem('test-journal', JSON.stringify(log))
              }
              state.prompt = { kind: 'code', id: 'pair', code: '123456', message: '在客厅平板上输入' }
              break
            case 'respond':
              if (state.prompt?.id !== request.id) throw new Error('request_invalid')
              if (state.prompt?.kind === 'pin' && request.value === '001234') state.peers[2].paired = true
              state.prompt = null
              break
            case 'send':
              state.tasks.push({ id: 'send-' + revision, stage: 'sending', canCancel: true, canPause: true, active: {
                name: state.files[0].name, bytes: 2400000, size: 4800000,
                peer: state.peers.find(p => p.id === request.id)!.name,
                incoming: false, index: 1, count: state.files.length, phase: 'sending',
              } })
              break
          }
          const result = { ...structuredClone(state), revision: ++revision }
          if (window.driver.holdAction === request.action) {
            delete window.driver.holdAction
            await new Promise<void>(resolve => { window.driver.releaseAction = resolve })
          }
          if (request.action === 'snapshot') {
            window.driver.snapshotReads++
            if (window.driver.failedReads > 0) {
              window.driver.failedReads--
              throw new Error('read_failed')
            }
            if (window.driver.holdNextSnapshot) {
              window.driver.holdNextSnapshot = false
              await new Promise<void>(resolve => { window.driver.releaseSnapshot = resolve })
            }
          }
          return result
        },
      },
    })
  }, { initial: { ...base, ...override }, files, failSubscription })
  await page.goto('/')
  await page.getByRole('button', { name: /修改本机名称|Rename device/ }).waitFor()
}
