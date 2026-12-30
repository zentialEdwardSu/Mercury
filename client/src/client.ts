import { invoke, isTauri } from '@tauri-apps/api/core'
import { getCurrentWebview } from '@tauri-apps/api/webview'
import { useCallback, useEffect, useRef, useState } from 'react'
import type { Action, Dispatch, Snapshot } from './model'

type Update = (next: Snapshot, previous: Snapshot | undefined) => void
type ViewSnapshot = Snapshot & { revision: number }

// Only registration and background synchronization can be retried safely.
// A late subscription must release its own listener after its deadline.
function syncDeadline<T>(request: Promise<T>, disposeLate?: (value: T) => void): Promise<T> {
  return new Promise((resolve, reject) => {
    let expired = false
    const timer = window.setTimeout(() => {
      expired = true
      reject(new Error('sync_timeout'))
    }, 5_000)
    request.then(value => {
      window.clearTimeout(timer)
      if (expired) disposeLate?.(value)
      else resolve(value)
    }, error => {
      window.clearTimeout(timer)
      reject(error)
    })
  })
}

function errorText(error: unknown) {
  if (typeof error === 'string' && error.trim()) return error
  if (error instanceof Error && error.message) return error.message
  return 'action_failed'
}

export function useMercury(onUpdate: Update) {
  const [snapshot, setSnapshot] = useState<Snapshot>()
  const [failure, setFailure] = useState('')
  const [dragging, setDragging] = useState(false)
  const [working, setWorking] = useState(false)
  const pending = useRef(new Set<string>())
  const pendingResponses = useRef(new Set<string>())
  const latest = useRef<ViewSnapshot | undefined>(undefined)
  const sequence = useRef(0)
  const applied = useRef(0)
  const refreshError = useRef(false)
  const retrySync = useRef<() => void>(() => {})

  const dispatch: Dispatch = useCallback(async ({ action, ...data }: Action) => {
    const background = action === 'snapshot' || action === 'foreground'
    // An outstanding reply belongs to its prompt or operation. It cannot
    // prevent responding to a different one that arrived in the meantime.
    const taskAction = action === 'cancel' || action === 'pause' || action === 'resume' || action === 'retry'
    const scoped = taskAction || action === 'respond' || action === 'dismissCompletion' ||
      action === 'openReceived' || action === 'copyReceived' || action === 'openFolder' ||
      action === 'upgradeRoute'
    const locked = scoped ? pendingResponses.current : pending.current
    const id = 'id' in data ? data.id : ''
    const key = scoped ? action + '/' + id : action
    if (!background && locked.has(key)) return false
    if (!background) {
      locked.add(key)
      refreshError.current = false
      if (!scoped) setWorking(true)
      setFailure('')
    }
    const ticket = ++sequence.current
    try {
      const request = invoke<ViewSnapshot>('mercury', { action, data })
      const next = await (background ? syncDeadline(request) : request)
      if (next.revision > (latest.current?.revision ?? -1)) {
        applied.current = Math.max(ticket, applied.current)
        if (refreshError.current) {
          setFailure('')
          refreshError.current = false
        }
        onUpdate(next, latest.current)
        latest.current = next
        setSnapshot(next)
        if (next.prompt) setDragging(false)
      }
      return true
    } catch (error) {
      const current = latest.current
      const relevant = action === 'respond' ? current?.prompt?.id === id
        : taskAction ? current?.tasks.some(task => task.id === id)
        : action === 'dismissCompletion' ? current?.completions.some(item => item.id === id)
        : !background || ticket > applied.current
      if (relevant) {
        refreshError.current = background
        setFailure(errorText(error))
      }
      return false
    } finally {
      if (!background) {
        locked.delete(key)
        if (!scoped) setWorking(locked.size > 0)
      }
    }
  }, [onUpdate])

  useEffect(() => {
    if (!isTauri()) {
      setFailure('app_only')
      return
    }
    let stopped = false
    let unsubscribe: (() => void) | undefined
    let syncing = false
    let visibilityPending = true
    let pendingRevision = -1
    let timer: number | undefined
    let failures = 0
    const backoff = [150, 500, 1500]

    // Subscribe before the first read. A notification can arrive during
    // registration, a foreground change or a read, including the final one.
    async function sync() {
      if (stopped || syncing || timer !== undefined) return
      syncing = true
      try {
        if (!unsubscribe) {
          const listener = getCurrentWebview().listen<number>('mercury-change', ({ payload }) => {
            if (typeof payload !== 'number' || !Number.isFinite(payload)) return
            pendingRevision = Math.max(pendingRevision, payload)
            void sync()
          })
          unsubscribe = await syncDeadline(listener, unlisten => unlisten())
          if (stopped) return unsubscribe()
        }
        while (!stopped) {
          if (visibilityPending) {
            visibilityPending = false
            if (!await dispatch({ action: 'foreground', value: !document.hidden })) {
              visibilityPending = true
              break
            }
          } else if (!document.hidden && pendingRevision > (latest.current?.revision ?? -1)) {
            if (!await dispatch({ action: 'snapshot' })) break
          } else {
            failures = 0
            return
          }
        }
      } catch {
        if (!stopped) {
          refreshError.current = true
          setFailure('subscription_failed')
        }
      } finally {
        syncing = false
      }
      // Only retry failed IPC. A healthy subscription has no polling timer.
      if (!stopped && failures < backoff.length) {
        timer = window.setTimeout(() => {
          timer = undefined
          void sync()
        }, backoff[failures++])
      }
    }

    function visibility() {
      window.clearTimeout(timer)
      timer = undefined
      failures = 0
      visibilityPending = true
      setDragging(false)
      void sync()
    }

    function focus() {
      if (!document.hidden) visibility()
    }

    retrySync.current = visibility
    void sync()
    document.addEventListener('visibilitychange', visibility)
    window.addEventListener('focus', focus)
    return () => {
      stopped = true
      window.clearTimeout(timer)
      document.removeEventListener('visibilitychange', visibility)
      window.removeEventListener('focus', focus)
      unsubscribe?.()
    }
  }, [dispatch])

  const desktop = snapshot?.android === false
  useEffect(() => {
    if (!desktop) return
    let stopped = false
    // Dropped file paths are processed natively in Rust via WindowEvent::DragDrop.
    // The WebView only tracks drag state for the overlay and never sends paths over IPC.
    const unsubscribe = getCurrentWebview().onDragDropEvent(({ payload }) => {
      if (stopped) return
      const current = latest.current
      const available = !!current && !current.prompt && !document.querySelector('dialog[open]')
      setDragging(available && (payload.type === 'enter' || payload.type === 'over'))
      if (available && payload.type === 'drop' && payload.paths.length) {
        setFailure('')
      }
    }).catch(() => {})
    return () => {
      stopped = true
      void unsubscribe.then(stop => stop?.())
    }
  }, [desktop])

  function dismiss() {
    setFailure('')
    if (refreshError.current || !snapshot) retrySync.current()
    else if (snapshot.error) void dispatch({ action: 'dismiss' })
  }

  return { snapshot, dispatch, error: failure || snapshot?.error, dismiss, working, dragging }
}
