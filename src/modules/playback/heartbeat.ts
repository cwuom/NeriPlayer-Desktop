// 网易云心动模式的纯计算部分（对齐 Android playback/logic 的 heartbeat 包）：
// 往哪插、插哪些、关闭时删哪些，以及随机键三档的切换顺序
import type { TrackInfo } from '@/types/track'
import { NO_SKIPS, type QueueSkips } from './playbackQueue'

/** 心动会话：是否开启、插进队列的歌。冷启动按「记住播放模式」落盘，轻量模式重建页面时原样接回 */
export interface HeartbeatSession {
  enabled: boolean
  insertedKeys: string[]
  /** 还没播到的「下一首播放」，补歌时排在它们后面；只随轻量模式重建带回，不落盘 */
  pinnedNextKeys?: string[]
}

/** 开启心动模式时一次往队列里补多少首 */
export const HEARTBEAT_BATCH_SIZE = 30
/** 当前歌后面连续的心动歌少于等于这个数时再补一批，免得播到头才去请求 */
export const HEARTBEAT_REFILL_THRESHOLD = 3
/** 连续多少次补不到歌就提示并停止本次会话的请求，禁止无限重试 */
export const HEARTBEAT_MAX_CONSECUTIVE_FAILURES = 3

/** 心动歌插在当前歌后面；插入记录、去重与「不喜欢」名单都按曲目 id 比较 */
export function heartbeatKey(track: Pick<TrackInfo, 'id'>): string {
  return track.id
}

/** 只有带网易云数字 id 的歌能拿官方推荐 */
export function heartbeatSongId(track: Pick<TrackInfo, 'id'> | null | undefined): number | null {
  const match = /^netease:(\d+)$/i.exec(track?.id ?? '')
  if (!match) return null
  const id = Number(match[1])
  return Number.isSafeInteger(id) && id > 0 ? id : null
}

const NO_KEYS: ReadonlySet<string> = new Set()

/**
 * 当前歌之后的插入点。越过紧跟着的心动歌和用户「下一首播放」，
 * 也越过被拖到后面去的心动歌：新一批始终接在所有未播心动歌之后，用户点的下一首不会被挤后
 */
function insertionPoint(
  queue: readonly TrackInfo[],
  currentIndex: number,
  inserted: ReadonlySet<string>,
  pinned: ReadonlySet<string>,
): number {
  const owned = (index: number) => {
    const key = heartbeatKey(queue[index])
    return inserted.has(key) || pinned.has(key)
  }
  let end = currentIndex + 1
  while (end < queue.length && owned(end)) end++
  for (let index = end; index < queue.length; index++) {
    if (inserted.has(heartbeatKey(queue[index]))) end = index + 1
  }
  return end
}

/** 当前歌后面还会播到几首心动歌，中间隔着用户「下一首播放」的歌也算，切歌时会跳过的不算 */
export function upcomingHeartbeatCount(
  queue: readonly TrackInfo[],
  currentIndex: number,
  inserted: ReadonlySet<string>,
  skips: QueueSkips = NO_SKIPS,
): number {
  let count = 0
  for (let index = currentIndex + 1; index < queue.length; index++) {
    if (inserted.has(heartbeatKey(queue[index])) && !skips(index)) count++
  }
  return count
}

export interface HeartbeatInsertion {
  queue: TrackInfo[]
  added: TrackInfo[]
  insertAt: number
}

/**
 * 新一批接在还没播的心动歌和用户「下一首播放」的歌后面，不打乱它们；已经在队列里的歌不重复插。
 * 没有可插的歌或当前下标无效时返回 null
 */
export function planHeartbeatInsertion(
  queue: readonly TrackInfo[],
  currentIndex: number,
  inserted: ReadonlySet<string>,
  batch: readonly TrackInfo[],
  pinned: ReadonlySet<string> = NO_KEYS,
): HeartbeatInsertion | null {
  if (!Number.isInteger(currentIndex) || currentIndex < 0 || currentIndex >= queue.length) return null
  const existing = new Set(queue.map(heartbeatKey))
  const added = batch.filter((track) => {
    const key = heartbeatKey(track)
    if (existing.has(key)) return false
    existing.add(key)
    return true
  })
  if (added.length === 0) return null
  const insertAt = insertionPoint(queue, currentIndex, inserted, pinned)
  const next = [...queue]
  next.splice(insertAt, 0, ...added)
  return { queue: next, added, insertAt }
}

/** 关闭心动时删掉插进来的歌；正在播的那首保留，播完接回原队列 */
export function planHeartbeatRemoval(
  queue: readonly TrackInfo[],
  currentIndex: number,
  inserted: ReadonlySet<string>,
): { queue: TrackInfo[]; currentIndex: number; removed: number } {
  const next: TrackInfo[] = []
  let nextIndex = currentIndex
  queue.forEach((track, index) => {
    if (index !== currentIndex && inserted.has(heartbeatKey(track))) {
      if (index < currentIndex) nextIndex--
      return
    }
    next.push(track)
  })
  return { queue: next, currentIndex: next.length > 0 ? nextIndex : -1, removed: queue.length - next.length }
}

/** 播放页随机键三档：网易云歌曲按 默认 → 随机 → 心动 → 默认 循环，其他音源只有前两档 */
export type ShuffleButtonMode = 'off' | 'shuffle' | 'heartbeat'

export function resolveShuffleButtonMode(
  shuffleEnabled: boolean,
  heartbeatEnabled: boolean,
  heartbeatAvailable: boolean,
): ShuffleButtonMode {
  if (heartbeatAvailable && heartbeatEnabled) return 'heartbeat'
  return shuffleEnabled ? 'shuffle' : 'off'
}

export function nextShuffleButtonMode(current: ShuffleButtonMode, heartbeatAvailable: boolean): ShuffleButtonMode {
  if (current === 'off') return 'shuffle'
  if (current === 'shuffle') return heartbeatAvailable ? 'heartbeat' : 'off'
  return 'off'
}

export type ShuffleModeStep = { kind: 'shuffle' | 'heartbeat'; enabled: boolean }

/**
 * 切到目标档位时两个开关的改动顺序。
 * 要关心动就最先关：关心动会删掉插进来的歌，若先开随机，随机记下的未播放池里还带着心动歌；
 * 要开心动就最后开：一起听房间会拒绝开启，这时停在默认档，用户还能继续点回随机
 */
export function planShuffleModeSteps(
  target: ShuffleButtonMode,
  shuffleEnabled: boolean,
  heartbeatEnabled: boolean,
): ShuffleModeStep[] {
  const wantShuffle = target === 'shuffle'
  const wantHeartbeat = target === 'heartbeat'
  const steps: ShuffleModeStep[] = []
  if (heartbeatEnabled && !wantHeartbeat) steps.push({ kind: 'heartbeat', enabled: false })
  if (shuffleEnabled !== wantShuffle) steps.push({ kind: 'shuffle', enabled: wantShuffle })
  if (!heartbeatEnabled && wantHeartbeat) steps.push({ kind: 'heartbeat', enabled: true })
  return steps
}

/** 按计划依次改开关；心动被拒绝（如在一起听房间里）就停在当前档 */
export async function runShuffleModeSteps(
  steps: readonly ShuffleModeStep[],
  actions: { setHeartbeat: (enabled: boolean) => boolean; setShuffle: (enabled: boolean) => Promise<void> },
): Promise<void> {
  for (const step of steps) {
    if (step.kind === 'shuffle') await actions.setShuffle(step.enabled)
    else if (!actions.setHeartbeat(step.enabled)) return
  }
}

/**
 * 补歌失败的熔断：连续 N 次拿不到推荐就停止本次会话的请求，并只提示一次。
 * 拿到一次推荐即清零；重新开启心动模式是新会话，全部重来
 */
export class HeartbeatFailureGate {
  private consecutive = 0
  private open = false

  constructor(private readonly limit = HEARTBEAT_MAX_CONSECUTIVE_FAILURES) {}

  get isOpen(): boolean {
    return this.open
  }

  /** 返回 true 表示这一次刚好触发熔断，调用方据此提示一次 */
  recordFailure(): boolean {
    if (this.open) return false
    this.consecutive++
    if (this.consecutive < this.limit) return false
    this.open = true
    return true
  }

  recordSuccess(): void {
    this.consecutive = 0
  }

  reset(): void {
    this.consecutive = 0
    this.open = false
  }
}
