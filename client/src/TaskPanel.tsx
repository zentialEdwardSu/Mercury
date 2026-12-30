import { useLayoutEffect, useState } from 'react'
import { useFeatheredList } from './useFeatheredList'
import { Icon } from './Icons'
import { useLanguage } from './i18n'
import type { ActiveTransfer, Dispatch, RoutePath, RunningTransfer } from './model'
import { batchCount } from './messages'
import './tasks.css'

function signal({ phase, incoming }: ActiveTransfer) {
  switch (phase) {
    case 'failed': return 'error'
    case 'asking': case 'awaitingReceipt': return 'confirm'
    // Once the recipient has accepted, it can still be waiting for data.
    case 'waiting': return incoming ? 'waiting' : 'confirm'
    case 'sending': case 'receiving': case 'verifying': return 'active'
    default: return 'waiting'
  }
}

function TaskRow({ task, active, mini, expanded, toggle, dispatch }: {
  task: RunningTransfer; active: ActiveTransfer; mini: boolean; expanded: boolean
  toggle: () => void; dispatch: Dispatch
}) {
  const { t, message, fileLabel } = useLanguage()
  const phase = {
    preparing: t('preparing'), waiting: active.incoming ? t('waiting_receive') : t('waiting_peer'),
    asking: t('asking'), negotiatingFile: t('negotiating'), openingPipe: t('opening'),
    sending: t('sending'), receiving: t('receiving'), verifying: t('verifying'),
    awaitingReceipt: t('awaiting_receipt'), cancelling: t('cancelling'), reconnecting: t('reconnecting'),
    queued: t('queued'), paused: t('paused'), failed: task.error ? message(task.error) : t('failed'),
  }[active.phase]
  const { name, peer, incoming, bytes, size, count, index } = active
  const percent = size > 0 ? Math.min(100, Math.max(0, Math.floor(bytes * 100 / size))) : 0
  const operation = task.canRetry ? 'retry' : task.canResume ? 'resume' : task.canPause ? 'pause' : null
  const label = [fileLabel(name), incoming ? t('from') : t('to'), peer, phase, percent + '%'].join(' · ')
  const [pending, setPending] = useState(false)
  const routeLabel = (route?: RoutePath) =>
    route === 'lan' ? t('route_lan') : route === 'direct' ? t('route_direct') : route === 'bluetooth' ? t('route_bluetooth') : ''
  const route = routeLabel(task.route)
  const upgrade = task.peerId ? task.upgradeCandidates?.[0] : undefined
  async function run(action: 'retry' | 'resume' | 'pause' | 'cancel') {
    if (pending) return
    setPending(true)
    await dispatch({ action, id: task.id })
    setPending(false)
  }
  async function switchRoute(path: 'lan' | 'direct') {
    if (pending || !task.peerId) return
    setPending(true)
    await dispatch({ action: 'upgradeRoute', id: task.peerId, path })
    setPending(false)
  }
  return (
    <li data-signal={signal(active)}>
      <button className="task-line" aria-label={label} aria-expanded={expanded} onClick={toggle}>
        <bdi className="task-name truncate" title={fileLabel(name)}>{batchCount(name) !== undefined ? <Icon name="files" /> : name}</bdi>
        <Icon name={incoming ? 'in' : 'out'} />
        {mini ? <span className="task-percent">{percent}%</span> :
          <><span className="task-light" /><progress max={100} value={percent} aria-label={t('progress')} /></>}
      </button>
      {expanded && <div className="task-detail">
        <span className="measure" aria-label={t('file_count', count)}>
          <Icon name="files" />{index ?? 0} / {count}
          {route && <span className="task-route subtle">{route}</span>}
        </span>
        {upgrade && <button className="subtle task-upgrade" disabled={pending}
          onClick={() => void switchRoute(upgrade.path)}>
          {upgrade.path === 'lan' ? t('switch_to_lan') : t('switch_to_direct')}
        </button>}
        {operation && <button className="round secondary" aria-label={t(operation)}
          disabled={pending} onClick={() => void run(operation)}>
          <Icon name={operation === 'retry' ? 'refresh' : operation} />
        </button>}
        <button className="round task-stop" aria-label={t(incoming ? 'stop_receive' : 'cancel_send')}
          disabled={pending || !task.canCancel} onClick={() => void run('cancel')}><Icon name="remove" /></button>
      </div>}
    </li>
  )
}

export function TaskPanel({ tasks, dispatch }: { tasks: RunningTransfer[]; dispatch: Dispatch }) {
  const { t, message } = useLanguage()
  const [mini, setMini] = useState(false)
  const [open, setOpen] = useState<string>()
  const operations = tasks.filter(task => !task.active)
  const count = tasks.length - operations.length

  const rows = useFeatheredList(count, open, mini)

  // Changing row height or revealing actions must leave the selected task in view.
  useLayoutEffect(() => {
    const list = rows.current
    const selected = list?.querySelector('[aria-expanded="true"]')?.parentElement
    if (!list || !selected) return
    const viewport = list.getBoundingClientRect()
    const box = selected.getBoundingClientRect()
    list.scrollTop += Math.max(0, box.bottom - viewport.bottom) + Math.min(0, box.top - viewport.top)
  }, [open, mini, count])

  return (
    <div className="task-area">
      {!!operations.length && <div className="connection-list">{operations.map(task => (
        <div className="connection" key={task.id}>
          <span role="status" className="subtle wrap">{message(task.stage)}</span>
          <button className="round" aria-label={t('cancel')} disabled={!task.canCancel}
            onClick={() => void dispatch({ action: 'cancel', id: task.id })}><Icon name="remove" /></button>
        </div>
      ))}</div>}
      {count > 0 &&
        <aside className="task-panel" data-mini={mini} aria-label={t('tasks')}>
          <button className="task-fold" aria-label={t(mini ? 'expand_tasks' : 'minimize_tasks')}
            aria-expanded={!mini} onClick={() => { setMini(!mini); setOpen(undefined) }}>
            <Icon name={mini ? 'previous' : 'next'} />
          </button>
          <ul ref={rows} className="task-rows feathered-list" data-scroll={count > 4}>
            {tasks.map(task => task.active && (
              <TaskRow key={task.id} task={task} active={task.active} dispatch={dispatch}
                expanded={open === task.id} mini={mini}
                toggle={() => { setMini(false); setOpen(open === task.id ? undefined : task.id) }} />
            ))}
          </ul>
        </aside>}
    </div>
  )
}
