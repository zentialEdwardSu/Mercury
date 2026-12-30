export type RoutePath = 'lan' | 'direct' | 'bluetooth' | 'usb' | 'other'
export interface RouteCandidate {
  path: 'lan' | 'direct'
}

interface Peer {
  protocol?: 'lyra'
  id: string
  name: string
  online: boolean
  paired: boolean
  temporary?: boolean
  kindle?: boolean
  forgetPending?: boolean
  auto: boolean
  route?: RoutePath
  carrier?: string
  upgradeCandidates?: RouteCandidate[]
}

export interface DraftFile {
  id: string
  name: string
  size: number
  missing?: boolean
}

export interface HistoryEntry {
  id: string
  name: string
  peer: string
  size: number
  time: number
  incoming: boolean
  status: string
  shareable?: boolean
  deletable?: boolean
  folder?: boolean
  copyable?: boolean
}

export interface ActiveTransfer {
  name: string
  peer: string
  bytes: number
  size: number
  incoming: boolean
  index: number | null
  count: number
  phase: 'preparing' | 'waiting' | 'asking' | 'negotiatingFile' | 'openingPipe' | 'sending' |
    'receiving' | 'verifying' | 'awaitingReceipt' | 'cancelling' | 'reconnecting' | 'queued' | 'paused' | 'failed'
}

export interface Completion {
  id: string
  name: string
  peer: string
  incoming: boolean
  total: number
  files: Pick<HistoryEntry, 'id' | 'name' | 'size' | 'copyable' | 'folder'>[]
}

export interface RunningTransfer {
  id: string
  peerId?: string
  stage: string
  active: ActiveTransfer | null
  canCancel: boolean
  canPause?: boolean
  canResume?: boolean
  canRetry?: boolean
  error?: string | null
  route?: RoutePath
  carrier?: string
  upgradeCandidates?: RouteCandidate[]
}

export interface RequestPrompt {
  protocol?: 'lyra'
  id: string
  kind: 'pin' | 'code' | 'confirm' | 'receive' | 'invite'
  message?: string
  code?: string
  count?: number
  size?: number
  peer?: string
}

export interface Snapshot {
  miShare?: 'off' | 'starting' | 'on' | 'error'
  tasks: RunningTransfer[]
  completions: Completion[]
  name: string
  android: boolean
  peers: Peer[]
  files: DraftFile[]
  history: HistoryEntry[]
  prompt?: RequestPrompt | null
  error?: string | null
}

export type Page = 'send' | 'devices' | 'history'

export type Action =
  | { action: 'snapshot' | 'pick' | 'pickFolder' | 'clear' | 'dismiss' | 'refresh' }
  | { action: 'cancel' | 'pause' | 'resume' | 'retry' | 'dismissCompletion'; id: string }
  | { action: 'invite' | 'endSession' | 'copyReceived' | 'openReceived'; id: string }
  | { action: 'addContent'; text: string }
  | { action: 'addContent'; image: string }
  | { action: 'foreground'; value: boolean }
  | { action: 'setMiShare'; value: boolean }
  | { action: 'rename'; name: string }
  | { action: 'remove' | 'pair' | 'send' | 'forget' | 'share' | 'openFolder' | 'deleteReceived'; id: string }
  | { action: 'auto'; id: string; value: boolean }
  | { action: 'upgradeRoute'; id: string; path: 'lan' | 'direct' }
  | { action: 'respond'; id: string; value: string }

export type Dispatch = (request: Action) => Promise<boolean>

export function fileSize(bytes: number) {
  if (!Number.isFinite(bytes) || bytes < 0) return '—'
  const units = ['B', 'KB', 'MB', 'GB', 'TB']
  let value = bytes
  let index = 0
  while (value >= 1000 && index < units.length - 1) {
    value /= 1000
    index++
  }
  return Number(value.toFixed(value < 10 ? 2 : 1)) + ' ' + units[index]
}

// The service owns identity and pairing. Equal names never grant access.
export function visiblePeers(peers: Peer[]) {
  const byId = new Map<string, Peer>()
  for (const peer of peers) {
    const known = byId.get(peer.id)
    if (known) {
      const preferred = known.paired && !peer.paired ? known : peer
      byId.set(peer.id, {
        ...preferred, online: known.online || peer.online,
        temporary: known.temporary || peer.temporary, kindle: known.kindle || peer.kindle,
      })
    } else {
      byId.set(peer.id, peer)
    }
  }
  const names = new Map<string, number>()
  for (const { name } of byId.values()) names.set(name, (names.get(name) || 0) + 1)
  return Array.from(byId.values(), peer => ({
    ...peer,
    shortId: names.get(peer.name)! > 1 ? peer.id.replace(/^mi:/, '').slice(0, 6).toUpperCase() : '',
  })).sort((a, b) => Number(b.online) - Number(a.online) || Number(b.paired) - Number(a.paired))
}

export type VisiblePeer = ReturnType<typeof visiblePeers>[number]
