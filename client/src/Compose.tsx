import { useEffect, useState } from 'react'
import type { ReactNode } from 'react'
import { Modal } from './Dialogs'
import { useLanguage } from './i18n'
import type { Dispatch } from './model'

export type Paste = { text: string } | { image: File }

export function pasted(data: DataTransfer | null): Paste | null {
  if (!data) return null
  const image = Array.from(data.files).find(file => file.type.startsWith('image/'))
  if (image) return { image }
  const text = data.getData('text/plain')
  return text ? { text } : null
}

async function png(file: File) {
  if (file.type === 'image/png') {
    return new Promise<string>((resolve, reject) => {
      const reader = new FileReader()
      reader.onload = () => resolve(String(reader.result))
      reader.onerror = reject
      reader.readAsDataURL(file)
    })
  }
  const source = await createImageBitmap(file)
  try {
    const canvas = document.createElement('canvas')
    canvas.width = source.width
    canvas.height = source.height
    canvas.getContext('2d')!.drawImage(source, 0, 0)
    return canvas.toDataURL('image/png')
  } finally {
    source.close()
  }
}

// The only clipboard read is the user's own paste event. The preview is local
// until Add is pressed, and selecting a destination remains a separate action.
export function Compose({ initial, dispatch, close, ...layer }: {
  initial: Paste; dispatch: Dispatch; close: () => void
  error?: string | null; dismiss: () => void; windowControls?: ReactNode
}) {
  const { t } = useLanguage()
  const [text, setText] = useState('text' in initial ? initial.text : '')
  const [image, setImage] = useState('image' in initial ? initial.image : undefined)
  const [preview, setPreview] = useState('')
  const [failed, setFailed] = useState(false)
  const [busy, setBusy] = useState(false)
  useEffect(() => {
    setPreview('')
    setFailed(false)
    if (!image) return
    let expired = false
    png(image).then(result => {
      if (!expired) setPreview(result)
    }).catch(() => { if (!expired) setFailed(true) })
    return () => { expired = true }
  }, [image])

  return (
    <Modal hideTitle title={t('clipboard')} close={close} {...layer}>
      <form onSubmit={async event => {
        event.preventDefault()
        if (busy || (image && !failed ? !preview : !text.trim())) return
        setBusy(true)
        const ok = await dispatch(image && !failed ? { action: 'addContent', image: preview } : { action: 'addContent', text })
        if (ok) close()
        else setBusy(false)
      }}>
        {image && !failed ? (
          preview ? <img className="paste-image" src={preview} alt={t('preview')} /> :
            <progress aria-label={t('preview')} />
        ) : <>
          {failed && <p role="alert" className="alert">{t('paste_failed')}</p>}
          <textarea rows={5} aria-label={t('paste_here')} placeholder={t('paste_here')} disabled={busy}
            value={text} onChange={e => setText(e.target.value)}
            onPaste={event => {
              const paste = pasted(event.clipboardData)
              if (paste && 'image' in paste) {
                event.preventDefault()
                setImage(paste.image)
              }
            }} />
        </>}
        <div className="actions">
          <button type="button" className="subtle" onClick={close} disabled={busy}>{t('cancel')}</button>
          <button type="submit" className="primary" disabled={busy || (image && !failed ? !preview : !text.trim())}>{t('add_preview')}</button>
        </div>
      </form>
    </Modal>
  )
}
