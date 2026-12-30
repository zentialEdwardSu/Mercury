import { useLanguage } from './i18n'
import { useEffect, useMemo, useRef, useState } from 'react'
import type { Dispatch, HistoryEntry } from './model'
import { fileSize } from './model'
import { Icon } from './Icons'

const pageSize = 36

export function History({ entries, android, dispatch, onClear }: {
  entries: HistoryEntry[]; android: boolean; dispatch: Dispatch; onClear: () => void
}) {
  const { t, message, fileLabel, language } = useLanguage()
  const longDate = useMemo(() => new Intl.DateTimeFormat(language, {
    year: 'numeric', month: 'long', day: 'numeric',
  }), [language])
  const time = useMemo(() => new Intl.DateTimeFormat(language, { hour: '2-digit', minute: '2-digit', hour12: false }), [language])
  const validTime = (entry: HistoryEntry) => Number.isFinite(entry.time) && Math.abs(entry.time) <= 8.64e15
  const dayOf = (entry: HistoryEntry) => validTime(entry) ? longDate.format(entry.time) : undefined
  const [remove, setRemove] = useState<string>()
  const [menu, setMenu] = useState<string>()
  const action = useRef<HTMLButtonElement>(null)
  const hold = useRef<number>(undefined)
  const stopHold = () => window.clearTimeout(hold.current)
  useEffect(() => stopHold, [])
  useEffect(() => {
    if (!menu) return
    action.current?.focus()
    function close(event: Event) {
      if (!action.current?.contains(event.target as Node)) setMenu(undefined)
    }
    // Android may move focus back to the pressed entry on touch release.
    // Keep its action available until focus leaves the row or a new tap starts.
    function focusChanged(event: FocusEvent) {
      if (!action.current?.closest('li')?.contains(event.target as Node)) setMenu(undefined)
    }
    document.addEventListener('pointerdown', close)
    document.addEventListener('focusin', focusChanged)
    return () => {
      document.removeEventListener('pointerdown', close)
      document.removeEventListener('focusin', focusChanged)
    }
  }, [menu])
  const [limit, setLimit] = useState(pageSize)
  const tail = useRef<HTMLLIElement>(null)
  const more = entries.length > limit
  const tailId = more ? entries[limit - 1].id : undefined
  useEffect(() => {
    if (!entries.length) setLimit(pageSize)
  }, [entries.length])
  useEffect(() => {
    const row = tail.current
    if (!row) return
    // Follow the actual last row across snapshot replacements and reflow.
    // Re-observing each batch also fills a tall viewport without a scroll event.
    const observer = new IntersectionObserver(changes => {
      if (tail.current !== row || !changes.some(change => change.isIntersecting)) return
      observer.disconnect()
      setLimit(limit + pageSize)
    }, { root: row.closest('main'), rootMargin: '0px 0px 360px 0px' })
    observer.observe(row)
    return () => observer.disconnect()
  }, [limit, tailId])
  if (entries.length === 0) return <div className="stage"><h1>{t('empty_history')}</h1></div>
  return (
    <div className="stage collection history">
      <div className="list-title">
        <h1>{t('transfer_history')}</h1>
        <button className="round" onClick={onClear} aria-label={t('clear_records')}><Icon name="delete" /></button>
      </div>
      <ol>
        {entries.slice(0, limit).map((entry, i) => {
          const day = dayOf(entry)
          const showDay = day && (i === 0 || day !== dayOf(entries[i - 1]))
          const copyable = entry.incoming && entry.copyable
          const showCopy = () => { setRemove(undefined); setMenu(entry.id) }
          return (
            <li key={entry.id} ref={more && i === limit - 1 ? tail : undefined}>
              {showDay && <h2>{day}</h2>}
              <div className="entry" tabIndex={copyable ? 0 : undefined}
                onContextMenu={event => {
                  if (!copyable) return
                  event.preventDefault()
                  stopHold()
                  showCopy()
                }}
                onPointerDown={event => {
                  if (!copyable || event.pointerType === 'mouse' || (event.target as Element).closest('button')) return
                  stopHold()
                  hold.current = window.setTimeout(showCopy, 500)
                }}
                onPointerUp={stopHold} onPointerCancel={stopHold} onPointerLeave={stopHold}
                onKeyDown={event => {
                  if (!copyable || event.target !== event.currentTarget) return
                  if (event.key === 'ContextMenu' || (event.shiftKey && event.key === 'F10') || event.key === 'Enter') {
                    event.preventDefault()
                    showCopy()
                  }
                }}>
                <span className="sr-only">{entry.incoming ? t('from') : t('to')}</span>
                <Icon name={entry.incoming ? 'in' : 'out'} />
                <div className="entry-file">
                  <bdi className="wrap">{fileLabel(entry.name)}</bdi>
                  <div className="entry-detail">
                    <bdi className="truncate" title={entry.peer}>{entry.peer}</bdi>
                    <span>{fileSize(entry.size)}</span>
                  </div>
                </div>
                <div className="entry-status">
                  <span>{message(entry.status)}</span>
                  {day && <time dateTime={new Date(entry.time).toISOString()}>{time.format(entry.time)}</time>}
                </div>
                {!android && entry.folder && entry.status === 'received' && (
                  <button className="round" aria-label={t('open_folder') + ' ' + entry.name}
                    onClick={() => void dispatch({ action: 'openFolder', id: entry.id })}>
                    <Icon name="folder" />
                  </button>
                )}
                {entry.incoming && entry.deletable && (
                  <button className="round" aria-label={t('delete_file') + ' ' + entry.name}
                    onClick={() => setRemove(remove === entry.id ? undefined : entry.id)}>
                    <Icon name="delete" />
                  </button>
                )}
                {android && entry.incoming && entry.shareable && (
                  <button className="round" aria-label={t('share') + ' ' + entry.name}
                    onClick={() => void dispatch({ action: 'share', id: entry.id })}>
                    <Icon name="share" />
                  </button>
                )}
              </div>
              {copyable && menu === entry.id && <div className="confirm-file">
                <button ref={action} className="copy-history"
                  onKeyDown={event => {
                    if (event.key !== 'Escape') return
                    event.preventDefault()
                    event.currentTarget.parentElement?.parentElement?.querySelector<HTMLElement>('.entry')?.focus()
                    setMenu(undefined)
                  }}
                  onClick={async () => {
                    if (await dispatch({ action: 'copyReceived', id: entry.id })) setMenu(undefined)
                  }}><Icon name="clipboard" />{t('copy_received')}</button>
              </div>}
              {remove === entry.id && entry.deletable && (
                <div className="confirm-file">
                  <button onClick={() => setRemove(undefined)}>{t('cancel')}</button>
                  <button onClick={() => {
                    setRemove(undefined)
                    void dispatch({ action: 'deleteReceived', id: entry.id })
                  }}>{t('confirm_delete')}</button>
                </div>
              )}
            </li>
          )
        })}
      </ol>
    </div>
  )
}
