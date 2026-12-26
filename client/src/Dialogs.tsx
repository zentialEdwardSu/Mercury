import { useEffect, useId, useRef, useState } from 'react'
import type { FormEvent, ReactNode } from 'react'
import type { Dispatch, RequestPrompt, VisiblePeer } from './model'
import { Icon } from './Icons'
import { noticeTone } from './diagnostics'
import { fileSize } from './model'

interface LayerProps {
  dispatch: Dispatch
  error?: string | null
  dismiss: () => void
  windowControls?: ReactNode
}

export function Alert({ error, dismiss }: Pick<LayerProps, 'error' | 'dismiss'>) {
  if (!error) return null
  const tone = noticeTone(error)
  return (
    <div className={'notice ' + tone} role={tone === 'error' ? 'alert' : 'status'}>
      <Icon name={tone === 'error' ? 'warning' : tone === 'success' ? 'done' : 'info'} /><span className="wrap">{error}</span>
      <button className="round" aria-label="关闭提示" onClick={dismiss}><Icon name="remove" /></button>
    </div>
  )
}

function Modal({ title, close, children, error, dismiss, windowControls }: {
  title: string; close: () => void; children: ReactNode
} & Pick<LayerProps, 'error' | 'dismiss' | 'windowControls'>) {
  const ref = useRef<HTMLDialogElement>(null)
  const titleId = useId()
  useEffect(() => {
    const dialog = ref.current!
    dialog.showModal()
    const input = dialog.querySelector('input')
    if (input) input.select()
    else dialog.querySelector('h1')?.focus()
    return () => dialog.close()
  }, [])
  return (
    <dialog ref={ref} aria-labelledby={titleId} onCancel={event => {
      event.preventDefault()
      close()
    }}>
      <div className="modal">
        <h1 className="wrap" id={titleId} tabIndex={-1}>{title}</h1>
        {children}
        <Alert error={error} dismiss={dismiss} />
      </div>
      {/* showModal makes the rest of the document inert, including the header. */}
      {windowControls && <div className="dialog-titlebar" data-tauri-drag-region="">{windowControls}</div>}
    </dialog>
  )
}

function Actions({ accept, cancel, cancelLabel = '取消', disabled, danger }: {
  accept: string
  cancel: () => void
  cancelLabel?: string
  disabled?: boolean
  danger?: boolean
}) {
  return (
    <div className="actions">
      <button type="button" className="subtle" disabled={disabled} onClick={cancel}>{cancelLabel}</button>
      <button type="submit" className={danger ? 'primary danger' : 'primary'} disabled={disabled}>{accept}</button>
    </div>
  )
}

export function PromptDialog({ prompt, dispatch, ...layer }: { prompt: RequestPrompt } & LayerProps) {
  const [pin, setPin] = useState('')
  const [sending, setSending] = useState(false)
  const pinRef = useRef<HTMLInputElement>(null)
  const isReceive = prompt.kind === 'receive'
  const isPin = prompt.kind === 'pin'
  const titles = {
    receive: '接收文件',
    code: '配对码',
    pin: '输入配对码',
    confirm: '确认',
  }
  async function respond(value: string) {
    if (sending) return
    setSending(true)
    await dispatch({ action: 'respond', id: prompt.id, value })
    setSending(false)
  }
  const reject = () => void respond('no')
  function submit(event: FormEvent) {
    event.preventDefault()
    if (isPin && !/^\d{6}$/.test(pin)) {
      pinRef.current?.focus()
      return
    }
    void respond(isPin ? pin : 'yes')
  }
  return (
    <Modal title={titles[prompt.kind]} close={reject} {...layer}>
      {prompt.peer && !prompt.message.includes(prompt.peer) && <bdi className="wrap">{prompt.peer}</bdi>}
      {prompt.message && prompt.message !== titles[prompt.kind] && (
        <p className="wrap message">{prompt.message}</p>
      )}
      {isReceive && (prompt.count || prompt.size != null) && (
        <div className="measure offer">
          {prompt.count && prompt.count > 1 && !prompt.message.includes(prompt.count + ' 个文件')
            ? <span>{prompt.count} 个文件</span> : null}
          {prompt.size != null && <span>{fileSize(prompt.size)}</span>}
        </div>
      )}
      {prompt.kind === 'code' ? (
        <>
          <div className="pin">{prompt.code?.replace(/^(\d{3})(\d{3})$/, '$1 $2')}</div>
          <button className="subtle" disabled={sending} onClick={reject}>取消</button>
        </>
      ) : (
        <form onSubmit={submit}>
          {isPin && (
            <input type="text" inputMode="numeric" pattern="[0-9]{6}" required className="pin"
              ref={pinRef} aria-label="六位配对码" autoComplete="off" spellCheck={false} value={pin}
              onChange={e => setPin(e.target.value.replace(/\D/g, '').slice(0, 6))} />
          )}
          <Actions cancel={reject} disabled={sending}
            cancelLabel={isReceive || prompt.kind === 'confirm' ? '拒绝' : '取消'}
            accept={isPin ? '配对' : isReceive ? (prompt.count ?? 1) > 1 ? '全部接收' : '接收' : '允许'} />
        </form>
      )}
    </Modal>
  )
}

interface EditProps extends LayerProps {
  close: () => void
}

export function RenameDialog({ name, dispatch, close, ...layer }: EditProps & { name: string }) {
  const [draft, setDraft] = useState(name)
  const [validation, setValidation] = useState('')
  const [saving, setSaving] = useState(false)
  const value = draft.trim()
  async function submit(event: FormEvent) {
    event.preventDefault()
    if (!value) return setValidation('请输入本机名称')
    if (new TextEncoder().encode(value).length > 48) return setValidation('名称过长，请缩短至 48 字节内')
    if (saving) return
    setSaving(true)
    if (name === value || await dispatch({ action: 'rename', name: value })) close()
    setSaving(false)
  }
  return (
    <Modal title="本机名称" close={close} {...layer}>
      <form onSubmit={submit}>
        <input aria-label="本机名称" value={draft} autoComplete="off" spellCheck="false"
          aria-invalid={!!validation} disabled={saving}
          onChange={e => { setDraft(e.target.value); setValidation('') }} />
        {validation && <p className="alert" role="alert">{validation}</p>}
        <Actions cancel={close} accept="保存" disabled={saving} />
      </form>
    </Modal>
  )
}

export function ClearDialog({ close, dispatch, ...layer }: EditProps) {
  return (
    <Modal title="清空传输记录？" close={close} {...layer}>
      <p className="subtle">已接收的文件会保留。</p>
      <form onSubmit={async e => {
        e.preventDefault()
        if (await dispatch({ action: 'clear' })) close()
      }}>
        <Actions cancel={close} accept="清空" danger />
      </form>
    </Modal>
  )
}

export function PeerDialog({ peer, dispatch, close, ...layer }: EditProps & { peer: VisiblePeer }) {
  const [confirm, setConfirm] = useState(false)
  const cancel = confirm ? () => setConfirm(false) : close
  return (
    <Modal title={confirm ? '忘记这台设备？' : peer.name} close={cancel} {...layer}>
      {confirm && <bdi className="wrap">{peer.name}</bdi>}
      {peer.shortId && <span className="measure">{peer.shortId}</span>}
      {peer.forgetPending ? (
        <>
          <p>正在等待对方确认解除配对。双方打开 Mercury 后会自动重试，期间暂停收发文件。</p>
          <div className="actions">
            <button className="accent" onClick={async () => {
              if (await dispatch({ action: 'forget', id: peer.id })) close()
            }}>立即重试</button>
            <button className="primary" onClick={close}>完成</button>
          </div>
        </>
      ) : confirm ? (
        <form onSubmit={async e => {
          e.preventDefault()
          if (await dispatch({ action: 'forget', id: peer.id })) close()
        }}>
          <p>双方会在对方确认收到请求后解除配对。对方离线时会保留配对并暂停收发文件。</p>
          <Actions cancel={cancel} accept="忘记" danger />
        </form>
      ) : (
        <>
          <button className="option" role="switch" aria-checked={peer.auto}
            onClick={() => void dispatch({ action: 'auto', id: peer.id, value: !peer.auto })}>
            自动接收<span />
          </button>
          <div className="actions">
            <button className="accent" onClick={() => setConfirm(true)}>忘记设备</button>
            <button className="primary" onClick={close}>完成</button>
          </div>
        </>
      )}
    </Modal>
  )
}
