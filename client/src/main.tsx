import { LanguageProvider, useLanguage } from './i18n'
import { useCallback, useEffect, useRef, useState } from 'react'
import { createRoot } from 'react-dom/client'
import { isTauri } from '@tauri-apps/api/core'
import { useMercury } from './client'
import { visiblePeers } from './model'
import type { Page, Snapshot } from './model'
import { Alert, ClearDialog, PeerDialog, PromptDialog, RenameDialog } from './Dialogs'
import { Devices, Draft, Progress, Receipt } from './Transfer'
import { Preferences } from './Preferences'
import { History } from './History'
import { FileMark, Icon } from './Icons'
import { WindowControls } from './WindowControls'
import './style.css'
import { useUpdateNotice } from './UpdatePanel'

const productName = __MERCURY_DEV__ ? 'Mercury Dev' : 'Mercury'
document.title = productName
const tabs: Page[] = ['send', 'devices', 'history']
type Editor = 'rename' | 'clear' | { peer: string } | null

function App() {
  const { t } = useLanguage()
  const hasUpdate = useUpdateNotice()
  const pages = { send: t('transfer'), devices: t('devices'), history: t('history') }
  const [page, setPage] = useState<Page>('send')
  const [editor, setEditor] = useState<Editor>(null)
  const [settings, setSettings] = useState(false)
  const [expanded, setExpanded] = useState(false)
  const work = useRef<HTMLElement>(null)

  const onUpdate = useCallback((next: Snapshot, prev: Snapshot | undefined) => {
    if (!prev) return
    const files = new Set(prev.files.map(file => file.id))
    const trusted = new Set(prev.peers.filter(peer => peer.paired).map(peer => peer.id))
    const added = next.files.some(file => !files.has(file.id))
    const paired = next.peers.some(peer => peer.paired && !trusted.has(peer.id))
    const view = next.transfer
    const before = prev.transfer
    const started = view.kind === 'running' && (before.kind !== 'running' ||
      before.id !== view.id || (view.active && !before.active))
    const finished = view.kind === 'completed' &&
      (before.kind !== 'completed' || view.completion.id !== before.completion.id)
    if (next.prompt || started || finished) setEditor(null)
    if (added || (paired && next.files.length) || started || finished) {
      setSettings(false)
      setPage('send')
    }
    if (view.kind === 'running' || added || !next.files.length) setExpanded(false)
  }, [])

  const { snapshot, error, dispatch, dismiss, dragging, working } = useMercury(onUpdate)
  const transfer = snapshot?.transfer
  const receipt = transfer?.kind === 'completed' ? transfer.completion : null
  const peers = visiblePeers((snapshot?.peers ?? []).map(peer => peer.name ? peer : {
    ...peer, name: peer.paired ? t('paired') + ' · ' + peer.id.slice(0, 6) : t('nearby'),
  }))
  const selected = editor && typeof editor === 'object' ? peers.find(p => p.id === editor.peer) : null
  const prompt = snapshot?.prompt
  const busy = transfer?.kind === 'running'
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
        else if (receipt && page === 'send') void dispatch({ action: 'dismissCompletion', id: receipt.id })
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
  }, [dispatch, overlay, busy, working, snapshot, expanded, receipt, settings, page])

  function display() {
    if (!snapshot) return (
      <div className="stage">
        <FileMark />
        {error ? <Alert error={error} dismiss={dismiss} /> :
          <progress aria-label={t('starting')} />}
      </div>
    )
    if (settings) return <Preferences android={snapshot.android} close={() => setSettings(false)} />
    switch (page) {
      case 'devices':
        if (busy && !transfer.active) return <Progress transfer={transfer} dispatch={dispatch} />
        return <Devices peers={peers} dispatch={dispatch} disabled={working || busy}
          details={peer => setEditor({ peer })} />
      case 'history':
        return <History entries={snapshot.history} android={snapshot.android} dispatch={dispatch}
          onClear={() => setEditor('clear')} />
      case 'send':
        if (busy) return <Progress transfer={transfer} dispatch={dispatch} />
        if (receipt) return <Receipt {...receipt}
          onDone={() => void dispatch({ action: 'dismissCompletion', id: receipt.id })} />
        return <Draft files={snapshot.files} peers={peers} disabled={working} dispatch={dispatch}
          showDevices={() => setPage('devices')} expanded={expanded} onExpand={setExpanded} />
    }
  }

  return (
    <div className={windows ? 'surface windows' : 'surface'}>
      <header data-tauri-drag-region={windows ? '' : undefined}>
        <div className="word" aria-label={productName}>
          Merc<em>ury</em>{__MERCURY_DEV__ && <small> Dev</small>}
        </div>
        {snapshot && (
          <button className="self" disabled={busy} onClick={() => setEditor('rename')}
            aria-label={t('rename') + ' ' + snapshot.name} title={snapshot.name}>
            <bdi className="truncate">{snapshot.name}</bdi><Icon name="rename" />
          </button>
        )}
        {snapshot && <button className="round preferences-toggle" onClick={() => setSettings(!settings)}
          aria-label={t('settings')} aria-pressed={settings}><Icon name="settings" />{hasUpdate && <span className="update-dot" />}</button>}
        {!overlay && windowControls}
      </header>
      <main ref={work} aria-label={settings ? t('settings') : pages[page]}>{display()}</main>
      <nav aria-label={productName}>
        {tabs.map(tab => (
          <button key={tab} aria-current={!settings && page === tab ? 'page' : undefined}
            onClick={() => { setSettings(false); setPage(tab) }} disabled={!snapshot}>
            <Icon name={tab} />{pages[tab]}
          </button>
        ))}
      </nav>
      {snapshot && !overlay && error && <Alert {...layer} />}
      {dragging && <div className="dragging"><FileMark />{t('add')}</div>}
      {prompt ? <PromptDialog key={prompt.id + prompt.kind} prompt={prompt} {...layer} />
        : editor === 'rename' && snapshot ? <RenameDialog name={snapshot.name} {...layer} />
        : editor === 'clear' ? <ClearDialog {...layer} />
        : selected ? <PeerDialog peer={selected} {...layer} />
        : null}
    </div>
  )
}

createRoot(document.getElementById('root')!).render(<LanguageProvider><App /></LanguageProvider>)
