import { useLanguage } from './i18n'
import { useCallback, useEffect, useRef, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { Icon } from './Icons'
import { fileSize } from './model'

type Entry = {
  seq: number; time: number; level: 'info' | 'success' | 'warning' | 'error'; message: string
  task?: number; elapsedMs?: number; bytes?: number; size?: number
  index?: number; count?: number; attempt?: number
  detail?: string
  failure?: {
    source: string; message: string; debug?: string; causes?: string[]
    ioKind?: string; osCode?: number; peerCode?: number
  }
}
type Log = { enabled: boolean; entries: Entry[]; storageError: boolean; limit: number }
type Action = 'enable' | 'disable' | 'export' | 'clear'
const level = { info: 'Info', warning: 'Warning', error: 'Error', success: 'Success' }
const time = new Intl.DateTimeFormat('en-GB', {
  month: '2-digit', day: '2-digit', hour: '2-digit', minute: '2-digit', second: '2-digit',
  fractionalSecondDigits: 3, hour12: false,
})

function details(e: Entry) {
  const parts: string[] = []
  if (e.task != null) parts.push('Task #' + e.task)
  if (e.elapsedMs != null) parts.push('+' + e.elapsedMs + ' ms')
  if (e.attempt != null) parts.push('Attempt #' + e.attempt)
  if (e.count != null) parts.push(e.index == null ? e.count + (e.count === 1 ? ' file' : ' files') : e.index + '/' + e.count)
  if (e.size != null) parts.push((e.bytes == null ? '' : fileSize(e.bytes) + ' / ') + fileSize(e.size))
  return parts.join(' · ')
}

export function Diagnostics({ expanded, toggle }: { expanded: boolean; toggle: () => void }) {
  const { t, message } = useLanguage()
  const [log, setLog] = useState<Log>()
  const [problem, setProblem] = useState('')
  const [notice, setNotice] = useState('')
  const [busy, setBusy] = useState<Action>()
  const [issues, setIssues] = useState(false)
  const [confirm, setConfirm] = useState(false)
  const revision = useRef(0)
  const pending = useRef(false)
  const refresh = useCallback(async () => {
    if (pending.current) return
    const ticket = ++revision.current
    try {
      const next = await invoke<Log>('diagnostics', { action: 'status' })
      if (ticket === revision.current) {
        setLog(next)
        setProblem('')
      }
    } catch {
      if (ticket === revision.current) setProblem('log_read_failed')
    }
  }, [])
  useEffect(() => {
    let timer: number | undefined
    let stopped = false
    function schedule() {
      if (stopped || pending.current || timer !== undefined) return
      const ticket = revision.current
      timer = window.setTimeout(() => {
        timer = undefined
        if (ticket === revision.current) void refresh()
      }, 150)
    }
    const subscribed = listen('mercury-log', schedule).catch(() => undefined)
    void subscribed.then(() => { if (!stopped) void refresh() })
    window.addEventListener('focus', refresh)
    return () => {
      stopped = true
      window.clearTimeout(timer)
      ++revision.current
      window.removeEventListener('focus', refresh)
      void subscribed.then(off => off?.())
    }
  }, [refresh])
  async function run(action: Action) {
    if (pending.current) return
    pending.current = true
    ++revision.current
    setBusy(action)
    setConfirm(false)
    setProblem('')
    setNotice('')
    let exported = false
    try {
      if (action === 'export') {
        const result = await invoke<{ saved: boolean; records: number }>('diagnostics', { action })
        exported = true
        if (result.saved) setNotice('log_saved:' + result.records)
      } else {
        setLog(await invoke<Log>('diagnostics', { action }))
        if (action === 'clear') setIssues(false)
      }
    } catch (error) {
      setProblem(typeof error === 'string' ? error : 'log_failed')
    } finally {
      pending.current = false
      setBusy(undefined)
      if (exported) void refresh()
    }
  }
  const entries = log?.entries ?? []
  const shown = issues ? entries.filter(e => e.level === 'error' || e.level === 'warning') : entries
  return <>
    <button className="pref-row option" role="switch" aria-checked={!!log?.enabled} disabled={!log || !!busy}
      onClick={() => void run(log?.enabled ? 'disable' : 'enable')}>{t('record_logs')}<span /></button>
    <button className="pref-row" aria-expanded={expanded}
      onClick={() => { setConfirm(false); toggle(); void refresh() }}>
      {t('show_logs')}<span>{entries.length || ''}<Icon name="fold" /></span>
    </button>
    {(log?.enabled || entries.length > 0) &&
      <button className="pref-row" disabled={!entries.length || !!busy} onClick={() => void run('export')}>
        {busy === 'export' ? t('exporting') : t('export_log')}<span>ZIP <Icon name="next" /></span>
      </button>}
    {notice && <p className="pref-detail" role="status">{message(notice)}</p>}
    {(problem || log?.storageError) && <p role="alert" className="alert">{message(problem) || t('storage_error')}</p>}
    {expanded && <div className="pref-detail">
      {!entries.length ? t('empty_log') : <>
        <div className="log-tools">
          <button aria-pressed={issues} onClick={() => setIssues(!issues)}>{t('issues_only')}</button>
          {confirm ? <>
            <button onClick={() => setConfirm(false)}>{t('cancel')}</button>
            <button disabled={!!busy} onClick={() => void run('clear')}>{t('confirm_clear')}</button>
          </> : <button disabled={!!busy} onClick={() => setConfirm(true)}>{t('clear_log')}</button>}
        </div>
        {!shown.length && <p>{t('no_issues')}</p>}
        <ol className="log" aria-label={t('events')}>{shown.map(e =>
          <li key={e.seq} data-level={e.level}>
            <div><time>{time.format(e.time)}</time><strong>{level[e.level]}</strong></div>
            <span>{e.message}</span>
            {e.detail && <pre>{e.detail}</pre>}
            {e.failure && <pre>{[
              '[' + e.failure.source + '] ' + e.failure.message,
              e.failure.debug && 'debug=' + e.failure.debug,
              ...(e.failure.causes ?? []).map(cause => 'cause=' + cause),
              [e.failure.ioKind && 'ioKind=' + e.failure.ioKind,
                e.failure.osCode != null && 'osCode=' + e.failure.osCode,
                e.failure.peerCode != null && 'peerCode=' + e.failure.peerCode].filter(Boolean).join('  '),
            ].filter(Boolean).join('\n')}</pre>}
            <small>{details(e)}</small>
          </li>)}</ol>
      </>}
    </div>}
  </>
}
