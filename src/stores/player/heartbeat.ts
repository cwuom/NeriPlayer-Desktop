import { computed, ref, watch } from 'vue'
import { invoke } from '@tauri-apps/api/core'
import i18n from '@/i18n'
import { useAuthStore } from '@/stores/auth'
import { useDislikedSongsStore } from '@/stores/dislikedSongs'
import { useListenTogetherStore } from '@/stores/listenTogether'
import { useToastStore } from '@/stores/toast'
import { parseNeteaseSong } from '@/modules/library/neteaseHome'
import {
  HEARTBEAT_BATCH_SIZE, HEARTBEAT_REFILL_THRESHOLD, HeartbeatFailureGate,
  heartbeatKey, heartbeatSongId, planHeartbeatInsertion, planHeartbeatRemoval, upcomingHeartbeatCount,
} from '@/modules/playback/heartbeat'
import { createLogger } from '@/utils/logger'
import type { TrackInfo } from '@/types/track'
import type { PlayerCoreState } from './types'

const log = createLogger('heartbeat')

const STORAGE_KEY = 'neri:heartbeat-state'

interface HeartbeatBatchResponse {
  status: 'ok' | 'login_required' | 'empty' | 'failed'
  songs: unknown[]
}

interface PersistedHeartbeatState {
  enabled: boolean
  insertedKeys: string[]
}

export function readPersistedHeartbeatState(raw: string | null): PersistedHeartbeatState | null {
  if (!raw) return null
  try {
    const parsed = JSON.parse(raw) as Partial<PersistedHeartbeatState> | null
    if (!parsed || typeof parsed.enabled !== 'boolean') return null
    const insertedKeys = Array.isArray(parsed.insertedKeys)
      ? parsed.insertedKeys.filter((key): key is string => typeof key === 'string' && !!key)
      : []
    return { enabled: parsed.enabled, insertedKeys }
  } catch {
    return null
  }
}

export interface HeartbeatContext extends Pick<PlayerCoreState,
  'settings' | 'queue' | 'queueIndex' | 'currentTrack' | 'isPlaying' | 'shuffleEnabled'> {
  savePlayerState: () => void
  maybePrefetchNext: () => void
}

/**
 * 网易云心动模式（对齐 Android PlaybackHeartbeat）：开启时在当前歌后面补一批官方推荐，
 * 快播完再补；关闭时把插进去的歌删掉，队列回到开启前的样子
 */
export function createHeartbeat(ctx: HeartbeatContext) {
  const { settings, queue, queueIndex, currentTrack, isPlaying, savePlayerState, maybePrefetchNext } = ctx
  const t = i18n.global.t

  const heartbeatEnabled = ref(false)
  /** 开启后第一批推荐还没回来，按钮据此显示「正在寻找」 */
  const heartbeatSearching = ref(false)
  /** 心动插进队列的歌；随状态一起落盘，冷启动后关闭也能还原原队列 */
  const insertedKeys = ref(new Set<string>())
  const failureGate = new HeartbeatFailureGate()
  /** 每次开关变化 +1：上一轮会话在途的请求回来后整份丢弃，不会串到新会话里 */
  let sessionGeneration = 0
  let fillInFlight = false
  /** 「拿不到推荐」每个会话只说一次，熔断时不再重复 */
  let failureNoticeShown = false
  let recheckAfterFill = false

  const heartbeatAvailable = computed(() =>
    useAuthStore().netease.loggedIn && heartbeatSongId(currentTrack.value) !== null)

  function persistHeartbeatState() {
    try {
      if (!settings.keepPlaybackMode) {
        localStorage.removeItem(STORAGE_KEY)
        return
      }
      const state: PersistedHeartbeatState = { enabled: heartbeatEnabled.value, insertedKeys: [...insertedKeys.value] }
      localStorage.setItem(STORAGE_KEY, JSON.stringify(state))
    } catch (error) {
      log.warn('persist heartbeat state failed:', error)
    }
  }

  function setInsertedKeys(keys: Iterable<string>) {
    insertedKeys.value = new Set(keys)
  }

  function inRoom(): boolean {
    return !!useListenTogetherStore().roomId
  }

  function shouldFill(): boolean {
    if (!heartbeatEnabled.value || failureGate.isOpen || inRoom()) return false
    if (!heartbeatAvailable.value) return false
    if (queueIndex.value < 0 || queueIndex.value >= queue.value.length) return false
    return upcomingHeartbeatCount(queue.value, queueIndex.value, insertedKeys.value) <= HEARTBEAT_REFILL_THRESHOLD
  }

  function excludedSongIds(): number[] {
    const ids = new Set<number>()
    for (const track of queue.value) {
      const id = heartbeatSongId(track)
      if (id !== null) ids.add(id)
    }
    for (const key of useDislikedSongsStore().keys) {
      const id = heartbeatSongId({ id: key })
      if (id !== null) ids.add(id)
    }
    return [...ids]
  }

  async function requestBatch(seedSongId: number): Promise<TrackInfo[]> {
    try {
      const response = await invoke<HeartbeatBatchResponse>('get_netease_heartbeat_songs', {
        seedSongId, limit: HEARTBEAT_BATCH_SIZE, excludeIds: excludedSongIds(),
      })
      if (response.status !== 'ok') log.info('heartbeat batch unavailable:', response.status)
      const disliked = useDislikedSongsStore().snapshot()
      return response.songs.map(parseNeteaseSong)
        .filter((track): track is TrackInfo => !!track && !disliked.has(heartbeatKey(track)))
    } catch (error) {
      log.warn('heartbeat batch request failed:', error)
      return []
    }
  }

  /**
   * 在当前歌后面补一批心动歌。期间开关被切过或用户切走了歌，结果整份丢弃，
   * 切走的情况按新的当前歌再检查一次。拿不到歌按原有顺序继续播，不打断播放
   */
  async function fillHeartbeatQueue(reason: string) {
    if (!shouldFill()) return
    if (fillInFlight) {
      recheckAfterFill = true
      return
    }
    const anchor = currentTrack.value
    const seedSongId = heartbeatSongId(anchor)
    if (!anchor || seedSongId === null) return
    fillInFlight = true
    const generation = sessionGeneration
    if (reason === 'enable') heartbeatSearching.value = true
    let batch: TrackInfo[]
    try {
      batch = await requestBatch(seedSongId)
    } finally {
      fillInFlight = false
      if (generation === sessionGeneration) heartbeatSearching.value = false
    }

    const stale = generation !== sessionGeneration || !heartbeatEnabled.value
      || currentTrack.value?.id !== anchor.id
    if (stale || inRoom()) {
      log.debug(`heartbeat batch dropped (reason=${reason})`)
      if (!inRoom()) void recheck()
      return
    }
    const plan = batch.length > 0
      ? planHeartbeatInsertion(queue.value, queueIndex.value, insertedKeys.value, batch)
      : null
    if (!plan) {
      // 首批就拿不到要立刻说明，否则用户点了心动却什么都没发生
      const tripped = failureGate.recordFailure()
      if (!failureNoticeShown && (tripped || reason === 'enable')) {
        failureNoticeShown = true
        useToastStore().show(t('player.heartbeat_candidates_insufficient'))
      }
      return
    }
    failureGate.recordSuccess()
    queue.value = plan.queue
    setInsertedKeys([...insertedKeys.value, ...plan.added.map(heartbeatKey)])
    log.info(`heartbeat inserted ${plan.added.length} (reason=${reason}, queue=${queue.value.length})`)
    savePlayerState()
    persistHeartbeatState()
    maybePrefetchNext()
    void recheck()
  }

  async function recheck() {
    if (!recheckAfterFill) return
    recheckAfterFill = false
    await fillHeartbeatQueue('recheck')
  }

  function removeHeartbeatSongs(restoreQueue: boolean) {
    const keys = insertedKeys.value
    setInsertedKeys([])
    if (!restoreQueue || keys.size === 0 || queue.value.length === 0) return
    const plan = planHeartbeatRemoval(queue.value, queueIndex.value, keys)
    if (plan.removed === 0) return
    queue.value = plan.queue
    queueIndex.value = plan.currentIndex
    log.info(`heartbeat off, restored queue (removed=${plan.removed})`)
    savePlayerState()
    maybePrefetchNext()
  }

  /**
   * 开启或关闭心动模式；返回是否真的切到了目标状态。
   * 一起听房间里只拦开启，关闭永远放行，否则进房间后就再也关不掉了
   */
  function setHeartbeatEnabled(enabled: boolean, options: { restoreQueue?: boolean } = {}): boolean {
    if (enabled && inRoom()) {
      useToastStore().show(t('player.heartbeat_room_cannot_enable'))
      return false
    }
    // 界面在不可用时不提供心动档，这里只是兜底
    if (enabled && !heartbeatAvailable.value) return false
    if (heartbeatEnabled.value === enabled) return true
    sessionGeneration++
    recheckAfterFill = false
    heartbeatSearching.value = false
    failureGate.reset()
    failureNoticeShown = false
    heartbeatEnabled.value = enabled
    log.info('heartbeat ->', enabled)
    if (enabled) {
      setInsertedKeys([])
      persistHeartbeatState()
      void fillHeartbeatQueue('enable')
    } else {
      removeHeartbeatSongs(options.restoreQueue ?? true)
      persistHeartbeatState()
    }
    return true
  }

  /** 随机与心动互斥：开随机前先关心动，删掉插进来的歌后随机池才是原队列 */
  function turnOffHeartbeatBeforeShuffle() {
    if (heartbeatEnabled.value) setHeartbeatEnabled(false)
  }

  /** 用户自己把这首歌加进队列后，它不再算心动插入的，关心动时不能删 */
  function releaseHeartbeatOwnership(track: TrackInfo) {
    const key = heartbeatKey(track)
    if (!insertedKeys.value.has(key)) return
    setInsertedKeys([...insertedKeys.value].filter(item => item !== key))
    persistHeartbeatState()
  }

  /** 整体替换队列（换歌单播放、清空）后，队列里的歌都不归心动模式所有 */
  function clearHeartbeatInsertedSongs() {
    if (insertedKeys.value.size === 0) return
    setInsertedKeys([])
    persistHeartbeatState()
  }

  /** 冷启动只恢复开关和插入记录，不补歌：开始播放或切歌时再检查 */
  function restoreHeartbeatState() {
    const state = settings.keepPlaybackMode ? readPersistedHeartbeatState(localStorage.getItem(STORAGE_KEY)) : null
    if (!state) return
    const queued = new Set(queue.value.map(heartbeatKey))
    setInsertedKeys(state.insertedKeys.filter(key => queued.has(key)))
    heartbeatEnabled.value = state.enabled
  }

  function isHeartbeatInserted(track: TrackInfo): boolean {
    return insertedKeys.value.has(heartbeatKey(track))
  }

  watch(() => currentTrack.value?.id, (id) => {
    if (id) void fillHeartbeatQueue('songChanged')
  })
  watch(isPlaying, (playing) => {
    if (playing) void fillHeartbeatQueue('resume')
  })
  // 一起听房间里的播放由房间控制，心动选出来的歌没人会听；进房间直接关，队列交给房间同步
  watch(() => useListenTogetherStore().roomId, (roomId) => {
    if (!roomId || !heartbeatEnabled.value) return
    setHeartbeatEnabled(false, { restoreQueue: false })
    useToastStore().show(t('player.heartbeat_room_auto_disabled'))
  })

  return {
    heartbeatEnabled, heartbeatAvailable, heartbeatSearching,
    setHeartbeatEnabled, turnOffHeartbeatBeforeShuffle, releaseHeartbeatOwnership,
    clearHeartbeatInsertedSongs, restoreHeartbeatState, isHeartbeatInserted, fillHeartbeatQueue,
  }
}
