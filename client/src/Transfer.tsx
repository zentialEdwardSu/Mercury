import { useState, useEffect, useRef } from 'react'
import type { ActiveTransfer, Dispatch, DraftFile, VisiblePeer } from './model'
import { bundleName, fileSize } from './model'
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
  const pick = () => void dispatch({ action: 'pick' })
  if (!files.length) {
    return (
      <div className="stage empty">
        <FileMark />
        <button className="primary" disabled={disabled} onClick={pick}>选择文件</button>
      </div>
    )
  }

  const missing = files.some(file => file.missing)
  const open = expanded || missing
  const total = files.reduce((bytes, file) => bytes + file.size, 0)
  const recipients = peers.filter(peer => peer.paired && peer.online)
  return (
    <div className="stage draft">
      <button className="bundle" aria-expanded={open} aria-controls="files" disabled={missing}
        onClick={() => onExpand(!expanded)}>
        {!open && <FileMark />}
        <span className="heading">
          <bdi className="truncate" title={bundleName(files)}>{bundleName(files)}</bdi>
          {!missing && <Icon name="fold" />}
        </span>
        <span className="measure">{fileSize(total)}</span>
      </button>
      <ul id="files" className="files" hidden={!open}>
        {open && files.map(file => (
          <li key={file.id}>
            <bdi className="wrap" title={file.name}>{file.name}</bdi>
            {file.missing ? <span className="alert">无法读取</span> : <span className="measure">{fileSize(file.size)}</span>}
            <button className="round" aria-label={'移除 ' + file.name} disabled={disabled}
              onClick={() => void dispatch({ action: 'remove', id: file.id })}><Icon name="remove" /></button>
          </li>
        ))}
      </ul>
      <button className="secondary add" disabled={disabled} onClick={pick}><Icon name="add" />添加文件</button>
      {!missing && (
        recipients.length > 0 ? (
          <div className="list recipients">
            {recipients.map(peer => (
              <button key={peer.id} className="row" disabled={disabled}
                aria-label={'发送至 ' + peer.name + (peer.shortId ? ' ' + peer.shortId : '')}
                onClick={() => void dispatch({ action: 'send', id: peer.id })}>
                <Icon name="devices" /><PeerLabel peer={peer} /><Icon name="fly" />
              </button>
            ))}
          </div>
        ) : (
          <button className="subtle link" onClick={showDevices}>
            {peers.some(peer => peer.paired) ? '暂无在线设备' : '配对设备'}<Icon name="next" />
          </button>
        )
      )}
    </div>
  )
}

export function Progress({ active, stage, dispatch }: { active?: ActiveTransfer | null; stage?: string; dispatch: Dispatch }) {
  const [metrics, setMetrics] = useState('')
  const bytes = useRef(0)
  useEffect(() => { bytes.current = active?.bytes ?? 0 }, [active?.bytes])
  useEffect(() => {
    const start = performance.now()
    let last = start, previous = bytes.current, speed = 0
    setMetrics('')
    const timer = window.setInterval(() => {
      const now = performance.now()
      const elapsed = Math.floor((now - start) / 1000)
      if (bytes.current > previous) {
        speed = 1000 * (bytes.current - previous) / (now - last)
        previous = bytes.current
        last = now
      }
      const idle = Math.floor((now - last) / 1000)
      setMetrics(idle >= 3 && previous && previous < (active?.size ?? 0)
        ? `已等待 ${idle} 秒`
        : speed && previous < (active?.size ?? 0) ? fileSize(Math.round(speed)) + '/s'
        : elapsed ? `已用 ${elapsed} 秒` : '')
    }, 500)
    return () => window.clearInterval(timer)
  }, [active?.name, active?.index, active?.peer, active?.size])
  const status = active?.phase ? ({
    preparing: '正在准备文件',
    waiting: active.incoming ? '等待接收' : '等待对方接收',
    asking: '等待接收确认',
    sending: '正在发送',
    receiving: '正在接收',
    verifying: '正在校验',
    cancelling: '正在取消',
  })[active.phase] : undefined
  const waiting = active?.phase === 'preparing' || active?.phase === 'waiting' || active?.phase === 'asking'
  const pct = active && active.size > 0 && !waiting
    ? Math.min(100, Math.max(0, Math.floor(active.bytes * 100 / active.size))) : undefined
  return (
    <div className="stage progress">
      <FileMark />
      <h1 className="wrap">{active?.name || stage || '正在连接'}</h1>
      {status && <span className="subtle" role="status">{status}</span>}
      {active && (
        <div className="route">
          <span className="sr-only">{active.incoming ? '接收自' : '发送至'}</span>
          <Icon name={active.incoming ? 'in' : 'out'} />
          <bdi className="truncate">{active.peer}</bdi>
          {active.count > 1 && <span className="measure">{active.index}/{active.count}</span>}
          {pct !== undefined && <span className="measure">{pct}%</span>}
        </div>
      )}
      <progress aria-label="传输进度" max="100" value={pct} />
      <div className="progress-stats">
        {active && active.size > 0 && <span>{fileSize(active.bytes)} / {fileSize(active.size)}</span>}
        <span>{metrics}</span>
      </div>
      <button className="subtle" onClick={() => void dispatch({ action: 'cancel' })}>取消</button>
    </div>
  )
}

export function Receipt({ name, peer, incoming, onDone }: {
  name: string; peer: string; incoming: boolean; onDone: () => void
}) {
  return (
    <div className="stage receipt" role="status">
      <Icon name="done" />
      <h1>{incoming ? '已接收' : '已发送'}</h1>
      <bdi className="wrap">{name}</bdi>
      <bdi className="subtle wrap">{peer}</bdi>
      <button className="primary" onClick={onDone}>完成</button>
    </div>
  )
}

export function Devices({ peers, disabled, dispatch, details }: {
  peers: VisiblePeer[]; disabled: boolean; dispatch: Dispatch; details: (id: string) => void
}) {
  const [refreshing, setRefreshing] = useState(false)
  async function refresh() {
    setRefreshing(true)
    await dispatch({ action: 'refresh' })
    setRefreshing(false)
  }
  return (
    <div className="stage collection">
      <div className="list-title">
        <h1>附近设备</h1>
        <button className="round" onClick={refresh} aria-label="刷新" disabled={refreshing || disabled}>
          <Icon name="refresh" />
        </button>
      </div>
      <div className="list">
        {!peers.length && <p className="subtle">{refreshing ? '正在查找' : '未发现设备'}</p>}
        {peers.map(peer => (
          <button key={peer.id} className="row"
            onClick={() => peer.paired ? details(peer.id) : void dispatch({ action: 'pair', id: peer.id })}
            disabled={disabled || (!peer.online && !peer.paired)}>
            <Icon name="devices" /><PeerLabel peer={peer} />
            {peer.paired ? (
              <><span className="subtle">{peer.online ? '在线' : '离线'}</span><Icon name="next" /></>
            ) : <span className="accent">配对</span>}
          </button>
        ))}
      </div>
    </div>
  )
}
