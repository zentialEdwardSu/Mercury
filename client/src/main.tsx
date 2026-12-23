import { useCallback, useEffect, useRef, useState } from 'react'
import { createRoot } from 'react-dom/client'
import { isTauri } from '@tauri-apps/api/core'
import { useMercury } from './client'
import { bundleName, visiblePeers } from './model'
import type { Page, Snapshot } from './model'
import { Alert, ClearDialog, PeerDialog, PromptDialog, RenameDialog } from './Dialogs'
import { Devices, Draft, Progress, Receipt } from './Transfer'
import { Preferences } from './Preferences'
import { History } from './History'
import { FileMark, Icon } from './Icons'
import { WindowControls } from './WindowControls'
import './style.css'

const pages = { send: '传输', devices: '设备', history: '记录' } as const
const tabs = Object.keys(pages) as Page[]
type Editor = 'rename' | 'clear' | { peer: string } | null
type Result = { name: string; peer: string; incoming: boolean }
const success = new Set(['已发送', '已接收', '已保存'])

function App() {
  const [page, setPage] = useState<Page>('send')
  const [editor, setEditor] = useState<Editor>(null)
  const [settings, setSettings] = useState(false)
  const [expanded, setExpanded] = useState(false)
  const [receipt, setReceipt] = useState<Result | null>(null)
  const work = useRef<HTMLElement>(null)
  const lastBundle = useRef<string>('')
  const lastIncomingCount = useRef(1)
  const finished = useRef<Result | null>(null)

  const onUpdate = useCallback((next: Snapshot, prev: Snapshot | undefined) => {
    if (!prev) return
    const files = new Set(prev.files.map(file => file.id))
    const trusted = new Set(prev.peers.filter(peer => peer.paired).map(peer => peer.id))
    const added = next.files.some(file => !files.has(file.id))
    const paired = next.peers.some(peer => peer.paired && !trusted.has(peer.id))
    if (added || (paired && next.files.length) || (next.active && !prev.active)) {
      setSettings(false)
      setPage('send')
      setReceipt(null)
    }
    if (next.active || added || !next.files.length) setExpanded(false)
    // A completed byte count is not a receipt. Only the service's new
    // successful history record can move a transfer to the done view.
    if (prev.files.length && !prev.active && (next.active || next.busy || !next.files.length)) {
      lastBundle.current = bundleName(prev.files)
    }
    if (next.active?.incoming) lastIncomingCount.current = next.active.count
    const record = next.history[0]
    if (record && success.has(record.status) && record.id !== prev.history[0]?.id &&
        !prev.history.some(old => old.id === record.id)) {
      finished.current = {
        name: record.incoming ? lastIncomingCount.current > 1 ? `${lastIncomingCount.current} 个文件` : record.name : lastBundle.current || record.name,
        peer: record.peer,
        incoming: record.incoming,
      }
    }
    if (next.error) finished.current = null
    if (!next.active && !next.busy && !next.error && finished.current) {
      if (finished.current.incoming || !next.files.length) {
        setReceipt(finished.current)
        setPage('send')
      }
      finished.current = null
      lastBundle.current = ''
      lastIncomingCount.current = 1
    }
  }, [])

  const { snapshot, error, dispatch, dismiss, dragging, working } = useMercury(onUpdate)
  const peers = visiblePeers(snapshot?.peers ?? [])
  const selected = editor && typeof editor === 'object' ? peers.find(p => p.id === editor.peer) : null
  const prompt = snapshot?.prompt
  const busy = !!snapshot?.active || !!snapshot?.busy
  const overlay = !!prompt || !!selected || typeof editor === 'string'
  // Leave the frameless window operable even while the first snapshot is pending.
  const windows = snapshot ? !snapshot.android : isTauri() && navigator.userAgent.includes('Windows')
  const windowControls = windows && <WindowControls />
  const layer = { dispatch, error, dismiss, close: () => setEditor(null), windowControls }
  const mode = settings ? 'settings' : page === 'send' ? busy ? 'busy' : receipt ? 'done' : 'draft' : page

  useEffect(() => {
    work.current?.scrollTo(0, 0)
  }, [mode])

  useEffect(() => {
    function onKey(event: KeyboardEvent) {
      if (overlay || event.isComposing || event.defaultPrevented) return
      if (event.key === 'Escape') {
        if (settings) setSettings(false)
        else if (expanded) setExpanded(false)
        else if (receipt) setReceipt(null)
        else setPage('send')
      }
      if (event.ctrlKey && tabs[Number(event.key) - 1]) {
        event.preventDefault()
        setSettings(false)
        setPage(tabs[Number(event.key) - 1])
      }
      if (!event.ctrlKey || event.key.toLowerCase() !== 'o') return
      event.preventDefault()
      if (snapshot && !busy && !working) void dispatch({ action: 'pick' })
    }
    document.addEventListener('keydown', onKey)
    return () => document.removeEventListener('keydown', onKey)
  }, [dispatch, overlay, busy, working, snapshot, expanded, receipt, settings])

  function display() {
    if (!snapshot) return (
      <div className="stage">
        <FileMark />
        {error ? <Alert error={error} dismiss={() => void dispatch({ action: 'snapshot' })} /> :
          <progress aria-label="正在启动" />}
      </div>
    )
    if (settings) return <Preferences android={snapshot.android} close={() => setSettings(false)} />
    switch (page) {
      case 'devices':
        if (snapshot.android && busy && !snapshot.active) return <Progress stage={snapshot.stage} dispatch={dispatch} />
        return <Devices peers={peers} dispatch={dispatch} disabled={working || busy}
          details={peer => setEditor({ peer })} />
      case 'history':
        return <History entries={snapshot.history} android={snapshot.android} dispatch={dispatch}
          onClear={() => setEditor('clear')} />
      case 'send':
        if (busy) return <Progress stage={snapshot.stage} active={snapshot.active} dispatch={dispatch} />
        if (receipt && (receipt.incoming || !snapshot.files.length)) return <Receipt {...receipt} onDone={() => setReceipt(null)} />
        return <Draft files={snapshot.files} peers={peers} disabled={working} dispatch={dispatch}
          showDevices={() => setPage('devices')} expanded={expanded} onExpand={setExpanded} />
    }
  }

  return (
    <div className={windows ? 'surface windows' : 'surface'}>
      <header data-tauri-drag-region={windows ? '' : undefined}>
        <div className="word" aria-label="Mercury">Merc<em>ury</em></div>
        {snapshot && (
          <button className="self" onClick={() => setEditor('rename')}
            aria-label={'修改本机名称 ' + snapshot.name} title={snapshot.name}>
            <bdi className="truncate">{snapshot.name}</bdi><Icon name="rename" />
          </button>
        )}
        {snapshot && <button className="round preferences-toggle" onClick={() => setSettings(!settings)}
          aria-label="应用设置" aria-pressed={settings}><Icon name="settings" /></button>}
        {!overlay && windowControls}
      </header>
      <main ref={work} aria-label={settings ? "应用设置" : pages[page]}>{display()}</main>
      <nav aria-label="Mercury">
        {tabs.map(tab => (
          <button key={tab} aria-current={!settings && page === tab ? 'page' : undefined}
            onClick={() => { setSettings(false); setPage(tab) }} disabled={!snapshot}>
            <Icon name={tab} />{pages[tab]}
          </button>
        ))}
      </nav>
      {snapshot && !overlay && error && <Alert {...layer} />}
      {dragging && <div className="dragging"><FileMark />添加文件</div>}
      {prompt ? <PromptDialog key={prompt.id + prompt.kind} prompt={prompt} {...layer} />
        : editor === 'rename' && snapshot ? <RenameDialog name={snapshot.name} {...layer} />
        : editor === 'clear' ? <ClearDialog {...layer} />
        : selected ? <PeerDialog peer={selected} {...layer} />
        : null}
    </div>
  )
}

createRoot(document.getElementById('root')!).render(<App />)
