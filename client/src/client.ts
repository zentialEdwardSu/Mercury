import { invoke, isTauri } from '@tauri-apps/api/core'
import { getCurrentWebview } from '@tauri-apps/api/webview'
import { useCallback, useEffect, useRef, useState } from 'react'
import { logAction, logChanges } from './diagnostics'
import type { Action, Dispatch, Snapshot } from './model'

type Update = (next: Snapshot, previous: Snapshot | undefined) => void

function errorText(error: unknown) {
  if (typeof error === 'string' && error.trim()) return error
  if (error instanceof Error && error.message) return error.message
  return '操作失败，请重试'
}

export function useMercury(onUpdate: Update) {
  const [snapshot, setSnapshot] = useState<Snapshot>()
  const [failure, setFailure] = useState('')
  const [dragging, setDragging] = useState(false)
  const [working, setWorking] = useState(false)
  const pending = useRef(new Set<string>())
  const latest = useRef<Snapshot | undefined>(undefined)
  const sequence = useRef(0)
  const applied = useRef(0)
  const pollError = useRef(false)

  const dispatch: Dispatch = useCallback(async ({ action, ...data }: Action) => {
    const locked = pending.current
    const background = action === 'snapshot' || action === 'foreground'
    // Sending or pairing may take more than one poll. Keep the prompt and
    // cancel paths available, but never submit a second copy of an action.
    if (!background && locked.has(action)) return false
    if (!background) {
      locked.add(action)
      setWorking(true)
      setFailure('')
    }
    const ticket = ++sequence.current
    try {
      const next = await invoke<Snapshot>('mercury', { action, data })
      if (ticket > applied.current) {
        applied.current = ticket
        if (pollError.current) {
          setFailure('')
          pollError.current = false
        }
        logChanges(next, latest.current)
        onUpdate(next, latest.current)
        latest.current = next
        setSnapshot(next)
      }
      logAction(action, false)
      return !next.error
    } catch (error) {
      logAction(action, true)
      if (!background || ticket > applied.current) {
        pollError.current = background
        setFailure(errorText(error))
      }
      return false
    } finally {
      if (!background) {
        locked.delete(action)
        setWorking(locked.size > 0)
      }
    }
  }, [onUpdate])

  useEffect(() => {
    if (!isTauri() && !('__TAURI_INTERNALS__' in window)) {
      setFailure('请在 Mercury 应用中打开')
      return
    }
    let polling = false
    function poll() {
      if (document.hidden || polling) return
      polling = true
      void dispatch({ action: 'snapshot' }).finally(() => { polling = false })
    }
    function visibility() {
      setDragging(false)
      void dispatch({ action: 'foreground', value: !document.hidden })
    }
    visibility()
    let last = 0
    const timer = window.setInterval(() => {
      if (latest.current?.busy || latest.current?.active || performance.now() - last >= 500) {
        last = performance.now()
        poll()
      }
    }, 180)
    document.addEventListener('visibilitychange', visibility)
    return () => {
      window.clearInterval(timer)
      document.removeEventListener('visibilitychange', visibility)
    }
  }, [dispatch])

  const desktop = snapshot?.android === false
  useEffect(() => {
    if (!desktop) return
    let stopped = false
    const unsubscribe = getCurrentWebview().onDragDropEvent(({ payload }) => {
      if (stopped) return
      const available = !latest.current?.prompt && !latest.current?.active &&
        !latest.current?.busy && !document.querySelector('dialog[open]')
      setDragging(available && (payload.type === 'enter' || payload.type === 'over'))
      if (available && payload.type === 'drop' && payload.paths.length) {
        void dispatch({ action: 'add', paths: payload.paths })
      }
    }).catch(() => {
      if (!stopped) setFailure('无法拖入文件，请点击选择文件')
    })
    return () => {
      stopped = true
      void unsubscribe.then(stop => stop?.())
    }
  }, [desktop, dispatch])

  function dismiss() {
    setFailure('')
    if (snapshot?.error) void dispatch({ action: 'dismiss' })
  }

  return { snapshot, dispatch, error: failure || snapshot?.error, dismiss, working, dragging }
}
