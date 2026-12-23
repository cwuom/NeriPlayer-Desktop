import type { RepeatMode, TrackInfo } from '@/types/track'
import type { AudioInfo } from './playbackAudioInfo'
import type { AutoSyncDeadlines } from '@/modules/sync/autoSyncTimers'
import type { UpdateCheck } from '@/modules/update/updateModel'
import type { HeartbeatSession } from './heartbeat'
import type { RoamingSession } from '@/modules/netease/roamingStation'

/** 队列从哪个本地歌单开始播放，以及当时歌单里的歌（按 playlistKey 或 id） */
export interface LocalPlaylistSourceSnapshot {
  id: string
  members: string[]
}

/** 轻量模式只在原生进程内保留的会话信息，独立于冷启动的进度、播放模式偏好。 */
export interface TrayPlaybackState {
  trackKey: string | null
  /** 正在播放、但已不在队列当前槽位上的曲目（清空或删除后仍在播），数据库里找不回它 */
  detachedTrack: TrackInfo | null
  generation: number | null
  /** 继续时要换新地址，不能用缓存（暂停中换了音质，或原地址失效）；旧版本释放的快照没有这一项 */
  needsFreshUrl?: boolean
  positionMs: number
  repeatMode: RepeatMode
  shuffleEnabled: boolean
  shuffleBag: number[]
  shuffleHistory: number[]
  shuffleFuture: number[]
  replayCurrentNext: boolean
  audioInfo: AudioInfo | null
  downloadPath: string | null
  fromCache: boolean
  streamUrl: string | null
  resolvedAt: number
  localPlaylistSource: LocalPlaylistSourceSnapshot | null
  /** 旧版本释放的快照没有这一项 */
  heartbeat?: HeartbeatSession
  /** 正在放的私人漫游；没有在漫游时为 null */
  roaming?: RoamingSession | null
}

export interface TrayWindowSnapshot {
  route: string
  nowPlaying: boolean
  playback: TrayPlaybackState
  msUntilPlayCount: number | null
  /** 释放前结算统计的时刻（Unix 毫秒），原生端从这一刻起计收听 */
  statsSettledAtMs: number
  /** 平台听歌记录在释放前已累计的收听时长 */
  playHistoryListenedMs: number | null
  /** 这次收听开始的时刻（Unix 毫秒），含之后的暂停 */
  playHistoryStartedAtMs?: number | null
  /** 自动同步没到期的延时任务，重建后接着计时 */
  syncDeadlines: AutoSyncDeadlines
  /** 开启记住长音频进度时的当前曲目，原生端退出前据此写续播位置 */
  longFormTrack: TrackInfo | null
  /** 已下载好、还没安装的更新；安装包留在原生端，重建后仍可直接安装 */
  stagedUpdate?: UpdateCheck | null
}

/** 上报给原生端的一段收听 */
export interface PlaybackSessionInput {
  /** 原生端的 TrackInfo（snake_case） */
  track: object
  listenedMs: number
  playCountIncrement: number
  localPlaylistId: string | null
  /** 每次上报的编号：页面离开时没等到确认的会重发，原生端据此只入账一次 */
  receipt: string
  /** 结算的时刻（Unix 毫秒），只有重发的才带：期间统计被清除过的话，这段不再入账 */
  settledAtMs?: number
}

export interface TrayRestore {
  snapshot: TrayWindowSnapshot
  loadedGeneration: number | null
  positionMs: number
  durationMs: number
  isPlaying: boolean
  ended: boolean
  elapsedMs: number
  hidden: boolean
  /** 页面被重新加载（F5），不是从托盘重建；旧页面没等到确认的收听由新页面重发 */
  pageReload?: { pendingStats: PlaybackSessionInput[] }
}

/**
 * 重建的页面接回的是释放前那首歌时，返回它在释放前和释放期间已听的平台收听时长；
 * 否则（换了歌、引擎换了请求、当时没开同步）不接续
 */
export function trayPlayHistoryResumeMs(restore: TrayRestore | undefined, loadedTrackKey: string | null): number {
  const carried = restore?.snapshot.playHistoryListenedMs
  if (carried == null || !loadedTrackKey || loadedTrackKey !== restore?.snapshot.playback.trackKey) return 0
  return carried + restore.elapsedMs
}

export interface PlaybackStateTrackIdentity {
  id: string
  playlistKey?: string
}

export interface PersistedPlaybackQueue<T> {
  queue: T[]
  queueIndex: number
  hasPlaybackSession: boolean
  currentTrackId?: string
  currentTrackPlaylistKey?: string
}

export interface RestoredPlaybackQueue<T> {
  queue: T[]
  queueIndex: number
  currentTrack: T | null
  hasPlaybackSession: boolean
}

export function buildPersistedPlaybackQueue<T extends PlaybackStateTrackIdentity>(
  queue: readonly T[],
  queueIndex: number,
  currentTrack: T | null,
  compact: boolean,
): PersistedPlaybackQueue<T> {
  const persistedQueue = compact
    ? currentTrack ? [currentTrack] : []
    : [...queue]
  let persistedIndex = -1
  if (persistedQueue.length > 0 && currentTrack) {
    persistedIndex = compact
      ? 0
      : clampQueueIndex(queueIndex, persistedQueue.length)
  }
  const indexedTrack = persistedQueue[persistedIndex]
  // 房间重排确认后队列引用可能已更新，持久化身份跟随当前槽位
  const identityTrack = currentTrack && persistedIndex === queueIndex && indexedTrack?.id === currentTrack.id
    ? indexedTrack
    : currentTrack

  return {
    queue: persistedQueue,
    queueIndex: persistedIndex,
    hasPlaybackSession: currentTrack !== null,
    currentTrackId: identityTrack?.id,
    currentTrackPlaylistKey: identityTrack?.playlistKey,
  }
}

export function restorePersistedPlaybackQueue<T extends PlaybackStateTrackIdentity>(
  rawQueue: unknown,
  rawQueueIndex: unknown,
  rawHasPlaybackSession: unknown,
  currentTrackId: unknown,
  currentTrackPlaylistKey: unknown,
  normalizeTrack: (raw: unknown) => T,
  canRestoreTrack: (track: T) => boolean,
): RestoredPlaybackQueue<T> {
  let savedTrackIndex = -1
  let restoredQueueLength = 0
  const queue = Array.isArray(rawQueue)
    ? rawQueue.flatMap((raw, rawIndex) => {
        try {
          const track = normalizeTrack(raw)
          if (!canRestoreTrack(track)) return []
          if (rawIndex === rawQueueIndex) savedTrackIndex = restoredQueueLength
          restoredQueueLength++
          return [track]
        } catch {
          return []
        }
      })
    : []

  if (queue.length === 0) {
    return {
      queue,
      queueIndex: -1,
      currentTrack: null,
      hasPlaybackSession: false,
    }
  }

  const hasPersistedIdentity = (
    typeof currentTrackId === 'string' && currentTrackId.length > 0
  ) || (
    typeof currentTrackPlaylistKey === 'string' && currentTrackPlaylistKey.length > 0
  )
  const explicitlyWithoutSession = rawHasPlaybackSession === false
  const legacyStateWithoutSession = rawHasPlaybackSession === undefined
    && !hasPersistedIdentity
    && typeof rawQueueIndex === 'number'
    && rawQueueIndex < 0
  if (explicitlyWithoutSession || legacyStateWithoutSession) {
    return {
      queue,
      queueIndex: -1,
      currentTrack: null,
      hasPlaybackSession: false,
    }
  }

  const persistedId = typeof currentTrackId === 'string' ? currentTrackId : ''
  const persistedPlaylistKey = typeof currentTrackPlaylistKey === 'string' ? currentTrackPlaylistKey : ''
  const indexedTrack = queue[savedTrackIndex]
  const savedIndexMatchesIdentity = hasPersistedIdentity && !!indexedTrack
    && (!persistedId || indexedTrack.id === persistedId)
    && (!persistedPlaylistKey || indexedTrack.playlistKey === persistedPlaylistKey)
  const restoredTrackIndex = savedIndexMatchesIdentity
    ? savedTrackIndex
    : findTrackIndex(queue, persistedId, persistedPlaylistKey)
  const fallbackIndex = typeof rawQueueIndex === 'number'
    ? clampQueueIndex(rawQueueIndex, queue.length)
    : 0
  const queueIndex = restoredTrackIndex >= 0 ? restoredTrackIndex : fallbackIndex
  const currentTrack = queue[queueIndex] ?? null

  return {
    queue,
    queueIndex,
    currentTrack,
    hasPlaybackSession: currentTrack !== null,
  }
}

function findTrackIndex<T extends PlaybackStateTrackIdentity>(
  queue: readonly T[],
  currentTrackId: string,
  currentTrackPlaylistKey: string,
): number {
  if (currentTrackPlaylistKey) {
    const playlistIndex = queue.findIndex(track => track.playlistKey === currentTrackPlaylistKey)
    if (playlistIndex >= 0) return playlistIndex
  }
  if (currentTrackId) {
    return queue.findIndex(track => track.id === currentTrackId)
  }
  return -1
}

function clampQueueIndex(queueIndex: number, queueLength: number): number {
  if (queueLength <= 0) return -1
  const integerIndex = Number.isFinite(queueIndex) ? Math.trunc(queueIndex) : 0
  return Math.min(Math.max(integerIndex, 0), queueLength - 1)
}
