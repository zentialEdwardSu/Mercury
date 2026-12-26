export type Tone = 'info' | 'success' | 'error'

// The native session also uses its legacy error field for ordinary outcomes.
// Keep unrecognised failures visible as errors instead of silently ignoring them.
export function noticeTone(text: string): Tone {
  const first = text.trim().split(/[，。·\n]/, 1)[0].trim()
  if (/^(?:已发送|已接收|已保存|已配对|已解除配对|配对成功|传输完成|文件已保存|已添加到待发列表)$/.test(first)) return 'success'
  if (/^(?:对方|文件|操作|用户|配对|传输)?已(?:取消|拒绝|停止)(?:发送|接收|配对|传输)?$/.test(first) ||
      /^(请先选择|请重新选择|请等待|请先完成|已有文件任务|设备发现已更新|待发文件已保留|等待对方接收超时)/.test(first)) return 'info'
  return 'error'
}
