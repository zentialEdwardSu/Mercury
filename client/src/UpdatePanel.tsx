import { useEffect, useState, useSyncExternalStore } from 'react'
import { invoke, isTauri } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { useLanguage } from './i18n'
import { messages } from './messages'
import { Icon } from './Icons'
import './update.css'

type Offer = { version: string; size: number; notes: string }
type Status = { automatic: boolean; offer: Offer | null; ready: boolean; development?: boolean }
type Action = 'status' | 'check' | 'auto' | 'enable' | 'disable' | 'download' | 'install'
type Snapshot = Status & {
  action?: Action
  checked: boolean
  problem?: string
  progress: number
  started?: boolean
}

// Keep a single subscription across settings, window focus changes and incoming
// transfers that take the user back to the transfer view during a download.
let current: Snapshot = { automatic: true, offer: null, ready: false, checked: false, progress: 0 }
const subscribers = new Set<() => void>()
function subscribe(fn: () => void) {
  subscribers.add(fn)
  return () => { subscribers.delete(fn) }
}
const snapshot = () => current

// Display git-cliff notes as plain text. Keep short commit and PR references
// without rendering HTML or sending release-provided URLs to the OS.
function releaseNotes(notes: string) {
  return notes.replace(/^#{2,3} +/gm, '').replace(/\*\*/g, '')
    .replace(/\[([^\]\n]+)\]\(https:\/\/github\.com\/zentialEdwardSu\/Mercury\/(?:commit|pull)\/[a-f0-9]+\)/g, '$1')
}

function change(patch: Partial<Snapshot>) {
  current = { ...current, ...patch }
  subscribers.forEach(notify => notify())
}

async function request(action: Action) {
  if (current.action || !isTauri()) return
  change({ action, problem: undefined, progress: 0, started: false })
  try {
    const result = await invoke<Status | Pick<Status, 'automatic'>>('update', { action, version: current.offer?.version ?? null })
    const checked = current.checked || action === 'check' || (action === 'auto' && result.automatic)
    change({ ...result, checked, started: action === 'install' })
  } catch (error) {
    const problem = typeof error === 'string' ? error : 'failed'
    const reset = ['integrity', 'signature', 'stale'].includes(problem)
    change({ problem, ready: current.ready && !reset })
  } finally {
    change({ action: undefined })
  }
}

export function useUpdateNotice() {
  const state = useSyncExternalStore(subscribe, snapshot)
  useEffect(() => {
    if (!isTauri()) return
    const pending = listen<number>('mercury-update-progress', event => {
      if (current.action === 'download' && Number.isFinite(event.payload)) {
        change({ progress: Math.min(100, Math.max(0, event.payload)) })
      }
    })
    let stopped = false
    let last = 0
    const interval = 12 * 60 * 60 * 1000
    function check() {
      if (stopped || document.hidden || current.action || current.ready ||
          !current.automatic || Date.now() - last < interval) return
      last = Date.now()
      void request('auto')
    }
    void request('status').then(check)
    const timer = window.setInterval(check, interval)
    document.addEventListener('visibilitychange', check)
    return () => {
      stopped = true
      document.removeEventListener('visibilitychange', check)
      window.clearInterval(timer)
      void pending.then(unlisten => unlisten()).catch(() => {})
    }
  }, [])
  return !!state.offer
}

export function UpdatePanel({ android }: { android: boolean }) {
  const { t, message } = useLanguage()
  const { automatic, checked, offer, ready, progress, action, problem, started, development } =
    useSyncExternalStore(subscribe, snapshot)
  const [open, setOpen] = useState(false)
  if (development) return <div className="pref-row">{t('updates')}<span>{t('update_development')}</span></div>
  const label = action === 'check' || action === 'auto' ? t('update_checking')
    : offer ? t('update_available', offer.version)
    : checked && !problem ? t('update_latest')
    : automatic ? t('update_automatic') : t('update_manual')
  return <>
    <button className="pref-row" aria-expanded={open} onClick={() => setOpen(!open)}>
      {t('updates')}<span aria-live="polite">{label}<Icon name="fold" /></span>
    </button>
    {open && <div className="pref-detail update-panel">
      <button className="pref-row option" role="switch" aria-checked={automatic}
        disabled={!!action} onClick={() => void request(automatic ? 'disable' : 'enable')}>
        {t('update_auto')}<span />
      </button>
      {offer && <>
        {offer.notes && <div className="update-notes" lang="en" tabIndex={0}>{releaseNotes(offer.notes)}</div>}
        {action === 'download' && <div className="update-progress">
          <progress max={100} value={progress} aria-label={t('update_download')} />
          <span className="measure">{progress}%</span>
        </div>}
        {ready && !problem && <div role="status" className="update-verified">
          {started && android ? t('update_started') : t('update_ready')}
        </div>}
      </>}
      {problem && <div role="alert" className="alert">{Object.hasOwn(messages, 'update_' + problem) ? message('update_' + problem) : t('update_failed')}</div>}
      <div className="update-actions">
        <button disabled={!!action} onClick={() => void request('check')}>{t('update_check')}</button>
        {offer && <>
          <button onClick={() => setOpen(false)}>{t('update_later')}</button>
          <button disabled={!!action} className="grant" onClick={() => void request(ready ? 'install' : 'download')}>
            {action === 'install' ? t('update_installing')
              : ready ? t(android ? 'update_install' : 'update_restart')
              : t('update_download') + ' · ' + (offer.size / 1048576).toFixed(1) + ' MiB'}
          </button>
        </>}
      </div>
    </div>}
  </>
}
