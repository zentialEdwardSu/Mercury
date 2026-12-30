import { useLanguage } from './i18n'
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
  const { t, message } = useLanguage()
  if (!error) return null
  const tone = noticeTone(error)
  return (
    <div className={'notice ' + tone} role={tone === 'error' ? 'alert' : 'status'}>
      <Icon name={tone === 'error' ? 'warning' : tone === 'success' ? 'done' : 'info'} /><span className="wrap">{message(error)}</span>
      <button className="round" aria-label={t('dismiss')} onClick={dismiss}><Icon name="remove" /></button>
    </div>
  )
}

export function Modal({ title, hideTitle, busy, close, children, error, dismiss, windowControls }: {
  title: string; hideTitle?: boolean; busy?: boolean; close: () => void; children: ReactNode
} & Pick<LayerProps, 'error' | 'dismiss' | 'windowControls'>) {
  const ref = useRef<HTMLDialogElement>(null)
  const titleId = useId()
  useEffect(() => {
    const dialog = ref.current!
    dialog.showModal()
    const input = dialog.querySelector('input, textarea') as HTMLInputElement | HTMLTextAreaElement | null
    if (input) input.select()
    else dialog.querySelector('h1')?.focus()
    return () => dialog.close()
  }, [])
  return (
    <dialog ref={ref} aria-labelledby={hideTitle ? undefined : titleId} aria-label={hideTitle ? title : undefined} onCancel={event => {
      event.preventDefault()
      if (!busy) close()
    }}>
      <div className="modal">
        {!hideTitle && <h1 className="wrap" id={titleId} tabIndex={-1}>{title}</h1>}
        {children}
        <Alert error={error} dismiss={dismiss} />
      </div>
      {/* showModal makes the rest of the document inert, including the header. */}
      {windowControls && <div className="dialog-titlebar" data-tauri-drag-region="">{windowControls}</div>}
    </dialog>
  )
}

function Actions({ accept, cancel, cancelLabel, disabled, danger }: {
  accept: string
  cancel: () => void
  cancelLabel?: string
  disabled?: boolean
  danger?: boolean
}) {
  const { t } = useLanguage()
  return (
    <div className="actions">
      <button type="button" className="subtle" disabled={disabled} onClick={cancel}>{cancelLabel ?? t('cancel')}</button>
      <button type="submit" className={danger ? 'primary danger' : 'primary'} disabled={disabled}>{accept}</button>
    </div>
  )
}

export function PromptDialog({ prompt, dispatch, ...layer }: { prompt: RequestPrompt } & LayerProps) {
  const { t, message } = useLanguage()
  const [pin, setPin] = useState('')
  const [sending, setSending] = useState(false)
  const pinRef = useRef<HTMLInputElement>(null)
  const isReceive = prompt.kind === 'receive'
  const isPin = prompt.kind === 'pin'
  const invite = prompt.kind === 'invite'
  const supplied = prompt.message ?? ''
  const promptText = invite ? '' : isReceive ? supplied : message(supplied)
  const titles = {
    invite: t('invitation'),
    receive: t('receive_files'),
    code: t('pairing_code'),
    pin: t('enter_code'),
    confirm: t('confirm'),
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
    <Modal busy={sending} title={titles[prompt.kind]} close={reject} {...layer}>
      {prompt.protocol === 'lyra' && <p className="subtle">{t('mi_unverified')}</p>}
      {prompt.peer && (isReceive || invite || !supplied.includes(prompt.peer)) && (
        <bdi className={invite ? 'wrap invitation-peer' : 'wrap'}>{prompt.peer}</bdi>
      )}
      {promptText && (!isPin || prompt.message !== 'enter_code') && (
        <p className="wrap message">{promptText}</p>
      )}
      {isReceive && (prompt.count || prompt.size != null) && (
        <div className="measure offer">
          {prompt.count && prompt.count > 1
            ? <span>{t('file_count', prompt.count)}</span> : null}
          {prompt.size != null && <span>{fileSize(prompt.size)}</span>}
        </div>
      )}
      {prompt.kind === 'code' ? (
        <>
          <div className="pin">{prompt.code?.replace(/^(\d{3})(\d{3})$/, '$1 $2')}</div>
          <button className="subtle" disabled={sending} onClick={reject}>{t('cancel')}</button>
        </>
      ) : (
        <form onSubmit={submit}>
          {isPin && (
            <input type="text" inputMode="numeric" pattern="[0-9]{6}" required className="pin"
              ref={pinRef} aria-label={t('pin')} autoComplete="off" spellCheck={false} value={pin}
              onChange={e => setPin(e.target.value.replace(/\D/g, '').slice(0, 6))} />
          )}
          <Actions cancel={reject} disabled={sending}
            cancelLabel={isReceive || invite || prompt.kind === 'confirm' ? t('decline') : t('cancel')}
            accept={isPin ? t('pair') : isReceive ? (prompt.count ?? 1) > 1 ? t('accept_all') : t('accept') : t('allow')} />
        </form>
      )}
    </Modal>
  )
}

interface EditProps extends LayerProps {
  close: () => void
}

export function RenameDialog({ name, dispatch, close, ...layer }: EditProps & { name: string }) {
  const { t, message } = useLanguage()
  const [draft, setDraft] = useState(name)
  const [validation, setValidation] = useState('')
  const [saving, setSaving] = useState(false)
  const value = draft.trim()
  async function submit(event: FormEvent) {
    event.preventDefault()
    if (!value) return setValidation('name_required')
    if (new TextEncoder().encode(value).length > 48) return setValidation('name_too_long')
    if (saving) return
    setSaving(true)
    if (name === value || await dispatch({ action: 'rename', name: value })) close()
    setSaving(false)
  }
  return (
    <Modal busy={saving} title={t('name')} close={close} {...layer}>
      <form onSubmit={submit}>
        <input aria-label={t('name')} value={draft} autoComplete="off" spellCheck="false"
          aria-invalid={!!validation} disabled={saving}
          onChange={e => { setDraft(e.target.value); setValidation('') }} />
        {validation && <p className="alert" role="alert">{message(validation)}</p>}
        <Actions cancel={close} accept={t('save')} disabled={saving} />
      </form>
    </Modal>
  )
}

export function ClearDialog({ close, dispatch, ...layer }: EditProps) {
  const { t } = useLanguage()
  const [busy, setBusy] = useState(false)
  return (
    <Modal busy={busy} title={t('clear_history')} close={close} {...layer}>
      <p className="subtle">{t('files_kept')}</p>
      <form onSubmit={async e => {
        e.preventDefault()
        if (busy) return
        setBusy(true)
        try {
          if (await dispatch({ action: 'clear' })) close()
        } finally {
          setBusy(false)
        }
      }}>
        <Actions disabled={busy} cancel={close} accept={t('clear')} danger />
      </form>
    </Modal>
  )
}

export function PeerDialog({ peer, dispatch, close, ...layer }: EditProps & { peer: VisiblePeer }) {
  const { t } = useLanguage()
  const [confirm, setConfirm] = useState(false)
  const [busy, setBusy] = useState(false)
  async function run(action: 'forget' | 'endSession' | 'auto') {
    if (busy) return
    setBusy(true)
    try {
      if (action === 'auto') await dispatch({ action, id: peer.id, value: !peer.auto })
      else if (await dispatch({ action, id: peer.id })) close()
    } finally {
      setBusy(false)
    }
  }
  const cancel = confirm ? () => setConfirm(false) : close
  const route = peer.route === 'lan' ? t('route_lan') : peer.route === 'direct' ? t('route_direct') : peer.route === 'bluetooth' ? t('route_bluetooth') : ''
  const upgrade = peer.upgradeCandidates?.[0]
  async function switchRoute(path: 'lan' | 'direct') {
    if (busy) return
    setBusy(true)
    try {
      await dispatch({ action: 'upgradeRoute', id: peer.id, path })
    } finally {
      setBusy(false)
    }
  }
  return (
    <Modal busy={busy} title={confirm ? t('forget_confirm') : peer.name} close={cancel} {...layer}>
      {confirm && <bdi className="wrap">{peer.name}</bdi>}
      {peer.shortId && <span className="measure">{peer.shortId}</span>}
      {route && !confirm && <span className="subtle">{route}</span>}
      {upgrade && !confirm && (
        <button className="subtle" disabled={busy} onClick={() => void switchRoute(upgrade.path)}>
          {upgrade.path === 'lan' ? t('switch_to_lan') : t('switch_to_direct')}
        </button>
      )}
      {peer.temporary ? (
        <>
          <p>{t('session_info')}</p>
          <div className="actions">
            <button className="accent" disabled={busy} onClick={() => void run('endSession')}>{t('end_session')}</button>
            <button className="primary" disabled={busy} onClick={close}>{t('done')}</button>
          </div>
        </>
      ) : peer.forgetPending ? (
        <>
          <p>{t('forget_retry')}</p>
          <div className="actions">
            <button className="accent" disabled={busy} onClick={() => void run('forget')}>{t('retry_now')}</button>
            <button className="primary" disabled={busy} onClick={close}>{t('done')}</button>
          </div>
        </>
      ) : confirm ? (
        <form onSubmit={async e => {
          e.preventDefault()
          await run('forget')
        }}>
          <p>{t('forget_notice')}</p>
          <Actions disabled={busy} cancel={cancel} accept={t('forget')} danger />
        </form>
      ) : (
        <>
          <button className="option" role="switch" aria-checked={peer.auto}
            disabled={busy} onClick={() => void run('auto')}>
            {t('auto_accept')}<span />
          </button>
          <div className="actions">
            <button className="accent" disabled={busy} onClick={() => setConfirm(true)}>{t('forget_device')}</button>
            <button className="primary" disabled={busy} onClick={close}>{t('done')}</button>
          </div>
        </>
      )}
    </Modal>
  )
}
