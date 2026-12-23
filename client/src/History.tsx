import { useState } from 'react'
import type { Dispatch, HistoryEntry } from './model'
import { fileSize } from './model'
import { Icon } from './Icons'

const longDate = new Intl.DateTimeFormat('zh-CN', {
  year: 'numeric', month: 'long', day: 'numeric',
})
const time = new Intl.DateTimeFormat('zh-CN', { hour: '2-digit', minute: '2-digit', hour12: false })

export function History({ entries, android, dispatch, onClear }: {
  entries: HistoryEntry[]; android: boolean; dispatch: Dispatch; onClear: () => void
}) {
  const [remove, setRemove] = useState<string>()
  const [limit, setLimit] = useState(36)
  if (entries.length === 0) return <div className="stage"><h1>暂无记录</h1></div>
  return (
    <div className="stage collection history">
      <div className="list-title">
        <h1>传输记录</h1>
        <button className="round" onClick={onClear} aria-label="清空记录"><Icon name="delete" /></button>
      </div>
      <ol>
        {entries.slice(0, limit).map((entry, i) => {
          const day = longDate.format(entry.time)
          const showDay = i === 0 || day !== longDate.format(entries[i - 1].time)
          return (
            <li key={entry.id}>
              {showDay && <h2>{day}</h2>}
              <div className="entry">
                <span className="sr-only">{entry.incoming ? '接收自' : '发送至'}</span>
                <Icon name={entry.incoming ? 'in' : 'out'} />
                <div className="entry-file">
                  <bdi className="wrap">{entry.name}</bdi>
                  <div className="entry-detail">
                    <bdi className="truncate" title={entry.peer}>{entry.peer}</bdi>
                    <span>{fileSize(entry.size)}</span>
                  </div>
                </div>
                <div className="entry-status">
                  <span>{entry.status}</span>
                  <time dateTime={new Date(entry.time).toISOString()}>{time.format(entry.time)}</time>
                </div>
                {!android && entry.folder && (
                  <button className="round" aria-label={'打开保存文件夹 ' + entry.name}
                    onClick={() => void dispatch({ action: 'openFolder', id: entry.id })}>
                    <Icon name="folder" />
                  </button>
                )}
                {entry.incoming && entry.deletable && (
                  <button className="round" aria-label={'删除文件 ' + entry.name}
                    onClick={() => setRemove(remove === entry.id ? undefined : entry.id)}>
                    <Icon name="delete" />
                  </button>
                )}
                {android && entry.incoming && entry.shareable && (
                  <button className="round" aria-label={'分享 ' + entry.name}
                    onClick={() => void dispatch({ action: 'share', id: entry.id })}>
                    <Icon name="share" />
                  </button>
                )}
              </div>
              {remove === entry.id && entry.deletable && (
                <div className="confirm-file">
                  <button onClick={() => setRemove(undefined)}>取消</button>
                  <button onClick={() => {
                    setRemove(undefined)
                    void dispatch({ action: 'deleteReceived', id: entry.id })
                  }}>确认删除文件</button>
                </div>
              )}
            </li>
          )
        })}
      </ol>
      {entries.length > limit && (
        <button className="subtle" onClick={() => setLimit(limit + 36)}>查看更多</button>
      )}
    </div>
  )
}
