import { LanguageProvider, useLanguage } from './i18n'
import { useCallback, useEffect, useRef, useState } from 'react'
import { createRoot } from 'react-dom/client'
import { isTauri } from '@tauri-apps/api/core'
import { useMercury } from './client'
import { visiblePeers } from './model'
import type { Page, Snapshot } from './model'
import { Alert, ClearDialog, PeerDialog, PromptDialog, RenameDialog } from './Dialogs'
import { Devices, Draft } from './Transfer'
import { Compose, pasted } from './Compose'
import type { Paste } from './Compose'
import { Gallery } from './Gallery'
import { TaskPanel } from './TaskPanel'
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
  const [composition, setComposition] = useState<Paste | null>(null)
  const [selection, select] = useState<string>()
  const [editing, setEditing] = useState(false)
  const [settings, setSettings] = useState(false)
  const [expanded, setExpanded] = useState(false)
  const work = useRef<HTMLElement>(null)

  const onUpdate = useCallback((next: Snapshot, prev: Snapshot | undefined) => {
    if (!prev) return
    const files = new Set(prev.files.map(file => file.id))
    const trusted = new Set(prev.peers.filter(peer => peer.paired || peer.temporary).map(peer => peer.id))
    const added = next.files.some(file => !files.has(file.id))
    const paired = next.peers.some(peer => (peer.paired || peer.temporary) && !trusted.has(peer.id))
    if (next.prompt) setEditor(null)
    if (added || (paired && next.files.length)) {
      setSettings(false)
      setPage('send')
    }
    if (added && next.completions.length) setEditing(true)
    else if (!next.completions.length || (!next.files.length && prev.files.length)) setEditing(false)
    if (added || !next.files.length) setExpanded(false)
  }, [])

  const { snapshot, error, dispatch, dismiss, dragging, working } = useMercury(onUpdate)
  const receipts = snapshot?.completions ?? []
  const receipt = editing ? undefined : receipts.find(item => item.id === selection) ?? receipts[0]
  const peers = visiblePeers((snapshot?.peers ?? []).map(peer => peer.name ? peer : {
    ...peer, name: peer.paired ? t('paired') + ' · ' + peer.id.slice(0, 6) : t('nearby'),
  }))
  const selected = editor && typeof editor === 'object' ? peers.find(p => p.id === editor.peer && (p.paired || p.temporary)) : null
  const prompt = snapshot?.prompt
  const overlay = !!prompt || !!selected || !!composition || typeof editor === 'string'
  // Leave the frameless window operable even while the first snapshot is pending.
  const windows = snapshot ? !snapshot.android : isTauri() && navigator.userAgent.includes('Windows')
  const windowControls = windows && <WindowControls />
  const layer = { dispatch, error, dismiss, close: () => setEditor(null), windowControls }
  const mode = settings ? 'settings' : page === 'send' ? receipt ? 'done' : 'draft' : page

  useEffect(() => {
    work.current?.scrollTo(0, 0)
  }, [mode])

  useEffect(() => {
    function onKey(event: KeyboardEvent) {
      if (overlay || event.isComposing || event.defaultPrevented) return
      if (event.key === 'Escape') {
        if (document.querySelector(':popover-open')) return
        if (settings) setSettings(false)
        else if (receipt && page === 'send') void dispatch({ action: 'dismissCompletion', id: receipt.id })
        else if (expanded) setExpanded(false)
        else setPage('send')
      }
      if (event.ctrlKey && tabs[Number(event.key) - 1]) {
        event.preventDefault()
        setSettings(false)
        setPage(tabs[Number(event.key) - 1])
      }
      if (!event.ctrlKey || event.key.toLowerCase() !== 'o') return
      event.preventDefault()
      if (snapshot && !working) void dispatch({ action: event.shiftKey ? 'pickFolder' : 'pick' })
    }
    function onPaste(event: ClipboardEvent) {
      if (overlay || !snapshot || working || event.defaultPrevented || document.hidden) return
      const paste = pasted(event.clipboardData)
      if (!paste) return
      event.preventDefault()
      setComposition(paste)
    }
    document.addEventListener('paste', onPaste)
    document.addEventListener('keydown', onKey)
    return () => {
      document.removeEventListener('keydown', onKey)
      document.removeEventListener('paste', onPaste)
    }
  }, [dispatch, overlay, working, snapshot, expanded, receipt, settings, page])

  function display() {
    if (!snapshot) return (
      <div className="stage">
        <FileMark />
        {error ? <Alert error={error} dismiss={dismiss} /> :
          <progress aria-label={t('starting')} />}
      </div>
    )
    if (settings) return <Preferences android={snapshot.android} miShare={snapshot.miShare}
      dispatch={dispatch} close={() => setSettings(false)} />
    switch (page) {
      case 'devices':
        return <Devices peers={peers} dispatch={dispatch} disabled={working}
          details={peer => setEditor({ peer })} />
      case 'history':
        return <History entries={snapshot.history} android={snapshot.android} dispatch={dispatch}
          onClear={() => setEditor('clear')} />
      case 'send':
        if (receipt) return <Gallery items={receipts} current={receipt} dispatch={dispatch} select={select}
          edit={() => setEditing(true)} hasDraft={!!snapshot.files.length} />
        return <>
          {!!receipts.length && <button className="subtle" onClick={() => setEditing(false)}>
            <Icon name="done" />{t('gallery')} ({receipts.length})
          </button>}
          <Draft files={snapshot.files} peers={peers} disabled={working} dispatch={dispatch}
            compose={() => setComposition({ text: '' })} showDevices={() => setPage('devices')}
            expanded={expanded} onExpand={setExpanded} />
        </>
    }
  }

  return (
    <div className={'surface' + (windows ? ' windows' : '') + (snapshot?.tasks.length ? ' with-tasks' : '')}>
      <header data-tauri-drag-region={windows ? '' : undefined}>
        <div className="word" aria-label={productName}>
          Merc<em>ury</em>{__MERCURY_DEV__ && <small> Dev</small>}
        </div>
        {snapshot && (
          <button className="self" onClick={() => setEditor('rename')}
            aria-label={t('rename') + ' ' + snapshot.name} title={snapshot.name}>
            <bdi className="truncate">{snapshot.name}</bdi><Icon name="rename" />
          </button>
        )}
        {snapshot && <button className="round preferences-toggle" onClick={() => setSettings(!settings)}
          aria-label={t('settings')} aria-pressed={settings}><Icon name="settings" />{hasUpdate && <span className="update-dot" />}</button>}
        {!overlay && windowControls}
      </header>
      {!!snapshot?.tasks.length && <TaskPanel tasks={snapshot.tasks} dispatch={dispatch} />}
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
      {composition && <Compose {...layer} initial={composition} close={() => setComposition(null)}
        windowControls={prompt ? null : windowControls} />}
      {prompt ? <PromptDialog key={prompt.id + prompt.kind} prompt={prompt} {...layer} />
        : editor === 'rename' && snapshot ? <RenameDialog name={snapshot.name} {...layer} />
        : editor === 'clear' ? <ClearDialog {...layer} />
        : selected ? <PeerDialog peer={selected} {...layer} />
        : null}
    </div>
  )
}

createRoot(document.getElementById('root')!).render(<LanguageProvider><App /></LanguageProvider>)
