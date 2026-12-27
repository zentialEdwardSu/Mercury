import { useLanguage } from './i18n'
import { useState, useEffect, useRef } from 'react'
import type { RunningTransfer, Dispatch, DraftFile, VisiblePeer } from './model'
import { fileSize } from './model'
import { FileMark, Icon } from './Icons'

export function PeerLabel({ peer }: { peer: VisiblePeer }) {
  return (
    <span className="peer-label">
      <bdi className="truncate" title={peer.name}>{peer.name}</bdi>
      {peer.shortId && <small>{peer.shortId}</small>}
    </span>
  )
}

interface DraftProps {
  files: DraftFile[]
  peers: VisiblePeer[]
  disabled: boolean
  dispatch: Dispatch
  showDevices: () => void
  expanded: boolean
  onExpand: (value: boolean) => void
}

export function Draft({ files, peers, disabled, dispatch, showDevices, expanded, onExpand }: DraftProps) {
  const { t } = useLanguage()
  const bundle = files.length === 1 ? files[0].name : t('file_count', files.length)
  const pick = () => void dispatch({ action: 'pick' })
  if (!files.length) {
    return (
      <div className="stage empty">
        <FileMark />
        <button className="primary" disabled={disabled} onClick={pick}>{t('choose')}</button>
      </div>
    )
  }

  const missing = files.some(file => file.missing)
  const open = expanded || missing
  const total = files.reduce((bytes, file) => bytes + file.size, 0)
  const recipients = peers.filter(peer => peer.paired && peer.online && !peer.forgetPending)
  return (
    <div className="stage draft">
      <button className="bundle" aria-expanded={open} aria-controls="files" disabled={missing}
        onClick={() => onExpand(!expanded)}>
        {!open && <FileMark />}
        <span className="heading">
          <bdi className="truncate" title={bundle}>{bundle}</bdi>
          {!missing && <Icon name="fold" />}
        </span>
        <span className="measure">{fileSize(total)}</span>
      </button>
      <ul id="files" className="files" hidden={!open}>
        {open && files.map(file => (
          <li key={file.id}>
            <bdi className="wrap" title={file.name}>{file.name}</bdi>
            {file.missing ? <span className="alert">{t('unreadable')}</span> : <span className="measure">{fileSize(file.size)}</span>}
            <button className="round" aria-label={t('remove') + ' ' + file.name} disabled={disabled}
              onClick={() => void dispatch({ action: 'remove', id: file.id })}><Icon name="remove" /></button>
          </li>
        ))}
      </ul>
      <button className="secondary add" disabled={disabled} onClick={pick}><Icon name="add" />{t('add')}</button>
      {!missing && (
        recipients.length > 0 ? (
          <div className="list recipients">
            {recipients.map(peer => (
              <button key={peer.id} className="row" disabled={disabled}
                aria-label={t('to') + ' ' + peer.name + (peer.shortId ? ' ' + peer.shortId : '')}
                onClick={() => void dispatch({ action: 'send', id: peer.id })}>
                <Icon name="devices" /><PeerLabel peer={peer} /><Icon name="fly" />
              </button>
            ))}
          </div>
        ) : (
          <button className="subtle link" onClick={showDevices}>
            {peers.some(peer => peer.paired) ? t('no_online') : t('pair_device')}<Icon name="next" />
          </button>
        )
      )}
    </div>
  )
}

export function Progress({ transfer, dispatch }: { transfer: RunningTransfer; dispatch: Dispatch }) {
  const { t, message, fileLabel } = useLanguage()
  const { active, stage } = transfer
  const [metrics, setMetrics] = useState('')
  const bytes = useRef(0)
  useEffect(() => { bytes.current = active?.bytes ?? 0 }, [active?.bytes])
  useEffect(() => {
    const start = performance.now()
    let last = start, previous = bytes.current, speed = 0
    setMetrics('')
    if (active?.phase !== 'sending' && active?.phase !== 'receiving') return
    const timer = window.setInterval(() => {
      const now = performance.now()
      const elapsed = Math.floor((now - start) / 1000)
      if (bytes.current > previous) {
        speed = 1000 * (bytes.current - previous) / (now - last)
        previous = bytes.current
        last = now
      }
      const idle = Math.floor((now - last) / 1000)
      setMetrics(idle < 3 && speed && previous < active.size ? fileSize(Math.round(speed)) + '/s'
        : elapsed ? t('elapsed', elapsed) : '')
    }, 500)
    return () => window.clearInterval(timer)
  }, [transfer.id, active?.name, active?.index, active?.peer, active?.size, active?.phase, t])
  const status = active?.phase ? ({
    preparing: t('preparing'),
    reconnecting: t('reconnecting'),
    waiting: active.incoming ? t('waiting_receive') : t('waiting_peer'),
    asking: t('asking'),
    negotiatingFile: t('negotiating'),
    openingPipe: t('opening'),
    sending: t('sending'),
    receiving: t('receiving'),
    verifying: t('verifying'),
    awaitingReceipt: t('awaiting_receipt'),
    cancelling: t('cancelling'),
  })[active.phase] : undefined
  const waiting = active?.phase === 'preparing' || active?.phase === 'waiting' ||
    active?.phase === 'asking' || active?.phase === 'negotiatingFile' || active?.phase === 'openingPipe'
  const pct = active && active.size > 0 && !waiting
    ? Math.min(100, Math.max(0, Math.floor(active.bytes * 100 / active.size))) : undefined
  return (
    <div className="stage progress">
      <FileMark />
      <h1 className="wrap">{active ? fileLabel(active.name) : message(stage)}</h1>
      {status && <span className="subtle" role="status">{status}</span>}
      {active && (
        <div className="route">
          <span className="sr-only">{active.incoming ? t('from') : t('to')}</span>
          <Icon name={active.incoming ? 'in' : 'out'} />
          <bdi className="truncate">{active.peer}</bdi>
          {active.index != null && active.count > 1 && <span className="measure">{active.index}/{active.count}</span>}
          {pct !== undefined && <span className="measure">{pct}%</span>}
        </div>
      )}
      <progress aria-label={t('progress')} max="100" value={pct} />
      <div className="progress-stats">
        {active && active.size > 0 && <span>{fileSize(active.bytes)} / {fileSize(active.size)}</span>}
        <span>{metrics}</span>
      </div>
      <button className="subtle" disabled={!transfer.canCancel}
        onClick={() => void dispatch({ action: 'cancel', id: transfer.id })}>{t('cancel')}</button>
    </div>
  )
}

export function Receipt({ name, peer, incoming, onDone }: {
  name: string; peer: string; incoming: boolean; onDone: () => void
}) {
  const { t, fileLabel } = useLanguage()
  return (
    <div className="stage receipt" role="status">
      <Icon name="done" />
      <h1>{incoming ? t('received') : t('sent')}</h1>
      <bdi className="wrap">{fileLabel(name)}</bdi>
      <bdi className="subtle wrap">{peer}</bdi>
      <button className="primary" onClick={onDone}>{t('done')}</button>
    </div>
  )
}

export function Devices({ peers, disabled, dispatch, details }: {
  peers: VisiblePeer[]; disabled: boolean; dispatch: Dispatch; details: (id: string) => void
}) {
  const { t } = useLanguage()
  return (
    <div className="stage collection">
      <div className="list-title">
        <h1>{t('nearby')}</h1>
        <button className="round" onClick={() => void dispatch({ action: 'refresh' })} aria-label={t('refresh')} disabled={disabled}>
          <Icon name="refresh" />
        </button>
      </div>
      <div className="list">
        {!peers.length && <p className="subtle">{t('no_devices')}</p>}
        {peers.map(peer => (
          <button key={peer.id} className="row"
            onClick={() => peer.paired ? details(peer.id) : void dispatch({ action: 'pair', id: peer.id })}
            disabled={disabled || (!peer.online && !peer.paired)}>
            <Icon name="devices" /><PeerLabel peer={peer} />
            {peer.paired ? (
              <><span className="subtle">{peer.forgetPending ? t('pending') : peer.online ? t('online') : t('offline')}</span><Icon name="next" /></>
            ) : <span className="accent">{t('pair')}</span>}
          </button>
        ))}
      </div>
    </div>
  )
}
