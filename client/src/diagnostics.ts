type Tone = 'info' | 'success' | 'error'

// These are native message IDs, independent of the locale and parameters.
// Unknown failures must stay visible even when an SDK returns raw error text.
const success = new Set(['sent', 'received', 'paired_ok', 'unpaired'])
const info = new Set([
  'cancelled', 'cancel_receive', 'rejected', 'peer_declined', 'declined_kept',
  'select_files', 'select_local', 'reselect', 'busy', 'restoring_discovery',
  'forget_pending', 'reselect_device', 'paired_disconnected',
])

export function noticeTone(message: string): Tone {
  const code = message.split(':', 1)[0]
  return success.has(code) ? 'success' : info.has(code) ? 'info' : 'error'
}
