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

function checkDimensions(width: number, height: number) {
  if (width <= 0 || height <= 0 || width > 16384 || height > 16384 || width * height > 100_000_000) {
    throw new Error('too_large')
  }
}

// Read dimensions from the encoded header before allocating a bitmap or
// placing an untrusted PNG in the preview. Fail closed on truncated headers.
async function checkImage(file: File) {
  if (!file.size || file.size > 25 * 1024 * 1024) throw new Error('too_large')
  const view = new DataView(await file.slice(0, 1024 * 1024).arrayBuffer())
  const tag = (at: number) => view.getUint32(at)
  const little = (at: number) => view.getUint16(at, true)
  if (file.type === 'image/png' && tag(0) === 0x89504e47 && tag(4) === 0x0d0a1a0a &&
      tag(8) === 13 && tag(12) === 0x49484452) {
    return checkDimensions(tag(16), tag(20))
  }
  if (file.type === 'image/gif' && tag(0) === 0x47494638) {
    return checkDimensions(little(6), little(8))
  }
  if (file.type === 'image/bmp' && little(0) === 0x4d42) {
    if (view.getUint32(14, true) === 12) return checkDimensions(little(18), little(20))
    return checkDimensions(view.getInt32(18, true), Math.abs(view.getInt32(22, true)))
  }
  if (file.type === 'image/webp' && tag(0) === 0x52494646 && tag(8) === 0x57454250) {
    const codec = tag(12)
    if (codec === 0x56503858) { // VP8X
      const dimension = (at: number) => 1 + little(at) + (view.getUint8(at + 2) << 16)
      return checkDimensions(dimension(24), dimension(27))
    }
    if (codec === 0x5650384c) { // VP8L
      const size = view.getUint32(21, true)
      return checkDimensions(1 + (size & 0x3fff), 1 + ((size >>> 14) & 0x3fff))
    }
    if (codec === 0x56503820) return checkDimensions(little(26) & 0x3fff, little(28) & 0x3fff)
  }
  if (file.type === 'image/jpeg' && view.getUint16(0) === 0xffd8) {
    let at = 2
    while (at < view.byteLength && view.getUint8(at++) === 0xff) {
      while (view.getUint8(at) === 0xff) at++
      const marker = view.getUint8(at++)
      const length = view.getUint16(at)
      if (length < 2 || marker === 0xda || marker === 0xd9) break
      if (marker >= 0xc0 && marker <= 0xcf && ![0xc4, 0xc8, 0xcc].includes(marker)) {
        return checkDimensions(view.getUint16(at + 5), view.getUint16(at + 3))
      }
      at += length
    }
  }
  throw new Error('invalid_source')
}

function pngUrl(value: string) {
  const prefix = 'data:image/png;base64,'
  if (!value.startsWith(prefix) || value.length === prefix.length) throw new Error('invalid_source')
  return value
}

async function png(file: File) {
  await checkImage(file)
  if (file.type === 'image/png') {
    const url = await new Promise<string>((resolve, reject) => {
      const reader = new FileReader()
      reader.onload = () => resolve(String(reader.result))
      reader.onerror = reader.onabort = reject
      reader.readAsDataURL(file)
    })
    return pngUrl(url)
  }
  const source = await createImageBitmap(file)
  try {
    checkDimensions(source.width, source.height)
    const canvas = document.createElement('canvas')
    canvas.width = source.width
    canvas.height = source.height
    const context = canvas.getContext('2d')
    if (!context) throw new Error('invalid_source')
    context.drawImage(source, 0, 0)
    return pngUrl(canvas.toDataURL('image/png'))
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
    <Modal busy={busy} hideTitle title={t('clipboard')} close={close} {...layer}>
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
