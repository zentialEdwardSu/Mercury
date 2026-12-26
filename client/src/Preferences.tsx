import { useEffect, useRef, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { Icon } from './Icons'
import { Diagnostics } from './DiagnosticsPanel'

type Operation = 'status' | 'grant' | 'settings' | 'radios' | 'firewall' | 'pickInbox' | 'resetInbox' | 'enableOpen' | 'disableOpen'
type Info = { version: string; missing?: string[]; inbox?: string; customInbox?: boolean; openAfter?: boolean }

export function Preferences({ android, close }: { android: boolean; close: () => void }) {
  const [info, setInfo] = useState<Info>()
  const [problem, setProblem] = useState('')
  const [part, setPart] = useState<'update' | 'log' | null>(null)
  const choosing = useRef(false)
  const revision = useRef(0)
  async function open(action: Operation) {
    // Closing the native picker can refocus the window before the new path is saved.
    if (choosing.current) return
    const ticket = ++revision.current
    choosing.current = action === 'pickInbox' || action === 'resetInbox'
    try {
      const next = await invoke<Info>('preferences', { action })
      if (ticket !== revision.current) return
      setInfo(next)
      setProblem('')
    } catch (error) {
      if (ticket === revision.current) {
        setProblem(choosing.current && typeof error === 'string' ? error : '无法读取应用信息或打开系统设置')
      }
    } finally {
      if (ticket === revision.current) choosing.current = false
    }
  }

  useEffect(() => {
    function refresh() { if (!document.hidden) void open('status') }
    refresh()
    window.addEventListener('focus', refresh)
    document.addEventListener('visibilitychange', refresh)
    return () => {
      window.removeEventListener('focus', refresh)
      document.removeEventListener('visibilitychange', refresh)
    }
  }, [])
  const missing = info?.missing ?? []
  return (
    <section className="preferences">
      <div className="list-title">
        <h1>应用设置</h1>
        <button className="round" onClick={close} aria-label="关闭设置"><Icon name="remove" /></button>
      </div>
      <div className="pref-row"><span>版本</span><span className="measure">{info?.version ?? '—'}</span></div>
      <button className="pref-row" aria-expanded={part === 'update'} onClick={() => setPart(part === 'update' ? null : 'update')}>
        更新<span>手动更新 <Icon name="fold" /></span>
      </button>
      {part === 'update' && <div className="pref-detail">{android
        ? '使用相同签名的新版 APK 覆盖安装。'
        : '右键托盘图标，选择「退出 Mercury」，再解压并启动新版便携包。'}</div>}
      {android ? <>
        <button className="pref-row" onClick={() => void open('settings')}>应用权限
          <span>{!info ? '—' : missing.length ? missing.join('、') : '已授权'}<Icon name="next" /></span>
        </button>
        {missing.length > 0 && <button className="grant" onClick={() => void open('grant')}>授予权限</button>}
      </> : <>
        <button className="pref-row inbox" onClick={() => void open('pickInbox')} title={info?.inbox}>
          保存位置<span>{info?.inbox ?? (info ? '重新选择' : '—')}<Icon name="next" /></span>
        </button>
        {info?.customInbox && <button className="subtle reset-inbox" onClick={() => void open('resetInbox')}>恢复默认</button>}
        <button className="pref-row option" role="switch" aria-checked={!!info?.openAfter}
          disabled={!info} onClick={() => void open(info?.openAfter ? 'disableOpen' : 'enableOpen')}>
          接收后打开文件夹<span />
        </button>
        <button className="pref-row" onClick={() => void open('radios')}>无线设备权限<Icon name="next" /></button>
        <button className="pref-row" onClick={() => void open('firewall')}>防火墙与网络保护<Icon name="next" /></button>
      </>}
      <Diagnostics expanded={part === 'log'} toggle={() => setPart(part === 'log' ? null : 'log')} />
      {problem && <div role="alert" className="alert">{problem}</div>}
    </section>
  )
}
