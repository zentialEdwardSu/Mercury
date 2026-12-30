import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react'
import type { PointerEvent } from 'react'
import { useLanguage } from './i18n'
import { Icon } from './Icons'
import type { Completion, Dispatch } from './model'
import './gallery.css'

function FileIcon({ name, multiple }: { name: string; multiple?: boolean }) {
  return <Icon name={multiple ? 'files' : /\.(png|jpe?g|webp|gif|bmp)$/i.test(name) ? 'image' : 'file'} />
}

type Operation = 'openReceived' | 'openFolder' | 'copyReceived'

function taskSurface(target: EventTarget | null) {
  return target instanceof Element && !target.closest('.gallery-files, .gallery-actions, .gallery-arrow, .gallery-done, .gallery-edit')
}

export function Gallery({ items, current, dispatch, select, edit, hasDraft }: {
  items: Completion[]; current: Completion; dispatch: Dispatch
  select: (id: string) => void; edit: () => void; hasDraft: boolean
}) {
  const { t, fileLabel } = useLanguage()
  const [chosen, setChosen] = useState<Record<string, string>>({})
  const [working, setWorking] = useState(false)
  const { files, incoming, peer, total } = current
  const file = files.find(f => f.id === chosen[current.id]) ?? files[0]
  const partial = files.length < total
  const index = items.findIndex(item => item.id === current.id)
  const multiple = items.length > 1
  const latestItems = useRef(items)
  useLayoutEffect(() => { latestItems.current = items }, [items])
  const gallery = useRef<HTMLElement>(null)
  const group = useRef<HTMLDivElement>(null)
  const drag = useRef<{ pointer: number; x: number; y: number } | null>(null)
  const fileTap = useRef<{ pointer: number; x: number; y: number } | null>(null)
  const suppressClick = useRef(false)
  const wheel = useRef({ at: 0, distance: 0, moved: false })
  const move = useCallback((step: number) => {
    const item = items[index + step]
    if (item && !working) select(item.id)
  }, [index, items, select, working])

  useEffect(() => {
    group.current?.querySelector('[aria-pressed="true"]')?.scrollIntoView({ block: 'nearest', inline: 'center' })
  }, [current.id, multiple])

  useEffect(() => {
    const section = gallery.current
    if (!section || !multiple || working) return
    // A trackpad flick produces a stream of smaller deltas, including inertia.
    // Consume just one task per gesture and leave the file picker independent.
    function onWheel(event: WheelEvent) {
      if (event.ctrlKey || !taskSurface(event.target)) return
      const delta = Math.abs(event.deltaX) > Math.abs(event.deltaY) ? event.deltaX : event.deltaY
      if (!delta) return
      const state = wheel.current
      if (event.timeStamp - state.at > 160 || state.distance * delta < 0) {
        state.distance = 0
        state.moved = false
      }
      state.at = event.timeStamp
      if (!state.moved && !items[index + Math.sign(delta)]) return
      event.preventDefault()
      if (state.moved) return
      state.distance += delta
      if (event.deltaMode !== 0 || Math.abs(state.distance) >= 24) {
        state.moved = true
        move(Math.sign(delta))
      }
    }
    section.addEventListener('wheel', onWheel, { passive: false })
    return () => section.removeEventListener('wheel', onWheel)
  }, [index, items, move, multiple, working])

  function startDrag(event: PointerEvent<HTMLElement>) {
    suppressClick.current = false
    if (!multiple || working || event.button !== 0 || drag.current || !taskSurface(event.target)) return
    drag.current = { pointer: event.pointerId, x: event.clientX, y: event.clientY }
    // Capture on the original button so a tap still selects its thumbnail.
    const owner = (event.target as Element).closest('button') ?? event.currentTarget
    if (event.buttons & 1) {
      try { owner.setPointerCapture(event.pointerId) }
      catch { drag.current = null }
    }
  }

  function endDrag(event: PointerEvent<HTMLElement>) {
    const start = drag.current
    if (start?.pointer !== event.pointerId) return
    drag.current = null
    const dx = event.clientX - start.x
    const dy = event.clientY - start.y
    if (Math.abs(dx) <= Math.abs(dy) || Math.abs(dx) < 10) return
    suppressClick.current = true
    if (Math.abs(dx) >= 36) move(dx < 0 ? 1 : -1)
  }

  function chooseFile(id: string) {
    setChosen(previous => previous[current.id] === id ? previous : { ...previous, [current.id]: id })
  }

  async function finish(operation?: Operation) {
    if (working) return
    setWorking(true)
    try {
      if (operation && (!file || !await dispatch({ action: operation, id: file.id }))) return
      // Only advance after a successful action on this exact task and file.
      if (await dispatch({ action: 'dismissCompletion', id: current.id })) {
        const latest = latestItems.current
        const position = latest.findIndex(item => item.id === current.id)
        const next = position < 0 ? latest[Math.min(index, latest.length - 1)]
          : latest[position + 1] ?? latest[position - 1]
        if (next) select(next.id)
      }
    } finally {
      setWorking(false)
    }
  }

  return (
    <section ref={gallery} className="stage gallery" aria-label={t('gallery')}
      onPointerDown={startDrag} onPointerUp={endDrag} onPointerCancel={() => { drag.current = null }}
      onClickCapture={event => {
        if (suppressClick.current && event.detail > 0) {
          suppressClick.current = false
          event.preventDefault()
          event.stopPropagation()
        }
      }}
      onKeyDown={event => {
        if (!multiple || (event.target as Element).closest('.gallery-files')) return
        if (event.key === 'ArrowLeft' || event.key === 'ArrowRight') {
          event.preventDefault()
          move(event.key === 'ArrowLeft' ? -1 : 1)
        }
      }}>
      {multiple && <div className="gallery-picker">
        <button className="round gallery-arrow" aria-label={t('previous_task')} title={t('previous_task')}
          disabled={working || index === 0} onClick={() => move(-1)}><Icon name="previous" /></button>
        <div ref={group} className="gallery-strip" role="group" aria-label={t('gallery')}>
          {items.map(item => (
            <button key={item.id} aria-pressed={item.id === current.id} disabled={working}
              aria-label={fileLabel(item.name) + ' · ' + item.peer} onClick={() => select(item.id)}>
              <FileIcon name={item.name} multiple={item.total > 1} />
              <bdi>{fileLabel(item.name)}</bdi>
            </button>
          ))}
        </div>
        <button className="round gallery-arrow" aria-label={t('next_task')} title={t('next_task')}
          disabled={working || index === items.length - 1} onClick={() => move(1)}><Icon name="next" /></button>
      </div>}
      <div className="gallery-result" role="status">
        <div className="gallery-peer subtle">
          <Icon name={partial ? 'warning' : 'done'} />
          <span>{t(incoming ? 'from' : 'sent_to')}</span>
          <bdi className="truncate">{peer}</bdi>
          {partial && <span className="measure">{files.length} / {total}</span>}
        </div>
        <h1 className="wrap"><bdi>{file?.name ?? fileLabel(current.name)}</bdi></h1>
      </div>
      {files.length > 1 && <div className="gallery-files" key={current.id} role="group" aria-label={t('select_file')}>
        {files.map(item => (
          <button key={item.id} aria-pressed={item === file} aria-label={item.name} title={item.name}
            disabled={working} onClick={() => chooseFile(item.id)}
            onPointerDown={event => {
              // Chromium can suppress the first synthetic click after a swipe.
              if (event.isPrimary && event.pointerType === 'touch') {
                fileTap.current = { pointer: event.pointerId, x: event.clientX, y: event.clientY }
              }
            }}
            onPointerCancel={() => { fileTap.current = null }}
            onPointerUp={event => {
              const tap = fileTap.current
              if (tap?.pointer !== event.pointerId) return
              fileTap.current = null
              if (!working && Math.hypot(event.clientX - tap.x, event.clientY - tap.y) < 8) chooseFile(item.id)
            }}>
            <FileIcon name={item.name} />
            <bdi className="truncate">{item.name}</bdi>
          </button>
        ))}
      </div>}
      {incoming && file && <div className="gallery-actions">
        <button className="round secondary" aria-label={t('open_received')} title={t('open_received')}
          disabled={working} onClick={() => void finish('openReceived')}>
          <Icon name="open" />
        </button>
        {file.folder && <button className="round secondary" aria-label={t('show_folder')} title={t('show_folder')}
          disabled={working} onClick={() => void finish('openFolder')}>
          <Icon name="folder" />
        </button>}
        {file.copyable && <button className="round secondary" aria-label={t('copy_received')} title={t('copy_received')}
          disabled={working} onClick={() => void finish('copyReceived')}>
          <Icon name="clipboard" />
        </button>}
      </div>}
      <button className="primary gallery-done" disabled={working} onClick={() => void finish()}>{t('done')}</button>
      {hasDraft && <button className="subtle gallery-edit" disabled={working} onClick={edit}>
        <Icon name="rename" />{t('edit_draft')}
      </button>}
    </section>
  )
}
