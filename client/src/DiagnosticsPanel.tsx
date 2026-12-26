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
const level = { info: '事件', warning: '注意', error: '错误', success: '成功' }
const time = new Intl.DateTimeFormat('zh-CN', {
  month: '2-digit', day: '2-digit', hour: '2-digit', minute: '2-digit', second: '2-digit',
  fractionalSecondDigits: 3, hour12: false,
})

function details(e: Entry) {
  const parts: string[] = []
  if (e.task != null) parts.push('任务 #' + e.task)
  if (e.elapsedMs != null) parts.push('+' + e.elapsedMs + ' ms')
  if (e.attempt != null) parts.push('第 ' + e.attempt + ' 次')
  if (e.count != null) parts.push(e.index == null ? e.count + ' 个文件' : e.index + '/' + e.count)
  if (e.size != null) parts.push((e.bytes == null ? '' : fileSize(e.bytes) + ' / ') + fileSize(e.size))
  return parts.join(' · ')
}

export function Diagnostics({ expanded, toggle }: { expanded: boolean; toggle: () => void }) {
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
      if (ticket === revision.current) setLog(next)
    } catch {
      if (ticket === revision.current) setProblem('无法读取诊断日志')
    }
  }, [])
  useEffect(() => {
    const subscribed = listen('mercury-log', refresh).catch(() => undefined)
    void subscribed.then(refresh)
    window.addEventListener('focus', refresh)
    return () => {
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
    try {
      if (action === 'export') {
        const result = await invoke<{ saved: boolean; records: number }>('diagnostics', { action })
        if (result.saved) setNotice('日志包已保存，共 ' + result.records + ' 条记录')
      } else {
        setLog(await invoke<Log>('diagnostics', { action }))
        if (action === 'clear') setIssues(false)
      }
    } catch (error) {
      setProblem(typeof error === 'string' ? error : '日志操作失败，请重试')
    } finally {
      pending.current = false
      setBusy(undefined)
      void refresh()
    }
  }
  const entries = log?.entries ?? []
  const shown = issues ? entries.filter(e => e.level === 'error' || e.level === 'warning') : entries
  return <>
    <button className="pref-row option" role="switch" aria-checked={!!log?.enabled} disabled={!log || !!busy}
      onClick={() => void run(log?.enabled ? 'disable' : 'enable')}>记录诊断日志<span /></button>
    <button className="pref-row" aria-expanded={expanded}
      onClick={() => { setConfirm(false); toggle(); void refresh() }}>
      查看日志<span>{entries.length || ''}<Icon name="fold" /></span>
    </button>
    {(log?.enabled || entries.length > 0) &&
      <button className="pref-row" disabled={!entries.length || !!busy} onClick={() => void run('export')}>
        {busy === 'export' ? '正在导出…' : '导出日志包'}<span>ZIP <Icon name="next" /></span>
      </button>}
    {notice && <p className="pref-detail" role="status">{notice}</p>}
    {(problem || log?.storageError) && <p role="alert" className="alert">{problem || '日志未能写入本机，请先导出当前记录'}</p>}
    {expanded && <div className="pref-detail">
      {!entries.length ? '暂无日志' : <>
        <div className="log-tools">
          <button aria-pressed={issues} onClick={() => setIssues(!issues)}>仅看异常</button>
          {confirm ? <>
            <button onClick={() => setConfirm(false)}>取消</button>
            <button disabled={!!busy} onClick={() => void run('clear')}>确认清空</button>
          </> : <button disabled={!!busy} onClick={() => setConfirm(true)}>清空日志</button>}
        </div>
        {!shown.length && <p>暂无异常</p>}
        <ol className="log" aria-label="诊断事件">{shown.map(e =>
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
