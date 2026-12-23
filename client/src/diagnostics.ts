import type { Action, Snapshot } from './model'

export type Tone = 'info' | 'success' | 'error'

// The native session also uses its legacy error field for ordinary outcomes.
// Keep unrecognised failures visible as errors instead of silently ignoring them.
export function noticeTone(text: string): Tone {
  const first = text.trim().split(/[，。·\n]/, 1)[0].trim()
  if (/^(?:已发送|已接收|已保存|已配对|配对成功|传输完成|文件已保存|已添加到待发列表)$/.test(first)) return 'success'
  if (/^(?:对方|文件|操作|用户|配对|传输)?已(?:取消|拒绝|停止)(?:发送|接收|配对|传输)?$/.test(first) ||
      /^(请先选择|请重新选择|请等待|请先完成|已有文件任务|设备发现已更新|待发文件已保留|等待对方接收超时)/.test(first)) return 'info'
  return 'error'
}

const actions: Partial<Record<Action['action'], string>> = {
  add: '添加文件', pick: '选择文件', remove: '移出待发列表', rename: '更改名称', refresh: '刷新设备',
  pair: '开始配对', forget: '移除配对', auto: '修改接收方式', send: '发起发送', share: '系统分享',
  cancel: '请求取消', clear: '清空传输记录', respond: '响应请求',
}
const enabledKey = 'mercury.diagnostics.enabled'
const entriesKey = 'mercury.diagnostics.entries'
export type Entry = { time: number; event: string }
export function logging() {
  try { return localStorage.getItem(enabledKey) === '1' } catch { return false }
}
export function readLog(): Entry[] {
  try {
    const result = JSON.parse(localStorage.getItem(entriesKey) ?? '[]')
    return Array.isArray(result) ? result.filter(x => x && Number.isFinite(x.time) && typeof x.event === 'string').slice(0, 200) : []
  } catch { return [] }
}
export function clearLog() {
  localStorage.removeItem(entriesKey)
  window.dispatchEvent(new Event('mercury-log'))
}
function record(event: string) {
  if (!logging()) return
  const entries = [{ time: Date.now(), event }, ...readLog()].slice(0, 200)
  localStorage.setItem(entriesKey, JSON.stringify(entries))
  window.dispatchEvent(new Event('mercury-log'))
}
export function setLogging(value: boolean) {
  localStorage.setItem(enabledKey, value ? '1' : '0')
  if (value) record('开启日志')
}

// Log only fixed event labels. Never serialize payloads, errors, peer identifiers or paths.
export function logAction(action: Action['action'], failed: boolean) {
  try {
    if (actions[action]) record(actions[action] + (failed ? ' · 失败' : ''))
  } catch { /* Storage pressure must not block a transfer. */ }
}
export function logChanges(next: Snapshot, prev?: Snapshot) {
  if (!logging()) return
  try {
    if (!prev) record('启动应用')
    if (next.prompt && next.prompt.kind !== prev?.prompt?.kind) record(next.prompt.kind === 'receive' ? '收到文件请求' : '配对确认')
    if (next.active && !prev?.active) record(next.active.incoming ? '开始接收' : '开始发送')
    if (prev && next.history[0] && next.history[0].id !== prev.history[0]?.id) {
      const item = next.history[0]
      const result = noticeTone(item.status)
      record((item.incoming ? '接收' : '发送') + (result === 'success' ? '完成' : result === 'info' ? '取消' : '未完成'))
    }
    if (next.error && next.error !== prev?.error && noticeTone(next.error) === 'error') record('服务报告异常')
  } catch { /* Same isolation as logAction. */ }
}
