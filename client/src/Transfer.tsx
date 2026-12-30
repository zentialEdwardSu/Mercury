import { Dropdown } from './Dropdown'
import { useFeatheredList } from './useFeatheredList'
import { useLanguage } from './i18n'
import type { Dispatch, DraftFile, VisiblePeer } from './model'
import { fileSize } from './model'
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
  compose: () => void
  expanded: boolean
  onExpand: (value: boolean) => void
}

function Sources({ adding, disabled, dispatch, compose }: Pick<DraftProps, 'disabled' | 'dispatch' | 'compose'> & {
  adding: boolean
}) {
  const { t } = useLanguage()
  return (
    <div className="draft-sources">
      <Dropdown className="source-split" label={t('more_sources')} disabled={disabled}
        options={[{ value: 'pickFolder', label: t('send_folder'), icon: <Icon name="folder" />, shortcut: 'Control+Shift+O' }]}
        onChoose={() => void dispatch({ action: 'pickFolder' })}>
        <button className="primary" disabled={disabled} aria-keyshortcuts="Control+O"
          onClick={() => void dispatch({ action: 'pick' })}>
          {t(adding ? 'add' : 'choose')}
        </button>
      </Dropdown>
      <button className="round paste-source" aria-label={t('clipboard')} title={t('clipboard')}
        disabled={disabled} onClick={compose}><Icon name="clipboard" /></button>
    </div>
  )
}

export function Draft({ files, peers, disabled, dispatch, showDevices, compose, expanded, onExpand }: DraftProps) {
  const { t } = useLanguage()
  const bundle = files.length === 1 ? files[0].name : t('file_count', files.length)
  const sources = <Sources adding={!!files.length} disabled={disabled} dispatch={dispatch} compose={compose} />
  const missing = files.some(file => file.missing)
  const open = expanded || missing
  const list = useFeatheredList(open ? files.length : 0)
  if (!files.length) {
    return <div className="stage empty"><FileMark />{sources}</div>
  }
  const total = files.reduce((bytes, file) => bytes + file.size, 0)
  const recipients = peers.filter(peer => (peer.paired || peer.temporary || peer.protocol === 'lyra') && peer.online && !peer.forgetPending)
  return (
    <div className="stage draft">
      <button className="bundle" aria-expanded={open} aria-controls="files" disabled={missing}
        onClick={() => onExpand(!expanded)}>
        {!open && <FileMark />}
        <span className="heading">
          <bdi className="truncate" title={bundle}>{bundle}</bdi>
          {!missing && <Icon name="fold" />}
        </span>
        <span className="measure">{fileSize(total)}</span>
      </button>
      <ul ref={list} id="files" className="files feathered-list" hidden={!open}>
        {open && files.map(file => (
          <li key={file.id}>
            <bdi className="truncate" title={file.name}>{file.name}</bdi>
            {file.missing ? <span className="alert">{t('unreadable')}</span> : <span className="measure">{fileSize(file.size)}</span>}
            <button className="round" aria-label={t('remove') + ' ' + file.name} disabled={disabled}
              onClick={() => void dispatch({ action: 'remove', id: file.id })}><Icon name="remove" /></button>
          </li>
        ))}
      </ul>
      {sources}
      {!missing && (
        recipients.length > 0 ? (
          <div className="list recipients">
            {recipients.map(peer => (
              <button key={peer.id} className="row" disabled={disabled}
                aria-label={t('to') + ' ' + peer.name + (peer.shortId ? ' ' + peer.shortId : '') + (peer.protocol === 'lyra' ? ' · ' + t('mi_share') : '')}
                onClick={() => void dispatch({ action: 'send', id: peer.id })}>
                <Icon name={peer.temporary ? 'session' : 'devices'} /><PeerLabel peer={peer} />
                {peer.protocol === 'lyra' && <span className="subtle">{t('mi_share')}</span>}
                {peer.temporary && <span className="subtle">{t('temporary')}</span>}<Icon name="fly" />
              </button>
            ))}
          </div>
        ) : (
          <button className="subtle link" onClick={showDevices}>
            {peers.some(peer => peer.paired) ? t('no_online') : t('pair_device')}<Icon name="next" />
          </button>
        )
      )}
    </div>
  )
}

export function Devices({ peers, disabled, dispatch, details }: {
  peers: VisiblePeer[]; disabled: boolean; dispatch: Dispatch; details: (id: string) => void
}) {
  const { t } = useLanguage()
  return (
    <div className="stage collection">
      <div className="list-title">
        <h1>{t('nearby')}</h1>
        <button className="round" onClick={() => void dispatch({ action: 'refresh' })} aria-label={t('refresh')} disabled={disabled}>
          <Icon name="refresh" />
        </button>
      </div>
      <div className="list">
        {!peers.length && <p className="subtle">{t('no_devices')}</p>}
        {peers.map(peer => peer.protocol === 'lyra' ? (
          <div key={peer.id} className="device-row">
            <div className="row">
              <Icon name="devices" /><PeerLabel peer={peer} />
              <span className="subtle">{t('mi_share')}</span>
            </div>
          </div>
        ) : (
          <div key={peer.id} className="device-row">
            <button className="row"
              onClick={() => peer.paired || peer.temporary ? details(peer.id) : void dispatch({ action: 'pair', id: peer.id })}
              disabled={disabled || (!peer.online && !peer.paired && !peer.temporary)}>
              <Icon name={peer.temporary ? 'session' : 'devices'} /><PeerLabel peer={peer} />
              {peer.temporary || peer.paired ? (
                <><span className="subtle">{peer.temporary ? t('temporary') : peer.forgetPending
                  ? t('pending') : peer.online ? t('online') : t('offline')}</span><Icon name="next" /></>
              ) : <span className="accent">{t('pair')}</span>}
            </button>
            {peer.online && !peer.kindle && !peer.temporary && !peer.forgetPending &&
              <button className="round subtle" title={t('invite')} aria-label={t('invite') + ' ' + peer.name}
                disabled={disabled} onClick={() => void dispatch({ action: 'invite', id: peer.id })}>
                <Icon name="session" />
              </button>}
          </div>
        ))}
      </div>
    </div>
  )
}
